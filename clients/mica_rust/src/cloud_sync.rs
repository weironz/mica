//! Cloud workspace, page-tree, and document synchronization helpers.
//!
//! Keeps blocking HTTP bootstrap/refresh orchestration and token-rotation
//! retry logic out of `lib.rs` so the UI shell stays concise and every
//! cross-await cloud round-trip returns a single atomic payload.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::rc::Rc;

use mica_api_types::{View, Workspace};
use mica_client::PageTreeModel;
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::doc_sync_session::{DocSyncController, ViewsWsWatcher};
use crate::editor_bridge::MicaDocumentBridge;
use crate::net::{CloudConfig, CloudConnector};
use crate::storage::{DEFAULT_ORIGIN, VaultStore};
use crate::world_switcher::{self, LOCAL_ORIGIN};
use crate::{OpenTab, WorkspaceEntry};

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

mod refresh_gate;
mod view_ops;
mod workspace_ops;

#[cfg(test)]
use refresh_gate::ACCESS_ONLY_SESSION_EXPIRED;
pub(crate) use refresh_gate::{
  adopt_rotation, is_session_expired_error, persist_rotation_if_owned, set_rotation_sink,
};
pub use refresh_gate::{
  clear_refresh_gate_for_server, refresh_session_single_flight, refresh_shared_connector,
  with_auto_refresh,
};
use workspace_ops::cache_workspace_writers;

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
          if !h.e2ee_state.is_workspace_locked(&cache_origin, ws_id) {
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

  /// The open encrypted page needs the key of `epoch`: fetch the wraps granted to
  /// this account (they cover every epoch) and hand the page what they contain.
  pub(crate) fn fetch_missing_e2ee_key(&self, cache_origin: String, ws_id: Uuid, epoch: u32) {
    let Ok(user_id) = Uuid::parse_str(self.account_id.get_untracked().trim()) else {
      return;
    };
    let Ok((identity, _)) = self
      .e2ee_state
      .key_manager
      .ensure_member_identity(&cache_origin, user_id)
    else {
      return;
    };
    let meta = self.e2ee_state.workspace_meta(ws_id);
    let is_web = self.e2ee_state.is_web_client.get_untracked();
    let may_unlock = !is_web || meta.as_ref().is_none_or(|m| m.allow_web_unlock);
    let persist = self.e2ee_state.should_persist_key();
    let mut conn = self.cloud_connector.borrow().clone();
    let claim = conn.claims().capture();
    let shared_conn = self.cloud_connector.clone();
    let h = self.clone();
    self.spawn_on_app(async move {
      if may_unlock {
        let wraps = with_auto_refresh(&mut conn, move |c| async move {
          c.get_my_e2ee_wraps(ws_id).await
        })
        .await;
        if !shared_conn.borrow().claims().is_current(&claim) {
          return;
        }
        if let Ok((wraps, _)) = wraps {
          let _ = h.e2ee_state.key_manager.unlock_with_member_wraps(
            &cache_origin,
            user_id,
            &identity,
            &wraps,
            persist,
          );
        }
      }
      let km = &h.e2ee_state.key_manager;
      if km.get_key_for_epoch(&cache_origin, ws_id, epoch).is_some() {
        h.e2ee_state.bump_rev();
        h.doc_sync.install_e2ee_keys(&cache_origin, ws_id);
        return;
      }
      let held = km.get_key(&cache_origin, ws_id).map_or(0, |(held, _)| held);
      if epoch > held {
        // Rotated elsewhere and not (yet) granted to this account: record the new
        // epoch so the unlock screen appears.
        if let Some(mut meta) = meta {
          meta.key_epoch = meta.key_epoch.max(epoch as i32);
          h.e2ee_state.register_encrypted_workspace(meta);
        }
      }
      h.doc_sync.report_missing_e2ee_key(
        &cache_origin,
        ws_id,
        &format!("缺少第 {epoch} 版工作区密钥，部分加密内容暂时无法解密或上传"),
      );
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
    self.doc_sync.install_e2ee_keys(&origin, ws_id);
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
    // Signing out wiped these from memory; the remembered ones come back.
    self
      .e2ee_state
      .key_manager
      .reload_persisted_origin(&cache_origin);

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
        } else if self.e2ee_state.is_workspace_locked(&cache_origin, w.id) {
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

  /// End the signed-in session: revoke it on the server, forget its credential,
  /// and wipe its encryption keys from memory. Desktop then returns to the local
  /// vault, Web to the full-screen sign-in gate.
  ///
  /// Keys the user chose to remember stay in the OS keychain; signing in again
  /// as the same account brings them back.
  pub(crate) fn sign_out(&self) {
    let server = canonicalize_cloud_url(&self.server_url.get_untracked());
    let cache_origin =
      mica_client::cloud_cache_origin(&server, &self.account_id.get_untracked()).ok();
    let forget_keys = |h: &Self| {
      if let Some(origin) = cache_origin.as_deref() {
        h.e2ee_state.key_manager.lock_origin(origin, false);
        h.e2ee_state.bump_rev();
      }
    };
    if self.allow_local {
      let conn = self.cloud_connector.borrow().clone();
      self.switch_to_local();
      forget_keys(self);
      if is_cloud_origin(&server) {
        let _ = self.vault.clear_server_credential(&server);
        let mut creds = self.signed_in_origins_sig.get_untracked();
        creds.retain(|(origin, _)| origin != &server);
        self.signed_in_origins_sig.set(creds);
        self.spawn_on_app(async move {
          // Best effort: signing out must work offline too.
          let _ = conn.logout_server().await;
        });
      }
      self
        .cloud_status
        .set("已退出登录，回到本地工作区".to_string());
      return;
    }
    self.leave_cloud_session();
    forget_keys(self);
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
  }

  /// Stop everything bound to the current cloud session.
  fn leave_cloud_session(&self) {
    self.active_auth_epoch.set(None);
    clear_cloud_markdown_cache();
    self.doc_sync.close();
    self.views_watcher.stop();
    for generation in [
      self.auth_gen,
      self.cloud_load_gen,
      self.doc_fetch_gen,
      self.doc_save_gen,
    ] {
      generation.set(generation.get_untracked().wrapping_add(1));
    }
    self.world_busy.set(false);
  }

  /// Desktop: show the local SQLite workspaces, staying signed in to the server
  /// so switching back needs no password.
  pub(crate) fn switch_to_local(&self) {
    self.leave_cloud_session();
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
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod restore_tests;

#[cfg(test)]
mod tests;
