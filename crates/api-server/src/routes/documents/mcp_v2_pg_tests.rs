//! Postgres-backed integration tests for the MCP v2 server APIs:
//! - Atomic batch edits (`POST .../edits`) commit AND full rollback on mid-batch error
//! - `dry_run: true` and `ack: "slim"` on `PATCH .../markdown`
//! - `PATCH .../properties` surgical front-matter persistence
//! - `POST .../batch-read` with `mode: "outline"`
//! - `GET /api/paths/resolve`
//! - `POST .../batch-create` with `create_parents`, `on_conflict`, and folder-only guard
//!
//!   $env:DATABASE_URL="postgres://mica:mica@127.0.0.1:5432/mica"
//!   cargo test -p mica-api-server mcp_v2_pg

use axum::{
  Json,
  extract::{Path, Query, State},
  http::{HeaderMap, header::AUTHORIZATION},
};
use mica_app_core::AppState;
use serde_json::json;
use sqlx::PgPool;
use std::sync::Arc;
use uuid::Uuid;

use super::{
  BatchCreateDocumentsRequest, BatchEditsRequest, BatchReadRequest, ResolvePathQuery,
  UpdateMarkdownRequest, UpdatePropertiesRequest, apply_document_edits, apply_document_update,
  batch_create_documents, batch_read_documents, bootstrap_document, export_document_markdown,
  resolve_path, update_document_markdown, update_document_properties,
};

const JWT_SECRET: &str = "mcp-v2-pg-test-secret";

async fn pool() -> Option<PgPool> {
  let url = mica_infra::test_database_url()?;
  Some(
    PgPool::connect(&url)
      .await
      .expect("DATABASE_URL is set but the connection failed"),
  )
}

async fn seed_user(db: &PgPool) -> Uuid {
  let user = Uuid::new_v4();
  sqlx::query("INSERT INTO users(id,email,display_name,password_hash) VALUES($1,$2,'T','x')")
    .bind(user)
    .bind(format!("{user}@mcp-v2.test"))
    .execute(db)
    .await
    .unwrap();
  user
}

async fn seed_workspace(db: &PgPool, user: Uuid, name: &str) -> Uuid {
  let ws = Uuid::new_v4();
  sqlx::query("INSERT INTO workspaces(id,name,owner_id) VALUES($1,$2,$3)")
    .bind(ws)
    .bind(name)
    .bind(user)
    .execute(db)
    .await
    .unwrap();
  sqlx::query(
    "INSERT INTO workspace_members(workspace_id,user_id,role,position) VALUES($1,$2,'owner',$3)",
  )
  .bind(ws)
  .bind(user)
  .bind(crate::routes::workspaces::pad_position(1))
  .execute(db)
  .await
  .unwrap();
  ws
}

fn test_state(db: &PgPool) -> AppState {
  let mut config = mica_infra::AppConfig::from_env().unwrap();
  config.jwt_secret = JWT_SECRET.into();
  config.environment = mica_infra::Environment::Test;
  AppState::new(config, db.clone(), Arc::new(mica_infra::LogMailer))
}

fn bearer_headers(user: Uuid) -> HeaderMap {
  #[derive(serde::Serialize)]
  struct Claims {
    sub: String,
    exp: usize,
  }
  let token = jsonwebtoken::encode(
    &jsonwebtoken::Header::default(),
    &Claims {
      sub: user.to_string(),
      exp: (chrono::Utc::now() + chrono::Duration::hours(1)).timestamp() as usize,
    },
    &jsonwebtoken::EncodingKey::from_secret(JWT_SECRET.as_bytes()),
  )
  .unwrap();
  let mut headers = HeaderMap::new();
  headers.insert(AUTHORIZATION, format!("Bearer {token}").parse().unwrap());
  headers
}

#[tokio::test]
async fn mcp_v2_pg_atomic_batch_edits_commit_and_rollback_and_dry_run() {
  let Some(db) = pool().await else { return };
  let user = seed_user(&db).await;
  let ws = seed_workspace(&db, user, &format!("ws-{}", Uuid::new_v4().simple())).await;
  let state = test_state(&db);
  let headers = bearer_headers(user);

  // Create page via batch-create.
  let created = batch_create_documents(
    State(state.clone()),
    headers.clone(),
    Path(ws),
    Json(
      serde_json::from_value::<BatchCreateDocumentsRequest>(json!({
        "parent_path": "infra/gpu",
        "create_parents": true,
        "items": [{
          "name": "Runbook",
          "markdown": "# Runbook\n\n## Setup\n\nOld setup.\n\n## Verify\n\nRun check."
        }]
      }))
      .unwrap(),
    ),
  )
  .await
  .unwrap()
  .0;
  let doc_id: Uuid = serde_json::from_value(created["results"][0]["document_id"].clone()).unwrap();
  assert_eq!(created["created_folders"].as_array().unwrap().len(), 2);

  // 1) dry_run on PATCH /markdown validates without mutating DB or advancing seq.
  let dry = update_document_markdown(
    State(state.clone()),
    headers.clone(),
    Path((ws, doc_id)),
    Json(
      serde_json::from_value::<UpdateMarkdownRequest>(json!({
        "mode": "replace_section",
        "anchor": "Setup",
        "markdown": "Preview step.",
        "dry_run": true
      }))
      .unwrap(),
    ),
  )
  .await
  .unwrap()
  .0;
  assert_eq!(dry["dry_run"], true);
  assert_eq!(dry["seq"], 0);

  let exported = export_document_markdown(
    State(state.clone()),
    headers.clone(),
    Path((ws, doc_id)),
    Query(serde_json::from_value(json!({"include_seq": true})).unwrap()),
  )
  .await
  .unwrap()
  .0;
  let md_val = serde_json::to_value(&exported).unwrap();
  assert_eq!(md_val["seq"], 0, "include_seq=true must return current_seq");
  assert!(
    md_val["markdown"].as_str().unwrap().contains("Old setup."),
    "dry_run must not mutate DB"
  );

  // 2) Atomic batch failure rolls back edit #0 completely!
  let fail_err = apply_document_edits(
    State(state.clone()),
    headers.clone(),
    Path((ws, doc_id)),
    Json(
      serde_json::from_value::<BatchEditsRequest>(json!({
        "expected_seq": 0,
        "edits": [
          {"mode": "replace_section", "anchor": "Setup", "markdown": "Should rollback."},
          {"mode": "find_replace", "find": "DOES_NOT_EXIST", "replace": "nope"}
        ]
      }))
      .unwrap(),
    ),
  )
  .await
  .unwrap_err();
  assert!(fail_err.to_string().contains("rolled back"), "{fail_err}");

  let after_rollback = export_document_markdown(
    State(state.clone()),
    headers.clone(),
    Path((ws, doc_id)),
    Query(serde_json::from_value(json!({})).unwrap()),
  )
  .await
  .unwrap()
  .0;
  let md_after_rb = serde_json::to_value(&after_rollback).unwrap();
  assert!(
    md_after_rb["markdown"]
      .as_str()
      .unwrap()
      .contains("Old setup."),
    "edit #0 must NOT have landed after atomic rollback"
  );

  // 3) Atomic batch success commits all edits in ONE seq increment.
  let ok_batch = apply_document_edits(
    State(state.clone()),
    headers.clone(),
    Path((ws, doc_id)),
    Json(
      serde_json::from_value::<BatchEditsRequest>(json!({
        "expected_seq": 0,
        "edits": [
          {"mode": "replace_section", "anchor": "Setup", "markdown": "Install RDMA-V1."},
          {"mode": "find_replace", "find": "RDMA-V1", "replace": "RDMA-V2", "unique": true},
          {"mode": "set_properties", "properties": {"owner": "ops", "tags": ["gpu", "ib"]}}
        ]
      }))
      .unwrap(),
    ),
  )
  .await
  .unwrap()
  .0;
  assert_eq!(ok_batch["ok"], true);
  assert_eq!(ok_batch["atomic"], true);
  assert_eq!(ok_batch["seq"], 1, "single transaction = +1 seq");
  assert_eq!(ok_batch["applied"], 3);

  // 4) Slim ack on PATCH /markdown omits `snapshot` while advancing seq.
  let slim = update_document_markdown(
    State(state.clone()),
    headers.clone(),
    Path((ws, doc_id)),
    Json(
      serde_json::from_value::<UpdateMarkdownRequest>(json!({
        "mode": "append",
        "markdown": "Tail note.",
        "expected_seq": 1,
        "ack": "slim"
      }))
      .unwrap(),
    ),
  )
  .await
  .unwrap()
  .0;
  assert_eq!(slim["ok"], true);
  assert_eq!(slim["seq"], 2);
  assert!(
    slim.get("snapshot").is_none(),
    "slim ack must omit snapshot"
  );

  // 5) PATCH /properties updates front matter cleanly.
  let props = update_document_properties(
    State(state.clone()),
    headers.clone(),
    Path((ws, doc_id)),
    Json(
      serde_json::from_value::<UpdatePropertiesRequest>(json!({
        "properties": {"status": "ready", "owner": null},
        "expected_seq": 2
      }))
      .unwrap(),
    ),
  )
  .await
  .unwrap()
  .0;
  assert_eq!(props["ok"], true);
  assert_eq!(props["seq"], 3);

  // 6) Batch outline mode returns headings with block_count & char_count in 1 call.
  let outlines = batch_read_documents(
    State(state.clone()),
    headers.clone(),
    Path(ws),
    Json(
      serde_json::from_value::<BatchReadRequest>(json!({
        "document_ids": [doc_id],
        "mode": "outline"
      }))
      .unwrap(),
    ),
  )
  .await
  .unwrap()
  .0;
  let outlines_val = serde_json::to_value(&outlines).unwrap();
  assert!(outlines_val["documents"][0]["markdown"].is_null());
  assert_eq!(outlines_val["documents"][0]["outline"]["seq"], 3);
  assert!(
    outlines_val["documents"][0]["outline"]["headings"][0]["block_count"]
      .as_u64()
      .unwrap()
      >= 1
  );
}

#[tokio::test]
async fn mcp_v2_pg_resolve_path_and_batch_create_conflict_and_folder_guard() {
  let Some(db) = pool().await else { return };
  let user = seed_user(&db).await;
  let ws_name = format!("notes-{}", Uuid::new_v4().simple());
  let ws = seed_workspace(&db, user, &ws_name).await;
  let state = test_state(&db);
  let headers = bearer_headers(user);

  // Create folder chain + 2 pages in one call.
  let created = batch_create_documents(
    State(state.clone()),
    headers.clone(),
    Path(ws),
    Json(
      serde_json::from_value::<BatchCreateDocumentsRequest>(json!({
        "parent_path": "alpha/beta",
        "create_parents": true,
        "items": [
          {"name": "Spec", "markdown": "v1"},
          {"name": "Notes", "markdown": "hello"}
        ]
      }))
      .unwrap(),
    ),
  )
  .await
  .unwrap()
  .0;
  assert_eq!(created["results"].as_array().unwrap().len(), 2);

  // Resolve full path including workspace name in 1 call.
  let resolved = resolve_path(
    State(state.clone()),
    headers.clone(),
    Query(ResolvePathQuery {
      path: format!("{ws_name}/alpha/beta/Spec"),
      workspace_id: None,
    }),
  )
  .await
  .unwrap()
  .0;
  assert_eq!(resolved["found"], true);
  assert_eq!(resolved["workspace_id"], json!(ws));
  assert_eq!(resolved["object_id"], created["results"][0]["document_id"]);
  assert_eq!(resolved["is_folder"], false);

  // Conflict policy "replace" updates the existing Spec page in place.
  let replaced = batch_create_documents(
    State(state.clone()),
    headers.clone(),
    Path(ws),
    Json(
      serde_json::from_value::<BatchCreateDocumentsRequest>(json!({
        "parent_path": "alpha/beta",
        "on_conflict": "replace",
        "items": [{"name": "Spec", "markdown": "v2 replaced"}]
      }))
      .unwrap(),
    ),
  )
  .await
  .unwrap()
  .0;
  assert_eq!(replaced["results"][0]["action"], "replaced");
  assert_eq!(
    replaced["results"][0]["document_id"],
    created["results"][0]["document_id"]
  );

  // Attempting to create a child page under an existing PAGE ("Spec") must be refused!
  let bad = batch_create_documents(
    State(state.clone()),
    headers.clone(),
    Path(ws),
    Json(
      serde_json::from_value::<BatchCreateDocumentsRequest>(json!({
        "parent_path": "alpha/beta/Spec",
        "create_parents": true,
        "items": [{"name": "IllegalChild", "markdown": "no"}]
      }))
      .unwrap(),
    ),
  )
  .await
  .unwrap_err();
  assert!(
    bad.to_string().contains("not a folder"),
    "must refuse nesting under a page: {bad}"
  );
}

/// Operations worked out against an older version of the page are refused
/// instead of undoing what someone else wrote in between.
#[tokio::test]
async fn mcp_v2_pg_document_updates_check_the_version_and_keep_image_references() {
  let Some(db) = pool().await else { return };
  let user = seed_user(&db).await;
  let ws = seed_workspace(&db, user, &format!("ws-{}", Uuid::new_v4().simple())).await;
  let state = test_state(&db);
  let headers = bearer_headers(user);
  let request = serde_json::from_value::<BatchCreateDocumentsRequest>(json!({
    "items": [{ "name": "Plan", "markdown": "- [ ] ship" }]
  }))
  .unwrap();
  let created = batch_create_documents(
    State(state.clone()),
    headers.clone(),
    Path(ws),
    Json(request),
  )
  .await
  .unwrap()
  .0;
  let doc: Uuid = serde_json::from_value(created["results"][0]["document_id"].clone()).unwrap();

  let page = bootstrap_document(State(state.clone()), headers.clone(), Path((ws, doc)))
    .await
    .unwrap()
    .0;
  let page = serde_json::to_value(page).unwrap();
  let seq = page["document"]["current_seq"].as_i64().unwrap();
  let root = page["snapshot"]["payload"]["root_block_id"].clone();
  let file = Uuid::new_v4();
  let send = |expected: Option<i64>, id: &str| {
    let body = json!({
      "expected_seq": expected,
      "operations": [{
        "type": "insert_block", "parent_id": root, "index": 0,
        "block": { "id": id, "type": "image", "children": [], "data": {
          "url": format!("/api/workspaces/{ws}/files/{file}/blob/a.png")
        }}
      }]
    });
    apply_document_update(
      State(state.clone()),
      headers.clone(),
      Path((ws, doc)),
      Json(serde_json::from_value(body).unwrap()),
    )
  };
  let done = serde_json::to_value(send(Some(seq), "img1").await.unwrap().0).unwrap();
  let blocks = done["snapshot"]["payload"]["blocks"].as_array().unwrap();
  let image = blocks.iter().find(|b| b["id"] == "img1").unwrap();
  assert_eq!(image["data"]["file_id"], json!(file), "{image}");

  let stale = send(Some(seq), "img2").await.unwrap_err();
  assert!(
    matches!(stale, mica_infra::ApiError::Conflict(_)),
    "{stale:?}"
  );
  // Clients that do not send a version keep working.
  assert!(send(None, "img3").await.is_ok());
}

/// New pages were committed before the existing ones were written, so an item
/// that failed there left the call half done.
#[tokio::test]
async fn mcp_v2_pg_batch_create_leaves_nothing_behind_when_one_item_fails() {
  let Some(db) = pool().await else { return };
  let user = seed_user(&db).await;
  let ws = seed_workspace(&db, user, &format!("ws-{}", Uuid::new_v4().simple())).await;
  let state = test_state(&db);
  let headers = bearer_headers(user);
  let send = |body: serde_json::Value| {
    batch_create_documents(
      State(state.clone()),
      headers.clone(),
      Path(ws),
      Json(serde_json::from_value::<BatchCreateDocumentsRequest>(body).unwrap()),
    )
  };
  let created = send(json!({ "items": [
    { "name": "Good", "markdown": "v1" },
    { "name": "Broken", "markdown": "v1" },
  ]}))
  .await
  .unwrap()
  .0;
  let id = |i: usize| -> Uuid {
    serde_json::from_value(created["results"][i]["document_id"].clone()).unwrap()
  };
  sqlx::query("UPDATE document_yrs_base SET state = '\\xff' WHERE document_id = $1")
    .bind(id(1))
    .execute(&db)
    .await
    .unwrap();

  let batch = json!({ "on_conflict": "append", "items": [
    { "name": "New", "markdown": "n" },
    { "name": "Good", "markdown": "v2" },
    { "name": "Broken", "markdown": "v2" },
  ]});
  send(batch.clone()).await.unwrap_err();
  let names: Vec<String> =
    sqlx::query_scalar("SELECT name FROM views WHERE workspace_id = $1 ORDER BY name")
      .bind(ws)
      .fetch_all(&db)
      .await
      .unwrap();
  assert_eq!(names, ["Broken", "Good"]);
  let text = |doc: Uuid| {
    sqlx::query_scalar::<_, String>(
      "SELECT content_text FROM document_yrs_base WHERE document_id = $1",
    )
    .bind(doc)
    .fetch_one(&db)
  };
  assert!(!text(id(0)).await.unwrap().contains("v2"));

  // The same call goes through once the page is readable, in the order asked.
  sqlx::query(
    "UPDATE document_yrs_base SET state = (SELECT state FROM document_yrs_base WHERE document_id = $2) \
     WHERE document_id = $1",
  )
  .bind(id(1))
  .bind(id(0))
  .execute(&db)
  .await
  .unwrap();
  let done = send(batch).await.unwrap().0;
  let actions: Vec<_> = done["results"].as_array().unwrap().iter().collect();
  assert_eq!(actions[0]["action"], "created");
  assert_eq!(actions[1]["document_id"], json!(id(0)));
  assert!(actions.iter().all(|r| r["seq"].is_i64()), "{done}");
  assert!(text(id(0)).await.unwrap().contains("v2"));
}
