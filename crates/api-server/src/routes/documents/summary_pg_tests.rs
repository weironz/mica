use super::summaries::load;
use mica_api_types::page_summaries::{Filter, Query, Request, Sort};
use mica_infra::ApiError;
use sqlx::PgPool;
use uuid::Uuid;

async fn view(
  db: &PgPool,
  ws: Uuid,
  user: Uuid,
  parent: Option<Uuid>,
  kind: &str,
  title: &str,
) -> Uuid {
  let id = Uuid::new_v4();
  sqlx::query("INSERT INTO views(id,workspace_id,parent_view_id,object_id,object_type,name,position,created_by,created_at,updated_at) VALUES($1,$2,$3,$1,$4::object_type,$5,'01',$6,'2026-01-01T00:00:00Z','2026-02-01T00:00:00Z')")
  .bind(id).bind(ws).bind(parent).bind(kind).bind(title).bind(user).execute(db).await.unwrap();
  id
}

#[tokio::test]
async fn page_summaries_pg_filters_projects_pages_and_rechecks_membership() {
  let Some(url) = mica_infra::test_database_url() else {
    return;
  };
  let db = PgPool::connect(&url).await.unwrap();
  let user = Uuid::new_v4();
  let ws = Uuid::new_v4();
  sqlx::query("INSERT INTO users(id,email,display_name,password_hash) VALUES($1,$2,'Summary','x')")
    .bind(user)
    .bind(format!("{user}@summary.test"))
    .execute(&db)
    .await
    .unwrap();
  sqlx::query("INSERT INTO workspaces(id,name,owner_id) VALUES($1,'Summary test',$2)")
    .bind(ws)
    .bind(user)
    .execute(&db)
    .await
    .unwrap();
  sqlx::query(
    "INSERT INTO workspace_members(workspace_id,user_id,role,position) VALUES($1,$2,'owner','01')",
  )
  .bind(ws)
  .bind(user)
  .execute(&db)
  .await
  .unwrap();
  let root = view(&db, ws, user, None, "folder", "Allowed").await;
  let foreign = Uuid::new_v4();
  sqlx::query("INSERT INTO workspaces(id,name,owner_id) VALUES($1,'Elsewhere',$2)")
    .bind(foreign)
    .bind(user)
    .execute(&db)
    .await
    .unwrap();
  view(&db, foreign, user, None, "document", "Other workspace %").await;
  let child = view(&db, ws, user, Some(root), "folder", "Nested").await;
  let other = view(&db, ws, user, None, "folder", "Elsewhere").await;
  let a = view(&db, ws, user, Some(child), "document", "A%").await;
  let b = view(&db, ws, user, Some(child), "document", "B%").await;
  view(&db, ws, user, Some(child), "database", "Not a note %").await;
  let trash = view(&db, ws, user, Some(child), "document", "Trash%").await;
  view(&db, ws, user, Some(other), "document", "not authorized %").await;
  sqlx::query("UPDATE views SET is_deleted=true WHERE id=$1")
    .bind(trash)
    .execute(&db)
    .await
    .unwrap();
  let mut req = Request {
    expected_user: user,
    granted_folder: Some(root),
    query: Query {
      filter: Filter {
        folder: Some(child),
        title_contains: "%".into(),
        from: Some("2026-02-01T00:00:00Z".parse().unwrap()),
        until: Some("2026-02-02T00:00:00Z".parse().unwrap()),
        ..Filter::default()
      },
      limit: 1,
      cursor: None,
    },
  };
  let mut stable = [a, b];
  stable.sort();
  let first = load(&db, user, ws, &req).await.unwrap();
  assert_eq!(first.items[0].id, stable[0]);
  let fields = serde_json::to_value(&first.items[0]).unwrap();
  assert_eq!(fields.as_object().unwrap().len(), 4);
  assert_eq!(fields["created_at"], "2026-01-01T00:00:00Z");
  req.query.cursor = first.next;
  let second = load(&db, user, ws, &req).await.unwrap();
  assert_eq!(second.items[0].id, stable[1]);
  assert!(second.next.is_none());
  req.query.filter.sort = Sort::Title;
  assert!(matches!(
    load(&db, user, ws, &req).await,
    Err(ApiError::BadRequest(_))
  ));
  req.query.cursor = None;
  req.query.filter.descending = true;
  assert_eq!(load(&db, user, ws, &req).await.unwrap().items[0].id, b);
  // A body edit advances documents.updated_at without renaming its view. The
  // existing API tree used by the offline mirror must agree with the online query.
  sqlx::query("INSERT INTO documents(id,workspace_id,root_block_id,created_by,created_at,updated_at) VALUES($1,$2,'root',$3,'2026-01-01T00:00:00Z','2026-02-01T15:00:00Z')")
    .bind(a).bind(ws).bind(user).execute(&db).await.unwrap();
  req.query.filter.sort = Sort::Modified;
  let listing = serde_json::from_value(serde_json::json!({})).unwrap();
  let mut mirror = super::fetch_views_filtered(&db, ws, &listing)
    .await
    .unwrap();
  // A device vault can also contain notes created locally with the page tag.
  mirror
    .iter_mut()
    .find(|row| row.id == b)
    .unwrap()
    .object_type = "page".into();
  let expected = req.query.project(ws, Some(root), &mirror).unwrap();
  let online = load(&db, user, ws, &req).await.unwrap();
  assert_eq!(online.items, expected.items);
  assert_eq!(online.items[0].id, a);
  assert_eq!(
    online.items[0].updated_at.unwrap().to_rfc3339(),
    "2026-02-01T15:00:00+00:00"
  );
  sqlx::query("UPDATE views SET parent_view_id=$1 WHERE id=$2")
    .bind(other)
    .bind(b)
    .execute(&db)
    .await
    .unwrap();
  req.query.filter.page_id = Some(b);
  assert!(load(&db, user, ws, &req).await.unwrap().items.is_empty());
  assert!(matches!(
    load(&db, Uuid::new_v4(), ws, &req).await,
    Err(ApiError::Forbidden)
  ));
  assert!(matches!(
    load(&db, user, foreign, &req).await,
    Err(ApiError::NotFound)
  ));
  sqlx::query("DELETE FROM workspace_members WHERE workspace_id=$1")
    .bind(ws)
    .execute(&db)
    .await
    .unwrap();
  assert!(matches!(
    load(&db, user, ws, &req).await,
    Err(ApiError::NotFound)
  ));
  sqlx::query("DELETE FROM workspaces WHERE id IN ($1,$2)")
    .bind(ws)
    .bind(foreign)
    .execute(&db)
    .await
    .unwrap();
  sqlx::query("DELETE FROM users WHERE id=$1")
    .bind(user)
    .execute(&db)
    .await
    .unwrap();
}
