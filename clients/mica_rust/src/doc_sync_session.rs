//! Live WebSocket document CRDT sync controller (`DocSyncController`) and
//! workspace sidebar views-change watcher (`ViewsWsWatcher`).
//!
//! Bridges the L2 Sans-I/O [`mica_sync::SyncEngine`] with:
//! - Cross-platform [`crate::ws_transport`] (`tungstenite` on Desktop, `web_sys::WebSocket` on Web)
//! - [`crate::editor_bridge::MicaDocumentBridge`] (`load_crdt_doc`, `apply_remote_update`, `on_crdt_diff`)
//! - [`crate::storage::VaultStore`] (`SqliteSyncStorage` on Desktop, `MemoryMirrorStorage` on Web)
//!
//! Async invariants (`docs/dev/async-review-checklist.md`):
//! - Every spawned pump/timer captures `session_gen` (and `epoch` / `timer_gen`)
//!   and validates ownership after every `.await`.
//! - No `RefCell` borrow is ever held across `.await` or UI/bridge callbacks.
//! - Switching pages, switching workspaces, or logging out synchronously flushes
//!   coalesced local CRDT diffs + `SyncEvent::FlushForExit`, closes sockets, and
//!   cancels all timers.

use crate::i18n::{t, tf};
use std::cell::RefCell;
use std::collections::HashMap;
#[cfg(target_arch = "wasm32")]
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;

use mica_client::{page_edit::PageEdit, typing_journal::EntryKey};
use mica_core::MicaDoc;
#[cfg(target_arch = "wasm32")]
use mica_sync::{IdbMirrorOp, MemoryMirrorStorage};
use mica_sync::{
  PresenceUser, SyncConfig, SyncEffect, SyncEngine, SyncEvent, SyncPhase, TimerKind,
  e2ee::{E2eeCompactionConfig, E2eeCompactionState, E2eeSyncEffect, E2eeSyncEngine},
  is_empty_yrs_update, merge_yrs_updates, reconnect_backoff_ms,
};
use nsh_core::prelude::{Owner, Signal, spawn, timer};
use uuid::Uuid;

use crate::cloud_sync;
use crate::editor_bridge::MicaDocumentBridge;
use crate::net::CloudConnector;
use crate::storage::VaultStore;
use crate::typing_log::{PageId, TypingLog};
use crate::web_runtime;
use crate::ws_transport::{self, WsEvent, WsHandle};

const LOCAL_DIFF_COALESCE_MS: u64 = 120;
const LOCAL_DIFF_IMMEDIATE_BATCH: usize = 16;
const VIEWS_REFRESH_DEBOUNCE_MS: u64 = 300;

fn session_client_id(vault: &VaultStore) -> Option<u64> {
  if !web_runtime::is_web() {
    return Some(vault.client_id());
  }
  // Share one stable 53-bit client_id between `SyncEngine` and `MicaDocumentBridge`
  // on Web so both operate on the exact same CRDT actor.
  let bytes = *Uuid::new_v4().as_bytes();
  let raw = u64::from_le_bytes(bytes[..8].try_into().unwrap_or([1; 8]));
  Some((raw & ((1u64 << 53) - 1)).max(1))
}

fn now_ms() -> u64 {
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
struct ActiveTarget {
  /// Normalized HTTP(S) server base URL used to build WebSocket URLs.
  server_url: String,
  /// `#111` account-scoped SQLite/mirror cache origin (`["https://...","<account_id>"]`).
  cache_origin: String,
  workspace_id: Uuid,
  document_id: Uuid,
}

#[derive(Default)]
struct DocSyncInner {
  session_gen: u64,
  target: Option<ActiveTarget>,
  /// The login the page was opened with.
  opened_by: Option<CloudConnector>,
  client_id: Option<u64>,
  engine: Option<SyncEngine>,
  e2ee_engine: Option<E2eeSyncEngine>,
  e2ee_reconnect_attempt: u32,
  e2ee_compact_timer_gen: u64,
  /// Why an edit of this page cannot reach the server; shown until all are sent.
  unsynced: Option<String>,
  /// Highest CRDT sequence number explicitly acknowledged by the server for
  /// THIS open document session (cleared on detach / page switch).
  confirmed_seq: Option<i64>,
  /// Local `HH:MM:SS` timestamp when `confirmed_seq` was acknowledged.
  confirmed_at_hms: Option<String>,
  ws_handle: Option<WsHandle>,
  ws_epoch: u64,
  timer_gens: HashMap<TimerKind, u64>,
  ready: bool,
  pending_diffs: Vec<Vec<u8>>,
  /// Entries of the typing log the server has not confirmed yet.
  logged: Vec<EntryKey>,
  coalesce_gen: u64,
  #[cfg(target_arch = "wasm32")]
  idb_pending: VecDeque<IdbMirrorOp>,
  #[cfg(target_arch = "wasm32")]
  idb_flushing: bool,
}

impl DocSyncInner {
  /// Exact count of local edits saved in memory/vault that have NOT yet been
  /// confirmed by the server (coalesce queue + plaintext unacked + E2EE outbox).
  fn pending_local_count(&self) -> usize {
    let engine_unacked = self.engine.as_ref().map_or(0, |e| e.unacked_diffs().len());
    let e2ee_pending = self
      .e2ee_engine
      .as_ref()
      .map_or(0, E2eeSyncEngine::pending_count);
    self.pending_diffs.len() + engine_unacked + e2ee_pending
  }

  fn server_has_everything(&self) -> bool {
    self.pending_diffs.is_empty()
      && match (&self.engine, &self.e2ee_engine) {
        (Some(engine), _) => engine.outbox_empty(),
        (_, Some(engine)) => engine.is_bootstrapped() && engine.pending_count() == 0,
        _ => false,
      }
  }

  fn page_id(&self) -> Option<PageId> {
    let target = self.target.as_ref()?;
    Some(PageId {
      origin: target.cache_origin.clone(),
      workspace: target.workspace_id,
      document: target.document_id,
    })
  }

  /// The server answers 426 to an encrypted workspace's socket without `e2ee=1`.
  fn socket_url(&self) -> Option<String> {
    let target = self.target.as_ref()?;
    let build = if self.e2ee_engine.is_some() {
      ws_transport::e2ee_document_ws_url
    } else {
      ws_transport::document_ws_url
    };
    Some(build(
      &target.server_url,
      target.workspace_id,
      target.document_id,
    ))
  }
}

// A 401 belongs to the credentials sent in that handshake. A reconnect
// already uses the shared connector's new bearer after another task rotated it.
fn handshake_needs_refresh(handshake: &CloudConnector, current: &CloudConnector) -> bool {
  handshake.same_session(current) && handshake.access_token() == current.access_token()
}

type SessionExpiredCallback = Rc<dyn Fn(String)>;
/// `cache_origin`.
type UnconfirmedCallback = Rc<dyn Fn(String)>;
/// `(cache_origin, workspace_id, document_id, edit)`; whether it will be sent.
type LeftEditCallback = Rc<dyn Fn(String, Uuid, Uuid, PageEdit) -> bool>;
/// `(cache_origin, workspace_id, key_epoch)`
type E2eeKeyRequiredCallback = Rc<dyn Fn(String, Uuid, u32)>;

/// Manages the active cloud document's real-time `/ws/` CRDT [`SyncEngine`].
#[derive(Clone)]
pub(crate) struct DocSyncController {
  owner: Owner,
  inner: Rc<RefCell<DocSyncInner>>,
  vault: Rc<VaultStore>,
  bridge: Rc<MicaDocumentBridge>,
  docs_store: Rc<RefCell<HashMap<Uuid, String>>>,
  cloud_connector: Rc<RefCell<CloudConnector>>,
  cloud_status: Signal<String>,
  sync_phase: Signal<SyncPhase>,
  presence_users: Signal<Vec<PresenceUser>>,
  sync_badge: Signal<String>,
  doc_loading: Signal<bool>,
  doc_load_error: Signal<Option<String>>,
  e2ee_state: Option<crate::e2ee_views::E2eeAppState>,
  on_e2ee_key_required: Rc<RefCell<Option<E2eeKeyRequiredCallback>>>,
  on_left_edit: Rc<RefCell<Option<LeftEditCallback>>>,
  on_unconfirmed: Rc<RefCell<Option<UnconfirmedCallback>>>,
  typing: Option<TypingLog>,
  on_session_expired: Rc<RefCell<Option<SessionExpiredCallback>>>,
}

impl DocSyncController {
  #[allow(clippy::too_many_arguments)]
  pub(crate) fn new(
    vault: Rc<VaultStore>,
    bridge: Rc<MicaDocumentBridge>,
    docs_store: Rc<RefCell<HashMap<Uuid, String>>>,
    cloud_connector: Rc<RefCell<CloudConnector>>,
    cloud_status: Signal<String>,
    sync_phase: Signal<SyncPhase>,
    presence_users: Signal<Vec<PresenceUser>>,
    sync_badge: Signal<String>,
    doc_loading: Signal<bool>,
    doc_load_error: Signal<Option<String>>,
  ) -> Self {
    Self {
      owner: Owner::current(),
      inner: Rc::new(RefCell::new(DocSyncInner::default())),
      vault,
      bridge,
      docs_store,
      cloud_connector,
      cloud_status,
      sync_phase,
      presence_users,
      sync_badge,
      doc_loading,
      doc_load_error,
      e2ee_state: None,
      on_e2ee_key_required: Rc::new(RefCell::new(None)),
      on_left_edit: Rc::new(RefCell::new(None)),
      on_unconfirmed: Rc::default(),
      typing: None,

      on_session_expired: Rc::new(RefCell::new(None)),
    }
  }

  /// Attach [`E2eeAppState`] so `e2ee_v1` workspaces automatically sync over
  /// the authenticated-encrypted `e2ee.*` WebSocket channel (`E2eeSyncEngine`).
  pub(crate) fn with_e2ee_state(mut self, e2ee: crate::e2ee_views::E2eeAppState) -> Self {
    self.e2ee_state = Some(e2ee);
    self
  }

  pub(crate) fn set_on_session_expired(&self, cb: SessionExpiredCallback) {
    *self.on_session_expired.borrow_mut() = Some(cb);
  }

  /// Called when the open encrypted page needs a key this device does not hold.
  pub(crate) fn set_on_e2ee_key_required(&self, cb: E2eeKeyRequiredCallback) {
    *self.on_e2ee_key_required.borrow_mut() = Some(cb);
  }

  /// Called with what was written on a page that was left before its synced document arrived.
  pub(crate) fn set_on_left_edit(&self, cb: LeftEditCallback) {
    *self.on_left_edit.borrow_mut() = Some(cb);
  }

  /// Called with the cache origin when a page was left or the connection is back: edits
  /// to pages that are not open may still have to get to the server.
  pub(crate) fn set_on_unconfirmed(&self, cb: UnconfirmedCallback) {
    *self.on_unconfirmed.borrow_mut() = Some(cb);
  }

  fn send_unconfirmed(&self, origin: Option<String>) {
    let send = self.on_unconfirmed.borrow().clone();
    if let (Some(send), Some(origin)) = (send, origin) {
      send(origin);
    }
  }

  /// Record every edit in `typing` until the server has it.
  pub(crate) fn with_typing_log(mut self, typing: TypingLog) -> Self {
    self.typing = Some(typing);
    self
  }

  /// Show the synced document. What was written before it arrived goes straight to
  /// the outbox: until then it exists nowhere else.
  fn show_synced(&self, state: &[u8], client_id: Option<u64>) -> bool {
    let merging = self.bridge.has_pre_sync_edits();
    let shown = self.bridge.load_crdt_doc(state, client_id).is_ok();
    if shown && merging {
      self.flush_now();
      self.drafts_handed_over();
    }
    shown
  }

  fn drafts_handed_over(&self) {
    if let Some(typing) = &self.typing {
      typing.drafts_handed_over();
    }
  }

  /// The open page, once its document is there. Not before: typing on without what
  /// a crashed run left would reuse that run's CRDT clocks.
  fn replayable(&self) -> Option<(u64, PageId)> {
    let inner = self.inner.borrow();
    let loaded =
      inner.engine.as_ref().is_some_and(|e| e.doc().is_some()) || inner.e2ee_engine.is_some();
    Some((inner.session_gen, inner.page_id().filter(|_| loaded)?))
  }

  /// Take over what a crashed run typed on this page and did not get to the server.
  pub(crate) fn replay_left(&self) {
    if let (Some(typing), Some((sgen, page))) = (&self.typing, self.replayable()) {
      let ds = self.clone();
      self.replay_known();
      typing.when_updates_are_read(page, move || {
        if ds.inner.borrow().session_gen == sgen {
          ds.replay_known();
        }
      });
    }
  }

  /// [`Self::replay_left`] without looking for what other tabs left.
  pub(crate) fn replay_known(&self) {
    let Some(typing) = &self.typing else { return };
    let Some((sgen, page)) = self.replayable() else {
      return;
    };
    let left = typing.left_updates(&page, &self.inner.borrow().logged);
    let (keys, updates): (Vec<_>, Vec<_>) = left.into_iter().unzip();
    let slices: Vec<&[u8]> = updates.iter().map(Vec::as_slice).collect();
    if slices.is_empty() {
      return;
    }
    let Ok(update) = merge_yrs_updates(&slices) else {
      return;
    };
    let is_new = |doc: &MicaDoc| {
      let before = doc.encode_state();
      MicaDoc::from_update(&before).is_ok_and(|mut copy| {
        copy.apply_update(&update).is_ok()
          && (copy.has_pending_updates() || copy.encode_state() != before)
      })
    };
    let (ws_epoch, effects, sealed_effects) = {
      let mut inner = self.inner.borrow_mut();
      inner.logged.extend(keys);
      let (mut effects, mut sealed_effects) = (Vec::new(), Vec::new());
      if let Some(engine) = inner.engine.as_mut() {
        // The outbox may hold it already.
        if engine.doc().is_some_and(is_new) {
          if let Some(doc) = engine.doc_mut() {
            let _ = doc.apply_update(&update);
          }
          effects = engine.handle_event(SyncEvent::ApplyLocalDiff(update.clone()));
        }
      } else if let Some(engine) = inner.e2ee_engine.as_mut()
        && is_new(engine.doc())
      {
        sealed_effects = engine
          .push_local_update(update.clone(), true)
          .unwrap_or_default();
      }
      (inner.ws_epoch, effects, sealed_effects)
    };
    if self.bridge.is_crdt_synced() && self.bridge.apply_remote_update(&update).is_ok() {
      self
        .docs_store
        .borrow_mut()
        .insert(page.document, self.bridge.export_markdown());
    }
    self.apply_effects(sgen, effects);
    self.apply_e2ee_effects(sgen, ws_epoch, sealed_effects);
    self.forget_confirmed();
  }

  /// Drop the log of edits the server has.
  fn forget_confirmed(&self) {
    let Some(typing) = &self.typing else { return };
    let confirmed = {
      let mut inner = self.inner.borrow_mut();
      if inner.logged.is_empty() || !inner.server_has_everything() {
        return;
      }
      std::mem::take(&mut inner.logged)
    };
    typing.forget(&confirmed);
  }

  /// Store and send what is still waiting for a pause in typing.
  pub(crate) fn flush_now(&self) {
    let sgen = self.inner.borrow().session_gen;
    self.flush_coalesced_diffs(sgen);
  }

  /// `false` when it cannot be sent now; the typing log keeps it.
  fn send_left_edit(&self) -> bool {
    let Some(edit) = self.bridge.take_left_edit() else {
      return true;
    };
    let (target, opened_by) = {
      let inner = self.inner.borrow();
      (inner.target.clone(), inner.opened_by.clone())
    };
    let Some(target) = target else {
      return true; // A local page is saved as it is written.
    };
    // Another account must not send it.
    if !opened_by.is_some_and(|login| login.same_session(&self.cloud_connector.borrow())) {
      self
        .cloud_status
        .set(t!("云端登录已过期，修改没有保存到云端，请重新登录").to_string());
      return false;
    }
    let send = self.on_left_edit.borrow().clone();
    send.is_some_and(|send| {
      send(
        target.cache_origin,
        target.workspace_id,
        target.document_id,
        edit,
      )
    })
  }

  /// Hand the open page every key now held for its workspace, resuming sync if it
  /// was waiting for one of them.
  pub(crate) fn install_e2ee_keys(&self, cache_origin: &str, ws_id: Uuid) {
    let Some(e2ee) = self.e2ee_state.as_ref() else {
      return;
    };
    let (sgen, epoch, effects) = {
      let mut inner = self.inner.borrow_mut();
      let is_target = inner
        .target
        .as_ref()
        .is_some_and(|t| t.cache_origin == cache_origin && t.workspace_id == ws_id);
      let (sgen, epoch) = (inner.session_gen, inner.ws_epoch);
      match inner.e2ee_engine.as_mut() {
        Some(engine) if is_target => {
          let keys = e2ee.key_manager.epoch_keys(cache_origin, ws_id);
          (sgen, epoch, engine.install_keys(keys))
        }
        _ => return,
      }
    };
    self.apply_e2ee_effects(sgen, epoch, effects);
  }

  /// Say why an encrypted page that never finished its first pull stays empty.
  pub(crate) fn report_missing_e2ee_key(&self, cache_origin: &str, ws_id: Uuid, message: &str) {
    let waiting = {
      let inner = self.inner.borrow();
      !inner.ready
        && inner
          .target
          .as_ref()
          .is_some_and(|t| t.cache_origin == cache_origin && t.workspace_id == ws_id)
    };
    if waiting {
      self.doc_loading.set(false);
      self.doc_load_error.set(Some(message.to_string()));
    }
    self.cloud_status.set(message.to_string());
  }

  /// Return `true` when real-time `/ws/` CRDT sync owns `(cache_origin, ws_id, doc_id)`.
  ///
  /// Used by `lib.rs` to skip HTTP `PATCH /markdown` (`replace_all`) whenever
  /// CRDT sync is active, preventing concurrent-edit overwrites.
  pub(crate) fn is_active_for(&self, cache_origin: &str, ws_id: Uuid, doc_id: Uuid) -> bool {
    self.inner.borrow().target.as_ref().is_some_and(|t| {
      t.cache_origin == cache_origin && t.workspace_id == ws_id && t.document_id == doc_id
    })
  }

  /// Return `true` once the active document has completed initial CRDT bootstrap
  /// (`SyncEffect::Ready`).
  pub(crate) fn is_ready_for(&self, cache_origin: &str, ws_id: Uuid, doc_id: Uuid) -> bool {
    let inner = self.inner.borrow();
    inner.ready
      && inner.target.as_ref().is_some_and(|t| {
        t.cache_origin == cache_origin && t.workspace_id == ws_id && t.document_id == doc_id
      })
  }

  /// Whether this document needs no new session. An encrypted page opened while its
  /// workspace was locked has a target but no engine: it must start over once
  /// unlocked, or it stays empty for good.
  fn is_attached_to(&self, cache_origin: &str, ws_id: Uuid, doc_id: Uuid) -> bool {
    let left_locked = self.inner.borrow().e2ee_engine.is_none()
      && self
        .e2ee_state
        .as_ref()
        .is_some_and(|e2ee| e2ee.is_workspace_encrypted(ws_id));
    self.is_active_for(cache_origin, ws_id, doc_id) && !left_locked
  }

  /// Open (or re-bind) a real-time `/ws/` CRDT session for `(server_url, cache_origin, ws_id, doc_id)`.
  pub(crate) fn open_cloud_doc(
    &self,
    server_url: String,
    cache_origin: String,
    ws_id: Uuid,
    doc_id: Uuid,
    self_name: String,
  ) {
    if self.is_attached_to(&cache_origin, ws_id, doc_id) {
      // Self-heal if any caller replaced `bridge` with a synthetic `load_markdown`
      // session while this CRDT session was already hydrated and live: re-bind
      // `bridge` to the engine's authoritative CRDT state instead of leaving it
      // detached (`crdt_synced == false`).
      if !self.bridge.is_crdt_synced() {
        let hydrated = {
          let inner = self.inner.borrow();
          if inner.ready {
            inner
              .engine
              .as_ref()
              .and_then(SyncEngine::doc)
              .or_else(|| inner.e2ee_engine.as_ref().map(E2eeSyncEngine::doc))
              .map(|d| (d.encode_state(), inner.client_id))
          } else {
            None
          }
        };
        if let Some((state, cid)) = hydrated
          && self.show_synced(&state, cid)
        {
          self
            .docs_store
            .borrow_mut()
            .insert(doc_id, self.bridge.export_markdown());
        }
      }
      return;
    }
    self.close();

    let client_id = session_client_id(&self.vault);
    let sgen = {
      let mut inner = self.inner.borrow_mut();
      inner.session_gen = inner.session_gen.wrapping_add(1);
      inner.target = Some(ActiveTarget {
        server_url,
        cache_origin: cache_origin.clone(),
        workspace_id: ws_id,
        document_id: doc_id,
      });
      inner.opened_by = Some(self.cloud_connector.borrow().clone());
      inner.client_id = client_id;
      inner.engine = None;
      inner.e2ee_engine = None;
      inner.e2ee_reconnect_attempt = 0;
      inner.unsynced = None;
      inner.confirmed_seq = None;
      inner.confirmed_at_hms = None;
      inner.e2ee_compact_timer_gen = inner.e2ee_compact_timer_gen.wrapping_add(1);
      inner.ws_handle = None;
      inner.ws_epoch = 0;
      inner.timer_gens.clear();
      inner.ready = false;
      inner.pending_diffs.clear();
      inner.coalesce_gen = inner.coalesce_gen.wrapping_add(1);
      #[cfg(target_arch = "wasm32")]
      {
        inner.idb_pending.clear();
        inner.idb_flushing = false;
      }
      inner.session_gen
    };

    self.sync_phase.set(SyncPhase::Offline);
    self.presence_users.set(Vec::new());
    self.update_badge(SyncPhase::Offline, 0);

    // E2EE workspaces use `E2eeSyncEngine` over `/ws/...` (`e2ee.*` ciphertext
    // frames) and store ONLY `MCE1` envelopes in local `VaultStore`.
    if let Some(e2ee) = self.e2ee_state.as_ref()
      && e2ee.is_workspace_encrypted(ws_id)
    {
      let Some((key_epoch, _)) = e2ee.key_manager.get_key(&cache_origin, ws_id) else {
        // Workspace is locked; leave engine detached until unlocked.
        self.doc_loading.set(false);
        return;
      };
      let cached_doc = mica_client::E2eeVaultBridge::load_doc_decrypted(
        &self.vault,
        &cache_origin,
        ws_id,
        doc_id,
        &e2ee.key_manager,
      )
      .ok()
      .flatten()
      // Rootless copies were written by a since-fixed bug that parsed them from
      // Markdown. Merging one would duplicate the page; the server has the real one.
      .filter(|doc| doc.has_block(&doc.root_block_id()));
      let has_cached = cached_doc.is_some();
      let initial_doc = cached_doc.unwrap_or_else(|| {
        mica_core::MicaDoc::from_update_with_client_id(&[0, 0], client_id).unwrap_or_else(|_| {
          mica_core::MicaDoc::from_blocks_with_client_id("root", &[], client_id)
        })
      });
      let initial_state = has_cached.then(|| initial_doc.encode_state());
      let engine = E2eeSyncEngine::new(
        ws_id,
        doc_id,
        key_epoch,
        e2ee.key_manager.epoch_keys(&cache_origin, ws_id),
        initial_doc,
        E2eeCompactionConfig::default(),
      );
      {
        let mut inner = self.inner.borrow_mut();
        if inner.session_gen != sgen {
          return;
        }
        inner.e2ee_engine = Some(engine);
        inner.ready = has_cached;
      }
      if let Some(state) = initial_state
        && self.show_synced(&state, client_id)
      {
        self.doc_loading.set(false);
        self.doc_load_error.set(None);
        self
          .docs_store
          .borrow_mut()
          .insert(doc_id, self.bridge.export_markdown());
      }
      self.replay_left();
      self.update_badge(SyncPhase::Syncing, 0);
      self.open_socket(sgen, 1);
      return;
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
      let storage = self
        .vault
        .create_sync_storage(&cache_origin, &doc_id.to_string());
      self.start_engine_with_storage(sgen, client_id, doc_id, self_name, storage);
    }

    #[cfg(target_arch = "wasm32")]
    {
      let ctrl = self.clone();
      let doc_key = doc_id.to_string();
      self.owner.run(move || {
        spawn(async move {
          // Carry over edits the Flutter Web client (<= 0.14.x) left unsynced in
          // its own IndexedDB before hydrating, so they ride this doc's outbox.
          match crate::web_idb::migrate_legacy_flutter_doc(&cache_origin, &doc_key).await {
            Ok(0) => {}
            Ok(n) => web_sys::console::info_1(
              &format!("[mica] migrated {n} unsynced Flutter Web edit(s) for {doc_key}").into(),
            ),
            Err(e) => web_sys::console::warn_1(
              &format!("[mica] legacy Flutter Web migration skipped for {doc_key}: {e}").into(),
            ),
          }
          let hydrated = crate::web_idb::load_doc_snapshot(&cache_origin, &doc_key)
            .await
            .ok()
            .flatten();
          if ctrl.inner.borrow().session_gen != sgen {
            return;
          }
          let storage: Box<dyn mica_sync::SyncStorage> = match hydrated {
            Some(snap) => Box::new(MemoryMirrorStorage::hydrate(snap)),
            None => Box::new(MemoryMirrorStorage::new()),
          };
          ctrl.start_engine_with_storage(sgen, client_id, doc_id, self_name, storage);
        });
      });
    }
  }

  fn start_engine_with_storage(
    &self,
    sgen: u64,
    client_id: Option<u64>,
    doc_id: Uuid,
    self_name: String,
    storage: Box<dyn mica_sync::SyncStorage>,
  ) {
    let mut engine = SyncEngine::new(
      SyncConfig {
        client_id,
        self_name: (!self_name.trim().is_empty()).then_some(self_name),
        document_id: Some(doc_id.to_string()),
        restore_unacked: Vec::new(),
      },
      Some(storage),
    );
    let effects = engine.handle_event(SyncEvent::Connect);
    {
      let mut inner = self.inner.borrow_mut();
      if inner.session_gen != sgen {
        return;
      }
      inner.engine = Some(engine);
    }
    self.apply_effects(sgen, effects);
    self.replay_left();
  }

  /// Local edits of the open page the server has not confirmed yet.
  pub(crate) fn pending_edits(&self) -> usize {
    let inner = self.inner.borrow();
    let unmerged = inner.target.is_some() && self.bridge.has_pre_sync_edits();
    inner.pending_local_count() + usize::from(unmerged)
  }

  /// Feed an incremental local yrs CRDT diff produced by [`MicaDocumentBridge`]
  /// into the active [`SyncEngine`], coalescing rapid keystrokes cleanly.
  pub(crate) fn push_local_diff(&self, diff: Vec<u8>) {
    if is_empty_yrs_update(&diff) || !self.bridge.is_crdt_synced() {
      return;
    }
    let (sgen, should_flush_now, coalesce_gen, causal_gap) = {
      let mut inner = self.inner.borrow_mut();
      if !inner.ready || inner.target.is_none() {
        return;
      }
      let mut gap = false;
      if let Some(doc) = inner.engine.as_mut().and_then(SyncEngine::doc_mut) {
        let had_pending = doc.has_pending_updates();
        if doc.apply_update(&diff).is_err() || (!had_pending && doc.has_pending_updates()) {
          gap = true;
        }
      }
      if gap {
        (inner.session_gen, false, inner.coalesce_gen, true)
      } else {
        if let (Some(typing), Some(page)) = (&self.typing, inner.page_id()) {
          let entry = typing.note_update(&page, &diff);
          inner.logged.push(entry);
        }
        inner.pending_diffs.push(diff);
        let immediate = inner.pending_diffs.len() >= LOCAL_DIFF_IMMEDIATE_BATCH;
        inner.coalesce_gen = inner.coalesce_gen.wrapping_add(1);
        (inner.session_gen, immediate, inner.coalesce_gen, false)
      }
    };
    if causal_gap {
      self
        .cloud_status
        .set(t!("检测到本地 CRDT 因果断层，已阻止发送异常更新").to_string());
      return;
    }

    if should_flush_now {
      self.flush_coalesced_diffs(sgen);
      let peers = self.presence_users.get_untracked().len();
      self.update_badge(self.sync_phase.get_untracked(), peers);
      return;
    }

    let peers = self.presence_users.get_untracked().len();
    self.update_badge(self.sync_phase.get_untracked(), peers);

    let ctrl = self.clone();
    self.owner.run(move || {
      spawn(async move {
        timer(Duration::from_millis(LOCAL_DIFF_COALESCE_MS)).await;
        let should_run = {
          let inner = ctrl.inner.borrow();
          inner.session_gen == sgen && inner.coalesce_gen == coalesce_gen
        };
        if should_run {
          ctrl.flush_coalesced_diffs(sgen);
        }
      });
    });
  }

  /// Broadcast the local caret position to remote peers in the same document room.
  pub(crate) fn send_presence_cursor(&self, block_id: Option<String>, offset: Option<i64>) {
    let (sgen, effects) = {
      let mut inner = self.inner.borrow_mut();
      if !inner.ready {
        return;
      }
      let sgen = inner.session_gen;
      let Some(engine) = inner.engine.as_mut() else {
        return;
      };
      (
        sgen,
        engine.handle_event(SyncEvent::SendPresenceCursor { block_id, offset }),
      )
    };
    self.apply_effects(sgen, effects);
  }

  /// [`Self::shut_down`], and show the page as no longer synced.
  pub(crate) fn close(&self) {
    let left = self.inner.borrow().page_id().map(|page| page.origin);
    self.shut_down();
    self.send_unconfirmed(left);
    self.presence_users.set(Vec::new());
    self.sync_badge.set(String::new());
  }

  /// Synchronously flush pending diffs, run `SyncEvent::FlushForExit` +
  /// compaction, close the active socket, and cancel all timers.
  ///
  /// Changes nothing on screen: it also runs while the browser discards the page, when an
  /// icon that is shown anew counts as a network connection and violates the CSP.
  pub(crate) fn shut_down(&self) {
    if self.send_left_edit() {
      self.drafts_handed_over();
    }
    let current_gen = self.inner.borrow().session_gen;
    self.flush_coalesced_diffs(current_gen);

    #[cfg(target_arch = "wasm32")]
    let mut final_idb: Option<(String, String, Vec<IdbMirrorOp>)> = None;

    let old_ws = {
      let mut inner = self.inner.borrow_mut();
      #[cfg(target_arch = "wasm32")]
      let mut exit_ops: Vec<IdbMirrorOp> = inner.idb_pending.drain(..).collect();
      if let Some(mut engine) = inner.engine.take() {
        let flush_effects = engine.handle_event(SyncEvent::FlushForExit);
        let compact_effects = engine.compact_now();
        #[cfg(target_arch = "wasm32")]
        for ef in flush_effects.into_iter().chain(compact_effects) {
          if let SyncEffect::MirrorIdb(ops) = ef {
            exit_ops.extend(ops);
          }
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
          let _ = (flush_effects, compact_effects);
        }
      }
      #[cfg(target_arch = "wasm32")]
      if !exit_ops.is_empty()
        && let Some(ref t) = inner.target
      {
        final_idb = Some((t.cache_origin.clone(), t.document_id.to_string(), exit_ops));
      }
      inner.session_gen = inner.session_gen.wrapping_add(1);
      inner.coalesce_gen = inner.coalesce_gen.wrapping_add(1);
      inner.e2ee_engine = None;
      inner.e2ee_reconnect_attempt = 0;
      inner.unsynced = None;
      inner.confirmed_seq = None;
      inner.confirmed_at_hms = None;
      inner.e2ee_compact_timer_gen = inner.e2ee_compact_timer_gen.wrapping_add(1);
      inner.target = None;
      inner.client_id = None;
      inner.ready = false;
      inner.pending_diffs.clear();
      inner.logged.clear();
      inner.timer_gens.clear();
      inner.ws_epoch = 0;
      #[cfg(target_arch = "wasm32")]
      {
        inner.idb_flushing = false;
      }
      inner.ws_handle.take()
    };

    #[cfg(target_arch = "wasm32")]
    if let Some((cache_origin, doc_key, ops)) = final_idb {
      self.owner.run(move || {
        spawn(async move {
          let _ = crate::web_idb::commit_mirror_ops(&cache_origin, &doc_key, ops).await;
        });
      });
    }

    if let Some(ws) = old_ws {
      ws.close();
    }
  }

  fn flush_coalesced_diffs(&self, expected_gen: u64) {
    let e2ee_outcome: Option<(u64, Vec<E2eeSyncEffect>)> = {
      let mut inner = self.inner.borrow_mut();
      if inner.session_gen != expected_gen || inner.pending_diffs.is_empty() {
        return;
      }
      if inner.e2ee_engine.is_some() {
        let batch = std::mem::take(&mut inner.pending_diffs);
        let merged = if batch.len() == 1 {
          batch.into_iter().next().unwrap_or_default()
        } else {
          let slices: Vec<&[u8]> = batch.iter().map(Vec::as_slice).collect();
          merge_yrs_updates(&slices).unwrap_or_else(|_| batch.into_iter().flatten().collect())
        };
        if is_empty_yrs_update(&merged) {
          return;
        }
        let ws_ep = inner.ws_epoch;
        let effects = inner
          .e2ee_engine
          .as_mut()
          .and_then(|e| e.push_local_update(merged, true).ok())
          .unwrap_or_default();
        Some((ws_ep, effects))
      } else {
        None
      }
    };
    if let Some((ws_ep, effects)) = e2ee_outcome {
      self.apply_e2ee_effects(expected_gen, ws_ep, effects);
      return;
    }

    let effects = {
      let mut inner = self.inner.borrow_mut();
      if inner.session_gen != expected_gen || inner.pending_diffs.is_empty() {
        return;
      }
      let batch = std::mem::take(&mut inner.pending_diffs);
      let merged = if batch.len() == 1 {
        batch.into_iter().next().unwrap_or_default()
      } else {
        let slices: Vec<&[u8]> = batch.iter().map(Vec::as_slice).collect();
        match merge_yrs_updates(&slices) {
          Ok(m) => m,
          Err(_) => {
            // Fall back to feeding diffs individually so poison isolation still works.
            let mut all_effects = Vec::new();
            if let Some(engine) = inner.engine.as_mut() {
              for item in batch {
                all_effects.extend(engine.handle_event(SyncEvent::ApplyLocalDiff(item)));
              }
            }
            drop(inner);
            self.apply_effects(expected_gen, all_effects);
            return;
          }
        }
      };
      if is_empty_yrs_update(&merged) {
        return;
      }
      let Some(engine) = inner.engine.as_mut() else {
        return;
      };
      engine.handle_event(SyncEvent::ApplyLocalDiff(merged))
    };
    self.apply_effects(expected_gen, effects);
  }

  fn dispatch_engine_event(&self, expected_gen: u64, event: SyncEvent) {
    let effects = {
      let mut inner = self.inner.borrow_mut();
      if inner.session_gen != expected_gen {
        return;
      }
      let Some(engine) = inner.engine.as_mut() else {
        return;
      };
      engine.handle_event(event)
    };
    self.apply_effects(expected_gen, effects);
  }

  fn apply_effects(&self, sgen: u64, effects: Vec<SyncEffect>) {
    for effect in effects {
      if self.inner.borrow().session_gen != sgen {
        return;
      }
      match effect {
        SyncEffect::OpenSocket { epoch } => self.open_socket(sgen, epoch),
        SyncEffect::CloseSocket { epoch } => {
          let to_close = {
            let mut inner = self.inner.borrow_mut();
            if inner.session_gen == sgen && inner.ws_epoch == epoch {
              inner.ws_handle.take()
            } else {
              None
            }
          };
          if let Some(ws) = to_close {
            ws.close();
          }
        }
        SyncEffect::SendWsJson { epoch, payload } => {
          let handle = {
            let inner = self.inner.borrow();
            if inner.session_gen == sgen && inner.ws_epoch == epoch {
              inner.ws_handle.clone()
            } else {
              None
            }
          };
          if let Some(ws) = handle {
            let _ = ws.send_text(payload);
          }
        }
        SyncEffect::ScheduleTimer {
          kind,
          delay_ms,
          epoch,
        } => {
          let tgen = {
            let mut inner = self.inner.borrow_mut();
            if inner.session_gen != sgen {
              return;
            }
            let entry = inner.timer_gens.entry(kind).or_insert(0);
            *entry = entry.wrapping_add(1);
            *entry
          };
          let ctrl = self.clone();
          self.owner.run(move || {
            spawn(async move {
              timer(Duration::from_millis(delay_ms)).await;
              let still_valid = {
                let inner = ctrl.inner.borrow();
                inner.session_gen == sgen && inner.timer_gens.get(&kind).copied() == Some(tgen)
              };
              if still_valid {
                ctrl.dispatch_engine_event(
                  sgen,
                  SyncEvent::Tick {
                    now_ms: now_ms(),
                    timer_kind: kind,
                    epoch,
                  },
                );
              }
            });
          });
        }
        SyncEffect::CancelTimer { kind } => {
          let mut inner = self.inner.borrow_mut();
          if inner.session_gen == sgen {
            let entry = inner.timer_gens.entry(kind).or_insert(0);
            *entry = entry.wrapping_add(1);
          }
        }
        SyncEffect::Ready { .. } => {
          let loaded = {
            let mut inner = self.inner.borrow_mut();
            if inner.session_gen != sgen {
              return;
            }
            let state = inner
              .engine
              .as_ref()
              .and_then(SyncEngine::doc)
              .map(|d| d.encode_state());
            let cid = inner.client_id;
            let doc_id = inner.target.as_ref().map(|t| t.document_id);
            inner.ready = state.is_some();
            state.map(|s| (s, cid, doc_id))
          };
          if let Some((state, cid, doc_id)) = loaded
            && self.show_synced(&state, cid)
            && let Some(did) = doc_id
          {
            self.doc_loading.set(false);
            self.doc_load_error.set(None);
            let md = self.bridge.export_markdown();
            if let Some(orig) = self
              .inner
              .borrow()
              .target
              .as_ref()
              .map(|t| t.cache_origin.clone())
            {
              cloud_sync::remember_cloud_markdown(&orig, did, &md);
            }
            self.docs_store.borrow_mut().insert(did, md);
            self.replay_left();
            self.update_badge(
              self.sync_phase.get_untracked(),
              self.presence_users.get_untracked().len(),
            );
          }
        }
        SyncEffect::RemoteBlocksChanged { .. } => {
          // If `bridge` somehow lost its CRDT lineage (`!is_crdt_synced`), hydrate
          // cleanly from the engine's full state instead of applying an incremental
          // diff onto an unrelated synthetic `MicaDoc` (which duplicates blocks).
          if !self.bridge.is_crdt_synced() {
            let full = {
              let inner = self.inner.borrow();
              if inner.session_gen != sgen || !inner.ready {
                return;
              }
              let doc_id = inner.target.as_ref().map(|t| t.document_id);
              let cid = inner.client_id;
              inner
                .engine
                .as_ref()
                .and_then(SyncEngine::doc)
                .map(|d| (d.encode_state(), cid, doc_id))
            };
            if let Some((state, cid, doc_id)) = full
              && self.show_synced(&state, cid)
              && let Some(did) = doc_id
            {
              self
                .docs_store
                .borrow_mut()
                .insert(did, self.bridge.export_markdown());
            }
            continue;
          }
          let bridge_sv = self.bridge.state_vector();
          let remote_diff = {
            let inner = self.inner.borrow();
            if inner.session_gen != sgen || !inner.ready {
              return;
            }
            let doc_id = inner.target.as_ref().map(|t| t.document_id);
            let diff = inner
              .engine
              .as_ref()
              .and_then(SyncEngine::doc)
              .and_then(|d| d.encode_diff(&bridge_sv).ok())
              .filter(|d| !is_empty_yrs_update(d));
            diff.map(|d| (d, doc_id))
          };
          if let Some((diff, doc_id)) = remote_diff
            && self.bridge.apply_remote_update(&diff).is_ok()
            && let Some(did) = doc_id
          {
            let md = self.bridge.export_markdown();
            if let Some(orig) = self
              .inner
              .borrow()
              .target
              .as_ref()
              .map(|t| t.cache_origin.clone())
            {
              cloud_sync::remember_cloud_markdown(&orig, did, &md);
            }
            self.docs_store.borrow_mut().insert(did, md);
          }
        }
        SyncEffect::SyncPhaseChanged(phase) => {
          let peer_count = self.presence_users.get_untracked().len();
          self.show_phase(phase, peer_count);
        }
        SyncEffect::PresenceChanged(users) => {
          let peer_count = users.len();
          self.presence_users.set(users);
          self.update_badge(self.sync_phase.get_untracked(), peer_count);
        }
        SyncEffect::Fault { reason, .. } if reason == "push_too_large" => {
          self.show_unsynced(t!("一次编辑的内容太大").into());
        }
        SyncEffect::Fault { reason, count } => {
          self.cloud_status.set(tf!(
            "实时同步告警（{reason} #{count}），正在自动恢复…",
            "Sync problem ({reason} #{count}). Recovering…"
          ));
        }
        SyncEffect::MirrorIdb(ops) => {
          #[cfg(target_arch = "wasm32")]
          self.enqueue_idb_mirror_ops(sgen, ops);
          #[cfg(not(target_arch = "wasm32"))]
          {
            let _ = ops;
          }
        }
        SyncEffect::ServerConnected => {}
        SyncEffect::AcceptedSeq(seq) => {
          {
            let mut inner = self.inner.borrow_mut();
            if inner.session_gen != sgen {
              return;
            }
            let next = inner.confirmed_seq.map_or(seq, |prev| prev.max(seq));
            inner.confirmed_seq = Some(next);
            inner.confirmed_at_hms = Some(chrono::Local::now().format("%H:%M:%S").to_string());
          }
          let peer_count = self.presence_users.get_untracked().len();
          self.update_badge(self.sync_phase.get_untracked(), peer_count);
        }
      }
    }
    self.forget_confirmed();
  }

  #[cfg(target_arch = "wasm32")]
  fn enqueue_idb_mirror_ops(&self, sgen: u64, ops: Vec<IdbMirrorOp>) {
    if ops.is_empty() {
      return;
    }
    let should_start = {
      let mut inner = self.inner.borrow_mut();
      if inner.session_gen != sgen {
        return;
      }
      inner.idb_pending.extend(ops);
      if inner.idb_flushing {
        false
      } else {
        inner.idb_flushing = true;
        true
      }
    };
    if !should_start {
      return;
    }

    let ctrl = self.clone();
    self.owner.run(move || {
      spawn(async move {
        loop {
          let next_batch = {
            let mut inner = ctrl.inner.borrow_mut();
            if inner.session_gen != sgen {
              inner.idb_flushing = false;
              return;
            }
            if inner.idb_pending.is_empty() {
              inner.idb_flushing = false;
              return;
            }
            let Some(target) = inner.target.as_ref() else {
              inner.idb_pending.clear();
              inner.idb_flushing = false;
              return;
            };
            let cache_origin = target.cache_origin.clone();
            let doc_key = target.document_id.to_string();
            let batch: Vec<IdbMirrorOp> = inner.idb_pending.drain(..).collect();
            (cache_origin, doc_key, batch)
          };

          let (cache_origin, doc_key, batch) = next_batch;
          if crate::web_idb::commit_mirror_ops(&cache_origin, &doc_key, batch)
            .await
            .is_err()
          {
            ctrl.dispatch_engine_event(sgen, SyncEvent::MirrorWriteFailed);
          }
        }
      });
    });
  }

  fn open_socket(&self, sgen: u64, epoch: u64) {
    let (target, url) = {
      let inner = self.inner.borrow();
      if inner.session_gen != sgen {
        return;
      }
      (inner.target.clone(), inner.socket_url())
    };
    let (Some(target), Some(url)) = (target, url) else {
      return;
    };
    let handshake = self.cloud_connector.borrow().clone();
    let (handle, mut rx) = ws_transport::connect(&url, handshake.access_token());

    let prev = {
      let mut inner = self.inner.borrow_mut();
      if inner.session_gen != sgen {
        handle.close();
        return;
      }
      inner.ws_epoch = epoch;
      inner.ws_handle.replace(handle)
    };
    if let Some(old) = prev {
      old.close();
    }

    let ctrl = self.clone();
    self.owner.run(move || {
      spawn(async move {
        let mut closed_reported = false;
        while let Some(ev) = rx.recv().await {
          let still_owner = {
            let inner = ctrl.inner.borrow();
            inner.session_gen == sgen && inner.ws_epoch == epoch
          };
          if !still_owner {
            return;
          }
          let is_unauth = ev.requires_session_refresh();
          let is_e2ee = ctrl.inner.borrow().e2ee_engine.is_some();
          if is_e2ee {
            match ev {
              WsEvent::Opened => {
                let effects = {
                  let mut inner = ctrl.inner.borrow_mut();
                  if inner.session_gen != sgen || inner.ws_epoch != epoch {
                    return;
                  }
                  inner.e2ee_reconnect_attempt = 0;
                  inner
                    .e2ee_engine
                    .as_mut()
                    .map(E2eeSyncEngine::on_connected)
                    .unwrap_or_default()
                };
                ctrl.apply_e2ee_effects(sgen, epoch, effects);
              }
              WsEvent::Text(json) => {
                let res = {
                  let mut inner = ctrl.inner.borrow_mut();
                  if inner.session_gen != sgen || inner.ws_epoch != epoch {
                    return;
                  }
                  inner
                    .e2ee_engine
                    .as_mut()
                    .map(|e| e.on_server_frame(&json, now_ms()))
                };
                match res {
                  Some(Ok(effects)) => ctrl.apply_e2ee_effects(sgen, epoch, effects),
                  Some(Err(err)) => {
                    ctrl.cloud_status.set(tf!(
                      "加密同步帧解析异常：{err}",
                      "Could not read an encrypted sync message: {err}"
                    ));
                  }
                  None => {}
                }
              }
              WsEvent::Closed(_, _) | WsEvent::Error(_) => {
                closed_reported = true;
                ctrl.handle_e2ee_disconnect(
                  sgen,
                  epoch,
                  is_unauth,
                  target.server_url.clone(),
                  handshake.clone(),
                );
                break;
              }
            }
            continue;
          }
          match ev {
            WsEvent::Opened => {
              ctrl.dispatch_engine_event(sgen, SyncEvent::SocketOpened { epoch });
            }
            WsEvent::Text(json) => {
              ctrl.dispatch_engine_event(sgen, SyncEvent::SocketFrame { epoch, json });
            }
            WsEvent::Closed(_, reason) | WsEvent::Error(reason) => {
              closed_reported = true;
              ctrl.dispatch_engine_event(sgen, SyncEvent::SocketClosed { epoch, reason });
              if is_unauth {
                ctrl.refresh_after_ws_unauthorized(
                  sgen,
                  target.server_url.clone(),
                  handshake.clone(),
                );
              }
              break;
            }
          }
        }
        if !closed_reported {
          let (still_owner, is_e2ee) = {
            let inner = ctrl.inner.borrow();
            (
              inner.session_gen == sgen && inner.ws_epoch == epoch,
              inner.e2ee_engine.is_some(),
            )
          };
          if still_owner {
            if is_e2ee {
              ctrl.handle_e2ee_disconnect(
                sgen,
                epoch,
                false,
                target.server_url.clone(),
                handshake.clone(),
              );
            } else {
              ctrl.dispatch_engine_event(
                sgen,
                SyncEvent::SocketClosed {
                  epoch,
                  reason: "socket_eof".to_string(),
                },
              );
            }
          }
        }
      });
    });
  }

  fn handle_e2ee_disconnect(
    &self,
    sgen: u64,
    epoch: u64,
    is_unauth: bool,
    server_url: String,
    handshake: CloudConnector,
  ) {
    let (effects, next_delay_ms) = {
      let mut inner = self.inner.borrow_mut();
      if inner.session_gen != sgen || inner.ws_epoch != epoch {
        return;
      }
      let attempt = inner.e2ee_reconnect_attempt;
      inner.e2ee_reconnect_attempt = attempt.saturating_add(1);
      let delay = reconnect_backoff_ms(attempt);
      let effects = inner
        .e2ee_engine
        .as_mut()
        .map(E2eeSyncEngine::on_disconnected)
        .unwrap_or_default();
      (effects, delay)
    };
    self.apply_e2ee_effects(sgen, epoch, effects);
    if is_unauth {
      self.refresh_after_ws_unauthorized(sgen, server_url, handshake);
    }
    let ctrl = self.clone();
    let next_epoch = epoch.wrapping_add(1).max(1);
    self.owner.run(move || {
      spawn(async move {
        timer(Duration::from_millis(next_delay_ms)).await;
        let still_owner = {
          let inner = ctrl.inner.borrow();
          inner.session_gen == sgen && inner.ws_epoch == epoch && inner.e2ee_engine.is_some()
        };
        if still_owner {
          ctrl.open_socket(sgen, next_epoch);
        }
      });
    });
  }

  fn apply_e2ee_effects(&self, sgen: u64, epoch: u64, effects: Vec<E2eeSyncEffect>) {
    for effect in effects {
      if self.inner.borrow().session_gen != sgen {
        return;
      }
      match effect {
        E2eeSyncEffect::SendFrame(payload) => {
          let handle = {
            let inner = self.inner.borrow();
            if inner.session_gen == sgen && inner.ws_epoch == epoch {
              inner.ws_handle.clone()
            } else {
              None
            }
          };
          if let Some(ws) = handle {
            let _ = ws.send_text(payload);
          }
        }
        E2eeSyncEffect::PersistLocalCiphertext { doc_id, envelope } => {
          let cache_origin = self
            .inner
            .borrow()
            .target
            .as_ref()
            .map(|t| t.cache_origin.clone());
          if let Some(orig) = cache_origin {
            let _ = mica_client::E2eeVaultBridge::save_raw_doc_envelope(
              &self.vault,
              &orig,
              doc_id,
              &envelope,
            );
          }
        }
        E2eeSyncEffect::DocumentChanged => {
          self.sync_e2ee_engine_to_bridge(sgen, false);
        }
        E2eeSyncEffect::StatusChanged(phase) => {
          if phase == SyncPhase::Synced {
            self.sync_e2ee_engine_to_bridge(sgen, true);
          }
          self.show_phase(phase, 0);
        }
        E2eeSyncEffect::CompactionHalted { reason } => {
          self.cloud_status.set(tf!(
            "端到端加密压实已暂停：{reason}",
            "Encrypted compaction is paused: {reason}"
          ));
        }
        E2eeSyncEffect::ServerRefused { code, message } => {
          self.cloud_status.set(tf!(
            "云端未接受加密同步（{code}）：{message}",
            "The cloud didn't accept the encrypted sync ({code}): {message}"
          ));
          let queued = |e: &E2eeSyncEngine| e.pending_count() > 0;
          if self.inner.borrow().e2ee_engine.as_ref().is_some_and(queued) {
            self.show_unsynced(message);
          }
        }
        E2eeSyncEffect::KeyRequired { epoch: needed } => {
          let Some((cache_origin, ws_id)) = self
            .inner
            .borrow()
            .target
            .as_ref()
            .map(|t| (t.cache_origin.clone(), t.workspace_id))
          else {
            continue;
          };
          // Rotating on this device installs the new key in the key manager
          // while the page is open; only ask the server when it is not there.
          let held = self.e2ee_state.as_ref().is_some_and(|e2ee| {
            e2ee
              .key_manager
              .get_key_for_epoch(&cache_origin, ws_id, needed)
              .is_some()
          });
          if held {
            self.install_e2ee_keys(&cache_origin, ws_id);
          } else if let Some(cb) = self.on_e2ee_key_required.borrow().clone() {
            cb(cache_origin, ws_id, needed);
          }
        }
      }
    }
    self.maybe_schedule_e2ee_compaction_timer(sgen, epoch);
    self.forget_confirmed();
  }

  fn sync_e2ee_engine_to_bridge(&self, sgen: u64, mark_ready_if_empty: bool) {
    let needs_full = !self.bridge.is_crdt_synced() || !self.inner.borrow().ready;
    if needs_full {
      let full = {
        let mut inner = self.inner.borrow_mut();
        if inner.session_gen != sgen {
          return;
        }
        let doc_id = inner.target.as_ref().map(|t| t.document_id);
        let cid = inner.client_id;
        let state = inner.e2ee_engine.as_ref().map(|e| e.doc().encode_state());
        if state.is_some() {
          inner.ready = true;
        }
        state.map(|s| (s, cid, doc_id))
      };
      if let Some((state, cid, doc_id)) = full
        && self.show_synced(&state, cid)
        && let Some(did) = doc_id
      {
        self.doc_loading.set(false);
        self.doc_load_error.set(None);
        self
          .docs_store
          .borrow_mut()
          .insert(did, self.bridge.export_markdown());
      } else if mark_ready_if_empty {
        self.doc_loading.set(false);
        self.doc_load_error.set(None);
      }
      return;
    }

    let bridge_sv = self.bridge.state_vector();
    let remote_diff = {
      let inner = self.inner.borrow();
      if inner.session_gen != sgen || !inner.ready {
        return;
      }
      let doc_id = inner.target.as_ref().map(|t| t.document_id);
      let diff = inner
        .e2ee_engine
        .as_ref()
        .and_then(|e| e.doc().encode_diff(&bridge_sv).ok())
        .filter(|d| !is_empty_yrs_update(d));
      diff.map(|d| (d, doc_id))
    };
    if let Some((diff, doc_id)) = remote_diff
      && self.bridge.apply_remote_update(&diff).is_ok()
      && let Some(did) = doc_id
    {
      self
        .docs_store
        .borrow_mut()
        .insert(did, self.bridge.export_markdown());
    }
  }

  fn maybe_schedule_e2ee_compaction_timer(&self, sgen: u64, epoch: u64) {
    let delay_and_gen = {
      let mut inner = self.inner.borrow_mut();
      if inner.session_gen != sgen || inner.ws_epoch != epoch {
        return;
      }
      let run_at = match inner
        .e2ee_engine
        .as_ref()
        .map(E2eeSyncEngine::compaction_state)
      {
        Some(E2eeCompactionState::Scheduled { run_at_ms }) => *run_at_ms,
        _ => return,
      };
      inner.e2ee_compact_timer_gen = inner.e2ee_compact_timer_gen.wrapping_add(1);
      let cgen = inner.e2ee_compact_timer_gen;
      let delay = run_at.saturating_sub(now_ms()).max(50);
      Some((delay, cgen))
    };
    let Some((delay_ms, cgen)) = delay_and_gen else {
      return;
    };
    let ctrl = self.clone();
    self.owner.run(move || {
      spawn(async move {
        timer(Duration::from_millis(delay_ms)).await;
        let effects = {
          let mut inner = ctrl.inner.borrow_mut();
          if inner.session_gen != sgen
            || inner.ws_epoch != epoch
            || inner.e2ee_compact_timer_gen != cgen
          {
            return;
          }
          inner
            .e2ee_engine
            .as_mut()
            .and_then(|e| e.tick_compaction(now_ms()).ok())
            .unwrap_or_default()
        };
        if !effects.is_empty() {
          ctrl.apply_e2ee_effects(sgen, epoch, effects);
        }
      });
    });
  }

  fn refresh_after_ws_unauthorized(
    &self,
    sgen: u64,
    server_url: String,
    handshake: CloudConnector,
  ) {
    let ctrl = self.clone();
    self.owner.run(move || {
      spawn(async move {
        if !handshake_needs_refresh(&handshake, &ctrl.cloud_connector.borrow()) {
          return;
        }
        let res = cloud_sync::refresh_shared_connector(&ctrl.cloud_connector).await;
        if ctrl.inner.borrow().session_gen != sgen
          || !handshake.same_session(&ctrl.cloud_connector.borrow())
        {
          return;
        }
        match res {
          Ok(_) => {
            // Reconnect immediately with the freshly rotated Bearer token
            // instead of stalling on the exponential reconnect backoff timer.
            let reconnect_action = {
              let mut inner = ctrl.inner.borrow_mut();
              if inner.session_gen != sgen {
                None
              } else if inner.e2ee_engine.is_some() {
                inner.e2ee_reconnect_attempt = 0;
                let next_epoch = inner.ws_epoch.wrapping_add(1).max(1);
                Some((true, next_epoch))
              } else if inner.engine.is_some() {
                let entry = inner.timer_gens.entry(TimerKind::Reconnect).or_insert(0);
                *entry = entry.wrapping_add(1);
                Some((false, inner.ws_epoch))
              } else {
                None
              }
            };
            match reconnect_action {
              Some((true, next_epoch)) => ctrl.open_socket(sgen, next_epoch),
              Some((false, ws_epoch)) => ctrl.dispatch_engine_event(
                sgen,
                SyncEvent::Tick {
                  now_ms: now_ms(),
                  timer_kind: TimerKind::Reconnect,
                  epoch: ws_epoch,
                },
              ),
              None => {}
            }
          }
          Err(err) => {
            if cloud_sync::is_session_expired_error(&err)
              && let Some(cb) = ctrl.on_session_expired.borrow().clone()
            {
              cb(server_url);
            }
          }
        }
      });
    });
  }

  fn show_phase(&self, phase: SyncPhase, peer_count: usize) {
    let (unsynced, unqueued) = {
      let mut inner = self.inner.borrow_mut();
      let unqueued = inner.pending_diffs.len();
      if phase == SyncPhase::Synced && unqueued == 0 {
        inner.unsynced = None;
      }
      (inner.unsynced.is_some(), unqueued)
    };
    let shown = if unsynced {
      SyncPhase::Offline
    } else if phase == SyncPhase::Synced && unqueued > 0 {
      // Truth invariant: never display Synced while coalesced local diffs have
      // not even been handed to the sync engine yet.
      SyncPhase::Syncing
    } else {
      phase
    };
    let was = self.sync_phase.get_untracked();
    self.sync_phase.set(shown);
    self.update_badge(shown, peer_count);
    if shown == SyncPhase::Synced && was != SyncPhase::Synced {
      let origin = self.inner.borrow().page_id().map(|page| page.origin);
      self.send_unconfirmed(origin);
    }
  }

  fn show_unsynced(&self, reason: String) {
    self.inner.borrow_mut().unsynced = Some(reason);
    self.show_phase(SyncPhase::Offline, 0);
  }

  /// The badge is built when sync state changes, so a language switch rebuilds it.
  pub(crate) fn follow_language(&self, locale_zh: Signal<bool>) {
    let ctrl = self.clone();
    nsh_core::prelude::effect(move || {
      locale_zh.get();
      if !ctrl.sync_badge.get_untracked().is_empty() {
        ctrl.update_badge(
          ctrl.sync_phase.get_untracked(),
          ctrl.presence_users.get_untracked().len(),
        );
      }
    });
  }

  fn update_badge(&self, phase: SyncPhase, peer_count: usize) {
    let label = {
      let inner = self.inner.borrow();
      let pending = if phase == SyncPhase::Synced {
        inner.pending_diffs.len()
      } else {
        inner.pending_local_count()
      };
      format_sync_receipt_badge(
        inner.e2ee_engine.is_some(),
        phase,
        peer_count,
        pending,
        inner.confirmed_seq,
        inner.confirmed_at_hms.as_deref(),
        inner.unsynced.as_deref(),
      )
    };
    if self.sync_badge.get_untracked() != label {
      self.sync_badge.set(label);
    }
  }
}

/// Pure per-page sync receipt formatter.
///
/// Guarantees that "云端已确认" is NEVER claimed while local unacked edits
/// remain (`pending_local > 0`), while the link is offline, or while an edit is
/// blocked (`unsynced_reason.is_some()`).
pub(crate) fn format_sync_receipt_badge(
  is_e2ee: bool,
  phase: SyncPhase,
  peer_count: usize,
  pending_local: usize,
  confirmed_seq: Option<i64>,
  confirmed_at_hms: Option<&str>,
  unsynced_reason: Option<&str>,
) -> String {
  if let Some(reason) = unsynced_reason {
    return tf!(
      "有改动没有同步，只保存在本机：{reason}",
      "Some changes are not synced and exist only on this device: {reason}"
    );
  }
  let effective_phase = if phase == SyncPhase::Synced && pending_local > 0 {
    SyncPhase::Syncing
  } else {
    phase
  };
  let mut label = match (is_e2ee, effective_phase) {
    (true, SyncPhase::Offline) if pending_local > 0 => {
      tf!(
        "🔒 已存本机 · {pending_local} 条密文改动待同步",
        "🔒 Saved on this device · {pending_local} encrypted changes to sync"
      )
    }
    (false, SyncPhase::Offline) if pending_local > 0 => {
      tf!(
        "已存本机 · {pending_local} 条改动待同步",
        "Saved on this device · {pending_local} changes to sync"
      )
    }
    (true, SyncPhase::Offline) => t!("🔒 离线密文缓存").to_string(),
    (false, SyncPhase::Offline) => t!("离线缓存").to_string(),
    (true, SyncPhase::Syncing) if pending_local > 0 => {
      tf!(
        "🔒 加密同步中（{pending_local} 条待确认）…",
        "🔒 Syncing encrypted ({pending_local} to confirm)…"
      )
    }
    (false, SyncPhase::Syncing) if pending_local > 0 => {
      tf!(
        "正在同步（{pending_local} 条待确认）…",
        "Syncing ({pending_local} to confirm)…"
      )
    }
    (true, SyncPhase::Syncing) => t!("🔒 加密同步中…").to_string(),
    (false, SyncPhase::Syncing) => t!("正在同步…").to_string(),
    (true, SyncPhase::Synced) => t!("🔒 已加密同步").to_string(),
    (false, SyncPhase::Synced) => t!("已实时同步").to_string(),
  };
  if effective_phase == SyncPhase::Synced
    && let Some(seq) = confirmed_seq
  {
    if let Some(hms) = confirmed_at_hms.filter(|s| !s.is_empty()) {
      label.push_str(&tf!(
        " · 云端已确认 #{seq} ({hms})",
        " · cloud confirmed #{seq} ({hms})"
      ));
    } else {
      label.push_str(&tf!(" · 云端已确认 #{seq}", " · cloud confirmed #{seq}"));
    }
  }
  if peer_count > 0 {
    label.push_str(&tf!(" · {} 人在线", " · {} online", peer_count + 1));
  }
  label
}

// ── Sidebar live views-change watcher (/ws/workspaces/{ws}/views) ────────────

#[derive(Default)]
struct ViewsWatcherInner {
  watcher_gen: u64,
  debounce_gen: u64,
  active: Option<(String, String, Uuid)>,
  ws_handle: Option<WsHandle>,
  reconnect_attempt: u32,
}

type ViewsChangedCallback = Rc<dyn Fn(String, String, Uuid)>;

/// Watches `GET /ws/workspaces/{workspace_id}/views` for `{"type":"views_changed"}`
/// notifications from other devices, CLI, or MCP and triggers a debounced tree refresh.
#[derive(Clone)]
pub(crate) struct ViewsWsWatcher {
  owner: Owner,
  inner: Rc<RefCell<ViewsWatcherInner>>,
  cloud_connector: Rc<RefCell<CloudConnector>>,

  on_views_changed: Rc<RefCell<Option<ViewsChangedCallback>>>,
  on_session_expired: Rc<RefCell<Option<SessionExpiredCallback>>>,
}

impl ViewsWsWatcher {
  pub(crate) fn new(cloud_connector: Rc<RefCell<CloudConnector>>) -> Self {
    Self {
      owner: Owner::current(),
      inner: Rc::new(RefCell::new(ViewsWatcherInner::default())),
      cloud_connector,

      on_views_changed: Rc::new(RefCell::new(None)),
      on_session_expired: Rc::new(RefCell::new(None)),
    }
  }

  pub(crate) fn set_on_views_changed(&self, cb: Rc<dyn Fn(String, String, Uuid)>) {
    *self.on_views_changed.borrow_mut() = Some(cb);
  }

  pub(crate) fn set_on_session_expired(&self, cb: SessionExpiredCallback) {
    *self.on_session_expired.borrow_mut() = Some(cb);
  }

  /// Start watching `(server_url, cache_origin, ws_id)`. No-op if already watching.
  pub(crate) fn watch(&self, server_url: String, cache_origin: String, ws_id: Uuid) {
    if ws_id.is_nil() {
      self.stop();
      return;
    }
    if self
      .inner
      .borrow()
      .active
      .as_ref()
      .is_some_and(|(s, c, id)| s == &server_url && c == &cache_origin && *id == ws_id)
    {
      return;
    }
    self.stop();
    let sgen = {
      let mut inner = self.inner.borrow_mut();
      inner.watcher_gen = inner.watcher_gen.wrapping_add(1);
      inner.active = Some((server_url.clone(), cache_origin.clone(), ws_id));
      inner.reconnect_attempt = 0;
      inner.watcher_gen
    };
    self.connect_once(sgen, server_url, cache_origin, ws_id);
  }

  /// Stop watching and close any active views WebSocket.
  pub(crate) fn stop(&self) {
    let old_ws = {
      let mut inner = self.inner.borrow_mut();
      inner.watcher_gen = inner.watcher_gen.wrapping_add(1);
      inner.debounce_gen = inner.debounce_gen.wrapping_add(1);
      inner.active = None;
      inner.reconnect_attempt = 0;
      inner.ws_handle.take()
    };
    if let Some(ws) = old_ws {
      ws.close();
    }
  }

  fn connect_once(&self, sgen: u64, server_url: String, cache_origin: String, ws_id: Uuid) {
    let url = ws_transport::views_ws_url(&server_url, ws_id);
    let handshake = self.cloud_connector.borrow().clone();
    let (handle, mut rx) = ws_transport::connect(&url, handshake.access_token());

    let prev = {
      let mut inner = self.inner.borrow_mut();
      if inner.watcher_gen != sgen {
        handle.close();
        return;
      }
      inner.ws_handle.replace(handle)
    };
    if let Some(old) = prev {
      old.close();
    }

    let watcher = self.clone();
    self.owner.run(move || {
      spawn(async move {
        let mut saw_unauthorized = false;
        while let Some(ev) = rx.recv().await {
          if watcher.inner.borrow().watcher_gen != sgen {
            return;
          }
          match ev {
            WsEvent::Opened => {
              watcher.inner.borrow_mut().reconnect_attempt = 0;
              // Nobody told us about the changes made before we were listening: since the
              // list was read, or while the connection was down.
              watcher.schedule_refresh(sgen, server_url.clone(), cache_origin.clone(), ws_id);
            }
            WsEvent::Text(raw) => {
              if is_views_changed_frame(&raw) {
                watcher.schedule_refresh(sgen, server_url.clone(), cache_origin.clone(), ws_id);
              }
            }
            WsEvent::Closed(..) | WsEvent::Error(_) => {
              saw_unauthorized = ev.requires_session_refresh();
              break;
            }
          }
        }

        if watcher.inner.borrow().watcher_gen != sgen {
          return;
        }
        if saw_unauthorized
          && handshake_needs_refresh(&handshake, &watcher.cloud_connector.borrow())
        {
          let res = cloud_sync::refresh_shared_connector(&watcher.cloud_connector).await;
          if watcher.inner.borrow().watcher_gen != sgen
            || !handshake.same_session(&watcher.cloud_connector.borrow())
          {
            return;
          }
          if let Err(err) = res
            && cloud_sync::is_session_expired_error(&err)
          {
            if let Some(cb) = watcher.on_session_expired.borrow().clone() {
              cb(server_url);
            }
            return;
          }
        }
        let delay_ms = {
          let mut inner = watcher.inner.borrow_mut();
          let d = reconnect_backoff_ms(inner.reconnect_attempt);
          inner.reconnect_attempt = inner.reconnect_attempt.saturating_add(1);
          d
        };
        timer(Duration::from_millis(delay_ms)).await;
        if watcher.inner.borrow().watcher_gen == sgen {
          watcher.connect_once(sgen, server_url, cache_origin, ws_id);
        }
      });
    });
  }

  fn schedule_refresh(&self, sgen: u64, server_url: String, cache_origin: String, ws_id: Uuid) {
    let dgen = {
      let mut inner = self.inner.borrow_mut();
      if inner.watcher_gen != sgen {
        return;
      }
      inner.debounce_gen = inner.debounce_gen.wrapping_add(1);
      inner.debounce_gen
    };
    let watcher = self.clone();
    self.owner.run(move || {
      spawn(async move {
        timer(Duration::from_millis(VIEWS_REFRESH_DEBOUNCE_MS)).await;
        let still_valid = {
          let inner = watcher.inner.borrow();
          inner.watcher_gen == sgen && inner.debounce_gen == dgen
        };
        if !still_valid {
          return;
        }
        let cb = watcher.on_views_changed.borrow().clone();
        if let Some(cb) = cb {
          cb(server_url, cache_origin, ws_id);
        }
      });
    });
  }
}

fn is_views_changed_frame(raw: &str) -> bool {
  serde_json::from_str::<serde_json::Value>(raw)
    .ok()
    .and_then(|v| {
      v.get("type")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
    })
    .is_some_and(|t| t == "views_changed")
}

#[cfg(test)]
mod tests {
  use super::*;
  use mica_core::{Block, MicaDoc};
  use mica_editor::{DocPosition, DocSelection, EditorCommand};

  fn with_runtime(f: impl FnOnce()) {
    let rt = nsh_core::element::Runtime::default();
    let _g = rt.enter();
    f();
  }

  #[test]
  fn views_changed_frame_parser_matches_only_views_changed() {
    assert!(is_views_changed_frame(r#"{"type":"views_changed"}"#));
    assert!(!is_views_changed_frame(r#"{"type":"pong"}"#));
    assert!(!is_views_changed_frame("not-json"));
  }

  fn type_at(bridge: &MicaDocumentBridge, block: usize, offset: u32, text: &str) {
    let at = DocPosition::new(block, offset);
    bridge.dispatch(EditorCommand::SetSelection {
      selection: Some(DocSelection::from_positions(at, at)),
    });
    bridge.dispatch(EditorCommand::InsertText { text: text.into() });
  }

  fn collect_diffs(bridge: &MicaDocumentBridge) -> Rc<RefCell<Vec<Vec<u8>>>> {
    let diffs: Rc<RefCell<Vec<Vec<u8>>>> = Rc::default();
    let sent = diffs.clone();
    bridge.set_on_crdt_diff(Rc::new(move |d| sent.borrow_mut().push(d)));
    diffs
  }

  /// The server's document after it received `diffs`.
  fn received(state: &[u8], diffs: &RefCell<Vec<Vec<u8>>>) -> String {
    let mut doc = MicaDoc::from_update(state).unwrap();
    for diff in diffs.borrow().iter() {
      doc.apply_update(diff).unwrap();
    }
    assert!(!doc.has_pending_updates());
    mica_client::doc_markdown::markdown_from_doc(&doc)
  }

  #[test]
  fn regression_typing_before_the_synced_document_arrives_is_kept_and_sent() {
    with_runtime(|| {
      let block = |id: &str, text: &str| Block::new(id, "paragraph").with_text(text);
      // Another device changed the last paragraph; Markdown drops the empty one.
      let state = MicaDoc::from_blocks_with_client_id(
        "root",
        &[
          Block::new("root", "page")
            .with_children(["a", "b", "gap", "c"].map(String::from).to_vec()),
          block("a", "alpha"),
          block("b", "beta"),
          block("gap", ""),
          block("c", "gamma, theirs"),
        ],
        Some(1),
      )
      .encode_state();
      let bridge = MicaDocumentBridge::from_markdown("");
      let diffs = collect_diffs(&bridge);
      bridge.load_markdown("alpha\n\nbeta\n\ngamma");
      type_at(&bridge, 1, 4, " mine");
      assert!(diffs.borrow().is_empty());

      bridge.load_crdt_doc(&state, Some(42)).unwrap();
      assert!(!bridge.has_pre_sync_edits());
      // The caret is still where the user types.
      bridge.dispatch(EditorCommand::InsertText { text: "!".into() });
      let md = received(&state, &diffs);
      assert!(md.contains("beta mine!"), "{md}");
      assert!(md.contains("gamma, theirs"), "{md}");
      assert_eq!(md.matches("alpha").count(), 1, "{md}");
      assert_eq!(md, bridge.export_markdown());
    });
  }

  #[test]
  fn regression_a_cell_typed_before_the_synced_document_arrives_is_kept_and_sent() {
    with_runtime(|| {
      let cached = "intro\n\n| a | b |\n| --- | --- |\n| one | two |";
      let theirs = cached.replace("two", "theirs");
      let state = mica_client::doc_markdown::doc_from_markdown(&theirs, Some(1)).encode_state();
      let bridge = MicaDocumentBridge::from_markdown("");
      let diffs = collect_diffs(&bridge);
      bridge.load_markdown(cached);
      bridge.table_op_live(
        1,
        mica_editor::TableOp::SetCell {
          row: 1,
          col: 0,
          cell: mica_editor::TableCell::plain("one mine"),
        },
      );
      bridge.load_crdt_doc(&state, Some(42)).unwrap();
      assert_eq!(received(&state, &diffs), theirs.replace("one", "one mine"));
    });
  }

  #[test]
  fn regression_typing_on_a_page_left_before_it_synced_is_handed_over() {
    use nsh_core::prelude::signal;

    with_runtime(|| {
      let bridge = MicaDocumentBridge::from_markdown("");
      let login = Rc::new(RefCell::new(CloudConnector::new(
        crate::net::CloudConfig::default(),
      )));
      let ctrl = DocSyncController::new(
        Rc::new(VaultStore::in_memory()),
        bridge.clone(),
        Rc::default(),
        login.clone(),
        signal(String::new()),
        signal(SyncPhase::Offline),
        signal(Vec::new()),
        signal(String::new()),
        signal(false),
        signal(None),
      );
      let sent: Rc<RefCell<Vec<(Uuid, PageEdit)>>> = Rc::default();
      let sink = sent.clone();
      ctrl.set_on_left_edit(Rc::new(move |_, _, doc, edit| {
        sink.borrow_mut().push((doc, edit));
        true
      }));
      let (ws, first, second) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
      // What `open_cloud_doc` does around its socket.
      let open = |doc: Uuid, md: &str| {
        bridge.load_markdown(md);
        ctrl.close();
        let mut inner = ctrl.inner.borrow_mut();
        inner.target = Some(ActiveTarget {
          server_url: "http://127.0.0.1:1".into(),
          cache_origin: "https://mica.example.test::u1".into(),
          workspace_id: ws,
          document_id: doc,
        });
        inner.opened_by = Some(login.borrow().clone());
      };

      open(first, "one");
      type_at(&bridge, 0, 3, " mine");
      assert_eq!(ctrl.pending_edits(), 1);
      open(second, "two");
      let (doc, edit) = sent.borrow_mut().pop().unwrap();
      assert_eq!((doc, edit.before.as_str()), (first, "one"));
      assert_eq!(edit.after.trim(), "one mine");
      open(first, "one mine");
      assert!(
        sent.borrow().is_empty(),
        "nothing was written on the second"
      );

      // Whoever signs in next does not send the last account's words.
      type_at(&bridge, 0, 0, "x");
      *login.borrow_mut() = CloudConnector::new(crate::net::CloudConfig::default());
      ctrl.close();
      open(second, "two");
      assert!(sent.borrow().is_empty());
      ctrl.close();
    });
  }

  #[test]
  fn two_editor_bridges_converge_concurrent_crdt_edits_via_diff() {
    with_runtime(|| {
      let base = MicaDoc::from_blocks_with_client_id(
        "root",
        &[
          Block::new("root", "page").with_children(vec!["b1".into(), "b2".into()]),
          Block::new("b1", "paragraph").with_text("Hello "),
          Block::new("b2", "paragraph").with_text("World "),
        ],
        Some(1),
      );
      let base_state = base.encode_state();

      // Peer A (client_id 10) and Peer B (client_id 20) both load server base.
      let bridge_a = MicaDocumentBridge::from_markdown("");
      let bridge_b = MicaDocumentBridge::from_markdown("");
      bridge_a.load_crdt_doc(&base_state, Some(10)).unwrap();
      bridge_b.load_crdt_doc(&base_state, Some(20)).unwrap();

      let diffs_a: Rc<RefCell<Vec<Vec<u8>>>> = Rc::new(RefCell::new(Vec::new()));
      let diffs_b: Rc<RefCell<Vec<Vec<u8>>>> = Rc::new(RefCell::new(Vec::new()));
      {
        let da = diffs_a.clone();
        bridge_a.set_on_crdt_diff(Rc::new(move |d| da.borrow_mut().push(d)));
        let db = diffs_b.clone();
        bridge_b.set_on_crdt_diff(Rc::new(move |d| db.borrow_mut().push(d)));
      }

      // Peer A appends to block 0 ("Hello ") -> "Hello Alice"
      let pos_a = DocPosition::new(0, 6);
      bridge_a.dispatch(EditorCommand::SetSelection {
        selection: Some(DocSelection::from_positions(pos_a, pos_a)),
      });
      bridge_a.dispatch(EditorCommand::InsertText {
        text: "Alice".into(),
      });

      // Peer B concurrently appends to block 1 ("World ") -> "World Bob"
      let pos_b = DocPosition::new(1, 6);
      bridge_b.dispatch(EditorCommand::SetSelection {
        selection: Some(DocSelection::from_positions(pos_b, pos_b)),
      });
      bridge_b.dispatch(EditorCommand::InsertText { text: "Bob".into() });

      assert_eq!(diffs_a.borrow().len(), 1);
      assert_eq!(diffs_b.borrow().len(), 1);

      // Cross-apply remote updates (must NOT echo back to on_crdt_diff!).
      let diff_from_a = diffs_a.borrow()[0].clone();
      let diff_from_b = diffs_b.borrow()[0].clone();
      bridge_b.reading_mode().set(true);
      bridge_b.apply_remote_update(&diff_from_a).unwrap();
      bridge_a.apply_remote_update(&diff_from_b).unwrap();

      assert_eq!(
        diffs_a.borrow().len(),
        1,
        "remote apply must not echo local CRDT diff"
      );
      assert_eq!(
        diffs_b.borrow().len(),
        1,
        "remote apply must not echo local CRDT diff"
      );

      let md_a = bridge_a.export_markdown();
      let md_b = bridge_b.export_markdown();
      assert_eq!(md_a, md_b);
      assert!(md_a.contains("Hello Alice"));
      assert!(md_a.contains("World Bob"));
    });
  }

  /// Regression for causal-gap data loss: a synthetic `from_markdown` / `load_markdown`
  /// session MUST NOT emit `on_crdt_diff` (its private `0..N` setup clocks are unknown to
  /// the server, so shipping clock `N+1..` parks all edits forever in `pending_updates`).
  /// Replaying pre-sync edits after `load_crdt_doc` must produce causally contiguous diffs
  /// that integrate on the server with `has_pending_updates() == false`.
  #[test]
  fn synthetic_markdown_session_suppresses_crdt_diff_until_load_crdt_doc_binds_lineage() {
    with_runtime(|| {
      let bridge = MicaDocumentBridge::from_markdown("");
      let diffs: Rc<RefCell<Vec<Vec<u8>>>> = Rc::new(RefCell::new(Vec::new()));
      {
        let d = diffs.clone();
        bridge.set_on_crdt_diff(Rc::new(move |bytes| d.borrow_mut().push(bytes)));
      }

      // 1. Editing before `load_crdt_doc` (synthetic Markdown session) must NOT emit CRDT diffs,
      //    and must flag `pre_sync_dirty` so edits are not lost when `Ready` arrives.
      assert!(!bridge.is_crdt_synced());
      bridge.dispatch(EditorCommand::InsertText {
        text: "Typed before sync ready".into(),
      });
      assert!(
        diffs.borrow().is_empty(),
        "synthetic from_markdown session must never emit orphan CRDT diffs"
      );
      assert!(bridge.has_pre_sync_edits());

      // 2. Hydrating an authoritative empty server doc binds CRDT lineage (`is_crdt_synced == true`).
      let mut server_doc = MicaDoc::from_blocks_with_client_id(
        "block_root",
        &[Block::new("block_root", "page")],
        Some(1),
      );
      bridge
        .load_crdt_doc(&server_doc.encode_state(), Some(42))
        .unwrap();
      assert!(bridge.is_crdt_synced());
      assert_eq!(bridge.export_markdown().trim(), "Typed before sync ready");

      // 3. Replaying content via `append_markdown_preserving_crdt` emits causally contiguous diffs
      //    that integrate cleanly into `server_doc` with ZERO pending updates!
      bridge.append_markdown_preserving_crdt("## PCIe-Switch\n\nRecovered notes");
      assert!(!diffs.borrow().is_empty());
      for update in diffs.borrow().iter() {
        server_doc.apply_update(update).unwrap();
      }
      assert!(
        !server_doc.has_pending_updates(),
        "every CRDT diff emitted after load_crdt_doc must integrate without causal gaps"
      );
      let server_texts: String = server_doc
        .to_blocks()
        .into_iter()
        .map(|b| b.text)
        .collect::<Vec<_>>()
        .join("\n");
      assert!(server_texts.contains("PCIe-Switch"));
      assert!(server_texts.contains("Recovered notes"));

      // 4. Calling `load_markdown` later drops CRDT sync flag again so it can never emit orphan diffs.
      bridge.load_markdown("detached local preview");
      assert!(!bridge.is_crdt_synced());
      let before_len = diffs.borrow().len();
      bridge.dispatch(EditorCommand::InsertText { text: "!".into() });
      assert_eq!(
        diffs.borrow().len(),
        before_len,
        "load_markdown must revoke CRDT diff emission"
      );
    });
  }

  #[test]
  fn open_cloud_doc_rehydrates_detached_bridge_and_preserves_caret_on_same_text() {
    use nsh_core::prelude::signal;
    with_runtime(|| {
      let vault = Rc::new(VaultStore::in_memory());
      let ws_id = Uuid::new_v4();
      let doc_id = Uuid::new_v4();
      let origin = "https://mica.example.test::u1".to_string();
      vault
        .save_markdown(&origin, doc_id, "测试你好")
        .expect("seed cached doc");

      let bridge = MicaDocumentBridge::from_markdown("测试你好");
      bridge.set_selection(DocSelection::caret(0, 4));
      let docs_store = Rc::new(RefCell::new(HashMap::new()));
      let connector = Rc::new(RefCell::new(CloudConnector::new(
        crate::net::CloudConfig::default(),
      )));
      let ctrl = DocSyncController::new(
        vault.clone(),
        bridge.clone(),
        docs_store,
        connector,
        signal(String::new()),
        signal(SyncPhase::Offline),
        signal(Vec::new()),
        signal(String::new()),
        signal(false),
        signal(None),
      );
      let diffs: Rc<RefCell<Vec<Vec<u8>>>> = Rc::new(RefCell::new(Vec::new()));
      {
        let d = diffs.clone();
        bridge.set_on_crdt_diff(Rc::new(move |bytes| d.borrow_mut().push(bytes)));
      }

      // Seed a live SyncEngine directly (without spawning a socket thread) and deliver Ready.
      let storage = vault.create_sync_storage(&origin, &doc_id.to_string());
      let mut engine = SyncEngine::new(
        SyncConfig {
          client_id: Some(42),
          self_name: Some("Tester".to_string()),
          document_id: Some(doc_id.to_string()),
          restore_unacked: Vec::new(),
        },
        Some(storage),
      );
      let ready_effects: Vec<SyncEffect> = engine
        .handle_event(SyncEvent::Connect)
        .into_iter()
        .filter(|e| !matches!(e, SyncEffect::OpenSocket { .. }))
        .collect();
      {
        let mut inner = ctrl.inner.borrow_mut();
        inner.session_gen = 1;
        inner.target = Some(ActiveTarget {
          server_url: "https://mica.example.test".to_string(),
          cache_origin: origin.clone(),
          workspace_id: ws_id,
          document_id: doc_id,
        });
        inner.client_id = Some(42);
        inner.engine = Some(engine);
      }
      ctrl.apply_effects(1, ready_effects);
      assert!(bridge.is_crdt_synced());
      assert_eq!(
        bridge.selection(),
        Some(DocSelection::caret(0, 4)),
        "hydrating identical CRDT content must not yank caret back to offset 0"
      );

      // If any path detaches `bridge` via `load_markdown`, calling `open_cloud_doc`
      // for the same active doc must self-heal `crdt_synced = true` immediately.
      bridge.load_markdown("测试你好");
      assert!(!bridge.is_crdt_synced());
      ctrl.open_cloud_doc(
        "https://mica.example.test".to_string(),
        origin,
        ws_id,
        doc_id,
        "Tester".to_string(),
      );
      assert!(
        bridge.is_crdt_synced(),
        "open_cloud_doc must re-hydrate a detached bridge on the active document"
      );

      // Typing after re-hydration emits live CRDT diffs cleanly.
      bridge.dispatch(EditorCommand::InsertText {
        text: "世界".to_string(),
      });
      assert!(!diffs.borrow().is_empty());
      ctrl.close();
    });
  }

  #[test]
  fn remote_blocks_changed_on_detached_bridge_hydrates_without_duplicating_blocks() {
    use nsh_core::prelude::signal;
    with_runtime(|| {
      let vault = Rc::new(VaultStore::in_memory());
      let ws_id = Uuid::new_v4();
      let doc_id = Uuid::new_v4();
      let origin = "https://mica.example.test::u1".to_string();
      vault
        .save_markdown(&origin, doc_id, "测试\n\n工作")
        .expect("seed cached doc");

      let bridge = MicaDocumentBridge::from_markdown("测试\n\n工作");
      let docs_store = Rc::new(RefCell::new(HashMap::new()));
      let connector = Rc::new(RefCell::new(CloudConnector::new(
        crate::net::CloudConfig::default(),
      )));
      let ctrl = DocSyncController::new(
        vault.clone(),
        bridge.clone(),
        docs_store,
        connector,
        signal(String::new()),
        signal(SyncPhase::Offline),
        signal(Vec::new()),
        signal(String::new()),
        signal(false),
        signal(None),
      );
      let storage = vault.create_sync_storage(&origin, &doc_id.to_string());
      let mut engine = SyncEngine::new(
        SyncConfig {
          client_id: Some(42),
          self_name: Some("Tester".to_string()),
          document_id: Some(doc_id.to_string()),
          restore_unacked: Vec::new(),
        },
        Some(storage),
      );
      let ready_effects: Vec<SyncEffect> = engine
        .handle_event(SyncEvent::Connect)
        .into_iter()
        .filter(|e| !matches!(e, SyncEffect::OpenSocket { .. }))
        .collect();
      {
        let mut inner = ctrl.inner.borrow_mut();
        inner.session_gen = 1;
        inner.target = Some(ActiveTarget {
          server_url: "https://mica.example.test".to_string(),
          cache_origin: origin,
          workspace_id: ws_id,
          document_id: doc_id,
        });
        inner.client_id = Some(42);
        inner.engine = Some(engine);
      }
      ctrl.apply_effects(1, ready_effects);
      assert!(bridge.is_crdt_synced());

      // Force bridge into a detached synthetic session, then simulate RemoteBlocksChanged.
      bridge.load_markdown("测试\n\n工作");
      assert!(!bridge.is_crdt_synced());
      ctrl.apply_effects(
        1,
        vec![SyncEffect::RemoteBlocksChanged { changed_ids: None }],
      );

      assert!(bridge.is_crdt_synced());
      assert_eq!(
        bridge.block_len(),
        2,
        "must not duplicate blocks on hydration"
      );
      assert_eq!(bridge.block_at(0).unwrap().text, "测试");
      assert_eq!(bridge.block_at(1).unwrap().text, "工作");
      ctrl.close();
    });
  }

  #[test]
  fn e2ee_page_opened_while_locked_is_not_taken_for_a_running_session() {
    use nsh_core::prelude::signal;

    with_runtime(|| {
      let origin = "https://mica.example.test::u1".to_string();
      let doc_id = Uuid::new_v4();
      let kdf = mica_crypto::RecoveryKdfParams::fast_for_test();
      let (req, _code, wmk) =
        mica_client::E2eeKeyManager::prepare_create_workspace("锁定", true, &kdf).unwrap();
      let ws_id = req.workspace_id;
      let km = mica_client::E2eeKeyManager::in_memory();
      let e2ee = crate::e2ee_views::E2eeAppState::new(km.clone());
      e2ee.register_encrypted_workspace(crate::e2ee_views::E2eeWorkspaceUiMeta {
        workspace_id: ws_id,
        key_epoch: 1,
        allow_web_unlock: true,
        encrypted_name_b64: req.encrypted_name_b64,
        key_info: None,
      });
      let ctrl = DocSyncController::new(
        Rc::new(VaultStore::in_memory()),
        MicaDocumentBridge::from_markdown(""),
        Rc::new(RefCell::new(HashMap::new())),
        Rc::new(RefCell::new(CloudConnector::new(
          crate::net::CloudConfig::default(),
        ))),
        signal(String::new()),
        signal(SyncPhase::Offline),
        signal(Vec::new()),
        signal(String::new()),
        signal(false),
        signal(None),
      )
      .with_e2ee_state(e2ee);
      ctrl.open_cloud_doc(
        "http://127.0.0.1:1".to_string(),
        origin.clone(),
        ws_id,
        doc_id,
        "Tester".to_string(),
      );
      assert!(
        !ctrl.is_attached_to(&origin, ws_id, doc_id),
        "a page left without an engine must be opened again after unlocking"
      );

      ctrl.inner.borrow_mut().e2ee_engine = Some(E2eeSyncEngine::new(
        ws_id,
        doc_id,
        1,
        [(1, wmk)],
        mica_core::MicaDoc::from_update_with_client_id(&[0, 0], Some(7)).unwrap(),
        E2eeCompactionConfig::default(),
      ));
      assert!(ctrl.is_attached_to(&origin, ws_id, doc_id));
      ctrl.close();
    });
  }

  #[test]
  fn e2ee_doc_sync_controller_roundtrips_ciphertext_ws_frames_and_persists_only_ciphertext() {
    use mica_crypto::{RecoveryKdfParams, WorkspaceMasterKey};
    use nsh_core::prelude::signal;

    with_runtime(|| {
      let vault = Rc::new(VaultStore::in_memory());
      let origin = "https://mica.example.test::u1".to_string();
      let doc_id = Uuid::new_v4();
      let kdf = RecoveryKdfParams::fast_for_test();
      let (req, _code, wmk) =
        mica_client::E2eeKeyManager::prepare_create_workspace("同步密文测试", true, &kdf).unwrap();
      let ws_id = req.workspace_id;
      let wmk_peer = WorkspaceMasterKey::from_bytes(*wmk.as_bytes());

      let km = mica_client::E2eeKeyManager::in_memory();
      km.install_key(&origin, ws_id, 1, wmk, false).unwrap();
      let e2ee = crate::e2ee_views::E2eeAppState::new(km.clone());
      e2ee.register_encrypted_workspace(crate::e2ee_views::E2eeWorkspaceUiMeta {
        workspace_id: ws_id,
        key_epoch: 1,
        allow_web_unlock: true,
        encrypted_name_b64: req.encrypted_name_b64,
        key_info: None,
      });

      let bridge = MicaDocumentBridge::from_markdown("");
      let docs_store = Rc::new(RefCell::new(HashMap::new()));
      let connector = Rc::new(RefCell::new(CloudConnector::new(
        crate::net::CloudConfig::default(),
      )));
      let sync_badge = signal(String::new());
      let ctrl = DocSyncController::new(
        vault.clone(),
        bridge.clone(),
        docs_store,
        connector,
        signal(String::new()),
        signal(SyncPhase::Offline),
        signal(Vec::new()),
        sync_badge,
        signal(false),
        signal(None),
      )
      .with_e2ee_state(e2ee);

      // Attach an E2eeSyncEngine without opening a real TCP socket.
      let initial_doc = mica_core::MicaDoc::from_update_with_client_id(&[0, 0], Some(7)).unwrap();
      let e2ee_engine = E2eeSyncEngine::new(
        ws_id,
        doc_id,
        1,
        [(1, WorkspaceMasterKey::from_bytes(*wmk_peer.as_bytes()))],
        initial_doc,
        E2eeCompactionConfig::default(),
      );
      {
        let mut inner = ctrl.inner.borrow_mut();
        inner.session_gen = 1;
        inner.ws_epoch = 1;
        inner.client_id = Some(7);
        inner.target = Some(ActiveTarget {
          server_url: "https://mica.example.test".to_string(),
          cache_origin: origin.clone(),
          workspace_id: ws_id,
          document_id: doc_id,
        });
        inner.e2ee_engine = Some(e2ee_engine);
      }

      // Connect -> receive `e2ee.hello` + `e2ee.batch` carrying an encrypted remote update from Device B.
      let conn_effs = ctrl
        .inner
        .borrow_mut()
        .e2ee_engine
        .as_mut()
        .unwrap()
        .on_connected();
      ctrl.apply_e2ee_effects(1, 1, conn_effs);

      let peer_blocks = vec![
        mica_core::Block {
          id: "root".into(),
          kind: "page".into(),
          text: String::new(),
          data: serde_json::json!({}),
          children: vec!["p_remote".into()],
        },
        mica_core::Block {
          id: "p_remote".into(),
          kind: "paragraph".into(),
          text: "远端密文段-B".into(),
          data: serde_json::json!({}),
          children: vec![],
        },
      ];
      let peer_doc = mica_core::MicaDoc::from_blocks_with_client_id("root", &peer_blocks, Some(99));
      let peer_op_id = Uuid::new_v4();
      let peer_ct = wmk_peer
        .encrypt_doc_update(ws_id, doc_id, 1, peer_op_id, &peer_doc.encode_state())
        .unwrap();
      let batch_frame = serde_json::json!({
        "type": "e2ee.batch",
        "latest_rid": 1,
        "has_more": false,
        "updates": [{
          "rid": 1,
          "key_epoch": 1,
          "client_op_id": peer_op_id,
          "ciphertext": crate::clipboard_platform::encode_base64(&peer_ct),
        }]
      })
      .to_string();

      let batch_effs = ctrl
        .inner
        .borrow_mut()
        .e2ee_engine
        .as_mut()
        .unwrap()
        .on_server_frame(&batch_frame, 1000)
        .unwrap();
      ctrl.apply_e2ee_effects(1, 1, batch_effs);

      assert!(bridge.is_crdt_synced());
      assert_eq!(sync_badge.get_untracked(), "🔒 已加密同步");

      // Switching the language rewrites the badge without waiting for a sync.
      let locale_zh = signal(true);
      crate::i18n::install(locale_zh, false);
      ctrl.follow_language(locale_zh);
      locale_zh.set(false);
      assert_eq!(sync_badge.get_untracked(), t!("🔒 已加密同步"));
      assert_ne!(sync_badge.get_untracked(), "🔒 已加密同步");
      locale_zh.set(true);
      assert_eq!(sync_badge.get_untracked(), "🔒 已加密同步");
      assert!(bridge.export_markdown().contains("远端密文段-B"));

      // Local edit on bridge -> produces encrypted `e2ee.push` wire frame containing ZERO plaintext!
      let captured_diff = Rc::new(RefCell::new(Vec::<Vec<u8>>::new()));
      {
        let cap = captured_diff.clone();
        bridge.set_on_crdt_diff(Rc::new(move |d| cap.borrow_mut().push(d)));
      }
      bridge.set_selection(mica_editor::DocSelection::caret(0, 7));
      bridge.dispatch(mica_editor::EditorCommand::InsertText {
        text: " + 本地密文段-A".to_string(),
      });
      let local_diffs: Vec<Vec<u8>> = captured_diff.borrow_mut().drain(..).collect();
      assert!(!local_diffs.is_empty());
      for d in local_diffs {
        ctrl.inner.borrow_mut().pending_diffs.push(d);
      }
      let push_effs = {
        let mut inner = ctrl.inner.borrow_mut();
        let batch = std::mem::take(&mut inner.pending_diffs);
        let slices: Vec<&[u8]> = batch.iter().map(Vec::as_slice).collect();
        let merged = merge_yrs_updates(&slices).unwrap();
        inner
          .e2ee_engine
          .as_mut()
          .unwrap()
          .push_local_update(merged, true)
          .unwrap()
      };
      let push_frame = push_effs
        .iter()
        .find_map(|e| match e {
          E2eeSyncEffect::SendFrame(f) => Some(f.clone()),
          _ => None,
        })
        .expect("must emit encrypted e2ee.push frame");
      assert!(push_frame.contains("\"type\":\"e2ee.push\""));
      assert!(
        !push_frame.contains("本地密文段-A") && !push_frame.contains("远端密文段-B"),
        "wire frame must never contain plaintext"
      );
      ctrl.apply_e2ee_effects(1, 1, push_effs);

      // An edit the server will not take is shown, not reported as synced; it
      // stays shown while the socket comes and goes, until everything is sent.
      let refused = E2eeSyncEffect::ServerRefused {
        code: "too_large".into(),
        message: "太大".into(),
      };
      let connecting = E2eeSyncEffect::StatusChanged(SyncPhase::Syncing);
      ctrl.apply_e2ee_effects(1, 1, vec![refused, connecting]);
      assert_eq!(ctrl.sync_phase.get_untracked(), SyncPhase::Offline);
      assert!(sync_badge.get_untracked().contains("没有同步"));
      let synced = E2eeSyncEffect::StatusChanged(SyncPhase::Synced);
      ctrl.apply_e2ee_effects(1, 1, vec![synced]);
      assert_eq!(sync_badge.get_untracked(), "🔒 已加密同步");

      // Verify VaultStore holds ZERO plaintext markdown on disk, while E2eeVaultBridge
      // decrypts BOTH remote & local edits seamlessly!
      assert!(
        vault.load_markdown(&origin, doc_id).is_none(),
        "plaintext vault table must remain empty for e2ee_v1 documents"
      );
      let decrypted_md = mica_client::E2eeVaultBridge::load_doc_markdown_decrypted(
        &vault, &origin, ws_id, doc_id, &km,
      )
      .expect("ciphertext cache must decrypt cleanly");
      assert!(decrypted_md.contains("远端密文段-B"));
      assert!(decrypted_md.contains("本地密文段-A"));

      // The frames above never touch a socket: the server answers 426 to an
      // encrypted document's socket opened without `e2ee=1`.
      let url = ctrl.inner.borrow().socket_url().unwrap();
      assert!(
        url.starts_with(&format!(
          "wss://mica.example.test/ws/workspaces/{ws_id}/documents/{doc_id}?"
        )),
        "{url}"
      );
      assert!(url.ends_with("&e2ee=1&client=desktop"), "{url}");

      ctrl.close();
    });
  }

  #[test]
  fn per_page_sync_receipt_tracks_pending_offline_and_server_ack() {
    // Offline with queued local edits must clearly state saved locally & pending sync.
    assert_eq!(
      format_sync_receipt_badge(
        false,
        SyncPhase::Offline,
        0,
        3,
        Some(10),
        Some("02:10:00"),
        None
      ),
      "已存本机 · 3 条改动待同步"
    );
    assert_eq!(
      format_sync_receipt_badge(true, SyncPhase::Offline, 0, 2, None, None, None),
      "🔒 已存本机 · 2 条密文改动待同步"
    );
    // Syncing with pending edits shows exact unacked count, never claiming confirmed.
    assert_eq!(
      format_sync_receipt_badge(
        false,
        SyncPhase::Syncing,
        0,
        2,
        Some(10),
        Some("02:10:00"),
        None
      ),
      "正在同步（2 条待确认）…"
    );
    // Defensive guard: Synced with pending_local > 0 downgrades to Syncing.
    assert_eq!(
      format_sync_receipt_badge(
        false,
        SyncPhase::Synced,
        0,
        1,
        Some(10),
        Some("02:10:00"),
        None
      ),
      "正在同步（1 条待确认）…"
    );
    // Server-confirmed receipt with zero pending edits shows exact confirmed seq + time.
    assert_eq!(
      format_sync_receipt_badge(
        false,
        SyncPhase::Synced,
        1,
        0,
        Some(42),
        Some("02:15:30"),
        None
      ),
      "已实时同步 · 云端已确认 #42 (02:15:30) · 2 人在线"
    );
    // Blocked edits override all other phases.
    assert_eq!(
      format_sync_receipt_badge(
        false,
        SyncPhase::Synced,
        0,
        0,
        Some(42),
        None,
        Some("超出单帧上限")
      ),
      "有改动没有同步，只保存在本机：超出单帧上限"
    );
  }
}
