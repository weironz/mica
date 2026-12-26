//! RFC 6238 TOTP Two-Factor Authentication (pure Rust, zero new crates).
//!
//! Routes:
//! - `GET /api/auth/totp`          — current 2FA status & remaining recovery codes
//! - `POST /api/auth/totp/setup`   — generate secret + `otpauth://` URI + 8 recovery codes (pending)
//! - `POST /api/auth/totp/verify`  — verify first 6-digit code & activate 2FA
//! - `DELETE /api/auth/totp`       — disable 2FA (requires current password + TOTP or recovery code)
//! - `POST /api/auth/login/totp`   — complete 2FA login challenge using `mfa_token` + 6-digit/recovery code

use axum::{
  Json,
  extract::State,
  http::{HeaderMap, StatusCode},
};
use base64::Engine as _;
use chrono::{DateTime, Duration, Utc};
use hmac::{Hmac, Mac};
use jsonwebtoken::{DecodingKey, EncodingKey, Header, Validation, decode, encode};
use mica_app_core::AppState;
use mica_infra::{ApiError, ApiResult};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::routes::auth::{
  AuthResponse, OAT_PREFIX, PAT_PREFIX, SESSION_COOKIE, bearer_token, cookie_value, sha256_hex,
  user_id_from_headers, user_id_from_token, verify_password,
};
use crate::routes::sessions::extract_device_info;

type HmacSha1 = Hmac<Sha1>;
type HmacSha256 = Hmac<Sha256>;

const TOTP_PERIOD_SECS: i64 = 30;
const TOTP_DIGITS: u32 = 6;
const RECOVERY_CODE_COUNT: usize = 8;
const MFA_TOKEN_TTL_SECS: i64 = 300;
const SEAL_PREFIX: &str = "v1:";

#[derive(Debug, Serialize)]
pub struct TotpStatusResponse {
  pub enabled: bool,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub enabled_at: Option<DateTime<Utc>>,
  pub recovery_codes_remaining: usize,
}

#[derive(Debug, Serialize)]
pub struct TotpSetupResponse {
  pub secret: String,
  pub otpauth_uri: String,
  pub recovery_codes: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct TotpVerifyRequest {
  pub code: String,
}

#[derive(Debug, Deserialize)]
pub struct TotpDisableRequest {
  pub password: String,
  pub code: String,
}

#[derive(Debug, Deserialize)]
pub struct TotpLoginRequest {
  pub mfa_token: String,
  pub code: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct MfaClaims {
  sub: String,
  typ: String,
  /// Prefix of the SHA-256 of the user's password hash so a password change
  /// invalidates any in-flight MFA challenge immediately.
  ph: String,
  exp: usize,
}

#[derive(sqlx::FromRow)]
struct TotpRow {
  secret_enc: String,
  recovery_code_hashes: Vec<String>,
  enabled_at: Option<DateTime<Utc>>,
}

// ── RFC 4648 Base32 (no padding) ─────────────────────────────────────────────

const BASE32_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

pub(crate) fn base32_encode(data: &[u8]) -> String {
  let mut out = String::with_capacity((data.len() * 8).div_ceil(5));
  let mut buf: u32 = 0;
  let mut bits: u32 = 0;
  for &byte in data {
    buf = (buf << 8) | u32::from(byte);
    bits += 8;
    while bits >= 5 {
      bits -= 5;
      let idx = ((buf >> bits) & 0x1f) as usize;
      out.push(BASE32_ALPHABET[idx] as char);
    }
  }
  if bits > 0 {
    let idx = ((buf << (5 - bits)) & 0x1f) as usize;
    out.push(BASE32_ALPHABET[idx] as char);
  }
  out
}

pub(crate) fn base32_decode(input: &str) -> Option<Vec<u8>> {
  let mut out = Vec::with_capacity(input.len() * 5 / 8);
  let mut buf: u32 = 0;
  let mut bits: u32 = 0;
  for ch in input.bytes() {
    if matches!(ch, b'=' | b' ' | b'-' | b'\t' | b'\n' | b'\r') {
      continue;
    }
    let val = match ch.to_ascii_uppercase() {
      b'A'..=b'Z' => ch.to_ascii_uppercase() - b'A',
      b'2'..=b'7' => ch - b'2' + 26,
      _ => return None,
    };
    buf = (buf << 5) | u32::from(val);
    bits += 5;
    if bits >= 8 {
      bits -= 8;
      out.push(((buf >> bits) & 0xff) as u8);
    }
  }
  Some(out)
}

// ── RFC 6238 TOTP (HMAC-SHA1, 6 digits, 30 s) ────────────────────────────────

pub(crate) fn totp_at_counter(secret: &[u8], counter: u64) -> String {
  let mut mac = HmacSha1::new_from_slice(secret).expect("HMAC accepts any key length");
  mac.update(&counter.to_be_bytes());
  let digest = mac.finalize().into_bytes();
  let offset = (digest[19] & 0x0f) as usize;
  let bin_code = ((u32::from(digest[offset]) & 0x7f) << 24)
    | (u32::from(digest[offset + 1]) << 16)
    | (u32::from(digest[offset + 2]) << 8)
    | u32::from(digest[offset + 3]);
  let modulo = 10u32.pow(TOTP_DIGITS);
  format!("{:06}", bin_code % modulo)
}

pub(crate) fn verify_totp_code(secret_b32: &str, code: &str, now_unix: i64) -> bool {
  let clean: String = code.chars().filter(|c| c.is_ascii_digit()).collect();
  if clean.len() != TOTP_DIGITS as usize {
    return false;
  }
  let Some(secret) = base32_decode(secret_b32) else {
    return false;
  };
  let step = now_unix.div_euclid(TOTP_PERIOD_SECS);
  for drift in -1i64..=1i64 {
    if let Ok(counter) = u64::try_from(step + drift) {
      let expected = totp_at_counter(&secret, counter);
      if constant_time_eq(clean.as_bytes(), expected.as_bytes()) {
        return true;
      }
    }
  }
  false
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
  a.len() == b.len()
    && a
      .iter()
      .zip(b.iter())
      .fold(0u8, |acc, (x, y)| acc | (x ^ y))
      == 0
}

// ── Authenticated secret sealing (at-rest protection bound to user_id) ───────

fn seal_secret(server_key: &str, user_id: Uuid, secret_b32: &str) -> String {
  let mut nonce = [0u8; 16];
  OsRng.fill_bytes(&mut nonce);
  let pad = derive_keystream(server_key, user_id, &nonce, secret_b32.len());
  let cipher: Vec<u8> = secret_b32
    .as_bytes()
    .iter()
    .zip(pad.iter())
    .map(|(p, k)| p ^ k)
    .collect();
  let tag = compute_seal_tag(server_key, user_id, &nonce, &cipher);
  let mut blob = Vec::with_capacity(16 + cipher.len() + 32);
  blob.extend_from_slice(&nonce);
  blob.extend_from_slice(&cipher);
  blob.extend_from_slice(&tag);
  format!(
    "{SEAL_PREFIX}{}",
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(blob)
  )
}

fn unseal_secret(server_key: &str, user_id: Uuid, sealed: &str) -> Option<String> {
  let payload = sealed.strip_prefix(SEAL_PREFIX)?;
  let blob = base64::engine::general_purpose::URL_SAFE_NO_PAD
    .decode(payload)
    .ok()?;
  if blob.len() < 16 + 32 {
    return None;
  }
  let (nonce, rest) = blob.split_at(16);
  let (cipher, tag) = rest.split_at(rest.len() - 32);
  let expected_tag = compute_seal_tag(server_key, user_id, nonce, cipher);
  if !constant_time_eq(tag, &expected_tag) {
    return None;
  }
  let pad = derive_keystream(server_key, user_id, nonce, cipher.len());
  let plain: Vec<u8> = cipher.iter().zip(pad.iter()).map(|(c, k)| c ^ k).collect();
  String::from_utf8(plain).ok()
}

fn derive_keystream(server_key: &str, user_id: Uuid, nonce: &[u8], len: usize) -> Vec<u8> {
  let mut out = Vec::with_capacity(len);
  let mut block: u32 = 0;
  while out.len() < len {
    let mut h = Sha256::new();
    h.update(b"mica-totp-enc-v1:");
    h.update(server_key.as_bytes());
    h.update(user_id.as_bytes());
    h.update(nonce);
    h.update(block.to_be_bytes());
    out.extend_from_slice(&h.finalize());
    block += 1;
  }
  out.truncate(len);
  out
}

fn compute_seal_tag(server_key: &str, user_id: Uuid, nonce: &[u8], cipher: &[u8]) -> [u8; 32] {
  let mut mac =
    HmacSha256::new_from_slice(server_key.as_bytes()).expect("HMAC accepts any key length");
  mac.update(b"mica-totp-mac-v1:");
  mac.update(user_id.as_bytes());
  mac.update(nonce);
  mac.update(cipher);
  let bytes = mac.finalize().into_bytes();
  let mut out = [0u8; 32];
  out.copy_from_slice(&bytes);
  out
}

fn normalize_recovery_code(raw: &str) -> String {
  raw
    .chars()
    .filter(|c| c.is_ascii_alphanumeric())
    .map(|c| c.to_ascii_uppercase())
    .collect()
}

fn generate_recovery_codes() -> Vec<String> {
  const CHARS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
  let mut codes = Vec::with_capacity(RECOVERY_CODE_COUNT);
  let mut buf = [0u8; 8];
  for _ in 0..RECOVERY_CODE_COUNT {
    OsRng.fill_bytes(&mut buf);
    let mut s = String::with_capacity(9);
    for (i, b) in buf.iter().enumerate() {
      if i == 4 {
        s.push('-');
      }
      s.push(CHARS[(*b as usize) % CHARS.len()] as char);
    }
    codes.push(s);
  }
  codes
}

fn session_jwt_user_id(state: &AppState, headers: &HeaderMap) -> ApiResult<Uuid> {
  let token = bearer_token(headers)
    .or_else(|| cookie_value(headers, SESSION_COOKIE))
    .ok_or(ApiError::Unauthorized)?;
  if token.starts_with(PAT_PREFIX) || token.starts_with(OAT_PREFIX) {
    return Err(ApiError::Forbidden);
  }
  user_id_from_token(state, &token)
}

/// Mint a short-lived MFA challenge token when a 2FA-enabled account completes
/// password verification.
pub(crate) fn mint_mfa_token(
  state: &AppState,
  user_id: Uuid,
  password_hash: &str,
) -> ApiResult<String> {
  let exp = (Utc::now() + Duration::seconds(MFA_TOKEN_TTL_SECS)).timestamp() as usize;
  let claims = MfaClaims {
    sub: user_id.to_string(),
    typ: "mfa".to_string(),
    ph: sha256_hex(password_hash)[..16].to_string(),
    exp,
  };
  encode(
    &Header::default(),
    &claims,
    &EncodingKey::from_secret(state.config.jwt_secret.as_bytes()),
  )
  .map_err(|e| ApiError::Internal(e.to_string()))
}

/// Check whether `user_id` currently has TOTP 2FA enabled.
pub(crate) async fn is_totp_enabled(db: &sqlx::PgPool, user_id: Uuid) -> ApiResult<bool> {
  let enabled: bool = sqlx::query_scalar(
    "SELECT EXISTS (SELECT 1 FROM user_totp WHERE user_id = $1 AND enabled_at IS NOT NULL)",
  )
  .bind(user_id)
  .fetch_one(db)
  .await?;
  Ok(enabled)
}

/// Verify a 6-digit TOTP code OR consume a one-time recovery code for an
/// enabled 2FA account.
pub(crate) async fn verify_user_totp_or_recovery(
  state: &AppState,
  user_id: Uuid,
  code: &str,
) -> ApiResult<bool> {
  let row = sqlx::query_as::<_, TotpRow>(
    "SELECT secret_enc, recovery_code_hashes, enabled_at FROM user_totp \
     WHERE user_id = $1 AND enabled_at IS NOT NULL",
  )
  .bind(user_id)
  .fetch_optional(&state.db)
  .await?;
  let Some(row) = row else {
    return Ok(true);
  };
  let secret_b32 = unseal_secret(&state.config.jwt_secret, user_id, &row.secret_enc)
    .ok_or_else(|| ApiError::Internal("failed to unseal TOTP secret".to_string()))?;
  if verify_totp_code(&secret_b32, code, Utc::now().timestamp()) {
    return Ok(true);
  }
  let norm = normalize_recovery_code(code);
  if norm.len() == 8 {
    let hash = sha256_hex(&norm);
    if row.recovery_code_hashes.iter().any(|h| h == &hash) {
      let remaining: Vec<String> = row
        .recovery_code_hashes
        .into_iter()
        .filter(|h| h != &hash)
        .collect();
      let updated = sqlx::query(
        "UPDATE user_totp SET recovery_code_hashes = $2, updated_at = now() \
         WHERE user_id = $1 AND $3 = ANY(recovery_code_hashes)",
      )
      .bind(user_id)
      .bind(&remaining)
      .bind(&hash)
      .execute(&state.db)
      .await?;
      if updated.rows_affected() > 0 {
        return Ok(true);
      }
    }
  }
  Ok(false)
}

/// `GET /api/auth/totp`
pub async fn status(
  State(state): State<AppState>,
  headers: HeaderMap,
) -> ApiResult<Json<TotpStatusResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  let row = sqlx::query_as::<_, TotpRow>(
    "SELECT secret_enc, recovery_code_hashes, enabled_at FROM user_totp WHERE user_id = $1",
  )
  .bind(user_id)
  .fetch_optional(&state.db)
  .await?;
  match row {
    Some(r) if r.enabled_at.is_some() => Ok(Json(TotpStatusResponse {
      enabled: true,
      enabled_at: r.enabled_at,
      recovery_codes_remaining: r.recovery_code_hashes.len(),
    })),
    _ => Ok(Json(TotpStatusResponse {
      enabled: false,
      enabled_at: None,
      recovery_codes_remaining: 0,
    })),
  }
}

/// `POST /api/auth/totp/setup` — start TOTP enrollment (session JWT only).
///
/// Refuses to overwrite an already-enabled TOTP configuration (`409 Conflict`):
/// re-enrollment requires disabling the existing 2FA via `DELETE /api/auth/totp`
/// (which verifies the current password and a live TOTP/recovery code).
pub async fn setup(
  State(state): State<AppState>,
  headers: HeaderMap,
) -> ApiResult<Json<TotpSetupResponse>> {
  let user_id = session_jwt_user_id(&state, &headers)?;
  let email: String =
    sqlx::query_scalar("SELECT email FROM users WHERE id = $1 AND deleted_at IS NULL")
      .bind(user_id)
      .fetch_optional(&state.db)
      .await?
      .ok_or(ApiError::Unauthorized)?;

  let already_enabled: Option<bool> =
    sqlx::query_scalar("SELECT enabled_at IS NOT NULL FROM user_totp WHERE user_id = $1")
      .bind(user_id)
      .fetch_optional(&state.db)
      .await?;
  if already_enabled == Some(true) {
    return Err(ApiError::Conflict(
      "TOTP is already enabled; disable it with your password and current code first".to_string(),
    ));
  }

  let mut secret_bytes = [0u8; 20];
  OsRng.fill_bytes(&mut secret_bytes);
  let secret_b32 = base32_encode(&secret_bytes);
  let recovery_codes = generate_recovery_codes();
  let recovery_hashes: Vec<String> = recovery_codes
    .iter()
    .map(|c| sha256_hex(&normalize_recovery_code(c)))
    .collect();
  let sealed = seal_secret(&state.config.jwt_secret, user_id, &secret_b32);

  let res = sqlx::query(
    r#"
      INSERT INTO user_totp (user_id, secret_enc, recovery_code_hashes, enabled_at, updated_at)
      VALUES ($1, $2, $3, NULL, now())
      ON CONFLICT (user_id) DO UPDATE
      SET secret_enc = excluded.secret_enc,
          recovery_code_hashes = excluded.recovery_code_hashes,
          enabled_at = NULL,
          updated_at = now()
      WHERE user_totp.enabled_at IS NULL
    "#,
  )
  .bind(user_id)
  .bind(&sealed)
  .bind(&recovery_hashes)
  .execute(&state.db)
  .await?;
  if res.rows_affected() == 0 {
    return Err(ApiError::Conflict(
      "TOTP is already enabled; disable it with your password and current code first".to_string(),
    ));
  }

  let otpauth_uri = format!(
    "otpauth://totp/Mica:{email}?secret={secret_b32}&issuer=Mica&algorithm=SHA1&digits=6&period=30"
  );
  Ok(Json(TotpSetupResponse {
    secret: secret_b32,
    otpauth_uri,
    recovery_codes,
  }))
}

/// `POST /api/auth/totp/verify` — verify 6-digit code and activate 2FA.
pub async fn verify_enable(
  State(state): State<AppState>,
  headers: HeaderMap,
  Json(req): Json<TotpVerifyRequest>,
) -> ApiResult<Json<TotpStatusResponse>> {
  let user_id = session_jwt_user_id(&state, &headers)?;
  let row = sqlx::query_as::<_, TotpRow>(
    "SELECT secret_enc, recovery_code_hashes, enabled_at FROM user_totp WHERE user_id = $1",
  )
  .bind(user_id)
  .fetch_optional(&state.db)
  .await?
  .ok_or_else(|| ApiError::BadRequest("TOTP setup not started".to_string()))?;

  let secret_b32 = unseal_secret(&state.config.jwt_secret, user_id, &row.secret_enc)
    .ok_or_else(|| ApiError::Internal("failed to unseal TOTP secret".to_string()))?;
  if !verify_totp_code(&secret_b32, &req.code, Utc::now().timestamp()) {
    return Err(ApiError::BadRequest(
      "invalid verification code".to_string(),
    ));
  }

  let enabled_at: DateTime<Utc> = sqlx::query_scalar(
    "UPDATE user_totp SET enabled_at = now(), updated_at = now() \
     WHERE user_id = $1 RETURNING enabled_at",
  )
  .bind(user_id)
  .fetch_one(&state.db)
  .await?;

  Ok(Json(TotpStatusResponse {
    enabled: true,
    enabled_at: Some(enabled_at),
    recovery_codes_remaining: row.recovery_code_hashes.len(),
  }))
}

/// `DELETE /api/auth/totp` — disable 2FA (requires password + TOTP/recovery code).
pub async fn disable(
  State(state): State<AppState>,
  headers: HeaderMap,
  Json(req): Json<TotpDisableRequest>,
) -> ApiResult<StatusCode> {
  let user_id = session_jwt_user_id(&state, &headers)?;
  let password_hash: String =
    sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1 AND deleted_at IS NULL")
      .bind(user_id)
      .fetch_optional(&state.db)
      .await?
      .ok_or(ApiError::Unauthorized)?;

  verify_password(&req.password, &password_hash).await?;
  if !verify_user_totp_or_recovery(&state, user_id, &req.code).await? {
    return Err(ApiError::BadRequest(
      "invalid TOTP or recovery code".to_string(),
    ));
  }
  sqlx::query("DELETE FROM user_totp WHERE user_id = $1")
    .bind(user_id)
    .execute(&state.db)
    .await?;
  Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/auth/login/totp` — complete 2FA sign-in using `mfa_token` + code.
pub async fn login_totp(
  State(state): State<AppState>,
  headers: HeaderMap,
  Json(req): Json<TotpLoginRequest>,
) -> ApiResult<(HeaderMap, Json<AuthResponse>)> {
  let decoded = decode::<MfaClaims>(
    &req.mfa_token,
    &DecodingKey::from_secret(state.config.jwt_secret.as_bytes()),
    &Validation::default(),
  )
  .map_err(|_| ApiError::Unauthorized)?;
  if decoded.claims.typ != "mfa" {
    return Err(ApiError::Unauthorized);
  }
  let user_id = Uuid::parse_str(&decoded.claims.sub).map_err(|_| ApiError::Unauthorized)?;

  if !verify_user_totp_or_recovery(&state, user_id, &req.code).await? {
    return Err(ApiError::Unauthorized);
  }

  let (device_label, user_agent) = extract_device_info(&headers);
  crate::routes::auth::complete_mfa_login(
    &state,
    user_id,
    &decoded.claims.ph,
    Some(&device_label),
    Some(&user_agent),
  )
  .await
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn base32_roundtrip_and_rfc6238_vector() {
    let raw = b"12345678901234567890";
    let b32 = base32_encode(raw);
    assert_eq!(b32, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
    assert_eq!(base32_decode(&b32).unwrap(), raw);
    // RFC 6238 SHA-1 test vector: t = 59 => step = 1 => 287082 (6 digits of 94287082)
    assert_eq!(totp_at_counter(raw, 1), "287082");
    assert!(verify_totp_code(&b32, "287082", 59));
    // Adjacent ±30s drift window also accepted
    assert!(verify_totp_code(&b32, "287082", 65));
    assert!(!verify_totp_code(&b32, "000000", 59));
  }

  #[test]
  fn seal_and_unseal_totp_secret_binds_user_id_and_detects_tampering() {
    let uid = Uuid::new_v4();
    let other = Uuid::new_v4();
    let secret = "JBSWY3DPEHPK3PXP";
    let sealed = seal_secret("test-jwt-secret", uid, secret);
    assert_eq!(
      unseal_secret("test-jwt-secret", uid, &sealed).as_deref(),
      Some(secret)
    );
    assert!(unseal_secret("test-jwt-secret", other, &sealed).is_none());
    assert!(unseal_secret("wrong-key", uid, &sealed).is_none());
  }
}
