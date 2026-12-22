//! Device pairing (`X25519 + ML-KEM-768`): the server relays each step between a
//! locked device and a trusted one of the same account, and enforces their
//! order. Why the order matters is documented in `mica_crypto::pairing`; the
//! devices do not rely on the server for it.

use axum::{
  Json,
  extract::{Path, State},
  http::{HeaderMap, StatusCode},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use mica_api_types::e2ee::{
  ApprovePairingRequest, ChallengePairingRequest, PairingListResponse, PairingRecord,
  RevealPairingRequest, StartPairingRequest, StartPairingResponse,
};
use mica_app_core::AppState;
use mica_crypto::{MLKEM768_CT_LEN, MLKEM768_PK_LEN, PAIRING_NONCE_LEN, X25519_PK_LEN};
use mica_infra::{ApiError, ApiResult};
use sqlx::FromRow;
use uuid::Uuid;

use super::{
  MAX_E2EE_META_BYTES, client_upgrade_required, decode_exact_len_b64, decode_mce1_b64,
  ensure_e2ee_workspace_member, is_web_client_request,
};
use crate::routes::auth::user_id_from_headers;

/// Pairing request time-to-live.
const PAIRING_TTL_SECONDS: i64 = 300;

#[derive(FromRow)]
struct PairingRow {
  id: Uuid,
  workspace_id: Uuid,
  status: String,
  new_pk_x25519: Vec<u8>,
  new_pk_mlkem: Vec<u8>,
  commitment: Option<Vec<u8>>,
  wants_identity: bool,
  old_pk_x25519: Option<Vec<u8>>,
  old_nonce: Option<Vec<u8>>,
  new_nonce: Option<Vec<u8>>,
  ct_kem: Option<Vec<u8>>,
  wrapped_wmk: Option<Vec<u8>>,
  wrapped_identity: Option<Vec<u8>>,
  created_at: DateTime<Utc>,
  expires_at: DateTime<Utc>,
}

impl From<PairingRow> for PairingRecord {
  fn from(r: PairingRow) -> Self {
    let status = if r.status == "pending" && r.expires_at <= Utc::now() {
      "expired".to_string()
    } else {
      r.status
    };
    let encode = |bytes: Option<Vec<u8>>| bytes.map(|b| STANDARD.encode(b));
    Self {
      pairing_id: r.id,
      workspace_id: r.workspace_id,
      status,
      new_pk_x25519_b64: STANDARD.encode(r.new_pk_x25519),
      new_pk_mlkem_b64: STANDARD.encode(r.new_pk_mlkem),
      commitment_b64: encode(r.commitment),
      wants_identity: r.wants_identity,
      old_pk_x25519_b64: encode(r.old_pk_x25519),
      old_nonce_b64: encode(r.old_nonce),
      new_nonce_b64: encode(r.new_nonce),
      ct_kem_b64: encode(r.ct_kem),
      wrapped_wmk_b64: encode(r.wrapped_wmk),
      wrapped_identity_b64: encode(r.wrapped_identity),
      created_at: r.created_at,
      expires_at: r.expires_at,
    }
  }
}

fn out_of_step() -> ApiError {
  ApiError::Conflict("pairing session is expired, not at this step, or not found".into())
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
  let commitment = payload
    .commitment_b64
    .as_deref()
    .ok_or_else(|| client_upgrade_required("pair devices"))?;
  let commitment = decode_exact_len_b64("commitment_b64", commitment, PAIRING_NONCE_LEN)?;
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
        workspace_id, user_id, new_pk_x25519, new_pk_mlkem, commitment, wants_identity,
        status, expires_at
      )
      VALUES ($1, $2, $3, $4, $5, $6, 'pending', $7)
      RETURNING id
    "#,
  )
  .bind(payload.workspace_id)
  .bind(user_id)
  .bind(&new_pk_x25519)
  .bind(&new_pk_mlkem)
  .bind(&commitment)
  .bind(payload.wants_identity)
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
      SELECT * FROM e2ee_device_pairings
      WHERE user_id = $1 AND status = 'pending' AND expires_at > now()
        AND commitment IS NOT NULL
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

/// `GET /api/e2ee/pairings/{pairing_id}` — Either device polls for the next step.
pub async fn get_pairing(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(pairing_id): Path<Uuid>,
) -> ApiResult<Json<PairingRecord>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  let row = sqlx::query_as::<_, PairingRow>(
    "SELECT * FROM e2ee_device_pairings WHERE id = $1 AND user_id = $2",
  )
  .bind(pairing_id)
  .bind(user_id)
  .fetch_optional(&state.db)
  .await?
  .ok_or(ApiError::NotFound)?;

  Ok(Json(row.into()))
}

/// `POST /api/e2ee/pairings/{pairing_id}/challenge` — The trusted device the user
/// is holding answers with its one-time key and nonce. The first answer stands.
pub async fn challenge_pairing(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(pairing_id): Path<Uuid>,
  Json(payload): Json<ChallengePairingRequest>,
) -> ApiResult<Json<PairingRecord>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  let old_pk_x25519 = decode_exact_len_b64(
    "old_pk_x25519_b64",
    &payload.old_pk_x25519_b64,
    X25519_PK_LEN,
  )?;
  let old_nonce = decode_exact_len_b64("old_nonce_b64", &payload.old_nonce_b64, PAIRING_NONCE_LEN)?;
  let row = sqlx::query_as::<_, PairingRow>(
    r#"
      UPDATE e2ee_device_pairings
      SET old_pk_x25519 = $1, old_nonce = $2
      WHERE id = $3 AND user_id = $4 AND status = 'pending' AND expires_at > now()
        AND commitment IS NOT NULL
        AND (old_nonce IS NULL OR (old_nonce = $2 AND old_pk_x25519 = $1))
      RETURNING *
    "#,
  )
  .bind(&old_pk_x25519)
  .bind(&old_nonce)
  .bind(pairing_id)
  .bind(user_id)
  .fetch_optional(&state.db)
  .await?
  .ok_or_else(out_of_step)?;
  Ok(Json(row.into()))
}

/// `POST /api/e2ee/pairings/{pairing_id}/reveal` — The locked device discloses the
/// nonce it committed to, once it holds the trusted device's answer.
pub async fn reveal_pairing(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(pairing_id): Path<Uuid>,
  Json(payload): Json<RevealPairingRequest>,
) -> ApiResult<Json<PairingRecord>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  let new_nonce = decode_exact_len_b64("new_nonce_b64", &payload.new_nonce_b64, PAIRING_NONCE_LEN)?;
  let row = sqlx::query_as::<_, PairingRow>(
    r#"
      UPDATE e2ee_device_pairings
      SET new_nonce = $1
      WHERE id = $2 AND user_id = $3 AND status = 'pending' AND expires_at > now()
        AND old_nonce IS NOT NULL
        AND (new_nonce IS NULL OR new_nonce = $1)
      RETURNING *
    "#,
  )
  .bind(&new_nonce)
  .bind(pairing_id)
  .bind(user_id)
  .fetch_optional(&state.db)
  .await?
  .ok_or_else(out_of_step)?;
  Ok(Json(row.into()))
}

/// `POST /api/e2ee/pairings/{pairing_id}/approve` — Trusted device uploads the
/// sealed keys after the user confirmed the code.
pub async fn approve_pairing(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(pairing_id): Path<Uuid>,
  Json(payload): Json<ApprovePairingRequest>,
) -> ApiResult<Json<PairingRecord>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  let ct_kem = decode_exact_len_b64("ct_kem_b64", &payload.ct_kem_b64, MLKEM768_CT_LEN)?;
  let wrapped_wmk = decode_mce1_b64(
    "wrapped_wmk_b64",
    &payload.wrapped_wmk_b64,
    MAX_E2EE_META_BYTES,
  )?;
  let wrapped_identity = payload
    .wrapped_identity_b64
    .as_deref()
    .map(|raw| decode_mce1_b64("wrapped_identity_b64", raw, MAX_E2EE_META_BYTES))
    .transpose()?;

  let row = sqlx::query_as::<_, PairingRow>(
    r#"
      UPDATE e2ee_device_pairings
      SET status = 'approved',
          ct_kem = $1,
          wrapped_wmk = $2,
          wrapped_identity = $3
      WHERE id = $4
        AND user_id = $5
        AND status = 'pending'
        AND expires_at > now()
        AND new_nonce IS NOT NULL
      RETURNING *
    "#,
  )
  .bind(&ct_kem)
  .bind(&wrapped_wmk)
  .bind(&wrapped_identity)
  .bind(pairing_id)
  .bind(user_id)
  .fetch_optional(&state.db)
  .await?
  .ok_or_else(out_of_step)?;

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
