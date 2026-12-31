//! Workspace page-tree ViewModel backed directly by `mica_core::tree_rules`.
//!
//! Enforces the single-authority invariant: folders are the only containers and
//! pages are always leaves; cycle checks mirror `mica_core::tree_rules`.

use crate::t;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use mica_api_types::View;
use mica_core::tree_rules::{MissingParent, ParentLookup, ParentRefusal, judge_parent};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Flattened visible row for virtualized sidebar rendering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeRow {
  pub view_id: Uuid,
  pub object_id: Uuid,
  pub name: String,
  pub icon: Option<String>,
  pub is_folder: bool,
  pub depth: usize,
  pub has_children: bool,
  pub expanded: bool,
  pub parent_view_id: Option<Uuid>,
}

/// Sort dimension for the sidebar page tree and folder overview.
///
/// Non-manual modes are strictly read-only view projections: they never mutate
/// persisted `View.position`, so returning to [`TreeSortMode::Manual`] always
/// restores the exact manual order without loss or scrambling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TreeSortMode {
  #[default]
  Manual,
  Title,
  Created,
  Updated,
  Visited,
  Kind,
}

impl TreeSortMode {
  pub const ALL: &'static [TreeSortMode] = &[
    TreeSortMode::Manual,
    TreeSortMode::Title,
    TreeSortMode::Created,
    TreeSortMode::Updated,
    TreeSortMode::Visited,
    TreeSortMode::Kind,
  ];

  pub const fn default_ascending(self) -> bool {
    matches!(self, Self::Manual | Self::Title | Self::Kind)
  }

  pub const fn key(self) -> &'static str {
    match self {
      Self::Manual => "manual",
      Self::Title => "title",
      Self::Created => "created",
      Self::Updated => "updated",
      Self::Visited => "visited",
      Self::Kind => "kind",
    }
  }

  pub fn parse_key(raw: &str) -> Option<Self> {
    match raw.trim().to_ascii_lowercase().as_str() {
      "manual" => Some(Self::Manual),
      "title" => Some(Self::Title),
      "created" => Some(Self::Created),
      "updated" => Some(Self::Updated),
      "visited" => Some(Self::Visited),
      "kind" => Some(Self::Kind),
      _ => None,
    }
  }

  pub fn label_zh(self) -> &'static str {
    match self {
      Self::Manual => t!("手动排序"),
      Self::Title => t!("标题"),
      Self::Created => t!("创建时间"),
      Self::Updated => t!("最近修改时间"),
      Self::Visited => t!("最近访问时间"),
      Self::Kind => t!("类型"),
    }
  }
}

/// Active sort mode plus direction for the page tree and folder overview.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeSortOrder {
  pub mode: TreeSortMode,
  pub ascending: bool,
}

impl Default for TreeSortOrder {
  fn default() -> Self {
    Self::manual()
  }
}

impl TreeSortOrder {
  pub const fn manual() -> Self {
    Self {
      mode: TreeSortMode::Manual,
      ascending: true,
    }
  }

  pub const fn default_for(mode: TreeSortMode) -> Self {
    Self {
      mode,
      ascending: mode.default_ascending(),
    }
  }

  pub const fn is_manual(self) -> bool {
    matches!(self.mode, TreeSortMode::Manual)
  }

  /// Selecting the current non-manual mode flips its direction; selecting a
  /// different mode switches to that mode's natural default direction; selecting
  /// `Manual` always returns canonical persisted manual order.
  pub const fn select_mode(self, mode: TreeSortMode) -> Self {
    if matches!(mode, TreeSortMode::Manual) {
      Self::manual()
    } else if self.mode as u8 == mode as u8 {
      Self {
        mode,
        ascending: !self.ascending,
      }
    } else {
      Self::default_for(mode)
    }
  }

  pub fn encode(self) -> String {
    if self.is_manual() {
      "manual".to_string()
    } else {
      format!(
        "{}:{}",
        self.mode.key(),
        if self.ascending { "asc" } else { "desc" }
      )
    }
  }

  pub fn decode(raw: &str) -> Self {
    let trimmed = raw.trim();
    if let Some((mode_str, dir_str)) = trimmed.split_once(':') {
      let Some(mode) = TreeSortMode::parse_key(mode_str) else {
        return Self::manual();
      };
      if matches!(mode, TreeSortMode::Manual) {
        return Self::manual();
      }
      let ascending = match dir_str.trim().to_ascii_lowercase().as_str() {
        "asc" => true,
        "desc" => false,
        _ => mode.default_ascending(),
      };
      Self { mode, ascending }
    } else {
      TreeSortMode::parse_key(trimmed)
        .map(Self::default_for)
        .unwrap_or_else(Self::manual)
    }
  }
}

/// Pure-Rust page-tree ViewModel for a single workspace.
#[derive(Debug, Clone, Default)]
pub struct PageTreeModel {
  views: HashMap<Uuid, View>,
  expanded_folders: HashSet<Uuid>,
  sort_order: TreeSortOrder,
  last_visited_ms: HashMap<Uuid, i64>,
}

impl PageTreeModel {
  pub fn new(views: Vec<View>) -> Self {
    let mut model = Self::default();
    model.replace_views(views);
    model
  }

  /// A listing can be older than an edit made here ([`Self::record_edited`]): the edit
  /// time only moves forward.
  pub fn replace_views(&mut self, views: Vec<View>) {
    let old = std::mem::take(&mut self.views);
    self.views = views.into_iter().map(|v| (v.id, v)).collect();
    self.keep_edit_times(&old);
    self.expanded_folders.retain(|id| {
      self
        .views
        .get(id)
        .is_some_and(|v| !v.is_deleted && v.object_type == "folder")
    });
  }

  /// Take over the edit times of the tree this one replaces.
  pub fn keep_edit_times_of(&mut self, replaced: &Self) {
    self.keep_edit_times(&replaced.views);
  }

  fn keep_edit_times(&mut self, old: &HashMap<Uuid, View>) {
    for (id, view) in &mut self.views {
      if let Some(old) = old.get(id) {
        view.updated_at = view.updated_at.max(old.updated_at);
      }
    }
  }

  pub fn upsert_view(&mut self, view: View) {
    self.views.insert(view.id, view);
  }

  pub fn get(&self, view_id: Uuid) -> Option<&View> {
    self.views.get(&view_id)
  }

  pub fn sort_order(&self) -> TreeSortOrder {
    self.sort_order
  }

  pub fn set_sort_order(&mut self, order: TreeSortOrder) {
    self.sort_order = if order.is_manual() {
      TreeSortOrder::manual()
    } else {
      order
    };
  }

  pub fn set_last_visited_map(&mut self, map: HashMap<Uuid, i64>) {
    self.last_visited_ms = map;
  }

  pub fn record_visited(&mut self, view_id: Uuid, ts_ms: i64) {
    self.last_visited_ms.insert(view_id, ts_ms);
  }

  /// A page was edited here. The next listing from the server says the same; until
  /// then "recently edited" would show the state from when the workspace loaded.
  pub fn record_edited(&mut self, document_id: Uuid, at: DateTime<Utc>) {
    if let Some(view) = self
      .views
      .values_mut()
      .find(|v| v.object_id == document_id && v.object_type != "folder")
    {
      view.updated_at = view.updated_at.max(at);
    }
  }

  pub fn last_visited_ms(&self, view_id: Uuid) -> Option<i64> {
    self.last_visited_ms.get(&view_id).copied()
  }

  /// Page links normally name a view. Older clients copied the document ID.
  pub fn resolve_page_link(&self, workspace_id: Uuid, link_id: Uuid) -> Option<&View> {
    let live_page =
      |v: &&View| v.workspace_id == workspace_id && !v.is_deleted && v.object_type != "folder";
    match self.views.get(&link_id) {
      Some(view) => Some(view).filter(live_page),
      None => self
        .views
        .values()
        .filter(live_page)
        .find(|v| v.object_id == link_id),
    }
  }

  pub fn set_expanded(&mut self, folder_id: Uuid, expanded: bool) {
    if expanded {
      self.expanded_folders.insert(folder_id);
    } else {
      self.expanded_folders.remove(&folder_id);
    }
  }

  pub fn toggle_expanded(&mut self, folder_id: Uuid) -> bool {
    if self.expanded_folders.remove(&folder_id) {
      false
    } else {
      self.expanded_folders.insert(folder_id);
      true
    }
  }

  /// Exact same page-count definition as `mica_api_types::Workspace::page_count`:
  /// live pages only — folders excluded, recycle bin excluded.
  pub fn count_live_pages(&self) -> usize {
    self
      .views
      .values()
      .filter(|v| !v.is_deleted && v.object_type != "folder")
      .count()
  }

  /// Recycle-bin entries sorted by `updated_at` descending.
  pub fn trashed_views(&self) -> Vec<&View> {
    let mut out: Vec<&View> = self.views.values().filter(|v| v.is_deleted).collect();
    out.sort_by(|a, b| {
      b.updated_at
        .cmp(&a.updated_at)
        .then_with(|| a.name.cmp(&b.name))
    });
    out
  }

  /// Validate whether `view_id` can be moved under `target_parent` using
  /// `mica_core::tree_rules::judge_parent` plus cycle detection.
  pub fn validate_move(
    &self,
    view_id: Uuid,
    target_parent: Option<Uuid>,
  ) -> Result<(), ParentRefusal> {
    let Some(parent_id) = target_parent else {
      return Ok(());
    };
    let lookup = match self.views.get(&parent_id) {
      Some(p) if !p.is_deleted && p.object_type == "folder" => ParentLookup::Folder,
      Some(p) if !p.is_deleted => ParentLookup::NotFolder,
      _ => ParentLookup::Missing,
    };
    judge_parent(view_id == parent_id, lookup, MissingParent::Refuse)?;

    // Walk up from target_parent to detect cycle into own subtree.
    let mut cursor = Some(parent_id);
    let mut visited = HashSet::new();
    while let Some(curr) = cursor {
      if curr == view_id {
        return Err(ParentRefusal::IntoOwnSubtree);
      }
      if !visited.insert(curr) {
        break;
      }
      cursor = self.views.get(&curr).and_then(|v| v.parent_view_id);
    }
    Ok(())
  }

  /// Breadcrumb path from root to `view_id` (inclusive), cycle-safe.
  pub fn breadcrumbs(&self, view_id: Uuid) -> Vec<&View> {
    let mut chain = Vec::new();
    let mut seen = HashSet::new();
    let mut cursor = Some(view_id);
    while let Some(id) = cursor {
      if !seen.insert(id) {
        break;
      }
      let Some(v) = self.views.get(&id) else {
        break;
      };
      if v.is_deleted {
        break;
      }
      chain.push(v);
      cursor = v.parent_view_id;
    }
    chain.reverse();
    chain
  }

  /// Expand all ancestor folders of `view_id` so it becomes visible in the sidebar.
  pub fn reveal(&mut self, view_id: Uuid) {
    let ancestors: Vec<Uuid> = self
      .breadcrumbs(view_id)
      .into_iter()
      .filter(|v| v.id != view_id && v.object_type == "folder")
      .map(|v| v.id)
      .collect();
    for id in ancestors {
      self.expanded_folders.insert(id);
    }
  }

  /// Flatten visible live tree rows in the active [`TreeSortOrder`] (view-only
  /// projection; persisted manual `position` is never modified).
  pub fn visible_rows(&self) -> Vec<TreeRow> {
    self.flatten_rows(false, self.sort_order)
  }

  /// Flatten ALL live (non-deleted) tree rows in canonical persisted manual
  /// `position` order, regardless of active UI sort mode or collapsed state.
  ///
  /// Write paths (drag-reorder planning, sibling position calculation) rely on
  /// this invariant so temporary sort projections never overwrite manual order.
  pub fn all_live_rows(&self) -> Vec<TreeRow> {
    self.flatten_rows(true, TreeSortOrder::manual())
  }

  /// Flatten ALL live (non-deleted) tree rows in the active [`TreeSortOrder`],
  /// including children of collapsed folders (used by folder overview cards/list).
  pub fn all_live_rows_sorted(&self) -> Vec<TreeRow> {
    self.flatten_rows(true, self.sort_order)
  }

  fn flatten_rows(&self, include_collapsed: bool, order: TreeSortOrder) -> Vec<TreeRow> {
    let mut children_by_parent: HashMap<Option<Uuid>, Vec<&View>> = HashMap::new();
    for v in self.views.values() {
      if v.is_deleted {
        continue;
      }
      let effective_parent = v.parent_view_id.filter(|pid| {
        self
          .views
          .get(pid)
          .is_some_and(|p| !p.is_deleted && p.object_type == "folder")
      });
      children_by_parent
        .entry(effective_parent)
        .or_default()
        .push(v);
    }
    for list in children_by_parent.values_mut() {
      list.sort_by(|a, b| self.compare_views(a, b, order));
    }

    let mut out = Vec::new();
    let mut visited = HashSet::new();
    self.walk(
      None,
      0,
      include_collapsed,
      &children_by_parent,
      &mut visited,
      &mut out,
    );
    out
  }

  fn compare_views(&self, a: &View, b: &View, order: TreeSortOrder) -> Ordering {
    let manual_tie = || {
      a.position
        .cmp(&b.position)
        .then_with(|| a.created_at.cmp(&b.created_at))
        .then_with(|| a.name.cmp(&b.name))
        .then_with(|| a.id.cmp(&b.id))
    };

    let primary = match order.mode {
      TreeSortMode::Manual => return manual_tie(),
      TreeSortMode::Title => {
        let ord = a
          .name
          .to_lowercase()
          .cmp(&b.name.to_lowercase())
          .then_with(|| a.name.cmp(&b.name));
        if order.ascending { ord } else { ord.reverse() }
      }
      TreeSortMode::Created => compare_optional_timestamp(
        non_epoch_us(a.created_at),
        non_epoch_us(b.created_at),
        order.ascending,
      ),
      TreeSortMode::Updated => compare_optional_timestamp(
        non_epoch_us(a.updated_at),
        non_epoch_us(b.updated_at),
        order.ascending,
      ),
      TreeSortMode::Visited => {
        let a_vis = self.last_visited_ms.get(&a.id).copied();
        let b_vis = self.last_visited_ms.get(&b.id).copied();
        compare_optional_timestamp(a_vis, b_vis, order.ascending)
      }
      TreeSortMode::Kind => {
        let ord = view_kind_rank(a).cmp(&view_kind_rank(b));
        if order.ascending { ord } else { ord.reverse() }
      }
    };

    primary.then_with(manual_tie)
  }

  fn walk(
    &self,
    parent: Option<Uuid>,
    depth: usize,
    include_collapsed: bool,
    children_by_parent: &HashMap<Option<Uuid>, Vec<&View>>,
    visited: &mut HashSet<Uuid>,
    out: &mut Vec<TreeRow>,
  ) {
    let Some(children) = children_by_parent.get(&parent) else {
      return;
    };
    for v in children {
      if !visited.insert(v.id) {
        continue;
      }
      let is_folder = v.object_type == "folder";
      let has_children = is_folder
        && children_by_parent
          .get(&Some(v.id))
          .is_some_and(|c| !c.is_empty());
      let expanded = is_folder && self.expanded_folders.contains(&v.id);
      out.push(TreeRow {
        view_id: v.id,
        object_id: v.object_id,
        name: v.name.clone(),
        icon: v.icon.clone(),
        is_folder,
        depth,
        has_children,
        expanded,
        parent_view_id: v.parent_view_id,
      });
      if expanded || (include_collapsed && is_folder) {
        self.walk(
          Some(v.id),
          depth + 1,
          include_collapsed,
          children_by_parent,
          visited,
          out,
        );
      }
    }
  }
}

fn non_epoch_us(dt: DateTime<Utc>) -> Option<i64> {
  (dt != DateTime::UNIX_EPOCH).then(|| dt.timestamp_micros())
}

/// Compare two optional timestamps, keeping items with known timestamps ahead
/// of items with unknown/missing timestamps regardless of sort direction.
fn compare_optional_timestamp(a: Option<i64>, b: Option<i64>, ascending: bool) -> Ordering {
  match (a, b) {
    (Some(x), Some(y)) => {
      let ord = x.cmp(&y);
      if ascending { ord } else { ord.reverse() }
    }
    (Some(_), None) => Ordering::Less,
    (None, Some(_)) => Ordering::Greater,
    (None, None) => Ordering::Equal,
  }
}

fn view_kind_rank(v: &View) -> u8 {
  match v.object_type.as_str() {
    "folder" => 0,
    "document" | "page" => 1,
    "board" | "whiteboard" => 2,
    _ => 3,
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn mk_view(name: &str, object_type: &str, parent: Option<Uuid>, pos: &str) -> View {
    let now = Utc::now();
    View {
      id: Uuid::new_v4(),
      workspace_id: Uuid::new_v4(),
      parent_view_id: parent,
      object_id: Uuid::new_v4(),
      object_type: object_type.into(),
      name: name.into(),
      icon: None,
      position: pos.into(),
      is_deleted: false,
      created_by: Uuid::new_v4(),
      created_at: now,
      updated_at: now,
      state_bytes: None,
      encrypted_meta: None,
    }
  }

  #[test]
  fn page_links_resolve_view_and_legacy_document_ids_in_the_current_workspace() {
    let mut page = mk_view("W6940-TAN-L01", "document", None, "a");
    page.id = Uuid::parse_str("10891fcf-e172-4be5-a9af-5545b14c7b51").unwrap();
    let ws = page.workspace_id;
    let mut folder = mk_view("Servers", "folder", None, "b");
    folder.workspace_id = ws;
    page.parent_view_id = Some(folder.id);
    let mut trash = mk_view("Old", "page", None, "c");
    trash.workspace_id = ws;
    trash.is_deleted = true;
    let tree = PageTreeModel::new(vec![page.clone(), folder.clone(), trash.clone()]);
    for link_id in [page.id, page.object_id] {
      assert_eq!(
        tree.resolve_page_link(ws, link_id).unwrap().object_id,
        page.object_id
      );
      assert!(tree.resolve_page_link(Uuid::new_v4(), link_id).is_none());
    }
    for id in [
      folder.id,
      folder.object_id,
      trash.id,
      trash.object_id,
      Uuid::new_v4(),
    ] {
      assert!(tree.resolve_page_link(ws, id).is_none());
    }
  }

  #[test]
  fn folder_is_only_container_and_cycle_is_rejected() {
    let folder_a = mk_view("A", "folder", None, "a");
    let folder_b = mk_view("B", "folder", Some(folder_a.id), "a");
    let page = mk_view("P", "page", Some(folder_b.id), "a");
    let mut trashed = mk_view("Trash", "folder", None, "z");
    trashed.is_deleted = true;

    let tree = PageTreeModel::new(vec![
      folder_a.clone(),
      folder_b.clone(),
      page.clone(),
      trashed.clone(),
    ]);

    assert_eq!(tree.count_live_pages(), 1);
    assert_eq!(tree.validate_move(page.id, Some(folder_a.id)), Ok(()));
    assert_eq!(
      tree.validate_move(folder_a.id, Some(page.id)),
      Err(ParentRefusal::NotAFolder)
    );
    assert_eq!(
      tree.validate_move(folder_a.id, Some(folder_a.id)),
      Err(ParentRefusal::SelfParent)
    );
    assert_eq!(
      tree.validate_move(folder_a.id, Some(folder_b.id)),
      Err(ParentRefusal::IntoOwnSubtree)
    );
    assert_eq!(
      tree.validate_move(page.id, Some(trashed.id)),
      Err(ParentRefusal::NotFound)
    );
  }

  #[test]
  fn reveal_expands_ancestors_and_flattens_visible_rows() {
    let f1 = mk_view("Folder 1", "folder", None, "a");
    let f2 = mk_view("Folder 2", "folder", Some(f1.id), "a");
    let p = mk_view("Leaf Page", "page", Some(f2.id), "a");
    let mut tree = PageTreeModel::new(vec![f1.clone(), f2.clone(), p.clone()]);

    assert_eq!(tree.visible_rows().len(), 1);
    assert!(!tree.visible_rows()[0].expanded);
    let all = tree.all_live_rows();
    assert_eq!(all.len(), 3);
    assert_eq!(all[2].view_id, p.id);
    tree.reveal(p.id);
    let rows = tree.visible_rows();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].depth, 0);
    assert_eq!(rows[1].depth, 1);
    assert_eq!(rows[2].depth, 2);
    assert_eq!(rows[2].view_id, p.id);
    assert_eq!(tree.breadcrumbs(p.id).len(), 3);
  }

  #[test]
  fn an_edit_moves_only_its_page_forward_in_time() {
    let (a, b) = (
      mk_view("a", "document", None, "1"),
      mk_view("b", "document", None, "2"),
    );
    let mut tree = PageTreeModel::new(vec![a.clone(), b.clone()]);
    let later = a.updated_at + chrono::Duration::hours(1);
    tree.record_edited(a.object_id, later);
    assert_eq!(tree.get(a.id).unwrap().updated_at, later);
    assert_eq!(tree.get(b.id).unwrap().updated_at, b.updated_at);
    // A slow clock never moves a page back.
    tree.record_edited(a.object_id, b.updated_at - chrono::Duration::hours(1));
    assert_eq!(tree.get(a.id).unwrap().updated_at, later);

    // The server's list was read before the edit reached it.
    let listed = vec![a.clone(), b.clone()];
    tree.replace_views(listed.clone());
    assert_eq!(tree.get(a.id).unwrap().updated_at, later);
    let mut next = PageTreeModel::new(listed);
    next.keep_edit_times_of(&tree);
    assert_eq!(next.get(a.id).unwrap().updated_at, later);
  }

  #[test]
  fn multi_dimension_sorting_preserves_lossless_manual_order() {
    use chrono::Duration;

    let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();

    // Custom manual order: Zeta (pos 0010), Alpha Folder (pos 0020), Beta (pos 0030)
    let mut zeta = mk_view("Zeta", "document", None, "0000000010");
    zeta.created_at = t0 + Duration::hours(1);
    zeta.updated_at = t0 + Duration::hours(30);

    let mut folder = mk_view("Alpha Folder", "folder", None, "0000000020");
    folder.created_at = t0 + Duration::hours(3);
    folder.updated_at = t0 + Duration::hours(10);

    let mut beta = mk_view("Beta", "document", None, "0000000030");
    beta.created_at = t0 + Duration::hours(2);
    beta.updated_at = t0 + Duration::hours(20);

    let mut tree = PageTreeModel::new(vec![beta.clone(), zeta.clone(), folder.clone()]);
    tree.record_visited(beta.id, 3000);
    tree.record_visited(zeta.id, 1000);
    // folder never visited

    let manual_ids = vec![zeta.id, folder.id, beta.id];
    let ids_of = |rows: Vec<TreeRow>| rows.into_iter().map(|r| r.view_id).collect::<Vec<_>>();

    // Initial manual order
    assert_eq!(ids_of(tree.visible_rows()), manual_ids);
    assert_eq!(ids_of(tree.all_live_rows()), manual_ids);

    // Title ascending / descending
    tree.set_sort_order(TreeSortOrder::default_for(TreeSortMode::Title));
    assert_eq!(
      ids_of(tree.visible_rows()),
      vec![folder.id, beta.id, zeta.id]
    );
    assert_eq!(
      ids_of(tree.all_live_rows()),
      manual_ids,
      "all_live_rows must stay in canonical manual order"
    );
    tree.set_sort_order(tree.sort_order().select_mode(TreeSortMode::Title));
    assert_eq!(
      ids_of(tree.visible_rows()),
      vec![zeta.id, beta.id, folder.id]
    );

    // Created descending (default: newest first)
    tree.set_sort_order(TreeSortOrder::default_for(TreeSortMode::Created));
    assert_eq!(
      ids_of(tree.visible_rows()),
      vec![folder.id, beta.id, zeta.id]
    );

    // Updated descending (default: most recently modified first)
    tree.set_sort_order(TreeSortOrder::default_for(TreeSortMode::Updated));
    assert_eq!(
      ids_of(tree.visible_rows()),
      vec![zeta.id, beta.id, folder.id]
    );

    // Visited descending (default: most recently visited first, unvisited last)
    tree.set_sort_order(TreeSortOrder::default_for(TreeSortMode::Visited));
    assert_eq!(
      ids_of(tree.visible_rows()),
      vec![beta.id, zeta.id, folder.id]
    );
    // Even ascending, unvisited stays last
    tree.set_sort_order(tree.sort_order().select_mode(TreeSortMode::Visited));
    assert_eq!(
      ids_of(tree.visible_rows()),
      vec![zeta.id, beta.id, folder.id]
    );

    // Kind ascending: folders first, then documents in manual tie-break order
    tree.set_sort_order(TreeSortOrder::default_for(TreeSortMode::Kind));
    assert_eq!(
      ids_of(tree.visible_rows()),
      vec![folder.id, zeta.id, beta.id]
    );
    assert_eq!(
      ids_of(tree.all_live_rows_sorted()),
      vec![folder.id, zeta.id, beta.id]
    );

    // Return to Manual -> bit-for-bit identical original manual order!
    tree.set_sort_order(TreeSortOrder::manual());
    assert_eq!(ids_of(tree.visible_rows()), manual_ids);
    assert_eq!(ids_of(tree.all_live_rows_sorted()), manual_ids);
    assert_eq!(tree.get(zeta.id).unwrap().position, "0000000010");
    assert_eq!(tree.get(folder.id).unwrap().position, "0000000020");
    assert_eq!(tree.get(beta.id).unwrap().position, "0000000030");
  }

  #[test]
  fn sort_order_encode_decode_round_trip() {
    for mode in TreeSortMode::ALL {
      let def = TreeSortOrder::default_for(*mode);
      assert_eq!(TreeSortOrder::decode(&def.encode()), def);
      let flipped = def.select_mode(*mode);
      assert_eq!(TreeSortOrder::decode(&flipped.encode()), flipped);
    }
    assert_eq!(
      TreeSortOrder::decode("unknown:xyz"),
      TreeSortOrder::manual()
    );
  }
}
