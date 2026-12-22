//! Phase 3 multi-member E2EE collaboration routes:
//! - `PUT /api/e2ee/identity` — register, back up or explicitly reset caller's public key bundle
//! - `GET /api/e2ee/users/{user_id}/identity` — fetch a user's hybrid public key bundle
//! - `GET /api/workspaces/{workspace_id}/e2ee/members` — list members + key wrap status
//! - `POST /api/workspaces/{workspace_id}/e2ee/members/{member_user_id}/wrap` — grant member WMK wrap
//! - `GET /api/workspaces/{workspace_id}/e2ee/my-wraps` — fetch caller's epoch WMK wraps
//! - `POST /api/workspaces/{workspace_id}/e2ee/rotate-epoch` — atomic `key_epoch + 1` rotation
//!   (optionally removing `revoke_user_id` in the exact same transaction)

use axum::{
  Json,
  extract::{Path, State},
  http::HeaderMap,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use mica_api_types::e2ee::{
  E2eeMemberKeyStatus, E2eeMemberListResponse, E2eeMemberWrapPayload, E2eeMemberWrapRecord,
  E2eeMyWrapsResponse, E2eeUserIdentityResponse, ENCRYPTION_MODE_E2EE_V1,
  GrantE2eeMemberWrapRequest, RegisterE2eeIdentityRequest, RotateE2eeEpochRequest,
  RotateE2eeEpochResponse,
};
use mica_crypto::{
  KCV_LEN, MEMBER_KEY_ID_LEN, MLKEM768_CT_LEN, MLKEM768_PK_LEN, MemberPublicKeyBundle,
  X25519_PK_LEN, member_key_id, peek_envelope_epoch,
};
use sqlx::{FromRow, PgExecutor, Postgres, Transaction};
use uuid::Uuid;

use super::{
  MAX_E2EE_META_BYTES, client_upgrade_required, decode_exact_len_b64, decode_mce1_b64,
  ensure_e2ee_workspace_member, ensure_e2ee_workspace_owner, epoch_links, validate_recovery_kdf,
};
use mica_app_core::AppState;
use mica_infra::{ApiError, ApiResult};

use crate::routes::{auth::existing_user_id_from_headers, workspaces::workspace_role};

#[derive(FromRow)]
struct UserIdentityRow {
  user_id: Uuid,
  pk_x25519: Vec<u8>,
  pk_mlkem: Vec<u8>,
  encrypted_sk: Option<Vec<u8>>,
  kdf_params: Option<serde_json::Value>,
  durable: bool,
  updated_at: DateTime<Utc>,
}

/// Fingerprint of a stored public key, or `None` unless both halves are there.
fn key_id_of(pk_x25519: Option<&Vec<u8>>, pk_mlkem: Option<&Vec<u8>>) -> Option<[u8; 32]> {
  Some(member_key_id(&MemberPublicKeyBundle {
    pk_x25519: pk_x25519?.clone(),
    pk_mlkem768: pk_mlkem?.clone(),
  }))
}

#[derive(FromRow)]
struct MemberWrapRow {
  workspace_id: Uuid,
  user_id: Uuid,
  key_epoch: i32,
  granter_user_id: Uuid,
  ephemeral_pk_x25519: Vec<u8>,
  ct_kem: Vec<u8>,
  wrapped_wmk: Vec<u8>,
  recipient_key_id: Option<Vec<u8>>,
  approval_tag: Option<Vec<u8>>,
  created_at: DateTime<Utc>,
}

#[derive(FromRow)]
struct MemberKeyStatusRow {
  user_id: Uuid,
  email: String,
  display_name: String,
  role: String,
  pk_x25519: Option<Vec<u8>>,
  pk_mlkem: Option<Vec<u8>>,
  wrapped_epoch: Option<i32>,
  recipient_key_id: Option<Vec<u8>>,
  approval_tag: Option<Vec<u8>>,
}

/// A member wrap whose framing has been checked and which is ready to store.
struct DecodedMemberWrap {
  user_id: Uuid,
  eph_pk: Vec<u8>,
  ct_kem: Vec<u8>,
  wrapped_wmk: Vec<u8>,
  recipient_key_id: Option<Vec<u8>>,
  approval_tag: Option<Vec<u8>>,
}

fn decode_member_wrap(
  wrap: &E2eeMemberWrapPayload,
  key_epoch: i32,
) -> ApiResult<DecodedMemberWrap> {
  let eph_pk = decode_exact_len_b64(
    "ephemeral_pk_x25519_b64",
    &wrap.ephemeral_pk_x25519_b64,
    X25519_PK_LEN,
  )?;
  let ct_kem = decode_exact_len_b64("ct_kem_b64", &wrap.ct_kem_b64, MLKEM768_CT_LEN)?;
  let wrapped_wmk = decode_mce1_b64(
    "wrapped_wmk_b64",
    &wrap.wrapped_wmk_b64,
    MAX_E2EE_META_BYTES,
  )?;
  if peek_envelope_epoch(&wrapped_wmk) != Ok(key_epoch as u32) {
    return Err(ApiError::BadRequest(format!(
      "wrapped_wmk_b64 must have key_epoch = {key_epoch}"
    )));
  }
  let optional = |field: &str, raw: &Option<String>| {
    raw
      .as_deref()
      .map(|raw| decode_exact_len_b64(field, raw, MEMBER_KEY_ID_LEN))
      .transpose()
  };
  Ok(DecodedMemberWrap {
    user_id: wrap.user_id,
    eph_pk,
    ct_kem,
    wrapped_wmk,
    recipient_key_id: optional("recipient_key_id_b64", &wrap.recipient_key_id_b64)?,
    approval_tag: optional("approval_tag_b64", &wrap.approval_tag_b64)?,
  })
}

/// Store a wrap, provided it is sealed to the key the member has registered NOW.
///
/// The granting device chose the key from a list it fetched earlier; if the
/// member's identity changed since, the wrap would be unreadable to them while
/// looking granted.
async fn store_member_wrap(
  tx: &mut Transaction<'_, Postgres>,
  workspace_id: Uuid,
  key_epoch: i32,
  granter_id: Uuid,
  wrap: &DecodedMemberWrap,
) -> ApiResult<MemberWrapRow> {
  if let Some(claimed) = &wrap.recipient_key_id {
    let registered = fetch_identity(&mut **tx, wrap.user_id).await?;
    let current = registered.and_then(|row| key_id_of(Some(&row.pk_x25519), Some(&row.pk_mlkem)));
    if current.as_ref().map(<[u8; 32]>::as_slice) != Some(claimed.as_slice()) {
      return Err(ApiError::ConflictCode(
        "identity_changed",
        "the member registered a different identity key; refresh and check it again".into(),
      ));
    }
  }
  Ok(
    sqlx::query_as::<_, MemberWrapRow>(
      r#"
        INSERT INTO e2ee_member_key_wraps (
          workspace_id, user_id, key_epoch, granter_user_id,
          ephemeral_pk_x25519, ct_kem, wrapped_wmk, recipient_key_id, approval_tag
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        ON CONFLICT (workspace_id, user_id, key_epoch) DO UPDATE SET
          granter_user_id     = EXCLUDED.granter_user_id,
          ephemeral_pk_x25519 = EXCLUDED.ephemeral_pk_x25519,
          ct_kem              = EXCLUDED.ct_kem,
          wrapped_wmk         = EXCLUDED.wrapped_wmk,
          recipient_key_id    = EXCLUDED.recipient_key_id,
          approval_tag        = EXCLUDED.approval_tag,
          created_at          = now()
        RETURNING *
      "#,
    )
    .bind(workspace_id)
    .bind(wrap.user_id)
    .bind(key_epoch)
    .bind(granter_id)
    .bind(&wrap.eph_pk)
    .bind(&wrap.ct_kem)
    .bind(&wrap.wrapped_wmk)
    .bind(&wrap.recipient_key_id)
    .bind(&wrap.approval_tag)
    .fetch_one(&mut **tx)
    .await?,
  )
}

async fn fetch_identity(
  db: impl PgExecutor<'_>,
  user_id: Uuid,
) -> ApiResult<Option<UserIdentityRow>> {
  Ok(
    sqlx::query_as::<_, UserIdentityRow>("SELECT * FROM user_e2ee_identities WHERE user_id = $1")
      .bind(user_id)
      .fetch_optional(db)
      .await?,
  )
}

/// `PUT /api/e2ee/identity` — Register, back up or explicitly reset the caller's
/// long-term hybrid `X25519 + ML-KEM-768` identity.
///
/// Workspace keys are sealed to the registered key, so replacing it locks the
/// device holding the old one out of every later rotation. An identity whose
/// private key is stored durably is therefore only replaced on explicit request:
///
/// | registered            | request                                | result               |
/// |-----------------------|----------------------------------------|----------------------|
/// | none                  | any                                    | stored               |
/// | same key              | any                                    | kept, may turn durable / gain a backup |
/// | other key, transient  | any                                    | replaced             |
/// | other key, durable    | plain                                  | 409 `identity_exists` |
/// | other key, durable    | `replace_key_id_b64` = registered key  | replaced             |
pub async fn register_identity(
  State(state): State<AppState>,
  headers: HeaderMap,
  Json(payload): Json<RegisterE2eeIdentityRequest>,
) -> ApiResult<Json<E2eeUserIdentityResponse>> {
  let user_id = existing_user_id_from_headers(&state, &headers).await?;
  let pk_x25519 = decode_exact_len_b64("pk_x25519_b64", &payload.pk_x25519_b64, X25519_PK_LEN)?;
  let pk_mlkem = decode_exact_len_b64("pk_mlkem_b64", &payload.pk_mlkem_b64, MLKEM768_PK_LEN)?;
  if payload.encrypted_sk_b64.is_some() != payload.kdf_params.is_some() {
    return Err(ApiError::BadRequest(
      "encrypted_sk_b64 and kdf_params must be sent together".into(),
    ));
  }
  let encrypted_sk = payload
    .encrypted_sk_b64
    .as_deref()
    .map(|b64| decode_mce1_b64("encrypted_sk_b64", b64, MAX_E2EE_META_BYTES))
    .transpose()?;
  if let Some(ref kdf) = payload.kdf_params {
    validate_recovery_kdf(kdf)?;
  }
  let replaces = payload
    .replace_key_id_b64
    .as_deref()
    .map(|raw| decode_exact_len_b64("replace_key_id_b64", raw, MEMBER_KEY_ID_LEN))
    .transpose()?;

  let mut tx = state.db.begin().await?;
  // Claim the row first so that two devices registering at once are serialized
  // even when no row exists yet.
  sqlx::query(
    r#"
      INSERT INTO user_e2ee_identities (user_id, pk_x25519, pk_mlkem)
      VALUES ($1, $2, $3)
      ON CONFLICT (user_id) DO NOTHING
    "#,
  )
  .bind(user_id)
  .bind(&pk_x25519)
  .bind(&pk_mlkem)
  .execute(&mut *tx)
  .await?;
  let registered = sqlx::query_as::<_, UserIdentityRow>(
    "SELECT * FROM user_e2ee_identities WHERE user_id = $1 FOR UPDATE",
  )
  .bind(user_id)
  .fetch_one(&mut *tx)
  .await?;

  let same_key = registered.pk_x25519 == pk_x25519 && registered.pk_mlkem == pk_mlkem;
  if !same_key && registered.durable {
    let registered_id = key_id_of(Some(&registered.pk_x25519), Some(&registered.pk_mlkem));
    if replaces.as_deref() != registered_id.as_ref().map(<[u8; 32]>::as_slice) {
      return Err(ApiError::ConflictCode(
        "identity_exists",
        "this account already has an identity kept on another device".into(),
      ));
    }
  }

  // With the same key an absent backup means "unchanged"; with another key the
  // stored backup belongs to the identity being replaced and must go.
  let row = sqlx::query_as::<_, UserIdentityRow>(
    r#"
      UPDATE user_e2ee_identities SET
        pk_x25519    = $2,
        pk_mlkem     = $3,
        encrypted_sk = CASE WHEN $7 THEN COALESCE($4, encrypted_sk) ELSE $4 END,
        kdf_params   = CASE WHEN $7 THEN COALESCE($5, kdf_params) ELSE $5 END,
        durable      = $6 OR ($7 AND durable),
        updated_at   = now()
      WHERE user_id = $1
      RETURNING *
    "#,
  )
  .bind(user_id)
  .bind(&pk_x25519)
  .bind(&pk_mlkem)
  .bind(&encrypted_sk)
  .bind(&payload.kdf_params)
  .bind(payload.durable || encrypted_sk.is_some())
  .bind(same_key)
  .fetch_one(&mut *tx)
  .await?;
  tx.commit().await?;

  Ok(Json(identity_row_to_dto(row, true)))
}

/// `GET /api/e2ee/users/{target_user_id}/identity` — Fetch a user's public
/// identity bundle (`encrypted_sk` is only returned when `target_user_id == caller`).
pub async fn get_user_identity(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(target_user_id): Path<Uuid>,
) -> ApiResult<Json<E2eeUserIdentityResponse>> {
  let caller_id = existing_user_id_from_headers(&state, &headers).await?;
  let row = fetch_identity(&state.db, target_user_id)
    .await?
    .ok_or(ApiError::NotFound)?;

  Ok(Json(identity_row_to_dto(row, caller_id == target_user_id)))
}

fn identity_row_to_dto(
  row: UserIdentityRow,
  include_secret_backup: bool,
) -> E2eeUserIdentityResponse {
  E2eeUserIdentityResponse {
    user_id: row.user_id,
    pk_x25519_b64: STANDARD.encode(row.pk_x25519),
    pk_mlkem_b64: STANDARD.encode(row.pk_mlkem),
    encrypted_sk_b64: include_secret_backup
      .then_some(row.encrypted_sk)
      .flatten()
      .map(|b| STANDARD.encode(b)),
    kdf_params: include_secret_backup.then_some(row.kdf_params).flatten(),
    durable: row.durable,
    updated_at: row.updated_at,
  }
}

/// `GET /api/workspaces/{workspace_id}/e2ee/members` — List workspace members
/// with their E2EE public key bundle and current-epoch wrap status.
pub async fn list_e2ee_members(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(workspace_id): Path<Uuid>,
) -> ApiResult<Json<E2eeMemberListResponse>> {
  let user_id = existing_user_id_from_headers(&state, &headers).await?;
  let (ws, _role) = ensure_e2ee_workspace_member(&state.db, workspace_id, user_id).await?;
  let rotation_required: bool =
    sqlx::query_scalar("SELECT e2ee_rotation_required FROM workspaces WHERE id = $1")
      .bind(workspace_id)
      .fetch_one(&state.db)
      .await?;

  let rows = sqlx::query_as::<_, MemberKeyStatusRow>(
    r#"
      SELECT
        u.id AS user_id,
        u.email,
        u.display_name,
        wm.role::text AS role,
        idn.pk_x25519,
        idn.pk_mlkem,
        (
          SELECT max(w.key_epoch)
          FROM e2ee_member_key_wraps w
          WHERE w.workspace_id = wm.workspace_id AND w.user_id = wm.user_id
        ) AS wrapped_epoch,
        cur.recipient_key_id,
        cur.approval_tag
      FROM workspace_members wm
      LEFT JOIN e2ee_member_key_wraps cur
        ON cur.workspace_id = wm.workspace_id AND cur.user_id = wm.user_id
          AND cur.key_epoch = $2
      INNER JOIN users u ON u.id = wm.user_id
      LEFT JOIN user_e2ee_identities idn ON idn.user_id = wm.user_id
      WHERE wm.workspace_id = $1 AND u.deleted_at IS NULL
      ORDER BY wm.joined_at ASC
    "#,
  )
  .bind(workspace_id)
  .bind(ws.e2ee_key_epoch)
  .fetch_all(&state.db)
  .await?;

  let members = rows
    .into_iter()
    .map(|r| {
      let registered = key_id_of(r.pk_x25519.as_ref(), r.pk_mlkem.as_ref());
      let has_identity_key = registered.is_some();
      // A wrap sealed to a key the member no longer uses is not access.
      let has_current_epoch_wrap = registered.is_some()
        && r.recipient_key_id.as_deref() == registered.as_ref().map(<[u8; 32]>::as_slice);
      E2eeMemberKeyStatus {
        user_id: r.user_id,
        email: r.email,
        display_name: r.display_name,
        role: r.role,
        has_identity_key,
        pk_x25519_b64: r.pk_x25519.map(|b| STANDARD.encode(b)),
        pk_mlkem_b64: r.pk_mlkem.map(|b| STANDARD.encode(b)),
        has_current_epoch_wrap,
        wrapped_epoch: r.wrapped_epoch,
        recipient_key_id_b64: r.recipient_key_id.map(|b| STANDARD.encode(b)),
        approval_tag_b64: r.approval_tag.map(|b| STANDARD.encode(b)),
      }
    })
    .collect();

  Ok(Json(E2eeMemberListResponse {
    workspace_id,
    key_epoch: ws.e2ee_key_epoch,
    rotation_required,
    members,
  }))
}

/// `POST /api/workspaces/{workspace_id}/e2ee/members/{member_user_id}/wrap` —
/// Owner/admin uploads a wrapped WMK for an existing member at current `key_epoch`.
/// Any member may do so for themselves: they already hold the key, and storing it
/// under their own identity is what lets their next device unlock.
pub async fn grant_member_wrap(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path((workspace_id, member_user_id)): Path<(Uuid, Uuid)>,
  Json(payload): Json<GrantE2eeMemberWrapRequest>,
) -> ApiResult<Json<E2eeMemberWrapRecord>> {
  let actor_id = existing_user_id_from_headers(&state, &headers).await?;
  let (ws, actor_role) = ensure_e2ee_workspace_member(&state.db, workspace_id, actor_id).await?;
  if actor_id != member_user_id && actor_role != "owner" && actor_role != "admin" {
    return Err(ApiError::Forbidden);
  }
  if workspace_role(&state.db, workspace_id, member_user_id)
    .await?
    .is_none()
  {
    return Err(ApiError::NotFound);
  }
  if payload.key_epoch < 1 || payload.key_epoch > ws.e2ee_key_epoch {
    return Err(ApiError::BadRequest(format!(
      "key_epoch {} out of range 1..={}",
      payload.key_epoch, ws.e2ee_key_epoch
    )));
  }
  let key_epoch = payload.key_epoch;
  let wrap = decode_member_wrap(
    &E2eeMemberWrapPayload {
      user_id: member_user_id,
      ephemeral_pk_x25519_b64: payload.ephemeral_pk_x25519_b64,
      ct_kem_b64: payload.ct_kem_b64,
      wrapped_wmk_b64: payload.wrapped_wmk_b64,
      recipient_key_id_b64: payload.recipient_key_id_b64,
      approval_tag_b64: payload.approval_tag_b64,
    },
    key_epoch,
  )?;

  let mut tx = state.db.begin().await?;
  let row = store_member_wrap(&mut tx, workspace_id, key_epoch, actor_id, &wrap).await?;
  tx.commit().await?;
  Ok(Json(wrap_row_to_dto(row)))
}

/// `GET /api/workspaces/{workspace_id}/e2ee/my-wraps` — Member fetches all their
/// per-epoch key wraps (`1..=current_epoch`) to unlock current & historical data.
pub async fn get_my_wraps(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(workspace_id): Path<Uuid>,
) -> ApiResult<Json<E2eeMyWrapsResponse>> {
  let user_id = existing_user_id_from_headers(&state, &headers).await?;
  let (ws, _role) = ensure_e2ee_workspace_member(&state.db, workspace_id, user_id).await?;
  if super::is_web_client_request(&headers) && !ws.e2ee_allow_web_unlock {
    return Err(ApiError::ForbiddenCode(
      "e2ee_web_unlock_disabled",
      "web browser unlock is disabled for this encrypted workspace".into(),
    ));
  }
  let kcv = ws
    .e2ee_kcv
    .ok_or_else(|| ApiError::Internal("missing e2ee_kcv".into()))?;
  let rows = sqlx::query_as::<_, MemberWrapRow>(
    r#"
      SELECT * FROM e2ee_member_key_wraps
      WHERE workspace_id = $1 AND user_id = $2
      ORDER BY key_epoch ASC
    "#,
  )
  .bind(workspace_id)
  .bind(user_id)
  .fetch_all(&state.db)
  .await?;

  Ok(Json(E2eeMyWrapsResponse {
    workspace_id,
    current_epoch: ws.e2ee_key_epoch,
    kcv_b64: STANDARD.encode(kcv),
    wraps: rows.into_iter().map(wrap_row_to_dto).collect(),
    epoch_links: epoch_links::load(&state.db, workspace_id).await?,
  }))
}

fn wrap_row_to_dto(row: MemberWrapRow) -> E2eeMemberWrapRecord {
  E2eeMemberWrapRecord {
    workspace_id: row.workspace_id,
    user_id: row.user_id,
    key_epoch: row.key_epoch,
    granter_user_id: row.granter_user_id,
    ephemeral_pk_x25519_b64: STANDARD.encode(row.ephemeral_pk_x25519),
    ct_kem_b64: STANDARD.encode(row.ct_kem),
    wrapped_wmk_b64: STANDARD.encode(row.wrapped_wmk),
    recipient_key_id_b64: row.recipient_key_id.map(|b| STANDARD.encode(b)),
    approval_tag_b64: row.approval_tag.map(|b| STANDARD.encode(b)),
    created_at: row.created_at,
  }
}

/// `POST /api/workspaces/{workspace_id}/e2ee/rotate-epoch` — Owner atomically
/// increments `workspaces.e2ee_key_epoch` by `+1`, optionally revokes
/// `revoke_user_id` (removing their membership and deleting all their wraps),
/// updates `e2ee_kcv` / `encrypted_name` / `e2ee_recovery_wrap` / `e2ee_recovery_kdf`,
/// links the outgoing key to the new one so earlier content stays readable,
/// inserts new `key_epoch + 1` wraps for remaining members, and clears
/// `e2ee_rotation_required`.
pub async fn rotate_epoch(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(workspace_id): Path<Uuid>,
  Json(payload): Json<RotateE2eeEpochRequest>,
) -> ApiResult<Json<RotateE2eeEpochResponse>> {
  let actor_id = existing_user_id_from_headers(&state, &headers).await?;
  let _ws = ensure_e2ee_workspace_owner(&state.db, workspace_id, actor_id).await?;

  let new_epoch = payload
    .expected_current_epoch
    .checked_add(1)
    .ok_or_else(|| ApiError::BadRequest("key_epoch overflow".into()))?;
  if payload.expected_current_epoch < 1 {
    return Err(ApiError::BadRequest(
      "expected_current_epoch must be >= 1".into(),
    ));
  }
  if payload.revoke_user_id == Some(actor_id) {
    return Err(ApiError::BadRequest(
      "workspace owner cannot revoke themselves".into(),
    ));
  }

  let new_kcv = decode_exact_len_b64("new_kcv_b64", &payload.new_kcv_b64, KCV_LEN)?;
  let new_encrypted_name = decode_mce1_b64(
    "new_encrypted_name_b64",
    &payload.new_encrypted_name_b64,
    MAX_E2EE_META_BYTES,
  )?;
  if peek_envelope_epoch(&new_encrypted_name) != Ok(new_epoch as u32) {
    return Err(ApiError::BadRequest(format!(
      "new_encrypted_name_b64 must have key_epoch = {new_epoch}"
    )));
  }
  let new_recovery_wrap = decode_mce1_b64(
    "new_recovery_wrap_b64",
    &payload.new_recovery_wrap_b64,
    MAX_E2EE_META_BYTES,
  )?;
  if peek_envelope_epoch(&new_recovery_wrap) != Ok(new_epoch as u32) {
    return Err(ApiError::BadRequest(format!(
      "new_recovery_wrap_b64 must have key_epoch = {new_epoch}"
    )));
  }
  validate_recovery_kdf(&payload.new_recovery_kdf)?;

  let epoch_link = payload
    .epoch_link_b64
    .as_deref()
    .ok_or_else(|| client_upgrade_required("rotate this workspace's key"))?;
  let epoch_link = epoch_links::decode(new_epoch, epoch_link)?;

  // Validate all incoming member wraps before acquiring the DB row lock.
  let mut decoded_wraps = Vec::with_capacity(payload.member_wraps.len());
  for wrap in &payload.member_wraps {
    if Some(wrap.user_id) == payload.revoke_user_id {
      return Err(ApiError::BadRequest(
        "revoked member must not receive a new epoch key wrap".into(),
      ));
    }
    decoded_wraps.push(decode_member_wrap(wrap, new_epoch)?);
  }

  let mut tx = state.db.begin().await?;
  let row: (String, i32, Uuid) = sqlx::query_as(
    "SELECT encryption_mode, e2ee_key_epoch, owner_id FROM workspaces WHERE id = $1 FOR UPDATE",
  )
  .bind(workspace_id)
  .fetch_one(&mut *tx)
  .await?;
  if row.0 != ENCRYPTION_MODE_E2EE_V1 {
    return Err(ApiError::BadRequestCode(
      "workspace_not_e2ee",
      "workspace is not an e2ee_v1 encrypted workspace".into(),
    ));
  }
  if row.2 != actor_id {
    return Err(ApiError::Forbidden);
  }
  if row.1 != payload.expected_current_epoch {
    return Err(ApiError::Conflict(format!(
      "workspace key_epoch conflict: expected {}, actual {}",
      payload.expected_current_epoch, row.1
    )));
  }

  if let Some(revoke_uid) = payload.revoke_user_id {
    if revoke_uid == row.2 {
      return Err(ApiError::BadRequest("cannot remove workspace owner".into()));
    }
    let deleted =
      sqlx::query("DELETE FROM workspace_members WHERE workspace_id = $1 AND user_id = $2")
        .bind(workspace_id)
        .bind(revoke_uid)
        .execute(&mut *tx)
        .await?;
    if deleted.rows_affected() == 0 {
      return Err(ApiError::NotFound);
    }
    sqlx::query("DELETE FROM e2ee_member_key_wraps WHERE workspace_id = $1 AND user_id = $2")
      .bind(workspace_id)
      .bind(revoke_uid)
      .execute(&mut *tx)
      .await?;
  }

  // Advance workspace epoch atomically and clear rotation_required (NOTE: runs AFTER
  // DELETE FROM workspace_members whose trigger sets rotation_required = true!).
  sqlx::query(
    r#"
      UPDATE workspaces
      SET e2ee_key_epoch         = $2,
          e2ee_kcv               = $3,
          encrypted_name         = $4,
          e2ee_recovery_wrap     = $5,
          e2ee_recovery_kdf      = $6,
          e2ee_rotation_required = false,
          updated_at             = now()
      WHERE id = $1
    "#,
  )
  .bind(workspace_id)
  .bind(new_epoch)
  .bind(&new_kcv)
  .bind(&new_encrypted_name)
  .bind(&new_recovery_wrap)
  .bind(&payload.new_recovery_kdf)
  .execute(&mut *tx)
  .await?;

  epoch_links::store(&mut tx, workspace_id, new_epoch, &epoch_link, true).await?;

  let wrapped_members = decoded_wraps.len();
  for wrap in &decoded_wraps {
    let is_member: Option<i32> = sqlx::query_scalar(
      "SELECT 1 FROM workspace_members WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(workspace_id)
    .bind(wrap.user_id)
    .fetch_optional(&mut *tx)
    .await?;
    if is_member.is_none() {
      return Err(ApiError::BadRequest(format!(
        "user {} is not a member of workspace {workspace_id}",
        wrap.user_id
      )));
    }
    store_member_wrap(&mut tx, workspace_id, new_epoch, actor_id, wrap).await?;
  }

  tx.commit().await?;

  Ok(Json(RotateE2eeEpochResponse {
    workspace_id,
    new_epoch,
    revoked_user_id: payload.revoke_user_id,
    wrapped_members,
    rotation_required: false,
  }))
}
