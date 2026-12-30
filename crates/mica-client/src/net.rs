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
use crate::t;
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
pub(crate) const API_TIMEOUT_SECS: u64 = 15;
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
  #[serde(default)]
  pub slug: Option<String>,
  #[serde(default)]
  pub has_password: bool,
  #[serde(default)]
  pub expires_at: Option<String>,
}

/// Optional settings updated via `PATCH .../share`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShareUpdateOptions {
  pub slug: Option<String>,
  pub clear_slug: bool,
  pub password: Option<String>,
  pub clear_password: bool,
  pub expires_in_days: Option<i64>,
  pub clear_expiry: bool,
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
  #[serde(default)]
  pub workspace_ids: Option<Vec<String>>,
  pub created_at: String,
  pub expires_at: Option<String>,
  pub last_used_at: Option<String>,
}

/// TOTP 2FA enrollment status returned by `GET /api/auth/totp`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TotpStatus {
  pub enabled: bool,
  #[serde(default)]
  pub enabled_at: Option<String>,
  #[serde(default)]
  pub recovery_codes_remaining: usize,
}

/// Pending TOTP 2FA setup returned once by `POST /api/auth/totp/setup`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TotpSetup {
  pub secret: String,
  pub otpauth_uri: String,
  #[serde(default)]
  pub recovery_codes: Vec<String>,
}

/// One active signed-in device session returned by `GET /api/auth/sessions`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveSession {
  pub family_id: String,
  pub device_label: String,
  #[serde(default)]
  pub user_agent: String,
  #[serde(default)]
  pub created_at: String,
  #[serde(default)]
  pub last_used_at: String,
  #[serde(default)]
  pub expires_at: String,
  #[serde(default)]
  pub is_current: bool,
}

/// Newly minted Personal Access Token including its one-time plaintext secret.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedApiToken {
  pub info: ApiTokenInfo,
  pub token: String,
}

/// Page referencing a stored workspace attachment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceFileRef {
  pub view_id: Option<String>,
  pub document_id: String,
  pub title: String,
  #[serde(default)]
  pub is_deleted: bool,
}

/// Stored workspace attachment with reverse page references.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceFileEntry {
  pub id: String,
  pub original_name: String,
  pub mime_type: String,
  pub byte_size: i64,
  #[serde(default)]
  pub is_encrypted: bool,
  pub created_at: String,
  #[serde(default)]
  pub reference_count: usize,
  #[serde(default)]
  pub referenced_by: Vec<WorkspaceFileRef>,
}

/// Response from `GET /api/workspaces/{workspace_id}/files`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceFileList {
  #[serde(default)]
  pub files: Vec<WorkspaceFileEntry>,
  #[serde(default)]
  pub total_files: i64,
  #[serde(default)]
  pub total_bytes: i64,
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

/// Answer of `GET /api/pages/{view_id}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct PageLocation {
  pub workspace_id: Uuid,
  pub document_id: Uuid,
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

/// One collaboration notification item (`GET /api/workspaces/{ws}/notifications`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationItem {
  pub id: Uuid,
  pub kind: String,
  pub actor_id: Uuid,
  pub actor_name: String,
  #[serde(default)]
  pub doc_id: Option<Uuid>,
  #[serde(default)]
  pub comment_id: Option<Uuid>,
  pub title: String,
  pub body: String,
  #[serde(default)]
  pub read_at: Option<String>,
  pub created_at: String,
}

/// Notifications feed envelope returned by `GET /api/workspaces/{ws}/notifications`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationsFeed {
  pub unread_count: i64,
  pub notifications: Vec<NotificationItem>,
}

/// One workspace activity event (`GET /api/workspaces/{ws}/activity`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceActivityItem {
  pub id: Uuid,
  pub action: String,
  pub actor_id: Uuid,
  pub actor_name: String,
  pub target_type: String,
  #[serde(default)]
  pub target_id: Option<Uuid>,
  pub target_title: String,
  pub detail: String,
  pub created_at: String,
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

fn build_search_workspace_path(workspace_id: Uuid, query: &str, include_folders: bool) -> String {
  format!(
    "/api/workspaces/{workspace_id}/search?q={}&include_folders={}",
    percent_encode_path_segment(query),
    if include_folders { "true" } else { "false" }
  )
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
    self.login_with_totp(email, password, None).await
  }

  /// Sign in with optional 6-digit TOTP or recovery code.
  pub async fn login_with_totp(
    &mut self,
    email: &str,
    password: &str,
    totp_code: Option<&str>,
  ) -> Result<String, String> {
    self.require_server()?;
    let email_trimmed = email.trim();
    if email_trimmed.is_empty() || password.is_empty() {
      return Err("email and password are required".to_string());
    }

    let claim = self.claims.capture();
    let mut payload = json!({ "email": email_trimmed, "password": password });
    if let Some(code) = totp_code.map(str::trim).filter(|s| !s.is_empty()) {
      payload["totp_code"] = json!(code);
    }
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

  /// Search pages and folders within a single cloud workspace
  /// (`GET /api/workspaces/{workspace_id}/search?q=...&include_folders=...`).
  pub async fn search_workspace(
    &self,
    workspace_id: Uuid,
    query: &str,
    include_folders: bool,
  ) -> Result<Vec<CloudSearchResult>, String> {
    let needle = query.trim();
    if needle.is_empty() || workspace_id.is_nil() {
      return Ok(Vec::new());
    }
    let path = build_search_workspace_path(workspace_id, needle, include_folders);
    let body = self.authed_get(&path, API_TIMEOUT_SECS).await?;
    decode_search_results(&body)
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
    let primary =
      format!("/api/workspaces/{workspace_id}/documents/{document_id}/markdown?stored_links=true");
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

  /// Where the page `view_id` is, if this account may open it.
  pub async fn locate_page(&self, view_id: Uuid) -> Result<PageLocation, String> {
    let path = format!("/api/pages/{view_id}");
    let body = self.authed_get(&path, API_TIMEOUT_SECS).await?;
    serde_json::from_str(&body).map_err(|err| err.to_string())
  }

  /// The documents that link to the page `view_id`.
  pub async fn fetch_backlinks(
    &self,
    workspace_id: Uuid,
    view_id: Uuid,
  ) -> Result<Vec<Uuid>, String> {
    #[derive(serde::Deserialize)]
    struct Item {
      document_id: Uuid,
    }
    #[derive(serde::Deserialize)]
    struct Response {
      backlinks: Vec<Item>,
    }
    let path = format!("/api/workspaces/{workspace_id}/views/{view_id}/backlinks");
    let body = self.authed_get(&path, API_TIMEOUT_SECS).await?;
    let response: Response = serde_json::from_str(&body).map_err(|err| err.to_string())?;
    let found = response.backlinks.into_iter();
    Ok(found.map(|item| item.document_id).collect())
  }

  /// The Markdown of many pages in one request, for display. Pages the server
  /// cannot read (deleted meanwhile, for example) are missing from the result.
  pub async fn fetch_documents_markdown(
    &self,
    workspace_id: Uuid,
    document_ids: &[Uuid],
  ) -> Result<std::collections::HashMap<Uuid, String>, String> {
    #[derive(serde::Deserialize)]
    struct Item {
      document_id: Uuid,
      markdown: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct Response {
      documents: Vec<Item>,
    }
    let body = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/documents/batch-read"),
        &json!({ "document_ids": document_ids, "stored_links": true }),
        API_TIMEOUT_SECS,
      )
      .await?;
    let response: Response = serde_json::from_str(&body).map_err(|err| err.to_string())?;
    let read = response.documents.into_iter();
    Ok(
      read
        .filter_map(|item| Some((item.document_id, item.markdown?)))
        .collect(),
    )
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

  /// Carry edits made on a Markdown copy of a page over to the page itself,
  /// leaving everything they did not touch alone.
  ///
  /// The changes are worked out against the server's current blocks. When
  /// someone else writes in between, the server refuses with 409 and they are
  /// worked out again. Servers before 0.15.20 ignore `expected_seq`.
  pub async fn save_page_edits(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
    edits: &[crate::page_edit::PageEdit],
  ) -> Result<(), String> {
    const ATTEMPTS: usize = 4;
    let base = format!("/api/workspaces/{workspace_id}/documents/{document_id}");
    let mut attempt = 1;
    loop {
      let body = self
        .authed_get(&format!("{base}/bootstrap"), API_TIMEOUT_SECS)
        .await?;
      let page: Value =
        serde_json::from_str(&body).map_err(|e| format!("invalid document response: {e}"))?;
      let payload = &page["snapshot"]["payload"];
      let blocks: Vec<mica_core::Block> = serde_json::from_value(payload["blocks"].clone())
        .map_err(|e| format!("invalid document blocks: {e}"))?;
      let root_id = j_str(payload, "root_block_id");
      let mut doc = mica_core::MicaDoc::from_blocks(&root_id, &blocks);
      let operations = crate::page_edit::apply_page_edit_ops(&mut doc, edits);
      if operations.is_empty() {
        return Ok(());
      }
      let sent = self
        .authed_post_json(
          &format!("{base}/updates"),
          &json!({
            "operations": operations,
            "expected_seq": page["document"]["current_seq"],
          }),
          API_TIMEOUT_SECS,
        )
        .await;
      match sent {
        Err(err) if attempt < ATTEMPTS && Self::error_http_status(&err) == Some(409) => {
          attempt += 1
        }
        other => return other.map(|_| ()),
      }
    }
  }

  /// Set one page property, leaving the body and other properties alone
  /// (`PATCH /api/workspaces/{ws}/documents/{doc}/properties`).
  pub async fn set_document_property(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
    key: &str,
    value: &mica_md::properties::PropertyValue,
  ) -> Result<(), String> {
    use mica_md::properties::PropertyValue as P;
    let value = match value {
      P::Text(s) | P::Date(s) => json!(s),
      P::Number(n) => json!(n),
      P::Checkbox(b) => json!(b),
      P::List(items) => json!(items),
    };
    self
      .authed_patch_json(
        &format!("/api/workspaces/{workspace_id}/documents/{document_id}/properties"),
        &json!({ "properties": { key: value } }),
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
    // Chosen by a caller that may have to ask again; else the server picks.
    view_id: Option<Uuid>,
  ) -> Result<View, String> {
    let mut payload = json!({ "name": name });
    if let Some(id) = view_id {
      payload["view_id"] = json!(id);
    }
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
    // Chosen by a caller that may have to ask again; else the server picks.
    view_id: Option<Uuid>,
  ) -> Result<View, String> {
    let mut payload = json!({ "name": name });
    if let Some(id) = view_id {
      payload["view_id"] = json!(id);
    }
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
      return Err(t!("未选择要转移的页面或文件夹").to_string());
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

  pub(crate) async fn authed_get_bytes(
    &self,
    path: &str,
    timeout_secs: u64,
  ) -> Result<Vec<u8>, String> {
    let (base, token) = self.require_auth()?;
    let url = format!("{base}{path}");
    #[cfg(not(target_arch = "wasm32"))]
    {
      let token_owned = token.map(str::to_string);
      let path_owned = path.to_string();
      run_blocking(move || {
        let agent = shared_http_agent();
        let timeout = Some(Duration::from_secs(timeout_secs));
        let mut req = agent
          .get(&url)
          .config()
          .timeout_global(timeout)
          .http_status_as_error(false)
          .build();
        if let Some(tok) = token_owned.as_deref()
          && !tok.trim().is_empty()
        {
          req = req.header("Authorization", &format!("Bearer {tok}"));
        }
        let mut resp = req
          .call()
          .map_err(|e| format!("GET {path_owned} failed: {e}"))?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
          return Err(format!("GET {path_owned} failed: HTTP {status}"));
        }
        resp
          .body_mut()
          .with_config()
          .limit(50 * 1024 * 1024)
          .read_to_vec()
          .map_err(|e| format!("GET {path_owned} read failed: {e}"))
      })
      .await
    }
    #[cfg(target_arch = "wasm32")]
    {
      let _ = token;
      crate::web_runtime::fetch_bytes(&url, timeout_secs)
        .await
        .map(|(bytes, _ct)| bytes)
        .map_err(|e| format!("GET {path} failed: {e}"))
    }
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

  pub(crate) async fn authed_delete_json(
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

mod collab_api;
mod http;
mod parsers;

use http::*;
pub use http::{
  download_url_bytes, local_openai_chat_completion, normalize_openai_v1_url,
  parse_openai_chat_content, parse_openai_models_list, probe_local_openai_models, run_blocking,
};
pub(crate) use http::{parse_uploaded_file_value, put_presigned_bytes};
use parsers::*;

#[cfg(test)]
mod tests;
