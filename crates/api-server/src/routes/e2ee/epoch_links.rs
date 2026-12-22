//! The key chain across epochs (`e2ee_epoch_links`): row n holds epoch n-1's
//! workspace key sealed under epoch n's. The server stores and serves the rows;
//! it can open none of them.

use axum::{
  Json,
  extract::{Path, State},
  http::{HeaderMap, StatusCode},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use mica_api_types::e2ee::{E2eeEpochLink, StoreE2eeEpochLinksRequest};
use mica_app_core::AppState;
use mica_crypto::{EPOCH_LINK_LEN, peek_envelope_epoch};
use mica_infra::{ApiError, ApiResult};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::{decode_mce1_b64, ensure_e2ee_workspace_member};
use crate::routes::auth::existing_user_id_from_headers;

/// All stored links of a workspace, oldest first.
pub(super) async fn load(db: &PgPool, workspace_id: Uuid) -> ApiResult<Vec<E2eeEpochLink>> {
  let rows: Vec<(i32, Vec<u8>)> = sqlx::query_as(
    "SELECT key_epoch, link FROM e2ee_epoch_links WHERE workspace_id = $1 ORDER BY key_epoch",
  )
  .bind(workspace_id)
  .fetch_all(db)
  .await?;
  Ok(
    rows
      .into_iter()
      .map(|(key_epoch, link)| E2eeEpochLink {
        key_epoch,
        link_b64: STANDARD.encode(link),
      })
      .collect(),
  )
}

/// Check a link's framing. Whether it opens can only be judged by a client.
pub(super) fn decode(key_epoch: i32, link_b64: &str) -> ApiResult<Vec<u8>> {
  let link = decode_mce1_b64("epoch_link_b64", link_b64, EPOCH_LINK_LEN)?;
  if key_epoch < 2
    || link.len() != EPOCH_LINK_LEN
    || peek_envelope_epoch(&link) != Ok(key_epoch as u32)
  {
    return Err(ApiError::BadRequest(format!(
      "epoch link does not belong to key_epoch {key_epoch}"
    )));
  }
  Ok(link)
}

/// Store one link; an existing row is only overwritten with `replace`.
pub(super) async fn store(
  tx: &mut Transaction<'_, Postgres>,
  workspace_id: Uuid,
  key_epoch: i32,
  link: &[u8],
  replace: bool,
) -> ApiResult<()> {
  sqlx::query(
    r#"
      INSERT INTO e2ee_epoch_links (workspace_id, key_epoch, link)
      VALUES ($1, $2, $3)
      ON CONFLICT (workspace_id, key_epoch) DO UPDATE
      SET link = EXCLUDED.link, created_at = now()
      WHERE $4
    "#,
  )
  .bind(workspace_id)
  .bind(key_epoch)
  .bind(link)
  .bind(replace)
  .execute(&mut **tx)
  .await?;
  Ok(())
}

/// `POST /api/workspaces/{workspace_id}/e2ee/epoch-links` — A device holding two
/// neighbouring keys fills in links the server lacks (workspaces rotated before
/// links existed). Existing rows are the owner's to replace: anyone else who
/// could overwrite them could cut everybody off from earlier content.
pub async fn store_epoch_links(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(workspace_id): Path<Uuid>,
  Json(payload): Json<StoreE2eeEpochLinksRequest>,
) -> ApiResult<StatusCode> {
  let user_id = existing_user_id_from_headers(&state, &headers).await?;
  let (_, role) = ensure_e2ee_workspace_member(&state.db, workspace_id, user_id).await?;
  if role == "viewer" {
    return Err(ApiError::Forbidden);
  }

  let mut tx = state.db.begin().await?;
  let current: i32 =
    sqlx::query_scalar("SELECT e2ee_key_epoch FROM workspaces WHERE id = $1 FOR SHARE")
      .bind(workspace_id)
      .fetch_optional(&mut *tx)
      .await?
      .ok_or(ApiError::NotFound)?;
  for link in &payload.links {
    if link.key_epoch > current {
      return Err(ApiError::BadRequest(format!(
        "epoch link {} is newer than workspace epoch {current}",
        link.key_epoch
      )));
    }
    let bytes = decode(link.key_epoch, &link.link_b64)?;
    store(
      &mut tx,
      workspace_id,
      link.key_epoch,
      &bytes,
      role == "owner",
    )
    .await?;
  }
  tx.commit().await?;
  Ok(StatusCode::NO_CONTENT)
}
