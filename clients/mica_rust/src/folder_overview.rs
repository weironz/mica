//! Data for the folder / workspace overview pane (`workspace_views::overview_pane_view_with_db`):
//! a folder's direct children and its breadcrumb, derived from the page tree.
//! Opened by double-clicking a folder in the sidebar.

use crate::i18n::t;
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

/// `<workspace_name> › … › folder`, root first; each entry carries the folder to open.
/// Falls back to [`ROOT_LABEL`] only when `workspace_name` is blank.
pub(crate) fn breadcrumb(
  tree: &PageTreeModel,
  folder: Option<Uuid>,
  workspace_name: &str,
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
  let root_label = {
    let ws = workspace_name.trim();
    if ws.is_empty() {
      t!(ROOT_LABEL).to_string()
    } else {
      crate::i18n::workspace_label(ws)
    }
  };
  chain.push((None, root_label));
  chain.reverse();
  chain
}

/// Format the canonical slash-separated path (`<workspace>/<folder>/...`) for a
/// folder, page, or workspace root (`None`), matching `editor_header::format_page_path`.
pub(crate) fn format_view_path(
  tree: &PageTreeModel,
  view_id: Option<Uuid>,
  workspace_name: &str,
) -> String {
  let mut segs: Vec<String> = Vec::new();
  let ws = workspace_name.trim();
  if !ws.is_empty() {
    segs.push(ws.to_string());
  }
  if let Some(id) = view_id {
    let mut chain: Vec<String> = Vec::new();
    let mut cur = Some(id);
    while let Some(cid) = cur {
      let Some(v) = tree.get(cid) else {
        break;
      };
      let name = v.name.trim();
      if !name.is_empty() {
        chain.push(name.to_string());
      } else if v.object_type == "folder" {
        chain.push(t!("新文件夹").to_string());
      } else {
        chain.push(t!("新页面").to_string());
      }
      cur = v.parent_view_id;
      if chain.len() > 64 {
        break;
      }
    }
    chain.reverse();
    segs.extend(chain);
  }
  segs.join("/")
}

pub(crate) struct OverviewPaneWiring {
  pub(crate) tree: std::rc::Rc<std::cell::RefCell<PageTreeModel>>,
  pub(crate) overview_crumbs: nsh_core::prelude::Signal<Vec<(Option<Uuid>, String)>>,
  pub(crate) overview_items: nsh_core::prelude::Signal<Vec<OverviewItem>>,
  pub(crate) overview_folder: nsh_core::prelude::Signal<Option<Uuid>>,
  pub(crate) active_mode: nsh_core::prelude::Signal<u8>,
  pub(crate) tree_sort_order: nsh_core::prelude::Signal<mica_client::TreeSortOrder>,
  pub(crate) dark_mode: nsh_core::prelude::Signal<bool>,
  pub(crate) on_select_doc: std::rc::Rc<dyn Fn(Uuid, String)>,
  pub(crate) on_new_page: std::rc::Rc<dyn Fn()>,
  pub(crate) on_reorder_views: std::rc::Rc<dyn Fn(Option<Uuid>, Vec<Uuid>)>,
  pub(crate) sidebar_cb: std::rc::Rc<crate::sidebar::SidebarCallbacks>,
  pub(crate) db_cb: Option<crate::database_view::DatabaseViewCallbacks>,
  pub(crate) vault: std::rc::Rc<VaultStore>,
}

/// Mount the folder / workspace overview pane wired to tree navigation and 2D DnD.
pub(crate) fn render_overview_pane(w: OverviewPaneWiring) -> impl nsh_core::prelude::IntoElement {
  let OverviewPaneWiring {
    tree,
    overview_crumbs,
    overview_items,
    overview_folder,
    active_mode,
    tree_sort_order,
    dark_mode,
    on_select_doc,
    on_new_page,
    on_reorder_views,
    sidebar_cb,
    db_cb,
    vault,
  } = w;
  let tree_into = tree.clone();
  let reorder_cur = on_reorder_views.clone();
  let reorder_into = on_reorder_views;
  let on_sort = sidebar_cb.on_change_sort.clone();
  crate::workspace_views::overview_pane_view_with_db(
    overview_crumbs,
    overview_items,
    tree_sort_order,
    dark_mode,
    std::rc::Rc::new(move |id: Uuid, is_folder: bool| {
      if is_folder {
        overview_folder.set(Some(id));
      } else {
        let title = tree
          .borrow()
          .all_live_rows()
          .into_iter()
          .find(|r| r.object_id == id)
          .map(|r| r.name)
          .unwrap_or_default();
        active_mode.set(crate::MODE_DOC);
        on_select_doc(id, title);
      }
    }),
    std::rc::Rc::new(move |f: Option<Uuid>| overview_folder.set(f)),
    std::rc::Rc::new(move || {
      active_mode.set(crate::MODE_DOC);
      on_new_page();
    }),
    std::rc::Rc::new(move |ordered_ids: Vec<Uuid>| {
      reorder_cur(overview_folder.get_untracked(), ordered_ids);
    }),
    std::rc::Rc::new(move |dragged_id: Uuid, folder_id: Uuid| {
      let all_rows = tree_into.borrow().all_live_rows();
      if !crate::folder_card_grid::can_move_into_folder(dragged_id, folder_id, &all_rows) {
        return;
      }
      let existing: Vec<Uuid> = all_rows
        .iter()
        .filter(|r| r.parent_view_id == Some(folder_id))
        .map(|r| r.view_id)
        .collect();
      let ordered = crate::tree_dnd::TreeDropPlanner::root_drop_order(&existing, &[dragged_id]);
      reorder_into(Some(folder_id), ordered);
    }),
    on_sort,
    sidebar_cb,
    db_cb,
    Some(overview_folder),
    Some(vault),
  )
}

#[cfg(test)]
mod tests {
  use super::*;
  use mica_api_types::View;

  fn mk_view(id: Uuid, parent: Option<Uuid>, name: &str, kind: &str) -> View {
    let now = Utc::now();
    View {
      id,
      workspace_id: Uuid::nil(),
      parent_view_id: parent,
      object_id: id,
      object_type: kind.to_string(),
      name: name.to_string(),
      icon: None,
      position: "a0".to_string(),
      is_deleted: false,
      created_by: Uuid::nil(),
      state_bytes: None,
      encrypted_meta: None,
      created_at: now,
      updated_at: now,
    }
  }

  #[test]
  fn breadcrumb_and_format_view_path_use_workspace_name_and_nested_folders() {
    let root_folder = Uuid::new_v4();
    let empty_sub = Uuid::new_v4();
    let page = Uuid::new_v4();
    let tree = PageTreeModel::new(vec![
      mk_view(root_folder, None, "基础概念", "folder"),
      mk_view(empty_sub, Some(root_folder), "空目录", "folder"),
      mk_view(page, Some(root_folder), "通信指标", "page"),
    ]);

    let root_crumbs = breadcrumb(&tree, None, "network");
    assert_eq!(root_crumbs, vec![(None, "network".to_string())]);
    assert_eq!(
      breadcrumb(&tree, None, "   "),
      vec![(None, ROOT_LABEL.to_string())]
    );

    let sub_crumbs = breadcrumb(&tree, Some(empty_sub), "network");
    assert_eq!(
      sub_crumbs,
      vec![
        (None, "network".to_string()),
        (Some(root_folder), "基础概念".to_string()),
        (Some(empty_sub), "空目录".to_string()),
      ]
    );

    assert_eq!(format_view_path(&tree, None, "network"), "network");
    assert_eq!(
      format_view_path(&tree, Some(empty_sub), "network"),
      "network/基础概念/空目录"
    );
    assert_eq!(
      format_view_path(&tree, Some(page), "network"),
      "network/基础概念/通信指标"
    );
  }
}
