//! Active device / session management backed by `refresh_tokens` families.
//!
//! Routes:
//! - `GET /api/auth/sessions`              — list active sign-in sessions grouped by `family_id`
//! - `DELETE /api/auth/sessions/{family_id}` — remotely sign out one device/session family

use axum::{
  Json,
  extract::{Path, State},
  http::{HeaderMap, StatusCode, header},
};
use chrono::{DateTime, Utc};
use mica_app_core::AppState;
use mica_infra::{ApiError, ApiResult};
use serde::Serialize;
use uuid::Uuid;

use crate::routes::auth::{
  OAT_PREFIX, PAT_PREFIX, REFRESH_COOKIE, SESSION_COOKIE, bearer_token, cookie_value,
  revoke_family, sha256_hex, user_id_from_token,
};

#[derive(Debug, Serialize)]
pub struct ActiveSessionInfo {
  pub family_id: Uuid,
  pub device_label: String,
  pub user_agent: String,
  pub created_at: DateTime<Utc>,
  pub last_used_at: DateTime<Utc>,
  pub expires_at: DateTime<Utc>,
  pub is_current: bool,
}

#[derive(Debug, Serialize)]
pub struct SessionListResponse {
  pub sessions: Vec<ActiveSessionInfo>,
}

#[derive(sqlx::FromRow)]
struct SessionRow {
  family_id: Uuid,
  device_label: Option<String>,
  user_agent: Option<String>,
  created_at: DateTime<Utc>,
  last_used_at: DateTime<Utc>,
  expires_at: DateTime<Utc>,
}

/// Derive a concise human-readable device label and bounded User-Agent string
/// from incoming request headers (`X-Mica-Device` / `User-Agent`).
pub(crate) fn extract_device_info(headers: &HeaderMap) -> (String, String) {
  let ua = headers
    .get(header::USER_AGENT)
    .and_then(|v| v.to_str().ok())
    .unwrap_or("")
    .trim()
    .chars()
    .take(240)
    .collect::<String>();
  if let Some(explicit) = headers
    .get("x-mica-device")
    .and_then(|v| v.to_str().ok())
    .map(str::trim)
    .filter(|s| !s.is_empty())
  {
    return (explicit.chars().take(80).collect(), ua);
  }
  let label = summarize_user_agent(&ua);
  (label, ua)
}

pub(crate) fn summarize_user_agent(ua: &str) -> String {
  let low = ua.to_ascii_lowercase();
  if low.is_empty() {
    return "未知设备".to_string();
  }
  let os = if low.contains("android") {
    "Android"
  } else if low.contains("iphone") || low.contains("ipad") || low.contains("ios") {
    "iOS"
  } else if low.contains("windows") {
    "Windows"
  } else if low.contains("mac os") || low.contains("macintosh") || low.contains("darwin") {
    "macOS"
  } else if low.contains("linux") {
    "Linux"
  } else {
    "设备"
  };
  let app = if low.contains("mica-cli") {
    "Mica CLI"
  } else if low.contains("mica-desktop") || low.contains("mica-rust") {
    "Mica Desktop"
  } else if low.contains("edg/") {
    "Edge"
  } else if low.contains("chrome/") || low.contains("chromium/") {
    "Chrome"
  } else if low.contains("firefox/") {
    "Firefox"
  } else if low.contains("safari/") {
    "Safari"
  } else {
    "客户端"
  };
  format!("{os} · {app}")
}

fn require_session_jwt(state: &AppState, headers: &HeaderMap) -> ApiResult<Uuid> {
  let token = bearer_token(headers)
    .or_else(|| cookie_value(headers, SESSION_COOKIE))
    .ok_or(ApiError::Unauthorized)?;
  if token.starts_with(PAT_PREFIX) || token.starts_with(OAT_PREFIX) {
    return Err(ApiError::Forbidden);
  }
  user_id_from_token(state, &token)
}

/// `GET /api/auth/sessions` — list active sign-in device families.
pub async fn list_sessions(
  State(state): State<AppState>,
  headers: HeaderMap,
) -> ApiResult<Json<SessionListResponse>> {
  let user_id = require_session_jwt(&state, &headers)?;

  let current_refresh = headers
    .get("x-mica-refresh-token")
    .and_then(|v| v.to_str().ok())
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_string)
    .or_else(|| cookie_value(&headers, REFRESH_COOKIE));

  let current_family: Option<Uuid> = if let Some(rt) = current_refresh {
    sqlx::query_scalar(
      "SELECT family_id FROM refresh_tokens WHERE token_hash = $1 AND user_id = $2",
    )
    .bind(sha256_hex(&rt))
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?
  } else {
    None
  };

  // Group by family_id: keep families that still have at least one unrevoked,
  // unexpired refresh token (i.e. an active session).
  let rows = sqlx::query_as::<_, SessionRow>(
    r#"
      SELECT
        family_id,
        (array_agg(device_label ORDER BY created_at DESC) FILTER (WHERE device_label IS NOT NULL))[1] AS device_label,
        (array_agg(user_agent ORDER BY created_at DESC) FILTER (WHERE user_agent IS NOT NULL))[1] AS user_agent,
        min(created_at) AS created_at,
        max(coalesce(last_used_at, created_at)) AS last_used_at,
        max(expires_at) AS expires_at
      FROM refresh_tokens
      WHERE user_id = $1
      GROUP BY family_id
      HAVING bool_and(revoked_at IS NULL) AND max(expires_at) > now()
      ORDER BY max(coalesce(last_used_at, created_at)) DESC
    "#,
  )
  .bind(user_id)
  .fetch_all(&state.db)
  .await?;

  let sessions = rows
    .into_iter()
    .map(|r| {
      let ua = r.user_agent.unwrap_or_default();
      let label = r
        .device_label
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| summarize_user_agent(&ua));
      ActiveSessionInfo {
        is_current: current_family == Some(r.family_id),
        family_id: r.family_id,
        device_label: label,
        user_agent: ua,
        created_at: r.created_at,
        last_used_at: r.last_used_at,
        expires_at: r.expires_at,
      }
    })
    .collect();

  Ok(Json(SessionListResponse { sessions }))
}

/// `DELETE /api/auth/sessions/{family_id}` — remotely revoke one device session.
pub async fn revoke_session(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(family_id): Path<Uuid>,
) -> ApiResult<StatusCode> {
  let user_id = require_session_jwt(&state, &headers)?;
  let owned: bool = sqlx::query_scalar(
    "SELECT EXISTS (SELECT 1 FROM refresh_tokens WHERE family_id = $1 AND user_id = $2)",
  )
  .bind(family_id)
  .bind(user_id)
  .fetch_one(&state.db)
  .await?;
  if !owned {
    return Err(ApiError::NotFound);
  }
  revoke_family(&state.db, family_id).await?;
  Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn summarize_user_agent_identifies_os_and_client() {
    assert_eq!(
      summarize_user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/130.0"),
      "Windows · Chrome"
    );
    assert_eq!(
      summarize_user_agent("mica-desktop/0.15.16 (Macintosh; macOS)"),
      "macOS · Mica Desktop"
    );
    assert_eq!(
      summarize_user_agent("mica-cli/0.15.16 (Linux)"),
      "Linux · Mica CLI"
    );
    assert_eq!(summarize_user_agent(""), "未知设备");
  }
}
