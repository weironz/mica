//! The `e2ee.*` socket, end to end: a real listener, a real client and real
//! Postgres. Each test pins one way the channel used to lose or admit a write.

use std::{sync::Arc, time::Duration};

use axum::{Router, routing::get};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use mica_app_core::AppState;
use mica_crypto::WorkspaceMasterKey;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio_tungstenite::tungstenite::Message as ClientMessage;
use uuid::Uuid;

use super::{append_e2ee_update, pg_tests::setup_e2ee_workspace, pg_tests::setup_user};
use crate::{blob_gc::referenced_file_ids_for_test, routes::ws::document_socket};

const JWT_SECRET: &str = "e2ee-ws-pg-test-secret-0123456789";

type Client =
  tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Fixture {
  db: PgPool,
  state: AppState,
  owner: Uuid,
  ws: Uuid,
  doc: Uuid,
  wmk: WorkspaceMasterKey,
}

impl Fixture {
  async fn new() -> Option<Self> {
    let url = mica_infra::test_database_url()?;
    let db = PgPool::connect(&url).await.unwrap();
    mica_infra::run_migrations(&db).await.unwrap();
    let owner = setup_user(&db).await;
    let (ws, wmk) = setup_e2ee_workspace(&db, owner).await;
    let doc = Uuid::new_v4();
    sqlx::query(
      "INSERT INTO documents(id, workspace_id, root_block_id, created_by) VALUES($1, $2, 'root', $3)",
    )
    .bind(doc)
    .bind(ws)
    .bind(owner)
    .execute(&db)
    .await
    .unwrap();
    let mut config = mica_infra::AppConfig::from_env().unwrap();
    config.environment = mica_infra::Environment::Test;
    config.jwt_secret = JWT_SECRET.into();
    let state = AppState::new(config, db.clone(), Arc::new(mica_infra::LogMailer));
    Some(Self {
      db,
      state,
      owner,
      ws,
      doc,
      wmk,
    })
  }

  /// Open the document's socket as `user` and swallow the `e2ee.hello`.
  async fn connect(&self, user: Uuid) -> Client {
    let app = Router::new()
      .route("/ws/{workspace_id}/{document_id}", get(document_socket))
      .with_state(self.state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let token = jsonwebtoken::encode(
      &jsonwebtoken::Header::default(),
      &json!({"sub": user.to_string(), "exp": 4_102_444_800_u64}),
      &jsonwebtoken::EncodingKey::from_secret(JWT_SECRET.as_bytes()),
    )
    .unwrap();
    let url = format!(
      "ws://{addr}/ws/{}/{}?token={token}&v=1&e2ee=1&client=desktop",
      self.ws, self.doc
    );
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    assert_eq!(recv(&mut socket).await["type"], "e2ee.hello");
    socket
  }

  fn sealed(&self, epoch: u32, op: Uuid) -> Vec<u8> {
    self
      .wmk
      .encrypt_doc_update(self.ws, self.doc, epoch, op, b"update")
      .unwrap()
  }

  fn push_frame(&self, epoch: u32, op: Uuid) -> Value {
    json!({
      "id": "p",
      "type": "e2ee.push",
      "payload": {
        "client_op_id": op,
        "key_epoch": epoch,
        "ciphertext": STANDARD.encode(self.sealed(epoch, op)),
      }
    })
  }

  async fn stored(&self) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM e2ee_document_updates WHERE document_id = $1")
      .bind(self.doc)
      .fetch_one(&self.db)
      .await
      .unwrap()
  }

  async fn cleanup(self, extra_user: Option<Uuid>) {
    sqlx::query("DELETE FROM workspaces WHERE id = $1")
      .bind(self.ws)
      .execute(&self.db)
      .await
      .unwrap();
    for user in [Some(self.owner), extra_user].into_iter().flatten() {
      sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(user)
        .execute(&self.db)
        .await
        .unwrap();
    }
  }
}

async fn recv(socket: &mut Client) -> Value {
  let frame = tokio::time::timeout(Duration::from_secs(10), socket.next())
    .await
    .expect("the server must answer")
    .unwrap()
    .unwrap();
  serde_json::from_str(&frame.into_text().unwrap()).unwrap()
}

async fn request(socket: &mut Client, frame: Value) -> Value {
  socket
    .send(ClientMessage::text(frame.to_string()))
    .await
    .unwrap();
  recv(socket).await
}

/// The socket checked membership, never the role: a viewer could write to —
/// and compact, i.e. rewrite — an encrypted document the REST API refused them.
#[tokio::test]
async fn a_viewer_can_neither_push_nor_compact() {
  let Some(fx) = Fixture::new().await else {
    return;
  };
  let member = setup_user(&fx.db).await;
  sqlx::query(
    "INSERT INTO workspace_members(workspace_id, user_id, role, position) VALUES($1, $2, 'editor', '0000000020')",
  )
  .bind(fx.ws)
  .bind(member)
  .execute(&fx.db)
  .await
  .unwrap();
  let mut socket = fx.connect(member).await;
  let ack = request(&mut socket, fx.push_frame(1, Uuid::new_v4())).await;
  assert_eq!(ack["type"], "e2ee.ack", "an editor writes: {ack}");

  // Demoted while the socket is open: the next write is already refused.
  sqlx::query(
    "UPDATE workspace_members SET role = 'viewer' WHERE workspace_id = $1 AND user_id = $2",
  )
  .bind(fx.ws)
  .bind(member)
  .execute(&fx.db)
  .await
  .unwrap();
  let refused = request(&mut socket, fx.push_frame(1, Uuid::new_v4())).await;
  assert_eq!(refused["code"], "permission_denied", "{refused}");

  let rid = ack["rid"].as_i64().unwrap();
  let snapshot = fx
    .wmk
    .encrypt_doc_snapshot(fx.ws, fx.doc, 1, rid, 1, b"state")
    .unwrap();
  let refused = request(
    &mut socket,
    json!({
      "id": "c",
      "type": "e2ee.compact",
      "payload": {
        "key_epoch": 1,
        "expected_snapshot_gen": 0,
        "compacted_up_to_rid": rid,
        "ciphertext": STANDARD.encode(snapshot),
      }
    }),
  )
  .await;
  assert_eq!(refused["code"], "permission_denied", "{refused}");
  assert_eq!(fx.stored().await, 1);
  fx.cleanup(Some(member)).await;
}

/// The epoch was read once, at the upgrade: a socket opened before a rotation
/// went on storing updates sealed under the key the rotation had retired.
#[tokio::test]
async fn a_rotation_applies_to_sockets_that_are_already_open() {
  let Some(fx) = Fixture::new().await else {
    return;
  };
  let mut socket = fx.connect(fx.owner).await;
  sqlx::query("UPDATE workspaces SET e2ee_key_epoch = 2 WHERE id = $1")
    .bind(fx.ws)
    .execute(&fx.db)
    .await
    .unwrap();
  let refused = request(&mut socket, fx.push_frame(1, Uuid::new_v4())).await;
  assert_eq!(refused["code"], "key_epoch_mismatch", "{refused}");
  assert_eq!(refused["key_epoch"], 2, "{refused}");
  assert_eq!(fx.stored().await, 0);
  let ack = request(&mut socket, fx.push_frame(2, Uuid::new_v4())).await;
  assert_eq!(ack["type"], "e2ee.ack", "{ack}");
  fx.cleanup(None).await;
}

/// `rid`s must become visible in the order they were drawn. A push that drew
/// its `rid` before taking the document lock could commit behind a higher one,
/// and a client that had pulled past it never saw it again.
#[tokio::test]
async fn a_push_waits_for_the_document_before_drawing_its_rid() {
  let Some(fx) = Fixture::new().await else {
    return;
  };
  let mut holder = fx.db.begin().await.unwrap();
  sqlx::query("SELECT id FROM documents WHERE id = $1 FOR UPDATE")
    .bind(fx.doc)
    .execute(&mut *holder)
    .await
    .unwrap();

  let op = Uuid::new_v4();
  let (db, ws, doc, owner, sealed) = (fx.db.clone(), fx.ws, fx.doc, fx.owner, fx.sealed(1, op));
  let waiting = tokio::spawn(async move {
    append_e2ee_update(&db, ws, doc, owner, 1, op, &sealed, Some(&[])).await
  });
  // Give the push every chance to have drawn a rid it should not have yet.
  tokio::time::sleep(Duration::from_millis(300)).await;
  assert!(!waiting.is_finished(), "the push must wait for the lock");

  let first_op = Uuid::new_v4();
  let first = fx.sealed(1, first_op);
  let first_rid: i64 = sqlx::query_scalar(
    "INSERT INTO e2ee_document_updates(workspace_id, document_id, actor_id, key_epoch, client_op_id, ciphertext, byte_size) VALUES($1,$2,$3,1,$4,$5,$6) RETURNING rid",
  )
  .bind(fx.ws)
  .bind(fx.doc)
  .bind(fx.owner)
  .bind(first_op)
  .bind(&first)
  .bind(first.len() as i32)
  .fetch_one(&mut *holder)
  .await
  .unwrap();
  holder.commit().await.unwrap();

  let second = waiting.await.unwrap().unwrap();
  assert!(
    second.rid > first_rid,
    "committed later ({}), numbered later ({first_rid})",
    second.rid
  );
  fx.cleanup(None).await;
}

/// A snapshot claiming updates that do not exist yet moves every client's
/// cursor past them; the spec answers it with a conflict.
#[tokio::test]
async fn a_compaction_cannot_cover_rids_nobody_has_written() {
  let Some(fx) = Fixture::new().await else {
    return;
  };
  let mut socket = fx.connect(fx.owner).await;
  let ack = request(&mut socket, fx.push_frame(1, Uuid::new_v4())).await;
  let beyond = ack["rid"].as_i64().unwrap() + 1_000_000;
  let snapshot = fx
    .wmk
    .encrypt_doc_snapshot(fx.ws, fx.doc, 1, beyond, 1, b"state")
    .unwrap();
  let reply = request(
    &mut socket,
    json!({
      "type": "e2ee.compact",
      "payload": {
        "key_epoch": 1,
        "expected_snapshot_gen": 0,
        "compacted_up_to_rid": beyond,
        "ciphertext": STANDARD.encode(snapshot),
      }
    }),
  )
  .await;
  assert_eq!(reply["type"], "e2ee.compact_conflict", "{reply}");
  assert_eq!(fx.stored().await, 1, "nothing may be pruned");
  fx.cleanup(None).await;
}

/// Updates sent over REST declared no files, and the next push over the socket
/// moved the watermark past them: GC then saw their images as unreferenced and
/// would have deleted them.
#[tokio::test]
async fn an_undeclared_update_holds_gc_back_until_the_page_is_declared_in_full() {
  let Some(fx) = Fixture::new().await else {
    return;
  };
  sqlx::query(
    "INSERT INTO views(workspace_id, object_id, object_type, name, position, created_by, encrypted_meta) \
     VALUES($1, $2, 'document', '', 'a0', $3, $4)",
  )
  .bind(fx.ws)
  .bind(fx.doc)
  .bind(fx.owner)
  .bind(fx.sealed(1, Uuid::new_v4()))
  .execute(&fx.db)
  .await
  .unwrap();
  let mut files = Vec::new();
  for _ in 0..3 {
    let file: Uuid = sqlx::query_scalar(
      "INSERT INTO files(workspace_id, uploaded_by, object_key, original_name, mime_type, byte_size, is_encrypted, chunk_size) \
       VALUES($1, $2, $3, 'blob.mcef', 'application/octet-stream', 1, true, 65536) RETURNING id",
    )
    .bind(fx.ws)
    .bind(fx.owner)
    .bind(format!("workspaces/{}/{}", fx.ws, Uuid::new_v4()))
    .fetch_one(&fx.db)
    .await
    .unwrap();
    files.push(file);
  }
  let push = |declared: Option<Vec<Uuid>>| {
    let op = Uuid::new_v4();
    let (db, sealed) = (fx.db.clone(), fx.sealed(1, op));
    let (ws, doc, owner) = (fx.ws, fx.doc, fx.owner);
    async move {
      append_e2ee_update(&db, ws, doc, owner, 1, op, &sealed, declared.as_deref())
        .await
        .unwrap()
        .rid
    }
  };
  let refs = || referenced_file_ids_for_test(&fx.db, fx.ws);
  let mut socket = fx.connect(fx.owner).await;
  let pull = json!({ "id": "q", "type": "e2ee.pull", "payload": {} });

  push(Some(vec![files[0]])).await;
  assert!(refs().await.unwrap().contains(&files[0].to_string()));
  let batch = request(&mut socket, pull.clone()).await;
  assert_eq!(batch["refs_incomplete"], false, "{batch}");

  // An older client adds `files[1]` without saying so; someone else goes on.
  push(None).await;
  let last = push(Some(vec![files[2]])).await;
  assert!(refs().await.is_none(), "the gap must keep GC away");
  let batch = request(&mut socket, pull.clone()).await;
  assert_eq!(batch["refs_incomplete"], true, "{batch}");

  // The client answers with a compaction, which declares the whole page.
  let snapshot = fx
    .wmk
    .encrypt_doc_snapshot(fx.ws, fx.doc, 1, last, 1, b"state")
    .unwrap();
  let compact = json!({ "id": "c", "type": "e2ee.compact", "payload": {
    "key_epoch": 1, "expected_snapshot_gen": 0, "compacted_up_to_rid": last,
    "ciphertext": STANDARD.encode(snapshot), "referenced_file_ids": files,
  }});
  let ack = request(&mut socket, compact).await;
  assert_eq!(ack["type"], "e2ee.compact_ack", "{ack}");
  let declared = refs().await.unwrap();
  assert!(
    files
      .iter()
      .all(|file| declared.contains(&file.to_string()))
  );
  push(Some(files.clone())).await;
  assert!(refs().await.is_some(), "later updates count again");
  fx.cleanup(None).await;
}
