//! Data for the folder / workspace overview pane (`workspace_views::overview_pane_view`):
//! a folder's direct children and its breadcrumb, derived from the page tree.
//! Opened by double-clicking a folder in the sidebar.

use chrono::Utc;
use mica_client::PageTreeModel;
use uuid::Uuid;

use crate::workspace_views::OverviewItem;

/// Label of the breadcrumb's root entry (the whole workspace).
pub(crate) const ROOT_LABEL: &str = "全部页面";

/// Direct, non-deleted children of `folder` (`None` = workspace root), in tree order.
pub(crate) fn overview_items(tree: &PageTreeModel, folder: Option<Uuid>) -> Vec<OverviewItem> {
  let rows = tree.all_live_rows();
  let now = Utc::now();
  rows
    .iter()
    .filter(|r| r.parent_view_id == folder)
    .map(|r| OverviewItem {
      view_id: r.view_id,
      object_id: r.object_id,
      name: r.name.clone(),
      icon: r.icon.clone(),
      is_folder: r.is_folder,
      child_count: rows
        .iter()
        .filter(|c| c.parent_view_id == Some(r.view_id))
        .count(),
      updated_label: tree
        .get(r.view_id)
        .map(|v| crate::settings_view::format_relative_time(v.updated_at, now))
        .unwrap_or_default(),
    })
    .collect()
}

/// `全部页面 › … › folder`, root first; each entry carries the folder to open.
pub(crate) fn breadcrumb(
  tree: &PageTreeModel,
  folder: Option<Uuid>,
) -> Vec<(Option<Uuid>, String)> {
  let mut chain = Vec::new();
  let mut cur = folder;
  while let Some(id) = cur {
    let Some(v) = tree.get(id) else {
      break;
    };
    chain.push((Some(id), v.name.clone()));
    cur = v.parent_view_id;
    if chain.len() > 64 {
      break; // a cycle would be a data bug; never spin on it
    }
  }
  chain.push((None, ROOT_LABEL.to_string()));
  chain.reverse();
  chain
}
