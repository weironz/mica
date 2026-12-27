use argon2::{
  Argon2,
  password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString, rand_core::OsRng},
};
use axum::{
  Json,
  extract::{Request, State},
  http::{
    HeaderMap, HeaderValue, StatusCode,
    header::{AUTHORIZATION, SET_COOKIE},
  },
  middleware::Next,
  response::{IntoResponse, Response},
};
use chrono::{DateTime, Duration, Utc};
use jsonwebtoken::{DecodingKey, EncodingKey, Header, Validation, decode, encode};
use mica_app_core::{AppState, store};
use mica_infra::{ApiError, ApiResult, Environment};

use super::email_verify;
use crate::password_strength;
pub use mica_api_types::{AuthResponse, MeResponse, User as UserResponse};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::FromRow;
use uuid::Uuid;

#[derive(Debug, Deserialize)]
pub struct RegisterRequest {
  email: String,
  display_name: String,
  password: String,
}

/// Advisory-lock key serializing `register`.
///
/// A fixed number, not derived from anything: the race it closes is between two
/// DIFFERENT addresses on an empty instance, so a per-email or per-request key
/// would let both racers proceed. Change it only if `register` stops being the
/// only holder — a second holder of a DIFFERENT constant would not serialize
/// against this one.
const REGISTRATION_LOCK_KEY: i64 = 0x6d69_6361_7265_6731;

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
  email: String,
  password: String,
  /// Optional 6-digit TOTP or recovery code when signing in to a 2FA-enabled
  /// account directly in one step.
  #[serde(default)]
  totp_code: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct RefreshRequest {
  /// Optional because web no longer has it: the refresh token lives in an
  /// `HttpOnly` cookie there, so the browser sends it and script never sees it.
  /// Desktop still posts it in the body — it has no cookie jar we control.
  #[serde(default)]
  refresh_token: Option<String>,
}

/// No `used_at` here on purpose: whether the token is already spent is decided
/// by the conditional UPDATE in [refresh], not by reading the value first —
/// reading it would be a check-then-act that two concurrent refreshes could
/// both pass.
#[derive(Debug, FromRow)]
struct RefreshTokenRow {
  user_id: Uuid,
  family_id: Uuid,
  expires_at: DateTime<Utc>,
  revoked_at: Option<DateTime<Utc>>,
}

#[derive(Debug, FromRow)]
struct UserRow {
  id: Uuid,
  email: String,
  display_name: String,
  password_hash: String,
  created_at: DateTime<Utc>,
  avatar_key: Option<String>,
  /// NULL = the address was never confirmed, so this account cannot sign in.
  /// Every account that predates migration 0018 was grandfathered as verified.
  email_verified_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Claims {
  sub: String,
  exp: usize,
  /// Issued-at (unix seconds). Optional on the way IN so tokens minted before
  /// #29 still decode — the PAT-mint epoch check treats a missing `iat` as 0,
  /// which is exactly as untrusted as those tokens are.
  #[serde(default)]
  iat: Option<usize>,
}

/// `POST /api/auth/register`
///
/// Whether the account that was just created can sign in RIGHT NOW.
///
/// The server is the only side that knows: the first account on an empty
/// instance is verified on the spot (see [`register`]), every later one has to
/// confirm its address. This used to be invisible — both cases answered
/// `204 No Content`, so the client had to guess, guessed "check your email",
/// and told the very first operator of a fresh install to wait for a message
/// that was never sent and was never needed. A fact the server acts on has to
/// be a fact the server reports.
#[derive(Debug, Serialize)]
pub struct RegisterResponse {
  pub verified: bool,
}

/// Answers `204 No Content`, not a session: the account cannot be signed in to
/// until its address is confirmed, so handing back tokens would contradict the
/// gate in [`login`]. The client's next step is "check your email".
pub async fn register(
  State(state): State<AppState>,
  Json(payload): Json<RegisterRequest>,
) -> ApiResult<Json<RegisterResponse>> {
  // Registration is CLOSED unless the operator opened it
  // (`MICA_REGISTRATION_ENABLED=true`). Login and refresh for existing users are
  // unaffected — this gate is only about minting NEW accounts.
  //
  // The one exception is a brand-new instance with no users at all. Without it,
  // defaulting to closed would make a fresh self-hosted install unusable: nothing
  // to log in as, and no way to create the first account short of knowing to set
  // an env var first. So the very first account is always allowed, and the door
  // shuts behind it.
  let email = normalize_email(&payload.email)?;
  let display_name = normalize_display_name(&payload.display_name)?;
  // The email and display name go in: the cheapest guess against a specific
  // account is that the password is made out of its own name.
  validate_password(&payload.password, &[&email, &display_name])?;

  let password_hash = hash_password(&payload.password).await?;

  // One statement, so "is this the first account?" cannot be answered stale —
  // and `is_admin` is computed from the SAME snapshot as the guard, so the
  // account that stands the instance up is the one that can configure it
  // (migration 0021).
  //
  // The `WHERE NOT EXISTS` guard is NOT sufficient on its own, which is what
  // this transaction and the advisory lock below exist for. A subquery in a
  // data-modifying statement is evaluated against the STATEMENT's snapshot, and
  // under READ COMMITTED two concurrent registrations on an empty table each
  // take their snapshot before either insert is visible — so BOTH see "no users
  // yet", both pass the guard, and the instance ends up with two accounts, the
  // second of which is also `is_admin = true` because it computed the flag from
  // the same empty snapshot. There is no constraint that could have caught it:
  // `users_email_key` only prevents the same ADDRESS twice, and the two racers
  // are registering different addresses by construction.
  //
  // The lock serializes every registration against every other one, so the
  // second transaction's statement snapshot is taken after the first commits and
  // its `NOT EXISTS` genuinely sees the row. It is TRANSACTION-scoped
  // (`pg_advisory_xact_lock`, released at commit/rollback, no unlock to forget)
  // and a constant key: registration is a low-frequency, operator-facing path,
  // so serializing all of it costs nothing measurable, and a per-email key would
  // not help — the race is two DIFFERENT addresses.
  //
  // Extracted so the concurrency test drives THIS function rather than a copy of
  // the SQL: a test that retypes the statement passes whether or not the lock is
  // there, which is the "test can pass in a vacuum" trap docs/dev/lessons.md records.
  let mut tx = state.db.begin().await?;
  let user = insert_registered_user(
    &mut tx,
    &email,
    &display_name,
    &password_hash,
    state.config.registration_enabled,
  )
  .await?;

  // No row = the `WHERE` refused it: registration is closed and this instance
  // already has an account. Same 403 as before, and deliberately no hint about
  // whether the address was taken — a closed door should not answer questions.
  let Some(user) = user else {
    tx.rollback().await?;
    return Err(ApiError::Forbidden);
  };

  // The first-run account is verified on the spot, and this is not a shortcut.
  // It is the operator, on a fresh instance they just started, with nobody to
  // prove anything to — and quite possibly with no mail backend configured yet
  // (`build_mailer` falls back to logging). Requiring them to receive an email
  // from a server that may be unable to send one would turn the bootstrap
  // exception into a locked door, which is the opposite of its purpose.
  if !state.config.registration_enabled {
    sqlx::query("UPDATE users SET email_verified_at = now() WHERE id = $1")
      .bind(user.id)
      .execute(&mut *tx)
      .await?;
    tx.commit().await?;
    return Ok(Json(RegisterResponse { verified: true }));
  }

  tx.commit().await?;

  // Otherwise: the account exists but cannot be signed in to until the address is
  // confirmed. Best-effort mail — the row is already committed, so a mail outage
  // must not fail the request and leave someone holding an account they were told
  // was never created. `resend-verification` is the way back.
  if !email_verify::mint_and_send(&state, user.id, &user.email).await {
    tracing::warn!(user_id = %user.id, "registered but the verification email did not go out");
  }

  // 204, not a session: handing back tokens here would contradict the login gate
  // two lines below. Same shape as `forgot` — "we sent you mail" carries no body.
  Ok(Json(RegisterResponse { verified: false }))
}

pub async fn login(
  State(state): State<AppState>,
  headers: HeaderMap,
  Json(payload): Json<LoginRequest>,
) -> ApiResult<Response> {
  let email = normalize_email(&payload.email)?;

  let user = sqlx::query_as::<_, UserRow>(
    r#"
      SELECT id, email, display_name, password_hash, created_at, avatar_key, email_verified_at
      FROM users
      WHERE email = $1 AND deleted_at IS NULL
    "#,
  )
  .bind(email)
  .fetch_optional(&state.db)
  .await?;
  let Some(user) = user else {
    // Pay the same Argon2 verify an existing account pays. Answering an
    // unknown address immediately made "is this email registered?" a timing
    // question any caller could ask — the oracle `forgot` and `register` are
    // careful not to be.
    let _ = verify_password(&payload.password, dummy_password_hash().await).await;
    return Err(ApiError::Unauthorized);
  };

  verify_password(&payload.password, &user.password_hash).await?;
  // AFTER the password check, on purpose: answering "confirm your email" to a
  // wrong password would tell a stranger the address is registered. Reaching this
  // line means the caller already knows the credentials.
  email_verify::ensure_verified(user.email_verified_at)?;

  // TOTP 2FA gate (runs after password + email verification so 2FA enrollment
  // is never leaked to an unauthenticated password guesser).
  if super::totp::is_totp_enabled(&state.db, user.id).await? {
    match payload
      .totp_code
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
    {
      Some(code) => {
        if !super::totp::verify_user_totp_or_recovery(&state, user.id, code).await? {
          return Err(ApiError::Unauthorized);
        }
      }
      None => {
        let mfa_token = super::totp::mint_mfa_token(&state, user.id, &user.password_hash)?;
        return Ok(
          (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({
              "error": "two-factor authentication required",
              "code": "totp_required",
              "mfa_token": mfa_token,
            })),
          )
            .into_response(),
        );
      }
    }
  }

  let (device_label, user_agent) = super::sessions::extract_device_info(&headers);
  let mut tx = state.db.begin().await?;
  // The refresh family is minted under the user-row lock (#123): a password
  // reset/change that ran while this login was in flight bumped the hash and
  // revoked every session, so a login that verified an OLD password longer ago
  // cannot mint a rotatable family the rotation never saw.
  let locked = lock_user_row(&mut tx, user.id).await?;
  if locked.password_hash != user.password_hash {
    return Err(ApiError::Unauthorized);
  }
  let response = auth_response_locked(
    &state,
    &mut tx,
    locked,
    Uuid::new_v4(),
    Some(&device_label),
    Some(&user_agent),
  )
  .await?;
  tx.commit().await?;
  Ok((auth_cookie_headers(&state, &response), Json(response)).into_response())
}

/// Outcome of inline email/password (+ optional TOTP) authentication used by
/// server-rendered OAuth 2.1 authorization pages (`/oauth/login`).
pub(crate) enum BrowserLoginOutcome {
  Authenticated(HeaderMap),
  TotpRequired,
  InvalidCredentials,
  EmailNotVerified,
}

/// Authenticate a browser session for server-rendered OAuth consent flows using
/// the exact same constant-time Argon2, email verification, TOTP 2FA, and
/// user-row-lock guarantees as [`login`].
pub(crate) async fn authenticate_browser_session(
  state: &AppState,
  headers: &HeaderMap,
  raw_email: &str,
  password: &str,
  totp_code: Option<&str>,
) -> ApiResult<BrowserLoginOutcome> {
  let Ok(email) = normalize_email(raw_email) else {
    let _ = verify_password(password, dummy_password_hash().await).await;
    return Ok(BrowserLoginOutcome::InvalidCredentials);
  };

  let user = sqlx::query_as::<_, UserRow>(
    r#"
      SELECT id, email, display_name, password_hash, created_at, avatar_key, email_verified_at
      FROM users
      WHERE email = $1 AND deleted_at IS NULL
    "#,
  )
  .bind(email)
  .fetch_optional(&state.db)
  .await?;
  let Some(user) = user else {
    let _ = verify_password(password, dummy_password_hash().await).await;
    return Ok(BrowserLoginOutcome::InvalidCredentials);
  };

  if verify_password(password, &user.password_hash)
    .await
    .is_err()
  {
    return Ok(BrowserLoginOutcome::InvalidCredentials);
  }
  if email_verify::ensure_verified(user.email_verified_at).is_err() {
    return Ok(BrowserLoginOutcome::EmailNotVerified);
  }

  if super::totp::is_totp_enabled(&state.db, user.id).await? {
    match totp_code.map(str::trim).filter(|s| !s.is_empty()) {
      Some(code) => {
        if !super::totp::verify_user_totp_or_recovery(state, user.id, code).await? {
          return Ok(BrowserLoginOutcome::InvalidCredentials);
        }
      }
      None => return Ok(BrowserLoginOutcome::TotpRequired),
    }
  }

  let (device_label, user_agent) = super::sessions::extract_device_info(headers);
  let mut tx = state.db.begin().await?;
  let locked = lock_user_row(&mut tx, user.id).await?;
  if locked.password_hash != user.password_hash {
    return Ok(BrowserLoginOutcome::InvalidCredentials);
  }
  let response = auth_response_locked(
    state,
    &mut tx,
    locked,
    Uuid::new_v4(),
    Some(&device_label),
    Some(&user_agent),
  )
  .await?;
  tx.commit().await?;
  Ok(BrowserLoginOutcome::Authenticated(auth_cookie_headers(
    state, &response,
  )))
}

/// Complete a 2FA login challenge after `totp::login_totp` verified the code.
pub(crate) async fn complete_mfa_login(
  state: &AppState,
  user_id: Uuid,
  expected_pw_hash_prefix: &str,
  device_label: Option<&str>,
  user_agent: Option<&str>,
) -> ApiResult<(HeaderMap, Json<AuthResponse>)> {
  let mut tx = state.db.begin().await?;
  let locked = lock_user_row(&mut tx, user_id).await?;
  email_verify::ensure_verified(locked.email_verified_at)?;
  if &sha256_hex(&locked.password_hash)[..16] != expected_pw_hash_prefix {
    return Err(ApiError::Unauthorized);
  }
  let response = auth_response_locked(
    state,
    &mut tx,
    locked,
    Uuid::new_v4(),
    device_label,
    user_agent,
  )
  .await?;
  tx.commit().await?;
  Ok((auth_cookie_headers(state, &response), Json(response)))
}

/// Issuance for a fresh sign-in, run inside the caller's user-row-lock
/// transaction so the refresh INSERT shares the serialization boundary with
/// rotation (see [login]).
async fn auth_response_locked(
  state: &AppState,
  tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
  user: UserRow,
  family_id: Uuid,
  device_label: Option<&str>,
  user_agent: Option<&str>,
) -> ApiResult<AuthResponse> {
  let now = Utc::now();
  let expires_at = now + Duration::seconds(state.config.access_token_ttl_seconds);
  let claims = Claims {
    sub: user.id.to_string(),
    exp: expires_at.timestamp() as usize,
    iat: Some(now.timestamp() as usize),
  };
  let access_token = encode(
    &Header::default(),
    &claims,
    &EncodingKey::from_secret(state.config.jwt_secret.as_bytes()),
  )
  .map_err(|error| ApiError::Internal(error.to_string()))?;
  let refresh_token = mint_refresh_token_in_tx(
    tx,
    state.config.refresh_token_ttl_seconds,
    user.id,
    family_id,
    device_label,
    user_agent,
  )
  .await?;
  Ok(AuthResponse {
    access_token,
    token_type: "Bearer".to_string(),
    expires_at,
    refresh_token,
    user: UserResponse::from(user),
  })
}

pub async fn me(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<Json<MeResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;

  let user = sqlx::query_as::<_, UserRow>(
    r#"
      SELECT id, email, display_name, password_hash, created_at, avatar_key, email_verified_at
      FROM users
      WHERE id = $1 AND deleted_at IS NULL
    "#,
  )
  .bind(user_id)
  .fetch_optional(&state.db)
  .await?
  .ok_or(ApiError::Unauthorized)?;

  Ok(Json(MeResponse {
    user: UserResponse::from(user),
  }))
}

#[derive(Debug, Deserialize)]
pub struct UpdateMeRequest {
  display_name: String,
}

/// `PATCH /api/auth/me` — update the signed-in user's display name.
pub async fn update_me(
  State(state): State<AppState>,
  headers: HeaderMap,
  Json(payload): Json<UpdateMeRequest>,
) -> ApiResult<Json<MeResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  let display_name = normalize_display_name(&payload.display_name)?;

  let user = sqlx::query_as::<_, UserRow>(
    r#"
      UPDATE users
      SET display_name = $1, updated_at = now()
      WHERE id = $2 AND deleted_at IS NULL
      RETURNING id, email, display_name, password_hash, created_at, avatar_key, email_verified_at
    "#,
  )
  .bind(display_name)
  .bind(user_id)
  .fetch_optional(&state.db)
  .await?
  .ok_or(ApiError::Unauthorized)?;

  Ok(Json(MeResponse {
    user: UserResponse::from(user),
  }))
}

#[derive(Debug, Serialize, Deserialize)]
pub struct UserSettingsBody {
  settings: serde_json::Value,
}

/// `GET /api/auth/me/settings` — the signed-in user's synced client settings.
///
/// A user with no row yet gets `{}`, not a 404: "never saved any" and "saved
/// the empty set" are the same thing to a client deciding which toggles to
/// apply, and a 404 would make every fresh account log an error on first boot.
pub async fn get_settings(
  State(state): State<AppState>,
  headers: HeaderMap,
) -> ApiResult<Json<UserSettingsBody>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  let settings: Option<(serde_json::Value,)> =
    sqlx::query_as("SELECT settings FROM user_settings WHERE user_id = $1")
      .bind(user_id)
      .fetch_optional(&state.db)
      .await?;
  Ok(Json(UserSettingsBody {
    settings: settings.map_or_else(|| serde_json::json!({}), |(s,)| s),
  }))
}

/// `PUT /api/auth/me/settings` — replace the synced settings blob whole.
///
/// PUT, not PATCH: the client owns the vocabulary and always sends its full
/// synced set, so replace-whole is the true semantics — a merge would resurrect
/// keys a newer client deliberately dropped. Last write wins across devices;
/// settings are low-frequency and single-user, there is no conflict to referee.
pub async fn put_settings(
  State(state): State<AppState>,
  headers: HeaderMap,
  Json(payload): Json<UserSettingsBody>,
) -> ApiResult<StatusCode> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  if !payload.settings.is_object() {
    return Err(ApiError::BadRequest(
      "settings must be a JSON object".into(),
    ));
  }
  // A settings blob is a handful of toggles. The cap is against the table
  // quietly becoming somebody's free key-value store, not a real limit anyone
  // legitimate will meet.
  const MAX_BYTES: usize = 16 * 1024;
  if payload.settings.to_string().len() > MAX_BYTES {
    return Err(ApiError::BadRequest("settings too large".into()));
  }
  sqlx::query(
    "INSERT INTO user_settings(user_id, settings, updated_at) VALUES ($1, $2, now())
     ON CONFLICT (user_id) DO UPDATE SET settings = excluded.settings, updated_at = now()",
  )
  .bind(user_id)
  .bind(&payload.settings)
  .execute(&state.db)
  .await?;
  Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct ChangePasswordRequest {
  current_password: String,
  new_password: String,
}

/// `POST /api/auth/password` — change the signed-in user's password.
pub async fn change_password(
  State(state): State<AppState>,
  headers: HeaderMap,
  Json(payload): Json<ChangePasswordRequest>,
) -> ApiResult<StatusCode> {
  let user_id = user_id_from_headers(&state, &headers).await?;

  let user = sqlx::query_as::<_, UserRow>(
    r#"
      SELECT id, email, display_name, password_hash, created_at, avatar_key, email_verified_at
      FROM users
      WHERE id = $1 AND deleted_at IS NULL
    "#,
  )
  .bind(user_id)
  .fetch_optional(&state.db)
  .await?
  .ok_or(ApiError::Unauthorized)?;

  verify_password(&payload.current_password, &user.password_hash).await?;
  // AFTER the current password is proven, and with this user's own identifiers:
  // the row had to be fetched anyway, and checking first would let an
  // unauthenticated caller probe which passwords the policy accepts.
  validate_password(&payload.new_password, &[&user.email, &user.display_name])?;
  let password_hash = hash_password(&payload.new_password).await?;

  // The new hash is computed BEFORE the transaction: Argon2 is the slow step
  // and must not sit under the user-row lock (the gate already accounts for
  // it). The UPDATE and the session revocation then share ONE transaction on
  // the same user-row lock the credential issuers take (#123) — a failure to
  // revoke rolls the new password and epoch back with it, instead of leaving a
  // committed password change behind a failed revoke.
  let mut tx = state.db.begin().await?;
  let locked = lock_user_row(&mut tx, user_id).await?;
  // Bind the password we already VERIFIED to the row state under the lock: a
  // concurrent reset/change that committed between that verify and this lock
  // bumped the hash, and replaying the old `current_password` must not overwrite
  // the newer credential. Same contract as [login] — compare the captured hash,
  // never a second Argon2 run under the lock. Returning drops `tx` (rollback).
  if locked.password_hash != user.password_hash {
    return Err(ApiError::Unauthorized);
  }
  sqlx::query(
    r#"
      UPDATE users
      SET password_hash = $1, updated_at = now(),
          credential_epoch = extract(epoch from now())::bigint
      WHERE id = $2
    "#,
  )
  .bind(password_hash)
  .bind(user_id)
  .execute(&mut *tx)
  .await?;
  // Changing a password is what people do when they think someone else is in
  // their account, so every other sign-in has to die with it — otherwise the
  // intruder keeps a 30-day refresh token and the password change achieves
  // nothing. The caller's own session dies too and it simply signs in again;
  // that is cheaper than reasoning about which family is "this" device.
  revoke_user_sessions_in_tx(&mut tx, user_id).await?;
  tx.commit().await?;

  Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct DeleteAccountRequest {
  /// Current password — deleting an account is irreversible, so it is gated the
  /// same way `change_password` is.
  pub password: String,
}

/// `DELETE /api/auth/me` — permanently delete the caller's account and ALL data
/// they OWN: every workspace they own (its documents, versions, files, shares,
/// CRDT base + history all cascade on `workspace_id`), plus their API/refresh
/// tokens and memberships. The user's right-to-be-forgotten path. Gated on the
/// current password. File object keys are durably staged for GC before the DB
/// cascade; S3 deletion is attempted immediately after commit.
pub async fn delete_account(
  State(state): State<AppState>,
  headers: HeaderMap,
  Json(payload): Json<DeleteAccountRequest>,
) -> ApiResult<StatusCode> {
  let user_id = user_id_from_headers(&state, &headers).await?;

  let user = sqlx::query_as::<_, UserRow>(
    "SELECT id, email, display_name, password_hash, created_at, avatar_key, email_verified_at FROM users WHERE id = $1 AND deleted_at IS NULL",
  )
  .bind(user_id)
  .fetch_optional(&state.db)
  .await?
  .ok_or(ApiError::Unauthorized)?;
  verify_password(&payload.password, &user.password_hash).await?;

  let keys = delete_user_and_owned(
    &state.db,
    user_id,
    state
      .storage
      .as_ref()
      .map_or(7 * 24 * 60 * 60, |s| s.presign_ttl_seconds),
  )
  .await?;
  if let Some(storage) = &state.storage {
    super::workspaces::delete_objects(
      storage,
      keys
        .iter()
        .map(|(workspace_id, key)| (*workspace_id, key.as_str())),
    )
    .await;
    // The face goes too. Avatars live under `avatars/{user_id}/`, outside
    // every workspace prefix, so neither the cascade above nor the blob GC
    // ever reaches them — a deleted account's picture used to stay in storage
    // forever. Best effort, after commit: the account is already gone.
    if let Some(avatar) = user.avatar_key.as_deref().filter(|key| !key.is_empty())
      && let Err(error) = crate::http_client::outbound_client()
        .delete(storage.presign_delete(avatar))
        .send()
        .await
    {
      tracing::warn!(%user_id, error = %error.without_url(), "delete account: avatar object left behind");
    }
  }
  Ok(StatusCode::NO_CONTENT)
}

/// The transactional cascade behind [`delete_account`], separated so a DB test
/// can exercise it without minting a token. Deletes the user's owned workspaces
/// (all content cascades on `workspace_id`) and the shares they authored, then
/// turns the user row into a tombstone (see the body, and migration 0031).
/// Atomic: either the account and everything it owns is gone, or nothing is.
/// Pending-upload ledger rows deliberately have no workspace FK, so storage
/// failures after commit remain recoverable by blob GC.
pub async fn delete_user_and_owned(
  db: &sqlx::PgPool,
  user_id: Uuid,
  presign_ttl_seconds: u64,
) -> ApiResult<Vec<(Uuid, String)>> {
  let mut tx = db.begin().await?;
  // Block a concurrent workspace create's owner FK check before taking the
  // workspace snapshot. Each workspace row lock then blocks concurrent file
  // INSERTs until the pending ledger and cascades have committed together.
  let user_exists: Option<Uuid> =
    sqlx::query_scalar("SELECT id FROM users WHERE id = $1 AND deleted_at IS NULL FOR UPDATE")
      .bind(user_id)
      .fetch_optional(&mut *tx)
      .await?;
  if user_exists.is_none() {
    return Err(ApiError::NotFound);
  }
  let workspace_ids: Vec<Uuid> =
    sqlx::query_scalar("SELECT id FROM workspaces WHERE owner_id = $1 ORDER BY id FOR UPDATE")
      .bind(user_id)
      .fetch_all(&mut *tx)
      .await?;
  let keys: Vec<(Uuid, String)> = sqlx::query_as(
    "SELECT workspace_id, object_key FROM files \
     WHERE workspace_id = ANY($1) ORDER BY workspace_id, object_key",
  )
  .bind(&workspace_ids)
  .fetch_all(&mut *tx)
  .await?;
  for (workspace_id, key) in &keys {
    // Do not take the key advisory lock while holding a workspace row lock:
    // `complete` takes key before its file INSERT's FK workspace lock. GC's
    // registered-row cleanup uses a version-conditional DELETE so this UPSERT
    // cannot be removed by a stale GC observation.
    store::record_pending_file_upload_tx(&mut tx, *workspace_id, key, presign_ttl_seconds).await?;
  }
  sqlx::query("DELETE FROM workspaces WHERE owner_id = $1")
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
  sqlx::query("DELETE FROM document_shares WHERE created_by = $1")
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
  // C4: a tombstone, not a DELETE. What this account authored in workspaces
  // owned by OTHERS (pages, uploads, stream updates — `ON DELETE RESTRICT`)
  // made a hard delete fail with a 409 nobody could act on: anyone who had
  // ever collaborated could not leave. That work belongs to the workspace it
  // was done in, so the row stays as an anonymous author; everything that
  // identifies or authenticates the person goes. `email` gets a unique
  // `.invalid` placeholder so the real address can register again.
  //
  // Comments are the exception, by 0014's explicit contract ("a deleted
  // account takes its comments with it"): they used to go by cascade, and a
  // row that is no longer deleted cascades nothing, so they go here.
  for statement in [
    "DELETE FROM comments WHERE author_id = $1",
    "DELETE FROM comment_threads WHERE created_by = $1",
    "DELETE FROM workspace_members WHERE user_id = $1",
    "DELETE FROM api_tokens WHERE user_id = $1",
    "DELETE FROM mcp_oauth_tokens WHERE user_id = $1",
    "DELETE FROM mcp_oauth_codes WHERE user_id = $1",
    "DELETE FROM mcp_pending_uploads WHERE user_id = $1",
    "DELETE FROM mcp_download_tokens WHERE user_id = $1",
    "DELETE FROM user_totp WHERE user_id = $1",
    "DELETE FROM refresh_tokens WHERE user_id = $1",
    "DELETE FROM password_reset_tokens WHERE user_id = $1",
    "DELETE FROM email_verification_tokens WHERE user_id = $1",
    "DELETE FROM import_jobs WHERE user_id = $1",
    "DELETE FROM user_settings WHERE user_id = $1",
  ] {
    sqlx::query(statement)
      .bind(user_id)
      .execute(&mut *tx)
      .await?;
  }
  sqlx::query(
    "UPDATE users SET
       email = 'deleted+' || id::text || '@deleted.invalid',
       display_name = '',
       password_hash = '',
       avatar_key = NULL,
       email_verified_at = NULL,
       is_admin = false,
       deleted_at = now(),
       updated_at = now()
     WHERE id = $1",
  )
  .bind(user_id)
  .execute(&mut *tx)
  .await?;
  tx.commit().await?;
  Ok(keys)
}

/// [family_id] threads a rotation back to the sign-in it came from, so reuse
/// detection can burn the whole chain at once.
async fn auth_response_in_family(
  state: &AppState,
  user: UserRow,
  family_id: Uuid,
  device_label: Option<&str>,
  user_agent: Option<&str>,
) -> ApiResult<AuthResponse> {
  let now = Utc::now();
  let expires_at = now + Duration::seconds(state.config.access_token_ttl_seconds);
  let claims = Claims {
    sub: user.id.to_string(),
    exp: expires_at.timestamp() as usize,
    iat: Some(now.timestamp() as usize),
  };
  let access_token = encode(
    &Header::default(),
    &claims,
    &EncodingKey::from_secret(state.config.jwt_secret.as_bytes()),
  )
  .map_err(|error| ApiError::Internal(error.to_string()))?;

  let refresh_token = mint_refresh_token_with_device(
    &state.db,
    state.config.refresh_token_ttl_seconds,
    user.id,
    family_id,
    device_label,
    user_agent,
  )
  .await?;

  Ok(AuthResponse {
    access_token,
    token_type: "Bearer".to_string(),
    expires_at,
    refresh_token,
    user: UserResponse::from(user),
  })
}

/// Mint one prefixed secret: the prefix makes a leaked string recognisable in
/// a log (`mica_rt_` refresh token, `mica_pat_` PAT, `mica_ev_` verification,
/// `mica_pr_` reset), followed by 244 bits of randomness from two v4 UUIDs —
/// no extra crate, plenty for a token. All four sites minted by the same two
/// `format!` lines; this is them, recited once.
pub(crate) fn mint_secret(prefix: &str) -> String {
  let secret = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
  format!("{prefix}{secret}")
}

pub const REFRESH_PREFIX: &str = "mica_rt_";

/// Mint + store one refresh token, returning the plaintext (the only time it
/// exists outside the client). Takes the pool rather than [AppState] so the
/// rotation can be tested against a real database without an HTTP stack — the
/// interesting logic here IS the SQL, so a test that mocks it tests nothing.
#[cfg(test)]
pub async fn mint_refresh_token(
  db: &sqlx::PgPool,
  ttl_seconds: i64,
  user_id: Uuid,
  family_id: Uuid,
) -> ApiResult<String> {
  mint_refresh_token_with_device(db, ttl_seconds, user_id, family_id, None, None).await
}

async fn mint_refresh_token_with_device(
  db: &sqlx::PgPool,
  ttl_seconds: i64,
  user_id: Uuid,
  family_id: Uuid,
  device_label: Option<&str>,
  user_agent: Option<&str>,
) -> ApiResult<String> {
  let token = mint_secret(REFRESH_PREFIX);
  let expires_at = Utc::now() + Duration::seconds(ttl_seconds);

  let inserted = sqlx::query(
    r#"
      INSERT INTO refresh_tokens (user_id, token_hash, family_id, expires_at, device_label, user_agent, last_used_at)
      SELECT $1, $2, $3, $4, $5, $6, now()
      WHERE NOT EXISTS (
        SELECT 1 FROM refresh_tokens
        WHERE family_id = $3 AND revoked_at IS NOT NULL
      )
    "#,
  )
  .bind(user_id)
  .bind(sha256_hex(&token))
  .bind(family_id)
  .bind(expires_at)
  .bind(device_label)
  .bind(user_agent)
  .execute(db)
  .await?;

  if inserted.rows_affected() == 0 {
    return Err(ApiError::Unauthorized);
  }

  Ok(token)
}

/// [mint_refresh_token], run inside the caller's transaction — the login path
/// issues through this so the INSERT shares the user-row-lock boundary with
/// rotation (#123).
async fn mint_refresh_token_in_tx(
  tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
  ttl_seconds: i64,
  user_id: Uuid,
  family_id: Uuid,
  device_label: Option<&str>,
  user_agent: Option<&str>,
) -> ApiResult<String> {
  let token = mint_secret(REFRESH_PREFIX);
  let expires_at = Utc::now() + Duration::seconds(ttl_seconds);
  let inserted = sqlx::query(
    r#"
      INSERT INTO refresh_tokens (user_id, token_hash, family_id, expires_at, device_label, user_agent, last_used_at)
      SELECT $1, $2, $3, $4, $5, $6, now()
      WHERE NOT EXISTS (
        SELECT 1 FROM refresh_tokens
        WHERE family_id = $3 AND revoked_at IS NOT NULL
      )
    "#,
  )
  .bind(user_id)
  .bind(sha256_hex(&token))
  .bind(family_id)
  .bind(expires_at)
  .bind(device_label)
  .bind(user_agent)
  .execute(&mut **tx)
  .await?;
  if inserted.rows_affected() == 0 {
    return Err(ApiError::Unauthorized);
  }
  Ok(token)
}

/// Spend a refresh token, returning the `(user_id, family_id)` the next pair
/// should be minted under. Every rejection is [ApiError::Unauthorized] — the
/// caller has no business learning *why* a token it presented is unacceptable.
pub async fn rotate_refresh_token(
  db: &sqlx::PgPool,
  refresh_token: &str,
) -> ApiResult<(Uuid, Uuid)> {
  let token_hash = sha256_hex(refresh_token);

  let row = sqlx::query_as::<_, RefreshTokenRow>(
    r#"
      SELECT user_id, family_id, expires_at, revoked_at
      FROM refresh_tokens
      WHERE token_hash = $1
    "#,
  )
  .bind(&token_hash)
  .fetch_optional(db)
  .await?
  .ok_or(ApiError::Unauthorized)?;

  // A fast, friendly rejection only. The UPDATE below is the authority for BOTH
  // conditions — this snapshot is already stale by the time we act on it.
  if row.revoked_at.is_some() || row.expires_at <= Utc::now() {
    return Err(ApiError::Unauthorized);
  }

  // Spend it. Every condition that decides "may this token be spent" lives in
  // the WHERE, so the decision is the UPDATE itself: of two simultaneous
  // refreshes exactly one updates a row, and a family revoked concurrently (a
  // replay landing between the SELECT and here) takes effect immediately rather
  // than one rotation too late. Postgres decides — not a check-then-act we
  // could lose. `revoked_at` was such a check-then-act until it moved here.
  let spent = sqlx::query(
    r#"
      UPDATE refresh_tokens
      SET used_at = now()
      WHERE token_hash = $1 AND used_at IS NULL AND revoked_at IS NULL
    "#,
  )
  .bind(&token_hash)
  .execute(db)
  .await?;

  if spent.rows_affected() == 0 {
    // Already spent. Either a client raced itself or the token leaked and
    // someone else is spending it — indistinguishable from here, so assume the
    // worse one and burn the family. The user signs in again; an attacker
    // holding a stolen token gets nothing.
    revoke_family(db, row.family_id).await?;
    return Err(ApiError::Unauthorized);
  }

  Ok((row.user_id, row.family_id))
}

/// `POST /api/auth/refresh` — trade a refresh token for a fresh access token,
/// rotating the refresh token itself.
pub async fn refresh(
  State(state): State<AppState>,
  headers: HeaderMap,
  Json(payload): Json<RefreshRequest>,
) -> ApiResult<(HeaderMap, Json<AuthResponse>)> {
  // Body first, then cookie. The body is the explicit ask; falling back the
  // other way would let a stale cookie quietly outrank a token the caller
  // deliberately handed us.
  let presented = payload
    .refresh_token
    .filter(|token| !token.is_empty())
    .or_else(|| cookie_value(&headers, REFRESH_COOKIE))
    .ok_or(ApiError::Unauthorized)?;
  let (user_id, family_id) = rotate_refresh_token(&state.db, &presented).await?;

  let user = sqlx::query_as::<_, UserRow>(
    r#"
      SELECT id, email, display_name, password_hash, created_at, avatar_key, email_verified_at
      FROM users
      WHERE id = $1 AND deleted_at IS NULL
    "#,
  )
  .bind(user_id)
  .fetch_optional(&state.db)
  .await?
  .ok_or(ApiError::Unauthorized)?;

  let (device_label, user_agent) = super::sessions::extract_device_info(&headers);
  let response = auth_response_in_family(
    &state,
    user,
    family_id,
    Some(&device_label),
    Some(&user_agent),
  )
  .await?;
  Ok((auth_cookie_headers(&state, &response), Json(response)))
}

/// `POST /api/auth/logout` — end this sign-in server-side.
///
/// Public, and takes only the refresh token: signing out must work even when
/// the access token has already expired, and the token itself is the proof that
/// the caller owns the session it is ending. Presenting someone else's would
/// require already having stolen it — at which point they can end their own
/// session, which is the worst they can do here.
///
/// Best-effort by design: an unknown/expired token is a 204, not a 404. The
/// client is signing out either way and a failure would only strand it in a
/// state it cannot leave.
pub async fn logout(
  State(state): State<AppState>,
  headers: HeaderMap,
  Json(payload): Json<RefreshRequest>,
) -> ApiResult<(HeaderMap, StatusCode)> {
  // Signing out has to clear the cookies even when the token is already gone or
  // unknown — otherwise a stale `mica_session` keeps authenticating the next
  // page load, and "sign out" would be a lie in exactly the case that matters.
  let presented = payload
    .refresh_token
    .filter(|token| !token.is_empty())
    .or_else(|| cookie_value(&headers, REFRESH_COOKIE))
    .unwrap_or_default();
  let family: Option<Uuid> =
    sqlx::query_scalar("SELECT family_id FROM refresh_tokens WHERE token_hash = $1")
      .bind(sha256_hex(&presented))
      .fetch_optional(&state.db)
      .await?;

  // The whole family, not just this token: rotation means the sign-in is a
  // chain, and leaving its other links alive would sign nothing out.
  if let Some(family) = family {
    revoke_family(&state.db, family).await?;
  }

  Ok((cleared_cookie_headers(), StatusCode::NO_CONTENT))
}

pub(super) async fn revoke_user_sessions_in_tx(
  tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
  user_id: Uuid,
) -> ApiResult<()> {
  sqlx::query(
    r#"
      UPDATE refresh_tokens
      SET revoked_at = now()
      WHERE user_id = $1 AND revoked_at IS NULL
    "#,
  )
  .bind(user_id)
  .execute(&mut **tx)
  .await?;
  sqlx::query("DELETE FROM api_tokens WHERE user_id = $1")
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
  sqlx::query(
    "UPDATE mcp_oauth_tokens SET revoked_at = now() WHERE user_id = $1 AND revoked_at IS NULL",
  )
  .bind(user_id)
  .execute(&mut **tx)
  .await?;
  sqlx::query("DELETE FROM mcp_oauth_codes WHERE user_id = $1")
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
  Ok(())
}

/// Burn every token of one sign-in. Used on reuse detection: the chain is
/// compromised, so nothing in it is trusted again.
pub async fn revoke_family(db: &sqlx::PgPool, family_id: Uuid) -> ApiResult<()> {
  sqlx::query(
    r#"
      UPDATE refresh_tokens
      SET revoked_at = now()
      WHERE family_id = $1 AND revoked_at IS NULL
    "#,
  )
  .bind(family_id)
  .execute(db)
  .await?;
  Ok(())
}

pub(crate) const PAT_PREFIX: &str = "mica_pat_";
pub(crate) const OAT_PREFIX: &str = "mica_oat_";
pub(crate) const ORT_PREFIX: &str = "mica_ort_";

/// API token permission scopes. `write` implies `read`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
  Read,
  Write,
}

impl Scope {
  pub(crate) fn as_str(self) -> &'static str {
    match self {
      Scope::Read => "read",
      Scope::Write => "write",
    }
  }

  pub(crate) fn parse(s: &str) -> Option<Scope> {
    match s {
      "read" => Some(Scope::Read),
      "write" => Some(Scope::Write),
      _ => None,
    }
  }
}

/// A resolved caller: their user id, granted scopes, optional workspace
/// allowlist (set on workspace-scoped PATs or OAuth grants; `None` = unrestricted),
/// and optional issuing PAT / OAuth grant IDs for live-revocation checks.
#[derive(Debug, Clone)]
pub(crate) struct Auth {
  pub user_id: Uuid,
  pub scopes: Vec<Scope>,
  pub workspace_ids: Option<Vec<Uuid>>,
  pub token_id: Option<Uuid>,
  pub oauth_token_id: Option<Uuid>,
}

impl Auth {
  pub(crate) fn grants(&self, need: Scope) -> bool {
    match need {
      Scope::Read => self.scopes.contains(&Scope::Read) || self.scopes.contains(&Scope::Write),
      Scope::Write => self.scopes.contains(&Scope::Write),
    }
  }

  /// Whether this credential may access `workspace_id`. Unrestricted tokens
  /// (`workspace_ids == None`) return `true` and fall through to normal
  /// workspace membership checks.
  pub(crate) fn allows_workspace(&self, workspace_id: Uuid) -> bool {
    self
      .workspace_ids
      .as_ref()
      .is_none_or(|allowed| allowed.contains(&workspace_id))
  }
}

#[derive(FromRow)]
struct PatRow {
  id: Uuid,
  user_id: Uuid,
  scopes: Vec<String>,
  workspace_ids: Option<Vec<Uuid>>,
  expires_at: Option<DateTime<Utc>>,
}

#[derive(FromRow)]
struct OAuthTokenRow {
  id: Uuid,
  user_id: Uuid,
  scopes: Vec<String>,
  workspace_ids: Option<Vec<Uuid>>,
  access_expires_at: DateTime<Utc>,
}

pub(crate) fn sha256_hex(input: &str) -> String {
  let digest = Sha256::digest(input.as_bytes());
  let mut out = String::with_capacity(digest.len() * 2);
  for byte in digest {
    out.push_str(&format!("{byte:02x}"));
  }
  out
}

/// Constant-time byte slice equality for MAC/CSRF/PKCE/TOTP/cookie comparisons.
pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
  a.len() == b.len()
    && a
      .iter()
      .zip(b.iter())
      .fold(0u8, |acc, (x, y)| acc | (x ^ y))
      == 0
}

/// Require a browser/app session JWT (via `Authorization: Bearer` or session
/// cookie), refusing PAT (`mica_pat_…`) and OAuth (`mica_oat_…`) tokens with
/// `403 Forbidden`. Returns `(user_id, iat)`.
pub(crate) fn session_jwt_and_iat(
  state: &AppState,
  headers: &HeaderMap,
) -> ApiResult<(Uuid, Option<u64>)> {
  let token = bearer_token(headers)
    .or_else(|| cookie_value(headers, SESSION_COOKIE))
    .ok_or(ApiError::Unauthorized)?;
  if token.starts_with(PAT_PREFIX) || token.starts_with(OAT_PREFIX) {
    return Err(ApiError::Forbidden);
  }
  user_and_iat_from_token(state, &token)
}

/// Require a browser/app session JWT (refusing PAT/OAuth tokens with `403
/// Forbidden`) and return its `user_id`.
pub(crate) fn session_jwt_user_id(state: &AppState, headers: &HeaderMap) -> ApiResult<Uuid> {
  session_jwt_and_iat(state, headers).map(|(uid, _)| uid)
}

/// Resolve a bearer token — a PAT (`mica_pat_…`), an MCP OAuth access token
/// (`mica_oat_…`), or a JWT access token (full scope) — into the caller's id,
/// scopes, and optional workspace allowlist.
pub(crate) async fn resolve_token(state: &AppState, token: &str) -> ApiResult<Auth> {
  if token.starts_with(PAT_PREFIX) {
    return resolve_pat(&state.db, token).await;
  }
  if token.starts_with(OAT_PREFIX) {
    return resolve_oauth_token(&state.db, token).await;
  }
  let user_id = user_id_from_token(state, token)?;
  Ok(Auth {
    user_id,
    scopes: vec![Scope::Read, Scope::Write],
    workspace_ids: None,
    token_id: None,
    oauth_token_id: None,
  })
}

/// Resolve a PAT against the tokens table AND a live `users` row (#29): a
/// tombstoned account's tokens die with it. Ordinarily that is redundant —
/// `delete_account` deletes the rows outright — but a tombstone can also come
/// from an admin operation, and the join keeps "deleted means done" true at
/// the edge that matters rather than relying on every writer remembering.
///
/// Takes the pool, not `AppState`, for the same reason `ensure_user_exists`
/// does: the rule stays testable against a real database alone.
pub(crate) async fn resolve_pat(db: &sqlx::PgPool, token: &str) -> ApiResult<Auth> {
  let hash = sha256_hex(token);
  let row = sqlx::query_as::<_, PatRow>(
    "SELECT t.id, t.user_id, t.scopes, t.workspace_ids, t.expires_at \
     FROM api_tokens t \
     JOIN users u ON u.id = t.user_id AND u.deleted_at IS NULL \
     WHERE t.token_hash = $1",
  )
  .bind(&hash)
  .fetch_optional(db)
  .await?
  .ok_or(ApiError::Unauthorized)?;

  if let Some(expires_at) = row.expires_at
    && expires_at <= Utc::now()
  {
    return Err(ApiError::Unauthorized);
  }

  // Best-effort last-used bookkeeping; a failure here must not block the request.
  // At most once a minute: every PAT request resolves the token twice (scope
  // guard + handler), and an unconditional UPDATE was two row writes per MCP
  // call for a "last used" that is shown to the minute anyway.
  let _ = sqlx::query(
    "UPDATE api_tokens SET last_used_at = now() \
     WHERE token_hash = $1 \
       AND (last_used_at IS NULL OR last_used_at < now() - interval '1 minute')",
  )
  .bind(&hash)
  .execute(db)
  .await;

  let scopes = row.scopes.iter().filter_map(|s| Scope::parse(s)).collect();
  Ok(Auth {
    user_id: row.user_id,
    scopes,
    workspace_ids: row.workspace_ids,
    token_id: Some(row.id),
    oauth_token_id: None,
  })
}

/// Resolve an MCP OAuth 2.1 access token (`mica_oat_…`) against `mcp_oauth_tokens`
/// joined with a live `users` row.
pub(crate) async fn resolve_oauth_token(db: &sqlx::PgPool, token: &str) -> ApiResult<Auth> {
  let hash = sha256_hex(token);
  let row = sqlx::query_as::<_, OAuthTokenRow>(
    "SELECT t.id, t.user_id, t.scopes, t.workspace_ids, t.access_expires_at \
     FROM mcp_oauth_tokens t \
     JOIN users u ON u.id = t.user_id AND u.deleted_at IS NULL \
     WHERE t.access_token_hash = $1 AND t.revoked_at IS NULL",
  )
  .bind(&hash)
  .fetch_optional(db)
  .await?
  .ok_or(ApiError::Unauthorized)?;

  if row.access_expires_at <= Utc::now() {
    return Err(ApiError::Unauthorized);
  }

  let _ = sqlx::query(
    "UPDATE mcp_oauth_tokens SET last_used_at = now() \
     WHERE id = $1 \
       AND (last_used_at IS NULL OR last_used_at < now() - interval '1 minute')",
  )
  .bind(row.id)
  .execute(db)
  .await;

  let scopes = row.scopes.iter().filter_map(|s| Scope::parse(s)).collect();
  Ok(Auth {
    user_id: row.user_id,
    scopes,
    workspace_ids: row.workspace_ids,
    token_id: None,
    oauth_token_id: Some(row.id),
  })
}

// The credential `scope_guard` already resolved for THIS request: the token
// it saw and the full resolved `Auth` (user id, scopes, workspace allowlist).
//
// Every authenticated handler resolves its caller again through
// `user_id_from_headers` / `auth_from_headers` — for a JWT that is CPU only,
// but for a PAT (the MCP / CLI path) it was a second SELECT on every call. A
// task-local, not a header: nothing a client sends can populate it, and it
// lives exactly as long as the request's handler future.
tokio::task_local! {
  static RESOLVED: (String, Auth);
}

pub(crate) async fn auth_from_headers(state: &AppState, headers: &HeaderMap) -> ApiResult<Auth> {
  let token = bearer_token(headers)
    .or_else(|| cookie_value(headers, SESSION_COOKIE))
    .ok_or(ApiError::Unauthorized)?;
  if let Ok(Some(auth)) = RESOLVED.try_with(|(seen, auth)| (*seen == token).then(|| auth.clone())) {
    return Ok(auth);
  }
  resolve_token(state, &token).await
}

/// Same two sources as [`scope_guard`], and it has to stay that way.
///
/// A handful of handlers read the token themselves instead of leaning on the
/// middleware. When the cookie was added to the middleware alone, THOSE went on
/// rejecting it — half the API accepting a credential and half refusing it is
/// worse than none of it accepting: it fails per-endpoint, which reads as a
/// flaky server rather than a missing case. (Caught by the live smoke; no unit
/// test was ever going to notice a handler it did not know existed.)
pub(crate) async fn user_id_from_headers(state: &AppState, headers: &HeaderMap) -> ApiResult<Uuid> {
  Ok(auth_from_headers(state, headers).await?.user_id)
}

/// The caller's id, but only if that account still EXISTS.
///
/// The access token is a stateless JWT: once minted, nothing can revoke it. So a
/// deleted account's token keeps verifying until it expires on its own, and
/// `delete_account` cannot reach it — the cascade takes the `users` row, the
/// `refresh_tokens` and the `api_tokens`, and the JWT in the caller's hand is
/// none of those. The window is the token's lifetime, ~1 hour by default.
///
/// Deleting the account is the one action whose WHOLE POINT is that the account
/// stops being able to do things, so a path that spends real money on the
/// operator's behalf must not honour a token for a user who is gone. The paths
/// that spend are the AI endpoints, and that is where this is used.
///
/// Deliberately a separate function rather than a change to
/// [`user_id_from_headers`]: that one runs on nearly every request, and paying a
/// `users` lookup on all of them to close a window that only matters where money
/// is spent is not a trade worth making silently. The alternative — revocable
/// tokens — is a real design (a token-version column checked per request) and out
/// of proportion to this: the cost here is one indexed primary-key lookup on the
/// handful of AI calls.
pub(crate) async fn existing_user_id_from_headers(
  state: &AppState,
  headers: &HeaderMap,
) -> ApiResult<Uuid> {
  let user_id = user_id_from_headers(state, headers).await?;
  ensure_user_exists(&state.db, user_id).await?;
  Ok(user_id)
}

/// `Err(Unauthorized)` when the account behind [user_id] is gone.
///
/// Takes the pool rather than the `AppState` so the rule is testable against a
/// real database without building a whole app (config, hub, object store,
/// mailer) — the same reason `delete_user_and_owned` is split out of
/// `delete_account`.
///
/// 401, not 404/403: a token for a user who no longer exists is not "a valid
/// caller doing something forbidden", it is a credential that has ceased to
/// identify anyone. Clients already treat 401 as "session over, re-authenticate",
/// which is exactly the right instruction here.
pub(crate) async fn ensure_user_exists(db: &sqlx::PgPool, user_id: Uuid) -> ApiResult<()> {
  let exists = sqlx::query_scalar::<_, bool>(
    "SELECT EXISTS (SELECT 1 FROM users WHERE id = $1 AND deleted_at IS NULL)",
  )
  .bind(user_id)
  .fetch_one(db)
  .await?;
  if exists {
    Ok(())
  } else {
    Err(ApiError::Unauthorized)
  }
}
/// `SELECT … FOR UPDATE` the caller's live user row, the shared serialization
/// boundary every credential mutation runs inside (#123). Rotation (password
/// change/reset) updates this row; the credential issuers (PAT mint, login
/// refresh insertion) lock it before inserting. So an issuer that commits while
/// a rotation is pending either finishes first (and the rotation's revoke, which
/// runs in the same transaction, catches its row) or starts after and re-reads
/// the new `credential_epoch` / password hash, refusing the stale credential.
async fn lock_user_row(
  tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
  user_id: Uuid,
) -> ApiResult<UserRow> {
  sqlx::query_as::<_, UserRow>(
    r#"
      SELECT id, email, display_name, password_hash, created_at, avatar_key, email_verified_at
      FROM users
      WHERE id = $1 AND deleted_at IS NULL
      FOR UPDATE
    "#,
  )
  .bind(user_id)
  .fetch_optional(&mut **tx)
  .await?
  .ok_or(ApiError::Unauthorized)
}

/// The epoch rule every PAT-mint check shares: the JWT must be no older than
/// the account's `credential_epoch` (a missing `iat` reads as 0, exactly as
/// untrusted as pre-#29 tokens are).
fn pat_mint_allowed_for_epoch(iat: Option<u64>, epoch: i64) -> bool {
  iat.unwrap_or(0) as i64 >= epoch
}

/// The PAT-mint gate, under the user-row lock: lock the row, read the epoch
/// that cannot now change, and refuse a JWT older than it. Returns the locked
/// `user_id` so the caller's INSERT binds the SAME locked identity.
pub(crate) async fn ensure_pat_mint_allowed_in_tx(
  tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
  user_id: Uuid,
  iat: Option<u64>,
) -> ApiResult<Uuid> {
  let locked = lock_user_row(tx, user_id).await?;
  let epoch = sqlx::query_scalar::<_, i64>(
    "SELECT credential_epoch FROM users WHERE id = $1 AND deleted_at IS NULL",
  )
  .bind(user_id)
  .fetch_one(&mut **tx)
  .await?;
  if pat_mint_allowed_for_epoch(iat, epoch) {
    Ok(locked.id)
  } else {
    Err(ApiError::Unauthorized)
  }
}

/// The signed-in user's id, but only when that user administers this instance.
///
/// Instance-wide settings — today the AI provider config — carry the OPERATOR's
/// credentials and are shared by everyone on the deployment, so "is signed in"
/// is the wrong bar for changing them: on an open-registration instance any
/// account could repoint the model or spend the operator's credit. `is_admin`
/// is set on the account that stood the instance up (migration 0021).
///
/// 403 rather than 404: the endpoint exists and the caller is authenticated —
/// hiding that would just send an admin hunting for a routing problem.
pub(crate) async fn admin_id_from_headers(
  state: &AppState,
  headers: &HeaderMap,
) -> ApiResult<Uuid> {
  let user_id = user_id_from_headers(state, headers).await?;
  let is_admin = sqlx::query_scalar::<_, bool>("SELECT is_admin FROM users WHERE id = $1")
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?
    .unwrap_or(false);
  if is_admin {
    Ok(user_id)
  } else {
    Err(ApiError::Forbidden)
  }
}

/// Decode a bare JWT access token into a user id. Used by the WebSocket handler,
/// which receives the token via query string rather than an Authorization header.
/// The access token, as a cookie the browser keeps out of JavaScript's reach.
///
/// Web had nowhere safe to put a token: `localStorage` is readable by any
/// same-origin script, so one stored XSS on a shared page was an account
/// takeover, and the WebSocket had to carry the token in its URL because the
/// browser `WebSocket` API cannot set headers.
///
/// A cookie answers both at once, which is why it beats the ticket-plus-memory
/// design it replaced: `HttpOnly` puts it beyond script, and the browser attaches
/// it to the WS handshake by itself — the handshake is an ordinary HTTP request,
/// a fact easy to miss behind "browsers can't authenticate WebSockets". (Same
/// shape AFFiNE uses, under the same constraint.)
pub(crate) const SESSION_COOKIE: &str = "mica_session";

/// The refresh token, so a page reload can recover a session without ever
/// handing the durable credential to script.
pub(crate) const REFRESH_COOKIE: &str = "mica_refresh";

/// What the cookies buy, and what they cost.
///
/// **Cost:** cookies are attached by the browser, so cookie auth is CSRF-able
/// where header auth is not. `SameSite=Strict` is the answer here — a cross-site
/// request simply does not carry it — and it is enough on its own for this
/// shape: the tokens are only ever *read* from the cookie, never combined with
/// ambient state, and a double-submit token on top would mean touching every
/// write endpoint for a second layer over a defence browsers already enforce.
/// If mica ever serves its API from a different origin than its app, this
/// reasoning has to be redone, not extended.
///
/// **Not `Secure` in development**, or the cookie never arrives over plain
/// `http://127.0.0.1` and web dev silently cannot sign in.
fn session_cookie(name: &str, value: &str, max_age: i64, secure: bool) -> String {
  let secure = if secure { "; Secure" } else { "" };
  format!("{name}={value}; Max-Age={max_age}; Path=/; HttpOnly; SameSite=Strict{secure}")
}

/// Expire a cookie now. `Max-Age=0` with an empty value is the only reliable
/// delete — a browser matches on name+path, so the path must match the one it
/// was set with or the old cookie simply survives the sign-out.
fn cleared_cookie(name: &str) -> String {
  format!("{name}=; Max-Age=0; Path=/; HttpOnly; SameSite=Strict")
}

/// Read one cookie out of the `Cookie` header.
///
/// Hand-parsed rather than pulling a cookie crate: the header is
/// `a=1; b=2`, values here are our own base64/JWT alphabets, and the parse is
/// three lines. A crate would also tempt the rest of the codebase into cookie
/// state we do not want.
pub(crate) fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
  headers
    .get(axum::http::header::COOKIE)?
    .to_str()
    .ok()?
    .split(';')
    .filter_map(|pair| pair.trim().split_once('='))
    .find(|(key, _)| *key == name)
    .map(|(_, value)| value.trim().to_string())
    .filter(|value| !value.is_empty())
}

/// `Authorization: Bearer …`, the credential desktop uses and the one that wins
/// wherever both are present — an explicit header is a deliberate act, a cookie
/// is ambient.
pub(crate) fn bearer_token(headers: &HeaderMap) -> Option<String> {
  headers
    .get(AUTHORIZATION)?
    .to_str()
    .ok()?
    .strip_prefix("Bearer ")
    .map(str::to_string)
    .filter(|token| !token.is_empty())
}

/// The token for a WebSocket handshake, from three sources in descending order
/// of how deliberate they are — the one function both WS routes (`ws.rs`, the
/// document and tree sockets; `ai_ws.rs`, the AI stream) call, after each used
/// to carry its own copy of this sequence.
///
/// 1. `Authorization: Bearer` — desktop. An explicit header is an explicit act.
/// 2. The session **cookie** — web. The WS handshake is an ordinary HTTP
///    request, so the browser attaches it by itself. This is what lets the web
///    client stop putting a JWT in the URL: "browsers cannot authenticate a
///    WebSocket" is only true of custom headers, and taking it as true of
///    cookies too is what kept the token in the query string for so long.
/// 3. `?token=` — the compatibility tail (`query_token`). Still read so an
///    older web build (and any non-browser client) keeps working; it is no
///    longer written by ours.
pub(crate) fn token_from_request(headers: &HeaderMap, query_token: Option<&str>) -> Option<String> {
  if let Some(token) = bearer_token(headers) {
    return Some(token);
  }

  if let Some(token) = cookie_value(headers, SESSION_COOKIE) {
    return Some(token);
  }

  query_token
    .map(str::trim)
    .filter(|token| !token.is_empty())
    .map(str::to_string)
}

/// The `Set-Cookie` pair for a freshly minted session.
fn auth_cookie_headers(state: &AppState, response: &AuthResponse) -> HeaderMap {
  let secure = state.config.environment == Environment::Production;
  let mut headers = HeaderMap::new();
  for raw in [
    session_cookie(
      SESSION_COOKIE,
      &response.access_token,
      state.config.access_token_ttl_seconds,
      secure,
    ),
    session_cookie(
      REFRESH_COOKIE,
      &response.refresh_token,
      state.config.refresh_token_ttl_seconds,
      secure,
    ),
  ] {
    if let Ok(value) = HeaderValue::from_str(&raw) {
      headers.append(SET_COOKIE, value);
    }
  }
  headers
}

fn cleared_cookie_headers() -> HeaderMap {
  let mut headers = HeaderMap::new();
  for name in [SESSION_COOKIE, REFRESH_COOKIE] {
    if let Ok(value) = HeaderValue::from_str(&cleared_cookie(name)) {
      headers.append(SET_COOKIE, value);
    }
  }
  headers
}

pub(crate) fn user_id_from_token(state: &AppState, token: &str) -> ApiResult<Uuid> {
  session_from_token(state, token).map(|(user_id, _)| user_id)
}

/// The user AND the moment this token stops being valid (`exp`, unix seconds).
///
/// Every HTTP request re-checks `exp` because every request re-reads the token.
/// A WebSocket does not: it authenticates once at the upgrade and then lives for
/// as long as it stays connected, so a socket opened one second before expiry
/// stayed authorised for hours. Handing the deadline out here lets the socket
/// enforce it — see `ws.rs`, which closes with 4401 when it passes.
pub(crate) fn session_from_token(state: &AppState, token: &str) -> ApiResult<(Uuid, u64)> {
  let claims = claims_from_token(state, token)?;
  let user_id = Uuid::parse_str(&claims.sub).map_err(|_| ApiError::Unauthorized)?;
  Ok((user_id, claims.exp as u64))
}

/// The user AND the issued-at of a signed access token. `session_from_token`
/// answers "who and until when"; the PAT-mint route (#29) also needs "issued
/// at" to weigh the token against the account's credential epoch.
pub(crate) fn user_and_iat_from_token(
  state: &AppState,
  token: &str,
) -> ApiResult<(Uuid, Option<u64>)> {
  let claims = claims_from_token(state, token)?;
  let user_id = Uuid::parse_str(&claims.sub).map_err(|_| ApiError::Unauthorized)?;
  Ok((user_id, claims.iat.map(|iat| iat as u64)))
}

fn claims_from_token(state: &AppState, token: &str) -> ApiResult<Claims> {
  let token = decode::<Claims>(
    token,
    &DecodingKey::from_secret(state.config.jwt_secret.as_bytes()),
    &Validation::default(),
  )
  .map_err(|_| ApiError::Unauthorized)?;
  Ok(token.claims)
}

/// Axum middleware: authenticate every request on the routes it is layered
/// over and enforce the scope its HTTP method needs (safe methods → `read`,
/// mutating → `write`). The public half of `/api` is mounted WITHOUT this
/// guard (`routes::layered_api`) — there is no path table here to keep in
/// sync with the router. JWT (password) sessions carry full scope; PATs are
/// checked against their grant.
pub async fn scope_guard(
  State(state): State<AppState>,
  request: Request,
  next: Next,
) -> Result<Response, ApiError> {
  let bearer = bearer_token(request.headers());
  let from_cookie = bearer.is_none();
  let token = bearer
    .or_else(|| cookie_value(request.headers(), SESSION_COOKIE))
    .ok_or(ApiError::Unauthorized)?;
  // A cookie is attached by the BROWSER, so a state-changing request riding on
  // one must come from the app's own origin. SameSite=Strict alone let a
  // same-site page (an uploaded HTML file on the storage origin) send them.
  // Bearer tokens are exempt: a hostile page cannot read one to send it.
  if from_cookie
    && !request.method().is_safe()
    && !crate::origin::origin_allowed(&state.config, request.headers())
  {
    return Err(ApiError::Forbidden);
  }
  let auth = resolve_token(&state, &token).await?;
  let need = if request.method().is_safe() {
    Scope::Read
  } else {
    Scope::Write
  };
  if !auth.grants(need) {
    return Err(ApiError::Forbidden);
  }
  if !workspace_scoped_request_allowed(&auth, request.method(), request.uri().path()) {
    return Err(ApiError::Forbidden);
  }
  Ok(RESOLVED.scope((token, auth), next.run(request)).await)
}

/// Central workspace-scope enforcement for workspace-restricted PATs.
///
/// Unrestricted credentials (`workspace_ids == None`) always pass here.
/// When a PAT is restricted to a set of workspace IDs:
/// - Any `/workspaces/{uuid}[/...]` route is allowed iff `{uuid}` is in the
///   allowlist.
/// - Safe identity / workspace-filtered discovery routes (`GET /auth/me`,
///   `GET /workspaces`, `GET /search`, `GET /paths/resolve`) are allowed and
///   each handler filters its output to `auth.workspace_ids`.
/// - Everything else (account mutations, creating/reordering/importing/dumping
///   all workspaces, AI admin config, E2EE identity, token management) is
///   refused with 403 Forbidden.
pub(crate) fn workspace_scoped_request_allowed(
  auth: &Auth,
  method: &axum::http::Method,
  path: &str,
) -> bool {
  let Some(allowed) = auth.workspace_ids.as_deref() else {
    return true;
  };
  let trimmed = path.strip_prefix("/api").unwrap_or(path);
  if let Some(rest) = trimmed.strip_prefix("/workspaces/") {
    let seg = rest.split('/').next().unwrap_or("");
    return seg
      .parse::<Uuid>()
      .is_ok_and(|ws_id| allowed.contains(&ws_id));
  }
  method.is_safe()
    && matches!(
      trimmed,
      "/auth/me" | "/workspaces" | "/search" | "/paths/resolve"
    )
}

// The unguarded routes (health probes and the mail-link endpoints whose
// caller can by definition not sign in yet) are mounted WITHOUT this guard in
// `routes::public_api_router`. That used to be an `is_public` path-suffix
// table here, kept in sync with the router by hand: the blob link and
// resend-verification were each silently misclassified that way, and a
// `{param}` value spelling one of the suffixes (e.g.
// `DELETE /ai/providers/health`) bypassed the guard. The coverage those
// entries' tests carried now runs as real requests through the assembled
// routers — see `route_layer_tests` in routes/mod.rs.
pub(crate) fn normalize_email(email: &str) -> ApiResult<String> {
  let email = email.trim().to_ascii_lowercase();
  if email.is_empty() || !email.contains('@') {
    return Err(ApiError::BadRequest("valid email is required".to_string()));
  }

  Ok(email)
}

fn normalize_display_name(display_name: &str) -> ApiResult<String> {
  super::names::normalize_name(display_name, "display_name")
}

fn validate_password(password: &str, identifiers: &[&str]) -> ApiResult<()> {
  password_strength::check(password, identifiers)
    .map_err(|weak| ApiError::BadRequest(weak.message().to_string()))
}

/// Argon2 is deliberately expensive CPU work (tens of ms and ~19 MiB per op),
/// so it runs on `spawn_blocking` (#42): on a tokio worker it stalls every
/// other task that worker multiplexes — the WS loops, `/ready` — and a few
/// concurrent logins were visible as exactly that. How many may run at once is
/// separately bounded by the Argon2 semaphore (rate_limit.rs).
pub(crate) async fn hash_password(password: &str) -> ApiResult<String> {
  let password = password.to_string();
  tokio::task::spawn_blocking(move || {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
      .hash_password(password.as_bytes(), &salt)
      .map(|hash| hash.to_string())
      .map_err(|error| ApiError::Internal(error.to_string()))
  })
  .await
  .map_err(|error| ApiError::Internal(error.to_string()))?
}

/// Startup hook for `MICA_SEED_TEST_USER`: upsert the test account so E2E
/// runs always have known credentials — created if missing, password reset if
/// it already exists. Production never reaches here (AppConfig strips the
/// variable there).
pub async fn seed_test_user(db: &sqlx::PgPool, email: &str, password: &str) -> anyhow::Result<()> {
  let password_hash = hash_password(password)
    .await
    .map_err(|error| anyhow::anyhow!("hash failed: {error:?}"))?;
  // Seeded already-verified, and this is not optional: a seeded account has no
  // inbox anyone can check, so leaving `email_verified_at` NULL would make the
  // whole mechanism useless — the account would exist and be unable to sign in.
  // `coalesce` on the conflict path so re-seeding an existing account keeps its
  // original confirmation time rather than rewriting it on every boot.
  sqlx::query(
    r#"
      INSERT INTO users (email, display_name, password_hash, email_verified_at)
      VALUES ($1, $2, $3, now())
      ON CONFLICT (email) DO UPDATE SET
        password_hash = EXCLUDED.password_hash,
        email_verified_at = coalesce(users.email_verified_at, now())
    "#,
  )
  .bind(email)
  .bind("Test User")
  .bind(password_hash)
  .execute(db)
  .await?;
  Ok(())
}

/// A real Argon2 hash (same default parameters as every stored one) of a
/// random password nobody knows, computed once — for [login]'s unknown-email
/// path to verify against. An async cell because the one-time hash goes through
/// [`hash_password`]'s `spawn_blocking` like every other one.
async fn dummy_password_hash() -> &'static str {
  static HASH: tokio::sync::OnceCell<String> = tokio::sync::OnceCell::const_new();
  HASH
    .get_or_init(|| async {
      hash_password(&Uuid::new_v4().to_string())
        .await
        .expect("hashing a random password")
    })
    .await
}

pub(crate) async fn verify_password(password: &str, password_hash: &str) -> ApiResult<()> {
  let password = password.to_string();
  let password_hash = password_hash.to_string();
  tokio::task::spawn_blocking(move || {
    let parsed_hash =
      PasswordHash::new(&password_hash).map_err(|error| ApiError::Internal(error.to_string()))?;

    Argon2::default()
      .verify_password(password.as_bytes(), &parsed_hash)
      .map_err(|_| ApiError::Unauthorized)
  })
  .await
  .map_err(|error| ApiError::Internal(error.to_string()))?
}

/// Take the registration lock and attempt the insert, in one transaction.
///
/// `Ok(None)` means the guard refused — registration is closed and the instance
/// already has an account. `Ok(Some(_))` means the row landed (and, on an empty
/// instance, carries `is_admin`).
///
/// A free function rather than inline code in [`register`] so the concurrency
/// test exercises THIS statement and THIS lock. A test that retypes the SQL
/// passes identically with the lock removed, which would make it a test of the
/// copy rather than of the behaviour.
async fn insert_registered_user(
  tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
  email: &str,
  display_name: &str,
  password_hash: &str,
  registration_enabled: bool,
) -> ApiResult<Option<UserRow>> {
  // Transaction-scoped: released at commit/rollback, so there is no unlock to
  // forget on an error path. The key is constant because the race is between two
  // DIFFERENT addresses on an empty instance — a per-email key would not
  // serialize them.
  sqlx::query("SELECT pg_advisory_xact_lock($1)")
    .bind(REGISTRATION_LOCK_KEY)
    .execute(&mut **tx)
    .await?;

  sqlx::query_as::<_, UserRow>(
    r#"
      INSERT INTO users (email, display_name, password_hash, is_admin)
      SELECT $1, $2, $3, NOT EXISTS (SELECT 1 FROM users WHERE deleted_at IS NULL)
      WHERE $4 OR NOT EXISTS (SELECT 1 FROM users WHERE deleted_at IS NULL)
      RETURNING id, email, display_name, password_hash, created_at, avatar_key, email_verified_at
    "#,
  )
  .bind(email)
  .bind(display_name)
  .bind(password_hash)
  .bind(registration_enabled)
  .fetch_optional(&mut **tx)
  .await
  .map_err(map_insert_user_error)
}

fn map_insert_user_error(error: sqlx::Error) -> ApiError {
  if let sqlx::Error::Database(db_error) = &error
    && db_error.constraint() == Some("users_email_key")
  {
    return ApiError::Conflict("email is already registered".to_string());
  }

  ApiError::Database(error)
}

impl From<UserRow> for UserResponse {
  fn from(user: UserRow) -> Self {
    Self {
      id: user.id,
      email: user.email,
      display_name: user.display_name,
      created_at: user.created_at,
      avatar_version: user
        .avatar_key
        .as_deref()
        .map(crate::routes::avatar::avatar_version),
    }
  }
}

#[cfg(test)]
#[path = "auth_contract_gold_tests.rs"]
mod contract_gold_tests;

#[cfg(test)]
#[path = "auth_credential_rotation_tests.rs"]
mod credential_rotation_tests;

#[cfg(test)]
#[path = "auth_tests.rs"]
mod auth_tests;
