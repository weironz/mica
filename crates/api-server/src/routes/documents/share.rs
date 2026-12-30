use std::collections::{BTreeSet, HashMap, HashSet};

use axum::{
  Json,
  body::Bytes,
  extract::{Path, Query, State},
  http::{HeaderMap, HeaderValue, StatusCode, header},
  response::{IntoResponse, Redirect, Response},
};
use base64::Engine as _;
use chrono::{DateTime, Duration, Utc};
use hmac::{Hmac, KeyInit, Mac};
use mica_app_core::{
  AppState, page_links,
  store::{self},
};
use mica_infra::{ApiError, ApiResult, Environment};
use mica_markdown::{SAFE_HTML_CSP, export_html};
use mica_md::compat::export_markdown;
use mica_md::page_link::{fragment, page_id, rewrite_hrefs};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use uuid::Uuid;

use super::export::inline_blob_hrefs;
use super::*;
use crate::routes::auth::{
  constant_time_eq, cookie_value, hash_password, user_id_from_headers, verify_password,
};
use crate::routes::mcp_oauth::url_form_pairs;
use crate::routes::password_reset::escape_html;

type HmacSha256 = Hmac<Sha256>;

const MAX_SHARE_EXPIRY_DAYS: i64 = 3650;
const SHARE_UNLOCK_COOKIE_TTL_SECS: i64 = 7 * 24 * 3600;

// ── Public sharing (page & folder -> `/s/{token}`, `/s/{slug}`, `/s/{id}.md`) ─

#[derive(Debug, Serialize)]
pub struct ShareResponse {
  /// Whether the page or folder currently has an active public link.
  pub(crate) shared: bool,
  /// The share token when shared; the client composes `{origin}/s/{token}`.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) token: Option<String>,
  /// Optional custom short slug (`/s/{slug}`).
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) slug: Option<String>,
  /// True when an access password is configured on this share.
  #[serde(default)]
  pub(crate) has_password: bool,
  /// Optional expiration timestamp (RFC 3339).
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ShareOptionsRequest {
  #[serde(default)]
  pub slug: Option<String>,
  #[serde(default)]
  pub clear_slug: bool,
  #[serde(default)]
  pub password: Option<String>,
  #[serde(default)]
  pub clear_password: bool,
  #[serde(default)]
  pub expires_in_days: Option<i64>,
  #[serde(default)]
  pub clear_expiry: bool,
}

impl ShareResponse {
  fn none() -> Self {
    Self {
      shared: false,
      token: None,
      slug: None,
      has_password: false,
      expires_at: None,
    }
  }

  fn from_doc(share: store::ShareRecord) -> Self {
    Self {
      shared: true,
      token: Some(share.token),
      slug: share.slug,
      has_password: share.password_hash.is_some(),
      expires_at: share.expires_at,
    }
  }

  fn from_folder(share: store::FolderShareRecord) -> Self {
    Self {
      shared: true,
      token: Some(share.token),
      slug: share.slug,
      has_password: share.password_hash.is_some(),
      expires_at: share.expires_at,
    }
  }
}

/// Validate a custom share slug (`[a-z0-9-]`, 3..=64 chars, no leading/trailing
/// hyphen, no reserved prefix).
pub(crate) fn normalize_share_slug(raw: &str) -> ApiResult<String> {
  let slug = raw.trim().to_ascii_lowercase();
  if slug.len() < 3 || slug.len() > 64 {
    return Err(ApiError::BadRequest(
      "share slug must be 3..=64 characters".to_string(),
    ));
  }
  if slug.starts_with('-')
    || slug.ends_with('-')
    || slug.contains("--")
    || !slug
      .bytes()
      .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
  {
    return Err(ApiError::BadRequest(
      "share slug may only contain lowercase letters, digits, and single hyphens".to_string(),
    ));
  }
  if matches!(
    slug.as_str(),
    "api" | "ws" | "mcp" | "oauth" | "admin" | "static" | "assets" | "login" | "settings"
  ) {
    return Err(ApiError::BadRequest(format!(
      "share slug '{slug}' is reserved"
    )));
  }
  Ok(slug)
}

fn share_unlock_cookie_name(share_id: Uuid) -> String {
  format!("mica_su_{}", share_id.simple())
}

fn share_unlock_cookie_value(secret: &str, share_id: Uuid, password_hash: &str) -> String {
  let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
  mac.update(b"mica-share-unlock-v1:");
  mac.update(share_id.as_bytes());
  mac.update(b":");
  mac.update(password_hash.as_bytes());
  base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
}

fn has_valid_share_unlock_cookie(
  state: &AppState,
  headers: &HeaderMap,
  share_id: Uuid,
  password_hash: &str,
) -> bool {
  let name = share_unlock_cookie_name(share_id);
  let Some(val) = cookie_value(headers, &name) else {
    return false;
  };
  let expected = share_unlock_cookie_value(&state.config.jwt_secret, share_id, password_hash);
  constant_time_eq(val.as_bytes(), expected.as_bytes())
}

fn expired_share_response(want_md: bool) -> Response {
  if want_md {
    return (
      StatusCode::GONE,
      [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
      "This share link has expired.",
    )
      .into_response();
  }
  (
    StatusCode::GONE,
    [
      (header::CONTENT_TYPE, "text/html; charset=utf-8"),
      (header::CONTENT_SECURITY_POLICY, SAFE_HTML_CSP),
    ],
    "<!doctype html><html lang='zh-CN'><meta charset=utf-8><title>链接已过期 · Mica</title>\
     <body style='font-family:system-ui,sans-serif;background:#f5f4f0;display:flex;justify-content:center;padding:64px 16px'>\
     <main style='background:#fff;border:1px solid #e4e1da;border-radius:12px;padding:28px;max-width:420px;width:100%;text-align:center'>\
     <h1 style='margin:0 0 8px;font-size:19px'>分享链接已过期</h1>\
     <p style='margin:0;color:#666;font-size:13.5px'>该公开分享链接已超过有效期，请联系文档作者重新分享。</p>\
     </main></body></html>",
  )
    .into_response()
}

fn password_gate_response(lookup_key: &str, bad_password: bool, want_md: bool) -> Response {
  if want_md {
    return (
      StatusCode::UNAUTHORIZED,
      [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
      "This share link is password protected. Unlock it in a browser first.",
    )
      .into_response();
  }
  let err_html = if bad_password {
    "<div style='background:#fef0f0;border:1px solid #f3bcbc;color:#a52424;padding:8px 10px;border-radius:7px;font-size:12.5px;margin-bottom:12px'>访问密码错误，请重试。</div>"
  } else {
    ""
  };
  let html = format!(
    "<!doctype html><html lang='zh-CN'><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'>\
     <title>请输入访问密码 · Mica</title>\
     <body style='font-family:system-ui,sans-serif;background:#f5f4f0;display:flex;justify-content:center;padding:64px 16px'>\
     <main style='background:#fff;border:1px solid #e4e1da;border-radius:14px;padding:26px 24px;max-width:380px;width:100%'>\
     <h1 style='margin:0 0 6px;font-size:18px'>受密码保护的分享页面</h1>\
     <p style='margin:0 0 16px;color:#666;font-size:13px'>请输入作者设置的访问密码以查看内容。</p>\
     {err_html}\
     <form method='POST' action='/s/{}'>\
       <input type='password' name='password' required autofocus placeholder='访问密码' \
              style='width:100%;box-sizing:border-box;height:38px;border:1px solid #d5d2ca;border-radius:8px;padding:0 12px;font-size:14px;margin-bottom:12px' />\
       <button type='submit' style='width:100%;height:38px;border:0;border-radius:8px;background:#5464e8;color:#fff;font-weight:600;cursor:pointer'>解锁查看</button>\
     </form></main></body></html>",
    escape_html(lookup_key),
  );
  // Password form must allow POST back to `'self'` (SAFE_HTML_CSP sets `form-action 'none'`).
  const SHARE_PASSWORD_FORM_CSP: &str =
    "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; base-uri 'none'";
  (
    StatusCode::UNAUTHORIZED,
    [
      (header::CONTENT_TYPE, "text/html; charset=utf-8"),
      (header::CONTENT_SECURITY_POLICY, SHARE_PASSWORD_FORM_CSP),
      (header::CACHE_CONTROL, "no-store"),
    ],
    html,
  )
    .into_response()
}

async fn resolve_share_option_updates(
  db: &sqlx::PgPool,
  exclude_share_id: Option<Uuid>,
  req: &ShareOptionsRequest,
) -> ApiResult<(
  Option<Option<String>>,
  Option<Option<String>>,
  Option<Option<DateTime<Utc>>>,
)> {
  let slug_update = if req.clear_slug {
    Some(None)
  } else if let Some(raw) = req.slug.as_deref() {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
      Some(None)
    } else {
      let normalized = normalize_share_slug(trimmed)?;
      // Enforce cross-table uniqueness between document_shares and folder_shares.
      let conflict_doc: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM document_shares WHERE lower(slug) = lower($1) AND revoked_at IS NULL AND ($2::uuid IS NULL OR id <> $2))",
      )
      .bind(&normalized)
      .bind(exclude_share_id)
      .fetch_one(db)
      .await?;
      let conflict_folder: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM folder_shares WHERE lower(slug) = lower($1) AND revoked_at IS NULL AND ($2::uuid IS NULL OR id <> $2))",
      )
      .bind(&normalized)
      .bind(exclude_share_id)
      .fetch_one(db)
      .await?;
      if conflict_doc || conflict_folder {
        return Err(ApiError::Conflict(
          "custom share slug is already in use".to_string(),
        ));
      }
      Some(Some(normalized))
    }
  } else {
    None
  };

  let password_update = if req.clear_password {
    Some(None)
  } else if let Some(pw) = req.password.as_deref() {
    let trimmed = pw.trim();
    if trimmed.is_empty() {
      None
    } else if trimmed.len() < 4 || trimmed.len() > 128 {
      return Err(ApiError::BadRequest(
        "share password must be 4..=128 characters".to_string(),
      ));
    } else {
      Some(Some(hash_password(trimmed).await?))
    }
  } else {
    None
  };

  let expiry_update = if req.clear_expiry {
    Some(None)
  } else if let Some(days) = req.expires_in_days {
    if !(1..=MAX_SHARE_EXPIRY_DAYS).contains(&days) {
      return Err(ApiError::BadRequest(format!(
        "expires_in_days must be between 1 and {MAX_SHARE_EXPIRY_DAYS}"
      )));
    }
    Some(Some(Utc::now() + Duration::days(days)))
  } else {
    None
  };

  Ok((slug_update, password_update, expiry_update))
}

#[derive(Debug, Default, Deserialize)]
pub struct SharePageQuery {
  /// When viewing a shared folder, open a specific descendant page (`object_id`).
  #[serde(default)]
  pub page: Option<Uuid>,
  /// Folder overview mode: `"cards"` (default) or `"db"` (readonly database table).
  #[serde(default)]
  pub view: Option<String>,
  /// Optional status filter in folder database view.
  #[serde(default)]
  pub status: Option<String>,
  /// Optional `#tag` filter in folder database view.
  #[serde(default)]
  pub tag: Option<String>,
}

/// `GET /api/workspaces/{ws}/documents/{id}/share` — current page share status.
pub async fn get_share(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path((workspace_id, document_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<ShareResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_member(&state.db, workspace_id, user_id).await?;
  ensure_document_in_workspace(&state.db, workspace_id, document_id).await?;
  let share = store::fetch_active_share_for_doc(&state.db, workspace_id, document_id).await?;
  Ok(Json(
    share.map_or_else(ShareResponse::none, ShareResponse::from_doc),
  ))
}

/// `POST …/documents/{id}/share` — publish page (idempotent).
pub async fn create_share(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path((workspace_id, document_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<ShareResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_editor(&state.db, workspace_id, user_id).await?;
  crate::routes::workspaces::ensure_plaintext_workspace(&state.db, workspace_id).await?;
  ensure_document_in_workspace(&state.db, workspace_id, document_id).await?;
  let share = store::create_or_get_share(&state.db, workspace_id, document_id, user_id).await?;
  if let Ok(Some(v)) = fetch_document_view(&state.db, workspace_id, document_id).await {
    crate::routes::notifications::record_workspace_activity(
      &state.db,
      workspace_id,
      user_id,
      "share",
      "page",
      Some(document_id),
      &v.name,
      "开启公开只读分享",
    )
    .await;
  }
  Ok(Json(ShareResponse::from_doc(share)))
}

/// `PATCH …/documents/{id}/share` — configure password, expiry, or custom slug.
pub async fn update_share(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path((workspace_id, document_id)): Path<(Uuid, Uuid)>,
  Json(req): Json<ShareOptionsRequest>,
) -> ApiResult<Json<ShareResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_editor(&state.db, workspace_id, user_id).await?;
  crate::routes::workspaces::ensure_plaintext_workspace(&state.db, workspace_id).await?;
  ensure_document_in_workspace(&state.db, workspace_id, document_id).await?;
  let existing = store::fetch_active_share_for_doc(&state.db, workspace_id, document_id)
    .await?
    .ok_or(ApiError::NotFound)?;
  let (slug, pw, exp) = resolve_share_option_updates(&state.db, Some(existing.id), &req).await?;
  let updated =
    store::update_share_options(&state.db, workspace_id, document_id, slug, pw, exp).await?;
  Ok(Json(ShareResponse::from_doc(updated)))
}

/// `DELETE …/documents/{id}/share` — unpublish page (soft-revoke).
pub async fn delete_share(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path((workspace_id, document_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<ShareResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_editor(&state.db, workspace_id, user_id).await?;
  crate::routes::workspaces::ensure_plaintext_workspace(&state.db, workspace_id).await?;
  ensure_document_in_workspace(&state.db, workspace_id, document_id).await?;
  store::revoke_share(&state.db, workspace_id, document_id).await?;
  Ok(Json(ShareResponse::none()))
}

async fn ensure_live_folder_in_workspace(
  db: &sqlx::PgPool,
  workspace_id: Uuid,
  view_id: Uuid,
) -> ApiResult<View> {
  let row: Option<View> = sqlx::query_as::<_, View>(
    "SELECT id, workspace_id, parent_view_id, object_id, object_type::text AS object_type, name, icon, position, \
            is_deleted, created_by, created_at, updated_at, encrypted_meta \
     FROM views \
     WHERE id = $1 AND workspace_id = $2 AND object_type = 'folder'::object_type AND is_deleted = false",
  )
  .bind(view_id)
  .bind(workspace_id)
  .fetch_optional(db)
  .await?;
  row.ok_or(ApiError::NotFound)
}

/// `GET /api/workspaces/{ws}/views/{view_id}/share` — current folder share status.
pub async fn get_folder_share(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path((workspace_id, view_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<ShareResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_member(&state.db, workspace_id, user_id).await?;
  ensure_live_folder_in_workspace(&state.db, workspace_id, view_id).await?;
  let share = store::fetch_active_folder_share(&state.db, workspace_id, view_id).await?;
  Ok(Json(share.map_or_else(
    ShareResponse::none,
    ShareResponse::from_folder,
  )))
}

/// `POST /api/workspaces/{ws}/views/{view_id}/share` — publish folder (idempotent).
pub async fn create_folder_share(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path((workspace_id, view_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<ShareResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_editor(&state.db, workspace_id, user_id).await?;
  crate::routes::workspaces::ensure_plaintext_workspace(&state.db, workspace_id).await?;
  let folder = ensure_live_folder_in_workspace(&state.db, workspace_id, view_id).await?;
  let share = store::create_or_get_folder_share(&state.db, workspace_id, view_id, user_id).await?;
  crate::routes::notifications::record_workspace_activity(
    &state.db,
    workspace_id,
    user_id,
    "share",
    "folder",
    Some(view_id),
    &folder.name,
    "开启文件夹公开只读分享",
  )
  .await;
  Ok(Json(ShareResponse::from_folder(share)))
}

/// `PATCH /api/workspaces/{ws}/views/{view_id}/share` — configure folder share options.
pub async fn update_folder_share(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path((workspace_id, view_id)): Path<(Uuid, Uuid)>,
  Json(req): Json<ShareOptionsRequest>,
) -> ApiResult<Json<ShareResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_editor(&state.db, workspace_id, user_id).await?;
  crate::routes::workspaces::ensure_plaintext_workspace(&state.db, workspace_id).await?;
  ensure_live_folder_in_workspace(&state.db, workspace_id, view_id).await?;
  let existing = store::fetch_active_folder_share(&state.db, workspace_id, view_id)
    .await?
    .ok_or(ApiError::NotFound)?;
  let (slug, pw, exp) = resolve_share_option_updates(&state.db, Some(existing.id), &req).await?;
  let updated =
    store::update_folder_share_options(&state.db, workspace_id, view_id, slug, pw, exp).await?;
  Ok(Json(ShareResponse::from_folder(updated)))
}

/// `DELETE /api/workspaces/{ws}/views/{view_id}/share` — unpublish folder.
pub async fn delete_folder_share(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path((workspace_id, view_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<ShareResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_editor(&state.db, workspace_id, user_id).await?;
  crate::routes::workspaces::ensure_plaintext_workspace(&state.db, workspace_id).await?;
  ensure_live_folder_in_workspace(&state.db, workspace_id, view_id).await?;
  store::revoke_folder_share(&state.db, workspace_id, view_id).await?;
  Ok(Json(ShareResponse::none()))
}

fn share_html_response(html: String) -> Response {
  (
    [
      (header::CONTENT_TYPE, "text/html; charset=utf-8"),
      // Server-rendered static HTML under the strict SAFE_HTML_CSP (zero JS, XSS-proof).
      (header::CONTENT_SECURITY_POLICY, SAFE_HTML_CSP),
    ],
    html,
  )
    .into_response()
}

/// `POST /s/{token}` — verify password for a password-protected page or folder
/// share and set an `HttpOnly` unlock cookie.
pub async fn unlock_share_page(
  State(state): State<AppState>,
  Path(token): Path<String>,
  body: Bytes,
) -> Response {
  let lookup = token.strip_suffix(".md").unwrap_or(token.as_str());
  let password = url_form_pairs(&body)
    .into_iter()
    .find(|(k, _)| k == "password")
    .map(|(_, v)| v)
    .unwrap_or_default();

  let target: Option<(Uuid, Option<String>, Option<DateTime<Utc>>)> =
    if let Ok(Some(share)) = store::fetch_share_by_token(&state.db, lookup).await {
      Some((share.id, share.password_hash, share.expires_at))
    } else if let Ok(Some(fshare)) = store::fetch_folder_share_by_token(&state.db, lookup).await {
      Some((fshare.id, fshare.password_hash, fshare.expires_at))
    } else {
      None
    };

  let Some((share_id, pw_hash, expires_at)) = target else {
    return (StatusCode::NOT_FOUND, "Not found").into_response();
  };
  if expires_at.is_some_and(|e| e <= Utc::now()) {
    return expired_share_response(false);
  }
  let Some(pw_hash) = pw_hash else {
    return Redirect::to(&format!("/s/{lookup}")).into_response();
  };
  if verify_password(&password, &pw_hash).await.is_err() {
    return password_gate_response(lookup, true, false);
  }
  let cookie_name = share_unlock_cookie_name(share_id);
  let cookie_val = share_unlock_cookie_value(&state.config.jwt_secret, share_id, &pw_hash);
  let secure = if state.config.environment == Environment::Production {
    "; Secure"
  } else {
    ""
  };
  let raw_cookie = format!(
    "{cookie_name}={cookie_val}; Max-Age={SHARE_UNLOCK_COOKIE_TTL_SECS}; Path=/s/; HttpOnly; SameSite=Lax{secure}"
  );
  let mut resp = Redirect::to(&format!("/s/{lookup}")).into_response();
  if let Ok(hv) = HeaderValue::from_str(&raw_cookie) {
    resp.headers_mut().append(header::SET_COOKIE, hv);
  }
  resp
}

fn share_markdown_response(title: &str, markdown: String) -> Response {
  let full = format!("# {title}\n\n{markdown}");
  (
    [
      (header::CONTENT_TYPE, "text/markdown; charset=utf-8"),
      (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ],
    full,
  )
    .into_response()
}

/// `GET /s/{token}` (and `/s/{slug}`, `/s/{token}.md`, `/s/{slug}.md`) — public
/// read-only page OR folder (with password gate, expiration 410, and raw `.md`).
pub async fn public_share_page(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(token): Path<String>,
  Query(query): Query<SharePageQuery>,
) -> Response {
  let (lookup, want_md) = match token.strip_suffix(".md") {
    Some(base) => (base.to_string(), true),
    None => (token.clone(), false),
  };
  let not_found = || {
    (
      axum::http::StatusCode::NOT_FOUND,
      [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
      "<!doctype html><meta charset=utf-8><title>Not found</title><p>This page is not available.</p>",
    )
      .into_response()
  };

  // 1. Single document share?
  if let Ok(Some(share)) = store::fetch_share_by_token(&state.db, &lookup).await {
    if share.expires_at.is_some_and(|e| e <= Utc::now()) {
      return expired_share_response(want_md);
    }
    if let Some(ref pw_hash) = share.password_hash
      && !has_valid_share_unlock_cookie(&state, &headers, share.id, pw_hash)
    {
      return password_gate_response(&lookup, false, want_md);
    }
    let Ok(Some(view)) =
      fetch_document_view(&state.db, share.workspace_id, share.document_id).await
    else {
      return not_found();
    };
    let Ok(Some(mut payload)) = store::current_payload(&state.db, share.document_id).await else {
      return not_found();
    };
    inline_blob_hrefs(&mut payload.blocks, share.workspace_id);
    page_links::write_out_addresses(&state.config.app_base_url, &mut payload);
    if want_md {
      let Ok(md) = export_markdown(&payload) else {
        return not_found();
      };
      return share_markdown_response(&view.name, md);
    }
    let Ok(body) = export_html(&payload) else {
      return not_found();
    };
    let html = render_share_shell(&view.name, &body, share.allow_indexing);
    return share_html_response(html);
  }

  // 2. Folder share?
  let Ok(Some(fshare)) = store::fetch_folder_share_by_token(&state.db, &lookup).await else {
    return not_found();
  };
  if fshare.expires_at.is_some_and(|e| e <= Utc::now()) {
    return expired_share_response(want_md);
  }
  if let Some(ref pw_hash) = fshare.password_hash
    && !has_valid_share_unlock_cookie(&state, &headers, fshare.id, pw_hash)
  {
    return password_gate_response(&lookup, false, want_md);
  }
  let Ok(all_views) = sqlx::query_as::<_, View>(
    "SELECT id, workspace_id, parent_view_id, object_id, object_type::text AS object_type, name, icon, position, \
            is_deleted, created_by, created_at, updated_at, encrypted_meta \
     FROM views \
     WHERE workspace_id = $1 AND is_deleted = false \
     ORDER BY position ASC, created_at ASC",
  )
  .bind(fshare.workspace_id)
  .fetch_all(&state.db)
  .await
  else {
    return not_found();
  };

  let Some(root_folder) = all_views
    .iter()
    .find(|v| v.id == fshare.view_id && v.object_type == "folder")
  else {
    return not_found();
  };

  let subtree = collect_shared_subtree(&all_views, root_folder.id);
  let subtree_pages: Vec<&View> = subtree
    .iter()
    .copied()
    .filter(|v| v.object_type != "folder")
    .collect();

  // Reading a specific subpage inside the shared folder?
  if let Some(target_doc_id) = query.page {
    let Some(page_view) = subtree_pages
      .iter()
      .copied()
      .find(|v| v.object_id == target_doc_id)
    else {
      // Strictly refuse pages outside the shared folder subtree.
      return not_found();
    };
    let Ok(Some(mut payload)) = store::current_payload(&state.db, page_view.object_id).await else {
      return not_found();
    };
    inline_blob_hrefs(&mut payload.blocks, fshare.workspace_id);
    // Links between pages of the folder stay inside the share.
    let ext = if want_md { ".md" } else { "" };
    for block in &mut payload.blocks {
      rewrite_hrefs(&mut block.data, |href| {
        let id: Uuid = page_id(href)?.parse().ok()?;
        let page = subtree_pages.iter().find(|page| page.id == id)?;
        let page = page.object_id;
        Some(format!("/s/{lookup}{ext}?page={page}{}", fragment(href)))
      });
    }
    page_links::write_out_addresses(&state.config.app_base_url, &mut payload);
    if want_md {
      let Ok(md) = export_markdown(&payload) else {
        return not_found();
      };
      return share_markdown_response(&page_view.name, md);
    }
    let Ok(body) = export_html(&payload) else {
      return not_found();
    };
    let html = render_folder_share_page(
      &lookup,
      root_folder,
      &subtree,
      Some((page_view, &body)),
      &[],
      &query,
      fshare.allow_indexing,
    );
    return share_html_response(html);
  }

  if want_md {
    let mut index_md = String::new();
    for pv in &subtree_pages {
      index_md.push_str(&format!(
        "- [{}](/s/{}.md?page={})\n",
        pv.name, lookup, pv.object_id
      ));
    }
    return share_markdown_response(&root_folder.name, index_md);
  }

  // Folder home: status, tags and dates of every page, for the cards and the
  // read-only database view. Read from the derived column: anyone with the link
  // can ask for this, so it must not decode a folder's worth of page bodies. A
  // page the startup backfill has not reached yet shows without its properties.
  let page_ids: Vec<Uuid> = subtree_pages.iter().map(|pv| pv.object_id).collect();
  let front_matter: HashMap<Uuid, String> = match store::front_matter_of(&state.db, &page_ids).await
  {
    Ok(found) => found,
    Err(error) => {
      tracing::error!(%error, "folder share: reading page properties failed");
      HashMap::new()
    }
  };
  let records: Vec<SharedDbRow> = subtree_pages
    .iter()
    .map(|pv| {
      extract_shared_db_row(
        pv,
        front_matter.get(&pv.object_id).map_or("", String::as_str),
      )
    })
    .collect();

  let html = render_folder_share_page(
    &lookup,
    root_folder,
    &subtree,
    None,
    &records,
    &query,
    fshare.allow_indexing,
  );
  share_html_response(html)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TocEntry {
  level: u8,
  id: String,
  label: String,
}

#[derive(Debug, Clone)]
struct SharedDbRow {
  doc_id: Uuid,
  title: String,
  icon: Option<String>,
  status: String,
  priority: String,
  date: String,
  tags: Vec<String>,
  updated_label: String,
}

fn extract_shared_db_row(view: &View, front_matter: &str) -> SharedDbRow {
  let mut status = String::new();
  let mut priority = String::new();
  let mut date = String::new();
  let mut tags: Vec<String> = Vec::new();
  for prop in mica_md::properties::parse_properties(front_matter) {
    let key = prop.key.to_lowercase();
    match (key.as_str(), prop.value) {
      ("status" | "状态", mica_md::properties::PropertyValue::Text(s)) => status = s,
      ("priority" | "优先级", mica_md::properties::PropertyValue::Text(s)) => priority = s,
      ("date" | "日期", mica_md::properties::PropertyValue::Date(s))
      | ("date" | "日期", mica_md::properties::PropertyValue::Text(s)) => date = s,
      ("tags" | "标签", mica_md::properties::PropertyValue::List(list)) => {
        for t in list {
          let clean = t.trim().trim_start_matches('#');
          if !clean.is_empty() && !tags.iter().any(|x| x.eq_ignore_ascii_case(clean)) {
            tags.push(clean.to_string());
          }
        }
      }
      _ => {}
    }
  }
  SharedDbRow {
    doc_id: view.object_id,
    title: if view.name.trim().is_empty() {
      "未命名".to_string()
    } else {
      view.name.clone()
    },
    icon: view.icon.clone(),
    status,
    priority,
    date,
    tags,
    updated_label: view.updated_at.format("%Y-%m-%d").to_string(),
  }
}

/// Strictly collect all non-deleted descendants of `root_folder_id` (excluding root itself).
fn collect_shared_subtree(all_views: &[View], root_folder_id: Uuid) -> Vec<&View> {
  let mut allowed_parents: HashSet<Uuid> = HashSet::new();
  allowed_parents.insert(root_folder_id);
  let mut changed = true;
  while changed {
    changed = false;
    for v in all_views {
      if v.object_type == "folder"
        && !v.is_deleted
        && v
          .parent_view_id
          .is_some_and(|p| allowed_parents.contains(&p))
        && allowed_parents.insert(v.id)
      {
        changed = true;
      }
    }
  }
  all_views
    .iter()
    .filter(|v| {
      !v.is_deleted
        && v
          .parent_view_id
          .is_some_and(|p| allowed_parents.contains(&p))
    })
    .collect()
}

/// Inject deterministic `id="sec-N"` anchors onto `<h1>`..`<h6>` elements and
/// return the rewritten HTML plus extracted right-side TOC outline entries.
fn inject_heading_anchors_and_toc(body_html: &str) -> (String, Vec<TocEntry>) {
  let mut out = String::with_capacity(body_html.len() + 128);
  let mut toc = Vec::new();
  let bytes = body_html.as_bytes();
  let mut cursor = 0usize;
  let mut idx = 0usize;

  while cursor < bytes.len() {
    let Some(rel_lt) = body_html[cursor..].find('<') else {
      out.push_str(&body_html[cursor..]);
      break;
    };
    let lt = cursor + rel_lt;
    out.push_str(&body_html[cursor..lt]);

    if lt + 3 < bytes.len()
      && (bytes[lt + 1] == b'h' || bytes[lt + 1] == b'H')
      && (b'1'..=b'6').contains(&bytes[lt + 2])
      && matches!(bytes[lt + 3], b'>' | b' ' | b'\t' | b'\n')
      && let Some(rel_gt) = body_html[lt..].find('>')
    {
      let open_end = lt + rel_gt + 1;
      let level = bytes[lt + 2] - b'0';
      let close_tag = format!("</h{level}>");
      if let Some(rel_close) = body_html[open_end..].find(&close_tag) {
        let close_start = open_end + rel_close;
        let inner = &body_html[open_end..close_start];
        let label = strip_html_tags(inner).trim().to_string();
        let open_slice = &body_html[lt..open_end];
        let sec_id = format!("sec-{idx}");
        if !label.is_empty() {
          toc.push(TocEntry {
            level,
            id: sec_id.clone(),
            label,
          });
        }
        if open_slice.contains("id=") {
          out.push_str(open_slice);
        } else {
          out.push_str(&body_html[lt..lt + 3]);
          out.push_str(&format!(" id=\"{sec_id}\""));
          out.push_str(&body_html[lt + 3..open_end]);
        }
        out.push_str(inner);
        out.push_str(&close_tag);
        idx += 1;
        cursor = close_start + close_tag.len();
        continue;
      }
    }

    out.push('<');
    cursor = lt + 1;
  }

  (out, toc)
}

fn strip_html_tags(raw: &str) -> String {
  let mut out = String::with_capacity(raw.len());
  let mut in_tag = false;
  for ch in raw.chars() {
    match ch {
      '<' => in_tag = true,
      '>' => in_tag = false,
      _ if !in_tag => out.push(ch),
      _ => {}
    }
  }
  // `&amp;` last, or a heading that spells out `&lt;` is unescaped twice.
  out
    .replace("&lt;", "<")
    .replace("&gt;", ">")
    .replace("&quot;", "\"")
    .replace("&#39;", "'")
    .replace("&amp;", "&")
}

fn render_toc_aside(toc: &[TocEntry]) -> String {
  if toc.is_empty() {
    return String::new();
  }
  let mut html = String::from(
    "<aside class=\"mica-toc\" aria-label=\"目录\"><div class=\"mica-toc-title\">目录</div><nav>",
  );
  for item in toc {
    let indent = ((item.level.saturating_sub(1)) as u32) * 12;
    html.push_str(&format!(
      "<a class=\"mica-toc-link\" style=\"padding-left:{indent}px\" href=\"#{}\">{}</a>",
      escape_html_min(&item.id),
      escape_html_min(&item.label),
    ));
  }
  html.push_str("</nav></aside>");
  html
}

fn render_tree_branch(
  token: &str,
  parent_id: Uuid,
  children_by_parent: &HashMap<Uuid, Vec<&View>>,
  active_doc_id: Option<Uuid>,
) -> String {
  let Some(children) = children_by_parent.get(&parent_id) else {
    return String::new();
  };
  let mut html = String::from("<ul class=\"mica-tree-list\">");
  for child in children {
    let name = if child.name.trim().is_empty() {
      "未命名"
    } else {
      child.name.as_str()
    };
    let icon = child
      .icon
      .as_deref()
      .filter(|s| !s.trim().is_empty())
      .unwrap_or(if child.object_type == "folder" {
        "📁"
      } else {
        "📄"
      });
    if child.object_type == "folder" {
      let nested = render_tree_branch(token, child.id, children_by_parent, active_doc_id);
      html.push_str(&format!(
        "<li><details open><summary class=\"mica-tree-folder\"><span>{}</span> {}</summary>{}</details></li>",
        escape_html_min(icon),
        escape_html_min(name),
        nested,
      ));
    } else {
      let active_cls = if active_doc_id == Some(child.object_id) {
        " mica-tree-active"
      } else {
        ""
      };
      html.push_str(&format!(
        "<li><a class=\"mica-tree-page{active_cls}\" href=\"/s/{}?page={}\"><span>{}</span> {}</a></li>",
        escape_html_min(token),
        child.object_id,
        escape_html_min(icon),
        escape_html_min(name),
      ));
    }
  }
  html.push_str("</ul>");
  html
}

fn render_folder_overview_body(
  token: &str,
  root_folder: &View,
  records: &[SharedDbRow],
  query: &SharePageQuery,
) -> String {
  let is_db = query.view.as_deref() == Some("db");
  let active_status = query
    .status
    .as_deref()
    .map(str::trim)
    .filter(|s| !s.is_empty());
  let active_tag = query
    .tag
    .as_deref()
    .map(str::trim)
    .filter(|s| !s.is_empty());

  let mut all_statuses: BTreeSet<String> = BTreeSet::new();
  let mut all_tags: BTreeSet<String> = BTreeSet::new();
  for r in records {
    if !r.status.is_empty() {
      all_statuses.insert(r.status.clone());
    }
    for t in &r.tags {
      all_tags.insert(t.clone());
    }
  }

  let filtered: Vec<&SharedDbRow> = records
    .iter()
    .filter(|r| {
      let st_ok = active_status.is_none_or(|s| r.status == s);
      let tg_ok = active_tag.is_none_or(|t| r.tags.iter().any(|x| x.eq_ignore_ascii_case(t)));
      st_ok && tg_ok
    })
    .collect();

  let tok = escape_html_min(token);
  let folder_title = escape_html_min(if root_folder.name.trim().is_empty() {
    "共享文件夹"
  } else {
    &root_folder.name
  });

  let mut html = format!(
    "<div class=\"mica-folder-head\"><h1>📁 {folder_title}</h1>\
     <div class=\"mica-view-switch\">\
     <a class=\"mica-pill{}\" href=\"/s/{tok}\">卡片概览</a>\
     <a class=\"mica-pill{}\" href=\"/s/{tok}?view=db\">数据库视图</a>\
     </div></div>",
    if !is_db { " mica-pill-active" } else { "" },
    if is_db { " mica-pill-active" } else { "" },
  );

  if is_db && (!all_statuses.is_empty() || !all_tags.is_empty()) {
    html.push_str("<div class=\"mica-filter-bar\">");
    html.push_str(&format!(
      "<a class=\"mica-pill{}\" href=\"/s/{tok}?view=db\">全部 ({})</a>",
      if active_status.is_none() && active_tag.is_none() {
        " mica-pill-active"
      } else {
        ""
      },
      records.len()
    ));
    for st in &all_statuses {
      let act = active_status == Some(st.as_str());
      html.push_str(&format!(
        "<a class=\"mica-pill{}\" href=\"/s/{tok}?view=db&amp;status={}\">状态: {}</a>",
        if act { " mica-pill-active" } else { "" },
        url_encode_param(st),
        escape_html_min(st),
      ));
    }
    for tg in &all_tags {
      let act = active_tag.is_some_and(|a| a.eq_ignore_ascii_case(tg));
      html.push_str(&format!(
        "<a class=\"mica-pill{}\" href=\"/s/{tok}?view=db&amp;tag={}\">#{}</a>",
        if act { " mica-pill-active" } else { "" },
        url_encode_param(tg),
        escape_html_min(tg),
      ));
    }
    html.push_str("</div>");
  }

  if filtered.is_empty() {
    html.push_str("<p class=\"mica-empty\">当前筛选条件下暂无可展示页面。</p>");
    return html;
  }

  if is_db {
    html.push_str(
      "<div class=\"mica-db-wrap\"><table class=\"mica-db-table\">\
       <thead><tr><th>标题</th><th>状态</th><th>优先级</th><th>日期</th><th>标签</th><th>更新</th></tr></thead><tbody>",
    );
    for r in filtered {
      let icon = r
        .icon
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("📄");
      let tags_html: String = r
        .tags
        .iter()
        .map(|t| format!("<span class=\"mica-tag\">#{}</span>", escape_html_min(t)))
        .collect::<Vec<_>>()
        .join(" ");
      let status_html = if r.status.is_empty() {
        "—".to_string()
      } else {
        format!(
          "<span class=\"mica-status\">{}</span>",
          escape_html_min(&r.status)
        )
      };
      html.push_str(&format!(
        "<tr><td><a href=\"/s/{tok}?page={}\">{} {}</a></td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
        r.doc_id,
        escape_html_min(icon),
        escape_html_min(&r.title),
        status_html,
        escape_html_min(if r.priority.is_empty() { "—" } else { &r.priority }),
        escape_html_min(if r.date.is_empty() { "—" } else { &r.date }),
        if tags_html.is_empty() { "—".to_string() } else { tags_html },
        escape_html_min(&r.updated_label),
      ));
    }
    html.push_str("</tbody></table></div>");
  } else {
    html.push_str("<div class=\"mica-card-grid\">");
    for r in filtered {
      let icon = r
        .icon
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("📄");
      let meta = if !r.status.is_empty() {
        format!(
          "<span class=\"mica-status\">{}</span>",
          escape_html_min(&r.status)
        )
      } else {
        format!(
          "<span class=\"mica-meta-date\">{}</span>",
          escape_html_min(&r.updated_label)
        )
      };
      let tags_html: String = r
        .tags
        .iter()
        .take(3)
        .map(|t| format!("<span class=\"mica-tag\">#{}</span>", escape_html_min(t)))
        .collect::<Vec<_>>()
        .join(" ");
      html.push_str(&format!(
        "<a class=\"mica-card\" href=\"/s/{tok}?page={}\">\
         <div class=\"mica-card-title\">{} {}</div>\
         <div class=\"mica-card-meta\">{meta} {tags_html}</div></a>",
        r.doc_id,
        escape_html_min(icon),
        escape_html_min(&r.title),
      ));
    }
    html.push_str("</div>");
  }
  html
}

fn render_folder_share_page(
  token: &str,
  root_folder: &View,
  subtree: &[&View],
  active_page: Option<(&View, &str)>,
  records: &[SharedDbRow],
  query: &SharePageQuery,
  allow_indexing: bool,
) -> String {
  let mut by_parent: HashMap<Uuid, Vec<&View>> = HashMap::new();
  for v in subtree {
    if let Some(pid) = v.parent_view_id {
      by_parent.entry(pid).or_default().push(*v);
    }
  }
  let active_doc_id = active_page.map(|(v, _)| v.object_id);
  let tree_html = render_tree_branch(token, root_folder.id, &by_parent, active_doc_id);
  let tok = escape_html_min(token);
  let folder_name = escape_html_min(if root_folder.name.trim().is_empty() {
    "共享文件夹"
  } else {
    &root_folder.name
  });

  let (page_title, main_html, toc_html) = match active_page {
    Some((pv, body_html)) => {
      let (anchored, toc) = inject_heading_anchors_and_toc(body_html);
      let ptitle = if pv.name.trim().is_empty() {
        "未命名".to_string()
      } else {
        pv.name.clone()
      };
      let body = format!(
        "<div class=\"mica-crumb\"><a href=\"/s/{tok}\">📁 {folder_name}</a> / <span>{}</span></div>\
         <h1>{}</h1>\n{anchored}",
        escape_html_min(&ptitle),
        escape_html_min(&ptitle),
      );
      (
        format!("{ptitle} · {}", root_folder.name),
        body,
        render_toc_aside(&toc),
      )
    }
    None => (
      root_folder.name.clone(),
      render_folder_overview_body(token, root_folder, records, query),
      String::new(),
    ),
  };

  let robots = if allow_indexing {
    ""
  } else {
    "<meta name=\"robots\" content=\"noindex\">"
  };
  let css = mica_markdown::static_page_css(SHARE_WIDTH_PX);
  let extra_css = SHARE_EXTRA_CSS;
  let safe_title = escape_html_min(&page_title);

  format!(
    "<!doctype html>\n<html lang=\"zh\">\n<head>\n<meta charset=\"utf-8\">\n\
     <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
     {robots}\n<title>{safe_title}</title>\n<style>\n{css}\n{extra_css}\n</style>\n</head>\n\
     <body class=\"mica-shell-body\">\n\
     <div class=\"mica-folder-layout\">\n\
       <aside class=\"mica-tree\" aria-label=\"文件夹目录\">\n\
         <div class=\"mica-tree-head\">\n\
           <a class=\"mica-tree-root\" href=\"/s/{tok}\">📁 {folder_name}</a>\n\
           <a class=\"mica-tree-db-link\" href=\"/s/{tok}?view=db\">数据库</a>\n\
         </div>\n\
         {tree_html}\n\
       </aside>\n\
       <main class=\"mica-share-main\">\n{main_html}\n\
         <div class=\"mica-footer\">用 Mica 制作 · 公开只读分享</div>\n\
       </main>\n\
       {toc_html}\n\
     </div>\n</body>\n</html>\n"
  )
}

/// Wrap a single shared page with the export stylesheet + sticky right-side TOC outline.
fn render_share_shell(title: &str, body_html: &str, allow_indexing: bool) -> String {
  let safe_title = escape_html_min(title);
  let robots = if allow_indexing {
    ""
  } else {
    "<meta name=\"robots\" content=\"noindex\">"
  };
  let (anchored_body, toc) = inject_heading_anchors_and_toc(body_html);
  let toc_html = render_toc_aside(&toc);
  let css = mica_markdown::static_page_css(SHARE_WIDTH_PX);
  let extra_css = SHARE_EXTRA_CSS;

  if toc.is_empty() {
    return format!(
      "<!doctype html>\n<html lang=\"zh\">\n<head>\n<meta charset=\"utf-8\">\n\
       <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
       {robots}\n<title>{safe_title}</title>\n<style>\n{css}\n{extra_css}\n</style>\n</head>\n<body>\n\
       <h1>{safe_title}</h1>\n{anchored_body}\n\
       <div class=\"mica-footer\">用 Mica 制作</div>\n</body>\n</html>\n"
    );
  }

  format!(
    "<!doctype html>\n<html lang=\"zh\">\n<head>\n<meta charset=\"utf-8\">\n\
     <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
     {robots}\n<title>{safe_title}</title>\n<style>\n{css}\n{extra_css}\n</style>\n</head>\n\
     <body class=\"mica-shell-body\">\n\
     <div class=\"mica-page-layout\">\n\
       <main class=\"mica-share-main\">\n\
         <h1>{safe_title}</h1>\n{anchored_body}\n\
         <div class=\"mica-footer\">用 Mica 制作</div>\n\
       </main>\n\
       {toc_html}\n\
     </div>\n</body>\n</html>\n"
  )
}

const SHARE_WIDTH_PX: u32 = 1160;

const SHARE_EXTRA_CSS: &str = "\
.mica-footer{margin-top:3rem;padding-top:1rem;border-top:1px solid #eaeef2;color:#8c959f;font-size:.85rem;}\
.mica-shell-body{max-width:none;padding:0;margin:0;}\
.mica-page-layout{display:flex;justify-content:center;gap:2.5rem;max-width:1380px;margin:0 auto;padding:2.5rem 2rem;}\
.mica-folder-layout{display:flex;align-items:flex-start;gap:2rem;max-width:1480px;margin:0 auto;padding:1.5rem 1.5rem 3rem;}\
.mica-share-main{flex:1;min-width:0;max-width:860px;}\
.mica-tree{width:250px;flex-shrink:0;position:sticky;top:1.5rem;max-height:calc(100vh - 3rem);overflow:auto;padding-right:1rem;border-right:1px solid #eaeef2;font-size:.9rem;}\
.mica-tree-head{display:flex;align-items:center;justify-content:space-between;gap:.5rem;margin-bottom:.75rem;padding-bottom:.5rem;border-bottom:1px solid #eaeef2;}\
.mica-tree-root{font-weight:600;color:#1f2328;text-decoration:none;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;}\
.mica-tree-db-link{font-size:.75rem;color:#0969da;text-decoration:none;background:#ddf4ff;padding:2px 8px;border-radius:999px;flex-shrink:0;}\
.mica-tree-list{list-style:none;margin:0;padding-left:.85rem;}\
.mica-tree > .mica-tree-list{padding-left:0;}\
.mica-tree-folder{cursor:pointer;padding:4px 6px;border-radius:6px;color:#1f2328;font-weight:500;}\
.mica-tree-page{display:block;padding:4px 8px;border-radius:6px;color:#57606a;text-decoration:none;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;}\
.mica-tree-page:hover{background:#f6f8fa;color:#1f2328;}\
.mica-tree-active{background:#ddf4ff;color:#0969da;font-weight:600;}\
.mica-toc{width:220px;flex-shrink:0;position:sticky;top:2rem;max-height:calc(100vh - 4rem);overflow:auto;padding-left:1rem;border-left:1px solid #eaeef2;font-size:.82rem;}\
.mica-toc-title{font-weight:600;color:#57606a;margin-bottom:.5rem;}\
.mica-toc nav{display:flex;flex-direction:column;gap:4px;}\
.mica-toc-link{color:#57606a;text-decoration:none;line-height:1.4;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;}\
.mica-toc-link:hover{color:#0969da;}\
.mica-crumb{font-size:.85rem;color:#57606a;margin-bottom:.75rem;}\
.mica-crumb a{color:#0969da;text-decoration:none;}\
.mica-folder-head{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:1rem;margin-bottom:1rem;}\
.mica-folder-head h1{margin:0;}\
.mica-view-switch,.mica-filter-bar{display:flex;flex-wrap:wrap;gap:6px;margin-bottom:1rem;}\
.mica-pill{display:inline-block;padding:4px 10px;border-radius:999px;border:1px solid #d0d7de;color:#57606a;text-decoration:none;font-size:.8rem;background:#fff;}\
.mica-pill-active{background:#ddf4ff;border-color:#54aeff;color:#0969da;font-weight:600;}\
.mica-card-grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(220px,1fr));gap:12px;}\
.mica-card{display:block;padding:14px;border:1px solid #d0d7de;border-radius:10px;text-decoration:none;color:inherit;background:#fff;}\
.mica-card:hover{border-color:#0969da;background:#f6f8fa;}\
.mica-card-title{font-weight:600;margin-bottom:8px;color:#1f2328;}\
.mica-card-meta{display:flex;flex-wrap:wrap;gap:6px;align-items:center;font-size:.78rem;color:#57606a;}\
.mica-db-wrap{overflow-x:auto;border:1px solid #d0d7de;border-radius:8px;}\
.mica-db-table{width:100%;border-collapse:collapse;font-size:.88rem;}\
.mica-db-table th,.mica-db-table td{padding:8px 12px;border-bottom:1px solid #eaeef2;text-align:left;}\
.mica-db-table th{background:#f6f8fa;font-weight:600;color:#57606a;}\
.mica-db-table a{color:#0969da;text-decoration:none;font-weight:500;}\
.mica-status{display:inline-block;padding:2px 8px;border-radius:999px;background:#ddf4ff;color:#0969da;font-size:.76rem;font-weight:500;}\
.mica-tag{display:inline-block;padding:1px 7px;border-radius:999px;background:#f6f8fa;border:1px solid #d0d7de;color:#57606a;font-size:.75rem;}\
.mica-empty{color:#8c959f;padding:2rem 0;}\
@media (max-width:1024px){.mica-toc{display:none;}.mica-folder-layout{flex-direction:column;}.mica-tree{width:100%;position:static;max-height:none;border-right:none;border-bottom:1px solid #eaeef2;padding:0 0 1rem;}}";

fn escape_html_min(s: &str) -> String {
  s.replace('&', "&amp;")
    .replace('<', "&lt;")
    .replace('>', "&gt;")
    .replace('"', "&quot;")
}

fn url_encode_param(s: &str) -> String {
  let mut out = String::with_capacity(s.len());
  for b in s.bytes() {
    if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
      out.push(b as char);
    } else {
      out.push_str(&format!("%{b:02X}"));
    }
  }
  out
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn share_page_uses_the_export_stylesheet_and_renders_right_toc() {
    let page = render_share_shell("T", "<h2>概览</h2><p>x</p><h3>细节</h3>", false);
    assert!(page.contains(&mica_markdown::static_page_css(SHARE_WIDTH_PX)));
    for rule in [".markdown-alert-note", ".mermaid svg", "div.math"] {
      assert!(page.contains(rule), "share page lacks {rule}");
    }
    assert!(page.contains("noindex"));
    assert!(page.contains("class=\"mica-toc\""));
    assert!(page.contains("id=\"sec-0\""));
    assert!(page.contains("href=\"#sec-0\""));
    assert!(page.contains("概览"));
    assert!(page.contains("细节"));
    assert!(!render_share_shell("T", "", true).contains("noindex"));
  }

  #[test]
  fn toc_label_unescapes_a_heading_exactly_once() {
    assert_eq!(
      strip_html_tags("<code>&amp;lt;</code> &lt;b&gt; &amp;"),
      "&lt; <b> &"
    );
  }

  #[test]
  fn share_title_is_escaped() {
    let page = render_share_shell("<b>&", "", false);
    assert!(page.contains("<title>&lt;b&gt;&amp;</title>"));
  }

  #[test]
  fn folder_share_renders_directory_tree_and_readonly_database_table_with_filtering() {
    let root_id = Uuid::new_v4();
    let sub_id = Uuid::new_v4();
    let p1_id = Uuid::new_v4();
    let p2_id = Uuid::new_v4();
    let outside_id = Uuid::new_v4();
    let now = chrono::Utc::now();
    let mk = |id, parent, obj_type: &str, name: &str| View {
      id,
      workspace_id: Uuid::nil(),
      parent_view_id: parent,
      object_id: id,
      object_type: obj_type.into(),
      name: name.into(),
      icon: None,
      position: "a0".into(),
      is_deleted: false,
      created_by: Uuid::nil(),
      created_at: now,
      updated_at: now,
      state_bytes: None,
      encrypted_meta: None,
    };
    let all = vec![
      mk(root_id, None, "folder", "项目文档"),
      mk(sub_id, Some(root_id), "folder", "架构设计"),
      mk(p1_id, Some(root_id), "page", "路线图"),
      mk(p2_id, Some(sub_id), "page", "协议说明"),
      mk(outside_id, None, "page", "绝密外部页"),
    ];
    let sub = collect_shared_subtree(&all, root_id);
    assert_eq!(sub.len(), 3);
    assert!(sub.iter().all(|v| v.object_id != outside_id));

    let r1 = extract_shared_db_row(
      &all[2],
      "status: 进行中\npriority: 高\ndate: 2026-12-20\ntags:\n  - 架构\n",
    );
    let r2 = extract_shared_db_row(&all[3], "status: 已完成\npriority: 中\ntags:\n  - 协议\n");
    let q = SharePageQuery {
      page: None,
      view: Some("db".into()),
      status: Some("进行中".into()),
      tag: None,
    };
    let html = render_folder_share_page("tok123", &all[0], &sub, None, &[r1, r2], &q, false);
    assert!(html.contains("class=\"mica-tree\""));
    assert!(html.contains("class=\"mica-db-table\""));
    assert!(html.contains("路线图"));
    assert!(html.contains("#架构"));
    assert!(!html.contains("绝密外部页"));
    // Filtered table omits the `已完成` page from tbody while keeping it in the sidebar tree.
    let tbody = html.split("<tbody>").nth(1).unwrap_or("");
    assert!(tbody.contains("路线图"));
    assert!(!tbody.contains("协议说明"));
  }
}
