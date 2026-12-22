//! End-to-end encrypted workspace (`e2ee_v1`) REST API and shared server logic.
//!
//! Security boundary: the server NEVER holds workspace keys, NEVER decrypts
//! envelopes, and ONLY validates ciphertext framing (`MCE1` header, size bounds,
//! epoch consistency, and public key lengths).

pub mod members;
#[cfg(test)]
mod pg_tests;
pub mod ws_e2ee;
#[cfg(test)]
mod ws_pg_tests;

pub use members::{
  get_my_wraps, get_user_identity, grant_member_wrap, list_e2ee_members, register_identity,
  rotate_epoch,
};

use axum::{
  Json,
  extract::{Path, State},
  http::{HeaderMap, StatusCode},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use mica_api_types::{
  Workspace,
  e2ee::{
    ApprovePairingRequest, CreateE2eeVersionRequest, CreateE2eeWorkspaceRequest,
    E2eeCompactRequest, E2eeCompactResponse, E2eePushUpdateRequest, E2eePushUpdateResponse,
    E2eeVersionEntry, E2eeVersionListResponse, E2eeWorkspaceKeyInfo, ENCRYPTION_MODE_E2EE_V1,
    PairingListResponse, PairingRecord, StartPairingRequest, StartPairingResponse,
    UpdateE2eeWorkspaceRequest,
  },
};
use mica_app_core::AppState;
use mica_crypto::{
  KCV_LEN, MLKEM768_CT_LEN, MLKEM768_PK_LEN, X25519_PK_LEN, is_valid_envelope_header,
  peek_envelope_epoch,
};
use mica_infra::{ApiError, ApiResult};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::routes::auth::{existing_user_id_from_headers, user_id_from_headers};
use crate::routes::workspaces::{fetch_workspace_for_user, next_member_position, workspace_role};

/// Maximum accepted ciphertext size for a single document snapshot or board (8 MiB).
pub(crate) const MAX_E2EE_SNAPSHOT_BYTES: usize = 8 * 1024 * 1024;
/// Maximum accepted ciphertext size for a single incremental update frame (2 MiB).
pub(crate) const MAX_E2EE_UPDATE_BYTES: usize = 2 * 1024 * 1024;
/// Maximum accepted ciphertext size for workspace name / recovery wrap / version label (16 KiB).
pub(crate) const MAX_E2EE_META_BYTES: usize = 16 * 1024;
/// Pairing request time-to-live (5 minutes, per RFC §2.4).
const PAIRING_TTL_SECONDS: i64 = 300;
/// Maximum number of file references accepted in a single compact/version call.
const MAX_REF_FILES_PER_CALL: usize = 4096;

#[derive(Debug, Serialize)]
pub struct E2eeWorkspaceResponse {
  pub workspace: Workspace,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct E2eeBoardPayload {
  pub key_epoch: i32,
  pub ciphertext_b64: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct E2eeBoardResponse {
  pub board: Option<E2eeBoardPayload>,
}

#[derive(Debug, FromRow)]
pub(crate) struct E2eeWorkspaceMetaRow {
  pub id: Uuid,
  pub encryption_mode: String,
  pub e2ee_key_epoch: i32,
  pub e2ee_kcv: Option<Vec<u8>>,
  pub e2ee_recovery_wrap: Option<Vec<u8>>,
  pub e2ee_recovery_kdf: Option<serde_json::Value>,
  pub encrypted_name: Option<Vec<u8>>,
  pub e2ee_allow_web_unlock: bool,
}

/// Decode a base64 field and verify it carries a valid `MCE1` ciphertext header
/// within `max_bytes`. Server never decrypts or inspects plaintext.
pub(crate) fn decode_mce1_b64(field: &str, raw: &str, max_bytes: usize) -> ApiResult<Vec<u8>> {
  let max_b64 = max_bytes.div_ceil(3) * 4 + 4;
  if raw.len() > max_b64 {
    return Err(ApiError::BadRequest(format!("{field} exceeds size limit")));
  }
  let bytes = STANDARD
    .decode(raw.trim())
    .map_err(|_| ApiError::BadRequest(format!("{field} is not valid base64")))?;
  if bytes.len() > max_bytes {
    return Err(ApiError::BadRequest(format!("{field} exceeds size limit")));
  }
  if !is_valid_envelope_header(&bytes) {
    return Err(ApiError::BadRequest(format!(
      "{field} is not a valid MCE1 ciphertext envelope"
    )));
  }
  Ok(bytes)
}

fn decode_exact_len_b64(field: &str, raw: &str, expected: usize) -> ApiResult<Vec<u8>> {
  let bytes = STANDARD
    .decode(raw.trim())
    .map_err(|_| ApiError::BadRequest(format!("{field} is not valid base64")))?;
  if bytes.len() != expected {
    return Err(ApiError::BadRequest(format!(
      "{field} must be exactly {expected} bytes"
    )));
  }
  Ok(bytes)
}

fn validate_recovery_kdf(kdf: &serde_json::Value) -> ApiResult<()> {
  let obj = kdf
    .as_object()
    .ok_or_else(|| ApiError::BadRequest("recovery_kdf must be a JSON object".into()))?;
  if obj.get("alg").and_then(|v| v.as_str()) != Some("argon2id") {
    return Err(ApiError::BadRequest(
      "recovery_kdf.alg must be \"argon2id\"".into(),
    ));
  }
  let m_kib = obj.get("m_kib").and_then(|v| v.as_u64()).unwrap_or(0);
  let t_cost = obj.get("t_cost").and_then(|v| v.as_u64()).unwrap_or(0);
  let p_cost = obj.get("p_cost").and_then(|v| v.as_u64()).unwrap_or(0);
  if m_kib < 1024 || t_cost < 1 || p_cost < 1 {
    return Err(ApiError::BadRequest(
      "recovery_kdf parameters below minimum floor".into(),
    ));
  }
  let salt_b64 = obj
    .get("salt_b64")
    .and_then(|v| v.as_str())
    .ok_or_else(|| ApiError::BadRequest("recovery_kdf.salt_b64 is required".into()))?;
  let _ = decode_exact_len_b64("recovery_kdf.salt_b64", salt_b64, 16)?;
  Ok(())
}

/// Checks whether the request explicitly identifies itself as a Web browser client.
pub(crate) fn is_web_client_request(headers: &HeaderMap) -> bool {
  headers
    .get("x-mica-client")
    .and_then(|v| v.to_str().ok())
    .is_some_and(|v| v.eq_ignore_ascii_case("web"))
}

pub(crate) async fn ensure_e2ee_workspace_member(
  db: &PgPool,
  workspace_id: Uuid,
  user_id: Uuid,
) -> ApiResult<(E2eeWorkspaceMetaRow, String)> {
  let role = workspace_role(db, workspace_id, user_id)
    .await?
    .ok_or(ApiError::NotFound)?;
  let row = sqlx::query_as::<_, E2eeWorkspaceMetaRow>(
    r#"
      SELECT
        id,
        encryption_mode,
        e2ee_key_epoch,
        e2ee_kcv,
        e2ee_recovery_wrap,
        e2ee_recovery_kdf,
        encrypted_name,
        e2ee_allow_web_unlock
      FROM workspaces
      WHERE id = $1
    "#,
  )
  .bind(workspace_id)
  .fetch_optional(db)
  .await?
  .ok_or(ApiError::NotFound)?;
  if row.encryption_mode != ENCRYPTION_MODE_E2EE_V1 {
    return Err(ApiError::BadRequestCode(
      "workspace_not_e2ee",
      "workspace is not an e2ee_v1 encrypted workspace".into(),
    ));
  }
  Ok((row, role))
}

pub(crate) async fn ensure_e2ee_workspace_writer(
  db: &PgPool,
  workspace_id: Uuid,
  user_id: Uuid,
) -> ApiResult<E2eeWorkspaceMetaRow> {
  let (row, role) = ensure_e2ee_workspace_member(db, workspace_id, user_id).await?;
  if role == "viewer" {
    return Err(ApiError::Forbidden);
  }
  Ok(row)
}

pub(crate) async fn ensure_e2ee_workspace_owner(
  db: &PgPool,
  workspace_id: Uuid,
  user_id: Uuid,
) -> ApiResult<E2eeWorkspaceMetaRow> {
  let (row, role) = ensure_e2ee_workspace_member(db, workspace_id, user_id).await?;
  if role != "owner" {
    return Err(ApiError::Forbidden);
  }
  Ok(row)
}

/// `POST /api/workspaces/e2ee` — Create a new `e2ee_v1` workspace.
pub async fn create_workspace(
  State(state): State<AppState>,
  headers: HeaderMap,
  Json(payload): Json<CreateE2eeWorkspaceRequest>,
) -> ApiResult<Json<E2eeWorkspaceResponse>> {
  let user_id = existing_user_id_from_headers(&state, &headers).await?;
  if payload.workspace_id.is_nil() {
    return Err(ApiError::BadRequest("workspace_id must not be nil".into()));
  }

  let encrypted_name = decode_mce1_b64(
    "encrypted_name_b64",
    &payload.encrypted_name_b64,
    MAX_E2EE_META_BYTES,
  )?;
  if peek_envelope_epoch(&encrypted_name) != Ok(1) {
    return Err(ApiError::BadRequest(
      "encrypted_name_b64 must have key_epoch = 1".into(),
    ));
  }
  let kcv = decode_exact_len_b64("kcv_b64", &payload.kcv_b64, KCV_LEN)?;
  let recovery_wrap = decode_mce1_b64(
    "recovery_wrap_b64",
    &payload.recovery_wrap_b64,
    MAX_E2EE_META_BYTES,
  )?;
  validate_recovery_kdf(&payload.recovery_kdf)?;

  let mut tx = state.db.begin().await?;
  let inserted = sqlx::query(
    r#"
      INSERT INTO workspaces (
        id,
        name,
        owner_id,
        encryption_mode,
        e2ee_key_epoch,
        e2ee_kcv,
        e2ee_recovery_wrap,
        e2ee_recovery_kdf,
        encrypted_name,
        e2ee_allow_web_unlock
      )
      VALUES ($1, '', $2, 'e2ee_v1', 1, $3, $4, $5, $6, $7)
    "#,
  )
  .bind(payload.workspace_id)
  .bind(user_id)
  .bind(&kcv)
  .bind(&recovery_wrap)
  .bind(&payload.recovery_kdf)
  .bind(&encrypted_name)
  .bind(payload.allow_web_unlock)
  .execute(&mut *tx)
  .await;

  if let Err(err) = inserted {
    if let Some(db_err) = err.as_database_error()
      && db_err.is_unique_violation()
    {
      return Err(ApiError::Conflict("workspace_id already exists".into()));
    }
    return Err(ApiError::Database(err));
  }

  let next_pos = next_member_position(&mut *tx, user_id).await?;
  sqlx::query(
    r#"
      INSERT INTO workspace_members (workspace_id, user_id, role, position)
      VALUES ($1, $2, 'owner', $3)
    "#,
  )
  .bind(payload.workspace_id)
  .bind(user_id)
  .bind(next_pos)
  .execute(&mut *tx)
  .await?;

  let workspace = fetch_workspace_for_user(&mut *tx, payload.workspace_id, user_id)
    .await?
    .ok_or_else(|| ApiError::Internal("created e2ee workspace was not found".into()))?;
  tx.commit().await?;

  Ok(Json(E2eeWorkspaceResponse { workspace }))
}

/// `GET /api/workspaces/{workspace_id}/e2ee/key-info`
pub async fn get_key_info(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(workspace_id): Path<Uuid>,
) -> ApiResult<Json<E2eeWorkspaceKeyInfo>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  let (row, _) = ensure_e2ee_workspace_member(&state.db, workspace_id, user_id).await?;
  if is_web_client_request(&headers) && !row.e2ee_allow_web_unlock {
    return Err(ApiError::ForbiddenCode(
      "e2ee_web_unlock_disabled",
      "browser unlocking is disabled for this encrypted workspace".into(),
    ));
  }
  let kcv = row
    .e2ee_kcv
    .ok_or_else(|| ApiError::Internal("missing e2ee_kcv".into()))?;
  let wrap = row
    .e2ee_recovery_wrap
    .ok_or_else(|| ApiError::Internal("missing e2ee_recovery_wrap".into()))?;
  let kdf = row
    .e2ee_recovery_kdf
    .ok_or_else(|| ApiError::Internal("missing e2ee_recovery_kdf".into()))?;
  let encrypted_name = row
    .encrypted_name
    .ok_or_else(|| ApiError::Internal("missing encrypted_name".into()))?;

  Ok(Json(E2eeWorkspaceKeyInfo {
    workspace_id: row.id,
    encryption_mode: row.encryption_mode,
    key_epoch: row.e2ee_key_epoch,
    kcv_b64: STANDARD.encode(kcv),
    recovery_wrap_b64: STANDARD.encode(wrap),
    recovery_kdf: kdf,
    encrypted_name_b64: STANDARD.encode(encrypted_name),
    allow_web_unlock: row.e2ee_allow_web_unlock,
  }))
}

/// `PATCH /api/workspaces/{workspace_id}/e2ee`
pub async fn update_workspace(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(workspace_id): Path<Uuid>,
  Json(payload): Json<UpdateE2eeWorkspaceRequest>,
) -> ApiResult<Json<E2eeWorkspaceResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  let row = ensure_e2ee_workspace_owner(&state.db, workspace_id, user_id).await?;

  if payload.recovery_wrap_b64.is_some() != payload.recovery_kdf.is_some() {
    return Err(ApiError::BadRequest(
      "recovery_wrap_b64 and recovery_kdf must be updated together".into(),
    ));
  }

  let new_encrypted_name = match payload.encrypted_name_b64.as_deref() {
    Some(raw) => {
      let bytes = decode_mce1_b64("encrypted_name_b64", raw, MAX_E2EE_META_BYTES)?;
      if peek_envelope_epoch(&bytes) != Ok(row.e2ee_key_epoch as u32) {
        return Err(ApiError::BadRequest(
          "encrypted_name_b64 key_epoch mismatch".into(),
        ));
      }
      Some(bytes)
    }
    None => None,
  };

  let new_wrap = match payload.recovery_wrap_b64.as_deref() {
    Some(raw) => Some(decode_mce1_b64(
      "recovery_wrap_b64",
      raw,
      MAX_E2EE_META_BYTES,
    )?),
    None => None,
  };
  if let Some(kdf) = &payload.recovery_kdf {
    validate_recovery_kdf(kdf)?;
  }

  sqlx::query(
    r#"
      UPDATE workspaces
      SET encrypted_name = COALESCE($1, encrypted_name),
          e2ee_allow_web_unlock = COALESCE($2, e2ee_allow_web_unlock),
          e2ee_recovery_wrap = COALESCE($3, e2ee_recovery_wrap),
          e2ee_recovery_kdf = COALESCE($4, e2ee_recovery_kdf),
          updated_at = now()
      WHERE id = $5
    "#,
  )
  .bind(new_encrypted_name)
  .bind(payload.allow_web_unlock)
  .bind(new_wrap)
  .bind(payload.recovery_kdf)
  .bind(workspace_id)
  .execute(&state.db)
  .await?;

  let workspace = fetch_workspace_for_user(&state.db, workspace_id, user_id)
    .await?
    .ok_or(ApiError::NotFound)?;
  Ok(Json(E2eeWorkspaceResponse { workspace }))
}

/// Outcome of an atomic client-driven E2EE snapshot compaction (RFC §5.1 & §6.2).
#[derive(Debug, Clone)]
pub(crate) enum CompactOutcome {
  Ok {
    snapshot_gen: i64,
    base_rid: i64,
    pruned_rows: i64,
  },
  Conflict {
    current_snapshot_gen: i64,
    current_base_rid: i64,
  },
}

/// Refuse a write sealed under anything but the workspace's CURRENT epoch.
///
/// Runs inside the write's own transaction and holds the row `FOR SHARE`, so a
/// concurrent `rotate-epoch` (which takes it `FOR UPDATE`) either lands first
/// and is seen here, or waits. The epoch a socket was opened under is not
/// evidence of anything: a rotation exists precisely to cut old keys off.
///
/// Lock order is workspace → document, the same as workspace deletion.
async fn ensure_current_epoch_tx(
  tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
  workspace_id: Uuid,
  key_epoch: i32,
) -> ApiResult<()> {
  let current: i32 =
    sqlx::query_scalar("SELECT e2ee_key_epoch FROM workspaces WHERE id = $1 FOR SHARE")
      .bind(workspace_id)
      .fetch_optional(&mut **tx)
      .await?
      .ok_or(ApiError::NotFound)?;
  if key_epoch != current {
    return Err(ApiError::BadRequestCode(
      "key_epoch_mismatch",
      format!("key_epoch {key_epoch} does not match workspace epoch {current}"),
    ));
  }
  Ok(())
}

async fn lock_e2ee_document_tx(
  tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
  workspace_id: Uuid,
  document_id: Uuid,
) -> ApiResult<()> {
  sqlx::query_scalar::<_, Uuid>(
    "SELECT id FROM documents WHERE id = $1 AND workspace_id = $2 FOR UPDATE",
  )
  .bind(document_id)
  .bind(workspace_id)
  .fetch_optional(&mut **tx)
  .await?
  .map(|_| ())
  .ok_or(ApiError::NotFound)
}

/// One stored (or replayed) ciphertext update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AppendedUpdate {
  pub rid: i64,
  /// `false` when `client_op_id` had already landed — nothing to broadcast.
  pub is_new: bool,
}

/// The one way a ciphertext update enters `e2ee_document_updates`, shared by
/// WebSocket `e2ee.push` and REST `POST .../e2ee/updates`.
///
/// The document row is locked BEFORE the insert draws its `rid`. Drawn outside
/// the lock, a lower `rid` could commit after a higher one: a client that had
/// already pulled past it would never see that update, and its next compaction
/// would write a snapshot that claims to cover it.
///
/// `added_file_ids` is `Some` when the caller declares its file references, and
/// only then does the Blob GC watermark advance (absent = GC fails closed).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn append_e2ee_update(
  db: &PgPool,
  workspace_id: Uuid,
  document_id: Uuid,
  actor_id: Uuid,
  key_epoch: i32,
  client_op_id: Uuid,
  ciphertext: &[u8],
  added_file_ids: Option<&[Uuid]>,
) -> ApiResult<AppendedUpdate> {
  if peek_envelope_epoch(ciphertext) != Ok(key_epoch as u32) {
    return Err(ApiError::BadRequestCode(
      "key_epoch_mismatch",
      "ciphertext envelope key_epoch mismatch".into(),
    ));
  }

  let mut tx = db.begin().await?;
  ensure_current_epoch_tx(&mut tx, workspace_id, key_epoch).await?;
  lock_e2ee_document_tx(&mut tx, workspace_id, document_id).await?;

  let inserted: Option<i64> = sqlx::query_scalar(
    r#"
      INSERT INTO e2ee_document_updates (
        workspace_id, document_id, actor_id, key_epoch, client_op_id, ciphertext, byte_size
      )
      VALUES ($1, $2, $3, $4, $5, $6, $7)
      ON CONFLICT (document_id, client_op_id) DO NOTHING
      RETURNING rid
    "#,
  )
  .bind(workspace_id)
  .bind(document_id)
  .bind(actor_id)
  .bind(key_epoch)
  .bind(client_op_id)
  .bind(ciphertext)
  .bind(ciphertext.len() as i32)
  .fetch_optional(&mut *tx)
  .await?;

  let Some(rid) = inserted else {
    let rid: i64 = sqlx::query_scalar(
      "SELECT rid FROM e2ee_document_updates WHERE document_id = $1 AND client_op_id = $2",
    )
    .bind(document_id)
    .bind(client_op_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    return Ok(AppendedUpdate { rid, is_new: false });
  };

  if let Some(file_ids) = added_file_ids {
    if !file_ids.is_empty() {
      sqlx::query(
        r#"
          INSERT INTO e2ee_document_file_refs (workspace_id, document_id, file_id, declared_at_rid)
          SELECT $1, $2, f.id, $3
          FROM files f
          WHERE f.workspace_id = $1 AND f.id = ANY($4::uuid[])
          ON CONFLICT (document_id, file_id) DO UPDATE
            SET declared_at_rid = GREATEST(e2ee_document_file_refs.declared_at_rid, EXCLUDED.declared_at_rid)
        "#,
      )
      .bind(workspace_id)
      .bind(document_id)
      .bind(rid)
      .bind(file_ids)
      .execute(&mut *tx)
      .await?;
    }
    sqlx::query(
      r#"
        INSERT INTO e2ee_document_ref_watermarks (
          document_id, workspace_id, declared_up_to_rid, full_reconciled_rid, updated_at
        )
        VALUES ($1, $2, $3, 0, now())
        ON CONFLICT (document_id) DO UPDATE SET
          declared_up_to_rid = GREATEST(e2ee_document_ref_watermarks.declared_up_to_rid, EXCLUDED.declared_up_to_rid),
          updated_at = now()
      "#,
    )
    .bind(document_id)
    .bind(workspace_id)
    .bind(rid)
    .execute(&mut *tx)
    .await?;
  }

  sqlx::query("UPDATE documents SET updated_at = now() WHERE id = $1")
    .bind(document_id)
    .execute(&mut *tx)
    .await?;

  tx.commit().await?;
  Ok(AppendedUpdate { rid, is_new: true })
}

/// Shared atomic CAS compaction transaction used by both REST `POST .../e2ee/compact`
/// and WebSocket `e2ee.compact`.
pub(crate) async fn execute_e2ee_compaction(
  db: &PgPool,
  workspace_id: Uuid,
  document_id: Uuid,
  req: &E2eeCompactRequest,
) -> ApiResult<CompactOutcome> {
  if req.compacted_up_to_rid < 0 {
    return Err(ApiError::BadRequest(
      "compacted_up_to_rid must be non-negative".into(),
    ));
  }
  if req.referenced_file_ids.len() > MAX_REF_FILES_PER_CALL {
    return Err(ApiError::BadRequest(
      "referenced_file_ids exceeds limit".into(),
    ));
  }
  let ciphertext = decode_mce1_b64(
    "ciphertext_b64",
    &req.ciphertext_b64,
    MAX_E2EE_SNAPSHOT_BYTES,
  )?;
  if peek_envelope_epoch(&ciphertext) != Ok(req.key_epoch as u32) {
    return Err(ApiError::BadRequest(
      "ciphertext envelope key_epoch mismatch".into(),
    ));
  }

  let mut tx = db.begin().await?;

  // 1. Serialize against pushes and other compactions of this document.
  ensure_current_epoch_tx(&mut tx, workspace_id, req.key_epoch).await?;
  lock_e2ee_document_tx(&mut tx, workspace_id, document_id).await?;

  // 2. CAS check on snapshot_gen.
  let current: Option<(i64, i64)> = sqlx::query_as(
    "SELECT snapshot_gen, base_rid FROM e2ee_document_snapshots WHERE document_id = $1",
  )
  .bind(document_id)
  .fetch_optional(&mut *tx)
  .await?;
  let (cur_gen, cur_base_rid) = current.unwrap_or((0, 0));
  if cur_gen != req.expected_snapshot_gen {
    return Ok(CompactOutcome::Conflict {
      current_snapshot_gen: cur_gen,
      current_base_rid: cur_base_rid,
    });
  }
  if req.compacted_up_to_rid < cur_base_rid {
    return Err(ApiError::BadRequest(
      "compacted_up_to_rid cannot move backwards".into(),
    ));
  }
  // A snapshot cannot cover updates that do not exist yet: accepting one would
  // hand every later, lower-numbered push to the prune below, and tell clients
  // to start pulling past it.
  let max_rid: i64 = sqlx::query_scalar(
    "SELECT GREATEST($2, COALESCE(max(rid), 0)) FROM e2ee_document_updates WHERE document_id = $1",
  )
  .bind(document_id)
  .bind(cur_base_rid)
  .fetch_one(&mut *tx)
  .await?;
  if req.compacted_up_to_rid > max_rid {
    return Ok(CompactOutcome::Conflict {
      current_snapshot_gen: cur_gen,
      current_base_rid: cur_base_rid,
    });
  }

  let next_gen = cur_gen + 1;
  let byte_size = ciphertext.len() as i32;

  // 3. Upsert encrypted snapshot.
  sqlx::query(
    r#"
      INSERT INTO e2ee_document_snapshots (
        document_id, workspace_id, key_epoch, base_rid, stream_pruned_rid,
        snapshot_gen, ciphertext, byte_size, updated_at
      )
      VALUES ($1, $2, $3, $4, $4, $5, $6, $7, now())
      ON CONFLICT (document_id) DO UPDATE SET
        key_epoch = EXCLUDED.key_epoch,
        base_rid = EXCLUDED.base_rid,
        stream_pruned_rid = EXCLUDED.stream_pruned_rid,
        snapshot_gen = EXCLUDED.snapshot_gen,
        ciphertext = EXCLUDED.ciphertext,
        byte_size = EXCLUDED.byte_size,
        updated_at = now()
    "#,
  )
  .bind(document_id)
  .bind(workspace_id)
  .bind(req.key_epoch)
  .bind(req.compacted_up_to_rid)
  .bind(next_gen)
  .bind(&ciphertext)
  .bind(byte_size)
  .execute(&mut *tx)
  .await?;

  // 4. Prune updates covered by the compacted snapshot.
  let pruned = sqlx::query("DELETE FROM e2ee_document_updates WHERE document_id = $1 AND rid <= $2")
    .bind(document_id)
    .bind(req.compacted_up_to_rid)
    .execute(&mut *tx)
    .await?
    .rows_affected() as i64;

  // 5. Reconcile Blob GC file references WITHOUT deleting concurrent refs where
  //    `declared_at_rid > compacted_up_to_rid` (RFC §6.2).
  sqlx::query(
    r#"
      DELETE FROM e2ee_document_file_refs
      WHERE document_id = $1
        AND declared_at_rid <= $2
        AND NOT (file_id = ANY($3::uuid[]))
    "#,
  )
  .bind(document_id)
  .bind(req.compacted_up_to_rid)
  .bind(&req.referenced_file_ids)
  .execute(&mut *tx)
  .await?;

  if !req.referenced_file_ids.is_empty() {
    // Only bind file_ids that actually belong to this workspace to prevent
    // cross-workspace reference spoofing or FK failures on stale UUIDs.
    sqlx::query(
      r#"
        INSERT INTO e2ee_document_file_refs (workspace_id, document_id, file_id, declared_at_rid)
        SELECT $1, $2, f.id, $3
        FROM files f
        WHERE f.workspace_id = $1 AND f.id = ANY($4::uuid[])
        ON CONFLICT (document_id, file_id) DO NOTHING
      "#,
    )
    .bind(workspace_id)
    .bind(document_id)
    .bind(req.compacted_up_to_rid)
    .bind(&req.referenced_file_ids)
    .execute(&mut *tx)
    .await?;
  }

  // 6. Advance watermark.
  sqlx::query(
    r#"
      INSERT INTO e2ee_document_ref_watermarks (
        document_id, workspace_id, declared_up_to_rid, full_reconciled_rid, updated_at
      )
      VALUES ($1, $2, $3, $3, now())
      ON CONFLICT (document_id) DO UPDATE SET
        declared_up_to_rid = GREATEST(e2ee_document_ref_watermarks.declared_up_to_rid, EXCLUDED.declared_up_to_rid),
        full_reconciled_rid = GREATEST(e2ee_document_ref_watermarks.full_reconciled_rid, EXCLUDED.full_reconciled_rid),
        updated_at = now()
    "#,
  )
  .bind(document_id)
  .bind(workspace_id)
  .bind(req.compacted_up_to_rid)
  .execute(&mut *tx)
  .await?;

  tx.commit().await?;

  Ok(CompactOutcome::Ok {
    snapshot_gen: next_gen,
    base_rid: req.compacted_up_to_rid,
    pruned_rows: pruned,
  })
}

/// `POST /api/workspaces/{workspace_id}/documents/{document_id}/e2ee/compact`
pub async fn compact_document(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path((workspace_id, document_id)): Path<(Uuid, Uuid)>,
  Json(payload): Json<E2eeCompactRequest>,
) -> ApiResult<Json<E2eeCompactResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_e2ee_workspace_writer(&state.db, workspace_id, user_id).await?;
  match execute_e2ee_compaction(&state.db, workspace_id, document_id, &payload).await? {
    CompactOutcome::Ok {
      snapshot_gen,
      base_rid,
      pruned_rows,
    } => Ok(Json(E2eeCompactResponse {
      status: "ok".into(),
      snapshot_gen,
      base_rid,
      pruned_rows,
    })),
    CompactOutcome::Conflict {
      current_snapshot_gen,
      current_base_rid,
    } => Err(ApiError::Conflict(format!(
      "snapshot_gen conflict: current_snapshot_gen={current_snapshot_gen}, current_base_rid={current_base_rid}"
    ))),
  }
}

/// `POST /api/workspaces/{workspace_id}/documents/{document_id}/e2ee/updates`
///
/// Idempotently appends one `MCE1`-encrypted incremental CRDT update for a
/// background edit (e.g. structured database view property update on an
/// unopened cloud E2EE page) and broadcasts it to any connected WS room peers.
pub async fn push_document_update(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path((workspace_id, document_id)): Path<(Uuid, Uuid)>,
  Json(payload): Json<E2eePushUpdateRequest>,
) -> ApiResult<Json<E2eePushUpdateResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_e2ee_workspace_writer(&state.db, workspace_id, user_id).await?;
  let ciphertext = decode_mce1_b64(
    "ciphertext_b64",
    &payload.ciphertext_b64,
    MAX_E2EE_UPDATE_BYTES,
  )?;
  let AppendedUpdate { rid, is_new } = append_e2ee_update(
    &state.db,
    workspace_id,
    document_id,
    user_id,
    payload.key_epoch,
    payload.client_op_id,
    &ciphertext,
    None,
  )
  .await?;

  if is_new {
    let frame = serde_json::json!({
      "type": "e2ee.update",
      "document_id": document_id,
      "rid": rid,
      "actor_id": user_id,
      "key_epoch": payload.key_epoch,
      "client_op_id": payload.client_op_id,
      "ciphertext": payload.ciphertext_b64,
    })
    .to_string();
    state
      .hub
      .broadcast_if_active(document_id, Uuid::nil(), frame.into());
  }

  Ok(Json(E2eePushUpdateResponse {
    rid,
    accepted: true,
  }))
}

/// `GET /api/workspaces/{workspace_id}/documents/{document_id}/e2ee/versions`
pub async fn list_versions(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path((workspace_id, document_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<E2eeVersionListResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  let _ = ensure_e2ee_workspace_member(&state.db, workspace_id, user_id).await?;

  #[derive(FromRow)]
  struct VersionRow {
    id: Uuid,
    document_id: Uuid,
    key_epoch: i32,
    is_named: bool,
    encrypted_label: Option<Vec<u8>>,
    ciphertext: Vec<u8>,
    created_at: DateTime<Utc>,
  }

  let rows = sqlx::query_as::<_, VersionRow>(
    r#"
      SELECT id, document_id, key_epoch, is_named, encrypted_label, ciphertext, created_at
      FROM e2ee_document_versions
      WHERE workspace_id = $1 AND document_id = $2
      ORDER BY created_at DESC
      LIMIT 100
    "#,
  )
  .bind(workspace_id)
  .bind(document_id)
  .fetch_all(&state.db)
  .await?;

  let versions = rows
    .into_iter()
    .map(|r| E2eeVersionEntry {
      id: r.id,
      document_id: r.document_id,
      key_epoch: r.key_epoch,
      is_named: r.is_named,
      encrypted_label_b64: r.encrypted_label.map(|b| STANDARD.encode(b)),
      ciphertext_b64: STANDARD.encode(r.ciphertext),
      created_at: r.created_at,
    })
    .collect();

  Ok(Json(E2eeVersionListResponse { versions }))
}

/// `POST /api/workspaces/{workspace_id}/documents/{document_id}/e2ee/versions`
pub async fn create_version(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path((workspace_id, document_id)): Path<(Uuid, Uuid)>,
  Json(payload): Json<CreateE2eeVersionRequest>,
) -> ApiResult<Json<E2eeVersionEntry>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  let ws = ensure_e2ee_workspace_writer(&state.db, workspace_id, user_id).await?;
  if payload.key_epoch != ws.e2ee_key_epoch {
    return Err(ApiError::BadRequest("key_epoch mismatch".into()));
  }
  if payload.referenced_file_ids.len() > MAX_REF_FILES_PER_CALL {
    return Err(ApiError::BadRequest(
      "referenced_file_ids exceeds limit".into(),
    ));
  }
  let ciphertext = decode_mce1_b64(
    "ciphertext_b64",
    &payload.ciphertext_b64,
    MAX_E2EE_SNAPSHOT_BYTES,
  )?;
  let encrypted_label = match payload.encrypted_label_b64.as_deref() {
    Some(raw) => Some(decode_mce1_b64(
      "encrypted_label_b64",
      raw,
      MAX_E2EE_META_BYTES,
    )?),
    None => None,
  };

  let doc_exists: Option<Uuid> =
    sqlx::query_scalar("SELECT id FROM documents WHERE id = $1 AND workspace_id = $2")
      .bind(document_id)
      .bind(workspace_id)
      .fetch_optional(&state.db)
      .await?;
  if doc_exists.is_none() {
    return Err(ApiError::NotFound);
  }

  let valid_file_ids: Vec<Uuid> = if payload.referenced_file_ids.is_empty() {
    Vec::new()
  } else {
    sqlx::query_scalar("SELECT id FROM files WHERE workspace_id = $1 AND id = ANY($2::uuid[])")
      .bind(workspace_id)
      .bind(&payload.referenced_file_ids)
      .fetch_all(&state.db)
      .await?
  };

  let created_at: DateTime<Utc> = sqlx::query_scalar(
    r#"
      INSERT INTO e2ee_document_versions (
        id, workspace_id, document_id, key_epoch, is_named,
        encrypted_label, ciphertext, referenced_file_ids, created_by
      )
      VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
      RETURNING created_at
    "#,
  )
  .bind(payload.version_id)
  .bind(workspace_id)
  .bind(document_id)
  .bind(payload.key_epoch)
  .bind(payload.is_named)
  .bind(&encrypted_label)
  .bind(&ciphertext)
  .bind(&valid_file_ids)
  .bind(user_id)
  .fetch_one(&state.db)
  .await?;

  Ok(Json(E2eeVersionEntry {
    id: payload.version_id,
    document_id,
    key_epoch: payload.key_epoch,
    is_named: payload.is_named,
    encrypted_label_b64: encrypted_label.map(|b| STANDARD.encode(b)),
    ciphertext_b64: STANDARD.encode(ciphertext),
    created_at,
  }))
}

/// `GET /api/workspaces/{workspace_id}/e2ee/board`
pub async fn get_board(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(workspace_id): Path<Uuid>,
) -> ApiResult<Json<E2eeBoardResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  let _ = ensure_e2ee_workspace_member(&state.db, workspace_id, user_id).await?;

  let row: Option<(i32, Vec<u8>)> = sqlx::query_as(
    "SELECT key_epoch, ciphertext FROM e2ee_workspace_boards WHERE workspace_id = $1",
  )
  .bind(workspace_id)
  .fetch_optional(&state.db)
  .await?;

  Ok(Json(E2eeBoardResponse {
    board: row.map(|(key_epoch, ciphertext)| E2eeBoardPayload {
      key_epoch,
      ciphertext_b64: STANDARD.encode(ciphertext),
    }),
  }))
}

/// `PUT /api/workspaces/{workspace_id}/e2ee/board`
pub async fn put_board(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(workspace_id): Path<Uuid>,
  Json(payload): Json<E2eeBoardPayload>,
) -> ApiResult<Json<E2eeBoardResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  let ws = ensure_e2ee_workspace_writer(&state.db, workspace_id, user_id).await?;
  if payload.key_epoch != ws.e2ee_key_epoch {
    return Err(ApiError::BadRequest("key_epoch mismatch".into()));
  }
  let ciphertext = decode_mce1_b64(
    "ciphertext_b64",
    &payload.ciphertext_b64,
    MAX_E2EE_SNAPSHOT_BYTES,
  )?;

  sqlx::query(
    r#"
      INSERT INTO e2ee_workspace_boards (workspace_id, key_epoch, ciphertext, updated_at)
      VALUES ($1, $2, $3, now())
      ON CONFLICT (workspace_id) DO UPDATE SET
        key_epoch = EXCLUDED.key_epoch,
        ciphertext = EXCLUDED.ciphertext,
        updated_at = now()
    "#,
  )
  .bind(workspace_id)
  .bind(payload.key_epoch)
  .bind(&ciphertext)
  .execute(&state.db)
  .await?;

  Ok(Json(E2eeBoardResponse {
    board: Some(E2eeBoardPayload {
      key_epoch: payload.key_epoch,
      ciphertext_b64: STANDARD.encode(ciphertext),
    }),
  }))
}

// ── Hybrid Device Pairing (`X25519 + ML-KEM-768`) ──────────────────────────

#[derive(FromRow)]
struct PairingRow {
  id: Uuid,
  workspace_id: Uuid,
  status: String,
  new_pk_x25519: Vec<u8>,
  new_pk_mlkem: Vec<u8>,
  old_pk_x25519: Option<Vec<u8>>,
  ct_kem: Option<Vec<u8>>,
  wrapped_wmk: Option<Vec<u8>>,
  created_at: DateTime<Utc>,
  expires_at: DateTime<Utc>,
}

impl From<PairingRow> for PairingRecord {
  fn from(r: PairingRow) -> Self {
    let effective_status = if r.status == "pending" && r.expires_at <= Utc::now() {
      "expired".to_string()
    } else {
      r.status
    };
    Self {
      pairing_id: r.id,
      workspace_id: r.workspace_id,
      status: effective_status,
      new_pk_x25519_b64: STANDARD.encode(r.new_pk_x25519),
      new_pk_mlkem_b64: STANDARD.encode(r.new_pk_mlkem),
      old_pk_x25519_b64: r.old_pk_x25519.map(|b| STANDARD.encode(b)),
      ct_kem_b64: r.ct_kem.map(|b| STANDARD.encode(b)),
      wrapped_wmk_b64: r.wrapped_wmk.map(|b| STANDARD.encode(b)),
      created_at: r.created_at,
      expires_at: r.expires_at,
    }
  }
}

/// `POST /api/e2ee/pairings` — Locked device creates a 5-minute pairing session.
pub async fn start_pairing(
  State(state): State<AppState>,
  headers: HeaderMap,
  Json(payload): Json<StartPairingRequest>,
) -> ApiResult<Json<StartPairingResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  let (ws, _) = ensure_e2ee_workspace_member(&state.db, payload.workspace_id, user_id).await?;
  if is_web_client_request(&headers) && !ws.e2ee_allow_web_unlock {
    return Err(ApiError::ForbiddenCode(
      "e2ee_web_unlock_disabled",
      "browser unlocking is disabled for this encrypted workspace".into(),
    ));
  }

  let new_pk_x25519 = decode_exact_len_b64(
    "new_pk_x25519_b64",
    &payload.new_pk_x25519_b64,
    X25519_PK_LEN,
  )?;
  let new_pk_mlkem = decode_exact_len_b64(
    "new_pk_mlkem_b64",
    &payload.new_pk_mlkem_b64,
    MLKEM768_PK_LEN,
  )?;

  let expires_at = Utc::now() + chrono::Duration::seconds(PAIRING_TTL_SECONDS);
  let pairing_id: Uuid = sqlx::query_scalar(
    r#"
      INSERT INTO e2ee_device_pairings (
        workspace_id, user_id, new_pk_x25519, new_pk_mlkem, status, expires_at
      )
      VALUES ($1, $2, $3, $4, 'pending', $5)
      RETURNING id
    "#,
  )
  .bind(payload.workspace_id)
  .bind(user_id)
  .bind(&new_pk_x25519)
  .bind(&new_pk_mlkem)
  .bind(expires_at)
  .fetch_one(&state.db)
  .await?;

  Ok(Json(StartPairingResponse {
    pairing_id,
    workspace_id: payload.workspace_id,
    expires_at,
  }))
}

/// `GET /api/e2ee/pairings` — Trusted device lists active pending pairings for current user.
pub async fn list_pairings(
  State(state): State<AppState>,
  headers: HeaderMap,
) -> ApiResult<Json<PairingListResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  let rows = sqlx::query_as::<_, PairingRow>(
    r#"
      SELECT id, workspace_id, status, new_pk_x25519, new_pk_mlkem,
             old_pk_x25519, ct_kem, wrapped_wmk, created_at, expires_at
      FROM e2ee_device_pairings
      WHERE user_id = $1 AND status = 'pending' AND expires_at > now()
      ORDER BY created_at DESC
      LIMIT 20
    "#,
  )
  .bind(user_id)
  .fetch_all(&state.db)
  .await?;

  Ok(Json(PairingListResponse {
    pairings: rows.into_iter().map(Into::into).collect(),
  }))
}

/// `GET /api/e2ee/pairings/{pairing_id}` — Locked device polls for approval.
pub async fn get_pairing(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(pairing_id): Path<Uuid>,
) -> ApiResult<Json<PairingRecord>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  let row = sqlx::query_as::<_, PairingRow>(
    r#"
      SELECT id, workspace_id, status, new_pk_x25519, new_pk_mlkem,
             old_pk_x25519, ct_kem, wrapped_wmk, created_at, expires_at
      FROM e2ee_device_pairings
      WHERE id = $1 AND user_id = $2
    "#,
  )
  .bind(pairing_id)
  .bind(user_id)
  .fetch_optional(&state.db)
  .await?
  .ok_or(ApiError::NotFound)?;

  Ok(Json(row.into()))
}

/// `POST /api/e2ee/pairings/{pairing_id}/approve` — Trusted device uploads wrapped WMK.
pub async fn approve_pairing(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(pairing_id): Path<Uuid>,
  Json(payload): Json<ApprovePairingRequest>,
) -> ApiResult<Json<PairingRecord>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  let old_pk_x25519 = decode_exact_len_b64(
    "old_pk_x25519_b64",
    &payload.old_pk_x25519_b64,
    X25519_PK_LEN,
  )?;
  let ct_kem = decode_exact_len_b64("ct_kem_b64", &payload.ct_kem_b64, MLKEM768_CT_LEN)?;
  let wrapped_wmk = decode_mce1_b64(
    "wrapped_wmk_b64",
    &payload.wrapped_wmk_b64,
    MAX_E2EE_META_BYTES,
  )?;

  let row = sqlx::query_as::<_, PairingRow>(
    r#"
      UPDATE e2ee_device_pairings
      SET status = 'approved',
          old_pk_x25519 = $1,
          ct_kem = $2,
          wrapped_wmk = $3
      WHERE id = $4
        AND user_id = $5
        AND status = 'pending'
        AND expires_at > now()
      RETURNING id, workspace_id, status, new_pk_x25519, new_pk_mlkem,
                old_pk_x25519, ct_kem, wrapped_wmk, created_at, expires_at
    "#,
  )
  .bind(&old_pk_x25519)
  .bind(&ct_kem)
  .bind(&wrapped_wmk)
  .bind(pairing_id)
  .bind(user_id)
  .fetch_optional(&state.db)
  .await?
  .ok_or_else(|| {
    ApiError::Conflict("pairing session is expired, already approved, or not found".into())
  })?;

  Ok(Json(row.into()))
}

/// `DELETE /api/e2ee/pairings/{pairing_id}` — Burn/delete pairing immediately after unwrap.
pub async fn consume_pairing(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(pairing_id): Path<Uuid>,
) -> ApiResult<StatusCode> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  sqlx::query("DELETE FROM e2ee_device_pairings WHERE id = $1 AND user_id = $2")
    .bind(pairing_id)
    .bind(user_id)
    .execute(&state.db)
    .await?;
  Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
  use super::*;
  use mica_crypto::{RecoveryCode, RecoveryKdfParams, WorkspaceMasterKey, wrap_wmk_with_recovery};

  #[test]
  fn decode_mce1_b64_accepts_valid_and_rejects_plaintext_or_oversized() {
    let ws_id = Uuid::new_v4();
    let wmk = WorkspaceMasterKey::generate();
    let env = wmk.encrypt_workspace_name(ws_id, 1, "Vault").unwrap();
    let b64 = STANDARD.encode(&env);
    let decoded = decode_mce1_b64("encrypted_name_b64", &b64, MAX_E2EE_META_BYTES).unwrap();
    assert_eq!(decoded, env);

    // Rejects arbitrary non-MCE1 bytes.
    let bad = STANDARD.encode(b"plain text not encrypted");
    assert!(decode_mce1_b64("encrypted_name_b64", &bad, MAX_E2EE_META_BYTES).is_err());

    // Rejects oversized payload.
    assert!(decode_mce1_b64("encrypted_name_b64", &b64, 16).is_err());
  }

  #[test]
  fn validate_recovery_kdf_checks_minimum_floor() {
    let ws_id = Uuid::new_v4();
    let wmk = WorkspaceMasterKey::generate();
    let code = RecoveryCode::generate();
    let params = RecoveryKdfParams::fast_for_test();
    let _wrap = wrap_wmk_with_recovery(&wmk, ws_id, 1, &code, &params).unwrap();
    let val = serde_json::to_value(&params).unwrap();
    assert!(validate_recovery_kdf(&val).is_ok());

    let bad = serde_json::json!({
      "alg": "pbkdf2",
      "m_kib": 65536,
      "t_cost": 3,
      "p_cost": 1,
      "salt_b64": params.salt_b64,
    });
    assert!(validate_recovery_kdf(&bad).is_err());
  }
}
