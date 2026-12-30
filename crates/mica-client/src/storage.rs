//! Cross-platform local vault & persistence facade (`VaultStore`).
//!
//! - Native desktop (`#[cfg(not(target_arch = "wasm32"))]`) delegates to
//!   [`mica_core::LocalStore`] (SQLite) and exposes a [`mica_sync::SqliteSyncStorage`]
//!   factory sharing the same underlying connection. Client-local UI preferences
//!   (`AppPrefs`) persist in `<vault_dir>/mica_prefs.json` without touching
//!   SQLite schema migrations.
//! - Web (`#[cfg(target_arch = "wasm32")]`) uses an in-memory CRDT vault plus
//!   [`mica_sync::MemoryMirrorStorage`] while enforcing the same
//!   [`mica_core::tree_rules`] page-tree invariants and storing preferences in
//!   memory.

use crate::{t, tf};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::doc_markdown::{doc_from_markdown, markdown_from_doc};
use chrono::DateTime;
use mica_api_types::View;
use mica_core::tree_rules::dedup_sibling_name;
use mica_core::{Block, MicaDoc};
use mica_sync::SyncStorage;
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};

#[cfg(not(target_arch = "wasm32"))]
use mica_core::{LocalStore, LocalView, LocalWorkspace};
#[cfg(not(target_arch = "wasm32"))]
use mica_sync::SqliteSyncStorage;

#[cfg(target_arch = "wasm32")]
use mica_core::tree_rules::{MissingParent, ParentLookup, judge_parent};
#[cfg(target_arch = "wasm32")]
use mica_sync::MemoryMirrorStorage;

/// Default provenance namespace for on-device documents and page trees.
pub const DEFAULT_ORIGIN: &str = "local";

const ROOT_BLOCK_ID: &str = "root";
const BOARD_BLOCK_ID: &str = "board";
const BOARD_DOC_PREFIX: &str = "board:";
const DEFAULT_VERSION_LABEL: &str = "Manual Snapshot";

#[cfg(not(target_arch = "wasm32"))]
const PREFS_FILENAME: &str = "mica_prefs.json";
#[cfg(target_arch = "wasm32")]
const WEB_PREFS_STORAGE_KEY: &str = "mica_prefs_v1";

const PREF_PAGE_WIDTH: &str = "pageWidth";
const PREF_SIDEBAR_WIDTH: &str = "sidebarWidth";
const PREF_KNOWN_SERVERS: &str = "knownServers";
const PREF_SERVER_CREDENTIALS: &str = "serverCredentials";
const PREF_ACTIVE_ORIGIN: &str = "activeOrigin";
const PREF_TREE_SORT_ORDER: &str = "treeSortOrder";
const PREF_LAST_VISITED_MS: &str = "viewLastVisitedMs";
const MAX_LAST_VISITED_ENTRIES: usize = 1000;

const DEFAULT_PAGE_WIDTH: f32 = 800.0;
const DEFAULT_SIDEBAR_WIDTH: f32 = 280.0;

/// Lightweight client-local key-value preferences snapshot persisted to
/// `<vault_dir>/mica_prefs.json` on desktop and `window.localStorage` on Web.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppPrefs {
  #[serde(flatten)]
  pub entries: BTreeMap<String, String>,
}

#[derive(Debug, Default)]
struct PrefsState {
  entries: BTreeMap<String, String>,
  #[cfg(not(target_arch = "wasm32"))]
  path: Option<PathBuf>,
  #[cfg(target_arch = "wasm32")]
  persist_web: bool,
}

/// Remove any sensitive auth credential keys from a prefs map before writing to
/// browser `window.localStorage` (Web uses server `HttpOnly` session cookies
/// exclusively; tokens must never persist in `localStorage`).
#[cfg(any(target_arch = "wasm32", test))]
fn strip_web_secret_prefs(entries: &mut BTreeMap<String, String>) -> bool {
  entries.remove(PREF_SERVER_CREDENTIALS).is_some()
}

impl PrefsState {
  fn in_memory() -> Self {
    Self::default()
  }

  #[cfg(target_arch = "wasm32")]
  fn load_web() -> Self {
    let mut entries = crate::web_runtime::local_storage_get(WEB_PREFS_STORAGE_KEY)
      .and_then(|raw| serde_json::from_str::<BTreeMap<String, String>>(&raw).ok())
      .unwrap_or_default();
    let had_secrets = strip_web_secret_prefs(&mut entries);
    let state = Self {
      entries,
      persist_web: true,
    };
    if had_secrets {
      let _ = state.flush();
    }
    state
  }

  #[cfg(not(target_arch = "wasm32"))]
  fn load_from(path: PathBuf) -> Self {
    let entries = if path.exists() {
      std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<BTreeMap<String, String>>(&raw).ok())
        .unwrap_or_default()
    } else if let Some(legacy_prefs) = legacy_flutter_prefs_path() {
      seed_non_secret_prefs_from_legacy(&legacy_prefs)
    } else {
      BTreeMap::new()
    };
    Self {
      entries,
      path: Some(path),
    }
  }

  fn flush(&self) -> Result<(), String> {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(path) = &self.path {
      if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
      {
        std::fs::create_dir_all(parent)
          .map_err(|e| format!("failed to create prefs directory {}: {e}", parent.display()))?;
      }
      let body = serde_json::to_string_pretty(&self.entries)
        .map_err(|e| format!("failed to serialize prefs: {e}"))?;
      let tmp = path.with_extension("json.tmp");
      if std::fs::write(&tmp, &body).is_ok() {
        if std::fs::rename(&tmp, path).is_ok() {
          return Ok(());
        }
        let _ = std::fs::remove_file(&tmp);
      }
      std::fs::write(path, body)
        .map_err(|e| format!("failed to write prefs {}: {e}", path.display()))?;
    }
    #[cfg(target_arch = "wasm32")]
    if self.persist_web {
      let mut safe = self.entries.clone();
      strip_web_secret_prefs(&mut safe);
      let body =
        serde_json::to_string(&safe).map_err(|e| format!("failed to serialize web prefs: {e}"))?;
      crate::web_runtime::local_storage_set(WEB_PREFS_STORAGE_KEY, &body)?;
    }
    Ok(())
  }
}

/// One aggregated row in the recycle bin: a deleted subtree root along with its
/// original live ancestor path and counts of deleted descendants.
#[derive(Debug, Clone)]
pub struct TrashEntry {
  pub view: View,
  pub original_path: String,
  pub child_folders: usize,
  pub child_pages: usize,
  pub deleted_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StoredServerCredential {
  origin: String,
  email: String,
  #[serde(default)]
  account_id: String,
  token: String,
  #[serde(default)]
  refresh_token: String,
}

#[cfg(target_arch = "wasm32")]
#[derive(Default)]
struct MemoryVault {
  views: HashMap<(String, Uuid), View>,
  trash_batches: HashMap<(String, Uuid), u64>,
  next_trash_batch: u64,
  docs: HashMap<(String, String), Vec<u8>>,
  versions: HashMap<(String, String), Vec<(Option<String>, Vec<u8>)>>,
  workspaces: HashMap<(String, Uuid), (String, String)>,
  activity: Vec<(String, String, mica_core::HourlyActivityRow)>,
}

/// One cross-workspace search result loaded from [`VaultStore`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultSearchHit {
  pub view_id: Uuid,
  pub object_id: Uuid,
  pub workspace_id: Uuid,
  pub name: String,
  pub parent_view_id: Option<Uuid>,
  pub is_folder: bool,
  pub title_match: bool,
  pub snippet: String,
}

/// Unified cross-platform local vault for views, Markdown CRDT documents,
/// embedded whiteboards, version checkpoints, client preferences, and
/// `mica-sync` storage adapters.
#[derive(Clone)]
pub struct VaultStore {
  origin: String,
  client_id: u64,
  prefs: Arc<Mutex<PrefsState>>,
  #[cfg(not(target_arch = "wasm32"))]
  store: Arc<Mutex<LocalStore>>,
  #[cfg(target_arch = "wasm32")]
  memory: Arc<Mutex<MemoryVault>>,
}

impl std::fmt::Debug for VaultStore {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("VaultStore")
      .field("origin", &self.origin)
      .field("client_id", &self.client_id)
      .finish_non_exhaustive()
  }
}

impl VaultStore {
  /// Open the platform-default desktop SQLite vault, seamlessly adopting the
  /// canonical legacy Flutter desktop database (`<app_dir>/mica/local/store.db`)
  /// when present, preserving early pure-Rust `vault.sqlite` installs, and
  /// honoring `MICA_DATA_DIR`. Always in-memory on `wasm32`.
  pub fn open_default() -> Self {
    #[cfg(not(target_arch = "wasm32"))]
    {
      let env_override = std::env::var("MICA_DATA_DIR").ok();
      if let Some(db_path) = resolve_default_vault_path(
        env_override.as_deref(),
        legacy_flutter_db_path(),
        early_rust_db_path(),
      ) && let Some(path_str) = db_path.to_str()
        && let Ok(vault) = Self::open_at(path_str)
      {
        return vault;
      }
      Self::in_memory()
    }
    #[cfg(target_arch = "wasm32")]
    {
      Self {
        origin: DEFAULT_ORIGIN.to_string(),
        client_id: 1,
        prefs: Arc::new(Mutex::new(PrefsState::load_web())),
        memory: Arc::new(Mutex::new(MemoryVault::default())),
      }
    }
  }

  /// Open (creating parent directories if needed) a SQLite-backed vault at
  /// `path`. Returns an error on `wasm32`.
  pub fn open_at(path: &str) -> Result<Self, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
      let trimmed = path.trim();
      if trimmed.is_empty() {
        return Err("vault path must not be empty".to_string());
      }
      let prefs = if trimmed == ":memory:" {
        PrefsState::in_memory()
      } else {
        let vault_dir = Path::new(trimmed)
          .parent()
          .filter(|p| !p.as_os_str().is_empty())
          .map(Path::to_path_buf)
          .unwrap_or_else(|| PathBuf::from("."));
        std::fs::create_dir_all(&vault_dir).map_err(|e| {
          format!(
            "failed to create vault directory {}: {e}",
            vault_dir.display()
          )
        })?;
        PrefsState::load_from(vault_dir.join(PREFS_FILENAME))
      };
      let store = LocalStore::open(trimmed).map_err(|e| e.to_string())?;
      let client_id = store.identity().map(|id| id.client_id).unwrap_or(1);
      Ok(Self {
        origin: DEFAULT_ORIGIN.to_string(),
        client_id,
        prefs: Arc::new(Mutex::new(prefs)),
        store: Arc::new(Mutex::new(store)),
      })
    }
    #[cfg(target_arch = "wasm32")]
    {
      let _ = path;
      Err("file-backed SQLite vault is unavailable on wasm32".to_string())
    }
  }

  /// Create an ephemeral in-memory vault (for unit tests, headless runs, and
  /// `wasm32`).
  pub fn in_memory() -> Self {
    #[cfg(not(target_arch = "wasm32"))]
    {
      let store = LocalStore::open_in_memory().expect("in-memory SQLite LocalStore");
      let client_id = store.identity().map(|id| id.client_id).unwrap_or(1);
      Self {
        origin: DEFAULT_ORIGIN.to_string(),
        client_id,
        prefs: Arc::new(Mutex::new(PrefsState::in_memory())),
        store: Arc::new(Mutex::new(store)),
      }
    }
    #[cfg(target_arch = "wasm32")]
    {
      Self {
        origin: DEFAULT_ORIGIN.to_string(),
        client_id: 1,
        prefs: Arc::new(Mutex::new(PrefsState::in_memory())),
        memory: Arc::new(Mutex::new(MemoryVault::default())),
      }
    }
  }

  /// Default provenance origin for this vault (`"local"`).
  pub fn origin(&self) -> &str {
    &self.origin
  }

  /// Stable 53-bit CRDT actor id persisted in this vault's identity table.
  pub fn client_id(&self) -> u64 {
    self.client_id
  }

  fn lock_prefs(&self) -> Result<MutexGuard<'_, PrefsState>, String> {
    self
      .prefs
      .lock()
      .map_err(|_| "prefs mutex poisoned".to_string())
  }

  #[cfg(not(target_arch = "wasm32"))]
  fn lock_store(&self) -> Result<MutexGuard<'_, LocalStore>, String> {
    self
      .store
      .lock()
      .map_err(|_| "local vault mutex poisoned".to_string())
  }

  #[cfg(target_arch = "wasm32")]
  fn lock_memory(&self) -> Result<MutexGuard<'_, MemoryVault>, String> {
    self
      .memory
      .lock()
      .map_err(|_| "memory vault mutex poisoned".to_string())
  }

  // ── Sync Storage Factories ──────────────────────────────────────────────

  /// Build a desktop SQLite [`SqliteSyncStorage`] sharing this vault's
  /// underlying [`LocalStore`] connection.
  #[cfg(not(target_arch = "wasm32"))]
  pub fn sqlite_sync_storage(&self, origin: &str, doc_id: &str) -> SqliteSyncStorage {
    SqliteSyncStorage::new(Arc::clone(&self.store), origin, doc_id, self.client_id)
  }

  /// Cross-platform factory returning a boxed [`SyncStorage`] suitable for
  /// [`mica_sync::SyncEngine::new`].
  pub fn create_sync_storage(&self, origin: &str, doc_id: &str) -> Box<dyn SyncStorage> {
    #[cfg(not(target_arch = "wasm32"))]
    {
      Box::new(self.sqlite_sync_storage(origin, doc_id))
    }
    #[cfg(target_arch = "wasm32")]
    {
      let _ = (origin, doc_id);
      Box::new(MemoryMirrorStorage::new())
    }
  }

  /// Whether this device holds edits to a page that the server has not confirmed.
  /// Always `false` on the web, where only the open page is held in memory.
  pub fn has_unsynced_edits(&self, origin: &str, doc_id: Uuid) -> bool {
    let storage = self.create_sync_storage(origin, &doc_id.to_string());
    storage
      .cursor()
      .and_then(|cursor| storage.outbox_after(cursor.pushed_clock))
      .is_ok_and(|edits| !edits.is_empty())
  }

  // ── Views, Tree Reordering, Trash, Restore, Purge, Clone ────────────────

  /// List all views belonging to `origin`, ordered by `position`.
  pub fn list_views(&self, origin: &str) -> Vec<View> {
    #[cfg(not(target_arch = "wasm32"))]
    let mut views: Vec<View> = {
      let Ok(store) = self.store.lock() else {
        return Vec::new();
      };
      store
        .list_dated_views(origin)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|row| {
          let mut v = local_view_to_api_view(row.view)?;
          v.created_at = row
            .created_us
            .and_then(DateTime::from_timestamp_micros)
            .unwrap_or(DateTime::UNIX_EPOCH);
          v.updated_at = row
            .updated_us
            .and_then(DateTime::from_timestamp_micros)
            .unwrap_or(DateTime::UNIX_EPOCH);
          Some(v)
        })
        .collect()
    };
    #[cfg(target_arch = "wasm32")]
    let mut views: Vec<View> = {
      let Ok(mem) = self.memory.lock() else {
        return Vec::new();
      };
      let mut list: Vec<View> = mem
        .views
        .iter()
        .filter(|((orig, _), _)| orig == origin)
        .map(|(_, v)| v.clone())
        .collect();
      list.sort_by(|a, b| {
        a.position
          .cmp(&b.position)
          .then_with(|| a.name.cmp(&b.name))
      });
      list
    };
    for v in &mut views {
      if v.icon.is_none() {
        v.icon = self.view_icon(v.id);
      }
    }
    views
  }

  /// List all views belonging to a single `(origin, ws_id)`, ordered by `position`.
  pub fn list_workspace_views(&self, origin: &str, ws_id: Uuid) -> Vec<View> {
    self
      .list_views(origin)
      .into_iter()
      .filter(|v| v.workspace_id == ws_id)
      .collect()
  }

  pub(crate) fn summary_views(&self, origin: &str, workspace: Uuid) -> Result<Vec<View>, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
      let rows = self
        .lock_store()?
        .workspace_dated_views(origin, &workspace.to_string())
        .map_err(|e| e.to_string())?;
      Ok(
        rows
          .into_iter()
          .filter_map(|row| {
            let mut v = local_view_to_api_view(row.view)?;
            v.created_at = row
              .created_us
              .and_then(DateTime::from_timestamp_micros)
              .unwrap_or(DateTime::UNIX_EPOCH);
            v.updated_at = row
              .updated_us
              .and_then(DateTime::from_timestamp_micros)
              .unwrap_or(DateTime::UNIX_EPOCH);
            Some(v)
          })
          .collect(),
      )
    }
    #[cfg(target_arch = "wasm32")]
    {
      Ok(
        self
          .lock_memory()?
          .views
          .iter()
          .filter(|((o, _), view)| o == origin && view.workspace_id == workspace)
          .map(|(_, v)| v.clone())
          .collect(),
      )
    }
  }

  #[cfg(not(target_arch = "wasm32"))]
  pub(crate) fn create_plugin_page(
    &self,
    workspace: Uuid,
    granted_folder: Option<Uuid>,
    page: &mica_api_types::page_creation::NewPage,
    digest: &str,
    commit: impl FnOnce(rusqlite::Transaction<'_>) -> Result<(), String>,
  ) -> Result<mica_api_types::page_creation::CreateOutcome, String> {
    let document = doc_from_markdown(&page.markdown, Some(self.client_id));
    let (view_id, document_id) = self.lock_store()?.create_page_once(
      mica_core::page_creation::PageCreation {
        workspace,
        operation: page.operation,
        folder: page.folder,
        granted_folder,
        title: &page.title,
        digest,
        document: &document,
      },
      commit,
    )?;
    Ok(mica_api_types::page_creation::CreateOutcome {
      view_id,
      document_id,
    })
  }

  /// Mirror an authoritative cloud view list for `(origin, ws_id)` into the local
  /// vault: removes stale rows belonging to `(origin, ws_id)` that are absent from
  /// `views`, then upserts folders before pages so parent references stay valid.
  pub fn replace_workspace_views(
    &self,
    origin: &str,
    ws_id: Uuid,
    views: &[View],
  ) -> Result<(), String> {
    let keep_ids: HashSet<Uuid> = views.iter().map(|v| v.id).collect();
    let existing = self.list_workspace_views(origin, ws_id);
    for old in existing {
      if !keep_ids.contains(&old.id) {
        let _ = self.purge_view(origin, old.id);
      }
    }

    // Save folders before pages so `validate_memory_parent` / `ensure_valid_parent`
    // always observe folder parents first.
    let mut folders: Vec<View> = Vec::new();
    let mut pages: Vec<View> = Vec::new();
    for raw in views {
      let mut row = raw.clone();
      if row.workspace_id.is_nil() {
        row.workspace_id = ws_id;
      }
      if row.object_type == "folder" {
        folders.push(row);
      } else {
        pages.push(row);
      }
    }

    // Topologically insert folders (parents before children).
    let mut remaining = folders;
    let mut saved_ids: HashSet<Uuid> = HashSet::new();
    while !remaining.is_empty() {
      let before = remaining.len();
      let mut next_round = Vec::new();
      for folder in remaining {
        let parent_ready = folder
          .parent_view_id
          .is_none_or(|pid| saved_ids.contains(&pid) || !keep_ids.contains(&pid));
        if parent_ready {
          let _ = self.save_view(origin, &folder);
          saved_ids.insert(folder.id);
        } else {
          next_round.push(folder);
        }
      }
      if next_round.len() == before {
        // Fallback if there's an unexpected cycle in remote metadata: save as-is.
        for folder in next_round {
          let _ = self.save_view(origin, &folder);
        }
        break;
      }
      remaining = next_round;
    }

    for page in &pages {
      let _ = self.save_view(origin, page);
    }
    Ok(())
  }

  /// Upsert a view under `origin`. Enforces folder-only parenting and cycle
  /// prevention via [`mica_core::tree_rules`].
  pub fn save_view(&self, origin: &str, view: &View) -> Result<(), String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
      let store = self.lock_store()?;
      let row = api_view_to_local_view(origin, view);
      if origin == DEFAULT_ORIGIN {
        store.save_view(&row)
      } else {
        let micros =
          |dt: DateTime<chrono::Utc>| (dt != DateTime::UNIX_EPOCH).then(|| dt.timestamp_micros());
        store.save_mirrored_view(&row, micros(view.created_at), micros(view.updated_at))
      }
      .map_err(|e| e.to_string())?;
    }
    #[cfg(target_arch = "wasm32")]
    {
      let mut mem = self.lock_memory()?;
      validate_memory_parent(&mem.views, origin, view.id, view.parent_view_id)?;
      let key = (origin.to_string(), view.id);
      let mut row = view.clone();
      if origin == DEFAULT_ORIGIN {
        let now = chrono::Utc::now();
        if let Some(old) = mem.views.get(&key) {
          row.created_at = old.created_at;
          let changed = old.name != row.name
            || old.position != row.position
            || old.parent_view_id != row.parent_view_id
            || old.workspace_id != row.workspace_id
            || old.is_deleted != row.is_deleted;
          row.updated_at = if changed { now } else { old.updated_at };
        } else {
          row.created_at = now;
          row.updated_at = now;
        }
      }
      mem.views.insert(key, row);
    }
    if let Some(icon) = view
      .icon
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
    {
      let _ = self.set_view_icon(view.id, Some(icon));
    }
    Ok(())
  }

  /// Permanently remove a view row under `origin`.
  pub fn purge_view(&self, origin: &str, id: Uuid) -> Result<(), String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
      self
        .lock_store()?
        .purge_view(origin, &id.to_string())
        .map_err(|e| e.to_string())?;
    }
    #[cfg(target_arch = "wasm32")]
    {
      let mut mem = self.lock_memory()?;
      mem.views.remove(&(origin.to_string(), id));
      mem.trash_batches.remove(&(origin.to_string(), id));
    }
    let _ = self.set_view_icon(id, None);
    Ok(())
  }

  /// Reorder and/or reparent `ordered_ids` under `parent_view_id`, assigning
  /// 10-digit zero-padded positions (`0000000010`, `0000000020`, ...). Enforces
  /// folder-only parenting and cycle prevention via [`mica_core::tree_rules`].
  pub fn reorder_views(
    &self,
    origin: &str,
    parent_view_id: Option<Uuid>,
    ordered_ids: &[Uuid],
  ) -> Result<(), String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
      let parent_str = parent_view_id.map(|id| id.to_string());
      let id_strs: Vec<String> = ordered_ids.iter().map(Uuid::to_string).collect();
      self
        .lock_store()?
        .reorder_views(origin, parent_str.as_deref(), &id_strs)
        .map_err(|e| e.to_string())
    }
    #[cfg(target_arch = "wasm32")]
    {
      let mut mem = self.lock_memory()?;
      let mut staged = mem.views.clone();
      for (i, &id) in ordered_ids.iter().enumerate() {
        let key = (origin.to_string(), id);
        let Some(existing) = staged.get(&key).cloned() else {
          continue;
        };
        let position = format!("{:010}", (i as i64 + 1) * 10);
        if existing.position == position && existing.parent_view_id == parent_view_id {
          continue;
        }
        if existing.parent_view_id != parent_view_id {
          validate_memory_parent(&staged, origin, id, parent_view_id)?;
        }
        if let Some(entry) = staged.get_mut(&key) {
          entry.parent_view_id = parent_view_id;
          entry.position = position;
          entry.is_deleted = false;
        }
      }
      mem.views = staged;
      Ok(())
    }
  }

  /// Soft-delete `root_id` and all its descendants (`is_deleted = true`).
  /// Returns the affected view IDs.
  pub fn trash_view_subtree(&self, origin: &str, root_id: Uuid) -> Result<Vec<Uuid>, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
      let ids = self
        .lock_store()?
        .trash_view_subtree(origin, &root_id.to_string())
        .map_err(|e| e.to_string())?;
      Ok(
        ids
          .into_iter()
          .filter_map(|s| Uuid::parse_str(&s).ok())
          .collect(),
      )
    }
    #[cfg(target_arch = "wasm32")]
    {
      let mut mem = self.lock_memory()?;
      let ids = collect_memory_subtree(&mem.views, origin, root_id, false);
      if ids.is_empty() {
        return Ok(Vec::new());
      }
      mem.next_trash_batch += 1;
      let batch = mem.next_trash_batch;
      for &id in &ids {
        let key = (origin.to_string(), id);
        if let Some(view) = mem.views.get_mut(&key)
          && !view.is_deleted
        {
          view.is_deleted = true;
          mem.trash_batches.insert(key, batch);
        }
      }
      Ok(ids)
    }
  }

  /// Restore `root_id` and the descendants trashed with it. If `root_id`'s
  /// parent is missing or still deleted, promotes `root_id` to top level
  /// (`parent_view_id = None`). Returns the restored view IDs.
  pub fn restore_view_subtree(&self, origin: &str, root_id: Uuid) -> Result<Vec<Uuid>, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
      let ids = self
        .lock_store()?
        .restore_view_subtree(origin, &root_id.to_string())
        .map_err(|e| e.to_string())?;
      Ok(
        ids
          .into_iter()
          .filter_map(|s| Uuid::parse_str(&s).ok())
          .collect(),
      )
    }
    #[cfg(target_arch = "wasm32")]
    {
      let mut mem = self.lock_memory()?;
      let root_key = (origin.to_string(), root_id);
      let Some(root_view) = mem.views.get(&root_key).cloned() else {
        return Ok(Vec::new());
      };
      if !root_view.is_deleted {
        return Ok(Vec::new());
      }
      let root_batch = mem.trash_batches.get(&root_key).copied();
      let subtree = collect_memory_subtree(&mem.views, origin, root_id, false);
      let mut restored = Vec::new();
      for &id in &subtree {
        let key = (origin.to_string(), id);
        let matches = root_batch.is_none_or(|b| mem.trash_batches.get(&key).copied() == Some(b));
        if matches
          && let Some(v) = mem.views.get_mut(&key)
          && v.is_deleted
        {
          v.is_deleted = false;
          mem.trash_batches.remove(&key);
          restored.push(id);
        }
      }
      if let Some(pid) = root_view.parent_view_id {
        let parent_live = mem
          .views
          .get(&(origin.to_string(), pid))
          .is_some_and(|p| !p.is_deleted);
        if !parent_live && let Some(root_mut) = mem.views.get_mut(&root_key) {
          root_mut.parent_view_id = None;
        }
      }
      Ok(restored)
    }
  }

  /// Permanently delete `root_id`, all of its descendants, and their documents.
  /// Returns the number of views purged.
  pub fn purge_view_subtree(&self, origin: &str, root_id: Uuid) -> Result<usize, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
      let ids = self
        .lock_store()?
        .purge_view_subtree(origin, &root_id.to_string())
        .map_err(|e| e.to_string())?;
      for id_str in &ids {
        if let Ok(id) = Uuid::parse_str(id_str) {
          let _ = self.set_view_icon(id, None);
        }
      }
      Ok(ids.len())
    }
    #[cfg(target_arch = "wasm32")]
    {
      let mut mem = self.lock_memory()?;
      let ids = collect_memory_subtree(&mem.views, origin, root_id, false);
      let mut removed = 0usize;
      for &id in &ids {
        let key = (origin.to_string(), id);
        if let Some(v) = mem.views.remove(&key) {
          let doc_key = (origin.to_string(), v.object_id.to_string());
          mem.docs.remove(&doc_key);
          mem.versions.remove(&doc_key);
          mem.trash_batches.remove(&key);
          removed += 1;
        }
      }
      drop(mem);
      for id in ids {
        let _ = self.set_view_icon(id, None);
      }
      Ok(removed)
    }
  }

  /// Permanently delete every trashed view (and its documents) inside
  /// `workspace_id`. Returns the number of purged views.
  pub fn purge_all_trash(&self, origin: &str, workspace_id: Uuid) -> Result<usize, String> {
    let deleted: Vec<View> = self
      .list_views(origin)
      .into_iter()
      .filter(|v| v.workspace_id == workspace_id && v.is_deleted)
      .collect();
    if deleted.is_empty() {
      return Ok(0);
    }

    let deleted_ids: HashSet<Uuid> = deleted.iter().map(|v| v.id).collect();
    let roots: Vec<Uuid> = deleted
      .iter()
      .filter(|v| {
        v.parent_view_id
          .is_none_or(|pid| !deleted_ids.contains(&pid))
      })
      .map(|v| v.id)
      .collect();

    let mut total = 0usize;
    for root_id in roots {
      total += self.purge_view_subtree(origin, root_id)?;
    }

    // Catch any cyclic/orphan deleted views still remaining in this workspace.
    for view in self
      .list_views(origin)
      .into_iter()
      .filter(|v| v.workspace_id == workspace_id && v.is_deleted)
    {
      #[cfg(not(target_arch = "wasm32"))]
      {
        let store = self.lock_store()?;
        let _ = store.delete_doc(origin, &view.object_id.to_string());
        store
          .purge_view(origin, &view.id.to_string())
          .map_err(|e| e.to_string())?;
      }
      #[cfg(target_arch = "wasm32")]
      {
        let mut mem = self.lock_memory()?;
        mem.views.remove(&(origin.to_string(), view.id));
        mem.trash_batches.remove(&(origin.to_string(), view.id));
        let doc_key = (origin.to_string(), view.object_id.to_string());
        mem.docs.remove(&doc_key);
        mem.versions.remove(&doc_key);
      }
      let _ = self.set_view_icon(view.id, None);
      total += 1;
    }
    Ok(total)
  }

  /// Clone a live page (with its Markdown/CRDT content) or recursively clone a
  /// live folder subtree under the same parent, deduplicating sibling names via
  /// [`mica_core::tree_rules::dedup_sibling_name`].
  pub fn clone_view(&self, origin: &str, view_id: Uuid, new_name: &str) -> Result<View, String> {
    let all_views = self.list_views(origin);
    let root = all_views
      .iter()
      .find(|v| v.id == view_id)
      .cloned()
      .ok_or_else(|| format!("view {view_id} not found"))?;
    if root.is_deleted {
      return Err(format!("cannot clone deleted view {view_id}"));
    }

    // Collect live subtree in parent-before-child BFS order so folders are
    // saved before their children (preserving folder-only parent checks).
    let mut children_of: HashMap<Uuid, Vec<View>> = HashMap::new();
    for v in &all_views {
      if !v.is_deleted
        && let Some(pid) = v.parent_view_id
      {
        children_of.entry(pid).or_default().push(v.clone());
      }
    }
    for kids in children_of.values_mut() {
      kids.sort_by(|a, b| {
        a.position
          .cmp(&b.position)
          .then_with(|| a.name.cmp(&b.name))
      });
    }

    let mut subtree = Vec::new();
    let mut queue = VecDeque::from([root.clone()]);
    let mut seen = HashSet::from([root.id]);
    while let Some(node) = queue.pop_front() {
      let node_id = node.id;
      subtree.push(node);
      if let Some(kids) = children_of.get(&node_id) {
        for kid in kids {
          if seen.insert(kid.id) {
            queue.push_back(kid.clone());
          }
        }
      }
    }

    let sibling_names: Vec<String> = all_views
      .iter()
      .filter(|v| {
        !v.is_deleted
          && v.workspace_id == root.workspace_id
          && v.parent_view_id == root.parent_view_id
      })
      .map(|v| v.name.clone())
      .collect();
    let desired = if new_name.trim().is_empty() {
      tf!("{} (副本)", "{} (copy)", root.name)
    } else {
      new_name.trim().to_string()
    };
    let final_root_name = dedup_sibling_name(&desired, &sibling_names);
    let root_position = next_sibling_position(&all_views, root.workspace_id, root.parent_view_id);
    let id_map: HashMap<Uuid, Uuid> = subtree.iter().map(|v| (v.id, Uuid::new_v4())).collect();
    let now = chrono::Utc::now();
    let mut cloned_root: Option<View> = None;

    for orig in &subtree {
      let new_id = id_map[&orig.id];
      let new_doc_id = Uuid::new_v4();
      let is_root = orig.id == root.id;

      if let Some(mut doc) = self.load_raw_doc(origin, &orig.object_id.to_string()) {
        if is_root {
          let root_block = doc.root_block_id();
          if !root_block.is_empty() {
            doc.set_block_prop(&root_block, "title", &json!(final_root_name));
          }
        }
        self.save_raw_doc(origin, &new_doc_id.to_string(), &doc)?;
      } else if orig.object_type != "folder" {
        self.save_markdown(origin, new_doc_id, "")?;
      }

      let cloned_view = View {
        id: new_id,
        workspace_id: orig.workspace_id,
        parent_view_id: if is_root {
          orig.parent_view_id
        } else {
          orig
            .parent_view_id
            .and_then(|pid| id_map.get(&pid).copied())
        },
        object_id: new_doc_id,
        object_type: orig.object_type.clone(),
        name: if is_root {
          final_root_name.clone()
        } else {
          orig.name.clone()
        },
        icon: orig.icon.clone().or_else(|| self.view_icon(orig.id)),
        position: if is_root {
          root_position.clone()
        } else {
          orig.position.clone()
        },
        is_deleted: false,
        created_by: orig.created_by,
        created_at: now,
        updated_at: now,
        state_bytes: None,
        encrypted_meta: orig.encrypted_meta.clone(),
      };
      self.save_view(origin, &cloned_view)?;
      if is_root {
        cloned_root = Some(cloned_view);
      }
    }

    cloned_root.ok_or_else(|| "failed to clone view".to_string())
  }

  /// Aggregate deleted views into root-only [`TrashEntry`] rows showing each
  /// deleted root's live ancestor path, descendant counts, and deletion label.
  /// Mirrors Flutter `trash_data.dart::buildTrashEntries` 1:1.
  pub fn build_trash_entries(&self, views: &[View]) -> Vec<TrashEntry> {
    let deleted: Vec<&View> = views.iter().filter(|v| v.is_deleted).collect();
    if deleted.is_empty() {
      return Vec::new();
    }

    let deleted_ids: HashSet<Uuid> = deleted.iter().map(|v| v.id).collect();
    let mut children_of: HashMap<Uuid, Vec<&View>> = HashMap::new();
    for &v in &deleted {
      if let Some(pid) = v.parent_view_id
        && deleted_ids.contains(&pid)
      {
        children_of.entry(pid).or_default().push(v);
      }
    }
    let live_by_id: HashMap<Uuid, &View> = views
      .iter()
      .filter(|v| !v.is_deleted)
      .map(|v| (v.id, v))
      .collect();

    let mut entries = Vec::new();
    for &root in &deleted {
      if root
        .parent_view_id
        .is_some_and(|pid| deleted_ids.contains(&pid))
      {
        continue;
      }
      let (mut child_folders, mut child_pages) = (0usize, 0usize);
      let mut seen = HashSet::from([root.id]);
      let mut stack: Vec<&View> = children_of.get(&root.id).cloned().unwrap_or_default();
      while let Some(node) = stack.pop() {
        if !seen.insert(node.id) {
          continue;
        }
        if node.object_type == "folder" {
          child_folders += 1;
        } else {
          child_pages += 1;
        }
        if let Some(kids) = children_of.get(&node.id) {
          stack.extend(kids.iter().copied());
        }
      }
      entries.push(TrashEntry {
        view: root.clone(),
        original_path: live_ancestor_path(root, &live_by_id),
        child_folders,
        child_pages,
        deleted_label: format_deleted_label(root),
      });
    }
    entries
  }

  // ── Workspaces ──────────────────────────────────────────────────────────

  #[cfg(not(target_arch = "wasm32"))]
  pub fn ensure_local_workspace_for_views(&self, id: Uuid, name: &str) -> Result<(), String> {
    self
      .lock_store()?
      .ensure_local_workspace_for_views(&id.to_string(), name)
      .map_err(|e| e.to_string())
  }

  /// Persist a workspace name under `origin` (creating or updating the
  /// workspace record in SQLite / memory and prefs).
  pub fn save_workspace_name(&self, origin: &str, ws_id: Uuid, name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
      return Err("workspace name must not be empty".to_string());
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
      let store = self.lock_store()?;
      let existing = store.list_workspaces(origin).unwrap_or_default();
      let id_str = ws_id.to_string();
      let (position, role) = if let Some(cur) = existing.iter().find(|w| w.id == id_str) {
        (cur.position.clone(), cur.role.clone())
      } else {
        let max_pos = existing
          .iter()
          .filter_map(|w| w.position.parse::<i64>().ok())
          .max()
          .unwrap_or(0);
        (format!("{:010}", max_pos + 10), "owner".to_string())
      };
      store
        .save_workspace(&LocalWorkspace {
          id: id_str,
          name: trimmed.to_string(),
          position,
          origin: origin.to_string(),
          role,
        })
        .map_err(|e| e.to_string())?;
    }
    #[cfg(target_arch = "wasm32")]
    {
      let mut mem = self.lock_memory()?;
      let key = (origin.to_string(), ws_id);
      let position = mem
        .workspaces
        .get(&key)
        .map(|(_, p)| p.clone())
        .unwrap_or_else(|| {
          let max_pos = mem
            .workspaces
            .iter()
            .filter(|((orig, _), _)| orig == origin)
            .filter_map(|(_, (_, pos))| pos.parse::<i64>().ok())
            .max()
            .unwrap_or(0);
          format!("{:010}", max_pos + 10)
        });
      mem.workspaces.insert(key, (trimmed.to_string(), position));
    }
    let _ = self.set_pref(&format!("workspaceName:{origin}:{ws_id}"), trimmed);
    Ok(())
  }

  /// Mirror an authoritative list of `(workspace_id, name)` entries for `origin`,
  /// preserving their remote order and pruning workspaces removed on the server.
  pub fn replace_origin_workspaces(
    &self,
    origin: &str,
    entries: &[(Uuid, String)],
  ) -> Result<(), String> {
    let keep: HashSet<Uuid> = entries.iter().map(|(id, _)| *id).collect();
    for (existing_id, _) in self.list_workspaces(origin) {
      if !keep.contains(&existing_id) {
        let _ = self.delete_workspace(origin, existing_id);
      }
    }
    for (idx, (ws_id, name)) in entries.iter().enumerate() {
      let trimmed = name.trim();
      if trimmed.is_empty() {
        continue;
      }
      let pos = format!("{:010}", (idx as i64 + 1) * 10);
      #[cfg(not(target_arch = "wasm32"))]
      {
        let store = self.lock_store()?;
        store
          .save_workspace(&LocalWorkspace {
            id: ws_id.to_string(),
            name: trimmed.to_string(),
            position: pos,
            origin: origin.to_string(),
            role: "member".to_string(),
          })
          .map_err(|e| e.to_string())?;
      }
      #[cfg(target_arch = "wasm32")]
      {
        let mut mem = self.lock_memory()?;
        mem
          .workspaces
          .insert((origin.to_string(), *ws_id), (trimmed.to_string(), pos));
      }
      let _ = self.set_pref(&format!("workspaceName:{origin}:{ws_id}"), trimmed);
    }
    Ok(())
  }

  /// List persisted `(workspace_id, name)` entries for `origin`, ordered by
  /// position.
  pub fn list_workspaces(&self, origin: &str) -> Vec<(Uuid, String)> {
    #[cfg(not(target_arch = "wasm32"))]
    {
      let Ok(store) = self.store.lock() else {
        return Vec::new();
      };
      store
        .list_workspaces(origin)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|w| Uuid::parse_str(&w.id).ok().map(|id| (id, w.name)))
        .collect()
    }
    #[cfg(target_arch = "wasm32")]
    {
      let Ok(mem) = self.memory.lock() else {
        return Vec::new();
      };
      let mut rows: Vec<(Uuid, String, String)> = mem
        .workspaces
        .iter()
        .filter(|((orig, _), _)| orig == origin)
        .map(|((_, id), (name, pos))| (*id, name.clone(), pos.clone()))
        .collect();
      rows.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.1.cmp(&b.1)));
      rows.into_iter().map(|(id, name, _)| (id, name)).collect()
    }
  }

  /// Delete a workspace, its views, its documents, and its local preferences.
  pub fn delete_workspace(&self, origin: &str, ws_id: Uuid) -> Result<(), String> {
    let ws_views: Vec<View> = self
      .list_views(origin)
      .into_iter()
      .filter(|v| v.workspace_id == ws_id)
      .collect();

    #[cfg(not(target_arch = "wasm32"))]
    {
      let store = self.lock_store()?;
      for v in &ws_views {
        let _ = store.delete_doc(origin, &v.object_id.to_string());
      }
      store
        .delete_workspace(origin, &ws_id.to_string())
        .map_err(|e| e.to_string())?;
    }
    #[cfg(target_arch = "wasm32")]
    {
      let mut mem = self.lock_memory()?;
      for v in &ws_views {
        mem.views.remove(&(origin.to_string(), v.id));
        mem.trash_batches.remove(&(origin.to_string(), v.id));
        let doc_key = (origin.to_string(), v.object_id.to_string());
        mem.docs.remove(&doc_key);
        mem.versions.remove(&doc_key);
      }
      mem.workspaces.remove(&(origin.to_string(), ws_id));
    }

    for v in &ws_views {
      let _ = self.set_view_icon(v.id, None);
    }
    let _ = self.remove_pref(&format!("favoritePages:{ws_id}"));
    let _ = self.remove_pref(&format!("workspaceName:{origin}:{ws_id}"));
    Ok(())
  }

  // ── Documents, Boards, Version History ──────────────────────────────────

  /// Parse `markdown` through single-source `mica_md::parse_body`, encode into
  /// a [`MicaDoc`], and persist under `(origin, doc_id)`.
  pub fn save_markdown(&self, origin: &str, doc_id: Uuid, markdown: &str) -> Result<(), String> {
    let doc = doc_from_markdown(markdown, Some(self.client_id));
    self.save_raw_doc(origin, &doc_id.to_string(), &doc)
  }

  /// Record a document creation event into the local usage activity ledger.
  pub fn record_doc_created(
    &self,
    origin: &str,
    workspace_id: Uuid,
    doc_id: Uuid,
    source: mica_core::ActivitySource,
    markdown: &str,
  ) {
    let doc = doc_from_markdown(markdown, Some(self.client_id));
    let initial_words = mica_core::word_count::count_doc(&doc).words;
    self.record_activity(
      origin,
      workspace_id,
      doc_id,
      source,
      true,
      0,
      initial_words,
      0,
    );
  }

  /// Persist `markdown` AND record the edit's word delta into the local usage
  /// activity ledger (`local_writing_activity_hourly` on desktop, `MemoryVault`
  /// on `wasm32`).
  pub fn save_markdown_tracked(
    &self,
    origin: &str,
    workspace_id: Uuid,
    doc_id: Uuid,
    markdown: &str,
    source: mica_core::ActivitySource,
  ) -> Result<(), String> {
    let doc_key = doc_id.to_string();
    let prev_words: u64 = {
      #[cfg(not(target_arch = "wasm32"))]
      {
        self
          .lock_store()
          .ok()
          .and_then(|s| s.doc_word_count(origin, &doc_key).ok().flatten())
          .map(|w| w.max(0) as u64)
          .unwrap_or(0)
      }
      #[cfg(target_arch = "wasm32")]
      {
        self
          .load_raw_doc(origin, &doc_key)
          .map(|d| mica_core::word_count::count_doc(&d).words)
          .unwrap_or(0)
      }
    };
    let doc = doc_from_markdown(markdown, Some(self.client_id));
    let next_words = mica_core::word_count::count_doc(&doc).words;
    self.save_raw_doc(origin, &doc_key, &doc)?;

    let added = next_words.saturating_sub(prev_words);
    let deleted = prev_words.saturating_sub(next_words);
    self.record_activity(
      origin,
      workspace_id,
      doc_id,
      source,
      false,
      1,
      added,
      deleted,
    );
    Ok(())
  }

  #[allow(clippy::too_many_arguments)]
  fn record_activity(
    &self,
    origin: &str,
    workspace_id: Uuid,
    doc_id: Uuid,
    source: mica_core::ActivitySource,
    is_created: bool,
    edit_events: u64,
    words_added: u64,
    words_deleted: u64,
  ) {
    let ws_str = workspace_id.to_string();
    let doc_str = doc_id.to_string();
    #[cfg(not(target_arch = "wasm32"))]
    {
      if let Ok(store) = self.lock_store() {
        let _ = store.record_writing_activity(
          origin,
          &ws_str,
          &doc_str,
          source,
          is_created,
          edit_events,
          words_added,
          words_deleted,
        );
      }
    }
    #[cfg(target_arch = "wasm32")]
    {
      if let Ok(mut mem) = self.lock_memory() {
        let now_secs = chrono::Utc::now().timestamp();
        let bucket_hour = now_secs - now_secs.rem_euclid(3_600);
        if let Some((_, _, existing)) = mem.activity.iter_mut().find(|(o, w, r)| {
          o == origin
            && w == &ws_str
            && r.bucket_hour_secs == bucket_hour
            && r.document_id == doc_str
            && r.source == source
        }) {
          existing.is_created |= is_created;
          existing.edit_events = existing.edit_events.saturating_add(edit_events);
          existing.words_added = existing.words_added.saturating_add(words_added);
          existing.words_deleted = existing.words_deleted.saturating_add(words_deleted);
        } else {
          mem.activity.push((
            origin.to_string(),
            ws_str,
            mica_core::HourlyActivityRow {
              bucket_hour_secs: bucket_hour,
              document_id: doc_str,
              source,
              is_created,
              edit_events,
              words_added,
              words_deleted,
            },
          ));
        }
      }
    }
  }

  /// Compute the full [`mica_core::UsageStatsOverview`] for `origin` (local mode).
  pub fn usage_overview(&self, origin: &str) -> Result<mica_core::UsageStatsOverview, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
      let mut overview = {
        let store = self.lock_store()?;
        store
          .usage_overview(origin, &HashMap::new())
          .map_err(|e| e.to_string())?
      };
      // `LocalStore::open` seeds an unused `"local"` placeholder workspace; drop it
      // whenever real UUID workspaces exist (matching `VaultStore::list_workspaces`)
      // so the UI never displays a duplicate empty workspace row.
      let has_uuid_ws = overview
        .workspaces
        .iter()
        .any(|w| Uuid::parse_str(&w.workspace_id).is_ok());
      if has_uuid_ws {
        overview.workspaces.retain(|w| {
          Uuid::parse_str(&w.workspace_id).is_ok()
            || w.live_pages > 0
            || w.folders > 0
            || w.trashed_pages > 0
        });
        overview.summary.workspace_count = overview.workspaces.len() as u64;
      }
      // Prefer user-renamed workspace display names persisted in prefs.
      for ws in &mut overview.workspaces {
        if let Ok(ws_uuid) = Uuid::parse_str(&ws.workspace_id)
          && let Some(custom) = self.get_pref(&format!("workspaceName:{origin}:{ws_uuid}"))
          && !custom.trim().is_empty()
        {
          ws.name = custom;
        }
      }
      Ok(overview)
    }
    #[cfg(target_arch = "wasm32")]
    {
      let mem = self.lock_memory()?;
      let mut summary = mica_core::UsageSummary::default();
      let mut health = mica_core::UsageHealth::default();
      let mut workspaces = Vec::new();
      let mut ws_ids: Vec<(Uuid, String)> = mem
        .workspaces
        .iter()
        .filter(|((o, _), _)| o == origin)
        .map(|((_, id), (name, _))| (*id, name.clone()))
        .collect();
      let mut seen_ws: HashSet<Uuid> = ws_ids.iter().map(|(id, _)| *id).collect();
      for ((o, _), v) in &mem.views {
        if o == origin && seen_ws.insert(v.workspace_id) {
          let label = self
            .get_pref(&format!("workspaceName:{origin}:{}", v.workspace_id))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| t!("Mica 本地工作区").to_string());
          ws_ids.push((v.workspace_id, label));
        }
      }
      ws_ids.sort_by(|a, b| a.1.cmp(&b.1));
      for (ws_id, ws_name) in ws_ids {
        let mut live_pages = 0u64;
        let mut folders = 0u64;
        let mut trashed_pages = 0u64;
        let mut words = 0u64;
        let mut chars = 0u64;
        let mut empty_pages = 0u64;
        let mut storage_bytes = 0u64;
        for ((o, _), v) in &mem.views {
          if o != origin || v.workspace_id != ws_id {
            continue;
          }
          if v.is_deleted {
            if v.object_type != "folder" {
              trashed_pages += 1;
            }
          } else if v.object_type == "folder" {
            folders += 1;
          } else {
            live_pages += 1;
            let key = (origin.to_string(), v.object_id.to_string());
            let wc = mem
              .docs
              .get(&key)
              .and_then(|bytes| {
                storage_bytes = storage_bytes.saturating_add(bytes.len() as u64);
                MicaDoc::from_update(bytes).ok()
              })
              .map(|d| mica_core::word_count::count_doc(&d))
              .unwrap_or_default();
            words = words.saturating_add(wc.words);
            chars = chars.saturating_add(wc.chars);
            if wc.words == 0 {
              empty_pages += 1;
            }
          }
        }
        summary.workspace_count += 1;
        summary.folder_count += folders;
        summary.live_page_count += live_pages;
        summary.trashed_page_count += trashed_pages;
        summary.total_words += words;
        summary.total_chars += chars;
        summary.storage_bytes = summary.storage_bytes.saturating_add(storage_bytes);
        health.empty_pages += empty_pages;
        health.orphan_pages += live_pages;
        workspaces.push(mica_core::WorkspaceUsageItem {
          workspace_id: ws_id.to_string(),
          name: ws_name,
          role: "owner".to_string(),
          live_pages,
          folders,
          trashed_pages,
          words,
          chars,
          image_count: 0,
          attachment_count: 0,
          storage_bytes,
          quota_bytes: 0,
          link_edges: 0,
          orphan_pages: live_pages,
          empty_pages,
          public_shares: 0,
          unresolved_comments: 0,
          updated_at: None,
        });
      }
      Ok(mica_core::UsageStatsOverview {
        generated_at: mica_core::usage_stats::format_unix_rfc3339(chrono::Utc::now().timestamp()),
        summary,
        health,
        workspaces,
      })
    }
  }

  /// Compute [`mica_core::UsageStatsActivity`] for `origin` folded into the
  /// user's local timezone offset (`tz_offset_minutes`).
  pub fn usage_activity(
    &self,
    origin: &str,
    range_label: &str,
    tz_offset_minutes: i32,
    workspace_id: Option<&str>,
    include_imports: bool,
  ) -> Result<mica_core::UsageStatsActivity, String> {
    let (canonical, range_days) =
      mica_core::usage_stats::parse_activity_range(Some(range_label)).unwrap_or(("30d", 30));
    #[cfg(not(target_arch = "wasm32"))]
    {
      let store = self.lock_store()?;
      store
        .usage_activity(
          origin,
          canonical,
          range_days,
          tz_offset_minutes,
          workspace_id,
          include_imports,
        )
        .map_err(|e| e.to_string())
    }
    #[cfg(target_arch = "wasm32")]
    {
      let mem = self.lock_memory()?;
      let rows: Vec<mica_core::HourlyActivityRow> = mem
        .activity
        .iter()
        .filter(|(o, w, _)| o == origin && workspace_id.is_none_or(|ws| ws == w))
        .map(|(_, _, r)| r.clone())
        .collect();
      let tracking_since = rows.iter().map(|r| r.bucket_hour_secs).min();
      Ok(mica_core::usage_stats::fold_hourly_to_daily(
        &rows,
        &[],
        tracking_since,
        canonical,
        range_days,
        180,
        tz_offset_minutes,
        workspace_id.map(str::to_string),
        include_imports,
        chrono::Utc::now().timestamp(),
      ))
    }
  }

  /// Load `(origin, doc_id)` as a [`MicaDoc`] and serialize its body through
  /// single-source `mica_md::serialize_body`.
  pub fn load_markdown(&self, origin: &str, doc_id: Uuid) -> Option<String> {
    Some(markdown_from_doc(
      &self.load_raw_doc(origin, &doc_id.to_string())?,
    ))
  }

  /// Replace the links of the stored page for which `f` returns another one, without
  /// counting it as an edit. True when any changed.
  pub fn rewrite_links(
    &self,
    origin: &str,
    doc_id: Uuid,
    f: impl Fn(&str) -> Option<String>,
  ) -> Result<bool, String> {
    let key = doc_id.to_string();
    #[cfg(not(target_arch = "wasm32"))]
    {
      let store = self.lock_store()?;
      let done = store.rewrite_links(origin, &key, self.client_id, f);
      done.map_err(|e| e.to_string())
    }
    #[cfg(target_arch = "wasm32")]
    {
      let Some(mut doc) = self.load_raw_doc(origin, &key) else {
        return Ok(false);
      };
      if !doc.rewrite_links(f) {
        return Ok(false);
      }
      let state = doc.encode_state();
      let mut mem = self.lock_memory()?;
      mem.docs.insert((origin.to_string(), key), state);
      Ok(true)
    }
  }

  /// Merge `edits` into the stored page. A page that is gone needs none.
  pub fn merge_page_edits(
    &self,
    origin: &str,
    doc_id: Uuid,
    edits: &[crate::page_edit::PageEdit],
  ) -> Result<(), String> {
    let key = doc_id.to_string();
    let Some(mut doc) = self.load_raw_doc(origin, &key) else {
      return Ok(());
    };
    if crate::page_edit::apply_page_edits(&mut doc, edits).is_none() {
      return Ok(());
    }
    self.save_raw_doc(origin, &key, &doc)
  }

  /// Folder of the desktop files; none on the web and in memory.
  pub fn data_dir(&self) -> Option<std::path::PathBuf> {
    #[cfg(not(target_arch = "wasm32"))]
    return Some(self.prefs.lock().ok()?.path.as_ref()?.parent()?.to_owned());
    #[cfg(target_arch = "wasm32")]
    None
  }

  /// Load `(origin, doc_id)` as a bounded [`crate::DocThumbPreview`] directly
  /// from its cached CRDT blocks without a full Markdown serialize/parse round-trip.
  pub fn load_doc_preview(&self, origin: &str, doc_id: Uuid) -> Option<crate::DocThumbPreview> {
    let doc = self.load_raw_doc(origin, &doc_id.to_string())?;
    let preview = crate::extract_doc_thumb_preview(&doc.to_blocks());
    (!preview.is_empty()).then_some(preview)
  }

  /// Search all cached views and document snapshots under `origin` (across all
  /// workspaces belonging to that origin), preferring `prefer_workspace`.
  pub fn search_origin(
    &self,
    origin: &str,
    prefer_workspace: Option<Uuid>,
    query: &str,
    limit: usize,
  ) -> Vec<VaultSearchHit> {
    self.search_origin_scoped(origin, None, prefer_workspace, query, limit)
  }

  /// Search cached views and document snapshots under `origin`, optionally
  /// scoped strictly to `only_workspace` or spanning all workspaces while
  /// preferring `prefer_workspace`.
  pub fn search_origin_scoped(
    &self,
    origin: &str,
    only_workspace: Option<Uuid>,
    prefer_workspace: Option<Uuid>,
    query: &str,
    limit: usize,
  ) -> Vec<VaultSearchHit> {
    let trimmed = query.trim();
    if trimmed.is_empty() || limit == 0 {
      return Vec::new();
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
      let only_str = only_workspace.map(|id| id.to_string());
      let pref_str = prefer_workspace.map(|id| id.to_string());
      let Ok(store) = self.lock_store() else {
        return Vec::new();
      };
      let Ok(rows) = store.search_origin_scoped(
        origin,
        only_str.as_deref(),
        pref_str.as_deref(),
        trimmed,
        limit,
      ) else {
        return Vec::new();
      };
      rows
        .into_iter()
        .filter_map(|h| {
          Some(VaultSearchHit {
            view_id: Uuid::parse_str(&h.view_id).ok()?,
            object_id: Uuid::parse_str(&h.object_id).ok()?,
            workspace_id: Uuid::parse_str(&h.workspace_id).ok()?,
            name: h.name,
            parent_view_id: h.parent_id.and_then(|s| Uuid::parse_str(&s).ok()),
            is_folder: h.is_folder,
            title_match: h.title_match,
            snippet: h.snippet,
          })
        })
        .collect()
    }
    #[cfg(target_arch = "wasm32")]
    {
      let Ok(mem) = self.lock_memory() else {
        return Vec::new();
      };
      let needle = trimmed.to_lowercase();
      let mut out = Vec::new();
      for ((orig, _), v) in &mem.views {
        if orig != origin || v.is_deleted || only_workspace.is_some_and(|w| v.workspace_id != w) {
          continue;
        }
        let is_folder = v.object_type == "folder";
        let title_match = v.name.to_lowercase().contains(&needle);
        let mut body_snippet = String::new();
        if !is_folder
          && let Some(bytes) = mem.docs.get(&(origin.to_string(), v.object_id.to_string()))
          && let Ok(doc) = MicaDoc::from_update(bytes)
        {
          let blocks = doc.to_blocks();
          let text =
            mica_core::search_text::content_text_from_blocks(&blocks, Some(&doc.root_block_id()));
          if let Some(snip) = mica_core::search_text::snippet(&text, trimmed) {
            body_snippet = snip;
          }
        }
        if title_match || !body_snippet.is_empty() {
          out.push(VaultSearchHit {
            view_id: v.id,
            object_id: v.object_id,
            workspace_id: v.workspace_id,
            name: v.name.clone(),
            parent_view_id: v.parent_view_id,
            is_folder,
            title_match,
            snippet: body_snippet,
          });
        }
      }
      out.sort_by(|a, b| {
        b.title_match
          .cmp(&a.title_match)
          .then_with(|| {
            (Some(b.workspace_id) == prefer_workspace)
              .cmp(&(Some(a.workspace_id) == prefer_workspace))
          })
          .then_with(|| b.is_folder.cmp(&a.is_folder))
          .then_with(|| a.name.cmp(&b.name))
      });
      out.truncate(limit);
      out
    }
  }

  /// Refresh any stale SQLite search projections under `origin` so the first
  /// search query after edits does not stall decoding yrs snapshots.
  pub fn warm_origin_projections(&self, origin: &str) {
    #[cfg(not(target_arch = "wasm32"))]
    {
      if let Ok(store) = self.lock_store() {
        let _ = store.warm_origin_projections(origin);
      }
    }
    #[cfg(target_arch = "wasm32")]
    {
      let _ = origin;
    }
  }

  /// Run [`Self::warm_origin_projections`] on a background OS thread (native)
  /// so opening the search modal never blocks the UI thread.
  pub async fn warm_origin_projections_async(&self, origin: String) {
    #[cfg(not(target_arch = "wasm32"))]
    {
      let vault = self.clone();
      crate::net::run_blocking(move || vault.warm_origin_projections(&origin)).await;
    }
    #[cfg(target_arch = "wasm32")]
    {
      let _ = origin;
    }
  }

  /// Run [`Self::search_origin_scoped`] on a background OS thread (native) so
  /// SQLite full-text scans never block the UI thread; executes directly
  /// in-memory on `wasm32`.
  pub async fn search_origin_scoped_async(
    &self,
    origin: String,
    only_workspace: Option<Uuid>,
    prefer_workspace: Option<Uuid>,
    query: String,
    limit: usize,
  ) -> Vec<VaultSearchHit> {
    if query.trim().is_empty() || limit == 0 {
      return Vec::new();
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
      let vault = self.clone();
      crate::net::run_blocking(move || {
        vault.search_origin_scoped(&origin, only_workspace, prefer_workspace, &query, limit)
      })
      .await
    }
    #[cfg(target_arch = "wasm32")]
    {
      self.search_origin_scoped(&origin, only_workspace, prefer_workspace, &query, limit)
    }
  }

  /// Persist whiteboard JSON inside a dedicated [`MicaDoc`] (single `"board"`
  /// block) under a namespaced key so it survives restarts cleanly.
  pub fn save_board_json(&self, origin: &str, board_id: &str, json: &str) -> Result<(), String> {
    let key = board_doc_key(board_id)?;
    let doc = doc_from_board_json(board_id, json, Some(self.client_id));
    self.save_raw_doc(origin, &key, &doc)
  }

  /// Load previously saved whiteboard JSON for `(origin, board_id)`.
  pub fn load_board_json(&self, origin: &str, board_id: &str) -> Option<String> {
    board_json_from_doc(&self.load_raw_doc(origin, &board_doc_key(board_id).ok()?)?)
  }

  /// Pin the document's current persisted snapshot as a named version
  /// checkpoint.
  pub fn create_version_snapshot(
    &self,
    origin: &str,
    doc_id: Uuid,
    label: Option<&str>,
  ) -> Result<(), String> {
    let effective_label = label
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .unwrap_or(DEFAULT_VERSION_LABEL);
    let doc_key = doc_id.to_string();

    #[cfg(not(target_arch = "wasm32"))]
    {
      let created = self
        .lock_store()?
        .create_local_version(origin, &doc_key, effective_label)
        .map_err(|e| e.to_string())?;
      if created.is_none() {
        return Err(format!("document {doc_id} has no saved snapshot yet"));
      }
      Ok(())
    }
    #[cfg(target_arch = "wasm32")]
    {
      let mut mem = self.lock_memory()?;
      let map_key = (origin.to_string(), doc_key);
      let Some(state) = mem.docs.get(&map_key).cloned() else {
        return Err(format!("document {doc_id} has no saved snapshot yet"));
      };
      mem
        .versions
        .entry(map_key)
        .or_default()
        .push((Some(effective_label.to_string()), state));
      Ok(())
    }
  }

  /// Return the number of stored versions (auto + named) for `(origin, doc_id)`.
  pub fn list_version_count(&self, origin: &str, doc_id: Uuid) -> usize {
    self.list_versions(origin, doc_id).len()
  }

  /// Return version summaries (`version_id`, `label`, `created_at_ms`) newest first.
  pub fn list_versions(&self, origin: &str, doc_id: Uuid) -> Vec<(String, String, i64)> {
    let doc_key = doc_id.to_string();
    #[cfg(not(target_arch = "wasm32"))]
    {
      let Ok(store) = self.store.lock() else {
        return Vec::new();
      };
      store
        .list_local_versions(origin, &doc_key)
        .unwrap_or_default()
        .into_iter()
        .map(|v| {
          (
            v.id,
            v.label.unwrap_or_else(|| t!("自动快照").to_string()),
            v.created_at,
          )
        })
        .collect()
    }
    #[cfg(target_arch = "wasm32")]
    {
      let Ok(mem) = self.memory.lock() else {
        return Vec::new();
      };
      mem
        .versions
        .get(&(origin.to_string(), doc_key))
        .map(|list| {
          list
            .iter()
            .enumerate()
            .rev()
            .map(|(idx, (lbl, _))| {
              (
                idx.to_string(),
                lbl.clone().unwrap_or_else(|| t!("自动快照").to_string()),
                0i64,
              )
            })
            .collect()
        })
        .unwrap_or_default()
    }
  }

  /// Load a stored version snapshot as Markdown WITHOUT mutating the live
  /// document (used for read-only Version History diff previews).
  pub fn load_version_markdown(
    &self,
    origin: &str,
    doc_id: Uuid,
    version_id: &str,
  ) -> Result<String, String> {
    let doc_key = doc_id.to_string();
    #[cfg(not(target_arch = "wasm32"))]
    {
      let state = self
        .lock_store()?
        .local_version_state(origin, &doc_key, version_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("version {version_id} not found"))?;
      let doc = std::panic::catch_unwind(|| MicaDoc::from_update(&state))
        .map_err(|_| format!("corrupt version snapshot {version_id}"))?
        .map_err(|e| e.to_string())?;
      Ok(markdown_from_doc(&doc))
    }
    #[cfg(target_arch = "wasm32")]
    {
      let mem = self.lock_memory()?;
      let idx: usize = version_id
        .parse()
        .map_err(|_| format!("invalid version id {version_id}"))?;
      let state = mem
        .versions
        .get(&(origin.to_string(), doc_key))
        .and_then(|list| list.get(idx))
        .map(|(_, bytes)| bytes.clone())
        .ok_or_else(|| format!("version {version_id} not found"))?;
      let doc = MicaDoc::from_update(&state).map_err(|e| e.to_string())?;
      Ok(markdown_from_doc(&doc))
    }
  }

  /// Restore a stored version by id and return its serialized Markdown.
  pub fn restore_version_markdown(
    &self,
    origin: &str,
    doc_id: Uuid,
    version_id: &str,
  ) -> Result<String, String> {
    let doc_key = doc_id.to_string();
    #[cfg(not(target_arch = "wasm32"))]
    {
      let restored = self
        .lock_store()?
        .restore_local_version(origin, &doc_key, version_id, self.client_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("version {version_id} not found"))?;
      Ok(markdown_from_doc(&restored))
    }
    #[cfg(target_arch = "wasm32")]
    {
      let mut mem = self.lock_memory()?;
      let idx: usize = version_id
        .parse()
        .map_err(|_| format!("invalid version id {version_id}"))?;
      let map_key = (origin.to_string(), doc_key);
      let state = mem
        .versions
        .get(&map_key)
        .and_then(|list| list.get(idx))
        .map(|(_, bytes)| bytes.clone())
        .ok_or_else(|| format!("version {version_id} not found"))?;
      let doc = MicaDoc::from_update(&state).map_err(|e| e.to_string())?;
      mem.docs.insert(map_key, state);
      Ok(markdown_from_doc(&doc))
    }
  }

  fn save_raw_doc(&self, origin: &str, doc_key: &str, doc: &MicaDoc) -> Result<(), String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
      self
        .lock_store()?
        .save_doc(origin, doc_key, doc)
        .map_err(|e| e.to_string())
    }
    #[cfg(target_arch = "wasm32")]
    {
      let mut mem = self.lock_memory()?;
      let state = doc.encode_state();
      let map_key = (origin.to_string(), doc_key.to_string());
      if origin == DEFAULT_ORIGIN
        && mem.docs.get(&map_key) != Some(&state)
        && let Ok(doc_id) = Uuid::parse_str(doc_key)
      {
        let now = chrono::Utc::now();
        for ((owner, _), row) in &mut mem.views {
          if owner == origin && row.object_id == doc_id {
            row.updated_at = now;
          }
        }
      }
      mem.docs.insert(map_key.clone(), state.clone());
      let entry = mem.versions.entry(map_key).or_default();
      if entry.is_empty() {
        entry.push((None, state));
      }
      Ok(())
    }
  }

  fn load_raw_doc(&self, origin: &str, doc_key: &str) -> Option<MicaDoc> {
    #[cfg(not(target_arch = "wasm32"))]
    {
      self
        .store
        .lock()
        .ok()?
        .load_doc(origin, doc_key, self.client_id)
        .ok()?
    }
    #[cfg(target_arch = "wasm32")]
    {
      let mem = self.memory.lock().ok()?;
      let bytes = mem.docs.get(&(origin.to_string(), doc_key.to_string()))?;
      MicaDoc::from_update_with_client_id(bytes, Some(self.client_id)).ok()
    }
  }
}

mod helpers;
mod prefs;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use helpers::resolve_default_vault_path;
use helpers::*;

#[cfg(test)]
mod tests;
