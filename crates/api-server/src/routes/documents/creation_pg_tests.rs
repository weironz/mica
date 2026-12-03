use super::creation::create;
use mica_api_types::page_creation::{CreateRequest, NewPage};
use mica_infra::ApiError;
use uuid::Uuid;

#[tokio::test]
async fn plugin_creation_pg_concurrent_retry_checks_scope_role_and_never_resurrects() {
  let Some(url) = mica_infra::test_database_url() else {
    return;
  };
  let db = sqlx::PgPool::connect(&url).await.unwrap();
  mica_infra::run_migrations(&db).await.unwrap();
  let user = Uuid::new_v4();
  let ws = Uuid::new_v4();
  sqlx::query("INSERT INTO users(id,email,display_name,password_hash) VALUES($1,$2,'Create','x')")
    .bind(user)
    .bind(format!("{user}@create.test"))
    .execute(&db)
    .await
    .unwrap();
  sqlx::query("INSERT INTO workspaces(id,name,owner_id) VALUES($1,'Create',$2)")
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
  let root = Uuid::new_v4();
  let nested = Uuid::new_v4();
  let outside = Uuid::new_v4();
  for (id, parent) in [(root, None), (nested, Some(root)), (outside, None)] {
    sqlx::query("INSERT INTO views(id,workspace_id,parent_view_id,object_id,object_type,name,position,created_by) VALUES($1,$2,$3,$1,'folder','folder','01',$4)").bind(id).bind(ws).bind(parent).bind(user).execute(&db).await.unwrap();
  }
  let req = CreateRequest {
    expected_user: user,
    granted_folder: Some(root),
    page: NewPage {
      operation: Uuid::new_v4(),
      folder: Some(nested),
      title: "新笔记".into(),
      markdown: "中文与 😀".into(),
    },
  };
  let (first, second) = tokio::join!(create(&db, user, ws, &req), create(&db, user, ws, &req));
  let first = first.unwrap();
  assert_eq!(first, second.unwrap());
  let content: String =
    sqlx::query_scalar("SELECT content_text FROM document_yrs_base WHERE document_id=$1")
      .bind(first.document_id)
      .fetch_one(&db)
      .await
      .unwrap();
  assert!(content.contains("中文与 😀"));
  let mut changed = req.clone();
  changed.page.markdown.push('!');
  assert!(matches!(
    create(&db, user, ws, &changed).await,
    Err(ApiError::BadRequest(_))
  ));
  let mut fresh = req.clone();
  fresh.page.operation = Uuid::new_v4();
  fresh.page.folder = Some(outside);
  assert!(matches!(
    create(&db, user, ws, &fresh).await,
    Err(ApiError::Forbidden)
  ));
  assert!(matches!(
    create(&db, Uuid::new_v4(), ws, &req).await,
    Err(ApiError::Forbidden)
  ));
  sqlx::query("UPDATE views SET is_deleted=true WHERE id=$1")
    .bind(first.view_id)
    .execute(&db)
    .await
    .unwrap();
  assert!(matches!(
    create(&db, user, ws, &req).await,
    Err(ApiError::NotFound)
  ));
  sqlx::query("UPDATE views SET is_deleted=true WHERE id=$1")
    .bind(root)
    .execute(&db)
    .await
    .unwrap();
  fresh.page.folder = Some(nested);
  assert!(matches!(
    create(&db, user, ws, &fresh).await,
    Err(ApiError::NotFound)
  ));
  let viewer = Uuid::new_v4();
  sqlx::query("INSERT INTO users(id,email,display_name,password_hash) VALUES($1,$2,'Viewer','x')")
    .bind(viewer)
    .bind(format!("{viewer}@create.test"))
    .execute(&db)
    .await
    .unwrap();
  sqlx::query(
    "INSERT INTO workspace_members(workspace_id,user_id,role,position) VALUES($1,$2,'viewer','02')",
  )
  .bind(ws)
  .bind(viewer)
  .execute(&db)
  .await
  .unwrap();
  let mut read_only = req.clone();
  read_only.expected_user = viewer;
  assert!(matches!(
    create(&db, viewer, ws, &read_only).await,
    Err(ApiError::Forbidden)
  ));
  let count: i64 = sqlx::query_scalar("SELECT count(*) FROM documents WHERE workspace_id=$1")
    .bind(ws)
    .fetch_one(&db)
    .await
    .unwrap();
  assert_eq!(count, 1);
  sqlx::query("DELETE FROM workspaces WHERE id=$1")
    .bind(ws)
    .execute(&db)
    .await
    .unwrap();
  sqlx::query("DELETE FROM users WHERE id IN ($1,$2)")
    .bind(user)
    .bind(viewer)
    .execute(&db)
    .await
    .unwrap();
}
