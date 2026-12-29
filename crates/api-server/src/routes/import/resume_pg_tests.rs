//! Imports that change hands between two api processes, on a real Postgres and
//! an in-memory object store.

use std::{
  collections::HashMap,
  sync::{Arc, Mutex},
};

use axum::{
  Router,
  extract::State as Extract,
  http::{Method, StatusCode, Uri},
};
use mica_app_core::replicas::Replicas;
use mica_interchange::{ZipEntry, build_zip};
use sqlx::PgPool;

use super::*;

/// One at a time: a sweep takes whatever it finds in the shared database, and
/// each test has an object store of its own.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

type Objects = Arc<Mutex<HashMap<String, Bytes>>>;

/// Objects whose key contains `broken` answer 500.
async fn object(
  Extract(objects): Extract<Objects>,
  method: Method,
  uri: Uri,
  body: Bytes,
) -> (StatusCode, Bytes) {
  let key = uri.path().to_string();
  if key.contains("broken") && method == Method::GET {
    return (StatusCode::INTERNAL_SERVER_ERROR, Bytes::new());
  }
  let mut objects = objects.lock().unwrap();
  match method {
    Method::PUT => {
      objects.insert(key, body);
      (StatusCode::OK, Bytes::new())
    }
    Method::DELETE => {
      objects.remove(&key);
      (StatusCode::NO_CONTENT, Bytes::new())
    }
    _ => match objects.get(&key) {
      Some(bytes) => (StatusCode::OK, bytes.clone()),
      None => (StatusCode::NOT_FOUND, Bytes::new()),
    },
  }
}

struct Fixture {
  a: AppState,
  b: AppState,
  objects: Objects,
  user: Uuid,
  _turn: tokio::sync::MutexGuard<'static, ()>,
}

impl Fixture {
  async fn new() -> Option<Self> {
    let url = mica_infra::test_database_url()?;
    let turn = ONE_AT_A_TIME.lock().await;
    let objects = Objects::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new()
      .fallback(object)
      .layer(axum::extract::DefaultBodyLimit::disable())
      .with_state(objects.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let process = async || {
      let id = Uuid::new_v4();
      let db = mica_infra::db::pool_options(id)
        .max_connections(4)
        .connect(&url)
        .await
        .unwrap();
      let mut config = mica_infra::AppConfig::from_env().unwrap();
      config.jwt_secret = "import-resume-test-secret-0123456789".into();
      config.environment = mica_infra::Environment::Test;
      let mut state = AppState::new(config, db, Arc::new(mica_infra::LogMailer));
      state.replicas = Arc::new(Replicas::new(id));
      state.storage = Some(Arc::new(mica_infra::S3Config {
        endpoint: endpoint.clone(),
        internal_endpoint: None,
        region: "us-east-1".into(),
        bucket: "test".into(),
        access_key: "k".into(),
        secret_key: "s".into(),
        presign_ttl_seconds: 600,
        max_upload_bytes: 1 << 20,
        public_base_url: None,
        force_path_style: true,
      }));
      state
    };
    let (a, b) = (process().await, process().await);
    mica_infra::run_migrations(&a.db).await.unwrap();
    let user = Uuid::new_v4();
    sqlx::query(
      "INSERT INTO users(id, email, display_name, password_hash) VALUES($1, $2, 'R', 'x')",
    )
    .bind(user)
    .bind(format!("{user}@resume.test"))
    .execute(&a.db)
    .await
    .unwrap();
    Some(Self {
      a,
      b,
      objects,
      user,
      _turn: turn,
    })
  }

  fn params(&self) -> ImportParams {
    serde_json::from_value(json!({ "name": "Resumed", "rehost_external": false })).unwrap()
  }

  /// What `start_import` does once the request has been checked.
  async fn start_on_a(&self, archive: Vec<u8>) -> Uuid {
    let id = Uuid::new_v4();
    let key = archive_key(&self.a, id);
    self.record(id, key.as_deref()).await;
    let run = Run {
      job_id: id,
      user_id: self.user,
      params: self.params(),
      planned: None,
    };
    let archive = Archive::Uploaded(archive.into(), key);
    start(self.a.clone(), run, new_job(), archive).await;
    id
  }

  async fn record(&self, id: Uuid, key: Option<&str>) {
    import_store::create(
      &self.a.db,
      id,
      self.user,
      self.a.replicas.id,
      &new_job(),
      import_store::Recipe {
        params: &serde_json::to_value(self.params()).unwrap(),
        archive_key: key,
      },
    )
    .await;
  }

  async fn job(&self, id: Uuid) -> ImportJob {
    import_store::get(&self.b.db, id, self.user).await.unwrap()
  }

  async fn runner(&self, id: Uuid) -> Option<Uuid> {
    sqlx::query_scalar("SELECT runner FROM import_jobs WHERE id = $1")
      .bind(id)
      .fetch_one(&self.b.db)
      .await
      .unwrap()
  }

  async fn until(&self, what: &str, id: Uuid, mut done: impl FnMut(&ImportJob) -> bool) {
    let wait = async {
      while !done(&self.job(id).await) {
        tokio::time::sleep(Duration::from_millis(20)).await;
      }
    };
    tokio::time::timeout(Duration::from_secs(40), wait)
      .await
      .unwrap_or_else(|_| panic!("never happened: {what}"));
  }

  async fn landed(&self) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM views WHERE created_by = $1")
      .bind(self.user)
      .fetch_one(&self.b.db)
      .await
      .unwrap()
  }

  async fn until_landed(&self, pages: i64) {
    tokio::time::timeout(Duration::from_secs(20), async {
      while self.landed().await < pages {
        tokio::time::sleep(Duration::from_millis(5)).await;
      }
    })
    .await
    .expect("the import never started writing");
  }

  /// `silent`: A looks as if it had stopped a while ago. Set again before each
  /// try, as A's heartbeat may come in between.
  async fn b_takes_over(&self, id: Uuid, silent: bool) {
    for _ in 0..20 {
      if silent {
        sqlx::query(
          "UPDATE import_jobs SET updated_at = now() - interval '2 minutes' WHERE id = $1",
        )
        .bind(id)
        .execute(&self.b.db)
        .await
        .unwrap();
      }
      sweep(&self.b).await;
      if self.runner(id).await == Some(self.b.replicas.id) {
        return;
      }
    }
    panic!("B never took the import over");
  }

  /// Every page once, in order, in one workspace, with nothing left behind.
  async fn assert_complete(&self, id: Uuid, pages: usize) {
    let job = self.job(id).await;
    assert_eq!(job.status, ImportJobStatus::Done, "{:?}", job.error);
    assert_eq!((job.done, job.total), (pages, pages));
    assert_eq!(
      job.skipped,
      ["unused.bin"],
      "what a page uses is not skipped"
    );
    let names: Vec<String> =
      sqlx::query_scalar("SELECT name FROM views WHERE workspace_id = $1 ORDER BY position")
        .bind(job.workspace_id)
        .fetch_all(&self.b.db)
        .await
        .unwrap();
    let expected: Vec<String> = (0..pages).map(|i| format!("p{i:04}")).collect();
    assert_eq!(names, expected);
    let (workspaces, documents): (i64, i64) = sqlx::query_as(
      "SELECT (SELECT count(*) FROM workspaces WHERE owner_id = $1), \
              (SELECT count(*) FROM documents WHERE created_by = $1)",
    )
    .bind(self.user)
    .fetch_one(&self.b.db)
    .await
    .unwrap();
    assert_eq!((workspaces, documents), (1, pages as i64));
    self.assert_archive_gone(id).await;
  }

  async fn assert_archive_gone(&self, id: Uuid) {
    let wait = async {
      loop {
        let key: Option<String> =
          sqlx::query_scalar("SELECT archive_key FROM import_jobs WHERE id = $1")
            .bind(id)
            .fetch_one(&self.b.db)
            .await
            .unwrap();
        if key.is_none() {
          break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
      }
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
      .await
      .expect("the saved archive was not deleted");
    let left = self
      .objects
      .lock()
      .unwrap()
      .keys()
      .cloned()
      .collect::<Vec<_>>();
    assert!(
      !left.iter().any(|k| k.contains(&id.to_string())),
      "{left:?}"
    );
  }

  async fn cleanup(self) {
    delete_user(&self.a.db, self.user).await;
  }
}

async fn delete_user(db: &PgPool, user: Uuid) {
  for sql in [
    "DELETE FROM import_jobs WHERE user_id = $1",
    "DELETE FROM workspaces WHERE owner_id = $1",
    "DELETE FROM users WHERE id = $1",
  ] {
    sqlx::query(sql).bind(user).execute(db).await.unwrap();
  }
}

fn new_job() -> ImportJob {
  ImportJob {
    status: ImportJobStatus::Running,
    total: 0,
    done: 0,
    workspace_id: None,
    error: None,
    skipped: Vec::new(),
    skipped_total: 0,
    image_failures: Vec::new(),
    image_failures_total: 0,
    cancel_requested: false,
  }
}

/// The first page uses the picture, so after a takeover only the replanning can
/// know that it is not a leftover.
fn archive(pages: usize) -> Vec<u8> {
  let file = |name: String, data: Vec<u8>| ZipEntry { name, data };
  let mut entries = vec![
    file(
      "used.png".into(),
      b"\x89PNG\r\n\x1a\nnot much of one".to_vec(),
    ),
    file("unused.bin".into(), vec![1, 2, 3]),
  ];
  entries.extend((0..pages).map(|i| {
    let picture = if i == 0 { "![](used.png)\n\n" } else { "" };
    file(
      format!("p{i:04}.md"),
      format!(
        "{picture}page {i}, next: [there](p{:04}.md)",
        (i + 1) % pages
      )
      .into_bytes(),
    )
  }));
  build_zip(&entries)
}

/// A goes silent, B takes over, and A turns out to be alive after all: the worst
/// case, where both hold the archive and want to write the same pages.
#[tokio::test]
async fn an_import_goes_on_elsewhere_while_the_old_process_still_runs() {
  let Some(f) = Fixture::new().await else {
    return;
  };
  const PAGES: usize = 600;
  let id = f.start_on_a(archive(PAGES)).await;
  f.until_landed(10).await;
  f.b_takes_over(id, true).await;
  assert!(
    f.landed().await < PAGES as i64,
    "too late to prove anything"
  );
  f.until("B finishes", id, |job| {
    job.status != ImportJobStatus::Running
  })
  .await;
  f.assert_complete(id, PAGES).await;
  tokio::time::timeout(Duration::from_secs(10), async {
    while f.a.import_jobs.read().await.contains_key(&id) {
      tokio::time::sleep(Duration::from_millis(20)).await;
    }
  })
  .await
  .expect("A never let go");
  assert_eq!(f.job(id).await.status, ImportJobStatus::Done);
  f.cleanup().await;
}

/// A clean shutdown: no minute's wait.
#[tokio::test]
async fn a_shutdown_hands_the_import_over_at_once() {
  let Some(f) = Fixture::new().await else {
    return;
  };
  const PAGES: usize = 400;
  let id = f.start_on_a(archive(PAGES)).await;
  // Without storage it can only be closed.
  let unsaved = Uuid::new_v4();
  f.record(unsaved, None).await;
  f.until_landed(10).await;
  hand_over(&f.a).await;
  assert_eq!(f.job(id).await.status, ImportJobStatus::Running);
  assert_eq!(f.job(unsaved).await.status, ImportJobStatus::Interrupted);
  f.b_takes_over(id, false).await;
  f.until("B finishes", id, |job| {
    job.status != ImportJobStatus::Running
  })
  .await;
  f.assert_complete(id, PAGES).await;
  f.cleanup().await;
}

/// Whatever cannot be continued ends, with a reason, instead of being tried
/// forever.
#[tokio::test]
async fn an_import_that_cannot_go_on_is_closed() {
  let Some(f) = Fixture::new().await else {
    return;
  };
  let [missing, broken, replanned, cancelled] = std::array::from_fn(|_| Uuid::new_v4());
  f.record(missing, Some("imports/missing.zip")).await;
  f.record(broken, Some(&format!("imports/broken-{broken}.zip")))
    .await;
  for id in [replanned, cancelled] {
    let key = archive_key(&f.a, id).unwrap();
    f.objects
      .lock()
      .unwrap()
      .insert(format!("/test/{key}"), archive(2).into());
    f.record(id, Some(&key)).await;
  }
  sqlx::query("UPDATE import_jobs SET view_ids = $2, plan_digest = 'other' WHERE id = $1")
    .bind(replanned)
    .bind([Uuid::new_v4(), Uuid::new_v4()])
    .execute(&f.a.db)
    .await
    .unwrap();
  import_store::request_cancel(&f.a.db, cancelled, f.user)
    .await
    .unwrap();
  hand_over(&f.a).await;

  let mut sweeps = 0;
  let all = [missing, broken, replanned, cancelled];
  loop {
    let mut open = 0;
    for id in all {
      open += i32::from(f.job(id).await.status == ImportJobStatus::Running);
    }
    if open == 0 {
      break;
    }
    assert!(sweeps < 200, "still {open} open");
    sweeps += 1;
    sweep(&f.b).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
  }
  let end = async |id| {
    let job = f.job(id).await;
    (job.status, job.error.unwrap_or_default())
  };
  let (status, why) = end(missing).await;
  assert_eq!(status, ImportJobStatus::Interrupted);
  assert!(why.contains("import it again"), "{why}");
  let (status, why) = end(replanned).await;
  assert_eq!(status, ImportJobStatus::Interrupted);
  assert!(why.contains("differently"), "{why}");
  assert_eq!(end(broken).await.0, ImportJobStatus::Error);
  assert_eq!(end(cancelled).await.0, ImportJobStatus::Cancelled);
  assert_eq!(f.landed().await, 0);
  for id in all {
    f.assert_archive_gone(id).await;
  }
  f.cleanup().await;
}
