//! Server-side workspace import: the client uploads an archive once and the
//! whole pipeline (unzip → plan → pages/assets/links) runs here in Rust —
//! no per-page HTTP round trips, no browser memory limits, survives the tab.
//!
//! The pure planning lives in the `mica-interchange` crate; this module only
//! executes the plan: create the workspace, insert pages (with pre-generated
//! view ids so links can target pages created later), upload referenced
//! assets, and rewire image refs and page links.

use axum::{
  Json,
  body::Bytes,
  extract::{Path, Query, State},
  http::HeaderMap,
};
use mica_app_core::{AppState, ImportJob, ImportJobStatus, import_store};
use mica_infra::{ApiError, ApiResult};
use mica_interchange::{ImportMode, ImportPlan, plan_import, read_zip, resolve_ref};
use mica_md::compat::import_markdown;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

pub(crate) mod resume;

use resume::{Archive, Run};

use crate::routes::auth::user_id_from_headers;
use crate::routes::documents::ensure_workspace_editor;
use crate::routes::files::{fetch_and_store_image_url, store_bytes};

/// Stored with the job (`import_jobs.params`), so that a later process, possibly
/// a newer version, can continue it: new fields need a default.
#[derive(Debug, Serialize, Deserialize)]
pub struct ImportParams {
  /// Workspace name when creating a new one (default "Imported").
  pub name: Option<String>,
  /// Force Notion adaptation (otherwise auto-detected from the contents).
  #[serde(default)]
  pub notion: bool,
  /// Import into this existing workspace instead of creating a new one.
  /// Tolerates a bare/empty query value (treated as absent).
  #[serde(default, deserialize_with = "empty_as_none")]
  pub workspace_id: Option<Uuid>,
  /// Import UNDER this folder (a view in [workspace_id]) instead of at the
  /// workspace root — top-level nodes become its children. Requires
  /// [workspace_id]; must reference a folder view. Empty value = absent.
  #[serde(default, deserialize_with = "empty_as_none")]
  pub parent_view_id: Option<Uuid>,
  /// How the archive's top level maps onto an existing destination:
  /// `auto` (default) — peel a single wrapper folder and spill its contents in,
  /// but wrap MULTIPLE loose roots under one container so they don't scatter;
  /// `spill` — force top-level entries directly into the destination (never
  /// wrap); `wrap` — force everything under one container named after the
  /// source. Only meaningful with [workspace_id]; a new workspace IS the
  /// container, so this is ignored there.
  #[serde(default)]
  pub container: ContainerMode,
  /// Re-host external `http(s)` image links into Mica storage during import
  /// (best-effort: a host this server can't reach keeps its link). Mirrors the
  /// client's "转存网络图片" toggle — the client passes its setting through.
  /// Defaults on: import is a one-time "bring this content in" operation, so
  /// making external images permanent is the expected default.
  #[serde(default = "default_true")]
  pub rehost_external: bool,
}

/// Stops an import from re-learning that a host is unreachable, once per image.
///
/// A CN-hosted server routinely cannot reach the CDNs a wiki links to. Each of
/// those fetches costs the full connect timeout, in series, and a documentation
/// archive tends to reference the SAME host hundreds of times — so the import
/// spends hours establishing one fact over and over.
///
/// After [Self::LIMIT] timeouts against one host, the rest of that host's images
/// are refused immediately. Only TIMEOUTS trip it: a 404 is about one image and
/// says nothing about the next, and a host that is merely slow still gets
/// [Self::LIMIT] honest attempts before being written off. A refused image keeps
/// its original link, exactly as a failed fetch would — the breaker changes how
/// long the failure takes to establish, never the outcome.
/// External image fetches in flight at once during an import.
///
/// Modest on purpose, twice over. These are someone else's servers, and an
/// import that opens fifty connections to one CDN is a bad citizen. And each
/// fetch is not just a download: it also writes to object storage and to the
/// database, which on a single-box deployment are the SAME machine — so this
/// number multiplies local IO, not merely outbound requests.
///
/// Was 8, chosen against the wall-of-timeouts case with an unstated assumption
/// that the server had headroom. On a 3.5 GB box also hosting its own object
/// store, Postgres and unrelated services, an import drove load average past 35
/// and took the machine off the network — twice. The measurement that settled
/// what it was: that archive peaked around 135 MB, so this was contention, not
/// memory. Halved rather than made configurable, per the note in `api.md` — a
/// default shown to be wrong gets a better default, not a knob.
const REHOST_CONCURRENCY: usize = 4;

/// Ceiling on an uploaded archive.
///
/// `read_zip` decompresses every entry into memory and the raw upload is still
/// held alongside it, so peak is roughly upload + inflated. Nothing bounded
/// that: an archive bigger than the server's free memory was not refused, it
/// took the process — and on a small box, the whole machine — down with it. A
/// request that cannot be served must fail as a request, not as an outage.
///
/// 256 MiB of UPLOAD sits far above real exports (a 1192-entry wiki is ~65 MiB
/// compressed) and far below what the smallest sane deployment can hold.
///
/// Two honest limits on this check:
///
/// - It measures the upload, not the inflation, so a deliberately crafted
///   archive that is small compressed and enormous expanded still gets through.
///   Catching that needs a walk of the central directory's uncompressed sizes
///   before inflating anything — worth doing, not done here.
/// - It would NOT have prevented the outage that prompted it: that archive was
///   ~65 MiB, nowhere near this. It closes a separate hole found while looking.
const MAX_ARCHIVE_UPLOAD_BYTES: usize = 256 * 1024 * 1024;

/// How many entries a job's `skipped` / `image_failures` lists carry.
///
/// These ride a polling endpoint, and a pathological archive (a node_modules
/// dump; a wiki whose every image points at one dead host) would otherwise ship
/// thousands of entries on every poll. The paired `_total` stays exact, so a
/// truncated list never understates the damage — showing 50 when 4000 were lost
/// would be worse than showing none.
const MAX_LISTED: usize = 50;

/// The head of [`MAX_LISTED`], cloned. Failures are already in page order, which
/// is the order the user will work through them in.
fn capped(failures: &[mica_app_core::ImageFailure]) -> Vec<mica_app_core::ImageFailure> {
  failures.iter().take(MAX_LISTED).cloned().collect()
}

#[derive(Default)]
struct HostBreaker {
  timeouts: std::collections::HashMap<String, u32>,
}

impl HostBreaker {
  /// Timeouts against one host before the rest of it is refused unattempted.
  const LIMIT: u32 = 2;

  fn host_of(url: &str) -> Option<String> {
    reqwest::Url::parse(url)
      .ok()
      .and_then(|u| u.host_str().map(str::to_string))
  }

  /// True when this host has already proved unreachable.
  fn is_open(&self, url: &str) -> bool {
    Self::host_of(url)
      .and_then(|h| self.timeouts.get(&h).copied())
      .is_some_and(|n| n >= Self::LIMIT)
  }

  /// Record an outcome. Anything that is not a timeout resets the host: one
  /// slow image among many good ones must not condemn the rest.
  fn record(&mut self, url: &str, error: &str) {
    let Some(host) = Self::host_of(url) else {
      return;
    };
    if error.contains("timed out") {
      *self.timeouts.entry(host).or_insert(0) += 1;
    } else {
      self.timeouts.remove(&host);
    }
  }
}

fn default_true() -> bool {
  true
}

#[cfg(test)]
mod tests {
  use super::*;

  fn running_job() -> ImportJob {
    ImportJob {
      status: ImportJobStatus::Running,
      total: 10,
      done: 3,
      workspace_id: None,
      error: None,
      skipped: Vec::new(),
      skipped_total: 0,
      image_failures: Vec::new(),
      image_failures_total: 0,
      cancel_requested: false,
    }
  }

  /// A cancelled run returns `Ok` — it stopped cleanly — so the FLAG has to
  /// decide the final status. If the result alone decided, a stopped import
  /// would report "done" and claim the archive is fully in.
  #[test]
  fn a_cancelled_run_is_not_reported_as_done() {
    let mut job = running_job();
    job.cancel_requested = true;

    let result: ApiResult<()> = Ok(());
    match result {
      Ok(()) if job.cancel_requested => job.status = ImportJobStatus::Cancelled,
      Ok(()) => job.status = ImportJobStatus::Done,
      Err(_) => job.status = ImportJobStatus::Error,
    }

    assert_eq!(job.status, ImportJobStatus::Cancelled);
    assert_eq!(job.done, 3, "the pages that landed are still reported");
  }

  #[test]
  fn an_untouched_run_still_completes_normally() {
    let mut job = running_job();

    let result: ApiResult<()> = Ok(());
    match result {
      Ok(()) if job.cancel_requested => job.status = ImportJobStatus::Cancelled,
      Ok(()) => job.status = ImportJobStatus::Done,
      Err(_) => job.status = ImportJobStatus::Error,
    }

    assert_eq!(job.status, ImportJobStatus::Done);
  }

  /// Cancelling only means something while the job is running: a finished import
  /// cannot be un-done by pressing cancel afterwards, and saying otherwise would
  /// promise a rollback that does not exist.
  #[test]
  fn cancelling_a_finished_job_changes_nothing() {
    for finished in [ImportJobStatus::Done, ImportJobStatus::Error] {
      let mut job = running_job();
      job.status = finished;

      if matches!(job.status, ImportJobStatus::Running) {
        job.cancel_requested = true;
      }

      assert!(
        !job.cancel_requested,
        "{finished:?} must not accept a cancel"
      );
      assert_eq!(job.status, finished, "status unchanged");
    }
  }

  /// Cancel is idempotent — the client may well send it twice while polling.
  #[test]
  fn cancelling_twice_is_the_same_as_once() {
    let mut job = running_job();
    for _ in 0..2 {
      if matches!(job.status, ImportJobStatus::Running) {
        job.cancel_requested = true;
      }
    }
    assert!(job.cancel_requested);
    assert_eq!(
      job.status,
      ImportJobStatus::Running,
      "cancel does not itself end the job"
    );
  }

  /// The skipped set is "what the archive carried that no page pointed at" —
  /// `plan.files` minus whatever got uploaded. Assets upload lazily, so that
  /// difference is exactly the silent drop the user could not otherwise see.
  #[test]
  fn skipped_is_planned_files_minus_uploaded_sorted() {
    let file_paths: std::collections::HashSet<String> =
      ["a/img.png", "b/leftover.csv", "c/used.png", "z/last.png"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let mut uploaded: std::collections::HashMap<String, (String, String)> =
      std::collections::HashMap::new();
    uploaded.insert("c/used.png".into(), ("id".into(), "url".into()));

    let mut skipped: Vec<String> = file_paths
      .iter()
      .filter(|p| !uploaded.contains_key(*p))
      .cloned()
      .collect();
    skipped.sort();

    // Sorted, because this rides a polling endpoint: HashSet order would
    // reshuffle the list between two polls of the same finished job.
    assert_eq!(skipped, ["a/img.png", "b/leftover.csv", "z/last.png"]);
    assert!(
      !skipped.iter().any(|p| p == "c/used.png"),
      "a referenced asset was imported, not skipped"
    );
  }

  /// A pathological archive must not ship thousands of paths on every poll — but
  /// the COUNT has to stay honest, or "50 skipped" hides that 4000 were dropped.
  #[test]
  fn skipped_list_is_capped_while_the_total_stays_true() {
    const MAX_LISTED: usize = 50;
    let mut skipped: Vec<String> = (0..4000).map(|i| format!("junk/{i:04}.bin")).collect();
    skipped.sort();
    let total = skipped.len();
    skipped.truncate(MAX_LISTED);

    assert_eq!(skipped.len(), MAX_LISTED);
    assert_eq!(total, 4000, "the reported total is the real one");
    assert_eq!(
      skipped[0], "junk/0000.bin",
      "truncation keeps the head, sorted"
    );
  }

  fn failure(url: &str) -> mica_app_core::ImageFailure {
    mica_app_core::ImageFailure {
      url: url.to_string(),
      page: "Some page".to_string(),
      document_id: Uuid::nil(),
      block_id: "block_1".to_string(),
      reason: "connection timed out".to_string(),
      attempted: true,
    }
  }

  /// Same bargain as `skipped`: cap what rides the polling endpoint, keep the
  /// count exact. A wiki whose every image points at one dead host produces one
  /// failure per occurrence, so this list is the one most likely to be enormous.
  #[test]
  fn the_failure_list_is_capped_while_the_count_stays_true() {
    let all: Vec<_> = (0..4000)
      .map(|i| failure(&format!("https://dead.example/{i}.png")))
      .collect();
    let listed = capped(&all);

    assert_eq!(listed.len(), MAX_LISTED);
    assert_eq!(all.len(), 4000, "the total the job reports is the real one");
    assert_eq!(
      listed[0].url, "https://dead.example/0.png",
      "the head is kept, so the list matches the order pages were imported in"
    );
  }

  /// Under the cap, nothing is dropped — the common case is a handful.
  #[test]
  fn a_short_failure_list_is_passed_through_whole() {
    let all = vec![
      failure("https://a.example/1.png"),
      failure("https://b/2.png"),
    ];
    assert_eq!(capped(&all), all);
  }

  /// The list is stored as jsonb and read back on the next poll, so a field that
  /// does not survive the round trip is a field the UI silently never sees.
  /// `attempted` in particular decides which of two different sentences the user
  /// is shown.
  #[test]
  fn a_failure_survives_the_json_round_trip() {
    let mut refused = failure("https://slow.example/x.png");
    refused.attempted = false;
    refused.reason = "host had already timed out repeatedly".to_string();

    let text = serde_json::to_string(&refused).unwrap();
    let back: mica_app_core::ImageFailure = serde_json::from_str(&text).unwrap();

    assert_eq!(back, refused);
    assert!(
      !back.attempted,
      "an unattempted refusal must not come back looking like a failed fetch"
    );
  }

  /// An archive whose assets were all used reports nothing — not an empty-ish
  /// "0 skipped" line the UI would then have to special-case.
  #[test]
  fn nothing_skipped_when_every_asset_was_referenced() {
    let file_paths: std::collections::HashSet<String> =
      ["only.png"].iter().map(|s| s.to_string()).collect();
    let mut uploaded: std::collections::HashMap<String, (String, String)> =
      std::collections::HashMap::new();
    uploaded.insert("only.png".into(), ("id".into(), "url".into()));

    let skipped: Vec<String> = file_paths
      .iter()
      .filter(|p| !uploaded.contains_key(*p))
      .cloned()
      .collect();

    assert!(skipped.is_empty());
  }

  const TIMED_OUT: &str = "bad request: could not fetch the image url: timed out — this \
                           server may have no route to that host";
  const NOT_FOUND: &str = "bad request: image url returned 404 Not Found";

  /// The case that cost hours: one unreachable CDN referenced by hundreds of
  /// images, each paying the full timeout in series.
  #[test]
  fn a_host_that_keeps_timing_out_is_written_off() {
    let mut b = HostBreaker::default();
    let url = "https://static.example.cn/a.png";
    assert!(!b.is_open(url), "nothing has failed yet");

    b.record(url, TIMED_OUT);
    assert!(!b.is_open(url), "one timeout could be a blip");
    b.record("https://static.example.cn/b.png", TIMED_OUT);

    assert!(
      b.is_open("https://static.example.cn/c.png"),
      "the rest of that host must be refused without being tried"
    );
  }

  /// A 404 is about ONE image. Letting it trip the breaker would abandon every
  /// other image on a host over a single dead link — and these arrive mixed
  /// together in real archives.
  #[test]
  fn a_404_says_nothing_about_the_next_image() {
    let mut b = HostBreaker::default();
    for path in ["a", "b", "c", "d"] {
      b.record(&format!("https://aijishu.example/{path}.png"), NOT_FOUND);
    }
    assert!(!b.is_open("https://aijishu.example/e.png"));
  }

  /// A slow host that eventually answers must not be condemned by the timeouts
  /// it accumulated on the way — otherwise one bad patch loses the rest.
  #[test]
  fn a_success_clears_the_earlier_timeouts() {
    let mut b = HostBreaker::default();
    b.record("https://slow.example/1.png", TIMED_OUT);
    b.record("https://slow.example/2.png", NOT_FOUND); // any non-timeout resets
    b.record("https://slow.example/3.png", TIMED_OUT);
    assert!(
      !b.is_open("https://slow.example/4.png"),
      "the counter restarted, so this host still has attempts left"
    );
  }

  /// Hosts are independent: one dead CDN must not silence a healthy one.
  #[test]
  fn one_dead_host_does_not_affect_another() {
    let mut b = HostBreaker::default();
    b.record("https://dead.example/1.png", TIMED_OUT);
    b.record("https://dead.example/2.png", TIMED_OUT);
    assert!(b.is_open("https://dead.example/3.png"));
    assert!(!b.is_open("https://alive.example/1.png"));
  }

  /// Anything unparseable is left to the fetch to reject — the breaker must not
  /// invent a host, and must never refuse something it cannot even name.
  #[test]
  fn a_url_with_no_host_is_never_refused() {
    let mut b = HostBreaker::default();
    b.record("not a url", TIMED_OUT);
    b.record("not a url", TIMED_OUT);
    assert!(!b.is_open("not a url"));
  }

  #[test]
  fn rehost_external_defaults_on_and_can_be_turned_off() {
    // Absent → on: import brings external images in unless the caller opts out.
    let d: ImportParams = serde_json::from_value(serde_json::json!({})).unwrap();
    assert!(
      d.rehost_external,
      "import re-hosts external images by default"
    );
    // The client mirrors its "转存网络图片" toggle through this flag.
    let off: ImportParams =
      serde_json::from_value(serde_json::json!({ "rehost_external": false })).unwrap();
    assert!(!off.rehost_external, "the client's toggle can turn it off");
  }
}

/// The wrap-vs-spill choice surfaced to the user in the import dialog. Default
/// `auto` mirrors AppFlowy/Anytype; `spill`/`wrap` are explicit overrides.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContainerMode {
  #[default]
  Auto,
  Spill,
  Wrap,
}

fn empty_as_none<'de, D>(deserializer: D) -> Result<Option<Uuid>, D::Error>
where
  D: serde::Deserializer<'de>,
{
  let raw: Option<String> = serde::Deserialize::deserialize(deserializer)?;
  match raw.as_deref() {
    None | Some("") => Ok(None),
    Some(v) => Uuid::parse_str(v)
      .map(Some)
      .map_err(serde::de::Error::custom),
  }
}

#[derive(Debug, Serialize)]
pub struct ImportStartResponse {
  pub job_id: Uuid,
}

/// `POST /api/workspaces/import` — body is the raw archive bytes.
pub async fn start_import(
  State(state): State<AppState>,
  headers: HeaderMap,
  Query(params): Query<ImportParams>,
  body: Bytes,
) -> ApiResult<Json<ImportStartResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  if body.is_empty() {
    return Err(ApiError::BadRequest("empty archive".to_string()));
  }
  // Refuse before decompressing, not while running out of memory doing it.
  if body.len() > MAX_ARCHIVE_UPLOAD_BYTES {
    return Err(ApiError::BadRequest(format!(
      "archive is {} MiB; this server accepts up to {} MiB — split it and import the parts \
       (they can go into the same workspace with workspace_id)",
      body.len() / (1024 * 1024),
      MAX_ARCHIVE_UPLOAD_BYTES / (1024 * 1024)
    )));
  }
  if let Some(ws) = params.workspace_id {
    ensure_workspace_editor(&state.db, ws, user_id).await?;
  }
  // Importing under a folder: it must be a folder view in the (required)
  // target workspace — pages can't be parented under a document.
  if let Some(parent) = params.parent_view_id {
    let Some(ws) = params.workspace_id else {
      return Err(ApiError::BadRequest(
        "parent_view_id requires workspace_id".to_string(),
      ));
    };
    super::documents::ensure_parent_accepts_children(&state.db, ws, parent).await?;
  }

  let job_id = Uuid::new_v4();
  let initial_job = ImportJob {
    status: ImportJobStatus::Running,
    total: 0,
    done: 0,
    workspace_id: params.workspace_id,
    error: None,
    skipped: Vec::new(),
    skipped_total: 0,
    image_failures: Vec::new(),
    image_failures_total: 0,
    cancel_requested: false,
  };
  let archive_key = resume::archive_key(&state, job_id);
  let stored_params =
    serde_json::to_value(&params).map_err(|e| ApiError::Internal(e.to_string()))?;
  import_store::create(
    &state.db,
    job_id,
    user_id,
    state.replicas.id,
    &initial_job,
    import_store::Recipe {
      params: &stored_params,
      archive_key: archive_key.as_deref(),
    },
  )
  .await;
  let run = Run {
    job_id,
    user_id,
    params,
    planned: None,
  };
  resume::start(
    state,
    run,
    initial_job,
    Archive::Uploaded(body, archive_key),
  )
  .await;

  Ok(Json(ImportStartResponse { job_id }))
}

/// Store a running import's progress every few seconds: it shows the others that
/// this process is alive, answers polls that reach them, and brings back a
/// cancel they were asked for.
pub(crate) async fn import_heartbeat(state: AppState, job_id: Uuid) {
  loop {
    tokio::time::sleep(import_store::HEARTBEAT).await;
    let Some(job) = state.import_jobs.read().await.get(&job_id).cloned() else {
      return;
    };
    use import_store::Standing;
    match import_store::update(&state.db, job_id, state.replicas.id, &job).await {
      Standing::Running => {}
      // Lost: stop as well, since another process is carrying it on.
      Standing::CancelRequested | Standing::Lost => {
        update_job(&state, job_id, |job| job.cancel_requested = true).await
      }
    }
  }
}

/// Mirror progress into `import_jobs`, but only every [`PERSIST_EVERY`] pages.
///
/// The in-memory map is the hot path — the loop writes it once per page, and
/// that is what the polling endpoint reads. The row exists so the record
/// survives a restart, and for THAT a stale `done` is fine: which pages landed
/// is read from the pages themselves when the import is continued. One UPDATE per
/// page would turn a 600-page archive into 600 write round-trips for a number
/// nobody reads in between.
const PERSIST_EVERY: usize = 25;

async fn persist_progress(state: &AppState, job_id: Uuid, done: usize) {
  if done.is_multiple_of(PERSIST_EVERY) {
    persist_now(state, job_id).await;
  }
}

async fn persist_now(state: &AppState, job_id: Uuid) {
  let snapshot = state.import_jobs.read().await.get(&job_id).cloned();
  if let Some(job) = snapshot {
    import_store::update(&state.db, job_id, state.replicas.id, &job).await;
  }
}

/// 404 when the job is recorded as another user's.
///
/// The in-memory map answered any signed-in caller holding a job id — status,
/// workspace id, skipped paths — and let them cancel it. The persisted row
/// (written when the job starts) knows the owner. A job with no row at all
/// (its best-effort insert failed) stays reachable, as before, rather than
/// becoming unreachable to its own owner.
async fn ensure_not_someone_elses_job(
  state: &AppState,
  job_id: Uuid,
  user_id: Uuid,
) -> ApiResult<()> {
  let owner: Option<Uuid> = sqlx::query_scalar("SELECT user_id FROM import_jobs WHERE id = $1")
    .bind(job_id)
    .fetch_optional(&state.db)
    .await?;
  match owner {
    Some(owner) if owner != user_id => Err(ApiError::NotFound),
    _ => Ok(()),
  }
}

/// `POST /api/import/jobs/{job_id}/cancel` — ask a running import to stop.
///
/// Sets a flag the import loop reads at its next page boundary; it does not abort
/// the task. Returns the job so the caller sees the state it is in, including how
/// many pages already landed.
///
/// Unzipping and planning happen before the loop starts and are not interruptible
/// — a cancel during those seconds takes effect when the first page is reached.
/// Idempotent: cancelling a finished job changes nothing.
pub async fn cancel_import_job(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(job_id): Path<Uuid>,
) -> ApiResult<Json<ImportJob>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_not_someone_elses_job(&state, job_id, user_id).await?;
  // Stored as well: the import may be running in another process.
  import_store::request_cancel(&state.db, job_id, user_id).await?;
  let mut jobs = state.import_jobs.write().await;
  if let Some(job) = jobs.get_mut(&job_id) {
    if matches!(job.status, ImportJobStatus::Running) {
      job.cancel_requested = true;
    }
    return Ok(Json(job.clone()));
  }
  drop(jobs);
  // Finished, or running elsewhere.
  import_store::get(&state.db, job_id, user_id)
    .await
    .map(Json)
    .ok_or(ApiError::NotFound)
}

/// `GET /api/import/jobs/{job_id}`
pub async fn import_job(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(job_id): Path<Uuid>,
) -> ApiResult<Json<ImportJob>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_not_someone_elses_job(&state, job_id, user_id).await?;
  if let Some(job) = state.import_jobs.read().await.get(&job_id).cloned() {
    return Ok(Json(job));
  }
  // Not in memory: another process is running it, this api restarted since the
  // import started, or the job finished long enough ago to have been dropped. Both used to be a 404,
  // which is how a client that reopened after a deploy lost the ability to say
  // ANYTHING about an import that had written half a workspace. Scoped to the
  // caller so a job id is not a lookup into someone else's history.
  import_store::get(&state.db, job_id, user_id)
    .await
    .map(Json)
    .ok_or(ApiError::NotFound)
}

/// `GET /api/import/jobs` — this user's recent imports, newest first.
///
/// The history the memory map could never hold. Notion, Outline and Slack all
/// keep long imports under Settings, and the reason is the same one that made
/// this table necessary: progress has to live somewhere the user can find
/// AGAIN, after closing the tab, after a restart, after a week.
pub async fn import_history(
  State(state): State<AppState>,
  headers: HeaderMap,
) -> ApiResult<Json<ImportHistoryResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  Ok(Json(ImportHistoryResponse {
    jobs: import_store::history(&state.db, user_id)
      .await
      .into_iter()
      .map(|(id, job, created_at)| ImportHistoryEntry {
        job_id: id,
        created_at,
        job,
      })
      .collect(),
  }))
}

/// Wrapped in an object rather than returned as a bare array, matching every
/// other list endpoint here (`{"views": …}`, `{"tokens": …}`). Consistency is
/// the whole reason: the client has one code path for list responses, and a
/// lone endpoint answering with a top-level array would need its own.
#[derive(Debug, serde::Serialize)]
pub struct ImportHistoryResponse {
  jobs: Vec<ImportHistoryEntry>,
}

#[derive(Debug, serde::Serialize)]
pub struct ImportHistoryEntry {
  job_id: Uuid,
  created_at: String,
  #[serde(flatten)]
  job: ImportJob,
}

async fn run_import(state: &AppState, run: &Run, body: Bytes) -> ApiResult<()> {
  let &Run {
    user_id,
    job_id,
    ref params,
    ..
  } = run;
  // Unzip + plan are CPU-bound — keep them off the async workers.
  let notion = params.notion;
  let mode = import_mode(params);
  let plan: ImportPlan = tokio::task::spawn_blocking(
    move || -> Result<ImportPlan, mica_interchange::zip::ZipReadError> {
      plan_import(read_zip(&body)?, notion, mode)
    },
  )
  .await
  .map_err(|e| ApiError::Internal(e.to_string()))?
  .map_err(|e| {
    ApiError::BadRequestCode("import_corrupt_archive", format!("corrupt archive: {e}"))
  })?;
  if plan.pages.is_empty() {
    // Coded, not merely messaged: this is the one import rejection the user can
    // actually act on (re-export from Notion as "Markdown & CSV" rather than
    // "HTML"), so the client has to recognise it and say so in their language
    // instead of echoing this English sentence into a red banner.
    return Err(ApiError::BadRequestCode(
      "import_no_markdown",
      "no markdown pages found in the archive".to_string(),
    ));
  }

  // Every page's view id is chosen up front so links can target pages that come
  // later in the plan (forward references included), and stored before the first
  // page, so that a restart can tell which ones have landed.
  let Placed {
    workspace_id,
    view_ids,
    landed,
    recorded,
    next,
  } = match &run.planned {
    None => place_new(state, run, &plan).await?,
    Some(planned) => place_resumed(state, run, planned, &plan).await?,
  };
  update_job(state, job_id, |job| {
    job.total = plan.pages.len();
    job.workspace_id = Some(workspace_id);
    job.done = next;
  })
  .await;

  // Top-level nodes (no parent in the plan) hang off the import target: the
  // given folder, or the workspace root when none.
  let root_parent = params.parent_view_id;
  let file_paths: std::collections::HashSet<String> = plan.files.keys().cloned().collect();
  let mut uploaded: std::collections::HashMap<String, (String, String)> =
    std::collections::HashMap::new();
  // External URLs re-hosted this import, keyed by url, so the same link shared
  // across pages is fetched once.
  let mut rehosted: std::collections::HashMap<String, (String, String)> =
    std::collections::HashMap::new();
  // The other half of that memo: urls this import has already established it
  // cannot bring in, as (reason, was it actually attempted).
  //
  // Needed for two things. It stops the page loop re-fetching a url the
  // pre-scan already failed on — a dead host linked from forty pages cost forty
  // more timeouts, in series, after the concurrent pass had already settled the
  // question. And it carries the reason to the failure record, so the list the
  // user sees says *why* rather than just *which*.
  let mut unfetched: std::collections::HashMap<String, (String, bool)> =
    std::collections::HashMap::new();
  // Archive entries some page points at; the rest is reported as skipped.
  let mut used: std::collections::HashSet<String> = std::collections::HashSet::new();
  // Every block left pointing at somebody else's server, with enough to fix it.
  // Carried over from before a restart, where only the capped list was stored.
  let (mut image_failures, unlisted_failures) = {
    let jobs = state.import_jobs.read().await;
    let job = jobs.get(&job_id).ok_or(ApiError::NotFound)?;
    let listed = job.image_failures.clone();
    let unlisted = job.image_failures_total.saturating_sub(listed.len());
    (listed, unlisted)
  };
  let client = crate::http_client::outbound_client();
  // The importer's display name: comment threads restored from our own
  // archives (manifest v3) are authored by the importing user, and a comment
  // by anyone else keeps an attribution line instead.
  let importer_name: String = sqlx::query_scalar("SELECT display_name FROM users WHERE id = $1")
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?
    .unwrap_or_default();

  // Fetch every external image BEFORE walking the pages, several at a time.
  //
  // The per-block path below is still the one that rewires a block, and it
  // still works alone — this pass only fills the cache it reads. Done here
  // because that path is deep inside two nested loops and strictly serial: an
  // archive with a few hundred external images spent the whole import waiting
  // on one request at a time. The scan costs a second parse of each page's
  // Markdown, which is CPU and bounded; the fetches are the network, and that
  // is where the time actually went.
  if params.rehost_external {
    // Returns false when the import was cancelled mid-prefetch.
    if !prefetch_external_images(
      state,
      job_id,
      workspace_id,
      user_id,
      wanted_external_urls(&plan.pages[next..], &file_paths),
      &mut rehosted,
      &mut unfetched,
    )
    .await?
    {
      return Ok(());
    }
  }

  for (idx, page) in plan.pages.iter().enumerate() {
    // Stop between pages when asked. Checked HERE rather than by aborting the
    // task, so we never stop with a document created but its content half
    // written. `done` already reflects the pages that landed, and nothing is
    // rolled back — see `ImportJob::cancel_requested`.
    if cancel_requested(state, job_id).await {
      return Ok(());
    }
    if idx < next {
      // Landed before a restart. What it uses still has to be known, or its
      // files would be reported as skipped.
      if !page.is_folder {
        let (_, payload) = page_payload(&plan, idx, &view_ids);
        let from = page.archive_path.as_deref().unwrap_or("");
        for block in payload.blocks.iter().filter(|b| b.kind == "image") {
          let url = block.data.get("url").and_then(|v| v.as_str());
          used.extend(url.and_then(|url| resolve_ref(from, url, &file_paths)));
        }
      }
      // Comments are written after the page, so the stop may have fallen between
      // the two.
      if idx >= recorded
        && let (Some(threads), Some(document_id)) = (&page.comments, landed.get(&view_ids[idx]))
        && !has_comments(&state.db, *document_id).await?
      {
        restore_comments(state, *document_id, user_id, &importer_name, threads).await;
      }
      continue;
    }
    // A folder is a pure container: just a view, no document/snapshot, no
    // markdown/asset processing (F2 round-trip — folders survive export→import).
    if page.is_folder {
      insert_folder(
        &state.db,
        (job_id, state.replicas.id),
        workspace_id,
        user_id,
        view_ids[idx],
        page.parent.map(|p| view_ids[p]).or(root_parent),
        &page.title,
        page.icon.as_deref(),
      )
      .await?;
      update_job(state, job_id, |job| job.done = idx + 1).await;
      persist_progress(state, job_id, idx + 1).await;
      continue;
    }
    let (root_block_id, mut payload) = page_payload(&plan, idx, &view_ids);
    let from = page.archive_path.as_deref().unwrap_or("");
    // Failures for THIS page, held until insert_page hands back the document id
    // they have to be addressed to. (url, block_id, reason, attempted)
    let mut page_failures: Vec<(String, String, String, bool)> = Vec::new();

    for block in &mut payload.blocks {
      // Image refs that resolve inside the archive: upload once, rewire to
      // Mica's {file_id, name} form. External http(s) links: re-host into our
      // storage too (best-effort) when `rehost_external` is on, else stay links.
      if block.kind == "image"
        && let Some(url) = block
          .data
          .get("url")
          .and_then(|v| v.as_str())
          .map(str::to_string)
      {
        if let Some(path) = resolve_ref(from, &url, &file_paths) {
          let entry = upload_archive_image(
            state,
            &client,
            workspace_id,
            user_id,
            &path,
            &plan.files[&path],
            &mut uploaded,
          )
          .await?;
          mica_interchange::attach_uploaded_image(&mut block.data, &entry.0, &entry.1);
          used.insert(path);
        } else if params.rehost_external
          && (url.starts_with("http://") || url.starts_with("https://"))
        {
          // Pull the external image into Mica so it can't rot. Server-side and
          // best-effort — a host this server can't reach (CN routing to
          // medium/imgur/…) just keeps its link, exactly as before. The client's
          // per-image re-host remains the fallback for those.
          match rehost_external_image(
            state,
            workspace_id,
            user_id,
            &url,
            &mut rehosted,
            &mut unfetched,
          )
          .await
          {
            Some(entry) => {
              mica_interchange::attach_uploaded_image(&mut block.data, &entry.0, &entry.1)
            }
            // Left as a link, and now said out loud. `document_id` is stamped
            // after insert_page below — the page does not exist yet.
            None => {
              let (reason, attempted) = unfetched
                .get(&url)
                .cloned()
                .unwrap_or_else(|| ("could not be fetched".to_string(), true));
              page_failures.push((url.clone(), block.id.clone(), reason, attempted));
            }
          }
        }
      }
    }

    // Relative .md links become internal page links — across EVERY inline mark
    // (paragraphs AND table cells), via interchange's single traversal entry.
    mica_interchange::for_each_inline_mark_mut(&mut payload, |mark| {
      let Some(obj) = mark.as_object_mut() else {
        return;
      };
      let Some(target) = obj
        .get("href")
        .and_then(|v| v.as_str())
        .and_then(|href| resolve_ref(from, href, &plan.md_paths))
        .and_then(|path| plan.page_by_path.get(&path))
      else {
        return;
      };
      obj.insert(
        "href".into(),
        json!(format!("mica://page/{}", view_ids[*target])),
      );
    });

    let document_id = insert_page(
      &state.db,
      (job_id, state.replicas.id),
      workspace_id,
      user_id,
      view_ids[idx],
      page.parent.map(|p| view_ids[p]).or(root_parent),
      &page.title,
      page.icon.as_deref(),
      &root_block_id,
      &payload,
    )
    .await?;

    // Comment threads from a native page (N2). Their anchors name block ids,
    // which only the native path keeps, so the planner hands them over only
    // with native blocks. A failure here costs the comments, not the page.
    if let Some(threads) = &page.comments {
      restore_comments(state, document_id, user_id, &importer_name, threads).await;
    }

    let any_failed = !page_failures.is_empty();
    for (url, block_id, reason, attempted) in page_failures {
      image_failures.push(mica_app_core::ImageFailure {
        url,
        page: page.title.clone(),
        document_id,
        block_id,
        reason,
        attempted,
      });
    }

    update_job(state, job_id, |job| {
      job.done = idx + 1;
      // Published as the import runs, not only at the end: a long archive
      // against a dead host should show the damage accumulating rather than
      // look clean until the last page lands.
      job.image_failures_total = unlisted_failures + image_failures.len();
      job.image_failures = capped(&image_failures);
    })
    .await;
    if any_failed {
      // Unlike the page itself, a failure is recorded nowhere else.
      persist_now(state, job_id).await;
    } else {
      persist_progress(state, job_id, idx + 1).await;
    }
  }

  // Whatever came in the archive that no page ended up pointing at. Assets are
  // uploaded only when a page references them, so the difference IS the set that silently didn't make it — an
  // export's leftovers, a Notion `.csv` next to a database page, a stray
  // screenshot. Without this the user cannot tell "imported everything" apart
  // from "imported most of it".
  {
    // Sorted so the list is stable between polls of the status endpoint;
    // HashSet iteration order would reshuffle it on every request.
    let mut skipped: Vec<String> = file_paths
      .iter()
      .filter(|p| !used.contains(*p))
      .cloned()
      .collect();
    skipped.sort();
    // Capped: this rides a polling endpoint, and a pathological archive (a
    // node_modules dump) would otherwise ship thousands of paths on every poll.
    // The client shows a count, so a truncated list still tells the truth about
    // how many — see `skipped_total`.
    update_job(state, job_id, |job| {
      job.skipped_total = skipped.len();
      skipped.truncate(MAX_LISTED);
      job.skipped = skipped;
    })
    .await;
  }
  Ok(())
}

/// Where an import writes, and how much of it is already there.
struct Placed {
  workspace_id: Uuid,
  view_ids: Vec<Uuid>,
  /// View → document, for the pages that exist already.
  landed: std::collections::HashMap<Uuid, Uuid>,
  /// Pages the stored progress knew about; a few more may have landed.
  recorded: usize,
  /// The first page still to be written.
  next: usize,
}

/// Settle on a workspace and the page ids, and store both together with it: a
/// restart either finds nothing done, or everything it needs to continue.
async fn place_new(state: &AppState, run: &Run, plan: &ImportPlan) -> ApiResult<Placed> {
  // A backup's own ids are kept where free (N4).
  let view_ids = restored_view_ids(&state.db, plan).await?;
  let mut tx = state.db.begin().await?;
  hold(&mut tx, (run.job_id, state.replicas.id)).await?;
  let workspace_id = match run.params.workspace_id {
    Some(id) => id,
    None => create_workspace(&mut tx, run.user_id, workspace_name(&run.params, plan)).await?,
  };
  // The page count and the workspace are also what make a stored job READABLE
  // ("137 of 592, into Notion 导入") from the start.
  sqlx::query(
    "UPDATE import_jobs SET workspace_id = $2, total = $3, view_ids = $4, plan_digest = $5 \
     WHERE id = $1",
  )
  .bind(run.job_id)
  .bind(workspace_id)
  .bind(plan.pages.len() as i32)
  .bind(&view_ids)
  .bind(resume::plan_digest(plan))
  .execute(&mut *tx)
  .await?;
  tx.commit().await?;
  Ok(Placed {
    workspace_id,
    view_ids,
    landed: Default::default(),
    recorded: 0,
    next: 0,
  })
}

/// Pick up where the process that started this import stopped.
async fn place_resumed(
  state: &AppState,
  run: &Run,
  planned: &resume::Planned,
  plan: &ImportPlan,
) -> ApiResult<Placed> {
  if planned.view_ids.len() != plan.pages.len()
    || planned.digest.as_deref() != Some(&resume::plan_digest(plan))
  {
    return Err(resume::cannot_resume(
      "the server was updated and now reads this archive differently; import it again",
    ));
  }
  let (workspace_id, recorded) = {
    let jobs = state.import_jobs.read().await;
    let job = jobs.get(&run.job_id).ok_or(ApiError::NotFound)?;
    (job.workspace_id, job.done)
  };
  let workspace_id = workspace_id
    .ok_or_else(|| resume::cannot_resume("the workspace being imported into was deleted"))?;
  // It may have been a while.
  ensure_workspace_editor(&state.db, workspace_id, run.user_id).await?;
  // In the trash counts as landed: importing a page again because someone threw
  // it away in the meantime would be wrong.
  let landed: std::collections::HashMap<Uuid, Uuid> =
    sqlx::query_as("SELECT id, object_id FROM views WHERE workspace_id = $1 AND id = ANY($2)")
      .bind(workspace_id)
      .bind(&planned.view_ids)
      .fetch_all(&state.db)
      .await?
      .into_iter()
      .collect();
  // Pages are written in order, so the last one there says how far it got.
  let next = planned
    .view_ids
    .iter()
    .rposition(|id| landed.contains_key(id))
    .map_or(0, |last| last + 1)
    .max(recorded)
    .min(plan.pages.len());
  Ok(Placed {
    workspace_id,
    view_ids: planned.view_ids.clone(),
    landed,
    recorded,
    next,
  })
}

/// Make this transaction count only if the job is still ours. A process that was
/// cut off for a minute may find its import continued elsewhere; without this
/// both would write pages.
async fn hold(
  tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
  (job_id, runner): (Uuid, Uuid),
) -> ApiResult<()> {
  if import_store::still_ours(&mut **tx, job_id, runner).await? {
    Ok(())
  } else {
    Err(ApiError::Conflict(
      "this import is being continued by another server".to_string(),
    ))
  }
}

/// A page's blocks and their root id. A page from our own export comes back from
/// its `.mica.json` blocks, not through a Markdown round trip (N1); everything
/// else is parsed. Either way its images and links still have to be connected.
fn page_payload(
  plan: &ImportPlan,
  idx: usize,
  view_ids: &[Uuid],
) -> (String, mica_md::DocumentSnapshotPayload) {
  let page = &plan.pages[idx];
  match mica_interchange::native_payload(plan, idx, &|i| view_ids[i].to_string()) {
    Some(mut native) => {
      mica_markdown::set_document_title(&mut native, &page.title);
      (native.root_block_id.clone(), native)
    }
    None => {
      let root_block_id = format!("block_{}", Uuid::new_v4().simple());
      let payload = page_seed(&page.markdown, &page.title, &root_block_id);
      (root_block_id, payload)
    }
  }
}

async fn restore_comments(
  state: &AppState,
  document_id: Uuid,
  user_id: Uuid,
  importer_name: &str,
  threads: &serde_json::Value,
) {
  if let Err(error) =
    mica_app_core::comments::import_threads(&state.db, document_id, user_id, importer_name, threads)
      .await
  {
    tracing::warn!(%document_id, ?error, "import: comment threads not restored");
  }
}

async fn has_comments(db: &PgPool, document_id: Uuid) -> ApiResult<bool> {
  Ok(
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM comment_threads WHERE document_id = $1)")
      .bind(document_id)
      .fetch_one(db)
      .await?,
  )
}

/// One view id per planned page. Restoring one of our own backups keeps each
/// page's original id when no view holds it (the source workspace was deleted,
/// or this is another instance), so `mica://page/<id>` links from other pages
/// and workspaces, bookmarks and open tabs find the page again (N4). An id
/// that is taken — the original still beside the restore, the same backup
/// imported twice — or is not a UUID (a local-mode backup) gets a fresh one,
/// as every import did before. Shares are keyed by document, which is always
/// new, so a restore never revives an old public link.
///
/// The check is a hint, not the authority: the `views` primary key is. Two
/// restores of one backup racing past this check make the second fail on
/// insert rather than share a page.
async fn restored_view_ids(db: &sqlx::PgPool, plan: &ImportPlan) -> ApiResult<Vec<Uuid>> {
  let wanted: Vec<Option<Uuid>> = mica_interchange::source_view_ids(plan)
    .into_iter()
    .map(|id| id.and_then(|id| Uuid::parse_str(&id).ok()))
    .collect();
  let candidates: Vec<Uuid> = wanted.iter().flatten().copied().collect();
  let taken: std::collections::HashSet<Uuid> = if candidates.is_empty() {
    Default::default()
  } else {
    sqlx::query_scalar("SELECT id FROM views WHERE id = ANY($1)")
      .bind(&candidates)
      .fetch_all(db)
      .await?
      .into_iter()
      .collect()
  };
  let mut used = std::collections::HashSet::new();
  Ok(
    wanted
      .into_iter()
      .map(|id| match id {
        Some(id) if !taken.contains(&id) && used.insert(id) => id,
        _ => Uuid::new_v4(),
      })
      .collect(),
  )
}

/// Destination decides the "container vs flatten" shape (see import-convention
/// research): into an existing workspace/folder the user picks `container`
/// (auto/spill/wrap; default auto peels a single wrapper & spills, wraps only
/// multiple loose roots); as a NEW workspace → the workspace IS the container,
/// so `container` is moot and a redundant single wrapper is collapsed. The
/// container fallback name is the client-supplied source name, else "Imported".
fn import_mode(params: &ImportParams) -> ImportMode {
  if params.workspace_id.is_some() {
    let fallback = params
      .name
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .unwrap_or("Imported")
      .to_string();
    match params.container {
      ContainerMode::Auto => ImportMode::Auto(fallback),
      ContainerMode::Spill => ImportMode::IntoLocation,
      ContainerMode::Wrap => ImportMode::IntoContainer(fallback),
    }
  } else {
    ImportMode::NewWorkspace
  }
}

async fn cancel_requested(state: &AppState, job_id: Uuid) -> bool {
  state
    .import_jobs
    .read()
    .await
    .get(&job_id)
    .is_some_and(|j| j.cancel_requested)
}

/// What a new workspace is called: the client's name (zip/folder) wins; else the
/// collapsed wrapper's name (Logseq: the stripped folder names the new
/// workspace); else "Imported".
fn workspace_name<'a>(params: &'a ImportParams, plan: &'a ImportPlan) -> &'a str {
  params
    .name
    .as_deref()
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .or(plan.wrapper_name.as_deref())
    .unwrap_or("Imported")
}

/// Mutate the job's bookkeeping under its lock. A no-op when the job row is
/// already gone (the map is pruned on completion).
async fn update_job<C>(state: &AppState, job_id: Uuid, mutate: C)
where
  C: FnOnce(&mut ImportJob),
{
  let mut jobs = state.import_jobs.write().await;
  if let Some(job) = jobs.get_mut(&job_id) {
    mutate(job);
  }
}

/// External http(s) image urls across these pages, deduplicated. Images that
/// resolve inside the archive are uploaded from its bytes; only real links go
/// over the network.
fn wanted_external_urls(
  pages: &[mica_interchange::PagePlan],
  file_paths: &std::collections::HashSet<String>,
) -> Vec<String> {
  let mut wanted = Vec::new();
  let mut seen = std::collections::HashSet::new();
  for page in pages.iter().filter(|p| !p.is_folder) {
    let from = page.archive_path.as_deref().unwrap_or("");
    for block in import_markdown(&page.markdown, "scan").blocks {
      if block.kind != "image" {
        continue;
      }
      let Some(url) = block.data.get("url").and_then(|v| v.as_str()) else {
        continue;
      };
      if resolve_ref(from, url, file_paths).is_some() {
        continue;
      }
      if (url.starts_with("http://") || url.starts_with("https://")) && seen.insert(url.to_string())
      {
        wanted.push(url.to_string());
      }
    }
  }
  wanted
}

/// Fetch every external image BEFORE walking the pages, several at a time.
///
/// The per-block path in the page loop is still the one that rewires a block,
/// and it still works alone — this pass only fills the cache it reads. Done here
/// because that path is deep inside two nested loops and strictly serial: an
/// archive with a few hundred external images spent the whole import waiting on
/// one request at a time. The scan costs a second parse of each page's Markdown,
/// which is CPU and bounded; the fetches are the network, and that is where the
/// time actually went.
///
/// Returns `false` when the import was cancelled between chunks.
async fn prefetch_external_images(
  state: &AppState,
  job_id: Uuid,
  workspace_id: Uuid,
  user_id: Uuid,
  wanted: Vec<String>,
  rehosted: &mut std::collections::HashMap<String, (String, String)>,
  unfetched: &mut std::collections::HashMap<String, (String, bool)>,
) -> ApiResult<bool> {
  if !wanted.is_empty() {
    tracing::info!(count = wanted.len(), "import: pre-fetching external images");
  }
  let mut breaker = HostBreaker::default();
  let mut refused = 0usize;
  for chunk in wanted.chunks(REHOST_CONCURRENCY) {
    if cancel_requested(state, job_id).await {
      return Ok(false);
    }
    // The breaker is consulted between chunks, so a dead host costs at most
    // one chunk of timeouts rather than one per image.
    let live: Vec<&String> = chunk.iter().filter(|u| !breaker.is_open(u)).collect();
    for url in chunk.iter().filter(|u| breaker.is_open(u)) {
      // Refused WITHOUT a request. Recorded with the same weight as a failed
      // fetch, because to the document there is no difference: the block is
      // still a link. This was the most invisible of the three outcomes —
      // nothing errored, it simply never happened, and it left only an
      // aggregate count in a log the user never reads.
      unfetched.insert(
        url.clone(),
        (
          "host had already timed out repeatedly, so this one was skipped without a request"
            .to_string(),
          false,
        ),
      );
    }
    refused += chunk.len() - live.len();
    let results = futures_util::future::join_all(live.into_iter().map(|url| async move {
      (
        url.clone(),
        fetch_and_store_image_url(state, workspace_id, user_id, url).await,
      )
    }))
    .await;
    for (url, result) in results {
      match result {
        Ok(record) => {
          rehosted.insert(url, (record.id.to_string(), record.original_name.clone()));
        }
        Err(error) => {
          let reason = error.to_string();
          breaker.record(&url, &reason);
          tracing::warn!(url = %strip_url_query(&url), error = %reason, "import: external image re-host failed; keeping link");
          unfetched.insert(url, (reason, true));
        }
      }
    }
  }
  if refused > 0 {
    // Said out loud, with the count: these images kept their links without
    // ever being tried, and an operator who does not know that will read the
    // import as having re-hosted everything it could.
    tracing::warn!(
      refused,
      "import: images skipped unattempted — their host had already timed out repeatedly; \
       they keep their original links (re-run `mica-cli rehost-images` from a network that \
       can reach them)"
    );
  }
  Ok(true)
}

/// Upload an archive-internal asset (memoized by path) and return its
/// `{file_id, name}` pair.
async fn upload_archive_image(
  state: &AppState,
  client: &reqwest::Client,
  workspace_id: Uuid,
  user_id: Uuid,
  path: &str,
  bytes: &[u8],
  uploaded: &mut std::collections::HashMap<String, (String, String)>,
) -> ApiResult<(String, String)> {
  if let Some(hit) = uploaded.get(path) {
    return Ok(hit.clone());
  }
  let base = path.rsplit('/').next().unwrap_or(path);
  let record = store_bytes(state, client, workspace_id, user_id, base, bytes).await?;
  let value = (record.id.to_string(), record.original_name.clone());
  uploaded.insert(path.to_string(), value.clone());
  Ok(value)
}

/// Re-host one external image (memoized). `None` means the block keeps its
/// link — either the pre-scan already established the url is unreachable
/// (do NOT try again: the pre-scan covers every external url in the archive,
/// so reaching here means the answer is known, and a dead host linked from
/// forty pages used to cost forty more timeouts in series after the question
/// was already settled), or this attempt itself failed.
async fn rehost_external_image(
  state: &AppState,
  workspace_id: Uuid,
  user_id: Uuid,
  url: &str,
  rehosted: &mut std::collections::HashMap<String, (String, String)>,
  unfetched: &mut std::collections::HashMap<String, (String, bool)>,
) -> Option<(String, String)> {
  if let Some(hit) = rehosted.get(url) {
    return Some(hit.clone());
  }
  if unfetched.contains_key(url) {
    return None;
  }
  match fetch_and_store_image_url(state, workspace_id, user_id, url).await {
    Ok(record) => {
      let value = (record.id.to_string(), record.original_name.clone());
      rehosted.insert(url.to_string(), value.clone());
      Some(value)
    }
    Err(error) => {
      let reason = error.to_string();
      tracing::warn!(url = %strip_url_query(url), error = %reason, "import: external image re-host failed; keeping link");
      unfetched.insert(url.to_string(), (reason, true));
      None
    }
  }
}

/// Strip query parameters and fragments from an external URL before logging so
/// presigned credentials / tokens in image URLs never leak into server logs.
fn strip_url_query(url: &str) -> &str {
  url.split(['?', '#']).next().unwrap_or(url)
}

async fn create_workspace(
  tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
  user_id: Uuid,
  name: &str,
) -> ApiResult<Uuid> {
  let workspace_id = sqlx::query_scalar::<_, Uuid>(
    r#"
      INSERT INTO workspaces (name, owner_id)
      VALUES ($1, $2)
      RETURNING id
    "#,
  )
  .bind(name)
  .bind(user_id)
  .fetch_one(&mut **tx)
  .await?;
  let next_pos = crate::routes::workspaces::next_member_position(&mut **tx, user_id).await?;
  sqlx::query(
    r#"
      INSERT INTO workspace_members (workspace_id, user_id, role, position)
      VALUES ($1, $2, 'owner', $3)
    "#,
  )
  .bind(workspace_id)
  .bind(user_id)
  .bind(next_pos)
  .execute(&mut **tx)
  .await?;
  Ok(workspace_id)
}

/// Insert a folder view (pure container) — no document, no snapshot. `object_id`
/// is a fresh unreferenced uuid to satisfy the NOT NULL column. Mirrors
/// [`documents::create_folder`], used by the import executor for folder pages.
#[allow(clippy::too_many_arguments)]
async fn insert_folder(
  db: &PgPool,
  claim: (Uuid, Uuid),
  workspace_id: Uuid,
  user_id: Uuid,
  view_id: Uuid,
  parent_view_id: Option<Uuid>,
  title: &str,
  icon: Option<&str>,
) -> ApiResult<()> {
  let title = title.trim();
  let title = if title.is_empty() { "Untitled" } else { title };
  let object_id = Uuid::new_v4();
  let position = Uuid::now_v7().to_string();
  let mut tx = db.begin().await?;
  hold(&mut tx, claim).await?;
  sqlx::query(
    r#"
      INSERT INTO views (
        id, workspace_id, parent_view_id, object_id, object_type, name, position, created_by, icon
      )
      VALUES ($1, $2, $3, $4, 'folder', $5, $6, $7, $8)
    "#,
  )
  .bind(view_id)
  .bind(workspace_id)
  .bind(parent_view_id)
  .bind(object_id)
  .bind(title)
  .bind(position)
  .bind(user_id)
  .bind(icon)
  .execute(&mut *tx)
  .await?;
  tx.commit().await?;
  Ok(())
}

/// The document seed for one planned page: its Markdown parsed into blocks,
/// with the page's own name on the root block.
///
/// The name goes INTO the document, not only into the `views.name` column beside
/// it, so an imported page knows what it is called by exactly the same rule as a
/// page created here and renamed — `docs/features/page-title-plan.md`. Folded into the
/// seed rather than written afterwards: it rides along in the initial state and
/// costs no update at all, which is what makes it compatible with §5.3's
/// "importing 400 pages must not mean 400 document writes".
///
/// A nameless entry gets no title and keeps falling back to the column, where
/// `insert_page` puts "Untitled" — a literal "Untitled" stored as the document's
/// own title would export as `# Untitled`.
///
/// Extracted so the rule is testable: `run_import` builds a page's payload here
/// and nowhere else, and the image rewiring downstream only edits blocks.
fn page_seed(markdown: &str, title: &str, root_block_id: &str) -> mica_md::DocumentSnapshotPayload {
  let mut payload = import_markdown(markdown, root_block_id);
  mica_markdown::set_document_title(&mut payload, title);
  payload
}

/// Insert one planned page: the transaction itself is shared with the two
/// document-creation routes ([`crate::routes::documents::insert_page`]); the
/// executor only preprocesses the title and keeps the pre-assigned view id.
#[allow(clippy::too_many_arguments)]
async fn insert_page(
  db: &PgPool,
  claim: (Uuid, Uuid),
  workspace_id: Uuid,
  user_id: Uuid,
  view_id: Uuid,
  parent_view_id: Option<Uuid>,
  title: &str,
  icon: Option<&str>,
  // Kept in the signature even though `payload` carries the same id: callers
  // pre-generate it to seed the page, and the argument documents that pairing.
  _root_block_id: &str,
  payload: &mica_md::DocumentSnapshotPayload,
  // Returns the DOCUMENT id, not the view id. They are different ids, and the
  // one the `rehost-image` endpoint takes — the one an image failure has to be
  // addressed to — is this one.
) -> ApiResult<Uuid> {
  let title = title.trim();
  let title = if title.is_empty() { "Untitled" } else { title };
  let mut tx = db.begin().await?;
  hold(&mut tx, claim).await?;
  let (document, _view) = crate::routes::documents::insert_page_tx(
    &mut tx,
    workspace_id,
    user_id,
    crate::routes::documents::InsertPage {
      view_id: Some(view_id),
      parent_view_id,
      name: title,
      icon,
      seed: payload.clone(),
      source: mica_core::ActivitySource::Import,
    },
  )
  .await?;
  tx.commit().await?;
  crate::metrics::METRICS.record_page_created(mica_core::ActivitySource::Import);
  Ok(document.id)
}

#[cfg(test)]
mod page_seed_tests {
  use super::page_seed;

  /// An imported page carries its name inside the document, the same way a
  /// renamed one does. Before this, every imported page depended on the
  /// `views.name` fallback, and a Mica archive re-exported from a fresh import
  /// got its title back from the column rather than from the document.
  #[test]
  fn an_imported_page_carries_its_name_in_the_document() {
    let seed = page_seed("正文。", "季度回顾", "root");
    assert_eq!(mica_markdown::document_title(&seed), Some("季度回顾"));
  }

  /// A nameless archive entry must NOT store a title. `insert_page` puts the
  /// literal "Untitled" in the column for these; storing that as the document's
  /// own title would make it export as `# Untitled` on a page nobody named.
  #[test]
  fn a_nameless_entry_stores_no_title_and_keeps_falling_back() {
    assert_eq!(
      mica_markdown::document_title(&page_seed("正文。", "", "root")),
      None
    );
    assert_eq!(
      mica_markdown::document_title(&page_seed("正文。", "  ", "root")),
      None
    );
  }

  /// The title lives on the root block beside `front_matter`, and a page's front
  /// matter comes from the file it was imported from — losing it here would
  /// silently drop every page property in the archive.
  #[test]
  fn front_matter_from_the_file_survives_the_title() {
    let seed = page_seed("---\ntags: [a]\n---\n\n正文。", "名字", "root");
    assert_eq!(mica_markdown::document_title(&seed), Some("名字"));
    let root = seed.blocks.iter().find(|b| b.id == "root").expect("root");
    assert_eq!(
      root.data.get("front_matter").and_then(|v| v.as_str()),
      Some("tags: [a]")
    );
  }

  /// The body is untouched: the title is metadata on the root, never a block.
  /// (Import already stripped a duplicated `# name` upstream, in `plan_import`.)
  #[test]
  fn the_title_does_not_become_a_block_in_the_body() {
    let seed = page_seed("正文。", "季度回顾", "root");
    assert!(
      !seed.blocks.iter().any(|b| b.text.contains("季度回顾")),
      "the title must not appear as content: {:?}",
      seed.blocks.iter().map(|b| &b.text).collect::<Vec<_>>()
    );
  }
}

#[cfg(test)]
mod import_job_persistence_tests {
  use super::PERSIST_EVERY;
  use mica_app_core::ImportJobStatus;

  /// The stored `status` column is a string, and every reader (the client, the
  /// CLI's `ImportJobView`, a human running psql) matches on it. A renamed
  /// variant would silently turn old rows into unparseable ones, so the wire
  /// spelling is pinned here rather than left to `#[serde(rename_all)]`.
  #[test]
  fn every_status_has_a_stable_spelling() {
    for (status, text) in [
      (ImportJobStatus::Running, "running"),
      (ImportJobStatus::Done, "done"),
      (ImportJobStatus::Error, "error"),
      (ImportJobStatus::Cancelled, "cancelled"),
      (ImportJobStatus::Interrupted, "interrupted"),
    ] {
      assert_eq!(status.as_str(), text);
      assert_eq!(ImportJobStatus::parse(text), Some(status));
    }
  }

  /// A row written by a NEWER server must not come back as a crash or as the
  /// wrong state on an older one — an unknown status reads as absent, and the
  /// caller falls back to "no record", not to "done".
  #[test]
  fn an_unknown_status_is_not_guessed_at() {
    assert_eq!(ImportJobStatus::parse("teleported"), None);
    assert_eq!(ImportJobStatus::parse(""), None);
    assert_eq!(ImportJobStatus::parse("RUNNING"), None);
  }

  /// Interrupted is its own state, not a synonym. The whole reason migration
  /// 0023 exists is that a restart needs an answer that is neither "still
  /// going" (a progress bar with nothing behind it) nor "failed" (the imported
  /// pages are real and staying).
  #[test]
  fn interrupted_is_distinct_from_error_and_cancelled() {
    assert_ne!(ImportJobStatus::Interrupted, ImportJobStatus::Error);
    assert_ne!(ImportJobStatus::Interrupted, ImportJobStatus::Cancelled);
    assert_ne!(ImportJobStatus::Interrupted, ImportJobStatus::Running);
  }

  /// The throttle must not be 1 (an UPDATE per page — 600 round-trips for a
  /// 600-page archive) nor so coarse that an interrupted import reports a
  /// wildly stale count.
  #[test]
  fn the_progress_throttle_stays_in_a_sane_band() {
    assert!(
      (5..=100).contains(&PERSIST_EVERY),
      "PERSIST_EVERY = {PERSIST_EVERY}: one write per page is a round-trip storm, \
       and hundreds of pages between checkpoints makes a stored job a lie"
    );
  }
}

/// The half `plan_import`'s own tests cannot reach: that what the planner
/// produces actually LANDS in `views`.
///
/// Written the day after the planner learned manifest v2 (`icon`), because the
/// two `INSERT`s were only ever compile-checked — and a bound column that never
/// runs is exactly the "it compiles" / "it works" gap this repo keeps paying
/// for. Skips (loudly, in CI) without DATABASE_URL, like the other `_pg` mods.
#[cfg(test)]
mod import_pg {
  use super::*;
  use mica_interchange::{TreeNode, ZipFileEntry, build_markdown_tree_zip, plan_import};
  use std::collections::HashMap;

  /// The claim of an import without a stored job, which nobody can take over.
  const UNRECORDED: (Uuid, Uuid) = (Uuid::nil(), Uuid::nil());

  async fn pool() -> Option<PgPool> {
    let url = mica_infra::test_database_url()?;
    Some(
      PgPool::connect(&url)
        .await
        .expect("DATABASE_URL is set but the connection failed"),
    )
  }

  async fn seed_workspace(db: &PgPool) -> (Uuid, Uuid) {
    let user = Uuid::new_v4();
    let ws = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,email,display_name,password_hash) VALUES($1,$2,'T','x')")
      .bind(user)
      .bind(format!("{user}@import.test"))
      .execute(db)
      .await
      .unwrap();
    sqlx::query("INSERT INTO workspaces(id,name,owner_id) VALUES($1,'W',$2)")
      .bind(ws)
      .bind(user)
      .execute(db)
      .await
      .unwrap();
    (ws, user)
  }

  fn node(
    id: &str,
    parent: Option<&str>,
    pos: &str,
    name: &str,
    ty: &str,
    icon: Option<&str>,
  ) -> TreeNode {
    TreeNode {
      id: id.to_string(),
      parent_id: parent.map(str::to_string),
      position: pos.to_string(),
      name: name.to_string(),
      object_type: ty.to_string(),
      object_id: format!("obj-{id}"),
      icon: icon.map(str::to_string),
    }
  }

  /// Export a small tree, import it for real, and read `views` back.
  ///
  /// Asserts two things at once because they share the whole setup:
  ///
  /// 1. **`icon` survives.** The planner half is pinned in `mica-interchange`;
  ///    this pins that the executor writes it.
  /// 2. **Sibling ORDER survives without importing `position`.** The importer
  ///    stamps its own `Uuid::now_v7()` per page in creation order, and creation
  ///    order is the manifest's pre-order — so the manifest's `position` may
  ///    already be redundant. That "may" is the point: three siblings created in
  ///    one burst land in the same millisecond, so this also answers whether
  ///    `now_v7` is monotonic there. If it is not, this test fails and the
  ///    manifest's `position` has to be read after all.
  #[tokio::test]
  async fn manifest_v2_icons_and_sibling_order_reach_the_views_table() {
    let Some(db) = pool().await else { return };
    let (ws, user) = seed_workspace(&db).await;

    let nodes = vec![
      node("f1", None, "0000000010", "归档", "folder", Some("📁")),
      node(
        "p1",
        Some("f1"),
        "0000000010",
        "一月",
        "document",
        Some("😃"),
      ),
      node("p2", Some("f1"), "0000000020", "二月", "document", None),
      node(
        "p3",
        Some("f1"),
        "0000000030",
        "三月",
        "document",
        Some("🎯"),
      ),
    ];
    let mut payloads = HashMap::new();
    for id in ["p1", "p2", "p3"] {
      payloads.insert(
        format!("obj-{id}"),
        mica_md::compat::import_markdown("正文。", "root"),
      );
    }
    let raw: Vec<ZipFileEntry> = build_markdown_tree_zip(&nodes, None, &payloads, &HashMap::new())
      .into_iter()
      .map(|z| ZipFileEntry {
        name: z.name,
        bytes: z.data,
      })
      .collect();
    let plan = plan_import(raw, false, ImportMode::AsIs).unwrap();

    // The executor's loop, minus the asset/link rewiring this test is not about.
    let view_ids: Vec<Uuid> = plan.pages.iter().map(|_| Uuid::new_v4()).collect();
    for (idx, page) in plan.pages.iter().enumerate() {
      let parent = page.parent.map(|p| view_ids[p]);
      if page.is_folder {
        insert_folder(
          &db,
          UNRECORDED,
          ws,
          user,
          view_ids[idx],
          parent,
          &page.title,
          page.icon.as_deref(),
        )
        .await
        .unwrap();
        continue;
      }
      let root_block_id = format!("block_{}", Uuid::new_v4().simple());
      let payload = page_seed(&page.markdown, &page.title, &root_block_id);
      insert_page(
        &db,
        UNRECORDED,
        ws,
        user,
        view_ids[idx],
        parent,
        &page.title,
        page.icon.as_deref(),
        &root_block_id,
        &payload,
      )
      .await
      .unwrap();
    }

    let rows: Vec<(String, Option<String>, String)> = sqlx::query_as(
      "SELECT name, icon, position FROM views WHERE workspace_id = $1 ORDER BY position",
    )
    .bind(ws)
    .fetch_all(&db)
    .await
    .unwrap();

    let icon_of = |n: &str| {
      rows
        .iter()
        .find(|r| r.0 == n)
        .unwrap_or_else(|| panic!("{n} missing"))
        .1
        .clone()
    };
    assert_eq!(
      icon_of("归档").as_deref(),
      Some("📁"),
      "folder icon reached the row"
    );
    assert_eq!(
      icon_of("一月").as_deref(),
      Some("😃"),
      "document icon reached the row"
    );
    assert_eq!(
      icon_of("二月"),
      None,
      "no icon stays NULL, not an empty string"
    );
    assert_eq!(icon_of("三月").as_deref(), Some("🎯"));

    let order: Vec<&str> = rows
      .iter()
      .map(|r| r.0.as_str())
      .filter(|n| *n != "归档")
      .collect();
    assert_eq!(
      order,
      ["一月", "二月", "三月"],
      "siblings kept the manifest's order without the importer reading `position`"
    );
  }

  /// C2 (review 2026-10-21), on the executor itself: `start_import` checks the
  /// target folder once and the import then runs for minutes. Trash the folder
  /// in between and every later page used to land under it — live rows under a
  /// deleted parent, CASCADE-deleted with the bin, their `documents` rows left
  /// behind. Now the write itself is refused, as a conflict, and the page's
  /// transaction takes its `documents` row down with it.
  /// N4: a restored page keeps the view id it was exported with when that id
  /// is free, and gets a fresh one when it is still taken or not a UUID.
  #[tokio::test]
  async fn a_restore_keeps_free_view_ids_and_renews_taken_ones() {
    let Some(db) = pool().await else { return };
    let (ws, user) = seed_workspace(&db).await;
    let free = Uuid::new_v4();
    let taken = Uuid::new_v4();
    insert_folder(&db, UNRECORDED, ws, user, taken, None, "原件", None)
      .await
      .unwrap();
    let (free_s, taken_s) = (free.to_string(), taken.to_string());
    let nodes = vec![
      node(&free_s, None, "0000000010", "空闲", "document", None),
      node(&taken_s, None, "0000000020", "占用", "document", None),
      node("view_local", None, "0000000030", "本地", "document", None),
    ];
    let mut payloads = HashMap::new();
    for n in &nodes {
      payloads.insert(
        n.object_id.clone(),
        mica_md::compat::import_markdown("正文。", "root"),
      );
    }
    let raw: Vec<ZipFileEntry> = build_markdown_tree_zip(&nodes, None, &payloads, &HashMap::new())
      .into_iter()
      .map(|z| ZipFileEntry {
        name: z.name,
        bytes: z.data,
      })
      .collect();
    let plan = plan_import(raw, false, ImportMode::AsIs).unwrap();
    let ids = restored_view_ids(&db, &plan).await.unwrap();
    let id_of = |title: &str| ids[plan.pages.iter().position(|p| p.title == title).unwrap()];
    assert_eq!(id_of("空闲"), free);
    assert_ne!(id_of("占用"), taken);
    assert_ne!(id_of("本地").to_string(), "view_local");
  }

  #[tokio::test]
  async fn a_target_folder_trashed_mid_import_stops_the_writes() {
    use axum::response::IntoResponse;
    let Some(db) = pool().await else { return };
    let (ws, user) = seed_workspace(&db).await;
    let folder = Uuid::new_v4();
    insert_folder(&db, UNRECORDED, ws, user, folder, None, "目标", None)
      .await
      .unwrap();
    // The request-time check passes …
    crate::routes::documents::ensure_parent_accepts_children(&db, ws, folder)
      .await
      .unwrap();
    // … then someone trashes the folder while the import is still running.
    sqlx::query("UPDATE views SET is_deleted = true WHERE id = $1")
      .bind(folder)
      .execute(&db)
      .await
      .unwrap();

    let root_block_id = format!("block_{}", Uuid::new_v4().simple());
    let payload = page_seed("正文。", "后来的页", &root_block_id);
    let page = insert_page(
      &db,
      UNRECORDED,
      ws,
      user,
      Uuid::new_v4(),
      Some(folder),
      "后来的页",
      None,
      &root_block_id,
      &payload,
    )
    .await
    .expect_err("a page must not land under a folder that is in the bin");
    assert_eq!(
      page.into_response().status(),
      axum::http::StatusCode::CONFLICT
    );
    let sub = insert_folder(
      &db,
      UNRECORDED,
      ws,
      user,
      Uuid::new_v4(),
      Some(folder),
      "子",
      None,
    )
    .await
    .expect_err("nor may a folder");
    assert_eq!(
      sub.into_response().status(),
      axum::http::StatusCode::CONFLICT
    );

    let documents: i64 =
      sqlx::query_scalar("SELECT count(*) FROM documents WHERE workspace_id = $1")
        .bind(ws)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(
      documents, 0,
      "the refused page's documents row rolled back with it"
    );
    let live_children: i64 = sqlx::query_scalar(
      "SELECT count(*) FROM views WHERE parent_view_id = $1 AND is_deleted = false",
    )
    .bind(folder)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(live_children, 0);
  }
}
