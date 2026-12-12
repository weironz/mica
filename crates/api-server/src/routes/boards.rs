use std::sync::LazyLock;

use axum::{
  Json,
  extract::{Path, State},
  http::HeaderMap,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use mica_api_types::{WorkspaceBoardState, WorkspaceBoardUpdate};
use mica_app_core::AppState;
use mica_board::{BoardSnapshot, crdt::BoardDoc};
use mica_infra::{ApiError, ApiResult};
use sqlx::PgPool;
use uuid::Uuid;

use super::{auth::user_id_from_headers, documents::permissions_for_role};

const MAX_STATE_BYTES: usize = 4 * 1024 * 1024;
pub(super) const MAX_JSON_BYTES: usize = MAX_STATE_BYTES.div_ceil(3) * 4 + 1024;

// A new board has a single persisted Yrs history. Every replica receives the
// winning insert, including during concurrent first opens on different servers.
static INITIAL_STATE: LazyLock<Vec<u8>> = LazyLock::new(|| {
  BoardDoc::from_snapshot(&BoardSnapshot::template_whiteboard(), None).encode_state_as_update()
});

pub async fn get(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(workspace): Path<Uuid>,
) -> ApiResult<Json<WorkspaceBoardState>> {
  let user = user_id_from_headers(&state, &headers).await?;
  Ok(Json(board_state(&state.db, workspace, user, None).await?))
}

pub async fn merge(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(workspace): Path<Uuid>,
  Json(input): Json<WorkspaceBoardUpdate>,
) -> ApiResult<Json<WorkspaceBoardState>> {
  let user = user_id_from_headers(&state, &headers).await?;
  Ok(Json(
    board_state(&state.db, workspace, user, Some(input)).await?,
  ))
}

fn merged_state(stored: &[u8], incoming: &str) -> ApiResult<Vec<u8>> {
  let too_large = || ApiError::BadRequestCode("board_too_large", "board exceeds 4 MiB".into());
  if incoming.len() > MAX_STATE_BYTES.div_ceil(3) * 4 {
    return Err(too_large());
  }
  let update = STANDARD
    .decode(incoming)
    .map_err(|_| ApiError::BadRequest("invalid board base64".into()))?;
  if update.len() > MAX_STATE_BYTES {
    return Err(too_large());
  }
  // Apply into a request-local Doc. Any decoder panic or rejected update
  // discards the partially modified Doc and rolls back the enclosing transaction.
  let combined = std::panic::catch_unwind(|| -> ApiResult<Vec<u8>> {
    let doc = BoardDoc::default();
    doc
      .apply_update(&update)
      .map_err(|_| ApiError::BadRequest("invalid board update".into()))?;
    doc
      .validate_shared_state()
      .map_err(|_| ApiError::BadRequest("incomplete or invalid board state".into()))?;
    doc
      .apply_update(stored)
      .map_err(|_| ApiError::Internal("invalid stored board".into()))?;
    doc
      .validate_shared_state()
      .map_err(|_| ApiError::BadRequest("invalid merged board".into()))?;
    Ok(doc.encode_state_as_update())
  })
  .map_err(|_| ApiError::BadRequest("invalid board update".into()))??;
  if combined.len() > MAX_STATE_BYTES {
    return Err(too_large());
  }
  Ok(combined)
}

async fn board_state(
  db: &PgPool,
  workspace: Uuid,
  user: Uuid,
  input: Option<WorkspaceBoardUpdate>,
) -> ApiResult<WorkspaceBoardState> {
  super::workspaces::ensure_plaintext_workspace(db, workspace).await?;
  let mut tx = db.begin().await?;
  let role: String = sqlx::query_scalar(
    "SELECT role::text FROM workspace_members WHERE workspace_id=$1 AND user_id=$2 FOR SHARE",
  )
  .bind(workspace)
  .bind(user)
  .fetch_optional(&mut *tx)
  .await?
  .ok_or(ApiError::NotFound)?;
  let can_write = permissions_for_role(&role).can_write;
  if input.is_some() && !can_write {
    return Err(ApiError::Forbidden);
  }
  let sql = if input.is_some() {
    "SELECT state FROM workspace_boards WHERE workspace_id=$1 FOR UPDATE"
  } else {
    "SELECT state FROM workspace_boards WHERE workspace_id=$1"
  };
  let mut bytes: Vec<u8> = match sqlx::query_scalar(sql)
    .bind(workspace)
    .fetch_optional(&mut *tx)
    .await?
  {
    Some(bytes) => bytes,
    None => {
      sqlx::query(
        "INSERT INTO workspace_boards(workspace_id,state) VALUES($1,$2) ON CONFLICT DO NOTHING",
      )
      .bind(workspace)
      .bind(INITIAL_STATE.as_slice())
      .execute(&mut *tx)
      .await?;
      sqlx::query_scalar(sql)
        .bind(workspace)
        .fetch_one(&mut *tx)
        .await?
    }
  };
  if let Some(input) = input {
    bytes = tokio::task::spawn_blocking(move || merged_state(&bytes, &input.update))
      .await
      .map_err(|_| ApiError::Internal("board worker unavailable".into()))??;
    sqlx::query("UPDATE workspace_boards SET state=$2 WHERE workspace_id=$1")
      .bind(workspace)
      .bind(&bytes)
      .execute(&mut *tx)
      .await?;
  }
  tx.commit().await?;
  Ok(WorkspaceBoardState {
    update: STANDARD.encode(bytes),
    can_write,
  })
}

#[cfg(test)]
mod workspace_board_pg;
