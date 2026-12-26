//! Short-lived (15 min) single-file presigned upload & download tickets for
//! Remote MCP clients.
//!
//! Remote agents running over Streamable HTTP `/mcp` have no access to the
//! server's filesystem (`allow_local_files = false`), and we never want to put
//! a long-lived PAT into a shell `curl` command. These tickets let an agent
//! request a 15-minute, single-file, byte-size-bound upload URL or a 15-minute
//! download URL that live-rechecks the issuing PAT/OAuth grant on use.

use axum::{
  Json,
  body::Bytes,
  extract::{Path, State},
  http::{HeaderMap, StatusCode, header},
  response::{IntoResponse, Redirect, Response},
};
use chrono::{DateTime, Duration, Utc};
use mica_app_core::{AppState, store};
use mica_infra::{ApiError, ApiResult};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::routes::auth::{auth_from_headers, mint_secret, sha256_hex};
use crate::routes::documents::{ensure_workspace_editor, ensure_workspace_member};
use crate::routes::files;

/// Maximum upload size allowed via an MCP upload ticket (25 MiB).
pub const MAX_MCP_UPLOAD_BYTES: i64 = 25 * 1024 * 1024;
/// Ticket lifetime (15 minutes).
pub const MCP_TICKET_TTL_MINUTES: i64 = 15;
/// Maximum concurrent active pending upload tickets per user.
pub const MAX_PENDING_UPLOADS_PER_USER: i64 = 10;

pub const MCP_UPLOAD_TOKEN_PREFIX: &str = "mica_mup_";
pub const MCP_DOWNLOAD_TOKEN_PREFIX: &str = "mica_mdl_";

#[derive(Debug, Deserialize)]
pub struct CreateMcpUploadTicketRequest {
  pub file_name: String,
  pub mime_type: String,
  pub byte_size: i64,
}

#[derive(Debug, Serialize)]
pub struct McpUploadTicketResponse {
  pub upload_url: String,
  pub method: &'static str,
  pub content_type: String,
  pub byte_size: i64,
  pub expires_at: DateTime<Utc>,
  pub curl_command: String,
}

#[derive(Debug, Serialize)]
pub struct McpUploadCompletedResponse {
  pub file_id: Uuid,
  pub file_name: String,
  pub mime_type: String,
  pub byte_size: i64,
  pub blob_url: String,
  pub markdown: String,
}

#[derive(Debug, Serialize)]
pub struct McpDownloadTicketResponse {
  pub download_url: String,
  pub file_name: String,
  pub mime_type: String,
  pub byte_size: i64,
  pub expires_at: DateTime<Utc>,
  pub curl_command: String,
}

#[derive(sqlx::FromRow)]
struct PendingUploadRow {
  id: Uuid,
  workspace_id: Uuid,
  user_id: Uuid,
  api_token_id: Option<Uuid>,
  oauth_token_id: Option<Uuid>,
  file_name: String,
  mime_type: String,
  byte_size: i64,
  expires_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct DownloadTicketRow {
  workspace_id: Uuid,
  file_id: Uuid,
  user_id: Uuid,
  api_token_id: Option<Uuid>,
  oauth_token_id: Option<Uuid>,
  expires_at: DateTime<Utc>,
}

pub(crate) fn validate_ticket_upload_params(
  file_name: &str,
  mime_type: &str,
  byte_size: i64,
  storage_max_bytes: i64,
) -> ApiResult<(String, String)> {
  let clean_name = file_name.trim();
  if clean_name.is_empty() || clean_name.len() > 240 || clean_name.contains(['/', '\\', '\0']) {
    return Err(ApiError::BadRequest(
      "file_name must be a valid single-segment filename (1..=240 chars)".to_string(),
    ));
  }
  let clean_mime = mime_type
    .split(';')
    .next()
    .unwrap_or("")
    .trim()
    .to_ascii_lowercase();
  if clean_mime.is_empty() || !clean_mime.contains('/') || clean_mime.len() > 128 {
    return Err(ApiError::BadRequest(
      "mime_type must be a valid MIME type (e.g. image/png)".to_string(),
    ));
  }
  let effective_cap = MAX_MCP_UPLOAD_BYTES.min(storage_max_bytes.max(1));
  if byte_size <= 0 || byte_size > effective_cap {
    return Err(ApiError::BadRequest(format!(
      "byte_size must be between 1 and {effective_cap} bytes"
    )));
  }
  Ok((clean_name.to_string(), clean_mime))
}

fn content_type_matches(header_value: Option<&str>, expected_mime: &str) -> bool {
  let Some(raw) = header_value else {
    return true;
  };
  let base = raw.split(';').next().unwrap_or("").trim();
  base.is_empty()
    || base.eq_ignore_ascii_case(expected_mime)
    || base.eq_ignore_ascii_case("application/octet-stream")
}

/// Live-recheck that the issuing credential (PAT or OAuth grant) and user are
/// still alive and still allowed to access `workspace_id`.
async fn verify_issuing_credential_alive(
  db: &sqlx::PgPool,
  user_id: Uuid,
  workspace_id: Uuid,
  api_token_id: Option<Uuid>,
  oauth_token_id: Option<Uuid>,
) -> ApiResult<()> {
  let user_alive: bool =
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users WHERE id = $1 AND deleted_at IS NULL)")
      .bind(user_id)
      .fetch_one(db)
      .await?;
  if !user_alive {
    return Err(ApiError::Unauthorized);
  }
  if let Some(pat_id) = api_token_id {
    type PatCheckRow = (Option<Vec<Uuid>>, Option<DateTime<Utc>>);
    let row: Option<PatCheckRow> = sqlx::query_as(
      "SELECT workspace_ids, expires_at FROM api_tokens WHERE id = $1 AND user_id = $2",
    )
    .bind(pat_id)
    .bind(user_id)
    .fetch_optional(db)
    .await?;
    let Some((ws_ids, exp)) = row else {
      return Err(ApiError::Unauthorized);
    };
    if exp.is_some_and(|e| e <= Utc::now()) {
      return Err(ApiError::Unauthorized);
    }
    if let Some(allowed) = ws_ids
      && !allowed.contains(&workspace_id)
    {
      return Err(ApiError::Forbidden);
    }
  }
  if let Some(oauth_id) = oauth_token_id {
    let row: Option<(Option<Vec<Uuid>>, DateTime<Utc>)> = sqlx::query_as(
      "SELECT workspace_ids, access_expires_at FROM mcp_oauth_tokens \
       WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL",
    )
    .bind(oauth_id)
    .bind(user_id)
    .fetch_optional(db)
    .await?;
    let Some((ws_ids, exp)) = row else {
      return Err(ApiError::Unauthorized);
    };
    if exp <= Utc::now() {
      return Err(ApiError::Unauthorized);
    }
    if let Some(allowed) = ws_ids
      && !allowed.contains(&workspace_id)
    {
      return Err(ApiError::Forbidden);
    }
  }
  Ok(())
}

/// `POST /api/workspaces/{workspace_id}/files/mcp-upload-ticket`
pub async fn create_upload_ticket(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(workspace_id): Path<Uuid>,
  Json(req): Json<CreateMcpUploadTicketRequest>,
) -> ApiResult<Json<McpUploadTicketResponse>> {
  let auth = auth_from_headers(&state, &headers).await?;
  if !auth.allows_workspace(workspace_id) {
    return Err(ApiError::Forbidden);
  }
  ensure_workspace_editor(&state.db, workspace_id, auth.user_id).await?;
  crate::routes::workspaces::ensure_plaintext_workspace(&state.db, workspace_id).await?;
  let storage = files::storage(&state)?;

  let (file_name, mime_type) = validate_ticket_upload_params(
    &req.file_name,
    &req.mime_type,
    req.byte_size,
    storage.max_upload_bytes,
  )?;

  let pending_count: i64 = sqlx::query_scalar(
    "SELECT count(*) FROM mcp_pending_uploads \
     WHERE user_id = $1 AND state = 'pending' AND expires_at > now()",
  )
  .bind(auth.user_id)
  .fetch_one(&state.db)
  .await?;
  if pending_count >= MAX_PENDING_UPLOADS_PER_USER {
    return Err(ApiError::BadRequest(format!(
      "too many active pending upload tickets (max {MAX_PENDING_UPLOADS_PER_USER}); wait for existing ones to finish or expire"
    )));
  }

  let token = mint_secret(MCP_UPLOAD_TOKEN_PREFIX);
  let token_hash = sha256_hex(&token);
  let expires_at = Utc::now() + Duration::minutes(MCP_TICKET_TTL_MINUTES);

  sqlx::query(
    r#"
      INSERT INTO mcp_pending_uploads
        (token_hash, workspace_id, user_id, api_token_id, oauth_token_id, file_name, mime_type, byte_size, expires_at)
      VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
    "#,
  )
  .bind(&token_hash)
  .bind(workspace_id)
  .bind(auth.user_id)
  .bind(auth.token_id)
  .bind(auth.oauth_token_id)
  .bind(&file_name)
  .bind(&mime_type)
  .bind(req.byte_size)
  .bind(expires_at)
  .execute(&state.db)
  .await?;

  let base = state.config.app_base_url.trim_end_matches('/');
  let upload_url = format!("{base}/api/public/mcp-uploads/{token}");
  let curl_command = format!(
    "curl -fsS -X PUT -H 'Content-Type: {mime_type}' --data-binary @'{file_name}' '{upload_url}'"
  );

  Ok(Json(McpUploadTicketResponse {
    upload_url,
    method: "PUT",
    content_type: mime_type,
    byte_size: req.byte_size,
    expires_at,
    curl_command,
  }))
}

/// `PUT /api/public/mcp-uploads/{token}` — single-use byte-size-bound upload.
pub async fn complete_upload_ticket(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(token): Path<String>,
  body: Bytes,
) -> ApiResult<Json<McpUploadCompletedResponse>> {
  if !token.starts_with(MCP_UPLOAD_TOKEN_PREFIX) {
    return Err(ApiError::NotFound);
  }
  let token_hash = sha256_hex(&token);
  let row = sqlx::query_as::<_, PendingUploadRow>(
    r#"
      SELECT id, workspace_id, user_id, api_token_id, oauth_token_id,
             file_name, mime_type, byte_size, expires_at
      FROM mcp_pending_uploads
      WHERE token_hash = $1 AND state = 'pending'
    "#,
  )
  .bind(&token_hash)
  .fetch_optional(&state.db)
  .await?
  .ok_or(ApiError::NotFound)?;

  if row.expires_at <= Utc::now() {
    let _ = sqlx::query("UPDATE mcp_pending_uploads SET state = 'expired' WHERE id = $1")
      .bind(row.id)
      .execute(&state.db)
      .await;
    return Err(ApiError::BadRequest(
      "upload ticket has expired".to_string(),
    ));
  }

  verify_issuing_credential_alive(
    &state.db,
    row.user_id,
    row.workspace_id,
    row.api_token_id,
    row.oauth_token_id,
  )
  .await?;
  ensure_workspace_editor(&state.db, row.workspace_id, row.user_id).await?;
  crate::routes::workspaces::ensure_plaintext_workspace(&state.db, row.workspace_id).await?;

  if body.len() as i64 != row.byte_size {
    return Err(ApiError::BadRequest(format!(
      "uploaded body size ({}) does not match ticket byte_size ({})",
      body.len(),
      row.byte_size
    )));
  }
  let header_ct = headers
    .get(header::CONTENT_TYPE)
    .and_then(|v| v.to_str().ok());
  if !content_type_matches(header_ct, &row.mime_type) {
    return Err(ApiError::BadRequest(format!(
      "Content-Type mismatch: expected {}",
      row.mime_type
    )));
  }

  // Atomically claim the pending ticket so concurrent PUTs cannot double-upload.
  let claimed = sqlx::query(
    "UPDATE mcp_pending_uploads SET state = 'completed' \
     WHERE id = $1 AND state = 'pending' AND expires_at > now()",
  )
  .bind(row.id)
  .execute(&state.db)
  .await?;
  if claimed.rows_affected() == 0 {
    return Err(ApiError::Conflict(
      "upload ticket was already used or expired".to_string(),
    ));
  }

  let stored = match files::store_bytes(
    &state,
    &crate::http_client::outbound_client(),
    row.workspace_id,
    row.user_id,
    &row.file_name,
    &body,
  )
  .await
  {
    Ok(file) => file,
    Err(err) => {
      // Release ticket on transient storage failure? Better to leave it marked
      // expired so failed/partial uploads cannot be probed repeatedly.
      let _ = sqlx::query("UPDATE mcp_pending_uploads SET state = 'expired' WHERE id = $1")
        .bind(row.id)
        .execute(&state.db)
        .await;
      return Err(err);
    }
  };

  let _ = sqlx::query("UPDATE mcp_pending_uploads SET file_id = $1 WHERE id = $2")
    .bind(stored.id)
    .bind(row.id)
    .execute(&state.db)
    .await;

  let base = state.config.app_base_url.trim_end_matches('/');
  let blob_url = format!(
    "{base}/api/workspaces/{}/files/{}/blob/{}",
    row.workspace_id, stored.id, stored.original_name
  );
  let markdown = if row.mime_type.starts_with("image/") {
    format!("![{}]({blob_url})", stored.original_name)
  } else {
    format!("[{}]({blob_url})", stored.original_name)
  };

  Ok(Json(McpUploadCompletedResponse {
    file_id: stored.id,
    file_name: stored.original_name,
    mime_type: stored.mime_type,
    byte_size: stored.byte_size,
    blob_url,
    markdown,
  }))
}

/// `POST /api/workspaces/{workspace_id}/files/{file_id}/mcp-download-ticket`
pub async fn create_download_ticket(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path((workspace_id, file_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<McpDownloadTicketResponse>> {
  let auth = auth_from_headers(&state, &headers).await?;
  if !auth.allows_workspace(workspace_id) {
    return Err(ApiError::Forbidden);
  }
  ensure_workspace_member(&state.db, workspace_id, auth.user_id).await?;
  crate::routes::workspaces::ensure_plaintext_workspace(&state.db, workspace_id).await?;
  let _ = files::storage(&state)?;

  let file = store::fetch_file(&state.db, workspace_id, file_id)
    .await?
    .ok_or(ApiError::NotFound)?;
  if file.is_encrypted {
    return Err(ApiError::Forbidden);
  }

  let token = mint_secret(MCP_DOWNLOAD_TOKEN_PREFIX);
  let token_hash = sha256_hex(&token);
  let expires_at = Utc::now() + Duration::minutes(MCP_TICKET_TTL_MINUTES);

  sqlx::query(
    r#"
      INSERT INTO mcp_download_tokens
        (token_hash, workspace_id, file_id, user_id, api_token_id, oauth_token_id, expires_at)
      VALUES ($1, $2, $3, $4, $5, $6, $7)
    "#,
  )
  .bind(&token_hash)
  .bind(workspace_id)
  .bind(file_id)
  .bind(auth.user_id)
  .bind(auth.token_id)
  .bind(auth.oauth_token_id)
  .bind(expires_at)
  .execute(&state.db)
  .await?;

  let base = state.config.app_base_url.trim_end_matches('/');
  let download_url = format!("{base}/api/public/mcp-downloads/{token}");
  let curl_command = format!("curl -fsSL -o '{}' '{download_url}'", file.original_name);

  Ok(Json(McpDownloadTicketResponse {
    download_url,
    file_name: file.original_name,
    mime_type: file.mime_type,
    byte_size: file.byte_size,
    expires_at,
    curl_command,
  }))
}

/// `GET /api/public/mcp-downloads/{token}` — 15-min download ticket with live
/// PAT/OAuth revocation & workspace-scope re-check.
pub async fn use_download_ticket(
  State(state): State<AppState>,
  Path(token): Path<String>,
) -> Result<Response, ApiError> {
  if !token.starts_with(MCP_DOWNLOAD_TOKEN_PREFIX) {
    return Err(ApiError::NotFound);
  }
  let token_hash = sha256_hex(&token);
  let row = sqlx::query_as::<_, DownloadTicketRow>(
    r#"
      SELECT workspace_id, file_id, user_id, api_token_id, oauth_token_id, expires_at
      FROM mcp_download_tokens
      WHERE token_hash = $1
    "#,
  )
  .bind(&token_hash)
  .fetch_optional(&state.db)
  .await?
  .ok_or(ApiError::NotFound)?;

  if row.expires_at <= Utc::now() {
    return Ok((StatusCode::GONE, "download ticket has expired").into_response());
  }

  verify_issuing_credential_alive(
    &state.db,
    row.user_id,
    row.workspace_id,
    row.api_token_id,
    row.oauth_token_id,
  )
  .await?;
  ensure_workspace_member(&state.db, row.workspace_id, row.user_id).await?;

  let storage = files::storage(&state)?;
  let file = store::fetch_file(&state.db, row.workspace_id, row.file_id)
    .await?
    .ok_or(ApiError::NotFound)?;
  if file.is_encrypted {
    return Err(ApiError::Forbidden);
  }

  let mut resp = Redirect::temporary(&storage.download_url(&file.object_key)).into_response();
  resp.headers_mut().insert(
    header::CACHE_CONTROL,
    axum::http::HeaderValue::from_static("no-store"),
  );
  Ok(resp)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn upload_ticket_param_validation_enforces_size_and_filename_safety() {
    assert!(
      validate_ticket_upload_params("arch.png", "image/png; charset=utf-8", 1024, 50_000_000)
        .is_ok()
    );
    assert!(validate_ticket_upload_params("../evil.png", "image/png", 1024, 50_000_000).is_err());
    assert!(validate_ticket_upload_params("a/b.png", "image/png", 1024, 50_000_000).is_err());
    assert!(validate_ticket_upload_params("ok.png", "not-a-mime", 1024, 50_000_000).is_err());
    assert!(validate_ticket_upload_params("ok.png", "image/png", 0, 50_000_000).is_err());
    assert!(
      validate_ticket_upload_params(
        "huge.bin",
        "application/octet-stream",
        MAX_MCP_UPLOAD_BYTES + 1,
        100_000_000
      )
      .is_err()
    );
    assert!(validate_ticket_upload_params("ok.png", "image/png", 2048, 1024).is_err());
  }

  #[test]
  fn content_type_matching_accepts_params_and_octet_stream() {
    assert!(content_type_matches(None, "image/png"));
    assert!(content_type_matches(Some("image/png"), "image/png"));
    assert!(content_type_matches(
      Some("IMAGE/PNG; charset=binary"),
      "image/png"
    ));
    assert!(content_type_matches(
      Some("application/octet-stream"),
      "image/png"
    ));
    assert!(!content_type_matches(Some("text/html"), "image/png"));
  }
}
