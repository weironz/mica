//! Cloud workspace, page-tree, and document synchronization helpers.
//!
//! Keeps blocking HTTP bootstrap/refresh orchestration and token-rotation
//! retry logic out of `lib.rs` so the UI shell stays concise and every
//! cross-await cloud round-trip returns a single atomic payload.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use mica_api_types::{View, Workspace};
use mica_client::PageTreeModel;
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::doc_sync_session::{DocSyncController, ViewsWsWatcher};
use crate::editor_bridge::MicaDocumentBridge;
use crate::net::{CloudConfig, CloudConnector};
use crate::storage::{DEFAULT_ORIGIN, VaultStore};
use crate::workspace_views::{PendingInvitationEntry, WorkspaceMemberEntry, WorkspaceStorageUsage};
use crate::world_switcher::{self, LOCAL_ORIGIN};
use crate::{MODE_DOC, OpenTab, WorkspaceEntry};

/// Return `true` for any view that represents a document/page rather than a folder.
///
/// The Mica cloud server emits `object_type = "document"` while local vaults may
/// store `"page"` or `"document"`; checking `!= "folder"` matches both cleanly
/// (mirroring `mica_client::PageTreeModel`).
#[inline]
pub fn is_page_view(v: &View) -> bool {
  v.object_type != "folder"
}

pub(crate) fn live_document_ids(views: &[View]) -> HashSet<Uuid> {
  views
    .iter()
    .filter(|v| !v.is_deleted && is_page_view(v))
    .map(|v| v.object_id)
    .collect()
}

/// Return `true` when `origin` points to a remote Mica cloud server rather than
/// the local SQLite vault (`"local"` or legacy `"local://..."`).
#[inline]
pub fn is_cloud_origin(origin: &str) -> bool {
  let trimmed = origin.trim();
  !trimmed.is_empty() && trimmed != DEFAULT_ORIGIN && !trimmed.starts_with("local://")
}

/// Normalize a user-supplied server address into an `http(s)://...` origin
/// without a trailing slash.
pub fn canonicalize_cloud_url(raw: &str) -> String {
  let trimmed = raw.trim().trim_end_matches('/');
  if trimmed.is_empty() {
    return String::new();
  }
  if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
    return trimmed.to_string();
  }
  let lower = trimmed.to_ascii_lowercase();
  let is_loopback =
    lower.starts_with("localhost") || lower.starts_with("127.0.0.1") || lower.starts_with("[::1]");
  if is_loopback {
    format!("http://{trimmed}")
  } else {
    format!("https://{trimmed}")
  }
}

/// Atomic bootstrap payload fetched right after cloud sign-in, world switch,
/// or startup session restore.
#[derive(Debug, Clone)]
pub struct CloudBootstrapPayload {
  pub account_id: String,
  pub display_name: Option<String>,
  pub avatar_version: Option<String>,
  pub workspaces: Vec<Workspace>,
  pub active_workspace_id: Option<Uuid>,
  pub views: Vec<View>,
  pub initial_doc: Option<(Uuid, String)>,
}

/// TTL for reusing a just-completed single-flight token rotation when a sibling
/// async task cloned `CloudConnector` moments before the leader wrote back the
/// rotated tokens. Prevents replaying an already-spent refresh token (which
/// would trigger server-side reuse detection and revoke the entire session family).
const COMPLETED_ROTATION_TTL_MS: u64 = 60_000;

fn refresh_now_ms() -> u64 {
  #[cfg(not(target_arch = "wasm32"))]
  {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
  }
  #[cfg(target_arch = "wasm32")]
  {
    js_sys::Date::now().max(0.0) as u64
  }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RotatedSession {
  access_token: String,
  refresh_token: Option<String>,
  user_id: Option<String>,
  display_name: Option<String>,
  email: Option<String>,
}

impl RotatedSession {
  fn from_connector(conn: &CloudConnector) -> Self {
    Self {
      access_token: conn.access_token().unwrap_or_default().to_string(),
      refresh_token: conn.refresh_token().map(str::to_string),
      user_id: conn.user_id().map(str::to_string),
      display_name: conn.display_name().map(str::to_string),
      email: conn.config().email.clone(),
    }
  }

  fn apply_to(&self, conn: &mut CloudConnector) {
    if self.access_token.trim().is_empty() {
      conn.clear_access_token();
    }
    conn.apply_rotated_session(
      self.access_token.clone(),
      self.refresh_token.clone(),
      self.user_id.clone(),
      self.display_name.clone(),
      self.email.clone(),
    );
  }

  fn apply_peer_result(&self, conn: &mut CloudConnector) -> (String, String) {
    // A waiter may resume after another successful rotation on this same login.
    if !conn.adopt_latest_rotation() {
      self.apply_to(conn);
      conn.record_rotation();
    }
    RotatedSession::from_connector(conn).token_pair()
  }

  fn token_pair(&self) -> (String, String) {
    (
      self.access_token.clone(),
      self.refresh_token.clone().unwrap_or_default(),
    )
  }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct RefreshKey {
  server_url: String,
  token_key: String,
}

impl RefreshKey {
  fn from_connector(conn: &CloudConnector) -> Self {
    let server_url = canonicalize_cloud_url(conn.base_url());
    let token_key = match conn.refresh_token() {
      Some(rt) => rt.to_string(),
      None => format!(
        "__cookie__:{}:{}",
        conn.session_id(),
        conn.access_token().unwrap_or("")
      ),
    };
    Self {
      server_url,
      token_key,
    }
  }
}

#[derive(Default)]
struct WaiterSlot {
  result: Option<Result<RotatedSession, String>>,
  waker: Option<Waker>,
}

struct WaiterFuture {
  slot: Rc<RefCell<WaiterSlot>>,
}

impl Future for WaiterFuture {
  type Output = Result<RotatedSession, String>;

  fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
    let mut slot = self.slot.borrow_mut();
    if let Some(res) = slot.result.take() {
      return Poll::Ready(res);
    }
    slot.waker = Some(cx.waker().clone());
    Poll::Pending
  }
}

#[derive(Default)]
struct RefreshGate {
  in_flight: HashMap<RefreshKey, Vec<Rc<RefCell<WaiterSlot>>>>,
  completed: HashMap<RefreshKey, (u64, RotatedSession)>,
}

enum RefreshAcquire {
  Cached(RotatedSession),
  Wait(WaiterFuture),
  Leader(InFlightGuard),
}

struct InFlightGuard {
  gate: Rc<RefCell<RefreshGate>>,
  key: RefreshKey,
  finished: bool,
}

impl InFlightGuard {
  fn complete(mut self, result: Result<RotatedSession, String>) {
    self.finished = true;
    let waiters = {
      let mut g = self.gate.borrow_mut();
      if let Ok(ref rot) = result {
        g.completed
          .insert(self.key.clone(), (refresh_now_ms(), rot.clone()));
      }
      g.in_flight.remove(&self.key).unwrap_or_default()
    };
    for slot in waiters {
      let mut s = slot.borrow_mut();
      s.result = Some(result.clone());
      if let Some(w) = s.waker.take() {
        w.wake();
      }
    }
  }
}

impl Drop for InFlightGuard {
  fn drop(&mut self) {
    if self.finished {
      return;
    }
    let waiters = {
      let mut g = self.gate.borrow_mut();
      g.in_flight.remove(&self.key).unwrap_or_default()
    };
    for slot in waiters {
      let mut s = slot.borrow_mut();
      s.result = Some(Err("token refresh cancelled".to_string()));
      if let Some(w) = s.waker.take() {
        w.wake();
      }
    }
  }
}

impl RefreshGate {
  fn acquire(gate: &Rc<RefCell<Self>>, key: RefreshKey, now_ms: u64) -> RefreshAcquire {
    let mut g = gate.borrow_mut();
    g.completed
      .retain(|_, (ts, _)| now_ms.saturating_sub(*ts) <= COMPLETED_ROTATION_TTL_MS);
    if let Some((_, cached)) = g.completed.get(&key) {
      return RefreshAcquire::Cached(cached.clone());
    }
    if let Some(waiters) = g.in_flight.get_mut(&key) {
      let slot = Rc::new(RefCell::new(WaiterSlot::default()));
      waiters.push(Rc::clone(&slot));
      return RefreshAcquire::Wait(WaiterFuture { slot });
    }
    g.in_flight.insert(key.clone(), Vec::new());
    RefreshAcquire::Leader(InFlightGuard {
      gate: Rc::clone(gate),
      key,
      finished: false,
    })
  }

  fn clear_server(&mut self, server_url: &str) {
    let norm = canonicalize_cloud_url(server_url);
    self.completed.retain(|k, _| k.server_url != norm);
  }
}

thread_local! {
  static REFRESH_GATE: Rc<RefCell<RefreshGate>> = Rc::new(RefCell::new(RefreshGate::default()));
  static ROTATION_SINK: RefCell<Option<RotationSink>> = const { RefCell::new(None) };
}

/// Receives every successful refresh-token rotation as
/// `(canonical server, spent refresh token, connector holding the new pair)`,
/// whichever task led it.
///
/// The server spends a refresh token on use and revokes the whole sign-in on
/// any replay (`rotate_refresh_token`), so a rotation that only lands in a
/// task-local `CloudConnector` clone is fatal: the shared connector and the
/// vault keep the spent token, and the next refresh — or the next app start —
/// replays it and logs the user out (#195). Callers used to write rotations back
/// themselves, and several paths dropped them (retry after refresh failed, the
/// active origin changed mid-request, bootstrap failed after refreshing). The
/// sink makes write-back independent of what the caller does with the result.
pub(crate) type RotationSink = Rc<dyn Fn(&str, Option<&str>, &CloudConnector)>;

/// Install the app's [`RotationSink`] (once, at startup).
pub(crate) fn set_rotation_sink(sink: RotationSink) {
  ROTATION_SINK.with(|s| *s.borrow_mut() = Some(sink));
}

fn notify_rotation(server: &str, spent_refresh: Option<&str>, rotated: &CloudConnector) {
  let sink = ROTATION_SINK.with(|s| s.borrow().clone());
  if let Some(sink) = sink {
    sink(server, spent_refresh, rotated);
  }
}

/// Adopt `rotated`'s token pair into `shared` when `shared` still holds the
/// refresh token that rotation spent on the same server. A connector that
/// already moved on (newer login, other server) is left alone.
pub(crate) fn adopt_rotation(
  shared: &mut CloudConnector,
  server: &str,
  spent_refresh: Option<&str>,
  rotated: &CloudConnector,
) -> bool {
  if canonicalize_cloud_url(shared.base_url()) != server
    || !shared.same_session(rotated)
    || shared.refresh_token() != spent_refresh
  {
    return false;
  }
  RotatedSession::from_connector(rotated).apply_to(shared);
  true
}

/// Persist `rotated`'s pair over the vault's saved credential for `server`.
///
/// Match the consumed credential, including for a new login to the same account.
/// A late completion can only replace the credential it actually spent.
pub(crate) fn persist_rotation_if_owned(
  vault: &VaultStore,
  server: &str,
  spent_refresh: &str,
  rotated: &CloudConnector,
) -> bool {
  let Some((email, account_id, _, saved_refresh)) = vault.saved_server_credential_record(server)
  else {
    return false;
  };
  if saved_refresh != spent_refresh {
    return false;
  }
  if let Some(uid) = rotated.user_id()
    && !uid.is_empty()
    && !account_id.is_empty()
    && uid != account_id
  {
    return false;
  }
  let (Some(access), Some(refresh)) = (rotated.access_token(), rotated.refresh_token()) else {
    return false;
  };
  if access.trim().is_empty() || refresh.trim().is_empty() {
    return false;
  }
  vault
    .save_server_credential_with_refresh(server, &email, access, refresh)
    .is_ok()
}

/// Clear any cached single-flight token rotations for `server_url` (called on
/// explicit login, logout, or session expiry so tokens never leak across accounts).
pub fn clear_refresh_gate_for_server(server_url: &str) {
  REFRESH_GATE.with(|gate| gate.borrow_mut().clear_server(server_url));
}

/// Single-flight `POST /api/auth/refresh` deduplicated per `(server_url, refresh_token)`.
///
/// Guarantees that concurrent 401 bursts (e.g. multiple image downloads + document
/// fetch + usage stats + WebSocket reconnect) send AT MOST ONE refresh request for
/// a given refresh token, preventing server-side reuse detection from revoking the
/// active login family.
pub async fn refresh_session_single_flight(
  conn: &mut CloudConnector,
) -> Result<(String, String), String> {
  if conn.adopt_latest_rotation() {
    return Ok(RotatedSession::from_connector(conn).token_pair());
  }
  let key = RefreshKey::from_connector(conn);
  let gate = REFRESH_GATE.with(Rc::clone);
  match RefreshGate::acquire(&gate, key, refresh_now_ms()) {
    RefreshAcquire::Cached(rot) => Ok(rot.apply_peer_result(conn)),
    RefreshAcquire::Wait(fut) => Ok(fut.await?.apply_peer_result(conn)),
    RefreshAcquire::Leader(guard) => {
      let spent_refresh = conn.refresh_token().map(str::to_owned);
      #[cfg(target_arch = "wasm32")]
      let refresh_res = {
        let before_ms = crate::web_runtime::web_last_refresh_ms();
        let lock_name = format!(
          "mica_auth_refresh:{}",
          canonicalize_cloud_url(conn.base_url())
        );
        let mut conn_owned = conn.clone();
        let locked = crate::web_runtime::with_cross_tab_lock(&lock_name, move || async move {
          if crate::web_runtime::web_last_refresh_ms() > before_ms {
            // A sibling browser tab rotated the shared HttpOnly session cookies
            // while we waited for the lock. Drop our expired in-memory Bearer
            // token so retries use the fresh HttpOnly cookie instead of replaying
            // the spent refresh cookie.
            conn_owned.clear_access_token();
            return Ok(conn_owned);
          }
          conn_owned.refresh_session().await?;
          crate::web_runtime::mark_web_refreshed_now();
          Ok(conn_owned)
        })
        .await;
        locked.map(|updated| {
          *conn = updated;
        })
      };
      #[cfg(not(target_arch = "wasm32"))]
      let refresh_res = conn.refresh_session().await;

      match refresh_res {
        Ok(()) => {
          conn.record_rotation();
          notify_rotation(
            &canonicalize_cloud_url(conn.base_url()),
            spent_refresh.as_deref(),
            conn,
          );
          let rot = RotatedSession::from_connector(conn);
          let pair = rot.token_pair();
          guard.complete(Ok(rot));
          Ok(pair)
        }
        Err(err) => {
          guard.complete(Err(err.clone()));
          Err(err)
        }
      }
    }
  }
}

/// Handle an authenticated WebSocket handshake's 401 or an expired-token close.
pub async fn refresh_shared_connector(
  cloud_connector: &Rc<RefCell<CloudConnector>>,
) -> Result<(String, String), String> {
  let mut conn = cloud_connector.borrow().clone();
  if legacy_access_only(&conn) {
    return Err(ACCESS_ONLY_SESSION_EXPIRED.to_string());
  }
  refresh_session_single_flight(&mut conn).await
}

const ACCESS_ONLY_SESSION_EXPIRED: &str = "云端拒绝了登录凭证，且此会话没有刷新凭证";

fn legacy_access_only(conn: &CloudConnector) -> bool {
  !cfg!(target_arch = "wasm32") && conn.refresh_token().is_none() && conn.access_token().is_some()
}

/// A resource's own 401 after a successful rotation does not invalidate the login.
pub(crate) fn is_session_expired_error(err: &str) -> bool {
  err == ACCESS_ONLY_SESSION_EXPIRED
    || err
      .strip_prefix("token refresh failed: ")
      .is_some_and(|e| CloudConnector::error_http_status(e) == Some(401))
}

/// Execute async `op` against `conn`; if the server responds with HTTP 401 and
/// a refresh token (or Web `HttpOnly` cookie) is available, rotate once via the
/// single-flight refresh coordinator and retry.
pub async fn with_auto_refresh<T, F, Fut>(
  conn: &mut CloudConnector,
  op: F,
) -> Result<(T, Option<(String, String)>), String>
where
  F: Fn(CloudConnector) -> Fut,
  Fut: std::future::Future<Output = Result<T, String>>,
{
  conn.adopt_latest_rotation();
  match op(conn.clone()).await {
    Ok(val) => Ok((val, None)),
    Err(err)
      if CloudConnector::is_unauthorized_error(&err)
        && (conn.refresh_token().is_some() || cfg!(target_arch = "wasm32")) =>
    {
      let rotated = refresh_session_single_flight(conn).await?;
      let val = op(conn.clone()).await?;
      Ok((val, Some(rotated)))
    }
    Err(err)
      if legacy_access_only(conn) && CloudConnector::error_http_status(&err) == Some(401) =>
    {
      Err(ACCESS_ONLY_SESSION_EXPIRED.to_string())
    }
    Err(err) => Err(err),
  }
}

fn merge_live_and_trash(mut live: Vec<View>, trash: Vec<View>, ws_id: Uuid) -> Vec<View> {
  let mut seen: HashSet<Uuid> = HashSet::with_capacity(live.len() + trash.len());
  for v in &mut live {
    if v.workspace_id.is_nil() {
      v.workspace_id = ws_id;
    }
    seen.insert(v.id);
  }
  for mut t in trash {
    if t.workspace_id.is_nil() {
      t.workspace_id = ws_id;
    }
    t.is_deleted = true;
    if seen.insert(t.id) {
      live.push(t);
    }
  }
  live
}

const MAX_CLOUD_MD_CACHE_ENTRIES: usize = 256;

thread_local! {
  /// Bounded account-origin-scoped in-memory Markdown preview cache for non-E2EE
  /// cloud documents. Survives workspace switches for instant 0ms revisit
  /// without ever writing synthetic non-CRDT snapshots into SQLite.
  static CLOUD_MD_CACHE: RefCell<HashMap<(String, Uuid), String>> = RefCell::new(HashMap::new());
}

pub(crate) fn cached_cloud_markdown(origin: &str, doc_id: Uuid) -> Option<String> {
  if !is_cloud_origin(origin) {
    return None;
  }
  CLOUD_MD_CACHE.with(|c| c.borrow().get(&(origin.to_owned(), doc_id)).cloned())
}

pub(crate) fn remember_cloud_markdown(origin: &str, doc_id: Uuid, md: &str) {
  if !is_cloud_origin(origin) {
    return;
  }
  CLOUD_MD_CACHE.with(|c| {
    let mut map = c.borrow_mut();
    if map.len() >= MAX_CLOUD_MD_CACHE_ENTRIES && !map.contains_key(&(origin.to_owned(), doc_id)) {
      map.clear();
    }
    map.insert((origin.to_owned(), doc_id), md.to_owned());
  });
}

pub(crate) fn clear_cloud_markdown_cache() {
  CLOUD_MD_CACHE.with(|c| c.borrow_mut().clear());
}

/// Poll two futures concurrently without pulling in an extra crate.
async fn join2<A, B>(fa: A, fb: B) -> (A::Output, B::Output)
where
  A: Future,
  B: Future,
{
  let mut fa = std::pin::pin!(fa);
  let mut fb = std::pin::pin!(fb);
  let mut out_a = None;
  let mut out_b = None;
  std::future::poll_fn(|cx| {
    if out_a.is_none()
      && let std::task::Poll::Ready(v) = fa.as_mut().poll(cx)
    {
      out_a = Some(v);
    }
    if out_b.is_none()
      && let std::task::Poll::Ready(v) = fb.as_mut().poll(cx)
    {
      out_b = Some(v);
    }
    if out_a.is_some() && out_b.is_some() {
      std::task::Poll::Ready((out_a.take().unwrap(), out_b.take().unwrap()))
    } else {
      std::task::Poll::Pending
    }
  })
  .await
}

/// Poll three futures concurrently without pulling in an extra crate.
async fn join3<A, B, C>(fa: A, fb: B, fc: C) -> (A::Output, B::Output, C::Output)
where
  A: Future,
  B: Future,
  C: Future,
{
  let (a, (b, c)) = join2(fa, join2(fb, fc)).await;
  (a, b, c)
}

type ViewsAndOpeningDoc = (Vec<View>, Option<(Uuid, String)>);

async fn fetch_views_and_first_doc(
  conn: &CloudConnector,
  ws_id: Uuid,
  preferred_doc: crate::startup_prefs::BootstrapDocHint,
) -> Result<ViewsAndOpeningDoc, String> {
  let (live_res, trash_res) = join2(conn.list_views(ws_id), conn.list_trash(ws_id)).await;
  let live = live_res?;
  let trash = trash_res.unwrap_or_default();
  let merged = merge_live_and_trash(live, trash, ws_id);

  let target_doc_id = match preferred_doc {
    crate::startup_prefs::BootstrapDocHint::WorkspaceHome => None,
    crate::startup_prefs::BootstrapDocHint::FirstInSidebar => {
      crate::startup_prefs::first_sidebar_page(&merged).map(|v| v.object_id)
    }
    crate::startup_prefs::BootstrapDocHint::Specific(did) => merged
      .iter()
      .any(|v| is_page_view(v) && !v.is_deleted && v.object_id == did)
      .then_some(did)
      .or_else(|| crate::startup_prefs::first_sidebar_page(&merged).map(|v| v.object_id)),
  };

  let initial_doc = if let Some(doc_id) = target_doc_id {
    let md = conn
      .fetch_document_markdown(ws_id, doc_id)
      .await
      .unwrap_or_default();
    Some((doc_id, md))
  } else {
    None
  };

  Ok((merged, initial_doc))
}

/// Fetch all cloud workspaces, the selected workspace's view tree, and its
/// opening page's Markdown asynchronously (non-blocking on both Desktop & Web).
pub async fn fetch_cloud_bootstrap(
  conn: &mut CloudConnector,
  preferred_ws: Option<Uuid>,
) -> Result<CloudBootstrapPayload, String> {
  fetch_cloud_bootstrap_with_prefs(conn, preferred_ws, None).await
}

pub async fn fetch_cloud_bootstrap_with_prefs(
  conn: &mut CloudConnector,
  preferred_ws: Option<Uuid>,
  prefs_hint: Option<(&VaultStore, &str, bool)>,
) -> Result<CloudBootstrapPayload, String> {
  let (account_id, display_name, avatar_version) =
    if let (Some(uid), Some(dname)) = (conn.user_id(), conn.display_name()) {
      (
        uid.to_string(),
        Some(dname.to_string()),
        conn.avatar_version().map(str::to_string),
      )
    } else {
      let (me, _) = with_auto_refresh(conn, |c| async move { c.fetch_me().await }).await?;
      let uid = me
        .id
        .filter(|s| !s.trim().is_empty())
        .or_else(|| conn.user_id().map(str::to_string))
        .ok_or_else(|| "server /api/auth/me returned empty user id".to_string())?;
      let dname = (!me.display_name.trim().is_empty()).then(|| me.display_name.trim().to_string());
      let av = me
        .avatar_version
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
      *conn = conn
        .clone()
        .with_user_id(Some(uid.clone()))
        .with_display_name(dname.clone())
        .with_avatar_version(av.clone());
      (uid, dname, av)
    };

  let (workspaces, _) =
    with_auto_refresh(conn, |c| async move { c.list_workspaces().await }).await?;
  let scoped_origin = prefs_hint.and_then(|(_, raw_url, _)| {
    let norm = mica_client::normalize_server_url(raw_url)
      .unwrap_or_else(|_| canonicalize_cloud_url(raw_url));
    mica_client::cloud_cache_origin(&norm, &account_id).ok()
  });
  let remembered_ws =
    prefs_hint
      .zip(scoped_origin.as_deref())
      .and_then(|((vault, _, _), cache_origin)| {
        crate::startup_prefs::load_last_workspace(vault, cache_origin)
      });
  let target_ws_id = preferred_ws
    .or(remembered_ws)
    .filter(|&id| workspaces.iter().any(|w| w.id == id))
    .or_else(|| workspaces.first().map(|w| w.id));

  let preferred_doc = match (target_ws_id, prefs_hint, scoped_origin.as_deref()) {
    (Some(ws_id), Some((vault, _, is_startup)), Some(cache_origin)) => {
      crate::startup_prefs::preferred_bootstrap_doc(vault, cache_origin, ws_id, is_startup)
    }
    _ => crate::startup_prefs::BootstrapDocHint::FirstInSidebar,
  };

  let (views, initial_doc) = if let Some(ws_id) = target_ws_id {
    let ((v, d), _) = with_auto_refresh(conn, move |c| async move {
      fetch_views_and_first_doc(&c, ws_id, preferred_doc).await
    })
    .await?;
    (v, d)
  } else {
    (Vec::new(), None)
  };

  Ok(CloudBootstrapPayload {
    account_id,
    display_name,
    avatar_version,
    workspaces,
    active_workspace_id: target_ws_id,
    views,
    initial_doc,
  })
}

/// Fetch the latest cloud Markdown for a single document (with transparent 401 refresh).
pub async fn fetch_cloud_document(
  conn: &mut CloudConnector,
  ws_id: Uuid,
  doc_id: Uuid,
) -> Result<(String, Option<(String, String)>), String> {
  with_auto_refresh(conn, move |c| async move {
    c.fetch_document_markdown(ws_id, doc_id).await
  })
  .await
}

/// Push edited Markdown back to the cloud server (`PATCH .../markdown`, `replace_all`).
///
/// The Mica API server rejects empty `replace_all` payloads to guard against
/// accidental document wipes, so empty buffers are skipped cleanly.
pub async fn push_cloud_document(
  conn: &mut CloudConnector,
  ws_id: Uuid,
  doc_id: Uuid,
  markdown: &str,
) -> Result<Option<(String, String)>, String> {
  if markdown.trim().is_empty() {
    return Ok(None);
  }
  let md_owned = markdown.to_string();
  let ((), rotated) = with_auto_refresh(conn, move |c| {
    let md = md_owned.clone();
    async move { c.save_document_markdown(ws_id, doc_id, &md).await }
  })
  .await?;
  Ok(rotated)
}

/// Coordinates in-flight optimistic view mutations (delete, batch-trash,
/// rename, reorder, empty-trash) against incoming `/ws/.../views` refresh
/// broadcasts so an intermediate `GET /views` can never resurrect newly deleted
/// items or clobber an in-progress title edit.
#[derive(Default)]
pub(crate) struct PendingViewOps {
  in_flight: usize,
  deferred_refresh: Option<(String, String, Uuid)>,
  pending_title_renames: HashMap<Uuid, String>,
}

impl PendingViewOps {
  pub(crate) fn begin_op(&mut self) {
    self.in_flight = self.in_flight.saturating_add(1);
  }

  pub(crate) fn end_op(&mut self) -> Option<(String, String, Uuid)> {
    self.in_flight = self.in_flight.saturating_sub(1);
    if self.in_flight == 0 {
      self.deferred_refresh.take()
    } else {
      None
    }
  }

  pub(crate) fn has_in_flight(&self) -> bool {
    self.in_flight > 0
  }

  pub(crate) fn defer_if_busy(
    &mut self,
    server_url: String,
    cache_origin: String,
    ws_id: Uuid,
  ) -> bool {
    if self.in_flight > 0 {
      self.deferred_refresh = Some((server_url, cache_origin, ws_id));
      true
    } else {
      false
    }
  }

  pub(crate) fn mark_deferred_refresh(
    &mut self,
    server_url: String,
    cache_origin: String,
    ws_id: Uuid,
  ) {
    self.deferred_refresh = Some((server_url, cache_origin, ws_id));
  }

  pub(crate) fn set_pending_title(&mut self, view_id: Uuid, name: String) {
    self.pending_title_renames.insert(view_id, name);
  }

  pub(crate) fn clear_pending_title_if_matches(&mut self, view_id: Uuid, committed: &str) {
    if self
      .pending_title_renames
      .get(&view_id)
      .is_some_and(|cur| cur == committed)
    {
      self.pending_title_renames.remove(&view_id);
    }
  }

  pub(crate) fn clear_pending_title(&mut self, view_id: Uuid) {
    self.pending_title_renames.remove(&view_id);
  }

  pub(crate) fn pending_title_for(&self, view_id: Uuid) -> Option<&str> {
    self.pending_title_renames.get(&view_id).map(String::as_str)
  }

  pub(crate) fn clear_all_pending_titles(&mut self) {
    self.pending_title_renames.clear();
  }
}

/// RAII guard ensuring `PendingViewOps::in_flight` is always decremented even if
/// an async cloud view task is cancelled or panics (`async-review-checklist.md` §3).
struct ViewOpGuard {
  handles: CloudSessionHandles,
}

impl ViewOpGuard {
  fn enter(handles: CloudSessionHandles) -> Self {
    handles.pending_view_ops.borrow_mut().begin_op();
    handles
      .views_refresh_gen
      .set(handles.views_refresh_gen.get_untracked().wrapping_add(1));
    Self { handles }
  }
}

impl Drop for ViewOpGuard {
  fn drop(&mut self) {
    let follow_up = self.handles.pending_view_ops.borrow_mut().end_op();
    if let Some((srv, orig, ws_id)) = follow_up {
      self.handles.refresh_views_only(srv, orig, ws_id);
    }
  }
}

/// Shared UI & storage handles driving cloud auth, workspace bootstrap,
/// tree refresh, and cloud CRUD mutations from `lib.rs`.
#[derive(Clone)]
pub(crate) struct CloudSessionHandles {
  pub app_owner: Owner,
  pub vault: Rc<VaultStore>,
  pub tree: Rc<RefCell<PageTreeModel>>,
  pub docs_store: Rc<RefCell<HashMap<Uuid, String>>>,
  pub favorites: Rc<RefCell<Vec<Uuid>>>,
  pub bridge: Rc<MicaDocumentBridge>,
  pub cloud_connector: Rc<RefCell<CloudConnector>>,
  pub active_origin: Signal<String>,
  pub active_workspace_id: Signal<Uuid>,
  pub active_folder_id: Signal<Uuid>,
  pub active_folder_name: Signal<String>,
  pub workspace_name: Signal<String>,
  pub workspaces: Signal<Vec<WorkspaceEntry>>,
  pub active_doc: Signal<Option<Uuid>>,
  pub focused_nav_id: Signal<Option<Uuid>>,
  pub root_focused: Signal<bool>,
  pub focus_title_rev: Signal<u64>,
  pub sidebar_inline_rename: Signal<Option<Uuid>>,
  pub page_link_view_id: Signal<Option<Uuid>>,
  pub active_title: Signal<String>,
  pub title_input_focused: Signal<bool>,
  pub active_is_favorite: Signal<bool>,
  pub open_tabs: Signal<Vec<OpenTab>>,
  pub active_tab_idx: Signal<usize>,
  pub active_mode: Signal<u8>,
  pub server_url: Signal<String>,
  pub known_servers_sig: Signal<Vec<String>>,
  pub signed_in_origins_sig: Signal<Vec<(String, String)>>,
  pub selected_cloud_origin: Signal<String>,
  pub world_active_origin: Signal<String>,
  pub world_switcher_open: Signal<bool>,
  pub world_can_close: Signal<bool>,
  pub allow_local: bool,
  pub world_busy: Signal<bool>,
  pub world_error: Signal<String>,
  pub world_info: Signal<String>,
  pub account_id: Signal<String>,
  pub account_name: Signal<String>,
  pub account_email: Signal<String>,
  pub account_avatar_version: Signal<Option<String>>,
  pub avatar_cache_bust_rev: Signal<u64>,
  pub is_cloud_signed_in: Signal<bool>,
  /// Login attempt that published the current shared connector.
  pub active_auth_epoch: Signal<Option<u64>>,
  pub cloud_status: Signal<String>,
  pub auth_gen: Signal<u64>,
  pub cloud_load_gen: Signal<u64>,
  pub views_refresh_gen: Signal<u64>,
  pub pending_view_ops: Rc<RefCell<PendingViewOps>>,
  pub doc_fetch_gen: Signal<u64>,
  pub doc_save_gen: Signal<u64>,
  pub doc_loading: Signal<bool>,
  pub doc_load_error: Signal<Option<String>>,
  pub doc_sync: DocSyncController,
  pub views_watcher: ViewsWsWatcher,
  pub refresh_snapshots: Rc<dyn Fn(Uuid)>,
  pub refresh_favorite_pages: Rc<dyn Fn()>,
  pub sync_tree_snapshots: Rc<dyn Fn()>,
  pub open_doc_internal: Rc<dyn Fn(Uuid, String, bool, bool)>,
  pub e2ee_state: crate::e2ee_views::E2eeAppState,
}

pub(crate) fn dedup_view_ids(ids: Vec<Uuid>) -> Vec<Uuid> {
  let mut unique = Vec::with_capacity(ids.len());
  let mut seen = HashSet::new();
  for id in ids {
    if seen.insert(id) {
      unique.push(id);
    }
  }
  unique
}

impl CloudSessionHandles {
  /// Spawn a cloud async task under the long-lived application `Owner` so closing
  /// transient UI scopes (modals, context menus, popovers, hover strips) never
  /// aborts an in-flight HTTP mutation before it reaches the server.
  pub(crate) fn spawn_on_app<F>(&self, fut: F)
  where
    F: Future<Output = ()> + 'static,
  {
    self.app_owner.run(move || {
      spawn(fut);
    });
  }

  /// Sync a renamed view (page or folder) to cloud with pending-title protection
  /// so concurrent `views_changed` broadcasts cannot revert it mid-flight.
  /// Return `true` when `ws_id` is registered as an `e2ee_v1` encrypted workspace.
  pub(crate) fn is_workspace_e2ee(&self, ws_id: Uuid) -> bool {
    !ws_id.is_nil() && self.e2ee_state.is_workspace_encrypted(ws_id)
  }

  /// Load views for `ws_id` from local SQLite, decrypting `encrypted_meta` in
  /// memory when `ws_id` is an `e2ee_v1` workspace.
  pub(crate) fn load_workspace_views(&self, origin: &str, ws_id: Uuid) -> Vec<View> {
    if self.is_workspace_e2ee(ws_id) {
      mica_client::E2eeVaultBridge::load_views_decrypted(
        &self.vault,
        origin,
        ws_id,
        &self.e2ee_state.key_manager,
      )
    } else {
      self.vault.list_workspace_views(origin, ws_id)
    }
  }

  /// Hydrate decrypted `{name, icon}` onto views in memory when `ws_id` is `e2ee_v1`.
  pub(crate) fn hydrate_views_for_workspace(
    &self,
    origin: &str,
    ws_id: Uuid,
    views: Vec<View>,
  ) -> Vec<View> {
    if self.is_workspace_e2ee(ws_id) {
      self
        .e2ee_state
        .key_manager
        .hydrate_views_in_memory(origin, ws_id, views)
    } else {
      views
    }
  }

  /// Persist a workspace's full view list to local SQLite; for `e2ee_v1`
  /// workspaces scrubs `name`/`icon` and writes ONLY `MCE1` `encrypted_meta`.
  pub(crate) fn save_workspace_views(&self, origin: &str, ws_id: Uuid, views: &[View]) {
    if self.is_workspace_e2ee(ws_id) {
      let _ = mica_client::E2eeVaultBridge::replace_workspace_views_ciphertext(
        &self.vault,
        origin,
        ws_id,
        views,
      );
    } else {
      let _ = self.vault.replace_workspace_views(origin, ws_id, views);
    }
  }

  /// Persist a single view to local SQLite; for `e2ee_v1` workspaces ensures
  /// `encrypted_meta` is populated and writes ONLY ciphertext to disk.
  pub(crate) fn save_single_view(&self, origin: &str, ws_id: Uuid, view: &View) {
    if self.is_workspace_e2ee(ws_id) {
      let mut row = view.clone();
      if row
        .encrypted_meta
        .as_deref()
        .is_none_or(|s| s.trim().is_empty())
        && let Ok(enc) = self.e2ee_state.key_manager.encrypt_view_meta(
          origin,
          ws_id,
          row.id,
          &row.name,
          row.icon.clone(),
        )
      {
        row.encrypted_meta = Some(enc);
      }
      let _ = mica_client::E2eeVaultBridge::save_view_ciphertext(&self.vault, origin, &row);
    } else {
      let _ = self.vault.save_view(origin, view);
    }
  }

  /// Load a cached document's Markdown from local SQLite, decrypting in memory
  /// for `e2ee_v1` workspaces.
  pub(crate) fn load_doc_markdown_for_workspace(
    &self,
    origin: &str,
    ws_id: Uuid,
    doc_id: Uuid,
  ) -> Option<String> {
    if self.is_workspace_e2ee(ws_id) {
      mica_client::E2eeVaultBridge::load_doc_markdown_decrypted(
        &self.vault,
        origin,
        ws_id,
        doc_id,
        &self.e2ee_state.key_manager,
      )
    } else {
      self.vault.load_markdown(origin, doc_id)
    }
  }

  /// Phase 3: Automatically register this user's hybrid `X25519 + ML-KEM-768`
  /// public identity key (`PUT /api/e2ee/identity`) and attempt zero-touch
  /// member-wrap unlock (`GET /api/workspaces/{ws}/e2ee/my-wraps`) for every
  /// locked `e2ee_v1` workspace so invited collaborators never need the owner's
  /// recovery code.
  pub(crate) fn ensure_e2ee_identity_and_auto_unlock(
    &self,
    cache_origin: String,
    account_id_str: String,
    locked_e2ee_ws_ids: Vec<(Uuid, String)>,
  ) {
    let Ok(user_id) = Uuid::parse_str(account_id_str.trim()) else {
      return;
    };
    let Ok((identity_kp, reg_req)) = self
      .e2ee_state
      .key_manager
      .ensure_member_identity(&cache_origin, user_id)
    else {
      return;
    };
    let mut conn = self.cloud_connector.borrow().clone();
    let claim = conn.claims().capture();
    let shared_conn = self.cloud_connector.clone();
    let h = self.clone();
    self.app_owner.run(move || {
      spawn(async move {
        let _ = with_auto_refresh(&mut conn, move |c| {
          let r = reg_req.clone();
          async move { c.register_e2ee_identity(&r).await }
        })
        .await;
        if !shared_conn.borrow().claims().is_current(&claim) {
          return;
        }
        let is_web = h.e2ee_state.is_web_client.get_untracked();
        let persist = !is_web && h.e2ee_state.remember_on_device.get_untracked();
        for (ws_id, enc_name_b64) in locked_e2ee_ws_ids {
          if h.e2ee_state.key_manager.is_unlocked(&cache_origin, ws_id) {
            continue;
          }
          if is_web
            && h
              .e2ee_state
              .workspace_meta(ws_id)
              .is_some_and(|m| !m.allow_web_unlock)
          {
            continue;
          }
          let wraps_res = with_auto_refresh(&mut conn, move |c| async move {
            c.get_my_e2ee_wraps(ws_id).await
          })
          .await;
          if !shared_conn.borrow().claims().is_current(&claim) {
            return;
          }
          if let Ok((wraps, _)) = wraps_res
            && !wraps.wraps.is_empty()
            && h
              .e2ee_state
              .key_manager
              .unlock_with_member_wraps(&cache_origin, user_id, &identity_kp, &wraps, persist)
              .is_ok()
          {
            h.e2ee_state.bump_rev();
            let dec_name = if !enc_name_b64.is_empty() {
              h.e2ee_state
                .key_manager
                .decrypt_workspace_name(&cache_origin, ws_id, &enc_name_b64)
                .unwrap_or_else(|_| "加密工作区".to_string())
            } else {
              "加密工作区".to_string()
            };
            h.workspaces.update(|list| {
              if let Some(entry) = list.iter_mut().find(|e| e.id == ws_id) {
                entry.name = dec_name.clone();
              }
            });
            if h.active_origin.get_untracked() == cache_origin
              && h.active_workspace_id.get_untracked() == ws_id
            {
              h.refresh_after_e2ee_unlock(cache_origin.clone(), ws_id, dec_name);
            }
          }
        }
        // Proactively refresh member status & `e2ee_rotation_required` for the active
        // unlocked `e2ee_v1` workspace so the top rotation warning banner appears immediately.
        let cur_ws = h.active_workspace_id.get_untracked();
        if h.active_origin.get_untracked() == cache_origin
          && h.e2ee_state.is_workspace_encrypted(cur_ws)
          && !h.e2ee_state.is_workspace_locked(&cache_origin, cur_ws)
          && let Ok((resp, _)) = with_auto_refresh(&mut conn, move |c| async move {
            c.list_e2ee_members(cur_ws).await
          })
          .await
          && shared_conn.borrow().claims().is_current(&claim)
          && h.active_workspace_id.get_untracked() == cur_ws
        {
          h.e2ee_state.e2ee_members.set(resp.members);
          h.e2ee_state
            .e2ee_rotation_required
            .set(resp.rotation_required);
        }
      });
    });
  }

  /// Re-hydrate decrypted sidebar views and reopen the active workspace after a
  /// locked `e2ee_v1` workspace unlocks via recovery code or hybrid pairing.
  pub(crate) fn refresh_after_e2ee_unlock(&self, origin: String, ws_id: Uuid, ws_name: String) {
    if self.active_origin.get_untracked() != origin
      || self.active_workspace_id.get_untracked() != ws_id
    {
      return;
    }
    let views = self.load_workspace_views(&origin, ws_id);
    if !views.is_empty() {
      self.apply_workspace_views_with_options(
        origin.clone(),
        ws_id,
        ws_name.clone(),
        views,
        None,
        self.active_doc.get_untracked(),
        false,
        false,
      );
    }
    if is_cloud_origin(&origin) && self.is_cloud_signed_in.get_untracked() {
      self.refresh_workspace_with_target(origin, ws_id, ws_name, None, None);
    }
  }

  pub(crate) fn rename_cloud_view(
    &self,
    origin: &str,
    ws_id: Uuid,
    view_id: Uuid,
    next_name: String,
  ) {
    if !is_cloud_origin(origin) || !self.is_cloud_signed_in.get_untracked() || ws_id.is_nil() {
      self
        .pending_view_ops
        .borrow_mut()
        .clear_pending_title(view_id);
      return;
    }
    self
      .pending_view_ops
      .borrow_mut()
      .set_pending_title(view_id, next_name.clone());
    let rename_req = next_name.clone();
    let ops_done = self.pending_view_ops.clone();
    let e2ee_meta_opt = if self.is_workspace_e2ee(ws_id) {
      let cur_icon = self.tree.borrow().get(view_id).and_then(|v| v.icon.clone());
      self
        .e2ee_state
        .key_manager
        .encrypt_view_meta(origin, ws_id, view_id, &rename_req, cur_icon)
        .ok()
    } else {
      None
    };
    let is_e2ee = self.is_workspace_e2ee(ws_id);
    self.spawn_cloud_op_with_done(
      "云端重命名",
      move |c| {
        let rename_req = rename_req.clone();
        let e2ee_meta_opt = e2ee_meta_opt.clone();
        async move {
          if is_e2ee {
            let meta =
              e2ee_meta_opt.ok_or_else(|| "加密工作区已锁定，无法加密视图标题".to_string())?;
            c.update_e2ee_view(ws_id, view_id, &meta).await.map(|_| ())
          } else {
            c.update_view(ws_id, view_id, &rename_req, None)
              .await
              .map(|_| ())
          }
        }
      },
      Some(Box::new(move |_ok| {
        ops_done
          .borrow_mut()
          .clear_pending_title_if_matches(view_id, &next_name);
      })),
    );
  }

  /// Handle an unrecoverable cloud 401 (refresh token expired or revoked) with
  /// ownership verification so a stale request from a previous server/account
  /// can never terminate a newly signed-in session (`async-review-checklist.md` §1).
  pub(crate) fn mark_cloud_session_expired(&self, target_server_url: &str, open_prompt: bool) {
    let cur_srv = canonicalize_cloud_url(&self.server_url.get_untracked());
    let target_norm = canonicalize_cloud_url(target_server_url);
    if !target_norm.is_empty() && !cur_srv.is_empty() && cur_srv != target_norm {
      return;
    }
    let origin_to_clear = if !target_norm.is_empty() {
      target_norm
    } else {
      cur_srv
    };
    if !origin_to_clear.is_empty() {
      clear_refresh_gate_for_server(&origin_to_clear);
      let _ = self.vault.clear_server_credential(&origin_to_clear);
      let mut creds = self.signed_in_origins_sig.get_untracked();
      creds.retain(|(o, _)| canonicalize_cloud_url(o) != origin_to_clear);
      self.signed_in_origins_sig.set(creds);
    }
    // A pending bootstrap from this login must not publish its old copy after
    // the rejection. Preserve a newer interactive login that is still pending.
    if self.active_auth_epoch.get_untracked() == Some(self.auth_gen.get_untracked()) {
      self
        .auth_gen
        .set(self.auth_gen.get_untracked().wrapping_add(1));
      self.world_busy.set(false);
    }
    self.active_auth_epoch.set(None);
    clear_cloud_markdown_cache();
    *self.cloud_connector.borrow_mut() = CloudConnector::new(CloudConfig {
      server_url: origin_to_clear,
      access_token: None,
      email: None,
    });
    self.doc_sync.close();
    self.views_watcher.stop();
    self.is_cloud_signed_in.set(false);
    self.doc_loading.set(false);
    self.world_error.set("登录已过期，请重新登录".to_string());
    self
      .cloud_status
      .set("云端登录已过期，请重新登录".to_string());

    // Never leave an uncached cloud page looking like a blank empty document.
    if is_cloud_origin(&self.active_origin.get_untracked())
      && let Some(did) = self.active_doc.get_untracked()
    {
      let has_local_body = self.docs_store.borrow().contains_key(&did)
        || self
          .vault
          .load_markdown(&self.active_origin.get_untracked(), did)
          .is_some();
      if !has_local_body {
        self.doc_load_error.set(Some(
          "云端登录已过期，暂无法拉取该页面最新内容（云端数据安全无损），请重新登录后继续。"
            .to_string(),
        ));
      }
    }

    if !self.allow_local {
      self.world_can_close.set(false);
      self.world_switcher_open.set(true);
    } else if open_prompt {
      self.world_switcher_open.set(true);
    }
  }

  /// Fire a background cloud mutation with transparent 401 token refresh,
  /// ownership verification, and RAII in-flight view-op tracking so concurrent
  /// `views_changed` WS events never resurrect optimistically deleted items.
  pub(crate) fn spawn_cloud_op<F, Fut>(&self, label: &'static str, op: F)
  where
    F: Fn(CloudConnector) -> Fut + 'static,
    Fut: std::future::Future<Output = Result<(), String>> + 'static,
  {
    self.spawn_cloud_op_with_done(label, op, None);
  }

  /// Same as [`Self::spawn_cloud_op`], with an optional completion callback
  /// invoked on the UI owner once the request settles (e.g., to release a
  /// pending title rename lock).
  pub(crate) fn spawn_cloud_op_with_done<F, Fut>(
    &self,
    label: &'static str,
    op: F,
    on_done: Option<Box<dyn FnOnce(bool)>>,
  ) where
    F: Fn(CloudConnector) -> Fut + 'static,
    Fut: std::future::Future<Output = Result<(), String>> + 'static,
  {
    let orig = self.active_origin.get_untracked();
    if !is_cloud_origin(&orig) || !self.is_cloud_signed_in.get_untracked() {
      if let Some(cb) = on_done {
        cb(true);
      }
      return;
    }
    let cur_ws = self.active_workspace_id.get_untracked();
    let srv_url = self.server_url.get_untracked();
    let mut conn = self.cloud_connector.borrow().clone();
    let auth_epoch = self.active_auth_epoch.get_untracked();
    let h = self.clone();
    let guard = ViewOpGuard::enter(self.clone());
    self.spawn_on_app(async move {
      let _guard = guard;
      let res = with_auto_refresh(&mut conn, op).await;
      let ok = res.is_ok();
      if let Some(cb) = on_done {
        cb(ok);
      }
      if h.active_auth_epoch.get_untracked() != auth_epoch
        || h.active_origin.get_untracked() != orig
      {
        return;
      }
      match res {
        Ok(_) => {}
        Err(err) => {
          if is_session_expired_error(&err) {
            h.mark_cloud_session_expired(&srv_url, false);
          } else {
            let msg = format!("{label}失败：{err}");
            h.cloud_status.set(msg.clone());
            h.bridge.set_status_flash(msg);
            if !cur_ws.is_nil() {
              h.pending_view_ops
                .borrow_mut()
                .mark_deferred_refresh(srv_url, orig, cur_ws);
            }
          }
        }
      }
    });
  }

  /// Apply a workspace's view tree and optional opening document to the UI shell
  /// (and optionally mirror them into the local SQLite vault).
  pub(crate) fn apply_workspace_views(
    &self,
    origin: String,
    ws_id: Uuid,
    ws_name: String,
    views: Vec<View>,
    initial_doc: Option<(Uuid, String)>,
    mirror_to_vault: bool,
  ) {
    self.apply_workspace_views_with_options(
      origin,
      ws_id,
      ws_name,
      views,
      initial_doc,
      None,
      mirror_to_vault,
      false,
    );
  }

  #[allow(clippy::too_many_arguments)]
  pub(crate) fn apply_workspace_views_with_mode(
    &self,
    origin: String,
    ws_id: Uuid,
    ws_name: String,
    views: Vec<View>,
    initial_doc: Option<(Uuid, String)>,
    mirror_to_vault: bool,
    is_startup: bool,
  ) {
    self.apply_workspace_views_with_options(
      origin,
      ws_id,
      ws_name,
      views,
      initial_doc,
      None,
      mirror_to_vault,
      is_startup,
    );
  }

  #[allow(clippy::too_many_arguments)]
  pub(crate) fn apply_workspace_views_with_options(
    &self,
    origin: String,
    ws_id: Uuid,
    ws_name: String,
    views: Vec<View>,
    initial_doc: Option<(Uuid, String)>,
    explicit_doc_id: Option<Uuid>,
    mirror_to_vault: bool,
    is_startup: bool,
  ) {
    self.bridge.flush_pending_persist();
    self
      .views_refresh_gen
      .set(self.views_refresh_gen.get_untracked().wrapping_add(1));
    self
      .pending_view_ops
      .borrow_mut()
      .clear_all_pending_titles();
    let is_cloud = is_cloud_origin(&origin);
    let is_e2ee = self.is_workspace_e2ee(ws_id);
    if mirror_to_vault {
      self.save_workspace_views(&origin, ws_id, &views);
      // For cloud origins, `SqliteSyncStorage` / `E2eeSyncEngine` owns the authoritative
      // Yrs CRDT snapshot; never overwrite it with a synthetic Markdown parse.
      if !is_cloud && let Some((did, ref md)) = initial_doc {
        if is_e2ee {
          let _ = mica_client::E2eeVaultBridge::save_markdown_ciphertext(
            &self.vault,
            &origin,
            ws_id,
            did,
            md,
            &self.e2ee_state.key_manager,
          );
        } else {
          let _ = self.vault.save_markdown(&origin, did, md);
        }
      }
    }
    let views = self.hydrate_views_for_workspace(&origin, ws_id, views);

    let explicit_doc = if is_startup {
      None
    } else {
      explicit_doc_id.or_else(|| initial_doc.as_ref().map(|(did, _)| *did))
    };
    let plan = crate::startup_prefs::resolve_opening_plan(
      &self.vault,
      &origin,
      ws_id,
      &views,
      explicit_doc,
      is_startup,
    );
    let opening_page = plan.active_doc_id().and_then(|did| {
      views
        .iter()
        .find(|r| is_page_view(r) && !r.is_deleted && r.object_id == did)
    });

    // Avoid synchronously reading thousands of SQLite snapshots on the UI thread
    // when switching large cloud workspaces (e.g. 3,000+ pages). Cloud pages are
    // loaded lazily on open, and uncached pages are deliberately omitted from
    // `next_docs` so `open_doc_internal` can distinguish "not yet fetched" from
    // "genuinely empty" and show a loading skeleton instead of a blank page.
    let mut next_docs = HashMap::new();
    if is_cloud {
      if let Some((did, md)) = initial_doc.clone() {
        next_docs.insert(did, md);
      }
      if let Some(page) = opening_page
        && !next_docs.contains_key(&page.object_id)
        && let Some(md) = self
          .load_doc_markdown_for_workspace(&origin, ws_id, page.object_id)
          .or_else(|| {
            (!self.is_workspace_e2ee(ws_id))
              .then(|| cached_cloud_markdown(&origin, page.object_id))
              .flatten()
          })
      {
        next_docs.insert(page.object_id, md);
      }
    } else {
      for row in &views {
        if is_page_view(row)
          && let Some(md) = self.load_doc_markdown_for_workspace(&origin, ws_id, row.object_id)
        {
          next_docs.insert(row.object_id, md);
        }
      }
      if let Some((did, md)) = initial_doc.clone() {
        next_docs.insert(did, md);
      }
    }

    // Every workspace open / switch starts with all folders collapsed by default,
    // except when explicitly jumping to a target page (e.g., cross-workspace search).
    let mut next_tree = PageTreeModel::new(views.clone());
    if explicit_doc_id.is_some()
      && let Some(page) = opening_page
    {
      next_tree.reveal(page.id);
    }
    // Derive breadcrumb folder strictly from `opening_page`'s real parent chain;
    // never fall back to `ws_name` (which produced `compute > compute > 暂无页面`).
    let (fid, fname) = if let Some(page) = opening_page {
      (
        page.parent_view_id.unwrap_or_else(Uuid::nil),
        crate::app_modals::resolve_parent_folder_name(&next_tree, page.object_id)
          .unwrap_or_default(),
      )
    } else {
      (Uuid::nil(), String::new())
    };
    let opening_already_synced = opening_page.is_some_and(|page| {
      is_cloud
        && self.is_cloud_signed_in.get_untracked()
        && !ws_id.is_nil()
        && self.doc_sync.is_active_for(&origin, ws_id, page.object_id)
        && (self.doc_sync.is_ready_for(&origin, ws_id, page.object_id)
          || self.bridge.is_crdt_synced()
          || !self.bridge.is_effectively_empty())
    });
    if opening_already_synced && let Some(page) = opening_page {
      next_docs.insert(page.object_id, self.bridge.export_markdown());
    }
    *self.tree.borrow_mut() = next_tree;
    *self.docs_store.borrow_mut() = next_docs.clone();
    *self.favorites.borrow_mut() = self.vault.favorites_for(ws_id);

    self.active_workspace_id.set(ws_id);
    self.active_origin.set(origin.clone());
    self.workspace_name.set(ws_name);
    self.active_folder_id.set(fid);
    self.active_folder_name.set(fname);
    self.root_focused.set(false);
    self.focused_nav_id.set(opening_page.map(|p| p.id));

    if is_cloud
      && self.is_cloud_signed_in.get_untracked()
      && !ws_id.is_nil()
      && self.e2ee_state.is_workspace_locked(&origin, ws_id)
    {
      let enc_name = self
        .e2ee_state
        .workspace_meta(ws_id)
        .map(|m| m.encrypted_name_b64)
        .unwrap_or_default();
      self.ensure_e2ee_identity_and_auto_unlock(
        origin.clone(),
        self.account_id.get_untracked(),
        vec![(ws_id, enc_name)],
      );
    }

    if let Some(page) = opening_page {
      let doc_id = page.object_id;
      let title = page.name.clone();
      let cached_md = next_docs.get(&doc_id).cloned();
      let is_cloud_signed = is_cloud && self.is_cloud_signed_in.get_untracked() && !ws_id.is_nil();
      let active_md = cached_md.clone().unwrap_or_default();
      self.active_doc.set(Some(doc_id));
      self.page_link_view_id.set(Some(page.id));
      self.active_title.set(title.clone());
      self
        .active_is_favorite
        .set(self.favorites.borrow().contains(&doc_id));
      (self.refresh_snapshots)(doc_id);
      self
        .doc_loading
        .set(!opening_already_synced && is_cloud_signed && cached_md.is_none());
      if is_cloud && !is_cloud_signed && cached_md.is_none() {
        self.doc_load_error.set(Some(
          "云端登录已过期，暂无法拉取该页面最新内容（云端数据安全无损），请重新登录后继续。"
            .to_string(),
        ));
      } else {
        self.doc_load_error.set(None);
      }
      // Never overwrite a live CRDT-synced cloud document with a synthetic
      // `load_markdown` session when bootstrap / workspace refresh lands on the
      // already-open page: doing so drops `crdt_synced` to `false` while
      // `doc_sync.open_cloud_doc` returns early, letting fallback `PATCH /markdown`
      // (`replace_all`) race with the live WS room (yanking the caret to line start
      // and duplicating un-pushed local blocks on every edit).
      if !opening_already_synced {
        self.bridge.load_markdown(&active_md);
      }
      let tabs = if plan.tabs.is_empty() {
        vec![OpenTab::single(doc_id, title)]
      } else {
        plan.tabs
      };
      let active_idx = plan.active_idx.min(tabs.len().saturating_sub(1));
      self.open_tabs.set(tabs);
      self.active_tab_idx.set(active_idx);
      if is_cloud_signed {
        let srv_url = self.server_url.get_untracked();
        self.doc_sync.open_cloud_doc(
          srv_url.clone(),
          origin.clone(),
          ws_id,
          doc_id,
          self.account_name.get_untracked(),
        );
        // Race pooled HTTP `GET /markdown` against cold WebSocket CRDT bootstrap
        // for uncached non-E2EE pages so cross-workspace jumps / workspace
        // switches never stall behind a cold TCP+TLS+WS handshake or WS 401.
        if !opening_already_synced && cached_md.is_none() && !self.is_workspace_e2ee(ws_id) {
          let auth_epoch = self.active_auth_epoch.get_untracked();
          let fetch_epoch = self.doc_fetch_gen.get_untracked().wrapping_add(1);
          self.doc_fetch_gen.set(fetch_epoch);
          let mut conn = self.cloud_connector.borrow().clone();
          let h = self.clone();
          let orig_req = origin.clone();
          self.spawn_on_app(async move {
            let res = fetch_cloud_document(&mut conn, ws_id, doc_id).await;
            if h.active_auth_epoch.get_untracked() != auth_epoch
              || h.doc_fetch_gen.get_untracked() != fetch_epoch
              || h.active_origin.get_untracked() != orig_req
              || h.active_workspace_id.get_untracked() != ws_id
              || h.active_doc.get_untracked() != Some(doc_id)
            {
              return;
            }
            h.doc_loading.set(false);
            match res {
              Ok((remote_md, _)) => {
                h.doc_load_error.set(None);
                remember_cloud_markdown(&orig_req, doc_id, &remote_md);
                h.docs_store.borrow_mut().insert(doc_id, remote_md.clone());
                if !h.doc_sync.is_ready_for(&orig_req, ws_id, doc_id)
                  && !h.bridge.is_crdt_synced()
                  && h.bridge.is_effectively_empty()
                {
                  h.bridge.load_markdown(&remote_md);
                }
              }
              Err(err) => {
                if is_session_expired_error(&err) {
                  h.mark_cloud_session_expired(&srv_url, false);
                } else if !h.doc_sync.is_ready_for(&orig_req, ws_id, doc_id)
                  && h.bridge.is_effectively_empty()
                {
                  h.doc_load_error
                    .set(Some(format!("无法从云端加载页面：{err}")));
                }
              }
            }
          });
        }
      } else {
        self.doc_sync.close();
      }
    } else {
      self.close_active_doc();
    }

    if is_cloud && self.is_cloud_signed_in.get_untracked() && !ws_id.is_nil() {
      let srv_url = self.server_url.get_untracked();
      self.views_watcher.watch(srv_url, origin, ws_id);
    } else {
      self.views_watcher.stop();
    }

    (self.refresh_favorite_pages)();
    self.active_mode.set(MODE_DOC);
    (self.sync_tree_snapshots)();
  }

  /// Apply a complete snapshot of the current workspace to tabs and their back/forward
  /// stacks. Keep the active tab in place when only background pages disappeared.
  pub(crate) fn reconcile_open_tabs(&self, live_docs: &HashSet<Uuid>) {
    if self
      .focused_nav_id
      .get_untracked()
      .is_some_and(|id| self.tree.borrow().get(id).is_none_or(|v| v.is_deleted))
    {
      self.focused_nav_id.set(None);
    }

    let mut tabs = self.open_tabs.get_untracked();
    let active = self.active_doc.get_untracked();
    let active_gone = active.is_some_and(|id| !live_docs.contains(&id));
    let old_idx = self.active_tab_idx.get_untracked().min(tabs.len());
    // Prefer the tab on the right of a deleted active tab, falling back to its left.
    // Counting survivors also preserves the exact tab when one document is open twice.
    let next_idx = tabs[..old_idx]
      .iter()
      .filter(|t| live_docs.contains(&t.doc_id))
      .count();
    let before = tabs.len();
    tabs.retain(|t| live_docs.contains(&t.doc_id));
    let mut changed = before != tabs.len();
    for tab in &mut tabs {
      let before = tab.history.len();
      let cursor = tab
        .history
        .iter()
        .take(tab.cursor)
        .filter(|(id, _)| live_docs.contains(id))
        .count();
      tab.history.retain(|(id, _)| live_docs.contains(id));
      tab.cursor = cursor.min(tab.history.len().saturating_sub(1));
      changed |= tab.history.len() != before;
    }
    if !changed && !active_gone {
      return;
    }
    if tabs.is_empty() {
      if active_gone {
        self.bridge.flush_pending_persist();
        self.close_active_doc();
      } else {
        self.open_tabs.set(tabs);
        self.active_tab_idx.set(0);
      }
      return;
    }
    let idx = next_idx.min(tabs.len() - 1);
    let next = active_gone.then(|| (tabs[idx].doc_id, tabs[idx].title.clone()));
    self.open_tabs.set(tabs);
    self.active_tab_idx.set(idx);
    if let Some((id, title)) = next {
      (self.open_doc_internal)(id, title, false, false);
    }
  }

  /// Leave the editor with no page open (the start pane shows instead): used
  /// when a workspace has no pages and when the last open page is trashed.
  pub(crate) fn close_active_doc(&self) {
    self.doc_sync.close();
    self.doc_loading.set(false);
    self.doc_load_error.set(None);
    self.active_doc.set(None);
    self.page_link_view_id.set(None);
    self.active_title.set("暂无页面".to_string());
    self.active_is_favorite.set(false);
    self.bridge.load_markdown("");
    self.open_tabs.set(Vec::new());
    self.active_tab_idx.set(0);
  }

  /// Lightweight sidebar-only tree refresh triggered by `/ws/workspaces/{ws}/views`
  /// (`{"type":"views_changed"}`) — updates folders, pages, titles, and trash
  /// without disturbing the active editor CRDT document, any in-flight local view
  /// mutation, or an in-progress title edit.
  pub(crate) fn refresh_views_only(&self, server_url: String, cache_origin: String, ws_id: Uuid) {
    if !is_cloud_origin(&cache_origin) || !self.is_cloud_signed_in.get_untracked() || ws_id.is_nil()
    {
      return;
    }
    if self.pending_view_ops.borrow_mut().defer_if_busy(
      server_url.clone(),
      cache_origin.clone(),
      ws_id,
    ) {
      return;
    }
    let refresh_epoch = self.views_refresh_gen.get_untracked().wrapping_add(1);
    self.views_refresh_gen.set(refresh_epoch);
    let mut conn = self.cloud_connector.borrow().clone();
    let h = self.clone();
    self.spawn_on_app(async move {
      let res = async {
        let ((live, trash), _) = with_auto_refresh(&mut conn, move |c| async move {
          let (live_res, trash_res) = join2(c.list_views(ws_id), c.list_trash(ws_id)).await;
          let live = live_res?;
          let trash = trash_res.unwrap_or_default();
          Ok((live, trash))
        })
        .await?;
        Ok::<_, String>(merge_live_and_trash(live, trash, ws_id))
      }
      .await;
      if h.views_refresh_gen.get_untracked() != refresh_epoch
        || h.pending_view_ops.borrow().has_in_flight()
        || h.active_origin.get_untracked() != cache_origin
        || h.active_workspace_id.get_untracked() != ws_id
        || !h.is_cloud_signed_in.get_untracked()
      {
        return;
      }
      if let Ok(merged) = res {
        h.save_workspace_views(&cache_origin, ws_id, &merged);
        let mut merged = h.hydrate_views_for_workspace(&cache_origin, ws_id, merged);
        // Preserve any locally typed, not-yet-flushed title edits so a background
        // `views_changed` refresh never reverts the sidebar or title input mid-edit.
        {
          let ops = h.pending_view_ops.borrow();
          for row in &mut merged {
            if let Some(local_name) = ops.pending_title_for(row.id) {
              row.name = local_name.to_string();
            }
          }
        }
        let page_cnt = merged
          .iter()
          .filter(|v| is_page_view(v) && !v.is_deleted)
          .count();
        let mut all = h.workspaces.get_untracked();
        for w in &mut all {
          if w.id == ws_id {
            w.page_count = Some(page_cnt);
          }
        }
        h.workspaces.set(all);

        h.tree.borrow_mut().replace_views(merged.clone());
        h.reconcile_open_tabs(&live_document_ids(&merged));

        if let Some(cur_doc) = h.active_doc.get_untracked()
          && let Some(row) = merged
            .iter()
            .find(|v| is_page_view(v) && !v.is_deleted && v.object_id == cur_doc)
        {
          let editing_this_title = h.title_input_focused.get_untracked()
            || h
              .pending_view_ops
              .borrow()
              .pending_title_for(row.id)
              .is_some();
          if !editing_this_title && h.active_title.get_untracked() != row.name {
            h.active_title.set(row.name.clone());
            let mut tabs = h.open_tabs.get_untracked();
            for tab in &mut tabs {
              if tab.doc_id == cur_doc {
                tab.title = row.name.clone();
              }
            }
            h.open_tabs.set(tabs);
          }
        }
        (h.refresh_favorite_pages)();
        (h.sync_tree_snapshots)();
      }
    });
  }

  /// Put the UI shell into an immediate, clean loading state when switching to an
  /// uncached cloud workspace (instead of clearing to a misleading "暂无页面" empty
  /// state while `GET /views` is still in flight).
  pub(crate) fn begin_cloud_workspace_switch(&self, origin: String, ws_id: Uuid, ws_name: String) {
    self.bridge.flush_pending_persist();
    self
      .views_refresh_gen
      .set(self.views_refresh_gen.get_untracked().wrapping_add(1));
    self
      .pending_view_ops
      .borrow_mut()
      .clear_all_pending_titles();
    self.doc_sync.close();
    self.views_watcher.stop();

    *self.tree.borrow_mut() = PageTreeModel::new(Vec::new());
    *self.docs_store.borrow_mut() = HashMap::new();
    *self.favorites.borrow_mut() = self.vault.favorites_for(ws_id);

    self.active_workspace_id.set(ws_id);
    self.active_origin.set(origin);
    self.workspace_name.set(ws_name.clone());
    self.active_folder_id.set(Uuid::nil());
    self.active_folder_name.set(String::new());
    self.root_focused.set(false);
    self.focused_nav_id.set(None);
    self.active_doc.set(None);
    self.page_link_view_id.set(None);
    self.active_title.set(format!("正在加载 {ws_name}…"));
    self.active_is_favorite.set(false);
    self.doc_load_error.set(None);
    self.doc_loading.set(true);
    self.bridge.load_markdown("");
    self.open_tabs.set(Vec::new());
    self.active_tab_idx.set(0);
    self.active_mode.set(MODE_DOC);
    (self.refresh_favorite_pages)();
    (self.sync_tree_snapshots)();
  }

  /// Refresh a single cloud workspace's tree and opening document asynchronously.
  ///
  /// Fetches `list_views` + `list_trash` first and renders the sidebar tree
  /// immediately upon arrival (so 1,000+ page workspaces do not block on opening
  /// document Markdown); the opening page then streams through `doc_sync`.
  pub(crate) fn refresh_workspace(
    &self,
    origin: String,
    ws_id: Uuid,
    ws_name: String,
    preferred_doc: Option<Uuid>,
  ) {
    self.refresh_workspace_with_target(origin, ws_id, ws_name, preferred_doc, None);
  }

  fn refresh_workspace_with_target(
    &self,
    origin: String,
    ws_id: Uuid,
    ws_name: String,
    preferred_doc: Option<Uuid>,
    preferred_folder: Option<Uuid>,
  ) {
    if !is_cloud_origin(&origin) || !self.is_cloud_signed_in.get_untracked() {
      self.doc_loading.set(false);
      return;
    }
    let epoch = self.cloud_load_gen.get_untracked().wrapping_add(1);
    self.cloud_load_gen.set(epoch);
    self.doc_load_error.set(None);
    self
      .cloud_status
      .set(format!("正在同步云端工作区：{ws_name}…"));
    let srv_url = self.server_url.get_untracked();
    let mut conn = self.cloud_connector.borrow().clone();
    let auth_epoch = self.active_auth_epoch.get_untracked();
    let prefetch_doc_id = preferred_doc.filter(|&did| {
      !self.is_workspace_e2ee(ws_id)
        && self
          .load_doc_markdown_for_workspace(&origin, ws_id, did)
          .is_none()
        && cached_cloud_markdown(&origin, did).is_none()
    });
    let h = self.clone();
    self.spawn_on_app(async move {
      let res = with_auto_refresh(&mut conn, move |c| async move {
        let doc_fut = async {
          if let Some(did) = prefetch_doc_id {
            c.fetch_document_markdown(ws_id, did)
              .await
              .ok()
              .map(|md| (did, md))
          } else {
            None
          }
        };
        let (live_res, trash_res, prefetched_doc) =
          join3(c.list_views(ws_id), c.list_trash(ws_id), doc_fut).await;
        let live = live_res?;
        let trash = trash_res.unwrap_or_default();
        Ok((merge_live_and_trash(live, trash, ws_id), prefetched_doc))
      })
      .await;
      if h.active_auth_epoch.get_untracked() != auth_epoch
        || h.cloud_load_gen.get_untracked() != epoch
        || h.active_origin.get_untracked() != origin
        || h.active_workspace_id.get_untracked() != ws_id
      {
        return;
      }
      match res {
        Ok(((merged, prefetched_doc), _)) => {
          if let Some((did, ref md)) = prefetched_doc {
            remember_cloud_markdown(&origin, did, md);
          }
          let page_cnt = merged
            .iter()
            .filter(|v| is_page_view(v) && !v.is_deleted)
            .count();
          let mut all = h.workspaces.get_untracked();
          for w in &mut all {
            if w.id == ws_id {
              w.page_count = Some(page_cnt);
            }
          }
          h.workspaces.set(all);
          let initial_hint = prefetched_doc.or_else(|| {
            preferred_doc.and_then(|did| {
              h.load_doc_markdown_for_workspace(&origin, ws_id, did)
                .or_else(|| {
                  (!h.is_workspace_e2ee(ws_id))
                    .then(|| cached_cloud_markdown(&origin, did))
                    .flatten()
                })
                .map(|md| (did, md))
            })
          });
          h.apply_workspace_views_with_options(
            origin,
            ws_id,
            ws_name.clone(),
            merged,
            initial_hint,
            preferred_doc,
            true,
            false,
          );
          if let Some(fid) = preferred_folder {
            h.tree.borrow_mut().reveal(fid);
            h.tree.borrow_mut().set_expanded(fid, true);
            (h.sync_tree_snapshots)();
          }
          h.cloud_status.set(format!("已同步云端工作区：{ws_name}"));
        }
        Err(err) => {
          h.doc_loading.set(false);
          if is_session_expired_error(&err) {
            h.mark_cloud_session_expired(&srv_url, false);
          } else {
            let msg = format!("同步云端工作区「{ws_name}」失败：{err}");
            h.cloud_status.set(msg.clone());
            // Preserve an already-readable cached/synced document on transient
            // network/DNS failures instead of covering it with a full-pane error
            // overlay; only block the pane when no readable body exists yet.
            let has_readable_doc = h.active_doc.get_untracked().is_some_and(|did| {
              h.docs_store.borrow().contains_key(&did)
                || h.vault.load_markdown(&origin, did).is_some()
                || h.doc_sync.is_ready_for(&origin, ws_id, did)
            });
            if !has_readable_doc {
              h.doc_load_error.set(Some(msg));
            }
            h.bridge.set_status_flash("同步云端工作区失败");
          }
        }
      }
    });
  }

  /// Switch to `entry` and immediately open `doc_id` (even when `doc_id` is not
  /// yet cached in the local SQLite vault).
  pub(crate) fn switch_workspace_and_open_doc(&self, entry: WorkspaceEntry, doc_id: Uuid) {
    let ws_views = self.load_workspace_views(&entry.origin, entry.id);
    let initial_hint = self
      .load_doc_markdown_for_workspace(&entry.origin, entry.id, doc_id)
      .or_else(|| {
        (!self.is_workspace_e2ee(entry.id))
          .then(|| cached_cloud_markdown(&entry.origin, doc_id))
          .flatten()
      })
      .map(|md| (doc_id, md));
    if is_cloud_origin(&entry.origin) {
      if ws_views.is_empty() {
        self.begin_cloud_workspace_switch(entry.origin.clone(), entry.id, entry.name.clone());
      } else {
        self.apply_workspace_views_with_options(
          entry.origin.clone(),
          entry.id,
          entry.name.clone(),
          ws_views,
          initial_hint,
          Some(doc_id),
          false,
          false,
        );
      }
      self.refresh_workspace(entry.origin, entry.id, entry.name, Some(doc_id));
      return;
    }
    self.apply_workspace_views_with_options(
      entry.origin,
      entry.id,
      entry.name,
      ws_views,
      initial_hint,
      Some(doc_id),
      false,
      false,
    );
  }

  /// Switch to `entry` and reveal `folder_view_id` in the sidebar once its
  /// workspace tree is mounted.
  pub(crate) fn switch_workspace_and_reveal_folder(
    &self,
    entry: WorkspaceEntry,
    folder_view_id: Uuid,
  ) {
    let ws_views = self.load_workspace_views(&entry.origin, entry.id);
    if is_cloud_origin(&entry.origin) {
      if ws_views.is_empty() {
        self.begin_cloud_workspace_switch(entry.origin.clone(), entry.id, entry.name.clone());
      } else {
        self.apply_workspace_views(
          entry.origin.clone(),
          entry.id,
          entry.name.clone(),
          ws_views,
          None,
          false,
        );
        self.tree.borrow_mut().reveal(folder_view_id);
        self.tree.borrow_mut().set_expanded(folder_view_id, true);
        (self.sync_tree_snapshots)();
      }
      self.refresh_workspace_with_target(
        entry.origin,
        entry.id,
        entry.name,
        None,
        Some(folder_view_id),
      );
      return;
    }
    self.apply_workspace_views(entry.origin, entry.id, entry.name, ws_views, None, false);
    self.tree.borrow_mut().reveal(folder_view_id);
    self.tree.borrow_mut().set_expanded(folder_view_id, true);
    (self.sync_tree_snapshots)();
  }

  /// Run full-text search across every signed-in cloud workspace (`GET /api/search`),
  /// guarded by `active_auth_epoch` + `active_origin` ownership checks across await.
  pub(crate) fn search_cloud_all_workspaces(
    &self,
    query: String,
    prefer_workspace: Option<Uuid>,
    on_done: Rc<dyn Fn(Result<Vec<mica_client::CloudSearchResult>, String>)>,
  ) {
    let origin = self.active_origin.get_untracked();
    if !is_cloud_origin(&origin) || !self.is_cloud_signed_in.get_untracked() {
      on_done(Ok(Vec::new()));
      return;
    }
    let srv_url = self.server_url.get_untracked();
    let mut conn = self.cloud_connector.borrow().clone();
    let auth_epoch = self.active_auth_epoch.get_untracked();
    let h = self.clone();
    self.spawn_on_app(async move {
      let res = with_auto_refresh(&mut conn, move |c| {
        let q = query.clone();
        async move { c.search_all_workspaces(&q, true, prefer_workspace).await }
      })
      .await;
      // Async ownership guard: discard results if account/origin changed mid-flight.
      if h.active_auth_epoch.get_untracked() != auth_epoch
        || h.active_origin.get_untracked() != origin
      {
        return;
      }
      match res {
        Ok((results, _)) => on_done(Ok(results)),
        Err(err) => {
          if is_session_expired_error(&err) {
            h.mark_cloud_session_expired(&srv_url, false);
          }
          on_done(Err(err));
        }
      }
    });
  }

  /// Apply a full cloud bootstrap payload (workspaces + first workspace tree +
  /// opening document) after login, world switch, or startup restore.
  pub(crate) fn apply_bootstrap(
    &self,
    raw_server_url: String,
    email: String,
    mut conn: CloudConnector,
    payload: CloudBootstrapPayload,
    is_startup: bool,
  ) {
    let server_url = mica_client::normalize_server_url(&raw_server_url)
      .unwrap_or_else(|_| canonicalize_cloud_url(&raw_server_url));
    clear_refresh_gate_for_server(&server_url);
    self.doc_load_error.set(None);
    let Ok(cache_origin) = mica_client::cloud_cache_origin(&server_url, &payload.account_id) else {
      self
        .cloud_status
        .set("云端账户标识无效，无法建立隔离缓存".to_string());
      self
        .world_error
        .set("云端账户标识无效，请重新登录".to_string());
      return;
    };

    conn.adopt_latest_rotation();
    let access_tok = conn.access_token().unwrap_or_default().to_string();
    let refresh_tok = conn.refresh_token().unwrap_or_default().to_string();
    self
      .active_auth_epoch
      .set(Some(self.auth_gen.get_untracked()));
    *self.cloud_connector.borrow_mut() = conn;

    // Web (`!self.allow_local`) relies strictly on server `HttpOnly` cookies
    // and never stores tokens in `window.localStorage`.
    if self.allow_local {
      let _ = self.vault.save_server_credential_full(
        &server_url,
        &email,
        &payload.account_id,
        &access_tok,
        &refresh_tok,
      );
    }
    let _ = self.vault.set_active_origin(&server_url);

    let mut servers = self.known_servers_sig.get_untracked();
    if !servers.iter().any(|s| s == &server_url) {
      servers.push(server_url.clone());
      let _ = self.vault.set_known_servers(&servers);
      self.known_servers_sig.set(servers);
    }

    let mut creds = self.signed_in_origins_sig.get_untracked();
    creds.retain(|(o, _)| o != &server_url);
    creds.push((server_url.clone(), email.clone()));
    self.signed_in_origins_sig.set(creds);

    self.server_url.set(server_url.clone());
    self.selected_cloud_origin.set(server_url.clone());
    self.world_active_origin.set(server_url.clone());
    self.account_id.set(payload.account_id);
    self.account_email.set(email.clone());
    let resolved_name = payload
      .display_name
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(str::to_string)
      .unwrap_or_else(|| crate::sidebar::format_footer_account_label(&email));
    self.account_name.set(resolved_name);
    self.avatar_cache_bust_rev.set(0);
    self.account_avatar_version.set(payload.avatar_version);
    self.is_cloud_signed_in.set(true);
    self.world_can_close.set(true);
    self.world_switcher_open.set(false);

    let ws_pairs: Vec<(Uuid, String)> = payload
      .workspaces
      .iter()
      .map(|w| (w.id, w.name.clone()))
      .collect();
    let _ = self
      .vault
      .replace_origin_workspaces(&cache_origin, &ws_pairs);

    let mut ws_entries: Vec<WorkspaceEntry> = Vec::with_capacity(payload.workspaces.len());
    let mut locked_e2ee_ws: Vec<(Uuid, String)> = Vec::new();
    for w in &payload.workspaces {
      let mut display_name = w.name.clone();
      if w.is_encrypted() {
        let epoch = w.e2ee_key_epoch.unwrap_or(1);
        let allow_web = w.e2ee_allow_web_unlock.unwrap_or(true);
        let enc_name = w.encrypted_name.clone().unwrap_or_default();
        self
          .e2ee_state
          .register_encrypted_workspace(crate::e2ee_views::E2eeWorkspaceUiMeta {
            workspace_id: w.id,
            key_epoch: epoch,
            allow_web_unlock: allow_web,
            encrypted_name_b64: enc_name.clone(),
            key_info: None,
          });
        if !enc_name.is_empty()
          && let Ok(dec) =
            self
              .e2ee_state
              .key_manager
              .decrypt_workspace_name(&cache_origin, w.id, &enc_name)
        {
          display_name = dec;
        } else if !self.e2ee_state.key_manager.is_unlocked(&cache_origin, w.id) {
          locked_e2ee_ws.push((w.id, enc_name));
        }
      }
      ws_entries.push(WorkspaceEntry {
        id: w.id,
        name: display_name,
        origin: cache_origin.clone(),
        page_count: Some(w.page_count.max(0) as usize),
        can_write_documents: mica_api_types::role_can_write_documents(&w.role),
      });
    }
    cache_workspace_writers(&self.vault, &cache_origin, &ws_entries);
    let ws_count = ws_entries.len();
    self.workspaces.set(ws_entries.clone());
    self.ensure_e2ee_identity_and_auto_unlock(
      cache_origin.clone(),
      self.account_id.get_untracked(),
      locked_e2ee_ws,
    );

    if let Some(ws_id) = payload.active_workspace_id {
      let ws_name = ws_entries
        .iter()
        .find(|w| w.id == ws_id)
        .map(|w| w.name.clone())
        .unwrap_or_else(|| "云端工作区".to_string());
      self.apply_workspace_views_with_mode(
        cache_origin,
        ws_id,
        ws_name,
        payload.views,
        payload.initial_doc,
        true,
        is_startup,
      );
      self.cloud_status.set(format!(
        "已连接云端：{}（{} 个工作区）",
        world_switcher::server_label(&server_url),
        ws_count
      ));
    } else {
      self.apply_workspace_views(
        cache_origin,
        Uuid::nil(),
        "暂无云端工作区".to_string(),
        Vec::new(),
        None,
        false,
      );
      self.cloud_status.set(format!(
        "已登录云端：{}（暂无工作区，可在左上角新建）",
        world_switcher::server_label(&server_url)
      ));
    }
  }

  /// Authenticate against `raw_url` and immediately load cloud workspaces, views,
  /// and the opening document.
  pub(crate) fn login(&self, raw_url: String, email: String, password: String) {
    let url = canonicalize_cloud_url(&raw_url);
    let auth_epoch = self.auth_gen.get_untracked().wrapping_add(1);
    let load_epoch = self.cloud_load_gen.get_untracked().wrapping_add(1);
    self.auth_gen.set(auth_epoch);
    self.cloud_load_gen.set(load_epoch);
    self.world_busy.set(true);
    self.world_error.set(String::new());
    self.world_info.set(String::new());
    self
      .cloud_status
      .set("正在登录并加载云端工作区…".to_string());

    let h = self.clone();
    let url_req = url.clone();
    let email_req = email.clone();
    self.spawn_on_app(async move {
      let outcome = async {
        let mut conn = CloudConnector::new(CloudConfig {
          server_url: url_req,
          access_token: None,
          email: Some(email_req.clone()),
        });
        let logged_email = conn.login(&email_req, &password).await?;
        let boot =
          fetch_cloud_bootstrap_with_prefs(&mut conn, None, Some((&h.vault, &url, false))).await?;
        Ok::<_, String>((conn, logged_email, boot))
      }
      .await;
      if h.auth_gen.get_untracked() != auth_epoch {
        return;
      }
      match outcome {
        Ok((conn, logged_email, boot)) => h.apply_bootstrap(url, logged_email, conn, boot, false),
        Err(err) => {
          h.cloud_status.set(format!("登录失败：{err}"));
          h.world_error.set(err);
        }
      }
      h.world_busy.set(false);
    });
  }

  /// Enter a previously signed-in cloud origin (used by World Switcher click AND
  /// startup auto-restore). Clears stale/expired credentials cleanly on 401.
  pub(crate) fn enter_origin(&self, raw_origin: String, interactive: bool) {
    let origin = mica_client::normalize_server_url(&raw_origin)
      .unwrap_or_else(|_| canonicalize_cloud_url(&raw_origin));
    let Some((email, saved_account_id, token, refresh)) =
      self.vault.saved_server_credential_record(&origin)
    else {
      if interactive || !self.allow_local {
        if interactive {
          self
            .world_error
            .set("未找到该服务器的登录凭证，请重新登录".to_string());
        }
        if !self.allow_local {
          self.world_can_close.set(false);
        }
        self.world_switcher_open.set(true);
      }
      return;
    };
    if token.trim().is_empty() && refresh.trim().is_empty() {
      let _ = self.vault.clear_server_credential(&origin);
      let mut creds = self.signed_in_origins_sig.get_untracked();
      creds.retain(|(o, _)| o != &origin);
      self.signed_in_origins_sig.set(creds);
      if interactive || !self.allow_local {
        self
          .world_error
          .set("登录凭证已失效，请重新输入密码登录".to_string());
        if !self.allow_local {
          self.world_can_close.set(false);
        }
        self.world_switcher_open.set(true);
      }
      return;
    }

    let auth_epoch = self.auth_gen.get_untracked().wrapping_add(1);
    let load_epoch = self.cloud_load_gen.get_untracked().wrapping_add(1);
    self.auth_gen.set(auth_epoch);
    self.cloud_load_gen.set(load_epoch);
    if interactive {
      self.world_busy.set(true);
      self.world_error.set(String::new());
    }
    self.cloud_status.set(format!(
      "正在连接云端：{}…",
      world_switcher::server_label(&origin)
    ));

    // Only pre-hydrate cached workspaces when an authoritative `#111`
    // account-scoped cache key (`[normalized_server_url, account_id]`) is
    // available; pre-#111 bare-URL rows are never claimed or read.
    let scoped_cache = (!saved_account_id.trim().is_empty())
      .then(|| mica_client::cloud_cache_origin(&origin, &saved_account_id).ok())
      .flatten();
    let cached_ws = scoped_cache
      .as_deref()
      .map(|key| self.vault.list_workspaces(key))
      .unwrap_or_default();
    let remembered_ws = scoped_cache
      .as_deref()
      .and_then(|key| crate::startup_prefs::load_last_workspace(&self.vault, key))
      .filter(|id| cached_ws.iter().any(|(wid, _)| wid == id));
    let preferred_ws = remembered_ws.or_else(|| cached_ws.first().map(|(id, _)| *id));
    let uid_req = (!saved_account_id.trim().is_empty()).then(|| saved_account_id.clone());
    let mut conn = CloudConnector::new(CloudConfig {
      server_url: origin.clone(),
      access_token: (!token.trim().is_empty()).then_some(token),
      email: Some(email.clone()),
    })
    .with_user_id(uid_req)
    .with_refresh_token((!refresh.trim().is_empty()).then_some(refresh));
    if let Some(ref cache_key) = scoped_cache
      && !cached_ws.is_empty()
      && !interactive
    {
      // Opening cached views starts document and workspace sockets immediately.
      // All consumers must share the same restored login before that first open.
      self.active_auth_epoch.set(Some(auth_epoch));
      *self.cloud_connector.borrow_mut() = conn.clone();
      self.server_url.set(origin.clone());
      self.selected_cloud_origin.set(origin.clone());
      self.world_active_origin.set(origin.clone());
      self.account_id.set(saved_account_id.clone());
      self.account_email.set(email.clone());
      self
        .account_name
        .set(crate::sidebar::format_footer_account_label(&email));
      self.is_cloud_signed_in.set(true);
      let writers: std::collections::BTreeSet<Uuid> = self
        .vault
        .get_pref(&format!("workspace-writers:{cache_key}"))
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
      let entries: Vec<WorkspaceEntry> = cached_ws
        .iter()
        .map(|(id, name)| WorkspaceEntry {
          id: *id,
          name: name.clone(),
          origin: cache_key.clone(),
          page_count: None,
          can_write_documents: writers.contains(id),
        })
        .collect();
      self.workspaces.set(entries);
      if let Some((target_id, target_name)) = preferred_ws
        .and_then(|pid| cached_ws.iter().find(|(id, _)| *id == pid))
        .or_else(|| cached_ws.first())
      {
        let cached_views = self.load_workspace_views(cache_key, *target_id);
        self.apply_workspace_views_with_mode(
          cache_key.clone(),
          *target_id,
          target_name.clone(),
          cached_views,
          None,
          false,
          true,
        );
      }
    }

    let h = self.clone();
    self.spawn_on_app(async move {
      let outcome = async {
        if conn.access_token().is_none() {
          let _ = refresh_session_single_flight(&mut conn).await?;
        }
        let boot = fetch_cloud_bootstrap_with_prefs(
          &mut conn,
          preferred_ws,
          Some((&h.vault, &origin, !interactive)),
        )
        .await?;
        Ok::<_, String>((conn, boot))
      }
      .await;
      if h.auth_gen.get_untracked() != auth_epoch {
        return;
      }
      match outcome {
        Ok((conn, boot)) => h.apply_bootstrap(origin, email, conn, boot, !interactive),
        Err(err) => {
          if is_session_expired_error(&err) {
            h.mark_cloud_session_expired(&origin, interactive);
          } else {
            h.cloud_status.set(format!("连接云端失败：{err}"));
            if interactive || (!h.allow_local && !h.is_cloud_signed_in.get_untracked()) {
              h.world_error.set(err);
              if !h.allow_local {
                h.world_can_close.set(false);
                h.world_switcher_open.set(true);
              }
            }
          }
        }
      }
      h.world_busy.set(false);
    });
  }

  /// Register a new cloud account; auto-login if immediately verified, otherwise
  /// prompt the user to check their verification email.
  pub(crate) fn register(
    &self,
    raw_url: String,
    email: String,
    display_name: String,
    password: String,
  ) {
    let url = canonicalize_cloud_url(&raw_url);
    let auth_epoch = self.auth_gen.get_untracked().wrapping_add(1);
    self.auth_gen.set(auth_epoch);
    self.world_busy.set(true);
    self.world_error.set(String::new());
    self.world_info.set(String::new());

    let h = self.clone();
    let url_req = url.clone();
    let email_req = email.clone();
    let pass_req = password.clone();
    self.spawn_on_app(async move {
      let outcome = async {
        let mut conn = CloudConnector::new(CloudConfig {
          server_url: url_req,
          access_token: None,
          email: Some(email_req.clone()),
        });
        let user = conn.register(&email_req, &display_name, &pass_req).await?;
        if user.verified {
          let logged_email = conn.login(&email_req, &pass_req).await?;
          let boot = fetch_cloud_bootstrap(&mut conn, None).await?;
          Ok::<_, String>(Some((conn, logged_email, boot)))
        } else {
          Ok(None)
        }
      }
      .await;
      if h.auth_gen.get_untracked() != auth_epoch {
        return;
      }
      match outcome {
        Ok(Some((conn, logged_email, boot))) => {
          h.apply_bootstrap(url, logged_email, conn, boot, false)
        }
        Ok(None) => {
          h.world_info
            .set("注册成功，请查收验证邮件完成激活后再登录".to_string());
          h.cloud_status.set("已发送注册验证邮件".to_string());
        }
        Err(err) => h.world_error.set(err),
      }
      h.world_busy.set(false);
    });
  }

  /// Leave the cloud world: restore local SQLite workspaces on Desktop, or
  /// clear cloud session & return to the full-screen Cloud Sign-In gate on Web.
  pub(crate) fn logout_to_local(&self) {
    self.active_auth_epoch.set(None);
    clear_cloud_markdown_cache();
    self.doc_sync.close();
    self.views_watcher.stop();
    self
      .auth_gen
      .set(self.auth_gen.get_untracked().wrapping_add(1));
    self
      .cloud_load_gen
      .set(self.cloud_load_gen.get_untracked().wrapping_add(1));
    self
      .doc_fetch_gen
      .set(self.doc_fetch_gen.get_untracked().wrapping_add(1));
    self
      .doc_save_gen
      .set(self.doc_save_gen.get_untracked().wrapping_add(1));
    self.world_busy.set(false);

    if !self.allow_local {
      let logout_conn = self.cloud_connector.borrow().clone();
      let auth_epoch = self.auth_gen.get_untracked();
      let h = self.clone();
      self.world_busy.set(true);
      self.spawn_on_app(async move {
        // Await non-blocking `POST /api/auth/logout` so the server revokes the
        // refresh family and clears HttpOnly cookies BEFORE the sign-in gate
        // becomes interactive (immune to immediate reload).
        let _ = logout_conn.logout_server().await;
        if h.auth_gen.get_untracked() != auth_epoch {
          return;
        }
        let web_origin = {
          let cur = h.selected_cloud_origin.get_untracked();
          if cur.is_empty() {
            h.server_url.get_untracked()
          } else {
            cur
          }
        };
        let prev_server = h.server_url.get_untracked();
        if is_cloud_origin(&prev_server) {
          clear_refresh_gate_for_server(&prev_server);
          let _ = h.vault.clear_server_credential(&prev_server);
        }
        if is_cloud_origin(&web_origin) {
          clear_refresh_gate_for_server(&web_origin);
          let _ = h.vault.clear_server_credential(&web_origin);
        }
        let mut creds = h.signed_in_origins_sig.get_untracked();
        creds.retain(|(o, _)| o != &prev_server && o != &web_origin);
        h.signed_in_origins_sig.set(creds);
        *h.cloud_connector.borrow_mut() = CloudConnector::new(CloudConfig {
          server_url: web_origin.clone(),
          access_token: None,
          email: None,
        });
        h.is_cloud_signed_in.set(false);
        h.world_active_origin.set(web_origin.clone());
        h.account_id.set(String::new());
        h.account_email.set(String::new());
        h.account_name.set("未登录".to_string());
        h.account_avatar_version.set(None);
        h.avatar_cache_bust_rev.set(0);
        h.cloud_status.set("请登录云端账户".to_string());
        h.world_error.set(String::new());
        h.world_info.set(String::new());
        h.workspaces.set(Vec::new());
        h.apply_workspace_views(
          web_origin,
          Uuid::nil(),
          String::new(),
          Vec::new(),
          None,
          false,
        );
        h.world_busy.set(false);
        h.world_can_close.set(false);
        h.world_switcher_open.set(true);
      });
      return;
    }

    clear_refresh_gate_for_server(&self.server_url.get_untracked());
    self.doc_load_error.set(None);
    let _ = self.vault.set_active_origin(DEFAULT_ORIGIN);
    *self.cloud_connector.borrow_mut() = CloudConnector::new(CloudConfig {
      server_url: self.server_url.get_untracked(),
      access_token: None,
      email: None,
    });
    self.is_cloud_signed_in.set(false);
    self.world_can_close.set(true);
    self.world_active_origin.set(LOCAL_ORIGIN.to_string());
    self.account_id.set(String::new());
    self.account_email.set("这台设备".to_string());
    self.account_name.set("本地工作区".to_string());
    self.account_avatar_version.set(None);
    self.avatar_cache_bust_rev.set(0);
    self
      .cloud_status
      .set("已切换回本地离线 SQLite Vault".to_string());

    let local_all = self.vault.list_views(DEFAULT_ORIGIN);
    let mut saved_ws = self.vault.list_workspaces(DEFAULT_ORIGIN);
    if saved_ws.is_empty() {
      let fallback_id = local_all
        .first()
        .map(|v| v.workspace_id)
        .unwrap_or_else(Uuid::new_v4);
      saved_ws.push((fallback_id, "Mica 本地工作区".to_string()));
    }
    let entries: Vec<WorkspaceEntry> = saved_ws
      .into_iter()
      .map(|(id, name)| WorkspaceEntry {
        id,
        name,
        origin: DEFAULT_ORIGIN.to_string(),
        page_count: None,
        can_write_documents: true,
      })
      .collect();
    let first = entries[0].clone();
    self.workspaces.set(entries);
    let ws_views = self.vault.list_workspace_views(DEFAULT_ORIGIN, first.id);
    self.apply_workspace_views(
      DEFAULT_ORIGIN.to_string(),
      first.id,
      first.name,
      ws_views,
      None,
      false,
    );
  }

  /// Reload `tree` from `vault` after a local `reorder_views`, decrypting
  /// `encrypted_meta` in memory for `e2ee_v1` workspaces, preserving every
  /// currently expanded folder and ensuring `reveal_id`'s ancestors (and
  /// optionally `reveal_id` itself, for folders) are expanded.
  pub(crate) fn reload_tree_preserving_expanded_for(
    &self,
    origin: &str,
    ws_id: Uuid,
    reveal_id: Uuid,
    expand_self: bool,
  ) {
    let expanded: Vec<Uuid> = self
      .tree
      .borrow()
      .all_live_rows()
      .into_iter()
      .filter(|r| r.is_folder && r.expanded)
      .map(|r| r.view_id)
      .collect();
    let views = self.load_workspace_views(origin, ws_id);
    let mut next_tree = PageTreeModel::new(views);
    for id in expanded {
      next_tree.set_expanded(id, true);
    }
    next_tree.reveal(reveal_id);
    if expand_self {
      next_tree.set_expanded(reveal_id, true);
    }
    *self.tree.borrow_mut() = next_tree;
  }

  /// Create a cloud page via `POST /api/workspaces/{ws}/documents` so its `id`
  /// and `object_id` match the server authoritatively. When `after_view_id` is
  /// `Some`, places the newly created page immediately after that sibling via
  /// `POST /api/workspaces/{ws}/views/reorder` inside a `ViewOpGuard` so
  /// intermediate WS broadcasts cannot jump the tree order.
  #[allow(clippy::too_many_arguments)]
  pub(crate) fn create_cloud_page(
    &self,
    origin: String,
    ws_id: Uuid,
    parent: Option<Uuid>,
    after_view_id: Option<Uuid>,
    name: String,
    markdown: String,
    in_new_tab: bool,
  ) {
    let srv_url = self.server_url.get_untracked();
    let mut conn = self.cloud_connector.borrow().clone();
    let auth_epoch = self.active_auth_epoch.get_untracked();
    let h = self.clone();
    let is_blank = markdown.is_empty();
    let name_req = name.clone();
    let md_req = markdown.clone();
    let is_e2ee = self.is_workspace_e2ee(ws_id);
    let e2ee_create_meta = if is_e2ee {
      let vid = Uuid::new_v4();
      match self
        .e2ee_state
        .key_manager
        .encrypt_view_meta(&origin, ws_id, vid, &name_req, None)
      {
        Ok(meta) => Some((vid, meta)),
        Err(err) => {
          self
            .cloud_status
            .set(format!("加密工作区未解锁，无法新建页面：{err}"));
          return;
        }
      }
    } else {
      None
    };
    let guard = ViewOpGuard::enter(self.clone());
    self.spawn_on_app(async move {
      let _guard = guard;
      let res = async {
        let name_c = name_req.clone();
        let (mut view, _) = if let Some((vid, enc_meta)) = e2ee_create_meta.clone() {
          with_auto_refresh(&mut conn, move |c| {
            let meta = enc_meta.clone();
            async move { c.create_e2ee_document(ws_id, vid, parent, &meta).await }
          })
          .await?
        } else {
          with_auto_refresh(&mut conn, move |c| {
            let n = name_c.clone();
            async move { c.create_document(ws_id, &n, parent).await }
          })
          .await?
        };
        if view.workspace_id.is_nil() {
          view.workspace_id = ws_id;
        }
        if is_e2ee {
          if let Some((_, ref enc_meta)) = e2ee_create_meta
            && view.encrypted_meta.is_none()
          {
            view.encrypted_meta = Some(enc_meta.clone());
          }
          view.name = name_req.clone();
        } else if !md_req.trim().is_empty() {
          let obj_id = view.object_id;
          let md_c = md_req.clone();
          with_auto_refresh(&mut conn, move |c| {
            let m = md_c.clone();
            async move { c.save_document_markdown(ws_id, obj_id, &m).await }
          })
          .await?;
        }
        Ok::<_, String>(view)
      }
      .await;
      if h.active_auth_epoch.get_untracked() != auth_epoch
        || h.active_origin.get_untracked() != origin
        || h.active_workspace_id.get_untracked() != ws_id
      {
        return;
      }
      match res {
        Ok(view) => {
          let view_id = view.id;
          let doc_id = view.object_id;
          let title = view.name.clone();
          h.save_single_view(&origin, ws_id, &view);
          {
            let mut t = h.tree.borrow_mut();
            t.upsert_view(view);
            t.reveal(view_id);
          }
          let reorder_ids = after_view_id.and_then(|anchor_id| {
            let rows = h.tree.borrow().all_live_rows();
            crate::tree_dnd::ordered_siblings_placing_after(&rows, parent, anchor_id, view_id)
          });
          if let Some(ref ordered) = reorder_ids
            && h.vault.reorder_views(&origin, parent, ordered).is_ok()
          {
            h.reload_tree_preserving_expanded_for(&origin, ws_id, view_id, false);
          }
          h.root_focused.set(false);
          h.focused_nav_id.set(Some(view_id));
          h.docs_store.borrow_mut().insert(doc_id, markdown);
          (h.sync_tree_snapshots)();
          (h.open_doc_internal)(doc_id, title, true, in_new_tab);
          if is_blank {
            h.focus_title_rev
              .set(h.focus_title_rev.get_untracked().wrapping_add(1));
          }

          if let Some(ordered) = reorder_ids {
            let ord_req = ordered.clone();
            let reorder_res = with_auto_refresh(&mut conn, move |c| {
              let ids = ord_req.clone();
              async move { c.reorder_views(ws_id, parent, &ids).await }
            })
            .await;
            if h.active_auth_epoch.get_untracked() != auth_epoch
              || h.active_origin.get_untracked() != origin
            {
              return;
            }
            match reorder_res {
              Ok(_) => {}
              Err(err) => {
                if is_session_expired_error(&err) {
                  h.mark_cloud_session_expired(&srv_url, false);
                } else {
                  let msg = format!("云端新建页面定位排序失败：{err}");
                  h.cloud_status.set(msg.clone());
                  h.bridge.set_status_flash(msg);
                  h.pending_view_ops
                    .borrow_mut()
                    .mark_deferred_refresh(srv_url, origin, ws_id);
                }
              }
            }
          }
        }
        Err(err) => {
          if is_session_expired_error(&err) {
            h.mark_cloud_session_expired(&srv_url, false);
          } else {
            h.cloud_status.set(format!("云端新建页面失败：{err}"));
          }
        }
      }
    });
  }

  /// Create a cloud folder via `POST /api/workspaces/{ws}/folders`, optionally
  /// placing it directly after `after_view_id` via `POST /views/reorder`.
  pub(crate) fn create_cloud_folder(
    &self,
    origin: String,
    ws_id: Uuid,
    parent: Option<Uuid>,
    after_view_id: Option<Uuid>,
    name: String,
  ) {
    let srv_url = self.server_url.get_untracked();
    let mut conn = self.cloud_connector.borrow().clone();
    let auth_epoch = self.active_auth_epoch.get_untracked();
    let h = self.clone();
    let is_e2ee = self.is_workspace_e2ee(ws_id);
    let e2ee_create_meta = if is_e2ee {
      let vid = Uuid::new_v4();
      match self
        .e2ee_state
        .key_manager
        .encrypt_view_meta(&origin, ws_id, vid, &name, None)
      {
        Ok(meta) => Some((vid, meta)),
        Err(err) => {
          self
            .cloud_status
            .set(format!("加密工作区未解锁，无法新建文件夹：{err}"));
          return;
        }
      }
    } else {
      None
    };
    let guard = ViewOpGuard::enter(self.clone());
    self.spawn_on_app(async move {
      let _guard = guard;
      let res = async {
        let name_c = name.clone();
        let (mut view, _) = if let Some((vid, enc_meta)) = e2ee_create_meta.clone() {
          with_auto_refresh(&mut conn, move |c| {
            let meta = enc_meta.clone();
            async move { c.create_e2ee_folder(ws_id, vid, parent, &meta).await }
          })
          .await?
        } else {
          with_auto_refresh(&mut conn, move |c| {
            let n = name_c.clone();
            async move { c.create_folder(ws_id, &n, parent).await }
          })
          .await?
        };
        if view.workspace_id.is_nil() {
          view.workspace_id = ws_id;
        }
        if is_e2ee {
          if let Some((_, ref enc_meta)) = e2ee_create_meta
            && view.encrypted_meta.is_none()
          {
            view.encrypted_meta = Some(enc_meta.clone());
          }
          view.name = name.clone();
        }
        Ok::<_, String>(view)
      }
      .await;
      if h.active_auth_epoch.get_untracked() != auth_epoch
        || h.active_origin.get_untracked() != origin
        || h.active_workspace_id.get_untracked() != ws_id
      {
        return;
      }
      match res {
        Ok(view) => {
          let fid = view.id;
          h.save_single_view(&origin, ws_id, &view);
          {
            let mut t = h.tree.borrow_mut();
            t.upsert_view(view);
            t.set_expanded(fid, true);
            t.reveal(fid);
          }
          let reorder_ids = after_view_id.and_then(|anchor_id| {
            let rows = h.tree.borrow().all_live_rows();
            crate::tree_dnd::ordered_siblings_placing_after(&rows, parent, anchor_id, fid)
          });
          if let Some(ref ordered) = reorder_ids
            && h.vault.reorder_views(&origin, parent, ordered).is_ok()
          {
            h.reload_tree_preserving_expanded_for(&origin, ws_id, fid, true);
          }
          h.root_focused.set(false);
          h.focused_nav_id.set(Some(fid));
          (h.sync_tree_snapshots)();
          h.sidebar_inline_rename.set(Some(fid));

          if let Some(ordered) = reorder_ids {
            let ord_req = ordered.clone();
            let reorder_res = with_auto_refresh(&mut conn, move |c| {
              let ids = ord_req.clone();
              async move { c.reorder_views(ws_id, parent, &ids).await }
            })
            .await;
            if h.active_auth_epoch.get_untracked() != auth_epoch
              || h.active_origin.get_untracked() != origin
            {
              return;
            }
            match reorder_res {
              Ok(_) => {}
              Err(err) => {
                if is_session_expired_error(&err) {
                  h.mark_cloud_session_expired(&srv_url, false);
                } else {
                  let msg = format!("云端新建文件夹定位排序失败：{err}");
                  h.cloud_status.set(msg.clone());
                  h.bridge.set_status_flash(msg);
                  h.pending_view_ops
                    .borrow_mut()
                    .mark_deferred_refresh(srv_url, origin, ws_id);
                }
              }
            }
          }
        }
        Err(err) => {
          if is_session_expired_error(&err) {
            h.mark_cloud_session_expired(&srv_url, false);
          } else {
            h.cloud_status.set(format!("云端新建文件夹失败：{err}"));
          }
        }
      }
    });
  }

  /// Duplicate a cloud view (page or folder subtree) via
  /// `POST /api/workspaces/{ws}/views/{view}/clone` and refresh the live tree
  /// from the server so the newly created copy is persisted and revealed.
  pub(crate) fn clone_cloud_view(
    &self,
    origin: String,
    ws_id: Uuid,
    view_id: Uuid,
    desired_name: String,
  ) {
    if !is_cloud_origin(&origin) || !self.is_cloud_signed_in.get_untracked() || ws_id.is_nil() {
      return;
    }
    let srv_url = self.server_url.get_untracked();
    let mut conn = self.cloud_connector.borrow().clone();
    let auth_epoch = self.active_auth_epoch.get_untracked();
    let h = self.clone();
    let guard = ViewOpGuard::enter(self.clone());
    self.spawn_on_app(async move {
      let _guard = guard;
      let res = async {
        let name_c = desired_name.clone();
        let (report, _) = with_auto_refresh(&mut conn, move |c| {
          let n = name_c.clone();
          async move { c.clone_view(ws_id, view_id, None, Some(&n)).await }
        })
        .await?;
        let (live_views, _) =
          with_auto_refresh(&mut conn, move |c| async move { c.list_views(ws_id).await }).await?;
        let trashed_views =
          with_auto_refresh(&mut conn, move |c| async move { c.list_trash(ws_id).await })
            .await
            .map(|(v, _)| v)
            .unwrap_or_default();
        Ok::<_, String>((report, live_views, trashed_views))
      }
      .await;
      if h.active_auth_epoch.get_untracked() != auth_epoch
        || h.active_origin.get_untracked() != origin
        || h.active_workspace_id.get_untracked() != ws_id
      {
        return;
      }
      match res {
        Ok((report, live_views, trashed_views)) => {
          let mut merged = live_views;
          for mut t in trashed_views {
            t.is_deleted = true;
            if !merged.iter().any(|v| v.id == t.id) {
              merged.push(t);
            }
          }
          for v in &mut merged {
            if v.workspace_id.is_nil() {
              v.workspace_id = ws_id;
            }
          }
          h.save_workspace_views(&origin, ws_id, &merged);
          let merged = h.hydrate_views_for_workspace(&origin, ws_id, merged);
          let page_cnt = merged
            .iter()
            .filter(|v| is_page_view(v) && !v.is_deleted)
            .count();
          let mut all = h.workspaces.get_untracked();
          for w in &mut all {
            if w.id == ws_id {
              w.page_count = Some(page_cnt);
            }
          }
          h.workspaces.set(all);
          if let Some(new_id) = report.new_root_view_id {
            h.reload_tree_preserving_expanded_for(&origin, ws_id, new_id, false);
            h.root_focused.set(false);
            h.focused_nav_id.set(Some(new_id));
          } else {
            h.tree.borrow_mut().replace_views(merged);
          }
          (h.sync_tree_snapshots)();
          if !report.new_name.is_empty() {
            h.bridge
              .set_status_flash(format!("已创建副本：{}", report.new_name));
          }
        }
        Err(err) => {
          if is_session_expired_error(&err) {
            h.mark_cloud_session_expired(&srv_url, false);
          } else {
            let msg = format!("云端创建副本失败：{err}");
            h.cloud_status.set(msg.clone());
            h.bridge.set_status_flash(msg);
          }
        }
      }
    });
  }

  /// Create a cloud workspace via `POST /api/workspaces` and switch into it.
  pub(crate) fn create_cloud_workspace(&self, origin: String, name: String) {
    let mut conn = self.cloud_connector.borrow().clone();
    let h = self.clone();
    self.spawn_on_app(async move {
      let res = with_auto_refresh(&mut conn, move |c| {
        let n = name.clone();
        async move { c.create_workspace(&n).await }
      })
      .await;
      if h.active_origin.get_untracked() != origin {
        return;
      }
      match res {
        Ok((ws, _)) => {
          let _ = h.vault.save_workspace_name(&origin, ws.id, &ws.name);
          let entry = WorkspaceEntry {
            id: ws.id,
            name: ws.name.clone(),
            origin: origin.clone(),
            page_count: Some(0),
            can_write_documents: mica_api_types::role_can_write_documents(&ws.role),
          };
          let mut all = h.workspaces.get_untracked();
          all.push(entry);
          cache_workspace_writers(&h.vault, &origin, &all);
          h.workspaces.set(all);
          h.apply_workspace_views(
            origin.clone(),
            ws.id,
            ws.name.clone(),
            Vec::new(),
            None,
            false,
          );
          h.refresh_workspace(origin, ws.id, ws.name, None);
        }
        Err(err) => h.cloud_status.set(format!("云端新建工作区失败：{err}")),
      }
    });
  }

  /// Import a batch of parsed pages (and any nested folder paths) directly into
  /// the active cloud workspace via the server API, reporting live progress and
  /// honoring cooperative cancellation.
  pub(crate) fn import_cloud_pages(
    &self,
    origin: String,
    ws_id: Uuid,
    base_parent: Option<Uuid>,
    specs: Vec<crate::transfer::ImportedPageSpec>,
    progress: Option<(crate::import_progress::ImportProgressState, u64, String)>,
  ) {
    if specs.is_empty()
      || !is_cloud_origin(&origin)
      || !self.is_cloud_signed_in.get_untracked()
      || ws_id.is_nil()
    {
      if let Some((prog, gen_id, label)) = progress {
        prog.finish(gen_id, label, 0, 0, false, Some(self.app_owner));
      }
      return;
    }
    let total = specs.len();
    if let Some((ref prog, gen_id, ref label)) = progress {
      prog.start_importing(gen_id, label.clone(), total);
    }
    self
      .cloud_status
      .set(format!("正在导入 {total} 篇页面到云端…"));
    let mut conn = self.cloud_connector.borrow().clone();
    let h = self.clone();
    self.spawn_on_app(async move {
      let is_e2ee = h.is_workspace_e2ee(ws_id);
      if is_e2ee && h.e2ee_state.is_workspace_locked(&origin, ws_id) {
        let msg = "加密工作区已锁定，请先解锁后再导入页面".to_string();
        h.cloud_status.set(msg.clone());
        h.bridge.set_status_flash(msg.clone());
        if let Some((prog, gen_id, label)) = progress {
          prog.fail(gen_id, label, msg);
        }
        return;
      }

      let mut folder_cache: HashMap<(Option<Uuid>, String), Uuid> = HashMap::new();
      let mut created_views: Vec<View> = Vec::new();
      let mut created_docs: Vec<(Uuid, String, String)> = Vec::new();
      // Content SHA-256 deduplication cache within one batch import:
      // plaintext -> permanent blob URL; E2EE -> `(file_id, E2eeFileBlockMeta)`.
      let mut uploaded_plain_by_sha: HashMap<String, String> = HashMap::new();
      let mut uploaded_e2ee_by_sha: HashMap<
        String,
        (Uuid, mica_api_types::e2ee::E2eeFileBlockMeta),
      > = HashMap::new();
      let mut failed_count = 0usize;
      let mut last_err: Option<String> = None;
      let mut cancelled = false;
      let mut processed = 0usize;

      for spec in specs {
        if let Some((ref prog, gen_id, _)) = progress
          && prog.is_cancelled(gen_id)
        {
          cancelled = true;
          break;
        }
        if h.active_origin.get_untracked() != origin
          || h.active_workspace_id.get_untracked() != ws_id
        {
          cancelled = true;
          break;
        }
        let spec_title = spec.title.clone();
        if let Some((ref prog, gen_id, ref label)) = progress {
          prog.advance(gen_id, label, processed, total, &spec_title, failed_count);
        }

        let mut parent = base_parent;
        let mut folder_ok = true;
        for seg in spec.folder_path {
          let seg_trim = seg.trim().to_string();
          if seg_trim.is_empty() {
            continue;
          }
          let key = (parent, seg_trim.clone());
          let fid = if let Some(&existing) = folder_cache.get(&key) {
            existing
          } else if is_e2ee {
            let new_fid = Uuid::new_v4();
            match h
              .e2ee_state
              .key_manager
              .encrypt_view_meta(&origin, ws_id, new_fid, &seg_trim, None)
            {
              Ok(enc_b64) => {
                let enc_c = enc_b64.clone();
                match with_auto_refresh(&mut conn, move |c| {
                  let e = enc_c.clone();
                  async move { c.create_e2ee_folder(ws_id, new_fid, parent, &e).await }
                })
                .await
                {
                  Ok((mut fview, _)) => {
                    if fview.workspace_id.is_nil() {
                      fview.workspace_id = ws_id;
                    }
                    fview.name = seg_trim.clone();
                    let fid = fview.id;
                    created_views.push(fview);
                    folder_cache.insert(key, fid);
                    fid
                  }
                  Err(err) => {
                    failed_count += 1;
                    last_err = Some(err);
                    folder_ok = false;
                    break;
                  }
                }
              }
              Err(err) => {
                failed_count += 1;
                last_err = Some(err.to_string());
                folder_ok = false;
                break;
              }
            }
          } else {
            let seg_c = seg_trim.clone();
            match with_auto_refresh(&mut conn, move |c| {
              let s = seg_c.clone();
              async move { c.create_folder(ws_id, &s, parent).await }
            })
            .await
            {
              Ok((mut fview, _)) => {
                if fview.workspace_id.is_nil() {
                  fview.workspace_id = ws_id;
                }
                let fid = fview.id;
                created_views.push(fview);
                folder_cache.insert(key, fid);
                fid
              }
              Err(err) => {
                failed_count += 1;
                last_err = Some(err);
                folder_ok = false;
                break;
              }
            }
          };
          parent = Some(fid);
        }

        if folder_ok {
          // 1. Auto-upload any local image attachments referenced by this page
          //    (plaintext blob URLs or E2EE `MCEF` ciphertext blobs).
          let mut plain_replacements: HashMap<String, String> = HashMap::new();
          let mut e2ee_asset_map: HashMap<String, (Uuid, mica_api_types::e2ee::E2eeFileBlockMeta)> =
            HashMap::new();
          for asset in &spec.assets {
            let sha = mica_client::net::sha256_hex(&asset.bytes);
            if is_e2ee {
              if let Some(hit) = uploaded_e2ee_by_sha.get(&sha) {
                e2ee_asset_map.insert(asset.raw_ref.clone(), hit.clone());
                continue;
              }
              let fid = Uuid::new_v4();
              if let Ok((mcef, meta)) = mica_client::E2eeKeyManager::encrypt_file_for_upload(
                ws_id,
                fid,
                &asset.bytes,
                &asset.file_name,
                &asset.mime_type,
              ) {
                let mcef_c = mcef.clone();
                let chunk_sz = meta.chunk_size;
                if with_auto_refresh(&mut conn, move |c| {
                  let b = mcef_c.clone();
                  async move { c.upload_encrypted_blob(ws_id, fid, &b, chunk_sz).await }
                })
                .await
                .is_ok()
                {
                  crate::image_blocks::cas_put_blob_as(&fid.to_string(), &mcef);
                  uploaded_e2ee_by_sha.insert(sha, (fid, meta.clone()));
                  e2ee_asset_map.insert(asset.raw_ref.clone(), (fid, meta));
                }
              }
            } else {
              if let Some(url) = uploaded_plain_by_sha.get(&sha) {
                plain_replacements.insert(asset.raw_ref.clone(), url.clone());
                continue;
              }
              let fname = asset.file_name.clone();
              let mime = asset.mime_type.clone();
              let bytes_c = asset.bytes.clone();
              if let Ok((up, _)) = with_auto_refresh(&mut conn, move |c| {
                let f = fname.clone();
                let m = mime.clone();
                let b = bytes_c.clone();
                async move { c.upload_image(ws_id, &f, &m, &b).await }
              })
              .await
              {
                let blob_url = mica_client::net::build_file_blob_url(
                  &origin,
                  ws_id,
                  &up.file_id,
                  Some(&asset.file_name),
                );
                uploaded_plain_by_sha.insert(sha, blob_url.clone());
                plain_replacements.insert(asset.raw_ref.clone(), blob_url);
              }
            }
          }

          let final_md = if is_e2ee {
            spec.markdown.clone()
          } else {
            crate::transfer::rewrite_markdown_image_refs(&spec.markdown, &plain_replacements)
          };

          if is_e2ee {
            let new_vid = Uuid::new_v4();
            match h.e2ee_state.key_manager.encrypt_view_meta(
              &origin,
              ws_id,
              new_vid,
              &spec.title,
              None,
            ) {
              Ok(enc_b64) => {
                let enc_c = enc_b64.clone();
                match with_auto_refresh(&mut conn, move |c| {
                  let e = enc_c.clone();
                  async move { c.create_e2ee_document(ws_id, new_vid, parent, &e).await }
                })
                .await
                {
                  Ok((mut pview, _)) => {
                    if pview.workspace_id.is_nil() {
                      pview.workspace_id = ws_id;
                    }
                    pview.name = spec.title.clone();
                    let obj_id = pview.object_id;
                    let doc = crate::transfer::build_e2ee_imported_doc(&final_md, &e2ee_asset_map);
                    let state_bytes = doc.encode_state();
                    let client_op_id = Uuid::new_v4();
                    let mut write_ok = true;
                    if !final_md.trim().is_empty() || !e2ee_asset_map.is_empty() {
                      match h.e2ee_state.key_manager.encrypt_doc_update_b64(
                        &origin,
                        ws_id,
                        obj_id,
                        client_op_id,
                        &state_bytes,
                      ) {
                        Ok((key_epoch, ct_b64)) => {
                          let req = mica_api_types::e2ee::E2eePushUpdateRequest {
                            key_epoch,
                            client_op_id,
                            ciphertext_b64: ct_b64,
                          };
                          if let Err(err) = with_auto_refresh(&mut conn, move |c| {
                            let r = req.clone();
                            async move { c.push_e2ee_document_update(ws_id, obj_id, &r).await }
                          })
                          .await
                          {
                            failed_count += 1;
                            last_err = Some(err);
                            write_ok = false;
                          }
                        }
                        Err(err) => {
                          failed_count += 1;
                          last_err = Some(err.to_string());
                          write_ok = false;
                        }
                      }
                    }
                    if write_ok {
                      let _ = mica_client::E2eeVaultBridge::save_doc_ciphertext(
                        &h.vault,
                        &origin,
                        ws_id,
                        obj_id,
                        &doc,
                        &h.e2ee_state.key_manager,
                      );
                      created_docs.push((pview.object_id, pview.name.clone(), final_md));
                      created_views.push(pview);
                    }
                  }
                  Err(err) => {
                    failed_count += 1;
                    last_err = Some(err);
                  }
                }
              }
              Err(err) => {
                failed_count += 1;
                last_err = Some(err.to_string());
              }
            }
          } else {
            let title_c = spec.title.clone();
            match with_auto_refresh(&mut conn, move |c| {
              let t = title_c.clone();
              async move { c.create_document(ws_id, &t, parent).await }
            })
            .await
            {
              Ok((mut pview, _)) => {
                if pview.workspace_id.is_nil() {
                  pview.workspace_id = ws_id;
                }
                let mut write_ok = true;
                if !final_md.trim().is_empty() {
                  let obj_id = pview.object_id;
                  let md_c = final_md.clone();
                  if let Err(err) = with_auto_refresh(&mut conn, move |c| {
                    let m = md_c.clone();
                    async move { c.save_document_markdown(ws_id, obj_id, &m).await }
                  })
                  .await
                  {
                    failed_count += 1;
                    last_err = Some(err);
                    write_ok = false;
                  }
                }
                if write_ok {
                  created_docs.push((pview.object_id, pview.name.clone(), final_md));
                  created_views.push(pview);
                }
              }
              Err(err) => {
                failed_count += 1;
                last_err = Some(err);
              }
            }
          }
        }
        processed += 1;
        if let Some((ref prog, gen_id, ref label)) = progress {
          prog.advance(gen_id, label, processed, total, &spec_title, failed_count);
        }
      }

      if h.active_origin.get_untracked() != origin || h.active_workspace_id.get_untracked() != ws_id
      {
        if let Some((prog, gen_id, label)) = progress {
          prog.finish(
            gen_id,
            label,
            created_docs.len(),
            failed_count,
            true,
            Some(h.app_owner),
          );
        }
        return;
      }

      let count = created_docs.len();
      if count > 0 || !created_views.is_empty() {
        {
          let mut t = h.tree.borrow_mut();
          for v in created_views {
            let is_folder = v.object_type == "folder";
            let vid = v.id;
            let pid = v.parent_view_id;
            crate::e2ee_runtime::save_local_view_for_workspace(
              &h.vault,
              &h.e2ee_state,
              &origin,
              ws_id,
              &v,
            );
            t.upsert_view(v);
            if is_folder {
              t.set_expanded(vid, true);
            }
            if let Some(p) = pid {
              t.set_expanded(p, true);
            }
          }
        }
        let mut last_doc = None;
        {
          let mut ds = h.docs_store.borrow_mut();
          for (did, title, md) in created_docs {
            ds.insert(did, md);
            last_doc = Some((did, title));
          }
        }
        (h.sync_tree_snapshots)();
        if let Some((did, title)) = last_doc {
          (h.open_doc_internal)(did, title, true, false);
        }
      }

      if count == 0
        && let Some(err) = last_err
      {
        h.cloud_status.set(format!("云端导入失败：{err}"));
        h.bridge.set_status_flash(format!("导入失败：{err}"));
        if let Some((prog, gen_id, label)) = progress {
          prog.fail(gen_id, label, err);
        }
      } else {
        let msg = if cancelled {
          format!("已取消导入，已完成 {count} 篇页面")
        } else if failed_count > 0 {
          format!("已导入 {count} 篇页面到云端（{failed_count} 篇失败）")
        } else {
          format!("已导入 {count} 篇页面到云端")
        };
        h.cloud_status.set(msg.clone());
        h.bridge.set_status_flash(msg);
        if let Some((prog, gen_id, label)) = progress {
          prog.finish(
            gen_id,
            label,
            count,
            failed_count,
            cancelled,
            Some(h.app_owner),
          );
        }
      }
    });
  }

  /// Restore a Web (`wasm32`) cloud session silently via the server's `HttpOnly`
  /// `mica_refresh` cookie (`POST /api/auth/refresh` with `{}`).
  fn restore_web_cookie_session(&self, raw_origin: String) {
    let origin = canonicalize_cloud_url(&raw_origin);
    if !is_cloud_origin(&origin) {
      self.world_can_close.set(false);
      self.world_switcher_open.set(true);
      return;
    }
    let auth_epoch = self.auth_gen.get_untracked().wrapping_add(1);
    let load_epoch = self.cloud_load_gen.get_untracked().wrapping_add(1);
    self.auth_gen.set(auth_epoch);
    self.cloud_load_gen.set(load_epoch);
    self.world_busy.set(true);
    self.world_error.set(String::new());
    self.cloud_status.set("正在恢复云端会话…".to_string());

    let h = self.clone();
    let origin_req = origin.clone();
    let preauth_json = crate::web_runtime::take_web_preauth_json();
    self.spawn_on_app(async move {
      let outcome = async {
        let mut conn = CloudConnector::new(CloudConfig {
          server_url: origin_req,
          access_token: None,
          email: None,
        });
        let email = match preauth_json
          .as_deref()
          .and_then(|raw| conn.apply_preauth_response(raw).ok())
        {
          Some(e) => e,
          None => conn.refresh_session_cookie().await?,
        };
        let boot =
          fetch_cloud_bootstrap_with_prefs(&mut conn, None, Some((&h.vault, &origin, true)))
            .await?;
        Ok::<_, String>((conn, email, boot))
      }
      .await;
      if h.auth_gen.get_untracked() != auth_epoch {
        return;
      }
      match outcome {
        Ok((conn, email, boot)) => h.apply_bootstrap(origin, email, conn, boot, true),
        Err(_) => {
          h.is_cloud_signed_in.set(false);
          h.cloud_status.set("请登录云端账户".to_string());
          h.world_error.set(String::new());
          h.world_can_close.set(false);
          h.world_switcher_open.set(true);
        }
      }
      h.world_busy.set(false);
    });
  }

  /// Automatically restore a valid cloud session on startup (and keep the
  /// full-screen Cloud Sign-In gate open on Web when unauthenticated).
  pub(crate) fn restore_startup_session(&self) {
    if !self.allow_local {
      let web_origin = self.selected_cloud_origin.get_untracked();
      self.restore_web_cookie_session(web_origin);
      return;
    }

    let saved_origin = self.vault.active_origin();
    if is_cloud_origin(&saved_origin)
      && self
        .vault
        .saved_server_credential_full(&saved_origin)
        .is_some_and(|(_, tok, rt)| !tok.trim().is_empty() || !rt.trim().is_empty())
    {
      self.enter_origin(saved_origin, false);
    }
  }

  /// Fetch cloud workspace storage usage, members, and pending invitations into
  /// the Workspace Settings modal signals (guarded by `gen` + origin/ws ownership).
  pub(crate) fn load_workspace_settings(
    &self,
    gen_sig: Signal<u64>,
    storage_usage: Signal<Option<WorkspaceStorageUsage>>,
    members_sig: Signal<Vec<WorkspaceMemberEntry>>,
    invitations_sig: Signal<Vec<PendingInvitationEntry>>,
  ) {
    let orig = self.active_origin.get_untracked();
    let ws_id = self.active_workspace_id.get_untracked();
    if !is_cloud_origin(&orig) || !self.is_cloud_signed_in.get_untracked() || ws_id.is_nil() {
      storage_usage.set(None);
      members_sig.set(Vec::new());
      invitations_sig.set(Vec::new());
      return;
    }
    let epoch = gen_sig.get_untracked().wrapping_add(1);
    gen_sig.set(epoch);
    let srv_url = self.server_url.get_untracked();
    let mut conn = self.cloud_connector.borrow().clone();
    let h = self.clone();
    self.spawn_on_app(async move {
      let usage = with_auto_refresh(
        &mut conn,
        move |c| async move { c.workspace_usage(ws_id).await },
      )
      .await
      .ok()
      .map(|(usage, _)| usage);
      let members = with_auto_refresh(
        &mut conn,
        move |c| async move { c.list_members(ws_id).await },
      )
      .await
      .map(|(members, _)| members)
      .unwrap_or_default();
      let invs = with_auto_refresh(&mut conn, move |c| async move {
        c.list_invitations(ws_id).await
      })
      .await
      .map(|(invitations, _)| invitations)
      .unwrap_or_default();
      if gen_sig.get_untracked() != epoch
        || h.active_origin.get_untracked() != orig
        || h.active_workspace_id.get_untracked() != ws_id
      {
        return;
      }
      storage_usage.set(
        usage.map(|(used_bytes, quota_bytes)| WorkspaceStorageUsage {
          used_bytes,
          quota_bytes,
        }),
      );
      members_sig.set(
        members
          .into_iter()
          .map(|m| WorkspaceMemberEntry {
            avatar_url: mica_client::build_avatar_url(
              &srv_url,
              &m.user_id,
              m.avatar_version.as_deref(),
            ),
            user_id: m.user_id,
            display_name: m.display_name,
            email: m.email,
            role: m.role,
          })
          .collect(),
      );
      invitations_sig.set(
        invs
          .into_iter()
          .map(|i| PendingInvitationEntry {
            id: i.id,
            email: i.email.unwrap_or_default(),
            role: i.role,
          })
          .collect(),
      );
    });
  }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod restore_tests;

/// Cache only the current account's writable workspace IDs for offline editor commands.
fn cache_workspace_writers(
  vault: &mica_client::storage::VaultStore,
  origin: &str,
  entries: &[WorkspaceEntry],
) {
  let writers: std::collections::BTreeSet<Uuid> = entries
    .iter()
    .filter(|entry| entry.origin == origin && entry.can_write_documents)
    .map(|entry| entry.id)
    .collect();
  if let Ok(raw) = serde_json::to_string(&writers) {
    let _ = vault.set_pref(&format!("workspace-writers:{origin}"), &raw);
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  const SRV: &str = "https://mica.example.test";

  fn conn_with(access: &str, refresh: &str, uid: &str) -> CloudConnector {
    CloudConnector::new(CloudConfig {
      server_url: SRV.to_string(),
      access_token: Some(access.to_string()),
      email: Some("a@example.test".to_string()),
    })
    .with_refresh_token(Some(refresh.to_string()))
    .with_user_id(Some(uid.to_string()))
  }

  // #195: a rotation led by a task-local clone must reach the shared
  // connector, or its next refresh replays the spent token and the server
  // revokes the whole sign-in.
  #[test]
  fn a_late_request_uses_the_latest_rotation_even_after_the_gate_cache_is_cleared() {
    let mut suspended = conn_with("a0", "r0", "u1");
    let mut shared = suspended.clone();
    let mut leader = shared.clone();
    for (spent, access, refresh) in [("r0", "a1", "r1"), ("r1", "a2", "r2")] {
      leader.apply_rotated_session(access.into(), Some(refresh.into()), None, None, None);
      leader.record_rotation();
      assert!(adopt_rotation(&mut shared, SRV, Some(spent), &leader));
    }
    clear_refresh_gate_for_server(SRV);
    // Poll the production entry point. Catch-up completes without a network call.
    let mut result = Box::pin(refresh_session_single_flight(&mut suspended));
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(
      result.as_mut().poll(&mut cx),
      Poll::Ready(Ok(("a2".into(), "r2".into())))
    );
    drop(result);
    assert_eq!(suspended.refresh_token(), Some("r2"));
    let mut relogged = conn_with("b0", "s0", "u1");
    assert!(!adopt_rotation(&mut relogged, SRV, Some("r2"), &leader));
    assert!(!relogged.adopt_latest_rotation());
    assert_eq!(relogged.refresh_token(), Some("s0"));
  }

  #[test]
  fn cookie_gate_isolates_new_logins_while_native_sessions_share_the_same_single_use_token_key() {
    let new_cookie_login = || {
      CloudConnector::new(CloudConfig {
        server_url: SRV.into(),
        access_token: None,
        email: None,
      })
    };
    let a = new_cookie_login();
    assert_eq!(
      RefreshKey::from_connector(&a),
      RefreshKey::from_connector(&a.clone())
    );
    assert_ne!(
      RefreshKey::from_connector(&a),
      RefreshKey::from_connector(&new_cookie_login())
    );
    assert_eq!(
      RefreshKey::from_connector(&conn_with("a", "r", "u")),
      RefreshKey::from_connector(&conn_with("a", "r", "u")),
    );
  }

  #[test]
  fn rotation_updates_only_the_vault_credential_it_spent() {
    let vault = VaultStore::in_memory();
    let r1 = conn_with("a1", "r1", "u1");
    assert!(!persist_rotation_if_owned(&vault, SRV, "r0", &r1));
    vault
      .save_server_credential_full(SRV, "a@example.test", "u1", "a0", "r0")
      .unwrap();
    assert!(persist_rotation_if_owned(&vault, SRV, "r0", &r1));
    assert!(!persist_rotation_if_owned(
      &vault,
      SRV,
      "r1",
      &conn_with("b1", "s1", "u2")
    ));
    assert!(persist_rotation_if_owned(
      &vault,
      SRV,
      "r1",
      &conn_with("a2", "r2", "u1")
    ));
    assert!(!persist_rotation_if_owned(&vault, SRV, "r0", &r1));
    assert_eq!(vault.saved_server_credential_record(SRV).unwrap().3, "r2");
  }

  #[test]
  fn canonicalize_cloud_url_adds_scheme_and_strips_slash() {
    assert_eq!(
      canonicalize_cloud_url("mica.cloudcele.com/"),
      "https://mica.cloudcele.com"
    );
    assert_eq!(
      canonicalize_cloud_url("https://mica.cloudcele.com///"),
      "https://mica.cloudcele.com"
    );
    assert_eq!(
      canonicalize_cloud_url("127.0.0.1:8080/"),
      "http://127.0.0.1:8080"
    );
    assert_eq!(
      canonicalize_cloud_url("localhost:3000"),
      "http://localhost:3000"
    );
  }

  #[test]
  fn origin_classification_separates_local_and_cloud() {
    assert!(!is_cloud_origin("local"));
    assert!(!is_cloud_origin("local://1234"));
    assert!(!is_cloud_origin(""));
    assert!(is_cloud_origin("https://mica.cloudcele.com"));
    assert!(is_cloud_origin("http://127.0.0.1:8080"));
  }

  #[test]
  fn refresh_gate_deduplicates_in_flight_caches_rotation_and_wakes_on_cancel() {
    use std::task::{RawWaker, RawWakerVTable};
    fn noop_waker() -> Waker {
      unsafe fn clone(_: *const ()) -> RawWaker {
        RawWaker::new(std::ptr::null(), &VTABLE)
      }
      unsafe fn noop(_: *const ()) {}
      static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
      unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) }
    }

    let gate = Rc::new(RefCell::new(RefreshGate::default()));
    let key = RefreshKey {
      server_url: "https://mica.example.com".to_string(),
      token_key: "rt_1".to_string(),
    };

    // 1. First caller becomes leader; second becomes waiter.
    let leader = match RefreshGate::acquire(&gate, key.clone(), 1000) {
      RefreshAcquire::Leader(g) => g,
      _ => panic!("first caller must be leader"),
    };
    let mut waiter = match RefreshGate::acquire(&gate, key.clone(), 1005) {
      RefreshAcquire::Wait(f) => f,
      _ => panic!("concurrent caller must wait"),
    };
    let w = noop_waker();
    let mut cx = Context::from_waker(&w);
    assert!(Pin::new(&mut waiter).poll(&mut cx).is_pending());

    // Leader completes -> waiter receives rotated tokens & subsequent stale caller hits cache.
    let rot = RotatedSession {
      access_token: "jwt_2".to_string(),
      refresh_token: Some("rt_2".to_string()),
      user_id: Some("u1".to_string()),
      display_name: Some("Will".to_string()),
      email: Some("w@example.com".to_string()),
    };
    leader.complete(Ok(rot.clone()));
    match Pin::new(&mut waiter).poll(&mut cx) {
      Poll::Ready(Ok(got)) => assert_eq!(got, rot),
      other => panic!("expected Ready(Ok), got {other:?}"),
    }
    match RefreshGate::acquire(&gate, key.clone(), 1050) {
      RefreshAcquire::Cached(got) => assert_eq!(got, rot),
      _ => panic!("late sibling with stale rt_1 must hit completed cache"),
    }

    // 2. Explicit clear_server drops cached rotation.
    gate.borrow_mut().clear_server("https://mica.example.com/");
    let leader2 = match RefreshGate::acquire(&gate, key.clone(), 2000) {
      RefreshAcquire::Leader(g) => g,
      _ => panic!("cleared server must acquire fresh leader"),
    };
    let mut waiter2 = match RefreshGate::acquire(&gate, key.clone(), 2001) {
      RefreshAcquire::Wait(f) => f,
      _ => panic!("second waiter must wait"),
    };

    // 3. RAII Drop guard: dropping leader mid-flight wakes waiters with Err (no hang).
    drop(leader2);
    match Pin::new(&mut waiter2).poll(&mut cx) {
      Poll::Ready(Err(msg)) => assert!(msg.contains("cancelled"), "msg={msg}"),
      other => panic!("expected Ready(Err(cancelled)), got {other:?}"),
    }
  }

  #[cfg(not(target_arch = "wasm32"))]
  #[test]
  fn concurrent_401_burst_issues_single_refresh_without_triggering_reuse_revocation() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
      Arc,
      atomic::{AtomicUsize, Ordering},
    };

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock auth server");
    let addr = listener.local_addr().unwrap();
    let refresh_calls = Arc::new(AtomicUsize::new(0));
    let refresh_calls_srv = Arc::clone(&refresh_calls);

    let server_thread = std::thread::spawn(move || {
      // Handle 6 initial 401s + 1 refresh + 6 retried 200s = 13 requests max.
      for _ in 0..20 {
        let Ok((mut stream, _)) = listener.accept() else {
          break;
        };
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).unwrap_or(0);
        if n == 0 {
          continue;
        }
        let req = String::from_utf8_lossy(&buf[..n]);
        let first_line = req.lines().next().unwrap_or("");
        let (status, body) = if first_line.starts_with("POST /api/auth/refresh") {
          let prev = refresh_calls_srv.fetch_add(1, Ordering::SeqCst);
          if prev == 0 {
            // Delay slightly so all concurrent 401 callers pile onto the in-flight slot.
            std::thread::sleep(std::time::Duration::from_millis(60));
            (
              "200 OK",
              r#"{"access_token":"jwt-fresh","token_type":"Bearer","expires_at":"2099-01-01T00:00:00Z","refresh_token":"rt-fresh","user":{"id":"00000000-0000-4000-8000-000000000001","email":"u@mica.dev","display_name":"Will","created_at":"2026-01-01T00:00:00Z"}}"#,
            )
          } else {
            // Strict server-side single-use refresh token reuse detection!
            (
              "401 Unauthorized",
              r#"{"error":"refresh token reused - family revoked"}"#,
            )
          }
        } else if req
          .to_ascii_lowercase()
          .contains("authorization: bearer jwt-fresh")
        {
          ("200 OK", r#"{"markdown":"fresh content"}"#)
        } else {
          ("401 Unauthorized", r#"{"error":"access token expired"}"#)
        };
        let resp = format!(
          "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
          body.len()
        );
        let _ = stream.write_all(resp.as_bytes());
      }
    });

    let base_url = format!("http://{addr}");
    clear_refresh_gate_for_server(&base_url);
    let stale_conn = CloudConnector::new(CloudConfig {
      server_url: base_url.clone(),
      access_token: Some("jwt-expired".to_string()),
      email: Some("u@mica.dev".to_string()),
    })
    .with_refresh_token(Some("rt-single-use".to_string()));

    let ws_id = Uuid::new_v4();
    let doc_id = Uuid::new_v4();

    type FetchOutcome = Result<(String, Option<(String, String)>), String>;
    type FetchFuture = Pin<Box<dyn Future<Output = FetchOutcome>>>;

    // Drive 6 concurrent `with_auto_refresh` tasks on a minimal single-threaded
    // executor (matching NSH's UI async runtime).
    let mut futs: Vec<FetchFuture> = (0..6)
      .map(|_| {
        let mut c = stale_conn.clone();
        Box::pin(async move {
          with_auto_refresh(&mut c, move |cc| async move {
            cc.fetch_document_markdown(ws_id, doc_id).await
          })
          .await
        }) as FetchFuture
      })
      .collect();

    use std::task::{RawWaker, RawWakerVTable};
    fn noop_waker() -> Waker {
      unsafe fn clone(_: *const ()) -> RawWaker {
        RawWaker::new(std::ptr::null(), &VTABLE)
      }
      unsafe fn noop(_: *const ()) {}
      static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
      unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) }
    }
    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);
    let mut results: Vec<Option<FetchOutcome>> = (0..futs.len()).map(|_| None).collect();
    let start = std::time::Instant::now();
    while results.iter().any(Option::is_none) {
      assert!(
        start.elapsed() < std::time::Duration::from_secs(10),
        "concurrent single-flight refresh timed out"
      );
      for (i, fut) in futs.iter_mut().enumerate() {
        if results[i].is_none()
          && let Poll::Ready(res) = fut.as_mut().poll(&mut cx)
        {
          results[i] = Some(res);
        }
      }
      std::thread::sleep(std::time::Duration::from_millis(5));
    }

    assert_eq!(
      refresh_calls.load(Ordering::SeqCst),
      1,
      "6 concurrent 401s must trigger EXACTLY ONE POST /api/auth/refresh"
    );
    for (idx, res) in results.into_iter().enumerate() {
      let (md, rot) = res
        .unwrap()
        .unwrap_or_else(|e| panic!("task {idx} failed: {e}"));
      assert_eq!(md, "fresh content");
      assert_eq!(rot, Some(("jwt-fresh".to_string(), "rt-fresh".to_string())));
    }
    clear_refresh_gate_for_server(&base_url);
    drop(server_thread);
  }

  #[test]
  fn pending_view_ops_defers_refresh_until_all_mutations_finish_and_protects_title() {
    let mut ops = PendingViewOps::default();
    let ws = Uuid::new_v4();
    let vid = Uuid::new_v4();

    // No in-flight ops -> refresh runs immediately.
    assert!(!ops.defer_if_busy("https://mica.example".into(), "cloud".into(), ws));

    // Two overlapping mutations (e.g. rapid delete A + delete B):
    ops.begin_op();
    ops.begin_op();
    assert!(ops.has_in_flight());
    // Incoming WS `views_changed` after delete A MUST be deferred so delete B doesn't resurrect.
    assert!(ops.defer_if_busy("https://mica.example".into(), "cloud".into(), ws));
    assert!(ops.end_op().is_none(), "still 1 op in flight");
    // Last op finishes -> returns exactly one coalesced follow-up refresh.
    let follow_up = ops.end_op();
    assert_eq!(
      follow_up,
      Some(("https://mica.example".to_string(), "cloud".to_string(), ws))
    );
    assert!(!ops.has_in_flight());

    // Pending title rename protects against stale overwrite and only clears when matching committed text.
    ops.set_pending_title(vid, "测试abc标题".to_string());
    assert_eq!(ops.pending_title_for(vid), Some("测试abc标题"));
    ops.clear_pending_title_if_matches(vid, "测试a标题");
    assert_eq!(
      ops.pending_title_for(vid),
      Some("测试abc标题"),
      "older committed rename must not unlock newer in-progress typing"
    );
    ops.clear_pending_title_if_matches(vid, "测试abc标题");
    assert_eq!(ops.pending_title_for(vid), None);

    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    assert_eq!(dedup_view_ids(vec![a, b, a, b]), vec![a, b]);
  }

  #[cfg(not(target_arch = "wasm32"))]
  #[test]
  fn cloud_rename_and_batch_trash_survive_disposed_when_scope_owner() {
    use nsh_core::geometry::{px, size};
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock view ops server");
    let addr = listener.local_addr().unwrap();
    let recorded_methods: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let recorded_srv = Arc::clone(&recorded_methods);
    let view_id = Uuid::new_v4();
    let ws_id = Uuid::new_v4();

    let server_thread = std::thread::spawn(move || {
      for _ in 0..2 {
        let Ok((mut stream, _)) = listener.accept() else {
          break;
        };
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
        let mut raw = Vec::new();
        let mut chunk = [0u8; 2048];
        let mut expected_total = None;
        loop {
          match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
              raw.extend_from_slice(&chunk[..n]);
              if expected_total.is_none()
                && let Some(hdr_end) = raw.windows(4).position(|w| w == b"\r\n\r\n")
              {
                let hdr_str = String::from_utf8_lossy(&raw[..hdr_end]);
                let content_len = hdr_str
                  .lines()
                  .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                      .then(|| v.trim().parse::<usize>().ok())
                      .flatten()
                  })
                  .unwrap_or(0);
                expected_total = Some(hdr_end + 4 + content_len);
              }
              if expected_total.is_some_and(|need| raw.len() >= need) {
                break;
              }
            }
          }
        }
        if raw.is_empty() {
          continue;
        }
        let req = String::from_utf8_lossy(&raw);
        let first_line = req.lines().next().unwrap_or("").to_string();
        let (status, body) = if first_line.starts_with("PATCH ") {
          (
            "200 OK",
            format!(
              r#"{{"view":{{"id":"{view_id}","workspace_id":"{ws_id}","parent_view_id":null,"object_id":"{view_id}","object_type":"folder","name":"架构归档","icon":null,"position":"0000000010","is_deleted":false,"created_by":"00000000-0000-4000-8000-000000000001","created_at":"2026-11-28T00:00:00Z","updated_at":"2026-11-28T00:00:00Z"}}}}"#
            ),
          )
        } else {
          ("200 OK", r#"{"affected":1,"skipped":[]}"#.to_string())
        };
        recorded_srv.lock().unwrap().push(first_line);
        let resp = format!(
          "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
          body.len()
        );
        let _ = stream.write_all(resp.as_bytes());
        let _ = stream.flush();
      }
    });

    static MOCK_TARGET: std::sync::Mutex<Option<(String, Uuid, Uuid)>> =
      std::sync::Mutex::new(None);
    *MOCK_TARGET.lock().unwrap() = Some((format!("http://{addr}"), ws_id, view_id));

    #[nsh_core::prelude::component]
    fn DisposedModalCloudOpHarness() -> impl IntoElement {
      let app_owner = Owner::current();
      let modal_open = signal(true);
      let done_count = signal(0usize);
      let (base_url, ws_id, view_id) = MOCK_TARGET
        .lock()
        .unwrap()
        .clone()
        .expect("mock target set");

      view()
        .flex_1()
        .child(text(move || format!("done-{}", done_count.get())))
        .child(when(
          move || modal_open.get(),
          move || {
            let base = base_url.clone();
            nsh_base::button()
              .test_id("trigger-modal-cloud-ops")
              .on_press(move || {
                modal_open.set(false);
                let base_c = base.clone();
                app_owner.run(move || {
                  spawn(async move {
                    nsh_core::prelude::next_frame().await;
                    nsh_core::prelude::next_frame().await;
                    let conn = CloudConnector::new(CloudConfig {
                      server_url: base_c,
                      access_token: Some("tok".to_string()),
                      email: Some("w@mica.dev".to_string()),
                    });
                    conn
                      .update_view(ws_id, view_id, "架构归档", None)
                      .await
                      .expect("mock PATCH /views must succeed");
                    conn
                      .batch_trash_views(ws_id, &[view_id])
                      .await
                      .expect("mock POST /views/batch-trash must succeed");
                    done_count.set(2);
                  });
                });
              })
              .child(text("提交云端变更"))
          },
        ))
    }

    let mut config = EngineConfig::new(windowed_root::<DisposedModalCloudOpHarness>());
    config.viewport = size(px(400.0), px(300.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("id:trigger-modal-cloud-ops").unwrap();
    app.press("id:trigger-modal-cloud-ops").unwrap();
    app.wait_for("done-2").unwrap();

    let hits = recorded_methods.lock().unwrap().clone();
    assert!(
      hits
        .iter()
        .any(|h| h.starts_with(&format!("PATCH /api/workspaces/{ws_id}/views/{view_id}"))),
      "expected PATCH folder rename after modal closed, got: {hits:?}"
    );
    assert!(
      hits
        .iter()
        .any(|h| h.starts_with(&format!("POST /api/workspaces/{ws_id}/views/batch-trash"))),
      "expected POST batch-trash after menu closed, got: {hits:?}"
    );
    let _ = server_thread.join();
  }

  #[test]
  fn breadcrumb_folder_resolver_never_falls_back_to_workspace_name() {
    let ws_id = Uuid::new_v4();
    let folder_id = Uuid::new_v4();
    let folder =
      crate::app_modals::make_view(ws_id, folder_id, "网络", "folder", None, "0000000010");
    let root_page =
      crate::app_modals::make_view(ws_id, Uuid::new_v4(), "根页面", "page", None, "0000000020");
    let nested_page = crate::app_modals::make_view(
      ws_id,
      Uuid::new_v4(),
      "VPN 配置",
      "page",
      Some(folder_id),
      "0000000030",
    );

    let empty_tree = PageTreeModel::new(Vec::new());
    assert_eq!(
      crate::app_modals::resolve_parent_folder_name(&empty_tree, root_page.object_id),
      None
    );

    let root_only_tree = PageTreeModel::new(vec![folder.clone(), root_page.clone()]);
    assert_eq!(
      crate::app_modals::resolve_parent_folder_name(&root_only_tree, root_page.object_id),
      None,
      "root-level page must not inherit unrelated workspace folder name"
    );

    let nested_tree = PageTreeModel::new(vec![folder, root_page, nested_page.clone()]);
    assert_eq!(
      crate::app_modals::resolve_parent_folder_name(&nested_tree, nested_page.object_id).as_deref(),
      Some("网络")
    );
  }
}
