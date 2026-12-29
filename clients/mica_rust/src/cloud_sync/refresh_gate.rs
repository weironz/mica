//! Single-flight OAuth/JWT token refresh gate and `with_auto_refresh` helper.
//!
//! Ensures concurrent 401 bursts share one refresh request and re-use the
//! rotated token pair across peer tasks without triggering server-side
//! refresh-token reuse revocation.

use crate::i18n::{is_message, t};
use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use crate::net::CloudConnector;
use crate::storage::VaultStore;

use super::canonicalize_cloud_url;

/// TTL for reusing a just-completed single-flight token rotation when a sibling
/// async task cloned `CloudConnector` moments before the leader wrote back the
/// rotated tokens. Prevents replaying an already-spent refresh token (which
/// would trigger server-side reuse detection and revoke the entire session family).
pub(super) const COMPLETED_ROTATION_TTL_MS: u64 = 60_000;

pub(super) fn refresh_now_ms() -> u64 {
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
pub(super) struct RotatedSession {
  pub(super) access_token: String,
  pub(super) refresh_token: Option<String>,
  pub(super) user_id: Option<String>,
  pub(super) display_name: Option<String>,
  pub(super) email: Option<String>,
}

impl RotatedSession {
  pub(super) fn from_connector(conn: &CloudConnector) -> Self {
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

  pub(super) fn apply_peer_result(&self, conn: &mut CloudConnector) -> (String, String) {
    // A waiter may resume after another successful rotation on this same login.
    if !conn.adopt_latest_rotation() {
      self.apply_to(conn);
      conn.record_rotation();
    }
    RotatedSession::from_connector(conn).token_pair()
  }

  pub(super) fn token_pair(&self) -> (String, String) {
    (
      self.access_token.clone(),
      self.refresh_token.clone().unwrap_or_default(),
    )
  }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct RefreshKey {
  pub(super) server_url: String,
  pub(super) token_key: String,
}

impl RefreshKey {
  pub(super) fn from_connector(conn: &CloudConnector) -> Self {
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

pub(super) struct WaiterFuture {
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
pub(super) struct RefreshGate {
  in_flight: HashMap<RefreshKey, Vec<Rc<RefCell<WaiterSlot>>>>,
  completed: HashMap<RefreshKey, (u64, RotatedSession)>,
}

pub(super) enum RefreshAcquire {
  Cached(RotatedSession),
  Wait(WaiterFuture),
  Leader(InFlightGuard),
}

pub(super) struct InFlightGuard {
  gate: Rc<RefCell<RefreshGate>>,
  key: RefreshKey,
  finished: bool,
}

impl InFlightGuard {
  pub(super) fn complete(mut self, result: Result<RotatedSession, String>) {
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
  pub(super) fn acquire(gate: &Rc<RefCell<Self>>, key: RefreshKey, now_ms: u64) -> RefreshAcquire {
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

  pub(super) fn clear_server(&mut self, server_url: &str) {
    let norm = canonicalize_cloud_url(server_url);
    self.completed.retain(|k, _| k.server_url != norm);
  }
}

thread_local! {
  pub(super) static REFRESH_GATE: Rc<RefCell<RefreshGate>> = Rc::new(RefCell::new(RefreshGate::default()));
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
    return Err(t!(ACCESS_ONLY_SESSION_EXPIRED).to_string());
  }
  refresh_session_single_flight(&mut conn).await
}

pub(super) const ACCESS_ONLY_SESSION_EXPIRED: &str = "云端拒绝了登录凭证，且此会话没有刷新凭证";

fn legacy_access_only(conn: &CloudConnector) -> bool {
  !cfg!(target_arch = "wasm32") && conn.refresh_token().is_none() && conn.access_token().is_some()
}

/// A resource's own 401 after a successful rotation does not invalidate the login.
pub(crate) fn is_session_expired_error(err: &str) -> bool {
  is_message(err, ACCESS_ONLY_SESSION_EXPIRED)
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
      Err(t!(ACCESS_ONLY_SESSION_EXPIRED).to_string())
    }
    Err(err) => Err(err),
  }
}
