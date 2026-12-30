//! Two api processes on one real Postgres, each with its own pool, rooms and
//! listener. What happens in one has to reach the other.

use std::{sync::Arc, time::Duration};

use mica_app_core::{
  AppState, ImportJob, ImportJobStatus, PresenceEntry, RoomMessage, import_store,
  replicas::{ReplicaNote, Replicas},
};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgConnectOptions};
use tokio::sync::broadcast::Receiver;
use uuid::Uuid;

async fn replica(url: &str) -> AppState {
  let id = Uuid::new_v4();
  let options: PgConnectOptions = url.parse().unwrap();
  let db = mica_infra::db::pool_options(id)
    .max_connections(4)
    // Lets a test find this replica's listener among the others.
    .connect_with(options.application_name(&id.to_string()))
    .await
    .unwrap();
  let mut config = mica_infra::AppConfig::from_env().unwrap();
  config.jwt_secret = "replicas-pg-test-secret-0123456789".into();
  config.environment = mica_infra::Environment::Test;
  let mut state = AppState::new(config, db, Arc::new(mica_infra::LogMailer));
  state.replicas = Arc::new(Replicas::new(id));
  super::spawn(state.clone());
  state
}

struct Fixture {
  a: AppState,
  b: AppState,
  user: Uuid,
  ws: Uuid,
  doc: Uuid,
}

impl Fixture {
  async fn new() -> Option<Self> {
    let url = mica_infra::test_database_url()?;
    let setup = PgPool::connect(&url).await.unwrap();
    mica_infra::run_migrations(&setup).await.unwrap();
    let (user, ws, doc) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    sqlx::query(
      "INSERT INTO users(id, email, display_name, password_hash) VALUES($1, $2, 'R', 'x')",
    )
    .bind(user)
    .bind(format!("{user}@replicas.test"))
    .execute(&setup)
    .await
    .unwrap();
    sqlx::query("INSERT INTO workspaces(id, name, owner_id) VALUES($1, 'R', $2)")
      .bind(ws)
      .bind(user)
      .execute(&setup)
      .await
      .unwrap();
    sqlx::query(
      "INSERT INTO documents(id, workspace_id, root_block_id, created_by) \
       VALUES($1, $2, 'root', $3)",
    )
    .bind(doc)
    .bind(ws)
    .bind(user)
    .execute(&setup)
    .await
    .unwrap();
    let (a, b) = (replica(&url).await, replica(&url).await);
    let fixture = Self {
      a,
      b,
      user,
      ws,
      doc,
    };
    fixture.wait_until_connected().await;
    Some(fixture)
  }

  /// Both listeners are up once each has shown the other a cursor.
  async fn wait_until_connected(&self) {
    let probe = Uuid::new_v4();
    let (room_a, room_b) = (self.a.hub.join(probe), self.b.hub.join(probe));
    tokio::time::timeout(Duration::from_secs(30), async {
      while room_a.presences().is_empty() || room_b.presences().is_empty() {
        for state in [&self.a, &self.b] {
          super::notify(
            state,
            vec![ReplicaNote::Alive, cursor(probe, state.replicas.id, 0)],
          )
          .await
          .unwrap();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
      }
    })
    .await
    .expect("the replicas never met");
  }

  async fn store_update(&self, state: &AppState, payload: &[u8]) -> i64 {
    sqlx::query_scalar(
      "INSERT INTO workspace_updates(workspace_id, document_id, actor_id, payload) \
       VALUES($1, $2, $3, $4) RETURNING rid",
    )
    .bind(self.ws)
    .bind(self.doc)
    .bind(self.user)
    .bind(payload)
    .fetch_one(&state.db)
    .await
    .unwrap()
  }

  async fn cleanup(self) {
    for sql in [
      "DELETE FROM workspaces WHERE owner_id = $1",
      "DELETE FROM users WHERE id = $1",
    ] {
      sqlx::query(sql)
        .bind(self.user)
        .execute(&self.a.db)
        .await
        .unwrap();
    }
  }
}

fn cursor(document_id: Uuid, connection_id: Uuid, x: i32) -> ReplicaNote {
  ReplicaNote::Here {
    document_id,
    connection_id,
    user_id: Uuid::nil(),
    data: json!({ "x": x }),
  }
}

async fn next(events: &mut Receiver<RoomMessage>) -> RoomMessage {
  tokio::time::timeout(Duration::from_secs(10), events.recv())
    .await
    .expect("nothing arrived")
    .unwrap()
}

async fn next_json(events: &mut Receiver<RoomMessage>) -> Value {
  serde_json::from_str(&next(events).await.text).unwrap()
}

/// An update of any size reaches the other process, and does not come back to
/// the one that stored it (its own sockets already have it).
#[tokio::test]
async fn an_update_reaches_the_other_replica_once() {
  let Some(f) = Fixture::new().await else {
    return;
  };
  let (room_a, room_b) = (f.a.hub.join(f.doc), f.b.hub.join(f.doc));
  let (mut at_a, mut at_b) = (room_a.subscribe(), room_b.subscribe());

  let large = vec![7u8; 200_000];
  for payload in [b"small".as_slice(), &large] {
    let rid = f.store_update(&f.a, payload).await;
    let event = next_json(&mut at_b).await;
    assert_eq!(event["type"], "sync.update");
    assert_eq!(event["rid"], rid);
    assert_eq!(event["document_id"], json!(f.doc));
    use base64::Engine as _;
    let sent = base64::engine::general_purpose::STANDARD
      .decode(event["update"].as_str().unwrap())
      .unwrap();
    assert_eq!(sent, payload);
  }

  // B's own write is the next thing A hears: its two never came back to it.
  let rid = f.store_update(&f.b, b"from b").await;
  assert_eq!(next_json(&mut at_a).await["rid"], rid);
  f.cleanup().await;
}

/// Every process connects links after a change to the pages, and an open editor of any of
/// them sees it.
#[tokio::test]
async fn a_link_is_connected_when_its_page_appears() {
  let Some(f) = Fixture::new().await else {
    return;
  };
  let view = |name: &'static str, id: Uuid, doc: Uuid| {
    sqlx::query(
      "INSERT INTO views(id, workspace_id, object_id, object_type, name, position, created_by) \
       VALUES($1, $2, $3, 'document', $4, '1', $5)",
    )
    .bind(id)
    .bind(f.ws)
    .bind(doc)
    .bind(name)
    .bind(f.user)
    .execute(&f.a.db)
  };
  view("Home", Uuid::new_v4(), f.doc).await.unwrap();
  let mut tx = f.a.db.begin().await.unwrap();
  let seed = mica_md::compat::import_markdown("[s](./Setup.md)", "root");
  mica_app_core::sync::seed_base_tx(&mut tx, f.doc, seed)
    .await
    .unwrap();
  tx.commit().await.unwrap();

  let (room_a, room_b) = (f.a.hub.join(f.doc), f.b.hub.join(f.doc));
  let (mut at_a, mut at_b) = (room_a.subscribe(), room_b.subscribe());
  let setup = Uuid::new_v4();
  view("Setup", setup, Uuid::new_v4()).await.unwrap();
  let event = next_json(&mut at_a).await;
  assert_eq!(event["type"], "sync.update");
  assert_eq!(next_json(&mut at_b).await["rid"], event["rid"]);
  let payload = mica_app_core::store::current_payload(&f.a.db, f.doc)
    .await
    .unwrap()
    .unwrap();
  assert_eq!(
    mica_md::compat::export_markdown(&payload).unwrap(),
    format!("[s](/page/{setup})")
  );
  f.cleanup().await;
}

#[tokio::test]
async fn an_encrypted_update_reaches_the_other_replica() {
  let Some(f) = Fixture::new().await else {
    return;
  };
  let room = f.b.hub.join(f.doc);
  let mut events = room.subscribe();
  let op = Uuid::new_v4();
  let rid: i64 = sqlx::query_scalar(
    "INSERT INTO e2ee_document_updates(workspace_id, document_id, actor_id, key_epoch, \
       client_op_id, ciphertext, byte_size) VALUES($1, $2, $3, 2, $4, 'abc', 3) RETURNING rid",
  )
  .bind(f.ws)
  .bind(f.doc)
  .bind(f.user)
  .bind(op)
  .fetch_one(&f.a.db)
  .await
  .unwrap();
  assert_eq!(
    next_json(&mut events).await,
    json!({
      "type": "e2ee.update",
      "document_id": f.doc,
      "rid": rid,
      "actor_id": f.user,
      "key_epoch": 2,
      "client_op_id": op,
      "ciphertext": "YWJj",
    })
  );
  f.cleanup().await;
}

/// A row that was folded away before it could be read, and a listener that was
/// cut off: both end in "catch up", never in silence.
#[tokio::test]
async fn whatever_was_missed_makes_the_clients_catch_up() {
  let Some(f) = Fixture::new().await else {
    return;
  };
  let room = f.b.hub.join(f.doc);
  let mut events = room.subscribe();
  let gone = json!({ "from": "", "document_id": f.doc, "rid": -1, "e2ee": false });
  sqlx::query("SELECT pg_notify('mica_document_updated', $1)")
    .bind(gone.to_string())
    .execute(&f.a.db)
    .await
    .unwrap();
  assert!(next(&mut events).await.resync);

  let cut: Vec<bool> = sqlx::query_scalar(
    "SELECT pg_terminate_backend(pid) FROM pg_stat_activity \
     WHERE application_name = $1 AND query LIKE 'LISTEN%'",
  )
  .bind(f.b.replicas.id.to_string())
  .fetch_all(&f.a.db)
  .await
  .unwrap();
  assert_eq!(cut, [true], "B's listener was not found");
  assert!(next(&mut events).await.resync);
  let rid = f.store_update(&f.a, b"after").await;
  loop {
    let message = next(&mut events).await;
    if !message.resync {
      let event: Value = serde_json::from_str(&message.text).unwrap();
      assert_eq!(event["rid"], rid);
      break;
    }
  }
  f.cleanup().await;
}

/// Cursors cross over, including to someone who opens the page later, and go
/// away with the connection or with the whole process.
#[tokio::test]
async fn presence_is_shared_and_removed() {
  let Some(f) = Fixture::new().await else {
    return;
  };
  let room_a = f.a.hub.join(f.doc);
  let (first, second) = (Uuid::new_v4(), Uuid::new_v4());
  for connection_id in [first, second] {
    room_a.show_presence(PresenceEntry {
      connection_id,
      user_id: f.user,
      data: json!({ "name": "Ann" }),
      replica: None,
    });
  }

  let room_b = f.b.hub.join(f.doc);
  let mut at_b = room_b.subscribe_presence();
  f.b
    .replicas
    .publish(ReplicaNote::Who { document_id: f.doc });
  let mut seen = [next_json(&mut at_b).await, next_json(&mut at_b).await];
  seen.sort_by_key(|event| event["connection_id"] != json!(first));
  assert_eq!(seen[0]["type"], "presence.update");
  assert_eq!(seen[0]["connection_id"], json!(first));
  assert_eq!(seen[0]["data"]["name"], "Ann");
  assert_eq!(seen[1]["connection_id"], json!(second));
  assert_eq!(room_b.presences().len(), 2);

  f.a.replicas.publish(ReplicaNote::Gone {
    document_id: f.doc,
    connection_id: first,
  });
  let left = next_json(&mut at_b).await;
  assert_eq!(left["type"], "presence.leave");
  assert_eq!(left["connection_id"], json!(first));

  super::say_bye(&f.a).await;
  let left = next_json(&mut at_b).await;
  assert_eq!(left["connection_id"], json!(second));
  assert!(room_b.presences().is_empty());
  f.cleanup().await;
}

fn running_job() -> ImportJob {
  ImportJob {
    status: ImportJobStatus::Running,
    total: 10,
    done: 4,
    workspace_id: None,
    error: None,
    skipped: Vec::new(),
    skipped_total: 0,
    image_failures: Vec::new(),
    image_failures_total: 0,
    cancel_requested: false,
  }
}

/// An import on A whose archive could not be saved.
async fn record(f: &Fixture, id: Uuid) {
  let recipe = import_store::Recipe {
    params: &Value::Null,
    archive_key: None,
  };
  import_store::create(&f.a.db, id, f.user, f.a.replicas.id, &running_job(), recipe).await;
}

/// A process that starts must leave another one's running import alone, and
/// close the ones nobody is running any more.
#[tokio::test]
async fn only_abandoned_imports_are_closed() {
  let Some(f) = Fixture::new().await else {
    return;
  };
  let (alive, abandoned) = (Uuid::new_v4(), Uuid::new_v4());
  for id in [alive, abandoned] {
    record(&f, id).await;
  }
  sqlx::query("UPDATE import_jobs SET updated_at = now() - interval '2 minutes' WHERE id = $1")
    .bind(abandoned)
    .execute(&f.a.db)
    .await
    .unwrap();
  import_store::mark_abandoned(&f.b.db).await;
  let status = async |id| import_store::get(&f.b.db, id, f.user).await.unwrap().status;
  assert_eq!(status(alive).await, ImportJobStatus::Running);
  assert_eq!(status(abandoned).await, ImportJobStatus::Interrupted);

  // A late progress write does not reopen it, but a real outcome wins.
  import_store::update(&f.a.db, abandoned, f.a.replicas.id, &running_job()).await;
  assert_eq!(status(abandoned).await, ImportJobStatus::Interrupted);
  let done = ImportJob {
    status: ImportJobStatus::Done,
    ..running_job()
  };
  import_store::update(&f.a.db, abandoned, f.a.replicas.id, &done).await;
  assert_eq!(status(abandoned).await, ImportJobStatus::Done);

  import_store::release(&f.a.db, f.a.replicas.id)
    .await
    .unwrap();
  assert_eq!(status(alive).await, ImportJobStatus::Interrupted);
  f.cleanup().await;
}

/// A cancel that reaches B stops the import A is running.
#[tokio::test]
async fn an_import_is_cancelled_through_the_other_replica() {
  let Some(f) = Fixture::new().await else {
    return;
  };
  let id = Uuid::new_v4();
  record(&f, id).await;
  f.a.import_jobs.write().await.insert(id, running_job());
  tokio::spawn(crate::routes::import::import_heartbeat(f.a.clone(), id));

  let stranger = Uuid::new_v4();
  import_store::request_cancel(&f.b.db, id, stranger)
    .await
    .unwrap();
  let stored = import_store::get(&f.b.db, id, f.user).await.unwrap();
  assert!(!stored.cancel_requested, "only the owner may cancel");

  import_store::request_cancel(&f.b.db, id, f.user)
    .await
    .unwrap();
  tokio::time::timeout(import_store::HEARTBEAT * 3, async {
    while !f.a.import_jobs.read().await[&id].cancel_requested {
      tokio::time::sleep(Duration::from_millis(50)).await;
    }
  })
  .await
  .expect("the running import never learned of the cancel");
  f.a.import_jobs.write().await.remove(&id);
  f.cleanup().await;
}

/// Saving or deleting the AI provider in one process changes the others.
#[tokio::test]
async fn ai_settings_reach_the_other_replica() {
  let Some(f) = Fixture::new().await else {
    return;
  };
  let provider_id = format!("replica-{}", f.user);
  let config = mica_infra::AiConfig {
    provider_id: provider_id.clone(),
    provider: mica_infra::AiProvider::OpenAi,
    api_key: "k".into(),
    model: "m".into(),
    base_url: "https://ai.example.com".into(),
    max_tokens: 100,
    anthropic_version: String::new(),
  };
  let wait = async |want: bool| {
    tokio::time::timeout(Duration::from_secs(10), async {
      loop {
        let current = f.b.ai.read().await.clone();
        if current.is_some_and(|c| c.provider_id == provider_id) == want {
          break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
      }
    })
    .await
    .expect("the AI settings never arrived");
  };
  config.save(&f.a.db, Some(f.user)).await.unwrap();
  wait(true).await;
  mica_infra::AiConfig::delete(&f.a.db, &provider_id)
    .await
    .unwrap();
  wait(false).await;
  f.cleanup().await;
}
