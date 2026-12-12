//! Cloud HTTP API client & Sans-I/O [`SyncEngine`] coordinator (`CloudConnector`).
//!
//! Uses [`mica_client`] for single-source endpoint URLs and account/sync
//! generation guards ([`ClaimTracker`]), and [`mica_sync`] for the Sans-I/O
//! document synchronization state machine.
//!
//! Transport is unified through [`send_http`]: desktop uses `ureq` on a
//! dedicated worker thread ([`run_blocking`]), and Web (`wasm32`) uses
//! async `window.fetch` with `AbortController` timeouts via [`crate::web_runtime::fetch_request`].

use crate::protocol::{decode_auth, decode_views, decode_workspaces};
use crate::{ApiEndpoints, ClaimTracker, WorldOrigin};
use mica_api_types::{View, Workspace};
use mica_sync::{
  MemoryMirrorStorage, SyncConfig, SyncEffect, SyncEngine, SyncEvent, SyncPhase, SyncStorage,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[cfg(not(target_arch = "wasm32"))]
use std::time::{Duration, Instant};

const HEALTH_TIMEOUT_SECS: u64 = 5;
const LOGIN_TIMEOUT_SECS: u64 = 10;
const API_TIMEOUT_SECS: u64 = 15;
const VIEWS_TIMEOUT_SECS: u64 = 30;
const AI_TIMEOUT_SECS: u64 = 60;

/// Serializable cloud connection & session configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudConfig {
  pub server_url: String,
  pub access_token: Option<String>,
  pub email: Option<String>,
}

/// Result of probing a Mica server's `/api/ready` (or `/api/health`) endpoint.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerProbeMeta {
  pub reachable: bool,
  pub version: Option<String>,
  pub registration_open: Option<bool>,
}

/// Authenticated or newly registered cloud user identity.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudUser {
  pub id: Option<String>,
  pub email: String,
  pub display_name: String,
  pub verified: bool,
  #[serde(default)]
  pub avatar_version: Option<String>,
}

/// Public share link status for a cloud document.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareState {
  pub shared: bool,
  pub token: Option<String>,
  pub url: Option<String>,
}

/// Individual comment message inside a [`CommentThread`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommentItem {
  pub id: String,
  #[serde(default)]
  pub author_id: String,
  #[serde(default)]
  pub author_name: String,
  pub body: String,
  #[serde(default)]
  pub created_at: String,
  #[serde(default)]
  pub edited_at: Option<String>,
}

/// Document comment thread with optional resolved anchor range.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommentThread {
  pub id: String,
  #[serde(default)]
  pub status: String,
  #[serde(default)]
  pub quote: String,
  #[serde(default)]
  pub created_by: String,
  #[serde(default)]
  pub created_at: String,
  #[serde(default)]
  pub resolved: bool,
  #[serde(default)]
  pub resolved_by: Option<String>,
  #[serde(default)]
  pub resolved_at: Option<String>,
  #[serde(default)]
  pub start_block: Option<String>,
  #[serde(default)]
  pub start_offset: Option<u32>,
  #[serde(default)]
  pub end_block: Option<String>,
  #[serde(default)]
  pub end_offset: Option<u32>,
  #[serde(default)]
  pub comments: Vec<CommentItem>,
}

/// Personal Access Token metadata returned by `/api/auth/tokens`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiTokenInfo {
  pub id: String,
  pub name: String,
  pub can_write: bool,
  pub created_at: String,
  pub expires_at: Option<String>,
  pub last_used_at: Option<String>,
}

/// Newly minted Personal Access Token including its one-time plaintext secret.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedApiToken {
  pub info: ApiTokenInfo,
  pub token: String,
}

/// Configured cloud AI provider entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiProviderConfig {
  pub id: String,
  pub name: String,
  pub base_url: String,
  pub protocol: String,
  pub has_key: bool,
  pub key_tail: String,
  pub model: String,
  pub active: bool,
}

/// Workspace member metadata returned by `GET /api/workspaces/{ws}/members`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceMemberInfo {
  pub user_id: String,
  pub email: String,
  pub display_name: String,
  pub role: String,
  pub joined_at: String,
  pub avatar_version: Option<String>,
}

/// Workspace invitation metadata (sent or received).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceInvitationInfo {
  pub id: String,
  pub workspace_id: String,
  pub workspace_name: Option<String>,
  pub email: Option<String>,
  pub role: String,
  pub invited_by: Option<String>,
  pub created_at: String,
}

/// Node in a cloud workspace's page-link graph.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudGraphNode {
  pub view_id: String,
  pub name: String,
  pub degree: i64,
}

/// Directed edge (`source -> target`) in a cloud workspace's page-link graph.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudGraphEdge {
  pub source: String,
  pub target: String,
}

/// Payload returned by `GET /api/workspaces/{ws}/graph`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudGraphPayload {
  pub nodes: Vec<CloudGraphNode>,
  pub edges: Vec<CloudGraphEdge>,
  pub unlinked: i64,
}

/// Metadata returned by image upload / URL import endpoints.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadedFile {
  pub file_id: String,
  pub name: String,
  pub download_url: String,
}

/// Compute lowercase hex SHA-256 of `bytes` (matches server `/files/presign`
/// `content_hash` and desktop CAS filenames).
pub fn sha256_hex(bytes: &[u8]) -> String {
  use sha2::{Digest, Sha256};
  let digest = Sha256::digest(bytes);
  let mut out = String::with_capacity(64);
  for b in digest {
    use std::fmt::Write as _;
    let _ = write!(&mut out, "{b:02x}");
  }
  out
}

/// Build the public user avatar URL `<origin>/api/users/{user_id}/avatar?v={version}`
/// (matching `GET /api/users/{id}/avatar`). Returns `None` when `origin`,
/// `user_id`, or `version` is blank so clients never fetch a guaranteed 404.
pub fn build_avatar_url(origin: &str, user_id: &str, version: Option<&str>) -> Option<String> {
  let base = origin.trim().trim_end_matches('/');
  let uid = user_id.trim();
  let ver = version.map(str::trim).filter(|v| !v.is_empty())?;
  if base.is_empty() || uid.is_empty() {
    return None;
  }
  Some(format!(
    "{base}/api/users/{}/avatar?v={}",
    percent_encode_path_segment(uid),
    percent_encode_path_segment(ver)
  ))
}

/// Build the stable, never-expiring Mica blob URL for `(origin, workspace_id, file_id, name)`.
///
/// Matches server route `GET /api/workspaces/{ws}/files/{file_id}/blob[/{name}]`
/// (`crates/api-server/src/routes/files.rs`): unauthenticated capability URL
/// that 302-redirects to a freshly-signed storage URL on every request.
pub fn build_file_blob_url(
  origin: &str,
  workspace_id: Uuid,
  file_id: &str,
  name: Option<&str>,
) -> String {
  let base = origin.trim().trim_end_matches('/');
  let fid = file_id.trim();
  let clean_name = name.map(str::trim).filter(|s| {
    !s.is_empty() && !s.contains('/') && !s.contains('\\') && !s.contains('?') && !s.contains('#')
  });
  match clean_name {
    Some(n) => format!(
      "{base}/api/workspaces/{workspace_id}/files/{fid}/blob/{}",
      percent_encode_path_segment(n)
    ),
    None => format!("{base}/api/workspaces/{workspace_id}/files/{fid}/blob"),
  }
}

/// Parse a Mica blob link (`<origin>/api/workspaces/<ws>/files/<file_id>/blob[/<name>]`)
/// belonging to `origin`. Used so pasting a Mica blob link from the same
/// workspace reuses its `file_id` instead of re-uploading duplicate bytes.
pub fn parse_mica_blob_link(url: &str, origin: &str) -> Option<(Uuid, String, Option<String>)> {
  let base = origin.trim().trim_end_matches('/');
  if base.is_empty() {
    return None;
  }
  let stripped = url.trim().strip_prefix(base)?;
  let path = stripped.split(['?', '#']).next()?;
  let rest = path.strip_prefix("/api/workspaces/")?;
  let mut parts = rest.split('/');
  let ws = Uuid::parse_str(parts.next()?).ok()?;
  if parts.next()? != "files" {
    return None;
  }
  let file_id = parts.next()?.trim();
  if file_id.is_empty() || Uuid::parse_str(file_id).is_err() {
    return None;
  }
  if parts.next()? != "blob" {
    return None;
  }
  let name = parts
    .next()
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_owned);
  Some((ws, file_id.to_owned(), name))
}

fn percent_encode_path_segment(seg: &str) -> String {
  let mut out = String::with_capacity(seg.len());
  for &b in seg.as_bytes() {
    if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
      out.push(b as char);
    } else {
      use std::fmt::Write as _;
      let _ = write!(&mut out, "%{b:02X}");
    }
  }
  out
}

/// One hit returned by `GET /api/search` or `GET /api/workspaces/{ws}/search`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct CloudSearchResult {
  pub view_id: Uuid,
  pub object_id: Uuid,
  pub workspace_id: Uuid,
  pub name: String,
  #[serde(default)]
  pub snippet: String,
  #[serde(default)]
  pub title_match: bool,
  #[serde(default)]
  pub parent_view_id: Option<Uuid>,
  #[serde(default)]
  pub is_folder: bool,
}

#[derive(Debug, serde::Deserialize)]
struct CloudSearchResponse {
  #[serde(default)]
  results: Vec<CloudSearchResult>,
}

fn decode_search_results(raw: &str) -> Result<Vec<CloudSearchResult>, String> {
  let resp: CloudSearchResponse =
    serde_json::from_str(raw.trim()).map_err(|e| format!("invalid search response: {e}"))?;
  Ok(resp.results)
}

fn build_search_all_path(
  query: &str,
  include_folders: bool,
  prefer_workspace: Option<Uuid>,
) -> String {
  let mut path = format!(
    "/api/search?q={}&include_folders={}",
    percent_encode_path_segment(query),
    if include_folders { "true" } else { "false" }
  );
  if let Some(ws_id) = prefer_workspace
    && !ws_id.is_nil()
  {
    path.push_str(&format!("&prefer_workspace={ws_id}"));
  }
  path
}
/// Summary returned by `POST /api/workspaces/{ws}/views/{view}/clone`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CloneViewReport {
  pub new_root_view_id: Option<Uuid>,
  pub new_name: String,
  pub documents: usize,
  pub folders: usize,
  pub dry_run: bool,
}

fn parse_clone_view_report(raw: &str) -> Result<CloneViewReport, String> {
  let val: Value = serde_json::from_str(raw).map_err(|e| format!("invalid clone JSON: {e}"))?;
  let new_root_view_id = val
    .get("new_root_view_id")
    .and_then(Value::as_str)
    .and_then(|s| Uuid::parse_str(s).ok());
  let new_name = val
    .get("new_name")
    .and_then(Value::as_str)
    .unwrap_or("")
    .to_string();
  Ok(CloneViewReport {
    new_root_view_id,
    new_name,
    documents: val.get("documents").and_then(Value::as_u64).unwrap_or(0) as usize,
    folders: val.get("folders").and_then(Value::as_u64).unwrap_or(0) as usize,
    dry_run: val.get("dry_run").and_then(Value::as_bool).unwrap_or(false),
  })
}

/// Request payload for `POST /api/workspaces/{ws}/views/batch-transfer`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferViewsRequest {
  pub dest_workspace_id: Uuid,
  pub parent_view_id: Option<Uuid>,
  pub before_view_id: Option<Uuid>,
  pub after_view_id: Option<Uuid>,
  pub remove_source: bool,
  pub dry_run: bool,
  pub view_ids: Vec<Uuid>,
}

/// Summary returned by `POST /api/workspaces/{ws}/views/batch-transfer`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TransferViewsReport {
  pub new_root_view_ids: Vec<Uuid>,
  pub documents: usize,
  pub folders: usize,
  pub images: usize,
  pub dangling_links: usize,
  pub removed_source: bool,
  pub dry_run: bool,
}

fn parse_transfer_views_report(raw: &str) -> Result<TransferViewsReport, String> {
  let val: Value = serde_json::from_str(raw).map_err(|e| format!("invalid transfer JSON: {e}"))?;
  let new_root_view_ids = val
    .get("new_root_view_ids")
    .and_then(Value::as_array)
    .map(|arr| {
      arr
        .iter()
        .filter_map(|v| v.as_str().and_then(|s| Uuid::parse_str(s).ok()))
        .collect::<Vec<_>>()
    })
    .unwrap_or_default();
  let dangling_links = val
    .get("dangling_links")
    .and_then(Value::as_array)
    .map(Vec::len)
    .unwrap_or(0);
  Ok(TransferViewsReport {
    new_root_view_ids,
    documents: val.get("documents").and_then(Value::as_u64).unwrap_or(0) as usize,
    folders: val.get("folders").and_then(Value::as_u64).unwrap_or(0) as usize,
    images: val.get("images").and_then(Value::as_u64).unwrap_or(0) as usize,
    dangling_links,
    removed_source: val
      .get("removed_source")
      .and_then(Value::as_bool)
      .unwrap_or(false),
    dry_run: val.get("dry_run").and_then(Value::as_bool).unwrap_or(false),
  })
}

/// Latest credentials of a single login, shared by its outstanding requests.
#[derive(Debug, Clone)]
struct SessionRotation {
  access: Option<String>,
  refresh: Option<String>,
}

#[derive(Debug)]
struct LoginSession {
  id: usize,
  latest: Mutex<Option<SessionRotation>>,
}

impl Default for LoginSession {
  fn default() -> Self {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
    Self {
      id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
      latest: Mutex::default(),
    }
  }
}

/// Coordinates cloud HTTP auth/health probes, [`ClaimTracker`] ownership
/// generations, cloud resource APIs, and per-document Sans-I/O [`SyncEngine`]
/// instances.
#[derive(Debug, Clone)]
pub struct CloudConnector {
  config: CloudConfig,
  user_id: Option<String>,
  display_name: Option<String>,
  avatar_version: Option<String>,
  refresh_token: Option<String>,
  session: Arc<LoginSession>,
  endpoints: ApiEndpoints,
  claims: ClaimTracker,
  phase: SyncPhase,
}

impl CloudConnector {
  /// Build a connector from `config`. Starts in [`WorldOrigin::Cloud`] only
  /// when both a non-empty `server_url` and `access_token` are present.
  pub fn new(mut config: CloudConfig) -> Self {
    let endpoints = ApiEndpoints::new(config.server_url.trim());
    config.server_url = endpoints.base_url().to_string();

    let has_token = config
      .access_token
      .as_deref()
      .is_some_and(|t| !t.trim().is_empty());
    let origin = if has_token && !endpoints.base_url().is_empty() {
      WorldOrigin::Cloud {
        server_url: endpoints.base_url().to_string(),
      }
    } else {
      WorldOrigin::Local
    };

    Self {
      config,
      user_id: None,
      display_name: None,
      avatar_version: None,
      refresh_token: None,
      session: Arc::default(),
      endpoints,
      claims: ClaimTracker::new(origin),
      phase: SyncPhase::Offline,
    }
  }

  /// Attach the authenticated server user UUID (used for `#111` account-scoped
  /// cloud cache keys).
  pub fn with_user_id(mut self, user_id: Option<String>) -> Self {
    self.user_id = user_id
      .map(|u| u.trim().to_string())
      .filter(|u| !u.is_empty());
    self
  }

  /// Authenticated user UUID, if known from login/refresh/`GET /api/auth/me`.
  pub fn user_id(&self) -> Option<&str> {
    self
      .user_id
      .as_deref()
      .map(str::trim)
      .filter(|u| !u.is_empty())
  }

  /// Attach the authenticated user's display name (if known).
  pub fn with_display_name(mut self, display_name: Option<String>) -> Self {
    self.display_name = display_name
      .map(|s| s.trim().to_string())
      .filter(|s| !s.is_empty());
    self
  }

  /// Authenticated user's display name, if known from login/refresh/`GET /api/auth/me`.
  pub fn display_name(&self) -> Option<&str> {
    self
      .display_name
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
  }

  /// Attach the authenticated user's avatar version token (if known).
  pub fn with_avatar_version(mut self, avatar_version: Option<String>) -> Self {
    self.avatar_version = avatar_version
      .map(|s| s.trim().to_string())
      .filter(|s| !s.is_empty());
    self
  }

  /// Authenticated user's avatar version token, if known.
  pub fn avatar_version(&self) -> Option<&str> {
    self
      .avatar_version
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
  }

  /// Attach a persisted refresh token so expired access tokens can be rotated
  /// via `POST /api/auth/refresh`.
  pub fn with_refresh_token(mut self, refresh_token: Option<String>) -> Self {
    self.session = Arc::default();
    self.refresh_token = refresh_token
      .map(|t| t.trim().to_string())
      .filter(|t| !t.is_empty());
    self
  }

  /// Whether two request snapshots belong to the same login or restore.
  pub fn same_session(&self, other: &Self) -> bool {
    Arc::ptr_eq(&self.session, &other.session)
  }

  /// Process-local login identifier for cookie refreshes where no refresh token is visible.
  pub fn session_id(&self) -> usize {
    self.session.id
  }

  /// Publish credentials when the refresh coordinator receives the new pair.
  pub fn record_rotation(&self) {
    *self
      .session
      .latest
      .lock()
      .unwrap_or_else(|e| e.into_inner()) = Some(SessionRotation {
      access: self.config.access_token.clone(),
      refresh: self.refresh_token.clone(),
    });
  }

  /// Catch up a delayed request before it can present an already-spent token.
  pub fn adopt_latest_rotation(&mut self) -> bool {
    let latest = self
      .session
      .latest
      .lock()
      .unwrap_or_else(|e| e.into_inner());
    let Some(ref latest) = *latest else {
      return false;
    };
    if self.config.access_token == latest.access && self.refresh_token == latest.refresh {
      return false;
    }
    self.config.access_token.clone_from(&latest.access);
    self.refresh_token.clone_from(&latest.refresh);
    true
  }

  /// Active JWT access token, if authenticated.
  pub fn access_token(&self) -> Option<&str> {
    self
      .config
      .access_token
      .as_deref()
      .map(str::trim)
      .filter(|t| !t.is_empty())
  }

  /// Drop a stale in-memory access token without clearing the session itself.
  /// Used on Web (`wasm32`) when a sibling browser tab already rotated the
  /// shared `HttpOnly` session cookies so subsequent requests rely on the fresh
  /// cookie instead of sending an expired `Authorization: Bearer` header.
  pub fn clear_access_token(&mut self) {
    self.config.access_token = None;
  }

  /// Active refresh token, if one was issued at login/refresh.
  pub fn refresh_token(&self) -> Option<&str> {
    self
      .refresh_token
      .as_deref()
      .map(str::trim)
      .filter(|t| !t.is_empty())
  }

  /// Configured normalized server base URL (empty in local-only mode).
  pub fn base_url(&self) -> &str {
    self.endpoints.base_url()
  }

  /// Apply rotated credentials produced by a peer single-flight refresh without
  /// issuing a duplicate `POST /api/auth/refresh` request (which would trigger
  /// server-side refresh-token reuse detection and revoke the session family).
  pub fn apply_rotated_session(
    &mut self,
    access_token: String,
    refresh_token: Option<String>,
    user_id: Option<String>,
    display_name: Option<String>,
    email: Option<String>,
  ) {
    if !access_token.trim().is_empty() {
      self.config.access_token = Some(access_token);
    }
    if let Some(rt) = refresh_token
      && !rt.trim().is_empty()
    {
      self.refresh_token = Some(rt);
    }
    if let Some(uid) = user_id
      && !uid.trim().is_empty()
    {
      self.user_id = Some(uid);
    }
    if let Some(name) = display_name
      && !name.trim().is_empty()
    {
      self.display_name = Some(name);
    }
    if let Some(mail) = email
      && !mail.trim().is_empty()
    {
      self.config.email = Some(mail);
    }
    let server = self.endpoints.base_url().to_string();
    if !server.is_empty() {
      self
        .claims
        .switch_account(WorldOrigin::Cloud { server_url: server });
    }
  }

  /// Native ureq and browser fetch both include an explicit HTTP status.
  /// Endpoint paths may contain the same digits inside a document/workspace ID.
  pub fn error_http_status(err: &str) -> Option<u16> {
    let err = err.strip_prefix("AI request unavailable: ").unwrap_or(err);
    let detail = match err.split_once(": ") {
      Some((context, detail))
        if context.ends_with(" failed") || context.starts_with("health check failed for ") =>
      {
        detail
      }
      _ => err,
    };
    let raw = detail
      .strip_prefix("http status: ")
      .or_else(|| detail.strip_prefix("HTTP error: "))
      .or_else(|| detail.strip_prefix("HTTP "))?;
    let code = raw.split([':', ' ']).next()?.parse().ok()?;
    (100..=599).contains(&code).then_some(code)
  }

  /// Return `true` when an error string indicates an HTTP 401 / missing auth
  /// condition where session refresh or re-authentication is required.
  pub fn is_unauthorized_error(err: &str) -> bool {
    Self::error_http_status(err) == Some(401)
      || err == "Unauthorized"
      || err == "authentication required"
  }

  /// Probe `GET /api/health` on the configured server.
  pub async fn check_health(&self) -> Result<String, String> {
    self.require_server()?;
    let url = self.endpoints.health();
    let body = send_http("GET", &url, None, None, HEALTH_TIMEOUT_SECS)
      .await
      .map_err(|e| format!("health check failed for {url}: {e}"))?;
    Ok(format_health_summary(&body))
  }

  /// Probe `origin` via `GET /api/ready` (falling back to `GET /api/health`) to
  /// discover reachability, server version, and open-registration status.
  pub async fn probe_server_meta(&self, origin: &str) -> Result<ServerProbeMeta, String> {
    let target = {
      let t = origin.trim().trim_end_matches('/');
      if t.is_empty() {
        self.endpoints.base_url().to_string()
      } else {
        t.to_string()
      }
    };
    if target.is_empty() {
      return Err("server URL is empty".to_string());
    }

    for path in ["/api/ready", "/api/health"] {
      if let Ok(body) = send_http(
        "GET",
        &format!("{target}{path}"),
        None,
        None,
        HEALTH_TIMEOUT_SECS,
      )
      .await
      {
        return Ok(parse_probe_meta(&body));
      }
    }
    Ok(ServerProbeMeta::default())
  }

  /// Authenticate via `POST /api/auth/login`, persist token & email in memory,
  /// and advance [`ClaimTracker`] to the cloud origin.
  pub async fn login(&mut self, email: &str, password: &str) -> Result<String, String> {
    self.require_server()?;
    let email_trimmed = email.trim();
    if email_trimmed.is_empty() || password.is_empty() {
      return Err("email and password are required".to_string());
    }

    let claim = self.claims.capture();
    let payload = json!({ "email": email_trimmed, "password": password });
    let body = send_http(
      "POST",
      &self.endpoints.login(),
      None,
      Some(&payload),
      LOGIN_TIMEOUT_SECS,
    )
    .await
    .map_err(|e| format!("login request failed: {e}"))?;
    let auth = decode_auth(&body).map_err(|e| format!("invalid login response: {e}"))?;

    if !self.claims.matches_account(&claim) {
      return Err("account session changed during login".to_string());
    }

    self.session = Arc::default();
    self.config.access_token = Some(auth.access_token);
    self.user_id = Some(auth.user.id.to_string());
    self.display_name = (!auth.user.display_name.trim().is_empty())
      .then(|| auth.user.display_name.trim().to_string());
    self.avatar_version = auth
      .user
      .avatar_version
      .map(|s| s.trim().to_string())
      .filter(|s| !s.is_empty());
    self.refresh_token = (!auth.refresh_token.trim().is_empty()).then_some(auth.refresh_token);
    self.config.email = Some(auth.user.email.clone());
    self.claims.switch_account(WorldOrigin::Cloud {
      server_url: self.endpoints.base_url().to_string(),
    });
    Ok(auth.user.email)
  }

  /// Fetch the authenticated user's identity (`GET /api/auth/me`) to resolve
  /// `user_id` when restoring legacy credentials saved without `account_id`.
  pub async fn fetch_me(&self) -> Result<CloudUser, String> {
    let body = self.authed_get("/api/auth/me", LOGIN_TIMEOUT_SECS).await?;
    let val: Value =
      serde_json::from_str(&body).map_err(|e| format!("invalid /api/auth/me response: {e}"))?;
    let user_obj = val.get("user").unwrap_or(&val);
    let id = user_obj
      .get("id")
      .and_then(Value::as_str)
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(str::to_string)
      .ok_or_else(|| "missing user id in /api/auth/me response".to_string())?;
    let email = user_obj
      .get("email")
      .and_then(Value::as_str)
      .unwrap_or_default()
      .to_string();
    let display_name = user_obj
      .get("display_name")
      .and_then(Value::as_str)
      .unwrap_or(&email)
      .to_string();
    let avatar_version = j_opt_str(user_obj, "avatar_version")
      .map(|s| s.trim().to_string())
      .filter(|s| !s.is_empty());
    Ok(CloudUser {
      id: Some(id),
      email,
      display_name,
      verified: true,
      avatar_version,
    })
  }

  /// Update the authenticated user's display name (`PATCH /api/auth/me`).
  pub async fn update_me(&self, display_name: &str) -> Result<CloudUser, String> {
    let trimmed = display_name.trim();
    if trimmed.is_empty() {
      return Err("display name must not be empty".to_string());
    }
    let body = self
      .authed_patch_json(
        "/api/auth/me",
        &json!({ "display_name": trimmed }),
        LOGIN_TIMEOUT_SECS,
      )
      .await?;
    let val: Value =
      serde_json::from_str(&body).map_err(|e| format!("invalid /api/auth/me response: {e}"))?;
    let user_obj = val.get("user").unwrap_or(&val);
    let id = j_opt_str(user_obj, "id");
    let email = j_opt_str(user_obj, "email").unwrap_or_default();
    let updated_name = j_opt_str(user_obj, "display_name").unwrap_or_else(|| trimmed.to_string());
    let avatar_version = j_opt_str(user_obj, "avatar_version")
      .map(|s| s.trim().to_string())
      .filter(|s| !s.is_empty());
    Ok(CloudUser {
      id,
      email,
      display_name: updated_name,
      verified: true,
      avatar_version,
    })
  }

  /// Change the authenticated user's password (`POST /api/auth/password`).
  pub async fn change_password(
    &self,
    current_password: &str,
    new_password: &str,
  ) -> Result<(), String> {
    let _ = self
      .authed_post_json(
        "/api/auth/password",
        &json!({
          "current_password": current_password,
          "new_password": new_password,
        }),
        LOGIN_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  /// Permanently delete the authenticated user's account (`DELETE /api/auth/me`).
  pub async fn delete_account(&self, password: &str) -> Result<(), String> {
    let _ = self
      .authed_delete_json(
        "/api/auth/me",
        &json!({ "password": password }),
        LOGIN_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  /// Upload a new user avatar (`PUT /api/auth/me/avatar` with raw image bytes and
  /// `Content-Type`), returning the updated `avatar_version` token.
  pub async fn upload_avatar(
    &self,
    bytes: &[u8],
    mime_type: &str,
  ) -> Result<Option<String>, String> {
    if bytes.is_empty() {
      return Err("avatar file is empty".to_string());
    }
    let ct = mime_type.trim();
    let content_type = if ct.is_empty() { "image/png" } else { ct };
    let body = self
      .authed_put_bytes("/api/auth/me/avatar", content_type, bytes, 30)
      .await?;
    let val: Value =
      serde_json::from_str(&body).map_err(|e| format!("invalid avatar response: {e}"))?;
    Ok(
      j_opt_str(&val, "avatar_version")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty()),
    )
  }

  /// Remove the authenticated user's avatar (`DELETE /api/auth/me/avatar`).
  pub async fn delete_avatar(&self) -> Result<(), String> {
    let _ = self
      .authed_delete("/api/auth/me/avatar", LOGIN_TIMEOUT_SECS)
      .await?;
    Ok(())
  }

  /// Rotate an expired JWT access token via `POST /api/auth/refresh`.
  pub async fn refresh_session(&mut self) -> Result<(), String> {
    self.require_server()?;
    let payload = match self.refresh_token() {
      Some(refresh_tok) => json!({ "refresh_token": refresh_tok }),
      None if cfg!(target_arch = "wasm32") => json!({}),
      None => return Err("refresh token is unavailable".to_string()),
    };

    let body = send_http(
      "POST",
      &self.endpoints.refresh(),
      None,
      Some(&payload),
      LOGIN_TIMEOUT_SECS,
    )
    .await
    .map_err(|e| format!("token refresh failed: {e}"))?;
    let auth = decode_auth(&body).map_err(|e| format!("invalid refresh response: {e}"))?;
    self.config.access_token = Some(auth.access_token);
    self.user_id = Some(auth.user.id.to_string());
    if !auth.user.display_name.trim().is_empty() {
      self.display_name = Some(auth.user.display_name.trim().to_string());
    }
    self.avatar_version = auth
      .user
      .avatar_version
      .map(|s| s.trim().to_string())
      .filter(|s| !s.is_empty());
    if !auth.refresh_token.trim().is_empty() {
      self.refresh_token = Some(auth.refresh_token);
    }
    self.config.email = Some(auth.user.email);
    self.claims.switch_account(WorldOrigin::Cloud {
      server_url: self.endpoints.base_url().to_string(),
    });
    Ok(())
  }

  /// Apply an auth JSON response body (`{ access_token, user }`) already
  /// fetched by the browser's instant boot shell (`POST /api/auth/refresh` or
  /// `POST /api/auth/login`), avoiding a redundant refresh rotation on Web boot.
  pub fn apply_preauth_response(&mut self, body: &str) -> Result<String, String> {
    self.require_server()?;
    let auth = decode_auth(body).map_err(|e| format!("invalid preauth response: {e}"))?;
    let email = auth.user.email.clone();
    self.session = Arc::default();
    self.config.access_token = Some(auth.access_token);
    self.user_id = Some(auth.user.id.to_string());
    self.display_name = (!auth.user.display_name.trim().is_empty())
      .then(|| auth.user.display_name.trim().to_string());
    self.avatar_version = auth
      .user
      .avatar_version
      .map(|s| s.trim().to_string())
      .filter(|s| !s.is_empty());
    self.refresh_token = None;
    self.config.email = Some(email.clone());
    self.claims.switch_account(WorldOrigin::Cloud {
      server_url: self.endpoints.base_url().to_string(),
    });
    Ok(email)
  }

  /// Restore or rotate a browser cloud session using the server's `HttpOnly`
  /// `mica_refresh` cookie (`POST /api/auth/refresh` with `{}` body), returning
  /// the authenticated user's email without touching `localStorage`.
  pub async fn refresh_session_cookie(&mut self) -> Result<String, String> {
    self.require_server()?;
    let payload = json!({});
    let body = send_http(
      "POST",
      &self.endpoints.refresh(),
      None,
      Some(&payload),
      LOGIN_TIMEOUT_SECS,
    )
    .await
    .map_err(|e| format!("cookie session refresh failed: {e}"))?;
    self.apply_preauth_response(&body)
  }

  /// End the current cloud session server-side (`POST /api/auth/logout`),
  /// revoking the refresh token family and clearing `HttpOnly` auth cookies.
  pub async fn logout_server(&self) -> Result<(), String> {
    self.require_server()?;
    let url = format!("{}/api/auth/logout", self.endpoints.base_url());
    let payload = match self.refresh_token() {
      Some(rt) => json!({ "refresh_token": rt }),
      None => json!({}),
    };
    let _ = send_http("POST", &url, None, Some(&payload), LOGIN_TIMEOUT_SECS)
      .await
      .map_err(|e| format!("logout failed: {e}"))?;
    Ok(())
  }

  // ── Cloud Workspaces, Views & Documents ─────────────────────────────────

  /// Fetch all cloud workspaces the signed-in account belongs to (`GET /api/workspaces`).
  pub async fn list_workspaces(&self) -> Result<Vec<Workspace>, String> {
    let body = self.authed_get("/api/workspaces", API_TIMEOUT_SECS).await?;
    decode_workspaces(&body).map_err(|e| format!("invalid workspaces response: {e}"))
  }

  /// Create a new cloud workspace (`POST /api/workspaces`).
  pub async fn create_workspace(&self, name: &str) -> Result<Workspace, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
      return Err("workspace name must not be empty".to_string());
    }
    let body = self
      .authed_post_json(
        "/api/workspaces",
        &json!({ "name": trimmed }),
        API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value = serde_json::from_str(body.trim())
      .map_err(|e| format!("invalid create workspace response: {e}"))?;
    let ws_val = val.get("workspace").cloned().unwrap_or(val);
    serde_json::from_value(ws_val).map_err(|e| format!("invalid workspace payload: {e}"))
  }

  /// Rename a cloud workspace (`PATCH /api/workspaces/{ws}`).
  pub async fn update_workspace(&self, workspace_id: Uuid, name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
      return Err("workspace name must not be empty".to_string());
    }
    self
      .authed_patch_json(
        &format!("/api/workspaces/{workspace_id}"),
        &json!({ "name": trimmed }),
        API_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  /// Delete a cloud workspace (`DELETE /api/workspaces/{ws}`).
  pub async fn delete_workspace(&self, workspace_id: Uuid) -> Result<(), String> {
    self
      .authed_delete(&format!("/api/workspaces/{workspace_id}"), API_TIMEOUT_SECS)
      .await?;
    Ok(())
  }

  /// Create exactly one Markdown page for this authenticated operation.
  pub(crate) async fn create_plugin_page(
    &self,
    workspace: Uuid,
    request: &mica_api_types::page_creation::CreateRequest,
  ) -> Result<mica_api_types::page_creation::CreateOutcome, String> {
    let body = serde_json::to_value(request).map_err(|e| e.to_string())?;
    let raw = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace}/extension-pages"),
        &body,
        VIEWS_TIMEOUT_SECS,
      )
      .await?;
    serde_json::from_str(&raw).map_err(|e| e.to_string())
  }

  /// Fetch a page of projected metadata under the current workspace grant.
  pub(crate) async fn page_summaries(
    &self,
    workspace: Uuid,
    request: &mica_api_types::page_summaries::Request,
  ) -> Result<mica_api_types::page_summaries::Page, String> {
    let json = serde_json::to_value(request).map_err(|e| e.to_string())?;
    let raw = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace}/page-summaries"),
        &json,
        VIEWS_TIMEOUT_SECS,
      )
      .await?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid page summary response: {e}"))
  }

  /// Fetch all live views in a cloud workspace (`GET /api/workspaces/{ws}/views`).
  pub async fn list_views(&self, workspace_id: Uuid) -> Result<Vec<View>, String> {
    let body = self
      .authed_get(
        &format!("/api/workspaces/{workspace_id}/views"),
        VIEWS_TIMEOUT_SECS,
      )
      .await?;
    decode_views(&body).map_err(|e| format!("invalid views response: {e}"))
  }

  /// Fetch trashed views in a cloud workspace (`GET /api/workspaces/{ws}/trash`).
  pub async fn list_trash(&self, workspace_id: Uuid) -> Result<Vec<View>, String> {
    let body = self
      .authed_get(
        &format!("/api/workspaces/{workspace_id}/trash"),
        API_TIMEOUT_SECS,
      )
      .await?;
    decode_views(&body).map_err(|e| format!("invalid trash views response: {e}"))
  }

  /// Search pages and folders across every cloud workspace the signed-in user
  /// belongs to (`GET /api/search?q=...&include_folders=...&prefer_workspace=...`).
  pub async fn search_all_workspaces(
    &self,
    query: &str,
    include_folders: bool,
    prefer_workspace: Option<Uuid>,
  ) -> Result<Vec<CloudSearchResult>, String> {
    let needle = query.trim();
    if needle.is_empty() {
      return Ok(Vec::new());
    }
    let path = build_search_all_path(needle, include_folders, prefer_workspace);
    let body = self.authed_get(&path, API_TIMEOUT_SECS).await?;
    decode_search_results(&body)
  }

  /// Read a cloud document's Markdown (`GET /api/workspaces/{ws}/documents/{doc}/markdown`,
  /// falling back to `/export/markdown` for older servers).
  pub async fn fetch_document_markdown(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
  ) -> Result<String, String> {
    let primary = format!("/api/workspaces/{workspace_id}/documents/{document_id}/markdown");
    let body = match self.authed_get(&primary, API_TIMEOUT_SECS).await {
      Ok(b) => b,
      Err(err) if err.contains("404") => {
        self
          .authed_get(
            &format!("/api/workspaces/{workspace_id}/documents/{document_id}/export/markdown"),
            API_TIMEOUT_SECS,
          )
          .await?
      }
      Err(err) => return Err(err),
    };
    let val: Value = serde_json::from_str(body.trim())
      .map_err(|e| format!("invalid document markdown response: {e}"))?;
    Ok(j_str(&val, "markdown"))
  }

  /// Persist a cloud document's Markdown via `PATCH /api/workspaces/{ws}/documents/{doc}/markdown`
  /// (`mode: "replace_all"`).
  pub async fn save_document_markdown(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
    markdown: &str,
  ) -> Result<(), String> {
    self
      .authed_patch_json(
        &format!("/api/workspaces/{workspace_id}/documents/{document_id}/markdown"),
        &json!({ "mode": "replace_all", "markdown": markdown }),
        API_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  /// Create a new page in a cloud workspace (`POST /api/workspaces/{ws}/documents`).
  pub async fn create_document(
    &self,
    workspace_id: Uuid,
    name: &str,
    parent_view_id: Option<Uuid>,
  ) -> Result<View, String> {
    let mut payload = json!({ "name": name });
    if let Some(pid) = parent_view_id {
      payload["parent_view_id"] = json!(pid);
    }
    let body = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/documents"),
        &payload,
        API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value = serde_json::from_str(body.trim())
      .map_err(|e| format!("invalid create document response: {e}"))?;
    let view_val = val.get("view").cloned().unwrap_or(val);
    serde_json::from_value(view_val).map_err(|e| format!("invalid view payload: {e}"))
  }

  /// Create a new folder in a cloud workspace (`POST /api/workspaces/{ws}/folders`).
  pub async fn create_folder(
    &self,
    workspace_id: Uuid,
    name: &str,
    parent_view_id: Option<Uuid>,
  ) -> Result<View, String> {
    let mut payload = json!({ "name": name });
    if let Some(pid) = parent_view_id {
      payload["parent_view_id"] = json!(pid);
    }
    let body = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/folders"),
        &payload,
        API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value = serde_json::from_str(body.trim())
      .map_err(|e| format!("invalid create folder response: {e}"))?;
    let view_val = val.get("view").cloned().unwrap_or(val);
    serde_json::from_value(view_val).map_err(|e| format!("invalid view payload: {e}"))
  }

  /// Rename or update the icon of a cloud view (`PATCH /api/workspaces/{ws}/views/{view}`).
  pub async fn update_view(
    &self,
    workspace_id: Uuid,
    view_id: Uuid,
    name: &str,
    icon: Option<&str>,
  ) -> Result<View, String> {
    let mut payload = json!({ "name": name });
    if let Some(ic) = icon {
      payload["icon"] = json!(ic);
    }
    let body = self
      .authed_patch_json(
        &format!("/api/workspaces/{workspace_id}/views/{view_id}"),
        &payload,
        API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value = serde_json::from_str(body.trim())
      .map_err(|e| format!("invalid update view response: {e}"))?;
    let view_val = val.get("view").cloned().unwrap_or(val);
    serde_json::from_value(view_val).map_err(|e| format!("invalid view payload: {e}"))
  }

  /// Move a cloud view (and its subtree) into the recycle bin (`DELETE /api/workspaces/{ws}/views/{view}`).
  pub async fn delete_view(&self, workspace_id: Uuid, view_id: Uuid) -> Result<(), String> {
    self
      .authed_delete(
        &format!("/api/workspaces/{workspace_id}/views/{view_id}"),
        API_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  /// Move multiple cloud views (and their subtrees) into the recycle bin in ONE
  /// atomic server transaction (`POST /api/workspaces/{ws}/views/batch-trash`).
  pub async fn batch_trash_views(
    &self,
    workspace_id: Uuid,
    view_ids: &[Uuid],
  ) -> Result<(), String> {
    if view_ids.is_empty() {
      return Ok(());
    }
    self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/views/batch-trash"),
        &json!({ "view_ids": view_ids }),
        API_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  /// Restore a trashed cloud view (`POST /api/workspaces/{ws}/views/{view}/restore`).
  pub async fn restore_view(&self, workspace_id: Uuid, view_id: Uuid) -> Result<(), String> {
    self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/views/{view_id}/restore"),
        &json!({}),
        API_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  /// Permanently purge a trashed cloud view (`DELETE /api/workspaces/{ws}/trash/{view}`).
  pub async fn purge_view(&self, workspace_id: Uuid, view_id: Uuid) -> Result<(), String> {
    self
      .authed_delete(
        &format!("/api/workspaces/{workspace_id}/trash/{view_id}"),
        API_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  /// Permanently empty a cloud workspace's recycle bin (`DELETE /api/workspaces/{ws}/trash`).
  pub async fn purge_workspace_trash(&self, workspace_id: Uuid) -> Result<(), String> {
    self
      .authed_delete(
        &format!("/api/workspaces/{workspace_id}/trash"),
        API_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  /// Reorder / reparent views in a cloud workspace (`POST /api/workspaces/{ws}/views/reorder`).
  pub async fn reorder_views(
    &self,
    workspace_id: Uuid,
    parent_view_id: Option<Uuid>,
    ordered_view_ids: &[Uuid],
  ) -> Result<(), String> {
    self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/views/reorder"),
        &json!({
          "parent_view_id": parent_view_id,
          "ordered_view_ids": ordered_view_ids,
        }),
        API_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  /// Move or copy one or more views (and their subtrees + images) into another
  /// workspace on the same server (`POST /api/workspaces/{ws}/views/batch-transfer`).
  pub async fn batch_transfer_views(
    &self,
    src_workspace_id: Uuid,
    req: &TransferViewsRequest,
  ) -> Result<TransferViewsReport, String> {
    if req.view_ids.is_empty() {
      return Err("未选择要转移的页面或文件夹".to_string());
    }
    let timeout = if req.dry_run {
      API_TIMEOUT_SECS
    } else {
      API_TIMEOUT_SECS.max(120)
    };
    let body = self
      .authed_post_json(
        &format!("/api/workspaces/{src_workspace_id}/views/batch-transfer"),
        &json!({
          "dest_workspace_id": req.dest_workspace_id,
          "parent_view_id": req.parent_view_id,
          "before_view_id": req.before_view_id,
          "after_view_id": req.after_view_id,
          "remove_source": req.remove_source,
          "dry_run": req.dry_run,
          "view_ids": req.view_ids,
        }),
        timeout,
      )
      .await?;
    parse_transfer_views_report(&body)
  }

  /// Duplicate a view (and its live subtree, if a folder) inside the same cloud
  /// workspace (`POST /api/workspaces/{ws}/views/{view}/clone`).
  pub async fn clone_view(
    &self,
    workspace_id: Uuid,
    view_id: Uuid,
    parent_view_id: Option<Uuid>,
    name: Option<&str>,
  ) -> Result<CloneViewReport, String> {
    let body = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/views/{view_id}/clone"),
        &json!({
          "parent_view_id": parent_view_id,
          "name": name,
          "dry_run": false,
        }),
        API_TIMEOUT_SECS.max(60),
      )
      .await?;
    parse_clone_view_report(&body)
  }

  /// Register a new account via `POST /api/auth/register`.
  pub async fn register(
    &self,
    email: &str,
    display_name: &str,
    password: &str,
  ) -> Result<CloudUser, String> {
    let base = self.require_server()?;
    let (email_t, display_t) = (email.trim(), display_name.trim());
    if email_t.is_empty() || password.is_empty() {
      return Err("email and password are required".to_string());
    }

    let payload = json!({
      "email": email_t,
      "display_name": if display_t.is_empty() { email_t } else { display_t },
      "password": password,
    });
    let body = send_http(
      "POST",
      &format!("{base}/api/auth/register"),
      None,
      Some(&payload),
      LOGIN_TIMEOUT_SECS,
    )
    .await
    .map_err(|e| format!("registration failed: {e}"))?;
    Ok(parse_register_user(&body, email_t, display_t))
  }

  /// Request a password-reset email (`POST /api/auth/password/forgot`, falling
  /// back to `POST /api/auth/forgot-password` on 404).
  pub async fn forgot_password(&self, email: &str) -> Result<(), String> {
    let base = self.require_server()?;
    let email_t = email.trim();
    if email_t.is_empty() {
      return Err("email is required".to_string());
    }

    let payload = json!({ "email": email_t });
    match send_http(
      "POST",
      &format!("{base}/api/auth/password/forgot"),
      None,
      Some(&payload),
      LOGIN_TIMEOUT_SECS,
    )
    .await
    {
      Ok(_) => Ok(()),
      Err(err) if err.contains("404") => {
        send_http(
          "POST",
          &format!("{base}/api/auth/forgot-password"),
          None,
          Some(&payload),
          LOGIN_TIMEOUT_SECS,
        )
        .await
        .map_err(|e| format!("forgot password request failed: {e}"))?;
        Ok(())
      }
      Err(e) => Err(format!("forgot password request failed: {e}")),
    }
  }

  // ── Document Sharing ────────────────────────────────────────────────────

  /// Query current public share state for a cloud document.
  pub async fn get_share(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
  ) -> Result<ShareState, String> {
    let body = self
      .authed_get(
        &format!("/api/workspaces/{workspace_id}/documents/{document_id}/share"),
        API_TIMEOUT_SECS,
      )
      .await?;
    parse_share_state(&body, self.endpoints.base_url())
  }

  /// Create or retrieve the active public share link for a cloud document.
  pub async fn create_share(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
  ) -> Result<ShareState, String> {
    let body = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/documents/{document_id}/share"),
        &json!({}),
        API_TIMEOUT_SECS,
      )
      .await?;
    parse_share_state(&body, self.endpoints.base_url())
  }

  /// Revoke the active public share link for a cloud document.
  pub async fn delete_share(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
  ) -> Result<ShareState, String> {
    let body = self
      .authed_delete(
        &format!("/api/workspaces/{workspace_id}/documents/{document_id}/share"),
        API_TIMEOUT_SECS,
      )
      .await?;
    if body.trim().is_empty() {
      return Ok(ShareState::default());
    }
    parse_share_state(&body, self.endpoints.base_url())
  }

  /// Read the workspace's shared default board, or merge an idempotent full update.
  pub async fn sync_workspace_board(
    &self,
    workspace_id: Uuid,
    update: Option<String>,
  ) -> Result<mica_api_types::WorkspaceBoardState, String> {
    let path = format!("/api/workspaces/{workspace_id}/board");
    let raw = match update {
      None => self.authed_get(&path, API_TIMEOUT_SECS).await?,
      Some(update) => {
        self
          .authed_post_json(&path, &json!({ "update": update }), API_TIMEOUT_SECS)
          .await?
      }
    };
    serde_json::from_str(&raw).map_err(|err| format!("invalid workspace board response: {err}"))
  }

  // ── Document Comments ───────────────────────────────────────────────────

  /// List comment threads for a cloud document.
  pub async fn list_comments(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
  ) -> Result<Vec<CommentThread>, String> {
    let body = self
      .authed_get(
        &format!("/api/workspaces/{workspace_id}/documents/{document_id}/comments"),
        API_TIMEOUT_SECS,
      )
      .await?;
    parse_comment_threads(&body)
  }

  /// Create a new anchored comment thread on a cloud document.
  #[allow(clippy::too_many_arguments)]
  pub async fn create_comment(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
    start_block: &str,
    start_offset: u32,
    end_block: &str,
    end_offset: u32,
    quote: &str,
    body: &str,
  ) -> Result<CommentThread, String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
      return Err("comment body cannot be empty".to_string());
    }
    let payload = json!({
      "start_block": start_block, "start_offset": start_offset,
      "end_block": end_block, "end_offset": end_offset,
      "quote": quote, "body": trimmed,
    });
    let resp = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/documents/{document_id}/comments"),
        &payload,
        API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value =
      serde_json::from_str(&resp).map_err(|e| format!("invalid create comment response: {e}"))?;
    parse_comment_thread(val.get("thread").unwrap_or(&val))
  }

  /// Reply to an existing comment thread.
  pub async fn reply_comment(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
    thread_id: Uuid,
    body: &str,
  ) -> Result<CommentItem, String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
      return Err("reply body cannot be empty".to_string());
    }
    let resp = self
      .authed_post_json(
        &format!(
          "/api/workspaces/{workspace_id}/documents/{document_id}/comments/{thread_id}/reply"
        ),
        &json!({ "body": trimmed }),
        API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value =
      serde_json::from_str(&resp).map_err(|e| format!("invalid comment reply response: {e}"))?;
    Ok(parse_comment_item(val.get("comment").unwrap_or(&val)))
  }

  /// Mark a comment thread resolved or reopened.
  pub async fn resolve_comment(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
    thread_id: Uuid,
    resolved: bool,
  ) -> Result<(), String> {
    self
      .authed_post_json(
        &format!(
          "/api/workspaces/{workspace_id}/documents/{document_id}/comments/{thread_id}/resolve"
        ),
        &json!({ "resolved": resolved }),
        API_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  /// Delete a comment thread.
  pub async fn delete_comment(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
    thread_id: Uuid,
  ) -> Result<(), String> {
    self
      .authed_delete(
        &format!("/api/workspaces/{workspace_id}/documents/{document_id}/comments/{thread_id}"),
        API_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  // ── Personal Access Tokens ──────────────────────────────────────────────

  /// List Personal Access Tokens for the signed-in user.
  pub async fn list_tokens(&self) -> Result<Vec<ApiTokenInfo>, String> {
    parse_token_list(
      &self
        .authed_get("/api/auth/tokens", API_TIMEOUT_SECS)
        .await?,
    )
  }

  /// Mint a new Personal Access Token (`POST /api/auth/tokens`).
  pub async fn create_token(
    &self,
    name: &str,
    can_write: bool,
    expires_in_days: Option<i64>,
  ) -> Result<CreatedApiToken, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
      return Err("token name cannot be empty".to_string());
    }
    let scopes = if can_write {
      vec!["read", "write"]
    } else {
      vec!["read"]
    };
    let mut payload = json!({ "name": trimmed, "scopes": scopes });
    if let Some(days) = expires_in_days {
      payload["expires_in_days"] = json!(days);
    }
    parse_created_token(
      &self
        .authed_post_json("/api/auth/tokens", &payload, API_TIMEOUT_SECS)
        .await?,
    )
  }

  /// Revoke an existing Personal Access Token (`DELETE /api/auth/tokens/{id}`).
  pub async fn revoke_token(&self, token_id: &str) -> Result<(), String> {
    let trimmed = token_id.trim();
    if trimmed.is_empty() {
      return Err("token id cannot be empty".to_string());
    }
    self
      .authed_delete(&format!("/api/auth/tokens/{trimmed}"), API_TIMEOUT_SECS)
      .await?;
    Ok(())
  }

  // ── AI Settings & Completion ────────────────────────────────────────────

  /// List configured AI providers from `GET /api/ai/settings`.
  pub async fn list_ai_providers(&self) -> Result<Vec<AiProviderConfig>, String> {
    parse_ai_providers(
      &self
        .authed_get("/api/ai/settings", API_TIMEOUT_SECS)
        .await?,
    )
  }

  /// Save or activate an AI provider via `PATCH /api/ai/settings`.
  pub async fn save_ai_provider(
    &self,
    config: &AiProviderConfig,
    api_key: Option<&str>,
  ) -> Result<Vec<AiProviderConfig>, String> {
    let mut payload = json!({
      "provider_id": config.id,
      "provider": config.protocol,
      "base_url": config.base_url,
      "model": config.model,
    });
    if let Some(key) = api_key {
      payload["api_key"] = json!(key);
    }
    parse_ai_providers(
      &self
        .authed_patch_json("/api/ai/settings", &payload, API_TIMEOUT_SECS)
        .await?,
    )
  }

  /// Delete a configured AI provider via `DELETE /api/ai/providers/{id}`.
  pub async fn delete_ai_provider(
    &self,
    provider_id: &str,
  ) -> Result<Vec<AiProviderConfig>, String> {
    let trimmed = provider_id.trim();
    if trimmed.is_empty() {
      return Err("provider_id cannot be empty".to_string());
    }
    parse_ai_providers(
      &self
        .authed_delete(&format!("/api/ai/providers/{trimmed}"), API_TIMEOUT_SECS)
        .await?,
    )
  }

  /// Fetch live available models from an AI provider via `POST /api/ai/models`.
  pub async fn fetch_ai_models(
    &self,
    provider_id: Option<&str>,
    base_url: &str,
    protocol: &str,
    api_key: Option<&str>,
  ) -> Result<Vec<String>, String> {
    let mut payload = json!({ "base_url": base_url.trim(), "provider": protocol.trim() });
    if let Some(pid) = provider_id.map(str::trim).filter(|s| !s.is_empty()) {
      payload["provider_id"] = json!(pid);
    }
    if let Some(key) = api_key.map(str::trim).filter(|s| !s.is_empty()) {
      payload["api_key"] = json!(key);
    }
    let body = self
      .authed_post_json("/api/ai/models", &payload, API_TIMEOUT_SECS)
      .await?;
    let val: Value =
      serde_json::from_str(&body).map_err(|e| format!("invalid AI models response: {e}"))?;
    Ok(
      val
        .get("models")
        .and_then(Value::as_array)
        .map(|arr| {
          arr
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect()
        })
        .unwrap_or_default(),
    )
  }

  /// Execute an AI writing prompt against the cloud server (`POST /api/ai/complete`),
  /// cleanly returning an error when offline, unauthenticated, or unconfigured.
  pub async fn stream_ai_prompt(&self, system: &str, prompt: &str) -> Result<String, String> {
    let prompt_t = prompt.trim();
    if prompt_t.is_empty() {
      return Err("prompt cannot be empty".to_string());
    }
    if self.endpoints.base_url().is_empty() || !self.is_authenticated() {
      return Err("AI assistant requires a signed-in cloud connection".to_string());
    }
    let mut payload = json!({ "prompt": prompt_t });
    if !system.trim().is_empty() {
      payload["system"] = json!(system.trim());
    }
    let body = self
      .authed_post_json("/api/ai/complete", &payload, AI_TIMEOUT_SECS)
      .await
      .map_err(|e| format!("AI request unavailable: {e}"))?;
    let val: Value =
      serde_json::from_str(&body).map_err(|e| format!("invalid AI completion response: {e}"))?;
    let text = val
      .get("text")
      .and_then(Value::as_str)
      .ok_or_else(|| "AI completion response missing text".to_string())?;
    if text.trim().is_empty() {
      return Err("AI returned an empty response".to_string());
    }
    Ok(text.to_string())
  }

  // ── Usage Statistics ─────────────────────────────────────────────────────

  /// Fetch global & per-workspace usage statistics (`GET /api/stats/overview`).
  pub async fn get_usage_overview(&self) -> Result<mica_core::UsageStatsOverview, String> {
    let body = self
      .authed_get("/api/stats/overview", API_TIMEOUT_SECS)
      .await?;
    serde_json::from_str(&body).map_err(|e| format!("invalid usage stats overview response: {e}"))
  }

  /// Fetch writing activity trend & 180-day heatmap (`GET /api/stats/activity`).
  pub async fn get_usage_activity(
    &self,
    range: &str,
    tz_offset_minutes: i32,
    workspace_id: Option<&str>,
    include_imports: bool,
  ) -> Result<mica_core::UsageStatsActivity, String> {
    let mut path = format!(
      "/api/stats/activity?range={range}&tz_offset={tz_offset_minutes}&include_imports={include_imports}"
    );
    if let Some(ws_id) = workspace_id.filter(|s| !s.trim().is_empty()) {
      path.push_str("&workspace_id=");
      path.push_str(ws_id.trim());
    }
    let body = self.authed_get(&path, API_TIMEOUT_SECS).await?;
    serde_json::from_str(&body).map_err(|e| format!("invalid usage stats activity response: {e}"))
  }

  // ── Workspace Members & Invitations ─────────────────────────────────────

  /// List members of `workspace_id` (`GET /api/workspaces/{ws}/members`).
  pub async fn list_members(&self, workspace_id: Uuid) -> Result<Vec<WorkspaceMemberInfo>, String> {
    parse_member_list(
      &self
        .authed_get(
          &format!("/api/workspaces/{workspace_id}/members"),
          API_TIMEOUT_SECS,
        )
        .await?,
    )
  }

  /// Invite a user by email into `workspace_id` (`POST /api/workspaces/{ws}/members`).
  pub async fn invite_member(
    &self,
    workspace_id: Uuid,
    email: &str,
    role: &str,
  ) -> Result<WorkspaceInvitationInfo, String> {
    let email_t = email.trim();
    if email_t.is_empty() {
      return Err("email is required".to_string());
    }
    let role_t = if role.trim().is_empty() {
      "editor"
    } else {
      role.trim()
    };
    let body = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/members"),
        &json!({ "email": email_t, "role": role_t }),
        API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value =
      serde_json::from_str(&body).map_err(|e| format!("invalid invite response: {e}"))?;
    Ok(parse_invitation(val.get("invitation").unwrap_or(&val)))
  }

  /// List pending invitations sent for `workspace_id` (`GET /api/workspaces/{ws}/invitations`).
  pub async fn list_invitations(
    &self,
    workspace_id: Uuid,
  ) -> Result<Vec<WorkspaceInvitationInfo>, String> {
    parse_invitation_list(
      &self
        .authed_get(
          &format!("/api/workspaces/{workspace_id}/invitations"),
          API_TIMEOUT_SECS,
        )
        .await?,
    )
  }

  /// Fetch workspace storage usage `(bytes_used, quota_bytes)` (`GET /api/workspaces/{ws}/usage`).
  pub async fn workspace_usage(&self, workspace_id: Uuid) -> Result<(u64, u64), String> {
    let body = self
      .authed_get(
        &format!("/api/workspaces/{workspace_id}/usage"),
        API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value =
      serde_json::from_str(body.trim()).map_err(|e| format!("invalid usage response: {e}"))?;
    let used = val.get("bytes_used").and_then(Value::as_u64).unwrap_or(0);
    let quota = val.get("quota_bytes").and_then(Value::as_u64).unwrap_or(0);
    Ok((used, quota))
  }

  /// Revoke a pending workspace invitation (`DELETE /api/workspaces/{ws}/invitations/{id}`).
  pub async fn revoke_invitation(
    &self,
    workspace_id: Uuid,
    invitation_id: &str,
  ) -> Result<(), String> {
    self
      .authed_delete(
        &format!("/api/workspaces/{workspace_id}/invitations/{invitation_id}"),
        API_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  /// Change a workspace member's role (`PATCH /api/workspaces/{ws}/members/{user_id}`).
  pub async fn update_member_role(
    &self,
    workspace_id: Uuid,
    user_id: &str,
    role: &str,
  ) -> Result<(), String> {
    self
      .authed_patch_json(
        &format!("/api/workspaces/{workspace_id}/members/{user_id}"),
        &json!({ "role": role }),
        API_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  /// Remove a member from a workspace (`DELETE /api/workspaces/{ws}/members/{user_id}`).
  pub async fn remove_member(&self, workspace_id: Uuid, user_id: &str) -> Result<(), String> {
    self
      .authed_delete(
        &format!("/api/workspaces/{workspace_id}/members/{user_id}"),
        API_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  /// List pending invitations addressed to the signed-in user (`GET /api/invitations`).
  pub async fn list_received_invitations(&self) -> Result<Vec<WorkspaceInvitationInfo>, String> {
    parse_invitation_list(
      &self
        .authed_get("/api/invitations", API_TIMEOUT_SECS)
        .await?,
    )
  }

  // ── Knowledge Graph ─────────────────────────────────────────────────────

  /// Fetch the page-link graph for `workspace_id` (`GET /api/workspaces/{ws}/graph`).
  pub async fn fetch_graph(&self, workspace_id: Uuid) -> Result<CloudGraphPayload, String> {
    parse_graph_payload(
      &self
        .authed_get(
          &format!("/api/workspaces/{workspace_id}/graph"),
          API_TIMEOUT_SECS,
        )
        .await?,
    )
  }

  // ── Cloud Files / Images ────────────────────────────────────────────────

  /// Build the permanent capability blob URL for `file_id` on this connector's server.
  pub fn file_blob_url(&self, workspace_id: Uuid, file_id: &str, name: Option<&str>) -> String {
    build_file_blob_url(self.endpoints.base_url(), workspace_id, file_id, name)
  }

  /// Upload image bytes to `workspace_id` using the server's 3-step presign/PUT/complete
  /// flow (`POST /files/presign` → `PUT <signed>` → `POST /files/complete`), handling
  /// SHA-256 deduplication (`existing`) and write-once retry (`HTTP 412`).
  pub async fn upload_image(
    &self,
    workspace_id: Uuid,
    file_name: &str,
    mime_type: &str,
    bytes: &[u8],
  ) -> Result<UploadedFile, String> {
    if bytes.is_empty() {
      return Err("image bytes are empty".to_string());
    }
    let clean_name = if file_name.trim().is_empty() {
      "image.png"
    } else {
      file_name.trim()
    };
    let hash = sha256_hex(bytes);
    let presign_raw = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/files/presign"),
        &json!({
          "file_name": clean_name,
          "mime_type": mime_type,
          "byte_size": bytes.len() as i64,
          "content_hash": hash,
        }),
        API_TIMEOUT_SECS,
      )
      .await?;
    let presign_val: Value =
      serde_json::from_str(&presign_raw).map_err(|e| format!("invalid presign response: {e}"))?;

    if let Some(existing) = presign_val.get("existing").filter(|v| v.is_object()) {
      return parse_uploaded_file_value(existing, clean_name);
    }

    let object_key = presign_val
      .get("object_key")
      .and_then(Value::as_str)
      .ok_or_else(|| "presign response missing object_key".to_string())?;
    let upload = presign_val
      .get("upload")
      .and_then(Value::as_object)
      .ok_or_else(|| "presign response missing upload details".to_string())?;
    let upload_url = upload
      .get("upload_url")
      .and_then(Value::as_str)
      .ok_or_else(|| "presign response missing upload_url".to_string())?;
    let content_type = upload
      .get("content_type")
      .and_then(Value::as_str)
      .unwrap_or(mime_type);
    let if_none_match = upload
      .get("if_none_match")
      .and_then(Value::as_str)
      .unwrap_or("*");
    let checksum_sha256 = upload
      .get("checksum_sha256")
      .and_then(Value::as_str)
      .unwrap_or("");

    let mut headers = vec![
      ("Content-Type", content_type),
      ("If-None-Match", if_none_match),
    ];
    if !checksum_sha256.is_empty() {
      headers.push(("x-amz-checksum-sha256", checksum_sha256));
    }
    let status = put_presigned_bytes(upload_url, &headers, bytes, 60).await?;
    if !(200..300).contains(&status) && status != 412 {
      return Err(format!("image storage upload failed (HTTP {status})"));
    }

    let complete_raw = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/files/complete"),
        &json!({
          "object_key": object_key,
          "file_name": clean_name,
          "mime_type": mime_type,
          "byte_size": bytes.len() as i64,
        }),
        API_TIMEOUT_SECS,
      )
      .await?;
    let complete_val: Value =
      serde_json::from_str(&complete_raw).map_err(|e| format!("invalid complete response: {e}"))?;
    parse_uploaded_file_value(&complete_val, clean_name)
  }

  /// Re-host an external image URL into `workspace_id` server-side
  /// (`POST /api/workspaces/{ws}/files/import-url`).
  pub async fn import_image_url(
    &self,
    workspace_id: Uuid,
    url: &str,
  ) -> Result<UploadedFile, String> {
    let trimmed = url.trim();
    if let Some((ws, file_id, name)) = parse_mica_blob_link(trimmed, self.endpoints.base_url())
      && ws == workspace_id
    {
      return Ok(UploadedFile {
        file_id: file_id.clone(),
        name: name.unwrap_or_else(|| "image.png".to_string()),
        download_url: self.file_blob_url(workspace_id, &file_id, None),
      });
    }
    let raw = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/files/import-url"),
        &json!({ "url": trimmed }),
        API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value =
      serde_json::from_str(&raw).map_err(|e| format!("invalid import-url response: {e}"))?;
    parse_uploaded_file_value(&val, "image.png")
  }

  /// Resolve a batch of `file_id`s to fresh signed download URLs
  /// (`POST /api/workspaces/{ws}/files/resolve`).
  pub async fn resolve_files(
    &self,
    workspace_id: Uuid,
    file_ids: &[String],
  ) -> Result<std::collections::HashMap<String, String>, String> {
    if file_ids.is_empty() {
      return Ok(std::collections::HashMap::new());
    }
    let raw = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/files/resolve"),
        &json!({ "ids": file_ids }),
        API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value =
      serde_json::from_str(&raw).map_err(|e| format!("invalid resolve response: {e}"))?;
    let mut out = std::collections::HashMap::new();
    if let Some(arr) = val.get("files").and_then(Value::as_array) {
      for item in arr {
        let id = item
          .get("file")
          .and_then(|f| f.get("id"))
          .and_then(Value::as_str);
        let url = item.get("download_url").and_then(Value::as_str);
        if let (Some(id), Some(url)) = (id, url) {
          out.insert(id.to_string(), url.to_string());
        }
      }
    }
    Ok(out)
  }

  // ── Session & SyncEngine Lifecycle ──────────────────────────────────────

  /// Clear stored credentials and advance [`ClaimTracker`] back to [`WorldOrigin::Local`].
  pub fn logout(&mut self) {
    self.session = Arc::default();
    self.config.access_token = None;
    self.user_id = None;
    self.display_name = None;
    self.avatar_version = None;
    self.refresh_token = None;
    self.config.email = None;
    self.phase = SyncPhase::Offline;
    self.claims.switch_account(WorldOrigin::Local);
  }

  /// Update the target server URL. Clears auth if the host changed so tokens
  /// never leak across servers.
  pub fn set_server_url(&mut self, server_url: impl Into<String>) {
    let next_endpoints = ApiEndpoints::new(server_url.into().trim());
    let changed = next_endpoints.base_url() != self.endpoints.base_url();
    self.endpoints = next_endpoints;
    self.config.server_url = self.endpoints.base_url().to_string();
    if changed && (self.is_authenticated() || self.refresh_token.is_some()) {
      self.logout();
    }
  }

  /// Current derived sync status label for UI chrome.
  pub fn sync_phase_label(&self) -> String {
    if !self.is_authenticated() {
      return if cfg!(target_arch = "wasm32") {
        "Offline".to_string()
      } else {
        "Local Only".to_string()
      };
    }
    match self.phase {
      SyncPhase::Synced => "Synced".to_string(),
      SyncPhase::Syncing => "Syncing".to_string(),
      SyncPhase::Offline => "Offline".to_string(),
    }
  }

  /// Current [`SyncPhase`] tracked by this connector.
  pub fn sync_phase(&self) -> SyncPhase {
    self.phase
  }

  /// Update the connector's tracked [`SyncPhase`].
  pub fn set_sync_phase(&mut self, phase: SyncPhase) {
    self.phase = phase;
  }

  /// Construct a Sans-I/O [`SyncEngine`] for `doc_id` backed by [`MemoryMirrorStorage`].
  pub fn create_doc_sync(&self, doc_id: &str, client_id: u64, self_name: &str) -> SyncEngine {
    self.create_doc_sync_with_storage(
      doc_id,
      client_id,
      self_name,
      Box::new(MemoryMirrorStorage::new()),
    )
  }

  /// Construct a Sans-I/O [`SyncEngine`] for `doc_id` with a caller-supplied [`SyncStorage`].
  pub fn create_doc_sync_with_storage(
    &self,
    doc_id: &str,
    client_id: u64,
    self_name: &str,
    storage: Box<dyn SyncStorage>,
  ) -> SyncEngine {
    let name_opt = if self_name.trim().is_empty() {
      self
        .config
        .email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
    } else {
      Some(self_name.trim().to_string())
    };
    SyncEngine::new(
      SyncConfig {
        client_id: Some(client_id),
        self_name: name_opt,
        document_id: Some(doc_id.to_string()),
        restore_unacked: Vec::new(),
      },
      Some(storage),
    )
  }

  /// Feed a local CRDT update into a Sans-I/O [`SyncEngine`] and return [`SyncEffect`]s.
  pub fn push_local_update(engine: &mut SyncEngine, update: Vec<u8>) -> Vec<SyncEffect> {
    engine.handle_event(SyncEvent::ApplyLocalDiff(update))
  }

  /// Normalized server base URL (without trailing slash).
  pub fn server_url(&self) -> &str {
    self.endpoints.base_url()
  }

  /// Whether a non-empty access token is currently held.
  pub fn is_authenticated(&self) -> bool {
    self
      .config
      .access_token
      .as_deref()
      .is_some_and(|t| !t.trim().is_empty())
  }

  /// Human-readable account badge for the UI header/settings panel.
  pub fn account_label(&self) -> String {
    if !self.is_authenticated() {
      return if cfg!(target_arch = "wasm32") {
        "Not signed in".to_string()
      } else {
        "Local Vault".to_string()
      };
    }
    self
      .config
      .email
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(String::from)
      .unwrap_or_else(|| "Signed in".to_string())
  }

  /// Borrow the active [`ClaimTracker`] generation guard.
  pub fn claims(&self) -> &ClaimTracker {
    &self.claims
  }

  /// Borrow the underlying [`CloudConfig`].
  pub fn config(&self) -> &CloudConfig {
    &self.config
  }

  /// Borrow the single-source [`ApiEndpoints`] builder.
  pub fn endpoints(&self) -> &ApiEndpoints {
    &self.endpoints
  }

  fn require_server(&self) -> Result<&str, String> {
    let base = self.endpoints.base_url();
    if base.is_empty() {
      return Err("server URL is empty".to_string());
    }
    Ok(base)
  }

  fn require_auth(&self) -> Result<(&str, Option<&str>), String> {
    let base = self.require_server()?;
    let token = self
      .config
      .access_token
      .as_deref()
      .map(str::trim)
      .filter(|t| !t.is_empty());
    // On Web (`wasm32`), sibling browser tabs may clear a stale in-memory
    // Bearer token after rotating shared `HttpOnly` cookies; `fetch_request` /
    // `fetch_put_bytes` include `credentials: "same-origin"` so requests without
    // an Authorization header still carry the fresh cookie.
    if token.is_none() && !cfg!(target_arch = "wasm32") {
      return Err("authentication required".to_string());
    }
    Ok((base, token))
  }

  pub(crate) async fn authed_get(&self, path: &str, timeout_secs: u64) -> Result<String, String> {
    let (base, token) = self.require_auth()?;
    send_http("GET", &format!("{base}{path}"), token, None, timeout_secs)
      .await
      .map_err(|e| format!("GET {path} failed: {e}"))
  }

  pub(crate) async fn authed_post_json(
    &self,
    path: &str,
    payload: &Value,
    timeout_secs: u64,
  ) -> Result<String, String> {
    let (base, token) = self.require_auth()?;
    send_http(
      "POST",
      &format!("{base}{path}"),
      token,
      Some(payload),
      timeout_secs,
    )
    .await
    .map_err(|e| format!("POST {path} failed: {e}"))
  }

  pub(crate) async fn authed_patch_json(
    &self,
    path: &str,
    payload: &Value,
    timeout_secs: u64,
  ) -> Result<String, String> {
    let (base, token) = self.require_auth()?;
    send_http(
      "PATCH",
      &format!("{base}{path}"),
      token,
      Some(payload),
      timeout_secs,
    )
    .await
    .map_err(|e| format!("PATCH {path} failed: {e}"))
  }

  pub(crate) async fn authed_put_json(
    &self,
    path: &str,
    payload: &Value,
    timeout_secs: u64,
  ) -> Result<String, String> {
    let (base, token) = self.require_auth()?;
    send_http(
      "PUT",
      &format!("{base}{path}"),
      token,
      Some(payload),
      timeout_secs,
    )
    .await
    .map_err(|e| format!("PUT {path} failed: {e}"))
  }

  pub(crate) async fn authed_delete(
    &self,
    path: &str,
    timeout_secs: u64,
  ) -> Result<String, String> {
    let (base, token) = self.require_auth()?;
    send_http(
      "DELETE",
      &format!("{base}{path}"),
      token,
      None,
      timeout_secs,
    )
    .await
    .map_err(|e| format!("DELETE {path} failed: {e}"))
  }

  async fn authed_delete_json(
    &self,
    path: &str,
    payload: &Value,
    timeout_secs: u64,
  ) -> Result<String, String> {
    let (base, token) = self.require_auth()?;
    send_http(
      "DELETE",
      &format!("{base}{path}"),
      token,
      Some(payload),
      timeout_secs,
    )
    .await
    .map_err(|e| format!("DELETE {path} failed: {e}"))
  }

  async fn authed_put_bytes(
    &self,
    path: &str,
    content_type: &str,
    body: &[u8],
    timeout_secs: u64,
  ) -> Result<String, String> {
    let (base, token) = self.require_auth()?;
    send_put_bytes(
      &format!("{base}{path}"),
      token,
      content_type,
      body,
      timeout_secs,
    )
    .await
    .map_err(|e| format!("PUT {path} failed: {e}"))
  }
}

#[cfg(not(target_arch = "wasm32"))]
static SHARED_HTTP_AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();

#[cfg(not(target_arch = "wasm32"))]
fn shared_http_agent() -> &'static ureq::Agent {
  SHARED_HTTP_AGENT.get_or_init(|| {
    ureq::Agent::config_builder()
      .max_idle_connections(16)
      .max_idle_connections_per_host(8)
      .build()
      .into()
  })
}

#[cfg(not(target_arch = "wasm32"))]
async fn send_http(
  method: &str,
  url: &str,
  bearer_token: Option<&str>,
  json_body: Option<&Value>,
  timeout_secs: u64,
) -> Result<String, String> {
  let method_owned = method.to_string();
  let url_owned = url.to_string();
  let token_owned = bearer_token.map(str::to_string);
  let body_owned = json_body.cloned();
  run_blocking(move || {
    send_http_blocking(
      &method_owned,
      &url_owned,
      token_owned.as_deref(),
      body_owned.as_ref(),
      timeout_secs,
    )
  })
  .await
}

#[cfg(not(target_arch = "wasm32"))]
const GET_RETRY_DELAYS_MS: [u64; 2] = [250, 600];

#[cfg(not(target_arch = "wasm32"))]
fn is_retryable_get_error(err: &ureq::Error) -> bool {
  match err {
    ureq::Error::HostNotFound => true,
    ureq::Error::Io(io_err) => {
      // Windows Winsock WSATRY_AGAIN (11002): temporary DNS lookup failure
      // frequently hit after laptop wake or Wi-Fi/VPN handover.
      if io_err.raw_os_error() == Some(11002) {
        return true;
      }
      matches!(
        io_err.kind(),
        std::io::ErrorKind::ConnectionReset
          | std::io::ErrorKind::ConnectionAborted
          | std::io::ErrorKind::BrokenPipe
          | std::io::ErrorKind::UnexpectedEof
          | std::io::ErrorKind::Interrupted
          | std::io::ErrorKind::TimedOut
      )
    }
    _ => false,
  }
}

#[cfg(not(target_arch = "wasm32"))]
fn http_error(err: ureq::Error) -> String {
  match err {
    ureq::Error::StatusCode(code) => format!("HTTP {code}"),
    other => other.to_string(),
  }
}

#[cfg(not(target_arch = "wasm32"))]
fn send_http_blocking(
  method: &str,
  url: &str,
  bearer_token: Option<&str>,
  json_body: Option<&Value>,
  timeout_secs: u64,
) -> Result<String, String> {
  let agent = shared_http_agent();
  let timeout = Duration::from_secs(timeout_secs);
  let auth_header = bearer_token
    .map(str::trim)
    .filter(|t| !t.is_empty())
    .map(|t| format!("Bearer {t}"));

  if method == "GET" {
    let deadline = Instant::now() + timeout;
    let mut attempt = 0usize;
    loop {
      let remaining = deadline.saturating_duration_since(Instant::now());
      if remaining.is_zero() {
        return Err("timeout".to_string());
      }
      let mut req = agent
        .get(url)
        .config()
        .timeout_global(Some(remaining))
        .build();
      if let Some(h) = &auth_header {
        req = req.header("Authorization", h);
      }
      match req.call() {
        Ok(mut resp) => return Ok(resp.body_mut().read_to_string().unwrap_or_default()),
        Err(err) => {
          if attempt < GET_RETRY_DELAYS_MS.len() && is_retryable_get_error(&err) {
            let delay = Duration::from_millis(GET_RETRY_DELAYS_MS[attempt]);
            attempt += 1;
            let left = deadline.saturating_duration_since(Instant::now());
            if left > delay + Duration::from_millis(500) {
              std::thread::sleep(delay);
              continue;
            }
          }
          return Err(http_error(err));
        }
      }
    }
  }

  let mut resp = match method {
    "DELETE" => {
      let mut req = agent
        .delete(url)
        .config()
        .timeout_global(Some(timeout))
        .build();
      if let Some(h) = &auth_header {
        req = req.header("Authorization", h);
      }
      match json_body {
        Some(payload) => req
          .force_send_body()
          .send_json(payload)
          .map_err(http_error)?,
        None => req.call().map_err(http_error)?,
      }
    }
    "POST" => {
      let mut req = agent
        .post(url)
        .config()
        .timeout_global(Some(timeout))
        .build();
      if let Some(h) = &auth_header {
        req = req.header("Authorization", h);
      }
      match json_body {
        Some(payload) => req.send_json(payload).map_err(http_error)?,
        None => req.send_empty().map_err(http_error)?,
      }
    }
    "PATCH" => {
      let mut req = agent
        .patch(url)
        .config()
        .timeout_global(Some(timeout))
        .build();
      if let Some(h) = &auth_header {
        req = req.header("Authorization", h);
      }
      req = req.header("X-Mica-Client", "desktop");
      match json_body {
        Some(payload) => req.send_json(payload).map_err(http_error)?,
        None => req.send_empty().map_err(http_error)?,
      }
    }
    "PUT" => {
      let mut req = agent
        .put(url)
        .config()
        .timeout_global(Some(timeout))
        .build();
      if let Some(h) = &auth_header {
        req = req.header("Authorization", h);
      }
      req = req.header("X-Mica-Client", "desktop");
      match json_body {
        Some(payload) => req.send_json(payload).map_err(http_error)?,
        None => req.send_empty().map_err(http_error)?,
      }
    }
    other => return Err(format!("unsupported HTTP method {other}")),
  };
  Ok(resp.body_mut().read_to_string().unwrap_or_default())
}

#[cfg(target_arch = "wasm32")]
async fn send_http(
  method: &str,
  url: &str,
  bearer_token: Option<&str>,
  json_body: Option<&Value>,
  timeout_secs: u64,
) -> Result<String, String> {
  let serialized = match json_body {
    Some(payload) => Some(
      serde_json::to_string(payload)
        .map_err(|e| format!("failed to serialize request body: {e}"))?,
    ),
    None => None,
  };
  crate::web_runtime::fetch_request(
    method,
    url,
    bearer_token,
    serialized.as_deref(),
    timeout_secs,
  )
  .await
}

#[cfg(not(target_arch = "wasm32"))]
async fn send_put_bytes(
  url: &str,
  bearer_token: Option<&str>,
  content_type: &str,
  body: &[u8],
  timeout_secs: u64,
) -> Result<String, String> {
  let url_owned = url.to_string();
  let token_owned = bearer_token.map(str::to_string);
  let ct_owned = content_type.to_string();
  let body_owned = body.to_vec();
  run_blocking(move || {
    let agent = shared_http_agent();
    let timeout = Some(Duration::from_secs(timeout_secs));
    let mut req = agent
      .put(&url_owned)
      .config()
      .timeout_global(timeout)
      .build();
    if let Some(tok) = token_owned
      .as_deref()
      .map(str::trim)
      .filter(|t| !t.is_empty())
    {
      req = req.header("Authorization", &format!("Bearer {tok}"));
    }
    req = req.header("Content-Type", &ct_owned);
    let mut resp = req.send(body_owned.as_slice()).map_err(http_error)?;
    Ok(resp.body_mut().read_to_string().unwrap_or_default())
  })
  .await
}

#[cfg(target_arch = "wasm32")]
async fn send_put_bytes(
  url: &str,
  bearer_token: Option<&str>,
  content_type: &str,
  body: &[u8],
  timeout_secs: u64,
) -> Result<String, String> {
  crate::web_runtime::fetch_put_bytes(url, bearer_token, content_type, body, timeout_secs).await
}

pub(crate) fn parse_uploaded_file_value(
  val: &Value,
  fallback_name: &str,
) -> Result<UploadedFile, String> {
  let file_obj = val.get("file").unwrap_or(val);
  let file_id = file_obj
    .get("id")
    .and_then(Value::as_str)
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .ok_or_else(|| "file response missing file.id".to_string())?
    .to_string();
  let name = file_obj
    .get("original_name")
    .or_else(|| file_obj.get("name"))
    .and_then(Value::as_str)
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .unwrap_or(fallback_name)
    .to_string();
  let download_url = val
    .get("download_url")
    .and_then(Value::as_str)
    .unwrap_or_default()
    .to_string();
  Ok(UploadedFile {
    file_id,
    name,
    download_url,
  })
}

/// Download raw binary bytes from `url` (supports redirects; returns `(bytes, content_type)`).
#[cfg(not(target_arch = "wasm32"))]
pub async fn download_url_bytes(url: &str, timeout_secs: u64) -> Result<(Vec<u8>, String), String> {
  let url_owned = url.to_string();
  run_blocking(move || {
    let agent = shared_http_agent();
    let timeout = Some(Duration::from_secs(timeout_secs));
    let mut resp = agent
      .get(&url_owned)
      .config()
      .timeout_global(timeout)
      .build()
      .call()
      .map_err(|e| e.to_string())?;
    let content_type = resp
      .headers()
      .get("content-type")
      .and_then(|v| v.to_str().ok())
      .unwrap_or("")
      .to_string();
    let bytes = resp
      .body_mut()
      .with_config()
      .limit(50 * 1024 * 1024)
      .read_to_vec()
      .map_err(|e| e.to_string())?;
    Ok((bytes, content_type))
  })
  .await
}

/// Download raw binary bytes from `url` on WebAssembly via `window.fetch`.
#[cfg(target_arch = "wasm32")]
pub async fn download_url_bytes(url: &str, timeout_secs: u64) -> Result<(Vec<u8>, String), String> {
  crate::web_runtime::fetch_bytes(url, timeout_secs).await
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn put_presigned_bytes(
  url: &str,
  headers_kv: &[(&str, &str)],
  body: &[u8],
  timeout_secs: u64,
) -> Result<u16, String> {
  let url_owned = url.to_string();
  let headers_owned: Vec<(String, String)> = headers_kv
    .iter()
    .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
    .collect();
  let body_owned = body.to_vec();
  run_blocking(move || {
    let agent = shared_http_agent();
    let timeout = Some(Duration::from_secs(timeout_secs));
    let mut req = agent
      .put(&url_owned)
      .config()
      .timeout_global(timeout)
      .http_status_as_error(false)
      .build();
    for (k, v) in &headers_owned {
      req = req.header(k.as_str(), v.as_str());
    }
    let resp = req.send(body_owned.as_slice()).map_err(|e| e.to_string())?;
    Ok(resp.status().as_u16())
  })
  .await
}

#[cfg(target_arch = "wasm32")]
pub(crate) async fn put_presigned_bytes(
  url: &str,
  headers_kv: &[(&str, &str)],
  body: &[u8],
  timeout_secs: u64,
) -> Result<u16, String> {
  crate::web_runtime::put_presigned_bytes(url, headers_kv, body, timeout_secs).await
}

fn j_str(v: &Value, key: &str) -> String {
  v.get(key)
    .and_then(Value::as_str)
    .unwrap_or_default()
    .to_string()
}

fn j_opt_str(v: &Value, key: &str) -> Option<String> {
  v.get(key).and_then(Value::as_str).map(String::from)
}

fn format_health_summary(raw_body: &str) -> String {
  let trimmed = raw_body.trim();
  if let Ok(val) = serde_json::from_str::<Value>(trimmed)
    && let Some(status) = val.get("status").and_then(Value::as_str)
  {
    return match val.get("version").and_then(Value::as_str) {
      Some(version) => format!("{status} (v{version})"),
      None => status.to_string(),
    };
  }
  if trimmed.is_empty() {
    "ok".to_string()
  } else {
    trimmed.to_string()
  }
}

fn parse_probe_meta(raw_body: &str) -> ServerProbeMeta {
  let Ok(val) = serde_json::from_str::<Value>(raw_body.trim()) else {
    return ServerProbeMeta {
      reachable: true,
      version: None,
      registration_open: None,
    };
  };
  ServerProbeMeta {
    reachable: true,
    version: j_opt_str(&val, "version"),
    registration_open: val.get("registration_open").and_then(Value::as_bool),
  }
}

fn parse_register_user(raw_body: &str, email: &str, display_name: &str) -> CloudUser {
  let fallback = if display_name.is_empty() {
    email
  } else {
    display_name
  };
  let Ok(val) = serde_json::from_str::<Value>(raw_body.trim()) else {
    return CloudUser {
      id: None,
      email: email.into(),
      display_name: fallback.into(),
      verified: false,
      avatar_version: None,
    };
  };
  if let Some(u) = val.get("user") {
    return CloudUser {
      id: j_opt_str(u, "id"),
      email: j_opt_str(u, "email").unwrap_or_else(|| email.into()),
      display_name: j_opt_str(u, "display_name").unwrap_or_else(|| fallback.into()),
      verified: val.get("verified").and_then(Value::as_bool).unwrap_or(true),
      avatar_version: j_opt_str(u, "avatar_version")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty()),
    };
  }
  CloudUser {
    id: j_opt_str(&val, "id"),
    email: j_opt_str(&val, "email").unwrap_or_else(|| email.into()),
    display_name: j_opt_str(&val, "display_name").unwrap_or_else(|| fallback.into()),
    verified: val
      .get("verified")
      .and_then(Value::as_bool)
      .unwrap_or(false),
    avatar_version: j_opt_str(&val, "avatar_version")
      .map(|s| s.trim().to_string())
      .filter(|s| !s.is_empty()),
  }
}

fn parse_share_state(raw_body: &str, base_url: &str) -> Result<ShareState, String> {
  let val: Value =
    serde_json::from_str(raw_body.trim()).map_err(|e| format!("invalid share response: {e}"))?;
  let shared = val.get("shared").and_then(Value::as_bool).unwrap_or(false);
  let token = j_opt_str(&val, "token")
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty());
  let url = j_opt_str(&val, "url")
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty())
    .or_else(|| {
      shared
        .then(|| {
          token
            .as_deref()
            .map(|t| format!("{}/s/{t}", base_url.trim_end_matches('/')))
        })
        .flatten()
    });
  Ok(ShareState { shared, token, url })
}

fn parse_comment_item(val: &Value) -> CommentItem {
  CommentItem {
    id: j_str(val, "id"),
    author_id: j_str(val, "author_id"),
    author_name: j_str(val, "author_name"),
    body: j_str(val, "body"),
    created_at: j_str(val, "created_at"),
    edited_at: j_opt_str(val, "edited_at"),
  }
}

fn parse_comment_thread(val: &Value) -> Result<CommentThread, String> {
  let status = j_opt_str(val, "status").unwrap_or_else(|| "open".into());
  let resolved = val
    .get("resolved")
    .and_then(Value::as_bool)
    .unwrap_or_else(|| status.eq_ignore_ascii_case("resolved"));
  let anchor = val.get("anchor");
  let a_str = |k: &str| {
    anchor
      .and_then(|a| a.get(k))
      .or_else(|| val.get(k))
      .and_then(Value::as_str)
      .map(String::from)
  };
  let a_u32 = |k: &str| {
    anchor
      .and_then(|a| a.get(k))
      .or_else(|| val.get(k))
      .and_then(Value::as_u64)
      .map(|n| n as u32)
  };
  let comments = val
    .get("comments")
    .and_then(Value::as_array)
    .map(|arr| arr.iter().map(parse_comment_item).collect())
    .unwrap_or_default();

  Ok(CommentThread {
    id: j_str(val, "id"),
    status,
    quote: j_str(val, "quote"),
    created_by: j_str(val, "created_by"),
    created_at: j_str(val, "created_at"),
    resolved,
    resolved_by: j_opt_str(val, "resolved_by"),
    resolved_at: j_opt_str(val, "resolved_at"),
    start_block: a_str("start_block"),
    start_offset: a_u32("start_offset"),
    end_block: a_str("end_block"),
    end_offset: a_u32("end_offset"),
    comments,
  })
}

fn parse_comment_threads(raw_body: &str) -> Result<Vec<CommentThread>, String> {
  let val: Value =
    serde_json::from_str(raw_body.trim()).map_err(|e| format!("invalid comments response: {e}"))?;
  let arr = val
    .get("threads")
    .and_then(Value::as_array)
    .or_else(|| val.as_array())
    .ok_or_else(|| "comments response missing threads array".to_string())?;
  arr.iter().map(parse_comment_thread).collect()
}

fn parse_token_info(val: &Value) -> ApiTokenInfo {
  let can_write = val
    .get("can_write")
    .and_then(Value::as_bool)
    .unwrap_or_else(|| {
      val
        .get("scopes")
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().any(|s| s.as_str() == Some("write")))
    });
  ApiTokenInfo {
    id: j_str(val, "id"),
    name: j_str(val, "name"),
    can_write,
    created_at: j_str(val, "created_at"),
    expires_at: j_opt_str(val, "expires_at"),
    last_used_at: j_opt_str(val, "last_used_at"),
  }
}

fn parse_token_list(raw_body: &str) -> Result<Vec<ApiTokenInfo>, String> {
  let val: Value =
    serde_json::from_str(raw_body.trim()).map_err(|e| format!("invalid token list: {e}"))?;
  let arr = val
    .get("tokens")
    .and_then(Value::as_array)
    .or_else(|| val.as_array())
    .ok_or_else(|| "token list response missing tokens array".to_string())?;
  Ok(arr.iter().map(parse_token_info).collect())
}

fn parse_created_token(raw_body: &str) -> Result<CreatedApiToken, String> {
  let val: Value =
    serde_json::from_str(raw_body.trim()).map_err(|e| format!("invalid created token: {e}"))?;
  Ok(CreatedApiToken {
    info: parse_token_info(&val),
    token: j_str(&val, "token"),
  })
}

fn parse_ai_providers(raw_body: &str) -> Result<Vec<AiProviderConfig>, String> {
  let val: Value = serde_json::from_str(raw_body.trim())
    .map_err(|e| format!("invalid AI settings response: {e}"))?;
  let active_id = j_str(&val, "provider_id");
  let active_hint = j_str(&val, "key_hint");

  if let Some(arr) = val
    .get("configured_providers")
    .and_then(Value::as_array)
    .filter(|a| !a.is_empty())
  {
    return Ok(
      arr
        .iter()
        .map(|item| {
          let id = j_opt_str(item, "provider_id")
            .or_else(|| j_opt_str(item, "id"))
            .unwrap_or_default();
          let name = j_opt_str(item, "name")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| id.clone());
          let active = item
            .get("active")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| !active_id.is_empty() && id == active_id);
          let key_tail = j_opt_str(item, "key_tail")
            .or_else(|| j_opt_str(item, "key_hint"))
            .unwrap_or_else(|| {
              if active {
                active_hint.clone()
              } else {
                String::new()
              }
            });
          AiProviderConfig {
            id,
            name,
            base_url: j_str(item, "base_url"),
            protocol: j_opt_str(item, "protocol")
              .or_else(|| j_opt_str(item, "provider"))
              .unwrap_or_else(|| "openai".into()),
            has_key: item
              .get("has_key")
              .and_then(Value::as_bool)
              .unwrap_or(false),
            key_tail,
            model: j_str(item, "model"),
            active,
          }
        })
        .collect(),
    );
  }

  if val
    .get("configured")
    .and_then(Value::as_bool)
    .unwrap_or(false)
    && !active_id.is_empty()
  {
    return Ok(vec![AiProviderConfig {
      id: active_id.clone(),
      name: active_id,
      base_url: j_str(&val, "base_url"),
      protocol: j_opt_str(&val, "provider").unwrap_or_else(|| "openai".into()),
      has_key: val.get("has_key").and_then(Value::as_bool).unwrap_or(false),
      key_tail: active_hint,
      model: j_str(&val, "model"),
      active: true,
    }]);
  }
  Ok(Vec::new())
}

fn parse_member_list(raw_body: &str) -> Result<Vec<WorkspaceMemberInfo>, String> {
  let val: Value =
    serde_json::from_str(raw_body.trim()).map_err(|e| format!("invalid members response: {e}"))?;
  let arr = val
    .get("members")
    .and_then(Value::as_array)
    .or_else(|| val.as_array())
    .ok_or_else(|| "members response missing members array".to_string())?;
  Ok(
    arr
      .iter()
      .map(|m| WorkspaceMemberInfo {
        user_id: j_str(m, "user_id"),
        email: j_str(m, "email"),
        display_name: j_str(m, "display_name"),
        role: j_opt_str(m, "role").unwrap_or_else(|| "viewer".into()),
        joined_at: j_str(m, "joined_at"),
        avatar_version: j_opt_str(m, "avatar_version"),
      })
      .collect(),
  )
}

fn parse_invitation(val: &Value) -> WorkspaceInvitationInfo {
  WorkspaceInvitationInfo {
    id: j_str(val, "id"),
    workspace_id: j_str(val, "workspace_id"),
    workspace_name: j_opt_str(val, "workspace_name"),
    email: j_opt_str(val, "email"),
    role: j_opt_str(val, "role").unwrap_or_else(|| "viewer".into()),
    invited_by: j_opt_str(val, "invited_by_name").or_else(|| j_opt_str(val, "invited_by")),
    created_at: j_str(val, "created_at"),
  }
}

fn parse_invitation_list(raw_body: &str) -> Result<Vec<WorkspaceInvitationInfo>, String> {
  let val: Value = serde_json::from_str(raw_body.trim())
    .map_err(|e| format!("invalid invitations response: {e}"))?;
  let arr = val
    .get("invitations")
    .and_then(Value::as_array)
    .or_else(|| val.as_array())
    .ok_or_else(|| "invitations response missing invitations array".to_string())?;
  Ok(arr.iter().map(parse_invitation).collect())
}

fn parse_graph_payload(raw_body: &str) -> Result<CloudGraphPayload, String> {
  let val: Value =
    serde_json::from_str(raw_body.trim()).map_err(|e| format!("invalid graph response: {e}"))?;
  let nodes = val
    .get("nodes")
    .and_then(Value::as_array)
    .map(|arr| {
      arr
        .iter()
        .map(|n| CloudGraphNode {
          view_id: j_str(n, "view_id"),
          name: j_str(n, "name"),
          degree: n.get("degree").and_then(Value::as_i64).unwrap_or(0),
        })
        .collect()
    })
    .unwrap_or_default();
  let edges = val
    .get("edges")
    .and_then(Value::as_array)
    .map(|arr| {
      arr
        .iter()
        .map(|e| CloudGraphEdge {
          source: j_str(e, "source"),
          target: j_str(e, "target"),
        })
        .collect()
    })
    .unwrap_or_default();
  Ok(CloudGraphPayload {
    nodes,
    edges,
    unlinked: val.get("unlinked").and_then(Value::as_i64).unwrap_or(0),
  })
}

/// Run a blocking HTTP / I/O closure on a dedicated OS thread without stalling
/// the UI event loop, waking the awaiting `nsh` task immediately on completion.
#[cfg(not(target_arch = "wasm32"))]
pub async fn run_blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
  use std::future::Future;
  use std::pin::Pin;
  use std::sync::{Arc, Mutex};
  use std::task::{Context, Poll, Waker};

  struct Slot<T> {
    result: Option<T>,
    waker: Option<Waker>,
  }

  struct BlockingFuture<T> {
    slot: Arc<Mutex<Slot<T>>>,
  }

  impl<T> Future for BlockingFuture<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
      let mut guard = self.slot.lock().unwrap_or_else(|e| e.into_inner());
      if let Some(value) = guard.result.take() {
        Poll::Ready(value)
      } else {
        guard.waker = Some(cx.waker().clone());
        Poll::Pending
      }
    }
  }

  let slot = Arc::new(Mutex::new(Slot {
    result: None,
    waker: None,
  }));
  let worker_slot = Arc::clone(&slot);
  let _ = std::thread::Builder::new()
    .name("mica-net".into())
    .spawn(move || {
      let value = f();
      let waker = {
        let mut guard = worker_slot.lock().unwrap_or_else(|e| e.into_inner());
        guard.result = Some(value);
        guard.waker.take()
      };
      if let Some(w) = waker {
        w.wake();
      }
    });

  BlockingFuture { slot }.await
}

/// WebAssembly fallback: cloud blocking calls already return immediate errors
/// on `wasm32`, so run inline without spawning a thread.
#[cfg(target_arch = "wasm32")]
pub async fn run_blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
  f()
}

#[cfg(test)]
mod tests {
  use super::*;
  #[cfg(not(target_arch = "wasm32"))]
  use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
  };

  #[cfg(not(target_arch = "wasm32"))]
  fn mock_conn(
    status: &'static str,
    body: &str,
    authed: bool,
  ) -> (CloudConnector, String, thread::JoinHandle<String>) {
    let body = body.to_string();
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind localhost");
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
      let (mut stream, _) = listener.accept().unwrap();
      let (mut raw, mut buf, mut hdr_end, mut clen, mut chunked) =
        (Vec::new(), [0u8; 4096], None, 0usize, false);
      loop {
        let n = stream.read(&mut buf).unwrap_or(0);
        if n == 0 {
          break;
        }
        raw.extend_from_slice(&buf[..n]);
        if hdr_end.is_none()
          && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
        {
          hdr_end = Some(pos + 4);
          for line in String::from_utf8_lossy(&raw[..pos + 4]).lines() {
            if let Some((k, v)) = line.split_once(':') {
              if k.eq_ignore_ascii_case("content-length") {
                clen = v.trim().parse().unwrap_or(0);
              } else if k.eq_ignore_ascii_case("transfer-encoding")
                && v.to_ascii_lowercase().contains("chunked")
              {
                chunked = true;
              }
            }
          }
        }
        if let Some(end) = hdr_end {
          if chunked {
            if raw[end..].windows(5).any(|w| w == b"0\r\n\r\n") {
              break;
            }
          } else if raw.len() >= end + clen {
            break;
          }
        }
      }
      let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
      );
      let _ = stream.write_all(resp.as_bytes());
      let _ = stream.flush();
      String::from_utf8_lossy(&raw).to_string()
    });
    let url = format!("http://{addr}");
    let conn = CloudConnector::new(CloudConfig {
      server_url: url.clone(),
      access_token: authed.then(|| "jwt".to_string()),
      email: authed.then(|| "a@mica.dev".to_string()),
    });
    (conn, url, handle)
  }

  #[test]
  fn auth_status_is_read_from_the_transport_error_and_not_the_request_path() {
    let path = "GET /api/workspaces/401abc-403bad/board failed: ";
    assert!(!CloudConnector::is_unauthorized_error(&format!(
      "{path}connection reset"
    )));
    assert!(CloudConnector::is_unauthorized_error(&format!(
      "{path}http status: 401"
    )));
    assert!(CloudConnector::is_unauthorized_error(&format!(
      "{path}HTTP 401: login required"
    )));
    assert_eq!(
      CloudConnector::error_http_status(&format!("{path}HTTP 403: request failed: HTTP 401")),
      Some(403)
    );
    assert!(CloudConnector::is_unauthorized_error(
      "HTTP error: 401 Unauthorized"
    ));
    assert!(!CloudConnector::is_unauthorized_error("HTTP 4010"));
  }

  #[cfg(not(target_arch = "wasm32"))]
  #[test]
  fn ws_upgrade_and_expiry_close_refresh_only_the_mica_session() {
    use crate::ws_transport::{self, WsEvent};

    for (status, should_refresh) in [("401 Unauthorized", true), ("403 Forbidden", false)] {
      let (_, origin, server) = mock_conn(status, "", false);
      let (_socket, mut rx) = ws_transport::connect(
        &ws_transport::http_to_ws_url(&origin, "/ws/workspaces/401abc/views"),
        Some("expired"),
      );
      let event = block_on_test(rx.recv()).expect("upgrade response");
      assert!(matches!(event, WsEvent::Error(_)), "{event:?}");
      assert_eq!(
        event.requires_session_refresh(),
        should_refresh,
        "{event:?}"
      );
      server.join().unwrap();
    }
    assert!(WsEvent::Closed(4401, "token expired".into()).requires_session_refresh());
    assert!(!WsEvent::Closed(4403, "no longer a member".into()).requires_session_refresh());
    assert!(!WsEvent::Closed(1006, "network error".into()).requires_session_refresh());
  }

  #[cfg(not(target_arch = "wasm32"))]
  #[test]
  fn ai_endpoint_auth_response_is_distinct_from_upstream_provider_auth_errors() {
    for (status, should_refresh) in [("401 Unauthorized", true), ("502 Bad Gateway", false)] {
      let (conn, _, server) = mock_conn(status, r#"{"error":"AI provider error: HTTP 401"}"#, true);
      let err = block_on_test(conn.stream_ai_prompt("", "test")).unwrap_err();
      assert_eq!(
        CloudConnector::is_unauthorized_error(&err),
        should_refresh,
        "{err}"
      );
      server.join().unwrap();
    }
    assert!(!CloudConnector::is_unauthorized_error(
      "AI request unavailable: POST /api/ai/complete failed: HTTP 502: AI provider error: HTTP 401 Unauthorized"
    ));
    assert!(!CloudConnector::is_unauthorized_error(
      "AI provider error: HTTP 401 Unauthorized"
    ));
  }

  #[test]
  fn local_defaults_and_phase_labels() {
    let mut conn = CloudConnector::new(CloudConfig {
      server_url: "https://notes.example.com/".into(),
      access_token: None,
      email: None,
    });
    assert_eq!(conn.server_url(), "https://notes.example.com");
    assert!(!conn.is_authenticated());
    assert_eq!(
      (
        conn.account_label().as_str(),
        conn.sync_phase_label().as_str()
      ),
      ("Local Vault", "Local Only")
    );
    assert_eq!(conn.claims().capture().origin, WorldOrigin::Local);
    conn.set_sync_phase(SyncPhase::Synced);
    assert_eq!(conn.sync_phase_label(), "Local Only");
  }

  #[test]
  fn authenticated_config_and_logout_advance_claims() {
    let mut conn = CloudConnector::new(CloudConfig {
      server_url: "https://cloud.mica.test/".into(),
      access_token: Some("tok-123".into()),
      email: Some("dev@mica.test".into()),
    });
    assert!(conn.is_authenticated());
    assert_eq!(
      (
        conn.account_label().as_str(),
        conn.sync_phase_label().as_str()
      ),
      ("dev@mica.test", "Offline")
    );
    conn.set_sync_phase(SyncPhase::Syncing);
    assert_eq!(conn.sync_phase_label(), "Syncing");
    conn.set_sync_phase(SyncPhase::Synced);
    assert_eq!(conn.sync_phase_label(), "Synced");

    let cloud_claim = conn.claims().capture();
    assert_eq!(
      cloud_claim.origin,
      WorldOrigin::Cloud {
        server_url: "https://cloud.mica.test".into()
      }
    );
    conn.logout();
    assert!(!conn.is_authenticated() && !conn.claims().matches_account(&cloud_claim));
    assert_eq!(conn.claims().capture().origin, WorldOrigin::Local);
  }

  #[test]
  fn create_doc_sync_and_push_local_update() {
    let conn = CloudConnector::new(CloudConfig::default());
    let mut engine = conn.create_doc_sync("doc-1", 42, "Alice");
    let doc = mica_core::MicaDoc::from_blocks(
      "root",
      &[
        mica_core::Block::new("root", "page").with_children(vec!["b1".into()]),
        mica_core::Block::new("b1", "paragraph").with_text("Hello sync"),
      ],
    );
    let effects = CloudConnector::push_local_update(&mut engine, doc.encode_state());
    assert!(!effects.is_empty() && !engine.outbox_empty());
  }

  #[cfg(not(target_arch = "wasm32"))]
  fn block_on_test<F: std::future::Future>(fut: F) -> F::Output {
    use std::sync::{Arc, Condvar, Mutex};
    use std::task::{Context, Poll, Wake, Waker};
    struct CondWaker {
      ready: Mutex<bool>,
      cv: Condvar,
    }
    impl Wake for CondWaker {
      fn wake(self: Arc<Self>) {
        *self.ready.lock().unwrap() = true;
        self.cv.notify_all();
      }
    }
    let mut fut = Box::pin(fut);
    let wake = Arc::new(CondWaker {
      ready: Mutex::new(false),
      cv: Condvar::new(),
    });
    let waker = Waker::from(Arc::clone(&wake));
    let mut cx = Context::from_waker(&waker);
    loop {
      match fut.as_mut().poll(&mut cx) {
        Poll::Ready(out) => return out,
        Poll::Pending => {
          let mut g = wake.ready.lock().unwrap();
          while !*g {
            g = wake.cv.wait(g).unwrap();
          }
          *g = false;
        }
      }
    }
  }

  #[cfg(not(target_arch = "wasm32"))]
  #[test]
  fn probe_register_forgot_share_comments_tokens_ai_members_graph_and_ai_prompt() {
    block_on_test(async {
      let (ws, doc, tid) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());

      // 1. probe_server_meta, register, forgot_password
      let (_, probe_url, probe_h) = mock_conn(
        "200 OK",
        r#"{"status":"ready","version":"0.14.11","registration_open":true}"#,
        false,
      );
      let meta = CloudConnector::new(CloudConfig::default())
        .probe_server_meta(&probe_url)
        .await
        .unwrap();
      assert!(
        meta.reachable
          && meta.version.as_deref() == Some("0.14.11")
          && meta.registration_open == Some(true)
      );
      assert!(probe_h.join().unwrap().starts_with("GET /api/ready "));

      let (reg_c, _, reg_h) = mock_conn("200 OK", r#"{"verified":true}"#, false);
      let u = reg_c
        .register("new@mica.dev", "New User", "secret123")
        .await
        .unwrap();
      assert!(
        u.verified
          && u.email == "new@mica.dev"
          && reg_h
            .join()
            .unwrap()
            .starts_with("POST /api/auth/register ")
      );

      let (fp_c, _, fp_h) = mock_conn("204 No Content", "", false);
      fp_c.forgot_password("new@mica.dev").await.unwrap();
      assert!(
        fp_h
          .join()
          .unwrap()
          .starts_with("POST /api/auth/password/forgot ")
      );

      // 2. share create / get / delete
      let (sc, surl, sh) = mock_conn("200 OK", r#"{"shared":true,"token":"abc123"}"#, true);
      let share = sc.create_share(ws, doc).await.unwrap();
      assert!(share.shared && share.url.as_deref() == Some(format!("{surl}/s/abc123").as_str()));
      assert!(
        sh.join()
          .unwrap()
          .to_ascii_lowercase()
          .contains("authorization: bearer jwt")
      );
      let (gsc, _, _) = mock_conn("200 OK", r#"{"shared":true,"token":"abc123"}"#, true);
      assert!(gsc.get_share(ws, doc).await.unwrap().shared);
      let (dsc, _, _) = mock_conn("200 OK", r#"{"shared":false}"#, true);
      assert!(!dsc.delete_share(ws, doc).await.unwrap().shared);

      // 3. comments list / create / reply / resolve / delete
      let (lc, _, _) = mock_conn(
        "200 OK",
        r#"{"threads":[{"id":"t1","status":"open","quote":"hi","created_by":"u1","created_at":"2026-01-01T00:00:00Z","anchor":{"start_block":"b1","start_offset":0,"end_block":"b1","end_offset":2},"comments":[{"id":"c1","author_id":"u1","body":"Nice!","created_at":"2026-01-01T00:00:00Z"}]}]}"#,
        true,
      );
      let threads = lc.list_comments(ws, doc).await.unwrap();
      assert_eq!(threads.len(), 1);
      assert_eq!(threads[0].start_block.as_deref(), Some("b1"));
      assert_eq!(threads[0].comments[0].body, "Nice!");
      let (cc, _, _) = mock_conn(
        "200 OK",
        r#"{"id":"t2","status":"open","comments":[]}"#,
        true,
      );
      assert_eq!(
        cc.create_comment(ws, doc, "b1", 0, "b1", 5, "w", "Hello")
          .await
          .unwrap()
          .id,
        "t2"
      );
      let (rc, _, _) = mock_conn(
        "200 OK",
        r#"{"id":"c3","author_id":"u2","body":"Reply!"}"#,
        true,
      );
      assert_eq!(
        rc.reply_comment(ws, doc, tid, "Reply!").await.unwrap().body,
        "Reply!"
      );
      mock_conn("200 OK", r#"{"resolved":true}"#, true)
        .0
        .resolve_comment(ws, doc, tid, true)
        .await
        .unwrap();
      mock_conn("200 OK", r#"{"deleted":true}"#, true)
        .0
        .delete_comment(ws, doc, tid)
        .await
        .unwrap();

      // 4. tokens list / create / revoke
      let (tc, _, _) = mock_conn(
        "200 OK",
        r#"{"tokens":[{"id":"tk1","name":"CLI","scopes":["read","write"],"created_at":"2026-01-01T00:00:00Z"}]}"#,
        true,
      );
      assert!(tc.list_tokens().await.unwrap()[0].can_write);
      let (ctc, _, _) = mock_conn(
        "200 OK",
        r#"{"id":"tk2","name":"CI","scopes":["read"],"token":"mica_pat_secret","created_at":"2026-01-01T00:00:00Z"}"#,
        true,
      );
      assert_eq!(
        ctc.create_token("CI", false, Some(30)).await.unwrap().token,
        "mica_pat_secret"
      );
      mock_conn("204 No Content", "", true)
        .0
        .revoke_token("tk2")
        .await
        .unwrap();

      // 5. AI providers list / save / delete / models / prompt
      let ai_body = r#"{"configured":true,"provider_id":"deepseek","key_hint":"9f2a","configured_providers":[{"provider_id":"deepseek","has_key":true,"model":"deepseek-chat","base_url":"https://api.deepseek.com","protocol":"openai","active":true}]}"#;
      let providers = mock_conn("200 OK", ai_body, true)
        .0
        .list_ai_providers()
        .await
        .unwrap();
      assert_eq!(
        (providers[0].id.as_str(), providers[0].key_tail.as_str()),
        ("deepseek", "9f2a")
      );
      assert_eq!(
        mock_conn("200 OK", ai_body, true)
          .0
          .save_ai_provider(&providers[0], Some("sk-9f2a"))
          .await
          .unwrap()
          .len(),
        1
      );
      assert!(
        mock_conn(
          "200 OK",
          r#"{"configured":false,"configured_providers":[]}"#,
          true
        )
        .0
        .delete_ai_provider("deepseek")
        .await
        .unwrap()
        .is_empty()
      );
      assert_eq!(
        mock_conn(
          "200 OK",
          r#"{"models":["deepseek-chat"],"endpoint":"https://api.deepseek.com/v1/models"}"#,
          true
        )
        .0
        .fetch_ai_models(Some("deepseek"), "https://api.deepseek.com", "openai", None)
        .await
        .unwrap(),
        vec!["deepseek-chat"]
      );
      assert!(
        CloudConnector::new(CloudConfig::default())
          .stream_ai_prompt("", "Summarize")
          .await
          .is_err()
      );
      assert_eq!(
        mock_conn("200 OK", r#"{"text":"Summary"}"#, true)
          .0
          .stream_ai_prompt("Brief", "Sum")
          .await
          .unwrap(),
        "Summary"
      );

      // 6. workspace members, invitations & graph
      let members = mock_conn("200 OK", r#"{"members":[{"user_id":"u1","email":"a@mica.dev","display_name":"Alice","role":"owner","joined_at":"2026-01-01T00:00:00Z"}]}"#, true).0.list_members(ws).await.unwrap();
      assert_eq!(members[0].role, "owner");
      let inv = mock_conn("200 OK", r#"{"invitation":{"id":"inv1","workspace_id":"ws1","email":"b@mica.dev","role":"editor","created_at":"2026-01-01T00:00:00Z"}}"#, true).0.invite_member(ws, "b@mica.dev", "editor").await.unwrap();
      assert_eq!(inv.id, "inv1");
      assert_eq!(
        mock_conn(
          "200 OK",
          r#"{"invitations":[{"id":"inv1","workspace_id":"ws1","role":"editor"}]}"#,
          true
        )
        .0
        .list_invitations(ws)
        .await
        .unwrap()
        .len(),
        1
      );
      assert_eq!(mock_conn("200 OK", r#"{"invitations":[{"id":"inv2","workspace_id":"ws2","workspace_name":"Team","role":"viewer"}]}"#, true).0.list_received_invitations().await.unwrap()[0].workspace_name.as_deref(), Some("Team"));

      let graph = mock_conn("200 OK", r#"{"nodes":[{"view_id":"v1","name":"Home","degree":2}],"edges":[{"source":"v1","target":"v2"}],"unlinked":3}"#, true).0.fetch_graph(ws).await.unwrap();
      assert_eq!(
        (graph.nodes.len(), graph.edges.len(), graph.unlinked),
        (1, 1, 3)
      );

      // 7. Cookie-based refresh (`POST /api/auth/refresh` with `{}`) & server logout (`POST /api/auth/logout`)
      let (mut rc, _, rh) = mock_conn(
        "200 OK",
        r#"{"access_token":"jwt-rotated","token_type":"Bearer","expires_at":"2026-12-31T00:00:00Z","refresh_token":"rt-rotated","user":{"id":"00000000-0000-0000-0000-000000000001","email":"cookie@mica.dev","display_name":"Cookie","created_at":"2026-01-01T00:00:00Z"}}"#,
        false,
      );
      let refreshed_email = rc.refresh_session_cookie().await.unwrap();
      assert_eq!(refreshed_email, "cookie@mica.dev");
      assert_eq!(rc.access_token(), Some("jwt-rotated"));
      assert!(
        rc.refresh_token().is_none(),
        "cookie mode must not retain refresh token in client state"
      );
      let raw_req = rh.join().unwrap();
      assert!(raw_req.starts_with("POST /api/auth/refresh "));
      assert!(raw_req.ends_with("{}"));

      // 7b. Ephemeral Web boot-shell preauth handoff populates connector without extra HTTP.
      let mut pre = CloudConnector::new(CloudConfig {
        server_url: "https://mica.example.com".into(),
        access_token: None,
        email: None,
      });
      let pre_email = pre
        .apply_preauth_response(
          r#"{"access_token":"jwt-preauth","token_type":"Bearer","expires_at":"2026-12-31T00:00:00Z","refresh_token":"","user":{"id":"00000000-0000-0000-0000-000000000002","email":"fast@mica.dev","display_name":"Fast Boot","created_at":"2026-01-01T00:00:00Z"}}"#,
        )
        .unwrap();
      assert_eq!(pre_email, "fast@mica.dev");
      assert_eq!(pre.access_token(), Some("jwt-preauth"));
      assert_eq!(pre.user_id(), Some("00000000-0000-0000-0000-000000000002"));
      assert_eq!(pre.display_name(), Some("Fast Boot"));
      assert!(pre.refresh_token().is_none());

      let (lc_out, _, lh_out) = mock_conn("204 No Content", "", false);
      lc_out.logout_server().await.unwrap();
      assert!(lh_out.join().unwrap().starts_with("POST /api/auth/logout "));
    });
  }

  #[cfg(not(target_arch = "wasm32"))]
  #[test]
  fn run_blocking_executes_off_calling_thread_and_wakes() {
    use std::future::Future;
    use std::sync::{Arc, Condvar, Mutex};
    use std::task::{Context, Poll, Wake, Waker};

    struct CondWaker {
      ready: Mutex<bool>,
      cv: Condvar,
    }
    impl Wake for CondWaker {
      fn wake(self: Arc<Self>) {
        *self.ready.lock().unwrap() = true;
        self.cv.notify_all();
      }
    }

    let caller = thread::current().id();
    let mut fut = Box::pin(run_blocking(move || thread::current().id()));
    let wake = Arc::new(CondWaker {
      ready: Mutex::new(false),
      cv: Condvar::new(),
    });
    let waker = Waker::from(Arc::clone(&wake));
    let mut cx = Context::from_waker(&waker);

    let worker_id = loop {
      match fut.as_mut().poll(&mut cx) {
        Poll::Ready(id) => break id,
        Poll::Pending => {
          let mut g = wake.ready.lock().unwrap();
          while !*g {
            g = wake.cv.wait(g).unwrap();
          }
          *g = false;
        }
      }
    };
    assert_ne!(
      worker_id, caller,
      "HTTP work must execute off the UI thread"
    );
  }

  #[cfg(not(target_arch = "wasm32"))]
  #[test]
  fn shared_http_agent_reuses_keep_alive_tcp_connection() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind keep-alive test listener");
    let addr = listener.local_addr().unwrap();
    let accepts = Arc::new(AtomicUsize::new(0));
    let accepts_srv = Arc::clone(&accepts);

    let srv = thread::spawn(move || {
      let (stream, _) = listener.accept().expect("accept first connection");
      accepts_srv.fetch_add(1, Ordering::SeqCst);
      stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .expect("set read timeout");
      let mut writer = stream.try_clone().expect("clone stream");
      let mut reader = BufReader::new(stream);
      for seq in 1..=2 {
        let mut line = String::new();
        loop {
          line.clear();
          let n = reader.read_line(&mut line).expect("read request line");
          if n == 0 || line == "\r\n" {
            break;
          }
        }
        let body = format!("{{\"seq\":{seq}}}");
        let resp = format!(
          "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: keep-alive\r\nContent-Length: {}\r\n\r\n{}",
          body.len(),
          body
        );
        writer.write_all(resp.as_bytes()).expect("write response");
        writer.flush().expect("flush response");
      }
    });

    let url = format!("http://{addr}/api/health");
    let r1 = send_http_blocking("GET", &url, None, None, 5).expect("first GET");
    let r2 = send_http_blocking("GET", &url, None, None, 5).expect("second GET");
    srv.join().expect("server thread finished");

    assert_eq!(r1, "{\"seq\":1}");
    assert_eq!(r2, "{\"seq\":2}");
    assert_eq!(
      accepts.load(Ordering::SeqCst),
      1,
      "sequential requests to the same host must reuse the pooled Keep-Alive connection"
    );
  }

  #[test]
  fn build_and_parse_file_blob_url_round_trip() {
    let ws = Uuid::parse_str("11111111-2222-3333-4444-555555555555").unwrap();
    let fid = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let named = build_file_blob_url("https://mica.cloudcele.com/", ws, fid, Some("架构 图.png"));
    assert_eq!(
      named,
      "https://mica.cloudcele.com/api/workspaces/11111111-2222-3333-4444-555555555555/files/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee/blob/%E6%9E%B6%E6%9E%84%20%E5%9B%BE.png"
    );
    let parsed = parse_mica_blob_link(&named, "https://mica.cloudcele.com").unwrap();
    assert_eq!(parsed.0, ws);
    assert_eq!(parsed.1, fid);
    assert_eq!(
      parsed.2.as_deref(),
      Some("%E6%9E%B6%E6%9E%84%20%E5%9B%BE.png")
    );

    let bare = build_file_blob_url("https://mica.cloudcele.com", ws, fid, None);
    assert_eq!(
      bare,
      "https://mica.cloudcele.com/api/workspaces/11111111-2222-3333-4444-555555555555/files/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee/blob"
    );
    let parsed_bare = parse_mica_blob_link(&bare, "https://mica.cloudcele.com/").unwrap();
    assert_eq!(parsed_bare, (ws, fid.to_string(), None));

    assert!(parse_mica_blob_link(&bare, "https://other.example.com").is_none());
  }

  #[test]
  fn sha256_hex_and_uploaded_file_parser() {
    assert_eq!(
      sha256_hex(b"abc"),
      "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let parsed = parse_uploaded_file_value(
      &json!({
        "file": { "id": "f-1", "original_name": "diagram.png" },
        "download_url": "https://cdn.example/f-1"
      }),
      "fallback.png",
    )
    .unwrap();
    assert_eq!(parsed.file_id, "f-1");
    assert_eq!(parsed.name, "diagram.png");
    assert_eq!(parsed.download_url, "https://cdn.example/f-1");
  }

  #[test]
  fn parse_transfer_views_report_matches_server_contract() {
    let root_id = Uuid::new_v4();
    let raw = json!({
      "new_root_view_id": root_id,
      "new_root_view_ids": [root_id],
      "documents": 3,
      "folders": 1,
      "images": 4,
      "dangling_links": [
        { "document": "Note", "target_view_id": Uuid::new_v4() }
      ],
      "removed_source": true,
      "dry_run": false
    })
    .to_string();
    let rep = parse_transfer_views_report(&raw).expect("parse transfer report");
    assert_eq!(rep.new_root_view_ids, vec![root_id]);
    assert_eq!(rep.documents, 3);
    assert_eq!(rep.folders, 1);
    assert_eq!(rep.images, 4);
    assert_eq!(rep.dangling_links, 1);
    assert!(rep.removed_source);
    assert!(!rep.dry_run);
  }

  #[test]
  fn build_avatar_url_formats_valid_inputs_and_skips_empty() {
    assert_eq!(
      build_avatar_url("https://mica.cloudcele.com/", "u-1", Some("abc123")),
      Some("https://mica.cloudcele.com/api/users/u-1/avatar?v=abc123".to_string())
    );
    assert_eq!(
      build_avatar_url("https://mica.cloudcele.com", "u-1", None),
      None
    );
    assert_eq!(
      build_avatar_url("https://mica.cloudcele.com", "u-1", Some("   ")),
      None
    );
    assert_eq!(build_avatar_url("", "u-1", Some("abc123")), None);
    assert_eq!(
      build_avatar_url("https://mica.cloudcele.com", "", Some("abc123")),
      None
    );
  }

  #[cfg(not(target_arch = "wasm32"))]
  #[test]
  fn avatar_and_account_management_endpoints_round_trip() {
    block_on_test(async {
      // 1. fetch_me / apply_preauth_response retain avatar_version
      let (me_conn, _, me_h) = mock_conn(
        "200 OK",
        r#"{"user":{"id":"u1","email":"a@mica.dev","display_name":"Alice","created_at":"2026-01-01T00:00:00Z","avatar_version":"ver123"}}"#,
        true,
      );
      let me = me_conn.fetch_me().await.unwrap();
      assert_eq!(me.avatar_version.as_deref(), Some("ver123"));
      assert!(me_h.join().unwrap().starts_with("GET /api/auth/me "));

      let mut pre = CloudConnector::new(CloudConfig {
        server_url: "https://mica.example.com".into(),
        access_token: None,
        email: None,
      });
      pre
        .apply_preauth_response(
          r#"{"access_token":"jwt-1","token_type":"Bearer","expires_at":"2026-12-31T00:00:00Z","refresh_token":"","user":{"id":"00000000-0000-0000-0000-000000000001","email":"a@mica.dev","display_name":"Alice","created_at":"2026-01-01T00:00:00Z","avatar_version":"hex16"}}"#,
        )
        .unwrap();
      assert_eq!(pre.avatar_version(), Some("hex16"));

      // 2. upload_avatar sends raw bytes with Content-Type and Bearer header
      let (up_conn, _, up_h) =
        mock_conn("200 OK", r#"{"avatar_version":"deadbeef12345678"}"#, true);
      let ver = up_conn
        .upload_avatar(b"\x89PNG\r\n\x1a\n", "image/png")
        .await
        .unwrap();
      assert_eq!(ver.as_deref(), Some("deadbeef12345678"));
      let up_req = up_h.join().unwrap();
      assert!(up_req.starts_with("PUT /api/auth/me/avatar "));
      let up_lower = up_req.to_ascii_lowercase();
      assert!(up_lower.contains("content-type: image/png"));
      assert!(up_lower.contains("authorization: bearer jwt"));

      // 3. delete_avatar calls DELETE /api/auth/me/avatar
      let (del_conn, _, del_h) = mock_conn("200 OK", r#"{"avatar_version":null}"#, true);
      del_conn.delete_avatar().await.unwrap();
      assert!(
        del_h
          .join()
          .unwrap()
          .starts_with("DELETE /api/auth/me/avatar ")
      );

      // 4. update_me calls PATCH /api/auth/me
      let (upd_conn, _, upd_h) = mock_conn(
        "200 OK",
        r#"{"user":{"id":"u1","email":"a@mica.dev","display_name":"New Name","created_at":"2026-01-01T00:00:00Z","avatar_version":"hex16"}}"#,
        true,
      );
      let updated = upd_conn.update_me("New Name").await.unwrap();
      assert_eq!(updated.display_name, "New Name");
      assert_eq!(updated.avatar_version.as_deref(), Some("hex16"));
      let upd_req = upd_h.join().unwrap();
      assert!(
        upd_req.starts_with("PATCH /api/auth/me "),
        "upd_req: {upd_req}"
      );
      assert!(upd_req.contains("\"New Name\""), "upd_req: {upd_req}");

      // 5. change_password calls POST /api/auth/password
      let (pw_conn, _, pw_h) = mock_conn("204 No Content", "", true);
      pw_conn
        .change_password("old-secret-1", "new-secret-2")
        .await
        .unwrap();
      let pw_req = pw_h.join().unwrap();
      assert!(
        pw_req.starts_with("POST /api/auth/password "),
        "pw_req: {pw_req}"
      );
      assert!(pw_req.contains("\"old-secret-1\""), "pw_req: {pw_req}");

      // 6. delete_account calls DELETE /api/auth/me with JSON password body
      let (da_conn, _, da_h) = mock_conn("204 No Content", "", true);
      da_conn.delete_account("confirm-pass").await.unwrap();
      let da_req = da_h.join().unwrap();
      assert!(
        da_req.starts_with("DELETE /api/auth/me "),
        "da_req: {da_req}"
      );
      assert!(da_req.contains("\"confirm-pass\""), "da_req: {da_req}");
    });
  }

  #[cfg(not(target_arch = "wasm32"))]
  #[test]
  fn clone_view_posts_to_clone_endpoint_and_parses_report() {
    block_on_test(async {
      let ws_id = Uuid::new_v4();
      let view_id = Uuid::new_v4();
      let new_root = Uuid::new_v4();
      let expected_body = serde_json::json!({
        "new_root_view_id": new_root,
        "new_name": "测试页 (副本)",
        "documents": 1,
        "folders": 0,
        "dry_run": false,
      })
      .to_string();
      let (conn, _, handle) = mock_conn("200 OK", &expected_body, true);
      let report = conn
        .clone_view(ws_id, view_id, None, Some("测试页 (副本)"))
        .await
        .unwrap();
      let req = handle.join().unwrap();
      assert!(
        req.starts_with(&format!(
          "POST /api/workspaces/{ws_id}/views/{view_id}/clone "
        )),
        "unexpected request: {req}"
      );
      assert!(
        req.contains("测试页 (副本)"),
        "request body missing name: {req}"
      );
      assert_eq!(report.new_root_view_id, Some(new_root));
      assert_eq!(report.new_name, "测试页 (副本)");
      assert_eq!(report.documents, 1);
    });
  }

  #[cfg(not(target_arch = "wasm32"))]
  #[test]
  fn retryable_get_error_matches_transient_dns_and_socket_resets_only() {
    assert!(is_retryable_get_error(&ureq::Error::HostNotFound));
    assert!(is_retryable_get_error(&ureq::Error::Io(
      std::io::Error::from_raw_os_error(11002)
    )));
    assert!(is_retryable_get_error(&ureq::Error::Io(
      std::io::Error::new(std::io::ErrorKind::ConnectionReset, "reset")
    )));
    assert!(is_retryable_get_error(&ureq::Error::Io(
      std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "eof")
    )));
    assert!(is_retryable_get_error(&ureq::Error::Io(
      std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout")
    )));
    assert!(!is_retryable_get_error(&ureq::Error::Io(
      std::io::Error::new(std::io::ErrorKind::ConnectionRefused, "refused")
    )));
    assert!(!is_retryable_get_error(&ureq::Error::StatusCode(500)));
    assert!(!is_retryable_get_error(&ureq::Error::StatusCode(401)));
  }

  #[cfg(not(target_arch = "wasm32"))]
  #[test]
  fn get_retries_after_transient_socket_drop_and_succeeds() {
    use std::io::Write;
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = std::thread::spawn(move || {
      // Attempt 1: accept and drop immediately without sending any bytes (UnexpectedEof).
      if let Ok((stream, _)) = listener.accept() {
        drop(stream);
      }
      // Attempt 2: return 200 OK.
      if let Ok((mut stream, _)) = listener.accept() {
        let mut buf = [0u8; 1024];
        let _ = std::io::Read::read(&mut stream, &mut buf);
        let body = r#"{"ok":true}"#;
        let resp = format!(
          "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
          body.len()
        );
        let _ = stream.write_all(resp.as_bytes());
      }
    });

    let body = send_http_blocking("GET", &format!("http://{addr}/api/views"), None, None, 10)
      .expect("GET should recover on retry after transient socket drop");
    handle.join().unwrap();
    assert_eq!(body, r#"{"ok":true}"#);
  }

  #[test]
  fn search_path_encodes_query_and_decodes_gold_contract() {
    let ws = Uuid::parse_str("00000000-0000-0000-0000-000000000002").unwrap();
    let path = build_search_all_path("kea #标签", true, Some(ws));
    assert_eq!(
      path,
      "/api/search?q=kea%20%23%E6%A0%87%E7%AD%BE&include_folders=true&prefer_workspace=00000000-0000-0000-0000-000000000002"
    );
    assert_eq!(
      build_search_all_path("kea", false, None),
      "/api/search?q=kea&include_folders=false"
    );

    let gold = include_str!("../../../contracts/search.json");
    let hits = decode_search_results(gold).expect("contracts/search.json must decode");
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].name, "部署手册");
    assert_eq!(hits[0].workspace_id, ws);
    assert!(!hits[0].is_folder);
    assert!(hits[0].title_match);
    assert_eq!(hits[1].name, "部署资料");
    assert!(hits[1].is_folder);
  }
}
