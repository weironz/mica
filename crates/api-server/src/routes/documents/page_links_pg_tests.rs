//! Links between pages as an agent writes and reads them, on a real Postgres.

use axum::{
  Json,
  extract::{Path, Query, State},
  http::{HeaderMap, header::AUTHORIZATION},
};
use mica_app_core::{AppState, page_links};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;
use uuid::Uuid;

use super::*;

const JWT_SECRET: &str = "page-links-pg-test-secret";
const SITE: &str = "https://notes.test";

struct Fixture {
  state: AppState,
  headers: HeaderMap,
  user: Uuid,
  ws: Uuid,
}

fn from<T: serde::de::DeserializeOwned>(value: Value) -> T {
  serde_json::from_value(value).unwrap()
}

impl Fixture {
  async fn new() -> Option<Self> {
    let url = mica_infra::test_database_url()?;
    let db = PgPool::connect(&url).await.unwrap();
    mica_infra::run_migrations(&db).await.unwrap();
    let mut config = mica_infra::AppConfig::from_env().unwrap();
    config.jwt_secret = JWT_SECRET.into();
    config.environment = mica_infra::Environment::Test;
    config.app_base_url = SITE.into();
    let state = AppState::new(config, db, Arc::new(mica_infra::LogMailer));
    let user = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,email,display_name,password_hash) VALUES($1,$2,'T','x')")
      .bind(user)
      .bind(format!("{user}@page-links.test"))
      .execute(&state.db)
      .await
      .unwrap();
    let ws = Self::workspace(&state.db, user).await;
    let claims = json!({ "sub": user, "exp": chrono::Utc::now().timestamp() + 3600 });
    let token = jsonwebtoken::encode(
      &jsonwebtoken::Header::default(),
      &claims,
      &jsonwebtoken::EncodingKey::from_secret(JWT_SECRET.as_bytes()),
    )
    .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(AUTHORIZATION, format!("Bearer {token}").parse().unwrap());
    Some(Self {
      state,
      headers,
      user,
      ws,
    })
  }

  async fn workspace(db: &PgPool, user: Uuid) -> Uuid {
    let ws = Uuid::new_v4();
    sqlx::query("INSERT INTO workspaces(id,name,owner_id) VALUES($1,'W',$2)")
      .bind(ws)
      .bind(user)
      .execute(db)
      .await
      .unwrap();
    sqlx::query(
      "INSERT INTO workspace_members(workspace_id,user_id,role,position) VALUES($1,$2,'owner','1')",
    )
    .bind(ws)
    .bind(user)
    .execute(db)
    .await
    .unwrap();
    ws
  }

  fn state(&self) -> (State<AppState>, HeaderMap) {
    (State(self.state.clone()), self.headers.clone())
  }

  /// Create pages: (folder, name, Markdown). The replies, with `view` and `doc` ids.
  async fn create(&self, pages: &[(&str, &str, &str)]) -> Vec<(Uuid, Uuid, Value)> {
    let items: Vec<Value> = pages
      .iter()
      .map(|(folder, name, md)| json!({ "sub_path": folder, "name": name, "markdown": md }))
      .collect();
    let (state, headers) = self.state();
    let request = json!({ "create_parents": true, "items": items });
    let reply = batch_create_documents(state, headers, Path(self.ws), Json(from(request)))
      .await
      .unwrap()
      .0;
    let results = reply["results"].as_array().unwrap().iter();
    results
      .map(|r| {
        let id = |key: &str| from(r[key].clone());
        (
          id("view_id"),
          id("document_id"),
          r["unresolved_links"].clone(),
        )
      })
      .collect()
  }

  async fn read(&self, doc: Uuid, stored_links: bool) -> String {
    let (state, headers) = self.state();
    let query = from(json!({ "stored_links": stored_links }));
    let reply = export_document_markdown(state, headers, Path((self.ws, doc)), Query(query)).await;
    let reply = json!(reply.unwrap().0);
    reply["markdown"].as_str().unwrap().to_string()
  }

  async fn connect(&self) -> usize {
    let connected = page_links::connect_workspace(&self.state.db, self.ws).await;
    connected.unwrap().len()
  }

  async fn backlinks(&self, view: Uuid) -> Vec<Uuid> {
    let found = super::search::scan_backlinks(&self.state.db, self.ws, view).await;
    found.unwrap().iter().map(|link| link.view_id).collect()
  }

  /// What must not move when a link is only stored differently.
  async fn traces(&self, doc: Uuid) -> Value {
    sqlx::query_scalar(
      "SELECT json_build_array(d.current_seq, d.updated_at,
         (SELECT count(*) FROM document_yrs_versions v WHERE v.document_id = d.id),
         (SELECT sum(edit_events) FROM writing_activity_doc_hourly a WHERE a.document_id = d.id))
       FROM documents d WHERE d.id = $1",
    )
    .bind(doc)
    .fetch_one(&self.state.db)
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
        .execute(&self.state.db)
        .await
        .unwrap();
    }
  }
}

/// The case this was built for: an agent writes a page that links to one it has not
/// written yet, by path.
#[tokio::test]
async fn page_links_pg_a_link_may_come_before_its_page() {
  let Some(f) = Fixture::new().await else {
    return;
  };
  let text = "看 [bk](./bk-cmdb.md#安装)\n\n| A |\n| --- |\n| [总览](../总览%20\\(1\\).md) |";
  let (home, home_doc, open) = f.create(&[("cmdb", "对比", text)]).await.remove(0);
  assert_eq!(open, json!(["../总览%20(1).md", "./bk-cmdb.md#安装"]));
  assert_eq!(f.connect().await, 0, "nothing to link to yet");

  let before = f.traces(home_doc).await;
  let made = f
    .create(&[("cmdb", "bk-cmdb", "x"), ("", "总览 (1)", "x")])
    .await;
  assert_eq!(f.connect().await, 1);
  assert_eq!(f.connect().await, 0, "once is enough");
  let (bk, top) = (made[0].0, made[1].0);
  assert_eq!(f.backlinks(bk).await, [home]);
  assert_eq!(f.backlinks(top).await, [home], "a link in a table cell");
  assert_eq!(f.traces(home_doc).await, before);

  let stored = f.read(home_doc, true).await;
  assert!(
    stored.contains(&format!("[bk](/page/{bk}#安装)")),
    "{stored}"
  );
  let read = f.read(home_doc, false).await;
  assert!(read.contains("[bk](./bk-cmdb.md#安装)"), "{read}");
  assert!(read.contains("[总览](../总览%20%281%29.md)"), "{read}");

  // Writing back what was read changes nothing.
  let (state, headers) = f.state();
  let request = json!({ "mode": "replace_all", "markdown": read, "ack": "slim" });
  let path = Path((f.ws, home_doc));
  let ack = update_document_markdown(state, headers, path, Json(from(request))).await;
  assert_eq!(ack.unwrap().0.get("unresolved_links"), None);
  f.connect().await;
  assert_eq!(f.read(home_doc, true).await, stored);

  // The path follows the page.
  let (state, headers) = f.state();
  let rename = Json(from(json!({ "name": "蓝鲸" })));
  let _ = update_view(state, headers, Path((f.ws, bk)), rename)
    .await
    .unwrap();
  let (state, headers) = f.state();
  let up = Json(from(json!({ "parent_view_id": null })));
  let _ = move_view(state, headers, Path((f.ws, bk)), up)
    .await
    .unwrap();
  let read = f.read(home_doc, false).await;
  assert!(read.contains("[bk](../蓝鲸.md#安装)"), "{read}");

  // No path leads to a deleted page; its address still names it.
  sqlx::query("UPDATE views SET is_deleted = true WHERE id = $1")
    .bind(bk)
    .execute(&f.state.db)
    .await
    .unwrap();
  let read = f.read(home_doc, false).await;
  assert!(
    read.contains(&format!("[bk]({SITE}/page/{bk}#安装)")),
    "{read}"
  );
  f.cleanup().await;
}

#[tokio::test]
async fn page_links_pg_pages_of_one_batch_link_to_each_other() {
  let Some(f) = Fixture::new().await else {
    return;
  };
  let made = f
    .create(&[
      (
        "g",
        "A",
        "[b](./B.md) [x](https://x.test/B.md) [no](./Nope.md)",
      ),
      ("g", "B", "[a](A.md) [[A]]"),
    ])
    .await;
  assert_eq!(made[0].2, json!(["./Nope.md"]));
  assert_eq!(made[1].2, Value::Null);
  f.connect().await;
  assert_eq!(f.backlinks(made[0].0).await, [made[1].0]);
  assert_eq!(f.backlinks(made[1].0).await, [made[0].0]);
  let read = f.read(made[1].1, false).await;
  assert!(read.starts_with("[a](./A.md) "), "{read}");
  assert!(!read.contains("[A]("), "[[A]] is plain text: {read}");
  f.cleanup().await;
}

/// `mica://` links in stored pages, from before, are replaced; and one that comes back
/// with an old version or an old app is too.
#[tokio::test]
async fn page_links_pg_the_old_form_is_replaced() {
  let Some(f) = Fixture::new().await else {
    return;
  };
  let (target, _, _) = f.create(&[("", "T", "x")]).await.remove(0);
  let gone = Uuid::new_v4();
  let text = format!("[t](mica://page/{target}) [gone](mica://page/{gone})");
  let (page, doc, open) = f.create(&[("", "P", &text)]).await.remove(0);
  assert_eq!(open, Value::Null, "not something the writer has to fix");
  // As the migration leaves an existing row.
  sqlx::query(
    "UPDATE document_yrs_base SET open_links = NULL, link_targets = '{}' WHERE document_id = $1",
  )
  .bind(doc)
  .execute(&f.state.db)
  .await
  .unwrap();
  mica_app_core::sync::backfill_derived_columns(&f.state.db)
    .await
    .unwrap();
  let open = page_links::open_workspaces(&f.state.db).await.unwrap();
  assert!(open.contains(&f.ws));
  let before = f.traces(doc).await;
  assert_eq!(f.connect().await, 1);
  assert_eq!(f.traces(doc).await, before);
  assert_eq!(
    f.read(doc, true).await,
    format!("[t](/page/{target}) [gone](/page/{gone})")
  );
  assert_eq!(
    f.read(doc, false).await,
    format!("[t](./T.md) [gone]({SITE}/page/{gone})")
  );
  assert_eq!(f.backlinks(target).await, [page]);
  let open = page_links::open_workspaces(&f.state.db).await.unwrap();
  assert!(!open.contains(&f.ws));
  f.cleanup().await;
}

#[tokio::test]
async fn page_links_pg_an_address_leads_to_the_page_for_members_only() {
  let Some(f) = Fixture::new().await else {
    return;
  };
  let (view, doc, _) = f.create(&[("", "P", "x")]).await.remove(0);
  let (state, headers) = f.state();
  let found = locate_page(state, headers, Path(view)).await.unwrap().0;
  assert_eq!(found["workspace_id"], json!(f.ws));
  assert_eq!(found["document_id"], json!(doc));

  let other = Fixture::new().await.unwrap();
  let (state, headers) = other.state();
  let refused = locate_page(state, headers, Path(view)).await;
  assert!(matches!(refused, Err(mica_infra::ApiError::NotFound)));

  // A link to a page of another workspace of the same server is its address.
  let link = format!("[p]({SITE}/page/{view})");
  let (_, doc, open) = other.create(&[("", "Q", &link)]).await.remove(0);
  assert_eq!(open, Value::Null);
  assert_eq!(other.connect().await, 0);
  assert_eq!(other.read(doc, false).await, link);
  // To a page of the same workspace, it is the same link as any other.
  let (_, doc, _) = f.create(&[("", "R", &link)]).await.remove(0);
  f.connect().await;
  assert_eq!(f.read(doc, true).await, format!("[p](/page/{view})"));
  f.cleanup().await;
  other.cleanup().await;
}
