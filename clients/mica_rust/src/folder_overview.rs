//! Data for the folder / workspace overview pane (`workspace_views::overview_pane_view`):
//! a folder's direct children and its breadcrumb, derived from the page tree.
//! Opened by double-clicking a folder in the sidebar.

use chrono::Utc;
use mica_client::{DocPreviewCache, DocThumbPreview, PageTreeModel, storage::VaultStore};
use uuid::Uuid;

use crate::workspace_views::{OverviewChildPeek, OverviewItem};

/// Label of the breadcrumb's root entry (the whole workspace).
pub(crate) const ROOT_LABEL: &str = "全部页面";

/// Direct, non-deleted children of `folder` (`None` = workspace root), in tree order,
/// enriched with cached bounded document thumbnail previews for document cards and
/// each folder's upright front paper sheet.
pub(crate) fn overview_items_with_previews(
  tree: &PageTreeModel,
  folder: Option<Uuid>,
  origin: &str,
  vault: &VaultStore,
  cache: &mut DocPreviewCache,
) -> Vec<OverviewItem> {
  let rows = tree.all_live_rows_sorted();
  let now = Utc::now();
  let mut load_for = |view_id: Uuid, object_id: Uuid| -> Option<DocThumbPreview> {
    let stamp = tree
      .get(view_id)
      .map(|v| v.updated_at.timestamp_millis())
      .unwrap_or(0);
    cache.get_or_load(origin, object_id, stamp, || {
      vault.load_doc_preview(origin, object_id)
    })
  };

  rows
    .iter()
    .filter(|r| r.parent_view_id == folder)
    .map(|r| {
      let mut child_count = 0usize;
      let mut preview_children = Vec::new();
      if r.is_folder {
        for c in rows.iter().filter(|c| c.parent_view_id == Some(r.view_id)) {
          child_count += 1;
          if preview_children.len() < 3 {
            // Only the upright front paper (index 0) displays real miniature document content.
            let child_preview = if preview_children.is_empty() && !c.is_folder {
              load_for(c.view_id, c.object_id)
            } else {
              None
            };
            preview_children.push(OverviewChildPeek {
              view_id: c.view_id,
              name: c.name.clone(),
              icon: c.icon.clone(),
              is_folder: c.is_folder,
              preview: child_preview,
            });
          }
        }
      }
      let preview = if r.is_folder {
        None
      } else {
        load_for(r.view_id, r.object_id)
      };
      let view_meta = tree.get(r.view_id);
      let updated_label = view_meta
        .map(|v| crate::settings_view::format_relative_time(v.updated_at, now))
        .unwrap_or_default();
      let modified_col_label = view_meta
        .map(|v| crate::overview_controls::format_overview_datetime(v.updated_at, now))
        .unwrap_or_else(|| "—".to_string());
      let created_label = view_meta
        .map(|v| crate::overview_controls::format_overview_datetime(v.created_at, now))
        .unwrap_or_else(|| "—".to_string());
      let visited_label = crate::overview_controls::format_overview_timestamp_ms(
        tree.last_visited_ms(r.view_id),
        now,
      );
      OverviewItem {
        view_id: r.view_id,
        object_id: r.object_id,
        name: r.name.clone(),
        icon: r.icon.clone(),
        is_folder: r.is_folder,
        child_count,
        updated_label,
        created_label,
        modified_col_label,
        visited_label,
        preview_children,
        preview,
      }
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
