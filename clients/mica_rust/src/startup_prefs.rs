//! Startup & workspace opening preferences (`#206`, Notion-inspired):
//! - **Startup behavior** (`startupBehavior`):
//!   - [`StartupBehavior::ContinuePrevious`] (default): restore last workspace, open tabs,
//!     and active page when launching Mica.
//!   - [`StartupBehavior::DefaultPage`]: launch according to [`DefaultPageChoice`].
//! - **Default page** (`defaultPage`):
//!   - [`DefaultPageChoice::LastVisited`] (default): open the last visited page in the
//!     workspace (falling back to the first page in the sidebar).
//!   - [`DefaultPageChoice::FirstInSidebar`]: open the first live page in sidebar tree order.
//!   - [`DefaultPageChoice::WorkspaceHome`]: show the workspace home / empty view.

use mica_api_types::View;
use mica_client::{PageTreeModel, storage::VaultStore};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{OpenTab, cloud_sync::is_page_view};

pub const PREF_STARTUP_BEHAVIOR: &str = "startupBehavior";
pub const PREF_DEFAULT_PAGE: &str = "defaultPage";
const MAX_SAVED_TABS: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StartupBehavior {
  #[default]
  ContinuePrevious,
  DefaultPage,
}

impl StartupBehavior {
  pub fn as_pref_str(self) -> &'static str {
    match self {
      Self::ContinuePrevious => "continue",
      Self::DefaultPage => "default_page",
    }
  }

  pub fn from_pref_str(raw: Option<&str>) -> Self {
    match raw.map(str::trim) {
      Some("default_page") => Self::DefaultPage,
      _ => Self::ContinuePrevious,
    }
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DefaultPageChoice {
  #[default]
  LastVisited,
  FirstInSidebar,
  WorkspaceHome,
}

impl DefaultPageChoice {
  pub fn as_pref_str(self) -> &'static str {
    match self {
      Self::LastVisited => "last_visited",
      Self::FirstInSidebar => "first_in_sidebar",
      Self::WorkspaceHome => "home",
    }
  }

  pub fn from_pref_str(raw: Option<&str>) -> Self {
    match raw.map(str::trim) {
      Some("first_in_sidebar") => Self::FirstInSidebar,
      Some("home") => Self::WorkspaceHome,
      _ => Self::LastVisited,
    }
  }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct SavedTabsSnapshot {
  docs: Vec<Uuid>,
  active: usize,
}

/// Resolved tabs + active page plan when opening or restoring a workspace.
#[derive(Clone)]
pub(crate) struct OpeningPlan {
  pub tabs: Vec<OpenTab>,
  pub active_idx: usize,
}

impl OpeningPlan {
  pub fn empty() -> Self {
    Self {
      tabs: Vec::new(),
      active_idx: 0,
    }
  }

  pub fn active_doc_id(&self) -> Option<Uuid> {
    self.tabs.get(self.active_idx).map(|t| t.doc_id)
  }

  pub fn active_title(&self) -> String {
    self
      .tabs
      .get(self.active_idx)
      .map(|t| t.title.clone())
      .unwrap_or_default()
  }
}

pub fn load_startup_behavior(vault: &VaultStore) -> StartupBehavior {
  StartupBehavior::from_pref_str(vault.get_pref(PREF_STARTUP_BEHAVIOR).as_deref())
}

pub fn save_startup_behavior(vault: &VaultStore, behavior: StartupBehavior) {
  let _ = vault.set_pref(PREF_STARTUP_BEHAVIOR, behavior.as_pref_str());
}

pub fn load_default_page(vault: &VaultStore) -> DefaultPageChoice {
  DefaultPageChoice::from_pref_str(vault.get_pref(PREF_DEFAULT_PAGE).as_deref())
}

pub fn save_default_page(vault: &VaultStore, choice: DefaultPageChoice) {
  let _ = vault.set_pref(PREF_DEFAULT_PAGE, choice.as_pref_str());
}

fn last_workspace_key(origin: &str) -> String {
  format!("lastWorkspace:{origin}")
}

fn last_doc_key(origin: &str, ws_id: Uuid) -> String {
  format!("lastDoc:{origin}:{ws_id}")
}

fn last_tabs_key(origin: &str, ws_id: Uuid) -> String {
  format!("lastTabs:{origin}:{ws_id}")
}

pub fn load_last_workspace(vault: &VaultStore, origin: &str) -> Option<Uuid> {
  vault
    .get_pref(&last_workspace_key(origin))
    .and_then(|s| Uuid::parse_str(s.trim()).ok())
    .filter(|id| !id.is_nil())
}

pub fn save_last_workspace(vault: &VaultStore, origin: &str, ws_id: Uuid) {
  if origin.trim().is_empty() || ws_id.is_nil() {
    return;
  }
  let _ = vault.set_pref(&last_workspace_key(origin), &ws_id.to_string());
}

pub fn load_last_doc(vault: &VaultStore, origin: &str, ws_id: Uuid) -> Option<Uuid> {
  if ws_id.is_nil() {
    return None;
  }
  vault
    .get_pref(&last_doc_key(origin, ws_id))
    .and_then(|s| Uuid::parse_str(s.trim()).ok())
    .filter(|id| !id.is_nil())
}

pub fn save_last_doc(vault: &VaultStore, origin: &str, ws_id: Uuid, doc_id: Uuid) {
  if origin.trim().is_empty() || ws_id.is_nil() || doc_id.is_nil() {
    return;
  }
  let _ = vault.set_pref(&last_doc_key(origin, ws_id), &doc_id.to_string());
}

pub fn load_saved_tabs(
  vault: &VaultStore,
  origin: &str,
  ws_id: Uuid,
) -> Option<(Vec<Uuid>, usize)> {
  if ws_id.is_nil() {
    return None;
  }
  let raw = vault.get_pref(&last_tabs_key(origin, ws_id))?;
  let snap: SavedTabsSnapshot = serde_json::from_str(&raw).ok()?;
  if snap.docs.is_empty() {
    return None;
  }
  Some((snap.docs, snap.active))
}

pub(crate) fn save_open_tabs(
  vault: &VaultStore,
  origin: &str,
  ws_id: Uuid,
  tabs: &[OpenTab],
  active_idx: usize,
) {
  if origin.trim().is_empty() || ws_id.is_nil() {
    return;
  }
  let docs: Vec<Uuid> = tabs
    .iter()
    .map(|t| t.doc_id)
    .filter(|id| !id.is_nil())
    .take(MAX_SAVED_TABS)
    .collect();
  let snap = SavedTabsSnapshot {
    active: if docs.is_empty() {
      0
    } else {
      active_idx.min(docs.len() - 1)
    },
    docs,
  };
  if let Ok(raw) = serde_json::to_string(&snap) {
    let _ = vault.set_pref(&last_tabs_key(origin, ws_id), &raw);
  }
}

/// Find the first live page in visual sidebar tree order (matching the sidebar
/// top-to-bottom DFS order rather than arbitrary SQL/JSON iteration order).
pub fn first_sidebar_page(views: &[View]) -> Option<&View> {
  let tree = PageTreeModel::new(views.to_vec());
  let first_view_id = tree
    .all_live_rows()
    .into_iter()
    .find(|r| !r.is_folder)
    .map(|r| r.view_id);
  first_view_id
    .and_then(|vid| views.iter().find(|v| v.id == vid && !v.is_deleted))
    .or_else(|| views.iter().find(|v| is_page_view(v) && !v.is_deleted))
}

/// Hint which document ID (if any) cloud bootstrap should eagerly fetch for
/// `(origin, ws_id)` according to the user's startup preferences.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootstrapDocHint {
  /// Prefer fetching a specific remembered document (falling back to first sidebar page if gone).
  Specific(Uuid),
  /// Fetch the first page in sidebar order.
  FirstInSidebar,
  /// Stay on workspace home and do not eagerly open a document.
  WorkspaceHome,
}

pub fn preferred_bootstrap_doc(
  vault: &VaultStore,
  origin: &str,
  ws_id: Uuid,
  is_startup: bool,
) -> BootstrapDocHint {
  let startup = load_startup_behavior(vault);
  let default_page = load_default_page(vault);
  if is_startup && startup == StartupBehavior::ContinuePrevious {
    if let Some((docs, active)) = load_saved_tabs(vault, origin, ws_id)
      && let Some(&doc_id) = docs.get(active.min(docs.len().saturating_sub(1)))
    {
      return BootstrapDocHint::Specific(doc_id);
    }
    return load_last_doc(vault, origin, ws_id)
      .map(BootstrapDocHint::Specific)
      .unwrap_or(BootstrapDocHint::FirstInSidebar);
  }
  match default_page {
    DefaultPageChoice::LastVisited => load_last_doc(vault, origin, ws_id)
      .map(BootstrapDocHint::Specific)
      .unwrap_or(BootstrapDocHint::FirstInSidebar),
    DefaultPageChoice::FirstInSidebar => BootstrapDocHint::FirstInSidebar,
    DefaultPageChoice::WorkspaceHome => BootstrapDocHint::WorkspaceHome,
  }
}

/// Resolve the opening tabs and active document when opening a workspace at
/// startup (`is_startup = true`) or during an interactive workspace switch
/// (`is_startup = false`).
pub(crate) fn resolve_opening_plan(
  vault: &VaultStore,
  origin: &str,
  ws_id: Uuid,
  views: &[View],
  explicit_doc: Option<Uuid>,
  is_startup: bool,
) -> OpeningPlan {
  let find_live_doc = |doc_id: Uuid| -> Option<&View> {
    views
      .iter()
      .find(|r| is_page_view(r) && !r.is_deleted && r.object_id == doc_id)
  };

  if let Some(doc_id) = explicit_doc
    && let Some(page) = find_live_doc(doc_id)
  {
    return OpeningPlan {
      tabs: vec![OpenTab::single(page.object_id, page.name.clone())],
      active_idx: 0,
    };
  }

  let startup = load_startup_behavior(vault);
  let default_page = load_default_page(vault);

  if is_startup && startup == StartupBehavior::ContinuePrevious {
    if let Some((saved_docs, saved_active)) = load_saved_tabs(vault, origin, ws_id) {
      let mut restored = Vec::new();
      let mut mapped_active = None;
      for (i, doc_id) in saved_docs.into_iter().enumerate() {
        if let Some(page) = find_live_doc(doc_id) {
          if i == saved_active {
            mapped_active = Some(restored.len());
          }
          restored.push(OpenTab::single(page.object_id, page.name.clone()));
        }
      }
      if !restored.is_empty() {
        let active_idx = mapped_active.unwrap_or_else(|| saved_active.min(restored.len() - 1));
        return OpeningPlan {
          tabs: restored,
          active_idx,
        };
      }
    }
    if let Some(last_id) = load_last_doc(vault, origin, ws_id)
      && let Some(page) = find_live_doc(last_id)
    {
      return OpeningPlan {
        tabs: vec![OpenTab::single(page.object_id, page.name.clone())],
        active_idx: 0,
      };
    }
    return match first_sidebar_page(views) {
      Some(page) => OpeningPlan {
        tabs: vec![OpenTab::single(page.object_id, page.name.clone())],
        active_idx: 0,
      },
      None => OpeningPlan::empty(),
    };
  }

  match default_page {
    DefaultPageChoice::WorkspaceHome => OpeningPlan::empty(),
    DefaultPageChoice::LastVisited => {
      let page = load_last_doc(vault, origin, ws_id)
        .and_then(find_live_doc)
        .or_else(|| first_sidebar_page(views));
      match page {
        Some(p) => OpeningPlan {
          tabs: vec![OpenTab::single(p.object_id, p.name.clone())],
          active_idx: 0,
        },
        None => OpeningPlan::empty(),
      }
    }
    DefaultPageChoice::FirstInSidebar => match first_sidebar_page(views) {
      Some(p) => OpeningPlan {
        tabs: vec![OpenTab::single(p.object_id, p.name.clone())],
        active_idx: 0,
      },
      None => OpeningPlan::empty(),
    },
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use chrono::Utc;

  fn page(ws: Uuid, name: &str, pos: &str) -> View {
    let id = Uuid::new_v4();
    View {
      id,
      workspace_id: ws,
      parent_view_id: None,
      object_id: id,
      object_type: "page".to_string(),
      name: name.to_string(),
      icon: None,
      position: pos.to_string(),
      is_deleted: false,
      created_by: Uuid::nil(),
      created_at: Utc::now(),
      updated_at: Utc::now(),
      state_bytes: None,
      encrypted_meta: None,
    }
  }

  #[test]
  fn startup_continue_restores_saved_tabs_and_active_index() {
    let vault = VaultStore::in_memory();
    let ws = Uuid::new_v4();
    let p1 = page(ws, "IPsecVPN", "0001");
    let p2 = page(ws, "架构设计", "0002");
    let p3 = page(ws, "周报", "0003");
    let views = vec![p1.clone(), p2.clone(), p3.clone()];

    save_last_doc(&vault, "local", ws, p3.object_id);
    save_open_tabs(
      &vault,
      "local",
      ws,
      &[
        OpenTab::single(p2.object_id, p2.name.clone()),
        OpenTab::single(p3.object_id, p3.name.clone()),
      ],
      1,
    );

    let plan = resolve_opening_plan(&vault, "local", ws, &views, None, true);
    assert_eq!(plan.tabs.len(), 2);
    assert_eq!(plan.active_idx, 1);
    assert_eq!(plan.active_doc_id(), Some(p3.object_id));
  }

  #[test]
  fn startup_default_page_honors_last_visited_first_in_sidebar_and_home() {
    let vault = VaultStore::in_memory();
    let ws = Uuid::new_v4();
    let p1 = page(ws, "First", "0001");
    let p2 = page(ws, "Second", "0002");
    let views = vec![p1.clone(), p2.clone()];

    save_last_doc(&vault, "local", ws, p2.object_id);
    save_startup_behavior(&vault, StartupBehavior::DefaultPage);

    save_default_page(&vault, DefaultPageChoice::LastVisited);
    let last = resolve_opening_plan(&vault, "local", ws, &views, None, true);
    assert_eq!(last.active_doc_id(), Some(p2.object_id));
    assert_eq!(last.tabs.len(), 1);

    save_default_page(&vault, DefaultPageChoice::FirstInSidebar);
    let first = resolve_opening_plan(&vault, "local", ws, &views, None, true);
    assert_eq!(first.active_doc_id(), Some(p1.object_id));
    assert_eq!(first.tabs.len(), 1);

    save_default_page(&vault, DefaultPageChoice::WorkspaceHome);
    let home = resolve_opening_plan(&vault, "local", ws, &views, None, true);
    assert!(home.tabs.is_empty());
    assert_eq!(home.active_doc_id(), None);
  }

  #[test]
  fn deleted_saved_tabs_are_pruned_and_fallback_to_first_live_page() {
    let vault = VaultStore::in_memory();
    let ws = Uuid::new_v4();
    let p1 = page(ws, "Alive", "0001");
    let gone = Uuid::new_v4();
    save_open_tabs(
      &vault,
      "local",
      ws,
      &[OpenTab::single(gone, "Gone".into())],
      0,
    );
    save_last_doc(&vault, "local", ws, gone);

    let plan = resolve_opening_plan(&vault, "local", ws, std::slice::from_ref(&p1), None, true);
    assert_eq!(plan.active_doc_id(), Some(p1.object_id));
  }
}
