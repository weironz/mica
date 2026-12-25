//! Personal Access Token management: create / list / revoke.
//!
//! The plaintext token (`mica_pat_<hex>`) is returned ONCE on creation; only its
//! SHA-256 hash is stored. Auth + scope enforcement for these routes is handled
//! by the `scope_guard` middleware (create/revoke need `write`, list needs
//! `read`), so a read-only token can list its own tokens but not mint new ones.
//! Minting additionally requires a session JWT no older than the account's
//! credential epoch (#29) — see `create_token`.

use axum::{
  Json,
  extract::{Path, State},
  http::{HeaderMap, StatusCode},
};
use chrono::{DateTime, Duration, Utc};
pub use mica_api_types::{CreatedToken, TokenInfo, TokenListResponse};
use mica_app_core::AppState;
use mica_infra::{ApiError, ApiResult};
use serde::Deserialize;
use uuid::Uuid;

use crate::routes::auth::{
  OAT_PREFIX, PAT_PREFIX, SESSION_COOKIE, Scope, bearer_token, cookie_value,
  ensure_pat_mint_allowed_in_tx, mint_secret, sha256_hex, user_and_iat_from_token,
  user_id_from_headers,
};

/// Longest expiry a token may ask for (ten years); omit it for no expiry.
const MAX_TOKEN_DAYS: i64 = 3650;

#[derive(Debug, Deserialize)]
pub struct CreateTokenRequest {
  name: String,
  /// `read` and/or `write` (write implies read). Defaults to `["read"]`.
  #[serde(default)]
  scopes: Vec<String>,
  /// Optional workspace allowlist. Omit (or null) for unrestricted access to
  /// all workspaces the account belongs to; pass a non-empty list of workspace
  /// UUIDs to restrict this token to only those workspaces.
  #[serde(default)]
  workspace_ids: Option<Vec<Uuid>>,
  /// Days until expiry; omit for a token that never expires.
  expires_in_days: Option<i64>,
}

/// `POST /api/auth/tokens` — mint a new token (returns the secret once).
///
/// Minting is privileged beyond "has write scope" (#29):
///
/// * the credential must be a **session JWT**, never another PAT — otherwise a
///   short-lived write-scoped PAT converts itself into a permanent one, and a
///   read-only token's "I can list my tokens" stops being a boundary;
/// * the JWT must be no older than the account's credential epoch — a token
///   stolen before a password change (or left over from a deleted account)
///   would otherwise mint a PAT that outlives the rotation by years.
pub async fn create_token(
  State(state): State<AppState>,
  headers: HeaderMap,
  Json(req): Json<CreateTokenRequest>,
) -> ApiResult<Json<CreatedToken>> {
  let token = bearer_token(&headers)
    .or_else(|| cookie_value(&headers, SESSION_COOKIE))
    .ok_or(ApiError::Unauthorized)?;
  if token.starts_with(PAT_PREFIX) || token.starts_with(OAT_PREFIX) {
    // 403, not 401: the credential resolves fine — minting is simply not
    // something a PAT or OAuth token may do, and re-authenticating with the
    // same token changes nothing.
    return Err(ApiError::Forbidden);
  }
  let (user_id, iat) = user_and_iat_from_token(&state, &token)?;
  let name = super::names::normalize_name(&req.name, "name")?;

  let scopes: Vec<String> = if req.scopes.is_empty() {
    vec![Scope::Read.as_str().to_string()]
  } else {
    for s in &req.scopes {
      if Scope::parse(s).is_none() {
        return Err(ApiError::BadRequest(format!(
          "unknown scope '{s}' (use 'read' and/or 'write')"
        )));
      }
    }
    req.scopes.clone()
  };

  // Bounded: `Duration::days` and `DateTime + Duration` both PANIC out of
  // range, so a huge `expires_in_days` took the request down instead of being
  // refused.
  let expires_at = match req.expires_in_days {
    None => None,
    Some(d @ 1..=MAX_TOKEN_DAYS) => Some(Utc::now() + Duration::days(d)),
    Some(_) => {
      return Err(ApiError::BadRequest(format!(
        "expires_in_days must be between 1 and {MAX_TOKEN_DAYS}"
      )));
    }
  };

  let workspace_ids: Option<Vec<Uuid>> = match req.workspace_ids {
    None => None,
    Some(ids) => {
      let mut deduped = Vec::with_capacity(ids.len());
      for id in ids {
        if !deduped.contains(&id) {
          deduped.push(id);
        }
      }
      if deduped.is_empty() {
        return Err(ApiError::BadRequest(
          "workspace_ids must not be empty when specified (omit for all workspaces)".to_string(),
        ));
      }
      Some(deduped)
    }
  };

  let token = mint_secret(PAT_PREFIX);
  let token_hash = sha256_hex(&token);

  // The epoch check and the INSERT happen under ONE user-row lock (#123): a
  // password change/reset that commits in between cannot leave a durable PAT
  // that outlived the rotation. If the rotation won the race, the locked row
  // already carries the new epoch and this stale JWT is refused; if this mint
  // won, the rotation waits and its revoke catches the row we insert now.
  let mut tx = state.db.begin().await?;
  let locked = ensure_pat_mint_allowed_in_tx(&mut tx, user_id, iat).await?;
  if let Some(ref allowed) = workspace_ids {
    let member_count: i64 = sqlx::query_scalar(
      "SELECT count(*) FROM workspace_members WHERE user_id = $1 AND workspace_id = ANY($2)",
    )
    .bind(locked)
    .bind(allowed)
    .fetch_one(&mut *tx)
    .await?;
    if member_count as usize != allowed.len() {
      return Err(ApiError::Forbidden);
    }
  }
  let (id, created_at) = sqlx::query_as::<_, (Uuid, DateTime<Utc>)>(
    r#"
      INSERT INTO api_tokens (user_id, name, token_hash, scopes, workspace_ids, expires_at)
      VALUES ($1, $2, $3, $4, $5, $6)
      RETURNING id, created_at
    "#,
  )
  .bind(locked)
  .bind(&name)
  .bind(&token_hash)
  .bind(&scopes)
  .bind(&workspace_ids)
  .bind(expires_at)
  .fetch_one(&mut *tx)
  .await?;
  tx.commit().await?;

  Ok(Json(CreatedToken {
    id,
    name,
    scopes,
    workspace_ids,
    token,
    created_at,
    expires_at,
  }))
}

/// `GET /api/auth/tokens` — list the caller's tokens (never the secret).
pub async fn list_tokens(
  State(state): State<AppState>,
  headers: HeaderMap,
) -> ApiResult<Json<TokenListResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  let tokens = sqlx::query_as::<_, TokenInfo>(
    r#"
      SELECT id, name, scopes, workspace_ids, created_at, last_used_at, expires_at
      FROM api_tokens
      WHERE user_id = $1
      ORDER BY created_at DESC
    "#,
  )
  .bind(user_id)
  .fetch_all(&state.db)
  .await?;
  Ok(Json(TokenListResponse { tokens }))
}

/// Request body for `PATCH /api/auth/tokens/{id}` (in-place metadata / scope /
/// workspace allowlist update without rotating the token secret).
#[derive(Debug, Deserialize)]
pub struct UpdateTokenRequest {
  #[serde(default)]
  pub name: Option<String>,
  #[serde(default)]
  pub scopes: Option<Vec<String>>,
  /// Set to a non-empty list to restrict this token to those workspaces.
  #[serde(default)]
  pub workspace_ids: Option<Vec<Uuid>>,
  /// Set `true` to clear workspace restrictions (grant access to all workspaces
  /// the account belongs to). Mutually exclusive with a non-empty `workspace_ids`.
  #[serde(default)]
  pub clear_workspace_ids: bool,
}

/// Normalize and validate an optional workspace allowlist for create/update.
pub(crate) fn normalize_workspace_allowlist(
  workspace_ids: Option<Vec<Uuid>>,
) -> ApiResult<Option<Vec<Uuid>>> {
  match workspace_ids {
    None => Ok(None),
    Some(ids) => {
      let mut deduped = Vec::with_capacity(ids.len());
      for id in ids {
        if !deduped.contains(&id) {
          deduped.push(id);
        }
      }
      if deduped.is_empty() {
        return Err(ApiError::BadRequest(
          "workspace_ids must not be empty when specified (omit or pass clear_workspace_ids=true for all workspaces)".to_string(),
        ));
      }
      Ok(Some(deduped))
    }
  }
}

/// `PATCH /api/auth/tokens/{id}` — update a PAT's name, scopes, or workspace
/// allowlist in place without rotating its secret. Session JWT only.
pub async fn update_token(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(id): Path<Uuid>,
  Json(req): Json<UpdateTokenRequest>,
) -> ApiResult<Json<TokenInfo>> {
  let token = bearer_token(&headers)
    .or_else(|| cookie_value(&headers, SESSION_COOKIE))
    .ok_or(ApiError::Unauthorized)?;
  if token.starts_with(PAT_PREFIX) || token.starts_with(OAT_PREFIX) {
    return Err(ApiError::Forbidden);
  }
  let (user_id, iat) = user_and_iat_from_token(&state, &token)?;

  if req.clear_workspace_ids && req.workspace_ids.is_some() {
    return Err(ApiError::BadRequest(
      "cannot set both clear_workspace_ids=true and workspace_ids".to_string(),
    ));
  }

  let new_name = match req.name {
    Some(raw) => Some(super::names::normalize_name(&raw, "name")?),
    None => None,
  };
  let new_scopes = match req.scopes {
    Some(scopes) => {
      if scopes.is_empty() {
        return Err(ApiError::BadRequest(
          "scopes must contain at least one of 'read' or 'write'".to_string(),
        ));
      }
      let mut deduped = Vec::with_capacity(scopes.len());
      for s in scopes {
        if Scope::parse(&s).is_none() {
          return Err(ApiError::BadRequest(format!(
            "unknown scope '{s}' (use 'read' and/or 'write')"
          )));
        }
        if !deduped.contains(&s) {
          deduped.push(s);
        }
      }
      Some(deduped)
    }
    None => None,
  };
  let update_workspaces = req.clear_workspace_ids || req.workspace_ids.is_some();
  let new_workspace_ids = if req.clear_workspace_ids {
    None
  } else {
    normalize_workspace_allowlist(req.workspace_ids)?
  };

  let mut tx = state.db.begin().await?;
  let locked = ensure_pat_mint_allowed_in_tx(&mut tx, user_id, iat).await?;
  if let Some(ref allowed) = new_workspace_ids {
    let member_count: i64 = sqlx::query_scalar(
      "SELECT count(*) FROM workspace_members WHERE user_id = $1 AND workspace_id = ANY($2)",
    )
    .bind(locked)
    .bind(allowed)
    .fetch_one(&mut *tx)
    .await?;
    if member_count as usize != allowed.len() {
      return Err(ApiError::Forbidden);
    }
  }

  let existing = sqlx::query_as::<_, TokenInfo>(
    r#"
      SELECT id, name, scopes, workspace_ids, created_at, last_used_at, expires_at
      FROM api_tokens
      WHERE id = $1 AND user_id = $2
      FOR UPDATE
    "#,
  )
  .bind(id)
  .bind(locked)
  .fetch_optional(&mut *tx)
  .await?
  .ok_or(ApiError::NotFound)?;

  let final_name = new_name.unwrap_or(existing.name);
  let final_scopes = new_scopes.unwrap_or(existing.scopes);
  let final_workspace_ids = if update_workspaces {
    new_workspace_ids
  } else {
    existing.workspace_ids
  };

  let updated = sqlx::query_as::<_, TokenInfo>(
    r#"
      UPDATE api_tokens
      SET name = $1, scopes = $2, workspace_ids = $3
      WHERE id = $4 AND user_id = $5
      RETURNING id, name, scopes, workspace_ids, created_at, last_used_at, expires_at
    "#,
  )
  .bind(&final_name)
  .bind(&final_scopes)
  .bind(&final_workspace_ids)
  .bind(id)
  .bind(locked)
  .fetch_one(&mut *tx)
  .await?;
  tx.commit().await?;

  Ok(Json(updated))
}

/// `DELETE /api/auth/tokens/{id}` — revoke one of the caller's tokens.
pub async fn revoke_token(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  let result = sqlx::query("DELETE FROM api_tokens WHERE id = $1 AND user_id = $2")
    .bind(id)
    .bind(user_id)
    .execute(&state.db)
    .await?;
  if result.rows_affected() == 0 {
    return Err(ApiError::NotFound);
  }
  Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn normalize_workspace_allowlist_dedupes_and_rejects_empty() {
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    assert_eq!(normalize_workspace_allowlist(None).unwrap(), None);
    assert_eq!(
      normalize_workspace_allowlist(Some(vec![a, b, a])).unwrap(),
      Some(vec![a, b])
    );
    assert!(normalize_workspace_allowlist(Some(vec![])).is_err());
  }
}
