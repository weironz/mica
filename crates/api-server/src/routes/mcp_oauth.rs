//! Lightweight OAuth 2.1 (PKCE S256) server for Remote MCP web connectors
//! (ChatGPT Web, Claude.ai, Cursor/VS Code remote MCP, etc.).
//!
//! Endpoints (mounted at root outside `/api`):
//! - `GET /.well-known/oauth-protected-resource` & `/.well-known/oauth-protected-resource/mcp` (RFC 9728)
//! - `GET /.well-known/oauth-authorization-server` (RFC 8414)
//! - `POST /oauth/register` (RFC 7591 stateless Dynamic Client Registration for public PKCE clients)
//! - `GET /oauth/authorize` & `POST /oauth/authorize` (cookie-authenticated consent page,
//!   zero inline JS under strict CSP, optional workspace restriction)
//! - `POST /oauth/login` (inline login for embedded OAuth WebViews, redirects back to `/oauth/authorize`)
//! - `POST /oauth/token` (`authorization_code` + `refresh_token`, supports `none`, `client_secret_post`, `client_secret_basic`)
//! - `POST /oauth/revoke` (RFC 7009)
//!
//! Tokens follow Mica's hash-only credential model (`mica_oat_…` 1h access,
//! `mica_ort_…` 30d refresh) and reuse the exact same `Auth` workspace-scope
//! enforcement as Personal Access Tokens.

use axum::{
  Json, Router,
  body::Bytes,
  extract::{Query, State},
  http::{HeaderMap, StatusCode, header},
  response::{IntoResponse, Redirect, Response},
  routing::{get, post},
};
use base64::Engine as _;
use chrono::{DateTime, Duration, Utc};
use hmac::{Hmac, KeyInit, Mac};
use mica_app_core::AppState;
use mica_infra::ApiResult;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::routes::auth::{
  BrowserLoginOutcome, OAT_PREFIX, ORT_PREFIX, SESSION_COOKIE, Scope, authenticate_browser_session,
  constant_time_eq, cookie_value, ensure_pat_mint_allowed_in_tx, mint_secret, sha256_hex,
  user_and_iat_from_token,
};
use crate::routes::password_reset::escape_html;

type HmacSha256 = Hmac<Sha256>;

const OAUTH_CODE_PREFIX: &str = "mica_oac_";
const OAUTH_CLIENT_ID_PREFIX: &str = "mica_cid_";
const OAUTH_CODE_TTL_SECS: i64 = 300;
const OAUTH_ACCESS_TTL_SECS: i64 = 3600;
const OAUTH_REFRESH_TTL_DAYS: i64 = 30;
const MAX_DCR_BODY_BYTES: usize = 32 * 1024;
const MAX_DCR_REDIRECT_URIS: usize = 16;

pub fn router() -> Router<AppState> {
  use crate::rate_limit::ip_throttled;
  Router::new()
    .route(
      "/.well-known/oauth-protected-resource",
      get(protected_resource_metadata),
    )
    .route(
      "/.well-known/oauth-protected-resource/mcp",
      get(protected_resource_metadata),
    )
    .route(
      "/.well-known/oauth-authorization-server",
      get(authorization_server_metadata),
    )
    .route("/oauth/register", ip_throttled(post(register_client)))
    .route("/oauth/login", ip_throttled(post(authorize_login_post)))
    .route("/oauth/authorize", get(authorize_get).post(authorize_post))
    .route("/oauth/token", ip_throttled(post(token_endpoint)))
    .route("/oauth/revoke", ip_throttled(post(revoke_endpoint)))
}

fn issuer_base(state: &AppState) -> String {
  state.config.app_base_url.trim_end_matches('/').to_string()
}

/// RFC 9728 — OAuth 2.0 Protected Resource Metadata for `/mcp`.
async fn protected_resource_metadata(State(state): State<AppState>) -> impl IntoResponse {
  let base = issuer_base(&state);
  Json(serde_json::json!({
    "resource": format!("{base}/mcp"),
    "authorization_servers": [base],
    "bearer_methods_supported": ["header"],
    "scopes_supported": ["read", "write"]
  }))
}

/// RFC 8414 — OAuth 2.0 Authorization Server Metadata.
async fn authorization_server_metadata(State(state): State<AppState>) -> impl IntoResponse {
  let base = issuer_base(&state);
  Json(serde_json::json!({
    "issuer": base,
    "logo_uri": format!("{base}/favicon.svg"),
    "authorization_endpoint": format!("{base}/oauth/authorize"),
    "token_endpoint": format!("{base}/oauth/token"),
    "registration_endpoint": format!("{base}/oauth/register"),
    "revocation_endpoint": format!("{base}/oauth/revoke"),
    "response_types_supported": ["code"],
    "grant_types_supported": ["authorization_code", "refresh_token"],
    "code_challenge_methods_supported": ["S256"],
    "token_endpoint_auth_methods_supported": ["none", "client_secret_post", "client_secret_basic"],
    "scopes_supported": ["read", "write"]
  }))
}

#[derive(Debug, Deserialize)]
struct DynamicClientRegisterRequest {
  #[serde(default)]
  client_name: Option<String>,
  #[serde(default)]
  redirect_uris: Vec<String>,
  #[serde(default)]
  grant_types: Option<Vec<String>>,
  #[serde(default)]
  response_types: Option<Vec<String>>,
  #[serde(default)]
  token_endpoint_auth_method: Option<String>,
}

/// RFC 7591 — Stateless Dynamic Client Registration for MCP OAuth 2.1 clients
/// (Gemini Connected Apps, Claude Web, ChatGPT Connectors, etc.).
///
/// Public PKCE S256 clients do not hold a server-side secret, and every grant
/// is gated by an interactive consent page displaying `client_name` +
/// `redirect_uri` plus exact `(client_id, redirect_uri, code_challenge)`
/// binding in `mcp_oauth_codes`. Issuing stateless `mica_cid_…` IDs prevents
/// unauthenticated DCR traffic from causing unbounded DB growth.
async fn register_client(State(state): State<AppState>, body: Bytes) -> Response {
  if !state.config.mcp_http_enabled {
    return oauth_error(
      StatusCode::NOT_FOUND,
      "invalid_request",
      "Remote MCP is disabled",
    );
  }
  if body.len() > MAX_DCR_BODY_BYTES {
    return oauth_error(
      StatusCode::BAD_REQUEST,
      "invalid_client_metadata",
      "registration payload too large",
    );
  }
  let Ok(req) = serde_json::from_slice::<DynamicClientRegisterRequest>(&body) else {
    return oauth_error(
      StatusCode::BAD_REQUEST,
      "invalid_client_metadata",
      "malformed registration JSON",
    );
  };
  if req.redirect_uris.is_empty() || req.redirect_uris.len() > MAX_DCR_REDIRECT_URIS {
    return oauth_error(
      StatusCode::BAD_REQUEST,
      "invalid_redirect_uri",
      "redirect_uris must contain between 1 and 16 valid URIs",
    );
  }
  let mut normalized_uris = Vec::with_capacity(req.redirect_uris.len());
  for raw in &req.redirect_uris {
    if let Err(msg) = validate_redirect_uri(raw) {
      return oauth_error(StatusCode::BAD_REQUEST, "invalid_redirect_uri", &msg);
    }
    normalized_uris.push(raw.trim().to_string());
  }

  if let Some(method) = req.token_endpoint_auth_method.as_deref()
    && !matches!(
      method,
      "none" | "client_secret_post" | "client_secret_basic"
    )
  {
    return oauth_error(
      StatusCode::BAD_REQUEST,
      "invalid_client_metadata",
      "unsupported token_endpoint_auth_method",
    );
  }

  let grant_types: Vec<String> = match req.grant_types {
    Some(list) if !list.is_empty() => {
      if !list
        .iter()
        .all(|g| matches!(g.as_str(), "authorization_code" | "refresh_token"))
      {
        return oauth_error(
          StatusCode::BAD_REQUEST,
          "invalid_client_metadata",
          "unsupported grant_types (only authorization_code and refresh_token are supported)",
        );
      }
      list
    }
    _ => vec![
      "authorization_code".to_string(),
      "refresh_token".to_string(),
    ],
  };

  let response_types: Vec<String> = match req.response_types {
    Some(list) if !list.is_empty() => {
      if !list.iter().all(|r| r == "code") {
        return oauth_error(
          StatusCode::BAD_REQUEST,
          "invalid_client_metadata",
          "unsupported response_types (only code is supported)",
        );
      }
      list
    }
    _ => vec!["code".to_string()],
  };

  let client_id = format!("{OAUTH_CLIENT_ID_PREFIX}{}", Uuid::new_v4().simple());
  let client_name = req
    .client_name
    .as_deref()
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .unwrap_or("MCP Client")
    .chars()
    .take(120)
    .collect::<String>();

  (
    StatusCode::CREATED,
    [(header::CACHE_CONTROL, "no-store")],
    Json(serde_json::json!({
      "client_id": client_id,
      "client_id_issued_at": Utc::now().timestamp(),
      "client_name": client_name,
      "redirect_uris": normalized_uris,
      "grant_types": grant_types,
      "response_types": response_types,
      "token_endpoint_auth_method": "none",
    })),
  )
    .into_response()
}

/// Validate an OAuth 2.1 `redirect_uri`: must be `https://` or loopback `http://`.
pub(crate) fn validate_redirect_uri(raw: &str) -> Result<reqwest::Url, String> {
  let trimmed = raw.trim();
  if trimmed.is_empty() || trimmed.len() > 2048 {
    return Err("redirect_uri is required and must be <= 2048 chars".into());
  }
  let url =
    reqwest::Url::parse(trimmed).map_err(|_| "redirect_uri is not a valid URL".to_string())?;
  if url.fragment().is_some() {
    return Err("redirect_uri must not contain a fragment".into());
  }
  match url.scheme() {
    "https" => Ok(url),
    "http" => {
      let host = url.host_str().unwrap_or("");
      if matches!(host, "127.0.0.1" | "localhost" | "[::1]") {
        Ok(url)
      } else {
        Err("non-loopback redirect_uri must use https".into())
      }
    }
    _ => Err("redirect_uri must use https or loopback http".into()),
  }
}

/// Compute RFC 7636 PKCE S256 challenge `BASE64URL_NO_PAD(SHA256(verifier))`.
pub(crate) fn pkce_s256_challenge(code_verifier: &str) -> String {
  let digest = Sha256::digest(code_verifier.as_bytes());
  base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest)
}

/// Verify PKCE S256 verifier against stored challenge (RFC 7636 length 43..=128).
pub(crate) fn verify_pkce_s256(code_verifier: &str, expected_challenge: &str) -> bool {
  let len = code_verifier.len();
  if !(43..=128).contains(&len) {
    return false;
  }
  if !code_verifier
    .bytes()
    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
  {
    return false;
  }
  let actual = pkce_s256_challenge(code_verifier);
  constant_time_eq(actual.as_bytes(), expected_challenge.as_bytes())
}

fn parse_requested_scopes(raw: Option<&str>) -> Vec<String> {
  let mut scopes = Vec::new();
  if let Some(s) = raw {
    for part in s.split_whitespace() {
      if let Some(parsed) = Scope::parse(part) {
        let label = parsed.as_str().to_string();
        if !scopes.contains(&label) {
          scopes.push(label);
        }
      }
    }
  }
  if scopes.is_empty() {
    scopes.push("read".to_string());
    scopes.push("write".to_string());
  }
  scopes
}

fn csrf_token_for(secret: &str, user_id: Uuid, client_id: &str, challenge: &str) -> String {
  let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
  mac.update(b"mica-oauth-csrf-v1:");
  mac.update(user_id.as_bytes());
  mac.update(b":");
  mac.update(client_id.as_bytes());
  mac.update(b":");
  mac.update(challenge.as_bytes());
  base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
}

const OAUTH_STATIC_CSP: &str =
  "default-src 'none'; style-src 'unsafe-inline'; form-action 'none'; base-uri 'none'";
const OAUTH_LOGIN_CSP: &str =
  "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; base-uri 'none'";
// Intentionally omit `form-action` on the consent page: Chromium enforces
// `form-action` across every hop of a 303/302 redirect chain, so bouncing
// through an OAuth client's intermediate origin (e.g.
// oauth-redirect.googleusercontent.com -> gemini.google.com / custom scheme)
// silently aborts the "Allow" button with zero UI feedback. The form action is
// hardcoded to `/oauth/authorize` with zero scripts (`default-src 'none'`),
// strict CSRF HMAC verification, and validated `redirect_uri` server-side.
const OAUTH_CONSENT_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'";

fn safe_html(status: StatusCode, csp: &str, html: String) -> Response {
  let csp_val = axum::http::HeaderValue::from_str(csp)
    .unwrap_or_else(|_| axum::http::HeaderValue::from_static(OAUTH_STATIC_CSP));
  (
    status,
    [
      (
        header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("text/html; charset=utf-8"),
      ),
      (header::CONTENT_SECURITY_POLICY, csp_val),
      (
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
      ),
      (
        header::X_FRAME_OPTIONS,
        axum::http::HeaderValue::from_static("DENY"),
      ),
    ],
    html,
  )
    .into_response()
}

#[derive(Debug, Deserialize)]
struct AuthorizeQuery {
  #[serde(default)]
  response_type: String,
  #[serde(default)]
  client_id: String,
  #[serde(default)]
  client_name: Option<String>,
  #[serde(default)]
  redirect_uri: String,
  #[serde(default)]
  code_challenge: String,
  #[serde(default)]
  code_challenge_method: String,
  #[serde(default)]
  scope: Option<String>,
  #[serde(default)]
  state: Option<String>,
}

fn validate_authorize_params(q: &AuthorizeQuery) -> Result<reqwest::Url, String> {
  if q.response_type != "code" {
    return Err("response_type must be 'code'".into());
  }
  if q.client_id.trim().is_empty() || q.client_id.len() > 200 {
    return Err("client_id is required".into());
  }
  if q.code_challenge_method != "S256" || q.code_challenge.trim().len() < 32 {
    return Err("PKCE S256 code_challenge is required".into());
  }
  validate_redirect_uri(&q.redirect_uri)
}

async fn authorize_get(
  State(state): State<AppState>,
  headers: HeaderMap,
  Query(q): Query<AuthorizeQuery>,
) -> Response {
  if !state.config.mcp_http_enabled {
    return (StatusCode::NOT_FOUND, "Remote MCP is disabled").into_response();
  }
  if let Err(msg) = validate_authorize_params(&q) {
    return safe_html(
      StatusCode::BAD_REQUEST,
      OAUTH_STATIC_CSP,
      format!(
        "<!doctype html><meta charset=utf-8><title>授权请求无效 · Mica</title>\
         <p style='font-family:sans-serif;padding:32px'>授权请求参数无效：{}</p>",
        escape_html(&msg)
      ),
    );
  }

  let session_user = cookie_value(&headers, SESSION_COOKIE)
    .and_then(|tok| user_and_iat_from_token(&state, &tok).ok());

  let user_id = match session_user {
    Some((uid, iat)) => {
      let valid = match state.db.begin().await {
        Ok(mut tx) => {
          let ok = ensure_pat_mint_allowed_in_tx(&mut tx, uid, iat)
            .await
            .is_ok();
          let _ = tx.rollback().await;
          ok
        }
        Err(_) => false,
      };
      if valid { Some(uid) } else { None }
    }
    None => None,
  };

  let Some(user_id) = user_id else {
    return render_oauth_login_page(StatusCode::OK, &q, "", None, false);
  };

  let workspaces: Vec<(Uuid, String, Option<String>)> = sqlx::query_as(
    "SELECT w.id, w.name, w.encryption_mode \
     FROM workspaces w \
     JOIN workspace_members m ON m.workspace_id = w.id \
     WHERE m.user_id = $1 ORDER BY w.name ASC",
  )
  .bind(user_id)
  .fetch_all(&state.db)
  .await
  .unwrap_or_default();

  let scopes = parse_requested_scopes(q.scope.as_deref());
  let scope_str = scopes.join(" ");
  let client_label = q
    .client_name
    .as_deref()
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .unwrap_or(q.client_id.trim());
  let csrf = csrf_token_for(
    &state.config.jwt_secret,
    user_id,
    &q.client_id,
    &q.code_challenge,
  );

  let mut ws_html = String::new();
  for (ws_id, ws_name, enc_mode) in &workspaces {
    let badge = if enc_mode.as_deref() == Some("e2ee_v1") {
      " (E2EE)"
    } else {
      ""
    };
    ws_html.push_str(&format!(
      "<label style='display:flex;align-items:center;gap:8px;padding:4px 0;font-size:13px'>\
       <input type='checkbox' name='workspace_id' value='{ws_id}' /><span>{}{}</span></label>",
      escape_html(ws_name),
      badge
    ));
  }

  let html = format!(
    "<!doctype html><html lang='zh-CN'><meta charset=utf-8><title>授权 MCP 连接 · Mica</title>\
     <body style='font-family:system-ui,sans-serif;background:#f5f4f0;display:flex;justify-content:center;padding:40px 16px'>\
     <main style='background:#fff;border:1px solid #e4e1da;border-radius:14px;padding:26px 24px;max-width:460px;width:100%'>\
     <div style='display:flex;align-items:center;gap:10px;margin-bottom:6px'>{MICA_INLINE_LOGO_SVG}<h1 style='margin:0;font-size:19px'>授权连接 Mica MCP</h1></div>\
     <p style='margin:0 0 16px;color:#666;font-size:13px;line-height:1.5'>应用 <strong>{}</strong> 请求以 <code>{}</code> 权限访问你的 Mica 知识库。</p>\
     <form method='POST' action='/oauth/authorize'>\
       <input type='hidden' name='csrf' value='{}' />\
       <input type='hidden' name='client_id' value='{}' />\
       <input type='hidden' name='client_name' value='{}' />\
       <input type='hidden' name='redirect_uri' value='{}' />\
       <input type='hidden' name='code_challenge' value='{}' />\
       <input type='hidden' name='code_challenge_method' value='S256' />\
       <input type='hidden' name='scope' value='{}' />\
       <input type='hidden' name='state' value='{}' />\
       <div style='background:#faf9f6;border:1px solid #e4e1da;border-radius:9px;padding:12px 14px;margin-bottom:14px'>\
         <div style='font-size:12.5px;font-weight:600;margin-bottom:6px'>可访问的工作区（全不勾选 = 全部工作区）</div>\
         {}\
       </div>\
       <div style='display:flex;gap:10px'>\
         <button type='submit' name='decision' value='approve' style='flex:1;height:38px;border:0;border-radius:8px;background:#5464e8;color:#fff;font-weight:600;cursor:pointer'>允许授权</button>\
         <button type='submit' name='decision' value='deny' style='height:38px;padding:0 16px;border:1px solid #d5d2ca;border-radius:8px;background:#fff;color:#333;cursor:pointer'>拒绝</button>\
       </div>\
     </form></main></body></html>",
    escape_html(client_label),
    escape_html(&scope_str),
    escape_html(&csrf),
    escape_html(&q.client_id),
    escape_html(client_label),
    escape_html(&q.redirect_uri),
    escape_html(&q.code_challenge),
    escape_html(&scope_str),
    escape_html(q.state.as_deref().unwrap_or("")),
    ws_html,
  );
  safe_html(StatusCode::OK, OAUTH_CONSENT_CSP, html)
}

const MICA_INLINE_LOGO_SVG: &str = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 1024 1024' width='32' height='32' aria-hidden='true' style='flex:0 0 auto'><g transform='translate(512,512) scale(1.3) translate(-512,-512)'><defs><linearGradient id='mo-m' x1='180' y1='180' x2='850' y2='850' gradientUnits='userSpaceOnUse'><stop offset='0' stop-color='#4F7CFF'/><stop offset='0.48' stop-color='#6357E8'/><stop offset='1' stop-color='#8B4DE8'/></linearGradient><linearGradient id='mo-l' x1='190' y1='270' x2='510' y2='760' gradientUnits='userSpaceOnUse'><stop offset='0' stop-color='#5E8CFF'/><stop offset='1' stop-color='#4656D8'/></linearGradient><linearGradient id='mo-r' x1='520' y1='280' x2='840' y2='760' gradientUnits='userSpaceOnUse'><stop offset='0' stop-color='#7968F1'/><stop offset='1' stop-color='#9B4DDA'/></linearGradient></defs><path fill='url(#mo-m)' d='M 178 282 Q 178 236 224 236 L 318 236 Q 342 236 358 257 L 512 462 L 666 257 Q 682 236 706 236 L 800 236 Q 846 236 846 282 L 846 742 Q 846 788 800 788 L 706 788 Q 674 788 674 756 L 674 494 L 558 650 Q 536 680 512 680 Q 488 680 466 650 L 350 494 L 350 756 Q 350 788 318 788 L 224 788 Q 178 788 178 742 Z'/><path fill='url(#mo-l)' d='M 242 302 L 312 302 L 512 570 L 466 632 L 342 466 L 342 726 L 242 726 Z'/><path fill='url(#mo-r)' d='M 782 302 L 712 302 L 512 570 L 558 632 L 682 466 L 682 726 L 782 726 Z'/></g></svg>";

fn render_oauth_login_page(
  status: StatusCode,
  q: &AuthorizeQuery,
  email: &str,
  error_msg: Option<&str>,
  show_totp: bool,
) -> Response {
  let scopes = parse_requested_scopes(q.scope.as_deref());
  let scope_str = scopes.join(" ");
  let client_label = q
    .client_name
    .as_deref()
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .unwrap_or(q.client_id.trim());
  let err_html = match error_msg {
    Some(msg) => format!(
      "<div style='background:#fef2f2;border:1px solid #fecaca;color:#b91c1c;border-radius:8px;padding:10px 12px;font-size:13px;margin-bottom:14px'>{}</div>",
      escape_html(msg)
    ),
    None => String::new(),
  };
  let totp_html = if show_totp {
    "<label style='display:block;margin-bottom:14px'>\
       <span style='display:block;font-size:12.5px;font-weight:600;margin-bottom:5px;color:#333'>两步验证码或恢复码</span>\
       <input type='text' name='totp_code' autocomplete='one-time-code' required autofocus \
         placeholder='6 位数字或恢复码' \
         style='width:100%;box-sizing:border-box;height:38px;padding:0 11px;border:1px solid #d5d2ca;border-radius:8px;font-size:14px' />\
     </label>"
  } else {
    ""
  };
  let html = format!(
    "<!doctype html><html lang='zh-CN'><meta charset=utf-8><meta name='viewport' content='width=device-width,initial-scale=1'>\
     <title>登录以授权 MCP · Mica</title>\
     <body style='font-family:system-ui,-apple-system,sans-serif;background:#f5f4f0;display:flex;justify-content:center;padding:40px 16px;margin:0'>\
     <main style='background:#fff;border:1px solid #e4e1da;border-radius:14px;padding:26px 24px;max-width:420px;width:100%'>\
     <div style='display:flex;align-items:center;gap:10px;margin-bottom:6px'>{MICA_INLINE_LOGO_SVG}<h1 style='margin:0;font-size:19px'>登录 Mica 以授权 MCP</h1></div>\
     <p style='margin:0 0 16px;color:#666;font-size:13px;line-height:1.5'>登录后将自动返回授权页，由你确认是否允许 <strong>{}</strong> 访问你的工作区。</p>\
     {}\
     <form method='POST' action='/oauth/login'>\
       <input type='hidden' name='client_id' value='{}' />\
       <input type='hidden' name='client_name' value='{}' />\
       <input type='hidden' name='redirect_uri' value='{}' />\
       <input type='hidden' name='code_challenge' value='{}' />\
       <input type='hidden' name='code_challenge_method' value='S256' />\
       <input type='hidden' name='scope' value='{}' />\
       <input type='hidden' name='state' value='{}' />\
       <label style='display:block;margin-bottom:12px'>\
         <span style='display:block;font-size:12.5px;font-weight:600;margin-bottom:5px;color:#333'>邮箱</span>\
         <input type='email' name='email' value='{}' autocomplete='username' required \
           style='width:100%;box-sizing:border-box;height:38px;padding:0 11px;border:1px solid #d5d2ca;border-radius:8px;font-size:14px' />\
       </label>\
       <label style='display:block;margin-bottom:14px'>\
         <span style='display:block;font-size:12.5px;font-weight:600;margin-bottom:5px;color:#333'>密码</span>\
         <input type='password' name='password' autocomplete='current-password' required \
           style='width:100%;box-sizing:border-box;height:38px;padding:0 11px;border:1px solid #d5d2ca;border-radius:8px;font-size:14px' />\
       </label>\
       {}\
       <button type='submit' style='width:100%;height:40px;border:0;border-radius:8px;background:#5464e8;color:#fff;font-weight:600;font-size:14px;cursor:pointer'>登录并继续授权</button>\
     </form></main></body></html>",
    escape_html(client_label),
    err_html,
    escape_html(&q.client_id),
    escape_html(client_label),
    escape_html(&q.redirect_uri),
    escape_html(&q.code_challenge),
    escape_html(&scope_str),
    escape_html(q.state.as_deref().unwrap_or("")),
    escape_html(email),
    totp_html,
  );
  safe_html(status, OAUTH_LOGIN_CSP, html)
}

fn build_authorize_return_url(q: &AuthorizeQuery) -> String {
  let mut url = reqwest::Url::parse("https://mica.local/oauth/authorize").expect("valid base");
  {
    let mut pairs = url.query_pairs_mut();
    pairs.append_pair("response_type", "code");
    pairs.append_pair("client_id", q.client_id.trim());
    if let Some(name) = q
      .client_name
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
    {
      pairs.append_pair("client_name", name);
    }
    pairs.append_pair("redirect_uri", q.redirect_uri.trim());
    pairs.append_pair("code_challenge", q.code_challenge.trim());
    pairs.append_pair("code_challenge_method", "S256");
    if let Some(scope) = q.scope.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
      pairs.append_pair("scope", scope);
    }
    if let Some(st) = q.state.as_deref().filter(|s| !s.is_empty()) {
      pairs.append_pair("state", st);
    }
  }
  match url.query() {
    Some(qs) => format!("/oauth/authorize?{qs}"),
    None => "/oauth/authorize".to_string(),
  }
}

/// Inline login endpoint for embedded OAuth WebViews (Gemini / ChatGPT /
/// Claude). Authenticates via [`authenticate_browser_session`], sets the
/// standard HttpOnly session cookies, and `303 See Other` redirects right back
/// to `/oauth/authorize?<preserved OAuth query>` without loading the SPA.
async fn authorize_login_post(
  State(state): State<AppState>,
  headers: HeaderMap,
  body: Bytes,
) -> Response {
  if !state.config.mcp_http_enabled {
    return (StatusCode::NOT_FOUND, "Remote MCP is disabled").into_response();
  }
  let mut fields: std::collections::HashMap<String, String> = std::collections::HashMap::new();
  for (k, v) in url_form_pairs(&body) {
    fields.insert(k, v);
  }
  let q = AuthorizeQuery {
    response_type: "code".to_string(),
    client_id: fields.get("client_id").cloned().unwrap_or_default(),
    client_name: fields.get("client_name").cloned(),
    redirect_uri: fields.get("redirect_uri").cloned().unwrap_or_default(),
    code_challenge: fields.get("code_challenge").cloned().unwrap_or_default(),
    code_challenge_method: fields
      .get("code_challenge_method")
      .cloned()
      .unwrap_or_default(),
    scope: fields.get("scope").cloned(),
    state: fields.get("state").cloned().filter(|s| !s.is_empty()),
  };
  if let Err(msg) = validate_authorize_params(&q) {
    return safe_html(
      StatusCode::BAD_REQUEST,
      OAUTH_STATIC_CSP,
      format!(
        "<!doctype html><meta charset=utf-8><title>授权请求无效 · Mica</title>\
         <p style='font-family:sans-serif;padding:32px'>授权请求参数无效：{}</p>",
        escape_html(&msg)
      ),
    );
  }

  let email = fields.get("email").map(String::as_str).unwrap_or("");
  let password = fields.get("password").map(String::as_str).unwrap_or("");
  let totp_code = fields
    .get("totp_code")
    .map(String::as_str)
    .filter(|s| !s.trim().is_empty());

  match authenticate_browser_session(&state, &headers, email, password, totp_code).await {
    Ok(BrowserLoginOutcome::Authenticated(mut cookie_headers)) => {
      let target = build_authorize_return_url(&q);
      if let Ok(loc) = axum::http::HeaderValue::from_str(&target) {
        cookie_headers.insert(header::LOCATION, loc);
      }
      cookie_headers.insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
      );
      (StatusCode::SEE_OTHER, cookie_headers).into_response()
    }
    Ok(BrowserLoginOutcome::TotpRequired) => render_oauth_login_page(
      StatusCode::UNAUTHORIZED,
      &q,
      email,
      Some("该账号已开启两步验证，请输入 6 位动态验证码或恢复码后继续。"),
      true,
    ),
    Ok(BrowserLoginOutcome::EmailNotVerified) => render_oauth_login_page(
      StatusCode::FORBIDDEN,
      &q,
      email,
      Some("请先验证注册邮箱后再登录授权。"),
      false,
    ),
    Ok(BrowserLoginOutcome::InvalidCredentials) => render_oauth_login_page(
      StatusCode::UNAUTHORIZED,
      &q,
      email,
      Some("邮箱、密码或验证码不正确，请重试。"),
      totp_code.is_some(),
    ),
    Err(_) => render_oauth_login_page(
      StatusCode::INTERNAL_SERVER_ERROR,
      &q,
      email,
      Some("登录服务暂时不可用，请稍后重试。"),
      totp_code.is_some(),
    ),
  }
}

async fn authorize_post(
  State(state): State<AppState>,
  headers: HeaderMap,
  body: Bytes,
) -> Response {
  if !state.config.mcp_http_enabled {
    return (StatusCode::NOT_FOUND, "Remote MCP is disabled").into_response();
  }
  let Some((user_id, iat)) = cookie_value(&headers, SESSION_COOKIE)
    .and_then(|tok| user_and_iat_from_token(&state, &tok).ok())
  else {
    return (StatusCode::UNAUTHORIZED, "session required").into_response();
  };

  let mut fields: std::collections::HashMap<String, String> = std::collections::HashMap::new();
  let mut workspace_ids: Vec<Uuid> = Vec::new();
  for (k, v) in url_form_pairs(&body) {
    if k == "workspace_id" {
      if let Ok(id) = Uuid::parse_str(&v)
        && !workspace_ids.contains(&id)
      {
        workspace_ids.push(id);
      }
    } else {
      fields.insert(k, v);
    }
  }

  let q = AuthorizeQuery {
    response_type: "code".to_string(),
    client_id: fields.get("client_id").cloned().unwrap_or_default(),
    client_name: fields.get("client_name").cloned(),
    redirect_uri: fields.get("redirect_uri").cloned().unwrap_or_default(),
    code_challenge: fields.get("code_challenge").cloned().unwrap_or_default(),
    code_challenge_method: fields
      .get("code_challenge_method")
      .cloned()
      .unwrap_or_default(),
    scope: fields.get("scope").cloned(),
    state: fields.get("state").cloned().filter(|s| !s.is_empty()),
  };
  let Ok(mut redirect) = validate_authorize_params(&q) else {
    return (StatusCode::BAD_REQUEST, "invalid OAuth parameters").into_response();
  };

  let expected_csrf = csrf_token_for(
    &state.config.jwt_secret,
    user_id,
    &q.client_id,
    &q.code_challenge,
  );
  if !fields
    .get("csrf")
    .is_some_and(|got| constant_time_eq(got.as_bytes(), expected_csrf.as_bytes()))
  {
    return (StatusCode::FORBIDDEN, "invalid CSRF token").into_response();
  }

  if fields.get("decision").map(String::as_str) != Some("approve") {
    {
      let mut pairs = redirect.query_pairs_mut();
      pairs.append_pair("error", "access_denied");
      if let Some(st) = q.state.as_deref() {
        pairs.append_pair("state", st);
      }
    }
    return Redirect::to(redirect.as_str()).into_response();
  }

  // Lock the user row & verify credential_epoch + deleted_at inside the same
  // transaction as the authorization code INSERT (same guarantee as PAT minting
  // in `tokens::create_token`): a stale JWT from before a password change or
  // account deletion can never mint durable 30-day OAuth tokens.
  let Ok(mut tx) = state.db.begin().await else {
    return (
      StatusCode::INTERNAL_SERVER_ERROR,
      "failed to start authorization transaction",
    )
      .into_response();
  };
  let Ok(locked_user_id) = ensure_pat_mint_allowed_in_tx(&mut tx, user_id, iat).await else {
    let _ = tx.rollback().await;
    return (StatusCode::UNAUTHORIZED, "session expired or revoked").into_response();
  };

  let ws_opt = if workspace_ids.is_empty() {
    None
  } else {
    let count: i64 = sqlx::query_scalar(
      "SELECT count(*) FROM workspace_members WHERE user_id = $1 AND workspace_id = ANY($2)",
    )
    .bind(locked_user_id)
    .bind(&workspace_ids)
    .fetch_one(&mut *tx)
    .await
    .unwrap_or(0);
    if count as usize != workspace_ids.len() {
      let _ = tx.rollback().await;
      return (StatusCode::FORBIDDEN, "invalid workspace selection").into_response();
    }
    Some(workspace_ids)
  };

  let scopes = parse_requested_scopes(q.scope.as_deref());
  let code = mint_secret(OAUTH_CODE_PREFIX);
  let code_hash = sha256_hex(&code);
  let expires_at = Utc::now() + Duration::seconds(OAUTH_CODE_TTL_SECS);
  let client_name = q
    .client_name
    .as_deref()
    .unwrap_or(&q.client_id)
    .trim()
    .chars()
    .take(120)
    .collect::<String>();

  if sqlx::query(
    r#"
      INSERT INTO mcp_oauth_codes
        (code_hash, client_id, client_name, redirect_uri, code_challenge, user_id, scopes, workspace_ids, expires_at)
      VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
    "#,
  )
  .bind(&code_hash)
  .bind(q.client_id.trim())
  .bind(&client_name)
  .bind(q.redirect_uri.trim())
  .bind(q.code_challenge.trim())
  .bind(locked_user_id)
  .bind(&scopes)
  .bind(&ws_opt)
  .bind(expires_at)
  .execute(&mut *tx)
  .await
  .is_err()
    || tx.commit().await.is_err()
  {
    return (StatusCode::INTERNAL_SERVER_ERROR, "failed to store authorization code").into_response();
  }

  {
    let mut pairs = redirect.query_pairs_mut();
    pairs.append_pair("code", &code);
    if let Some(st) = q.state.as_deref() {
      pairs.append_pair("state", st);
    }
  }
  Redirect::to(redirect.as_str()).into_response()
}

#[derive(Debug, Default, Deserialize)]
struct TokenRequestBody {
  #[serde(default)]
  grant_type: String,
  #[serde(default)]
  code: Option<String>,
  #[serde(default)]
  redirect_uri: Option<String>,
  #[serde(default)]
  client_id: Option<String>,
  #[serde(default)]
  code_verifier: Option<String>,
  #[serde(default)]
  refresh_token: Option<String>,
}

#[derive(Debug, Serialize)]
struct OAuthTokenResponse {
  access_token: String,
  token_type: &'static str,
  expires_in: i64,
  refresh_token: String,
  scope: String,
}

#[derive(sqlx::FromRow)]
struct OAuthCodeRow {
  client_id: String,
  client_name: String,
  redirect_uri: String,
  code_challenge: String,
  user_id: Uuid,
  scopes: Vec<String>,
  workspace_ids: Option<Vec<Uuid>>,
  expires_at: DateTime<Utc>,
}

fn oauth_error(status: StatusCode, code: &str, desc: &str) -> Response {
  (
    status,
    [(header::CACHE_CONTROL, "no-store")],
    Json(serde_json::json!({
      "error": code,
      "error_description": desc,
    })),
  )
    .into_response()
}

fn extract_basic_client_id(headers: &HeaderMap) -> Option<String> {
  let auth = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
  let (scheme, encoded) = auth.split_once(' ')?;
  if !scheme.eq_ignore_ascii_case("basic") {
    return None;
  }
  let decoded = base64::engine::general_purpose::STANDARD
    .decode(encoded.trim())
    .ok()?;
  let raw = String::from_utf8(decoded).ok()?;
  let (raw_id, _secret) = raw.split_once(':')?;
  let client_id = percent_decode_form(raw_id);
  if client_id.trim().is_empty() {
    None
  } else {
    Some(client_id)
  }
}

fn parse_token_request(headers: &HeaderMap, body: &Bytes) -> Result<TokenRequestBody, String> {
  let is_json = headers
    .get(header::CONTENT_TYPE)
    .and_then(|v| v.to_str().ok())
    .is_some_and(|ct| ct.to_ascii_lowercase().contains("application/json"));
  let mut req = if is_json {
    serde_json::from_slice::<TokenRequestBody>(body).map_err(|e| e.to_string())?
  } else {
    let mut parsed = TokenRequestBody::default();
    for (k, v) in url_form_pairs(body) {
      match k.as_str() {
        "grant_type" => parsed.grant_type = v,
        "code" => parsed.code = Some(v),
        "redirect_uri" => parsed.redirect_uri = Some(v),
        "client_id" => parsed.client_id = Some(v),
        "code_verifier" => parsed.code_verifier = Some(v),
        "refresh_token" => parsed.refresh_token = Some(v),
        _ => {}
      }
    }
    parsed
  };
  if req
    .client_id
    .as_deref()
    .is_none_or(|cid| cid.trim().is_empty())
    && let Some(basic_cid) = extract_basic_client_id(headers)
  {
    req.client_id = Some(basic_cid);
  }
  Ok(req)
}

async fn token_endpoint(
  State(state): State<AppState>,
  headers: HeaderMap,
  body: Bytes,
) -> Response {
  if !state.config.mcp_http_enabled {
    return oauth_error(
      StatusCode::NOT_FOUND,
      "invalid_request",
      "Remote MCP is disabled",
    );
  }
  let Ok(req) = parse_token_request(&headers, &body) else {
    return oauth_error(
      StatusCode::BAD_REQUEST,
      "invalid_request",
      "malformed token request",
    );
  };

  match req.grant_type.as_str() {
    "authorization_code" => handle_auth_code_grant(&state, req).await,
    "refresh_token" => handle_refresh_grant(&state, req).await,
    _ => oauth_error(
      StatusCode::BAD_REQUEST,
      "unsupported_grant_type",
      "use authorization_code or refresh_token",
    ),
  }
}

async fn handle_auth_code_grant(state: &AppState, req: TokenRequestBody) -> Response {
  let Some(code) = req
    .code
    .as_deref()
    .filter(|c| c.starts_with(OAUTH_CODE_PREFIX))
  else {
    return oauth_error(
      StatusCode::BAD_REQUEST,
      "invalid_grant",
      "missing or invalid code",
    );
  };
  let Some(verifier) = req.code_verifier.as_deref() else {
    return oauth_error(
      StatusCode::BAD_REQUEST,
      "invalid_request",
      "code_verifier is required",
    );
  };
  let code_hash = sha256_hex(code);

  let row = match sqlx::query_as::<_, OAuthCodeRow>(
    r#"
      UPDATE mcp_oauth_codes c
      SET used_at = now()
      FROM users u
      WHERE c.code_hash = $1
        AND c.used_at IS NULL
        AND c.expires_at > now()
        AND u.id = c.user_id
        AND u.deleted_at IS NULL
      RETURNING c.client_id, c.client_name, c.redirect_uri, c.code_challenge,
                c.user_id, c.scopes, c.workspace_ids, c.expires_at
    "#,
  )
  .bind(&code_hash)
  .fetch_optional(&state.db)
  .await
  {
    Ok(Some(r)) => r,
    Ok(None) => {
      return oauth_error(
        StatusCode::BAD_REQUEST,
        "invalid_grant",
        "code is invalid or expired",
      );
    }
    Err(_) => {
      return oauth_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "server_error",
        "database error",
      );
    }
  };

  if row.expires_at <= Utc::now() {
    return oauth_error(StatusCode::BAD_REQUEST, "invalid_grant", "code expired");
  }
  if req.client_id.as_deref() != Some(row.client_id.as_str()) {
    return oauth_error(
      StatusCode::BAD_REQUEST,
      "invalid_grant",
      "client_id mismatch",
    );
  }
  if req.redirect_uri.as_deref() != Some(row.redirect_uri.as_str()) {
    return oauth_error(
      StatusCode::BAD_REQUEST,
      "invalid_grant",
      "redirect_uri mismatch",
    );
  }
  if !verify_pkce_s256(verifier, &row.code_challenge) {
    return oauth_error(
      StatusCode::BAD_REQUEST,
      "invalid_grant",
      "PKCE verification failed",
    );
  }

  let access_token = mint_secret(OAT_PREFIX);
  let refresh_token = mint_secret(ORT_PREFIX);
  let now = Utc::now();
  let access_expires_at = now + Duration::seconds(OAUTH_ACCESS_TTL_SECS);
  let refresh_expires_at = now + Duration::days(OAUTH_REFRESH_TTL_DAYS);

  if sqlx::query(
    r#"
      INSERT INTO mcp_oauth_tokens
        (user_id, client_id, client_name, scopes, workspace_ids,
         access_token_hash, refresh_token_hash, access_expires_at, refresh_expires_at)
      VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
    "#,
  )
  .bind(row.user_id)
  .bind(&row.client_id)
  .bind(&row.client_name)
  .bind(&row.scopes)
  .bind(&row.workspace_ids)
  .bind(sha256_hex(&access_token))
  .bind(sha256_hex(&refresh_token))
  .bind(access_expires_at)
  .bind(refresh_expires_at)
  .execute(&state.db)
  .await
  .is_err()
  {
    return oauth_error(
      StatusCode::INTERNAL_SERVER_ERROR,
      "server_error",
      "failed to mint token",
    );
  }

  (
    StatusCode::OK,
    [(header::CACHE_CONTROL, "no-store")],
    Json(OAuthTokenResponse {
      access_token,
      token_type: "Bearer",
      expires_in: OAUTH_ACCESS_TTL_SECS,
      refresh_token,
      scope: row.scopes.join(" "),
    }),
  )
    .into_response()
}

async fn handle_refresh_grant(state: &AppState, req: TokenRequestBody) -> Response {
  let Some(rt) = req
    .refresh_token
    .as_deref()
    .filter(|t| t.starts_with(ORT_PREFIX))
  else {
    return oauth_error(
      StatusCode::BAD_REQUEST,
      "invalid_grant",
      "invalid refresh_token",
    );
  };
  let rt_hash = sha256_hex(rt);
  let new_access = mint_secret(OAT_PREFIX);
  let new_refresh = mint_secret(ORT_PREFIX);
  let now = Utc::now();
  let access_expires_at = now + Duration::seconds(OAUTH_ACCESS_TTL_SECS);
  let refresh_expires_at = now + Duration::days(OAUTH_REFRESH_TTL_DAYS);

  let scopes: Option<Vec<String>> = match sqlx::query_scalar(
    r#"
      UPDATE mcp_oauth_tokens t
      SET access_token_hash = $2,
          refresh_token_hash = $3,
          access_expires_at = $4,
          refresh_expires_at = $5,
          last_used_at = now()
      FROM users u
      WHERE t.refresh_token_hash = $1
        AND t.revoked_at IS NULL
        AND t.refresh_expires_at > now()
        AND u.id = t.user_id
        AND u.deleted_at IS NULL
      RETURNING t.scopes
    "#,
  )
  .bind(&rt_hash)
  .bind(sha256_hex(&new_access))
  .bind(sha256_hex(&new_refresh))
  .bind(access_expires_at)
  .bind(refresh_expires_at)
  .fetch_optional(&state.db)
  .await
  {
    Ok(v) => v,
    Err(_) => {
      return oauth_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "server_error",
        "database error",
      );
    }
  };

  let Some(scopes) = scopes else {
    return oauth_error(
      StatusCode::BAD_REQUEST,
      "invalid_grant",
      "refresh_token is invalid or expired",
    );
  };

  (
    StatusCode::OK,
    [(header::CACHE_CONTROL, "no-store")],
    Json(OAuthTokenResponse {
      access_token: new_access,
      token_type: "Bearer",
      expires_in: OAUTH_ACCESS_TTL_SECS,
      refresh_token: new_refresh,
      scope: scopes.join(" "),
    }),
  )
    .into_response()
}

/// RFC 7009 token revocation (always returns 200 OK even if unknown).
async fn revoke_endpoint(
  State(state): State<AppState>,
  headers: HeaderMap,
  body: Bytes,
) -> ApiResult<StatusCode> {
  let token = if headers
    .get(header::CONTENT_TYPE)
    .and_then(|v| v.to_str().ok())
    .is_some_and(|ct| ct.to_ascii_lowercase().contains("application/json"))
  {
    serde_json::from_slice::<serde_json::Value>(&body)
      .ok()
      .and_then(|v| v.get("token").and_then(|t| t.as_str()).map(str::to_string))
  } else {
    url_form_pairs(&body)
      .into_iter()
      .find(|(k, _)| k == "token")
      .map(|(_, v)| v)
  };
  if let Some(tok) = token.filter(|t| t.starts_with(OAT_PREFIX) || t.starts_with(ORT_PREFIX)) {
    let hash = sha256_hex(&tok);
    let _ = sqlx::query(
      "UPDATE mcp_oauth_tokens SET revoked_at = now() \
       WHERE (access_token_hash = $1 OR refresh_token_hash = $1) AND revoked_at IS NULL",
    )
    .bind(&hash)
    .execute(&state.db)
    .await;
  }
  Ok(StatusCode::OK)
}

/// Minimal `application/x-www-form-urlencoded` parser (handles `+` and `%XX`).
pub(crate) fn url_form_pairs(body: &[u8]) -> Vec<(String, String)> {
  let raw = String::from_utf8_lossy(body);
  raw
    .split('&')
    .filter(|p| !p.is_empty())
    .map(|pair| {
      let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
      (percent_decode_form(k), percent_decode_form(v))
    })
    .collect()
}

fn percent_decode_form(input: &str) -> String {
  let bytes = input.as_bytes();
  let mut out = Vec::with_capacity(bytes.len());
  let mut i = 0;
  while i < bytes.len() {
    match bytes[i] {
      b'+' => {
        out.push(b' ');
        i += 1;
      }
      b'%' if i + 2 < bytes.len() => {
        if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
          out.push((h << 4) | l);
          i += 3;
        } else {
          out.push(b'%');
          i += 1;
        }
      }
      b => {
        out.push(b);
        i += 1;
      }
    }
  }
  String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
  match b {
    b'0'..=b'9' => Some(b - b'0'),
    b'a'..=b'f' => Some(b - b'a' + 10),
    b'A'..=b'F' => Some(b - b'A' + 10),
    _ => None,
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn pkce_s256_verification_matches_rfc7636_vector() {
    // RFC 7636 Appendix B test vector
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    let expected = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
    assert_eq!(pkce_s256_challenge(verifier), expected);
    assert!(verify_pkce_s256(verifier, expected));
    assert!(!verify_pkce_s256(
      "wrong-verifier-with-enough-length-0123456789abcdef",
      expected
    ));
    assert!(!verify_pkce_s256("too-short", expected));
  }

  #[test]
  fn redirect_uri_allows_https_and_loopback_http_only() {
    assert!(validate_redirect_uri("https://chatgpt.com/connector_platform_oauth_redirect").is_ok());
    assert!(validate_redirect_uri("http://127.0.0.1:4312/cb").is_ok());
    assert!(validate_redirect_uri("http://localhost:8080/callback").is_ok());
    assert!(validate_redirect_uri("http://evil.example.com/cb").is_err());
    assert!(validate_redirect_uri("javascript:alert(1)").is_err());
    assert!(validate_redirect_uri("https://example.com/cb#frag").is_err());
  }

  #[test]
  fn url_form_pairs_decodes_spaces_and_utf8() {
    let pairs = url_form_pairs(
      b"grant_type=authorization_code&client_name=Mica+Web%20%E5%AE%A2%E6%88%B7%E7%AB%AF",
    );
    assert_eq!(pairs[0], ("grant_type".into(), "authorization_code".into()));
    assert_eq!(pairs[1], ("client_name".into(), "Mica Web 客户端".into()));
  }

  #[test]
  fn constant_time_eq_handles_equal_mismatch_and_lengths() {
    assert!(constant_time_eq(b"abc123", b"abc123"));
    assert!(!constant_time_eq(b"abc123", b"abc124"));
    assert!(!constant_time_eq(b"abc123", b"abc12"));
  }

  #[test]
  fn parse_token_request_extracts_basic_auth_client_id_fallback() {
    let mut headers = HeaderMap::new();
    headers.insert(
      header::CONTENT_TYPE,
      axum::http::HeaderValue::from_static("application/x-www-form-urlencoded"),
    );
    let basic = base64::engine::general_purpose::STANDARD.encode("gemini%2Bclient:unused-secret");
    headers.insert(
      header::AUTHORIZATION,
      axum::http::HeaderValue::from_str(&format!("Basic {basic}")).unwrap(),
    );
    let body = Bytes::from_static(b"grant_type=authorization_code&code=mica_oac_abc");
    let req = parse_token_request(&headers, &body).unwrap();
    assert_eq!(req.client_id.as_deref(), Some("gemini+client"));

    // Explicit body client_id takes precedence over Basic header.
    let body_with_id =
      Bytes::from_static(b"grant_type=authorization_code&client_id=body-id&code=mica_oac_abc");
    let req2 = parse_token_request(&headers, &body_with_id).unwrap();
    assert_eq!(req2.client_id.as_deref(), Some("body-id"));
  }

  #[test]
  fn build_authorize_return_url_preserves_oauth_params() {
    let q = AuthorizeQuery {
      response_type: "code".into(),
      client_id: "mica_cid_123".into(),
      client_name: Some("Gemini App".into()),
      redirect_uri: "https://gemini.google.com/oauth/callback".into(),
      code_challenge: "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM".into(),
      code_challenge_method: "S256".into(),
      scope: Some("read write".into()),
      state: Some("st-42".into()),
    };
    let target = build_authorize_return_url(&q);
    assert!(target.starts_with("/oauth/authorize?"));
    let parsed = reqwest::Url::parse(&format!("https://mica.local{target}")).unwrap();
    let map: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();
    assert_eq!(
      map.get("client_id").map(String::as_str),
      Some("mica_cid_123")
    );
    assert_eq!(
      map.get("client_name").map(String::as_str),
      Some("Gemini App")
    );
    assert_eq!(
      map.get("redirect_uri").map(String::as_str),
      Some("https://gemini.google.com/oauth/callback")
    );
    assert_eq!(
      map.get("code_challenge_method").map(String::as_str),
      Some("S256")
    );
    assert_eq!(map.get("state").map(String::as_str), Some("st-42"));
  }

  #[tokio::test]
  async fn oauth_login_page_submits_to_oauth_login_without_spa_link_or_scripts() {
    let q = AuthorizeQuery {
      response_type: "code".into(),
      client_id: "mica_cid_999".into(),
      client_name: Some("Gemini".into()),
      redirect_uri: "https://gemini.google.com/oauth/callback".into(),
      code_challenge: "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM".into(),
      code_challenge_method: "S256".into(),
      scope: Some("read write".into()),
      state: Some("s1".into()),
    };
    let resp = render_oauth_login_page(StatusCode::OK, &q, "a@b.com", Some("err"), true);
    assert_eq!(resp.status(), StatusCode::OK);
    let csp = resp
      .headers()
      .get(header::CONTENT_SECURITY_POLICY)
      .unwrap()
      .to_str()
      .unwrap();
    assert!(
      csp.contains("form-action 'self'"),
      "login CSP must allow form POST to self: {csp}"
    );
    assert!(
      !csp.contains("script-src"),
      "login CSP must forbid scripts: {csp}"
    );

    assert!(
      !OAUTH_CONSENT_CSP.contains("form-action"),
      "consent CSP must omit form-action so Chromium allows multi-hop OAuth redirects: {OAUTH_CONSENT_CSP}"
    );
    assert!(!OAUTH_CONSENT_CSP.contains("script-src"));
    assert!(OAUTH_CONSENT_CSP.contains("default-src 'none'"));

    let body = axum::body::to_bytes(resp.into_body(), 1024 * 64)
      .await
      .unwrap();
    let html = String::from_utf8(body.to_vec()).unwrap();
    assert!(html.contains("action='/oauth/login'"));
    assert!(html.contains("name='totp_code'"));
    assert!(html.contains("mica_cid_999"));
    assert!(!html.contains("href='/'"));
    assert!(!html.to_ascii_lowercase().contains("<script"));
  }
}
