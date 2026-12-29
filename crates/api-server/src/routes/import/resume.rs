//! Running an import to its end, across api restarts.
//!
//! The archive is saved to object storage while the import runs. When the
//! process stops, the job is handed back (or, after a crash, goes a minute
//! without a heartbeat) and any api process takes it over: it plans the archive
//! again and carries on after the last page that landed. A page and the check
//! that the job is still ours commit together (`super::hold`), so a process that
//! was only away for a while cannot write next to its successor.

use std::time::Duration;

use axum::response::IntoResponse;
use mica_app_core::import_store::{Resumed, Standing};

use super::*;

/// Why an import that was taken over could not go on. Reported as interrupted,
/// not as a failure of the archive.
const CANNOT_RESUME: &str = "import_cannot_resume";

/// One import as this process runs it.
pub(super) struct Run {
  pub job_id: Uuid,
  pub user_id: Uuid,
  pub params: ImportParams,
  /// The page tree as planned by the process that started it, if it got there.
  pub planned: Option<Planned>,
}

pub(super) struct Planned {
  pub view_ids: Vec<Uuid>,
  pub digest: Option<String>,
}

pub(super) enum Archive {
  /// Just uploaded; to be saved under the key, when there is storage.
  Uploaded(Bytes, Option<String>),
  Saved(String),
}

pub(super) fn cannot_resume(why: &str) -> ApiError {
  ApiError::ConflictCode(CANNOT_RESUME, why.to_string())
}

/// Identifies a planned page tree; see `import_jobs.plan_digest`.
pub(super) fn plan_digest(plan: &ImportPlan) -> String {
  use sha2::{Digest, Sha256};
  let mut hasher = Sha256::new();
  for page in &plan.pages {
    let line = json!([page.archive_path, page.title, page.parent, page.is_folder]);
    hasher.update(line.to_string());
  }
  hasher
    .finalize()
    .iter()
    .map(|b| format!("{b:02x}"))
    .collect()
}

pub(super) fn archive_key(state: &AppState, job_id: Uuid) -> Option<String> {
  state
    .storage
    .is_some()
    .then(|| format!("imports/{job_id}.zip"))
}

/// Failing to save it must not stop the import: it only means that a restart
/// will.
async fn save_archive(state: &AppState, job_id: Uuid, key: &str, bytes: Bytes) {
  let Some(storage) = &state.storage else {
    return;
  };
  let put = crate::http_client::storage_stream_client()
    .put(storage.presign_put_server(key).url)
    .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
    .body(bytes)
    .send()
    .await;
  let problem = match put {
    Ok(response) if response.status().is_success() => return,
    Ok(response) => format!("storage returned {}", response.status()),
    Err(error) => error.without_url().to_string(),
  };
  tracing::warn!(%job_id, problem, "import archive not saved; a restart would end this import");
}

async fn load_archive(state: &AppState, key: &str) -> ApiResult<Bytes> {
  let storage = crate::routes::files::storage(state)?;
  let failed = |error: reqwest::Error| {
    ApiError::Internal(format!(
      "reading the import archive: {}",
      error.without_url()
    ))
  };
  let response = crate::http_client::storage_stream_client()
    .get(storage.presign_get_server(key))
    .send()
    .await
    .map_err(failed)?;
  if response.status().as_u16() == 404 {
    return Err(cannot_resume(
      "the server restarted before the archive was saved; import it again",
    ));
  }
  response
    .error_for_status()
    .map_err(failed)?
    .bytes()
    .await
    .map_err(failed)
}

/// Best effort: what stays behind is found by the next sweep.
async fn discard_archive(state: &AppState, job_id: Uuid, key: &str) {
  let Some(storage) = &state.storage else {
    return;
  };
  let deleted = crate::http_client::outbound_client()
    .delete(storage.presign_delete(key))
    .send()
    .await;
  match deleted {
    Ok(response) if response.status().is_success() || response.status().as_u16() == 404 => {
      if let Err(error) = import_store::forget_archive(&state.db, job_id).await {
        tracing::warn!(%job_id, %error, "could not record that the import archive is deleted");
      }
    }
    Ok(response) => {
      tracing::warn!(%job_id, status = %response.status(), "import archive not deleted")
    }
    Err(error) => {
      tracing::warn!(%job_id, error = %error.without_url(), "import archive not deleted")
    }
  }
}

/// Run the import in the background, then record how it ended.
pub(super) async fn start(state: AppState, run: Run, job: ImportJob, archive: Archive) {
  state.import_jobs.write().await.insert(run.job_id, job);
  tokio::spawn(async move {
    let job_id = run.job_id;
    let result = {
      // Its own task, because an import can hold its thread for a while.
      // Dropping the set ends it, also when the import panics.
      let mut heartbeat = tokio::task::JoinSet::new();
      heartbeat.spawn(import_heartbeat(state.clone(), job_id));
      match &archive {
        Archive::Uploaded(bytes, Some(key)) => {
          tokio::join!(
            run_import(&state, &run, bytes.clone()),
            save_archive(&state, job_id, key, bytes.clone())
          )
          .0
        }
        Archive::Uploaded(bytes, None) => run_import(&state, &run, bytes.clone()).await,
        // Cancelled while nobody was running it.
        Archive::Saved(_) if cancel_requested(&state, job_id).await => Ok(()),
        Archive::Saved(key) => match load_archive(&state, key).await {
          Ok(bytes) => run_import(&state, &run, bytes).await,
          Err(error) => Err(error),
        },
      }
    };
    let ended = finish(&state, job_id, result).await;
    // The final state is in `import_jobs`; drop the in-memory entry so finished
    // jobs don't accumulate forever (`import_job` falls back cleanly to
    // `import_store::get`).
    state.import_jobs.write().await.remove(&job_id);
    if ended {
      if let Archive::Uploaded(_, Some(key)) | Archive::Saved(key) = &archive {
        discard_archive(&state, job_id, key).await;
      }
      crate::routes::import_notifications::notify(&state, run.user_id, job_id).await;
    }
  });
}

/// Record the outcome. `false` when this was not the end: someone else has the
/// job now, or will.
async fn finish(state: &AppState, job_id: Uuid, result: ApiResult<()>) -> bool {
  let runner = state.replicas.id;
  let Some(mut job) = state.import_jobs.read().await.get(&job_id).cloned() else {
    return false;
  };
  match result {
    // A cancelled run returns Ok — it stopped cleanly — so the flag, not the
    // result, decides the final status. Reporting "done" for an import the user
    // stopped halfway would claim their archive is fully in.
    Ok(()) if job.cancel_requested => job.status = ImportJobStatus::Cancelled,
    Ok(()) => job.status = ImportJobStatus::Done,
    Err(error) => {
      // The client shows this string, so it gets what a response body would: a
      // readable reason for the target folder being trashed mid-import (C2),
      // never raw Postgres text.
      job.error = Some(error.public_message());
      let stuck = match &error {
        ApiError::ConflictCode(CANNOT_RESUME, why) => {
          job.error = Some(why.clone());
          true
        }
        _ => false,
      };
      // The database or the storage had a problem, not the archive.
      if error.into_response().status().is_server_error() && !job.cancel_requested {
        let progress = state.import_jobs.read().await.get(&job_id).cloned();
        if let Some(progress) = progress {
          import_store::update(&state.db, job_id, runner, &progress).await;
        }
        // Unable to reach the database: without a heartbeat the job will be
        // found abandoned.
        if import_store::hand_back(&state.db, job_id, runner)
          .await
          .unwrap_or(true)
        {
          tracing::warn!(%job_id, error = ?job.error, "import interrupted; it will be continued");
          return false;
        }
      }
      job.status = if stuck {
        ImportJobStatus::Interrupted
      } else {
        ImportJobStatus::Error
      };
    }
  }
  // The write that matters: the one a restart cannot take back.
  import_store::update(&state.db, job_id, runner, &job).await != Standing::Lost
}

async fn resume(state: &AppState, resumed: Resumed) {
  let Resumed {
    id,
    user_id,
    job,
    params,
    archive_key,
    view_ids,
    plan_digest,
  } = resumed;
  let params = match serde_json::from_value(params) {
    Ok(params) => params,
    Err(error) => {
      // Left as it is; given up after a few more tries.
      tracing::warn!(job_id = %id, %error, "cannot read the parameters of an interrupted import");
      return;
    }
  };
  tracing::info!(job_id = %id, done = job.done, total = job.total, "continuing an interrupted import");
  let run = Run {
    job_id: id,
    user_id,
    params,
    planned: view_ids.map(|view_ids| Planned {
      view_ids,
      digest: plan_digest,
    }),
  };
  start(state.clone(), run, job, Archive::Saved(archive_key)).await;
}

/// Take over at most one interrupted import, close those nobody can continue,
/// and delete what they left in storage.
///
/// One at a time, because several imports starting together can swamp a small
/// server (see `REHOST_CONCURRENCY`).
pub(crate) async fn sweep(state: &AppState) {
  let running_here: Vec<Uuid> = state.import_jobs.read().await.keys().copied().collect();
  match import_store::take_over(&state.db, state.replicas.id, &running_here).await {
    Ok(Some(resumed)) => resume(state, resumed).await,
    Ok(None) => {}
    Err(error) => tracing::warn!(%error, "could not look for interrupted imports"),
  }
  let jobs = import_store::mark_abandoned(&state.db).await;
  if jobs > 0 {
    tracing::warn!(
      jobs,
      "marked import job(s) as interrupted: their server is gone"
    );
  }
  match import_store::leftover_archives(&state.db).await {
    Ok(leftovers) => {
      for (job_id, key) in leftovers {
        discard_archive(state, job_id, &key).await;
      }
    }
    Err(error) => tracing::warn!(%error, "could not look for leftover import archives"),
  }
}

/// [`sweep`] now and every 30 seconds.
pub(crate) fn spawn(state: AppState) {
  tokio::spawn(async move {
    let mut every = tokio::time::interval(Duration::from_secs(30));
    loop {
      every.tick().await;
      sweep(&state).await;
    }
  });
}

/// Hand this process's imports to whoever comes next, as it shuts down.
pub(crate) async fn hand_over(state: &AppState) {
  let runner = state.replicas.id;
  let jobs = state.import_jobs.read().await.clone();
  for (id, job) in &jobs {
    import_store::update(&state.db, *id, runner, job).await;
  }
  if let Err(error) = import_store::release(&state.db, runner).await {
    tracing::warn!(%error, "could not hand over running imports");
  }
}

#[cfg(test)]
#[path = "resume_pg_tests.rs"]
mod pg_tests;
