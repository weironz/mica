use super::*;
use axum::{
  body::Body,
  http::{Request, StatusCode},
};
use tower::ServiceExt;

async fn exercise_http_route(db: &PgPool, ws: Uuid, viewer: Uuid) {
  let mut config = mica_infra::AppConfig::from_env().unwrap();
  config.environment = mica_infra::Environment::Test;
  config.jwt_secret = "board-route-test-key".to_owned();
  let bearer = jsonwebtoken::encode(
    &jsonwebtoken::Header::default(),
    &serde_json::json!({ "sub": viewer.to_string(), "exp": chrono::Utc::now().timestamp() + 3600 }),
    &jsonwebtoken::EncodingKey::from_secret(config.jwt_secret.as_bytes()),
  )
  .unwrap();
  let state = AppState::new(
    config,
    db.clone(),
    std::sync::Arc::new(mica_infra::LogMailer),
  );
  let app = crate::routes::layered_api(&state).with_state(state);
  let uri = format!("/workspaces/{ws}/board");
  let get = Request::get(&uri)
    .header("Authorization", format!("Bearer {bearer}"))
    .body(Body::empty())
    .unwrap();
  let result = app.clone().oneshot(get).await.unwrap();
  assert_eq!(result.status(), StatusCode::OK);
  let body = axum::body::to_bytes(result.into_body(), MAX_JSON_BYTES)
    .await
    .unwrap();
  let initial: WorkspaceBoardState = serde_json::from_slice(&body).unwrap();
  assert!(!initial.can_write);
  let request = WorkspaceBoardUpdate {
    update: initial.update,
  };
  let post = Request::post(&uri)
    .header("Authorization", format!("Bearer {bearer}"))
    .header("Content-Type", "application/json")
    .body(Body::from(serde_json::to_vec(&request).unwrap()))
    .unwrap();
  assert_eq!(
    app.oneshot(post).await.unwrap().status(),
    StatusCode::FORBIDDEN
  );
}

async fn member(db: &PgPool, workspace: Uuid, user: Uuid, role: &str) {
  sqlx::query("INSERT INTO workspace_members(workspace_id,user_id,role,position) VALUES ($1,$2,$3::workspace_role,'0')")
    .bind(workspace).bind(user).bind(role).execute(db).await.unwrap();
}

fn replica(state: &WorkspaceBoardState) -> BoardDoc {
  let doc = BoardDoc::default();
  doc
    .apply_update(&STANDARD.decode(&state.update).unwrap())
    .unwrap();
  doc
}

fn export(doc: &BoardDoc) -> WorkspaceBoardUpdate {
  WorkspaceBoardUpdate {
    update: STANDARD.encode(doc.encode_state_as_update()),
  }
}

#[tokio::test]
async fn workspace_board_pg_concurrent_open_merge_reject_and_reopen() {
  let Some(url) = mica_infra::test_database_url() else {
    return;
  };
  let db = PgPool::connect(&url).await.unwrap();
  let ws = Uuid::new_v4();
  let owner = Uuid::new_v4();
  let viewer = Uuid::new_v4();
  let editor = Uuid::new_v4();
  for user in [owner, viewer, editor] {
    sqlx::query(
      "INSERT INTO users(id,email,display_name,password_hash) VALUES($1,$2,'Board test','x')",
    )
    .bind(user)
    .bind(format!("{user}@board.test"))
    .execute(&db)
    .await
    .unwrap();
  }
  sqlx::query("INSERT INTO workspaces(id,name,owner_id) VALUES($1,'Board test',$2)")
    .bind(ws)
    .bind(owner)
    .execute(&db)
    .await
    .unwrap();
  member(&db, ws, owner, "owner").await;
  member(&db, ws, viewer, "viewer").await;
  member(&db, ws, editor, "editor").await;
  assert!(matches!(
    board_state(&db, ws, Uuid::new_v4(), None).await,
    Err(ApiError::NotFound)
  ));
  let (first, second) = tokio::join!(
    board_state(&db, ws, viewer, None),
    board_state(&db, ws, editor, None)
  );
  let first = first.unwrap();
  let second = second.unwrap();
  assert_eq!(first.update, second.update);
  assert!(!first.can_write);
  assert!(second.can_write);
  exercise_http_route(&db, ws, viewer).await;
  let a = replica(&first);
  let b = replica(&first);
  a.move_node("n1", 550.0, 123.0);
  b.set_node_text("n1", "concurrent");
  assert!(matches!(
    board_state(&db, ws, viewer, Some(export(&a))).await,
    Err(ApiError::Forbidden)
  ));
  let (move_result, text_result) = tokio::join!(
    board_state(&db, ws, owner, Some(export(&a))),
    board_state(&db, ws, editor, Some(export(&b)))
  );
  move_result.unwrap();
  text_result.unwrap();
  // Replaying a request after its response was lost preserves both edits.
  let saved = board_state(&db, ws, owner, Some(export(&a))).await.unwrap();
  let snap = replica(&saved).to_snapshot();
  let node = snap.nodes.iter().find(|n| n.id == "n1").unwrap();
  assert_eq!(
    (node.x, node.y, node.text.as_str()),
    (550.0, 123.0, "concurrent")
  );
  for bad in [
    "!".to_string(),
    STANDARD.encode([0xff]),
    export(&BoardDoc::default()).update,
  ] {
    let rejected = board_state(&db, ws, owner, Some(WorkspaceBoardUpdate { update: bad })).await;
    assert!(matches!(rejected, Err(ApiError::BadRequest(_))));
  }
  assert_eq!(
    saved.update,
    board_state(&db, ws, viewer, None).await.unwrap().update
  );
  sqlx::query("DELETE FROM workspaces WHERE id=$1")
    .bind(ws)
    .execute(&db)
    .await
    .unwrap();
  assert!(
    sqlx::query_scalar::<_, Vec<u8>>("SELECT state FROM workspace_boards WHERE workspace_id=$1")
      .bind(ws)
      .fetch_optional(&db)
      .await
      .unwrap()
      .is_none()
  );
  sqlx::query("DELETE FROM users WHERE id=ANY($1)")
    .bind([owner, viewer, editor].as_slice())
    .execute(&db)
    .await
    .unwrap();
}

#[test]
fn oversized_wire_state_is_rejected() {
  let input = STANDARD.encode(vec![0; MAX_STATE_BYTES + 1]);
  assert!(matches!(
    merged_state(&[], &input),
    Err(ApiError::BadRequestCode("board_too_large", _))
  ));
}
