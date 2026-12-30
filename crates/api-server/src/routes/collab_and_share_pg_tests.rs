//! Postgres-backed integration tests for:
//! 1. Folder public sharing (`/s/{token}`, readonly directory tree, readonly
//!    database table filters, subpage right-side TOC, subtree isolation, E2EE rejection).
//! 2. E2EE background document update persistence (`POST .../e2ee/updates`).
//! 3. Multi-user `@mention` & reply notifications + workspace activity feed
//!    (including `e2ee_v1` zero-knowledge plaintext scrubbing).

use std::sync::Arc;

use axum::{
  Json,
  extract::{Path, Query, State},
  http::{HeaderMap, StatusCode, header::AUTHORIZATION},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use mica_api_types::e2ee::E2eePushUpdateRequest;
use mica_app_core::AppState;
use sqlx::PgPool;
use uuid::Uuid;

use super::{
  comments::{self, CreateThreadRequest, ReplyRequest},
  documents::{self, SharePageQuery},
  e2ee,
  notifications::{self, MarkReadRequest},
};

const JWT_SECRET: &str = "collab-share-pg-test-secret";

async fn pool() -> Option<PgPool> {
  let url = mica_infra::test_database_url()?;
  let db = PgPool::connect(&url)
    .await
    .expect("DATABASE_URL is set but the connection failed");
  sqlx::migrate!("../../migrations")
    .run(&db)
    .await
    .expect("migrations must apply cleanly");
  Some(db)
}

fn test_state(db: &PgPool) -> AppState {
  let mut config = mica_infra::AppConfig::from_env().unwrap();
  config.jwt_secret = JWT_SECRET.into();
  config.environment = mica_infra::Environment::Test;
  AppState::new(config, db.clone(), Arc::new(mica_infra::LogMailer))
}

fn bearer_headers(user: Uuid) -> HeaderMap {
  #[derive(serde::Serialize)]
  struct TestClaims {
    sub: String,
    exp: usize,
  }
  let claims = TestClaims {
    sub: user.to_string(),
    exp: (chrono::Utc::now() + chrono::Duration::hours(1)).timestamp() as usize,
  };
  let token = jsonwebtoken::encode(
    &jsonwebtoken::Header::default(),
    &claims,
    &jsonwebtoken::EncodingKey::from_secret(JWT_SECRET.as_bytes()),
  )
  .unwrap();
  let mut headers = HeaderMap::new();
  headers.insert(AUTHORIZATION, format!("Bearer {token}").parse().unwrap());
  headers
}

async fn seed_user(db: &PgPool, display_name: &str, email_prefix: &str) -> Uuid {
  let user = Uuid::new_v4();
  sqlx::query("INSERT INTO users(id,email,display_name,password_hash) VALUES($1,$2,$3,'x')")
    .bind(user)
    .bind(format!("{email_prefix}-{user}@collab-share.test"))
    .bind(display_name)
    .execute(db)
    .await
    .unwrap();
  user
}

async fn seed_workspace(db: &PgPool, owner: Uuid, mode: &str) -> Uuid {
  let ws = Uuid::new_v4();
  if mode == "e2ee_v1" {
    sqlx::query(
      "INSERT INTO workspaces(id,name,owner_id,encryption_mode,e2ee_key_epoch,e2ee_kcv,e2ee_recovery_wrap,e2ee_recovery_kdf,encrypted_name) \
       VALUES($1,'CollabWS',$2,'e2ee_v1',1,$3,$4,'{}'::jsonb,$5)",
    )
    .bind(ws)
    .bind(owner)
    .bind(vec![0xAAu8; 16])
    .bind(vec![0xBBu8; 48])
    .bind(vec![0xCCu8; 32])
    .execute(db)
    .await
    .unwrap();
  } else {
    sqlx::query("INSERT INTO workspaces(id,name,owner_id) VALUES($1,'CollabWS',$2)")
      .bind(ws)
      .bind(owner)
      .execute(db)
      .await
      .unwrap();
  }
  sqlx::query(
    "INSERT INTO workspace_members(workspace_id,user_id,role,position) VALUES($1,$2,'owner',$3)",
  )
  .bind(ws)
  .bind(owner)
  .bind(super::workspaces::pad_position(1))
  .execute(db)
  .await
  .unwrap();
  ws
}

async fn add_member(db: &PgPool, ws: Uuid, user: Uuid, role: &str) {
  sqlx::query(
    "INSERT INTO workspace_members(workspace_id,user_id,role,position) VALUES($1,$2,$3::workspace_role,$4)",
  )
  .bind(ws)
  .bind(user)
  .bind(role)
  .bind(super::workspaces::pad_position(2))
  .execute(db)
  .await
  .unwrap();
}

async fn seed_e2ee_folder(db: &PgPool, ws: Uuid, user: Uuid) -> Uuid {
  let view = Uuid::new_v4();
  let obj = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO views(id,workspace_id,parent_view_id,object_id,object_type,name,position,created_by,encrypted_meta) \
     VALUES($1,$2,NULL,$3,'folder'::object_type,'','0',$4,$5)",
  )
  .bind(view)
  .bind(ws)
  .bind(obj)
  .bind(user)
  .bind(vec![0xDDu8; 32])
  .execute(db)
  .await
  .unwrap();
  view
}

async fn seed_e2ee_doc(db: &PgPool, ws: Uuid, user: Uuid) -> Uuid {
  let doc = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO documents(id,workspace_id,root_block_id,created_by) VALUES($1,$2,'root',$3)",
  )
  .bind(doc)
  .bind(ws)
  .bind(user)
  .execute(db)
  .await
  .unwrap();
  let view = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO views(id,workspace_id,parent_view_id,object_id,object_type,name,position,created_by,encrypted_meta) \
     VALUES($1,$2,NULL,$3,'document'::object_type,'','0',$4,$5)",
  )
  .bind(view)
  .bind(ws)
  .bind(doc)
  .bind(user)
  .bind(vec![0xEEu8; 32])
  .execute(db)
  .await
  .unwrap();
  doc
}

async fn seed_folder(
  db: &PgPool,
  ws: Uuid,
  user: Uuid,
  parent_view_id: Option<Uuid>,
  name: &str,
) -> Uuid {
  let view = Uuid::new_v4();
  let obj = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO views(id,workspace_id,parent_view_id,object_id,object_type,name,position,created_by) \
     VALUES($1,$2,$3,$4,'folder'::object_type,$5,'0',$6)",
  )
  .bind(view)
  .bind(ws)
  .bind(parent_view_id)
  .bind(obj)
  .bind(name)
  .bind(user)
  .execute(db)
  .await
  .unwrap();
  view
}

async fn seed_page_with_markdown(
  db: &PgPool,
  ws: Uuid,
  user: Uuid,
  parent_view_id: Option<Uuid>,
  name: &str,
  markdown: &str,
) -> (Uuid, Uuid) {
  let doc = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO documents(id,workspace_id,root_block_id,created_by) VALUES($1,$2,'root',$3)",
  )
  .bind(doc)
  .bind(ws)
  .bind(user)
  .execute(db)
  .await
  .unwrap();
  let parsed = mica_md::parse(markdown, &mica_md::ParseOptions::default());
  let payload = mica_md::DocumentSnapshotPayload {
    schema_version: 1,
    root_block_id: parsed.root_block_id,
    blocks: parsed.blocks,
  };
  let mut tx = db.begin().await.unwrap();
  mica_app_core::sync::seed_base_tx(&mut tx, doc, payload)
    .await
    .unwrap();
  tx.commit().await.unwrap();

  let view = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO views(id,workspace_id,parent_view_id,object_id,object_type,name,position,created_by) \
     VALUES($1,$2,$3,$4,'document'::object_type,$5,'1',$6)",
  )
  .bind(view)
  .bind(ws)
  .bind(parent_view_id)
  .bind(doc)
  .bind(name)
  .bind(user)
  .execute(db)
  .await
  .unwrap();
  (view, doc)
}

#[tokio::test]
async fn folder_share_renders_tree_db_filters_toc_and_enforces_subtree_and_e2ee_boundaries() {
  let Some(db) = pool().await else { return };
  let user = seed_user(&db, "Alice", "alice-fs").await;
  let ws = seed_workspace(&db, user, "plaintext").await;
  let folder = seed_folder(&db, ws, user, None, "产品规划").await;
  let (linked, linked_doc) =
    seed_page_with_markdown(&db, ws, user, Some(folder), "引用", "x").await;
  let body = "---\nstatus: 进行中\npriority: P0\ntags:\n  - 架构\n  - 发布\n---\n\n# Q4 路线图\n\n## 背景目标\n\n细节说明\n\n### 核心里程碑\n\n验收通过。\n";
  let body = format!("{body}\n[引用](/page/{linked}) [外](/page/{ws})\n");
  let (_, doc_in) = seed_page_with_markdown(&db, ws, user, Some(folder), "Q4 路线图", &body).await;
  let (_, doc_other) = seed_page_with_markdown(
    &db,
    ws,
    user,
    None,
    "私密草稿",
    "# 私密草稿\n\n绝不能从文件夹分享页泄漏。\n",
  )
  .await;

  let state = test_state(&db);
  let headers = bearer_headers(user);

  // 1. Create folder share via real handler.
  let Json(created) =
    documents::create_folder_share(State(state.clone()), headers.clone(), Path((ws, folder)))
      .await
      .expect("folder share creation must succeed");
  assert!(created.shared);
  let token = created.token.clone().expect("folder share token");
  assert!(!token.is_empty());

  // 2. Folder overview cards view renders left sticky tree + card link.
  let resp_cards = documents::public_share_page(
    State(state.clone()),
    HeaderMap::new(),
    Path(token.clone()),
    Query(SharePageQuery::default()),
  )
  .await;
  assert_eq!(resp_cards.status(), StatusCode::OK);
  let html_cards = String::from_utf8(
    axum::body::to_bytes(resp_cards.into_body(), 1_000_000)
      .await
      .unwrap()
      .to_vec(),
  )
  .unwrap();
  assert!(html_cards.contains("class=\"mica-tree\""));
  assert!(html_cards.contains("产品规划"));
  assert!(html_cards.contains("Q4 路线图"));
  assert!(!html_cards.contains("私密草稿"));

  // 3. Readonly database table mode (`?view=db&status=进行中&tag=架构`) filters & renders columns.
  let resp_db = documents::public_share_page(
    State(state.clone()),
    HeaderMap::new(),
    Path(token.clone()),
    Query(SharePageQuery {
      page: None,
      view: Some("db".into()),
      status: Some("进行中".into()),
      tag: Some("架构".into()),
    }),
  )
  .await;
  assert_eq!(resp_db.status(), StatusCode::OK);
  let html_db = String::from_utf8(
    axum::body::to_bytes(resp_db.into_body(), 1_000_000)
      .await
      .unwrap()
      .to_vec(),
  )
  .unwrap();
  assert!(html_db.contains("class=\"mica-db-table\""));
  assert!(html_db.contains("Q4 路线图"));
  assert!(html_db.contains("P0"));

  // 3b. Anyone with the link can request the overview, so it must not decode the
  // pages it lists: it reads the same with a page body that cannot be decoded.
  let stored: Vec<u8> =
    sqlx::query_scalar("SELECT state FROM document_yrs_base WHERE document_id = $1")
      .bind(doc_in)
      .fetch_one(&db)
      .await
      .unwrap();
  let set_state = |state: Vec<u8>| {
    sqlx::query("UPDATE document_yrs_base SET state = $2 WHERE document_id = $1")
      .bind(doc_in)
      .bind(state)
      .execute(&db)
  };
  set_state(vec![0xff]).await.unwrap();
  let resp = documents::public_share_page(
    State(state.clone()),
    HeaderMap::new(),
    Path(token.clone()),
    Query(SharePageQuery::default()),
  )
  .await;
  let body = axum::body::to_bytes(resp.into_body(), 1_000_000).await;
  let html = String::from_utf8(body.unwrap().to_vec()).unwrap();
  assert!(html.contains("进行中") && html.contains("#架构"), "{html}");
  set_state(stored).await.unwrap();

  // 4. Reading a descendant page (`?page=<doc_in>`) renders sticky right-side TOC + heading anchors.
  let resp_sub = documents::public_share_page(
    State(state.clone()),
    HeaderMap::new(),
    Path(token.clone()),
    Query(SharePageQuery {
      page: Some(doc_in),
      view: None,
      status: None,
      tag: None,
    }),
  )
  .await;
  assert_eq!(resp_sub.status(), StatusCode::OK);
  let html_sub = String::from_utf8(
    axum::body::to_bytes(resp_sub.into_body(), 1_000_000)
      .await
      .unwrap()
      .to_vec(),
  )
  .unwrap();
  assert!(html_sub.contains(&format!("href=\"/s/{token}?page={linked_doc}\"")));
  assert!(html_sub.contains(&format!("{}/page/{ws}\"", state.config.app_base_url)));
  assert!(html_sub.contains("class=\"mica-toc\""));
  assert!(html_sub.contains("id=\"sec-1\""));
  assert!(html_sub.contains("背景目标"));
  assert!(html_sub.contains("核心里程碑"));

  // 5. Out-of-subtree document MUST return 404 (never leak sibling workspace pages).
  let resp_leak = documents::public_share_page(
    State(state.clone()),
    HeaderMap::new(),
    Path(token),
    Query(SharePageQuery {
      page: Some(doc_other),
      view: None,
      status: None,
      tag: None,
    }),
  )
  .await;
  assert_eq!(resp_leak.status(), StatusCode::NOT_FOUND);

  // 6. E2EE workspace folder share MUST be rejected (both handler and DB trigger).
  let e2ee_ws = seed_workspace(&db, user, "e2ee_v1").await;
  let e2ee_folder = seed_e2ee_folder(&db, e2ee_ws, user).await;
  let e2ee_res =
    documents::create_folder_share(State(state), headers, Path((e2ee_ws, e2ee_folder))).await;
  assert!(e2ee_res.is_err(), "e2ee_v1 folder share must be forbidden");

  let trigger_err = sqlx::query(
    "INSERT INTO folder_shares(workspace_id,view_id,token,created_by) VALUES($1,$2,$3,$4)",
  )
  .bind(e2ee_ws)
  .bind(e2ee_folder)
  .bind(format!("trig_{}", Uuid::new_v4().simple()))
  .bind(user)
  .execute(&db)
  .await;
  assert!(
    trigger_err.is_err(),
    "trg_no_folder_shares_in_e2ee must block direct SQL inserts in e2ee_v1 workspaces"
  );

  // Cleanup
  for w in [ws, e2ee_ws] {
    sqlx::query("DELETE FROM workspaces WHERE id = $1")
      .bind(w)
      .execute(&db)
      .await
      .unwrap();
  }
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(user)
    .execute(&db)
    .await
    .unwrap();
}

#[tokio::test]
async fn e2ee_background_push_update_stores_mce1_idempotently_and_rejects_bad_epoch_or_plaintext() {
  let Some(db) = pool().await else { return };
  let user = seed_user(&db, "Alice", "alice-e2ee").await;
  let ws = seed_workspace(&db, user, "e2ee_v1").await;
  let doc = seed_e2ee_doc(&db, ws, user).await;

  let state = test_state(&db);
  let headers = bearer_headers(user);

  // Build a real valid `MCE1` frame using `mica_crypto`.
  let wmk = mica_crypto::WorkspaceMasterKey::generate();
  let op_id = Uuid::new_v4();
  let frame = wmk
    .encrypt_doc_update(ws, doc, 1, op_id, b"fake-yrs-update")
    .unwrap();
  let ct_b64 = B64.encode(&frame);

  // 1. Valid MCE1 frame accepted and persisted.
  let Json(first) = e2ee::push_document_update(
    State(state.clone()),
    headers.clone(),
    Path((ws, doc)),
    Json(E2eePushUpdateRequest {
      key_epoch: 1,
      client_op_id: op_id,
      ciphertext_b64: ct_b64.clone(),
      added_file_ids: None,
    }),
  )
  .await
  .expect("valid MCE1 background update must succeed");
  assert!(first.accepted && first.rid > 0);

  // 2. Duplicate client_op_id is idempotent and returns the same rid.
  let Json(second) = e2ee::push_document_update(
    State(state.clone()),
    headers.clone(),
    Path((ws, doc)),
    Json(E2eePushUpdateRequest {
      key_epoch: 1,
      client_op_id: op_id,
      ciphertext_b64: ct_b64.clone(),
      added_file_ids: None,
    }),
  )
  .await
  .expect("duplicate client_op_id must succeed idempotently");
  assert_eq!(second.rid, first.rid);

  // 3. Stale/mismatched key_epoch MUST be rejected.
  let bad_epoch = e2ee::push_document_update(
    State(state.clone()),
    headers.clone(),
    Path((ws, doc)),
    Json(E2eePushUpdateRequest {
      key_epoch: 2,
      client_op_id: Uuid::new_v4(),
      ciphertext_b64: ct_b64,
      added_file_ids: None,
    }),
  )
  .await;
  assert!(bad_epoch.is_err(), "key_epoch mismatch must be rejected");

  // 4. Plaintext / non-MCE1 payload MUST be rejected.
  let bad_plain = e2ee::push_document_update(
    State(state),
    headers,
    Path((ws, doc)),
    Json(E2eePushUpdateRequest {
      key_epoch: 1,
      client_op_id: Uuid::new_v4(),
      ciphertext_b64: B64.encode(b"plain-markdown-leak"),
      added_file_ids: None,
    }),
  )
  .await;
  assert!(bad_plain.is_err(), "non-MCE1 payload must be rejected");

  // Cleanup
  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(ws)
    .execute(&db)
    .await
    .unwrap();
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(user)
    .execute(&db)
    .await
    .unwrap();
}

#[tokio::test]
async fn mention_and_reply_notifications_and_activity_feed_work_and_scrub_e2ee_plaintext() {
  let Some(db) = pool().await else { return };
  let alice = seed_user(&db, "Alice", "alice-notif").await;
  let bob = seed_user(&db, "Bob", "bob-notif").await;
  let ws = seed_workspace(&db, alice, "plaintext").await;
  add_member(&db, ws, bob, "editor").await;
  let (_, doc) = seed_page_with_markdown(
    &db,
    ws,
    alice,
    None,
    "发布评审",
    "# 发布评审\n\n请确认迁移脚本与备份校验。\n",
  )
  .await;

  let state = test_state(&db);
  let alice_headers = bearer_headers(alice);
  let bob_headers = bearer_headers(bob);

  // Locate block id seeded for the paragraph.
  let loaded = mica_app_core::comments::load_doc(&db, doc).await.unwrap();
  let para = loaded
    .to_blocks()
    .into_iter()
    .find(|b| b.text.contains("请确认迁移脚本"))
    .expect("paragraph block");

  // 1. Alice creates a comment mentioning `@Bob`.
  let Json(thread) = comments::create(
    State(state.clone()),
    alice_headers.clone(),
    Path((ws, doc)),
    Json(CreateThreadRequest {
      start_block: para.id.clone(),
      start_offset: 0,
      end_block: para.id.clone(),
      end_offset: 5,
      quote: "请确认迁移".into(),
      body: "@Bob 请帮忙复核这一段".into(),
      mentioned_user_ids: Vec::new(),
    }),
  )
  .await
  .expect("Alice comment creation must succeed");

  // 2. Bob sees 1 unread `comment_mention` notification + workspace activity.
  let Json(bob_feed) =
    notifications::list_notifications(State(state.clone()), bob_headers.clone(), Path(ws))
      .await
      .expect("Bob notifications list must succeed");
  assert_eq!(bob_feed.unread_count, 1);
  assert_eq!(bob_feed.notifications.len(), 1);
  assert_eq!(bob_feed.notifications[0].kind, "mention");
  assert!(bob_feed.notifications[0].title.contains("发布评审"));
  assert!(bob_feed.notifications[0].body.contains("@Bob"));

  // 3. Bob replies -> Alice gets a `comment_reply` notification.
  let _ = comments::reply(
    State(state.clone()),
    bob_headers.clone(),
    Path((ws, doc, thread.id)),
    Json(ReplyRequest {
      body: "已复核通过".into(),
      mentioned_user_ids: Vec::new(),
    }),
  )
  .await
  .expect("Bob reply must succeed");

  let Json(alice_feed) =
    notifications::list_notifications(State(state.clone()), alice_headers.clone(), Path(ws))
      .await
      .expect("Alice notifications list must succeed");
  assert_eq!(alice_feed.unread_count, 1);
  assert_eq!(alice_feed.notifications[0].kind, "comment_reply");

  // 3b. Alice answers -> Bob, who replied but did not start the thread, hears it.
  let _ = comments::reply(
    State(state.clone()),
    alice_headers.clone(),
    Path((ws, doc, thread.id)),
    Json(ReplyRequest {
      body: "谢谢".into(),
      mentioned_user_ids: Vec::new(),
    }),
  )
  .await
  .expect("Alice reply must succeed");
  let Json(bob_feed) =
    notifications::list_notifications(State(state.clone()), bob_headers.clone(), Path(ws))
      .await
      .expect("Bob notifications list must succeed");
  assert_eq!(
    bob_feed
      .notifications
      .iter()
      .filter(|n| n.kind == "comment_reply")
      .count(),
    1,
    "an earlier replier must be told about the next reply"
  );

  // 4. Bob marks all notifications read -> unread_count drops to 0.
  let Json(mark_val) = notifications::mark_notifications_read(
    State(state.clone()),
    bob_headers.clone(),
    Path(ws),
    Json(MarkReadRequest {
      notification_id: None,
    }),
  )
  .await
  .expect("mark all read must succeed");
  assert_eq!(
    mark_val.get("unread_count").and_then(|v| v.as_i64()),
    Some(0)
  );

  // 5. Activity feed records comment actions.
  let Json(activity) =
    notifications::list_workspace_activity(State(state.clone()), bob_headers.clone(), Path(ws))
      .await
      .expect("workspace activity list must succeed");
  assert!(
    activity.items.iter().any(|it| it.action == "comment"),
    "activity feed must include comment events"
  );

  // 6. E2EE workspace scrubs plaintext titles/bodies from notifications & activity.
  let e2ee_ws = seed_workspace(&db, alice, "e2ee_v1").await;
  add_member(&db, e2ee_ws, bob, "editor").await;
  let e2ee_doc = seed_e2ee_doc(&db, e2ee_ws, alice).await;
  notifications::notify_comment_events(
    &db,
    e2ee_ws,
    alice,
    e2ee_doc,
    Uuid::new_v4(),
    "@Bob 绝密正文内容",
    &[bob],
    &[],
  )
  .await;
  let Json(e2ee_bob) =
    notifications::list_notifications(State(state.clone()), bob_headers.clone(), Path(e2ee_ws))
      .await
      .unwrap();
  assert!(
    e2ee_bob.notifications.is_empty(),
    "e2ee_v1 must not persist plaintext comment notifications"
  );
  let Json(e2ee_act) =
    notifications::list_workspace_activity(State(state), bob_headers, Path(e2ee_ws))
      .await
      .unwrap();
  assert_eq!(e2ee_act.items.len(), 1);
  assert_eq!(e2ee_act.items[0].action, "comment");
  assert!(
    e2ee_act.items[0].target_title.is_empty() && e2ee_act.items[0].detail.is_empty(),
    "e2ee_v1 activity must scrub plaintext title and detail"
  );

  // Cleanup
  for w in [ws, e2ee_ws] {
    sqlx::query("DELETE FROM workspaces WHERE id = $1")
      .bind(w)
      .execute(&db)
      .await
      .unwrap();
  }
  for u in [alice, bob] {
    sqlx::query("DELETE FROM users WHERE id = $1")
      .bind(u)
      .execute(&db)
      .await
      .unwrap();
  }
}
