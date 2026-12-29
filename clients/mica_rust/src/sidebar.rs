//! Mica L3 Workspace Sidebar.
//!
//! - Reactive width (`220..=480px`, default `280px`) with right-edge drag-to-resize handle.
//! - Top header row: `WorkspaceSelector` + `关系图` (`open-graph-btn`) + `工作区设置` (`open-ws-settings-btn`).
//! - Recessed search pill (`搜索...  Ctrl+Shift+F`).
//! - Favorites section (`max_h(180px)` scroll, `30px` rows, `20px` left indent, Emoji/doc icon, right-click `取消收藏`).
//! - Virtualized page tree (`30px` rows, `2 + depth*16` indent, fixed `18px` chevron slot, `18×18` Emoji/folder/page icon, `14px` title):
//!   - Multi-select (`Shift+Click` same-parent range, `Ctrl/Cmd+Click` toggle, Esc/empty-area clear)
//!   - Double-click page row → `400px` centered `RenameDialog`
//!   - Right-click `.on_context_menu` AND hover `⋯` floating menus (Multi-select / Page / Folder)
//!   - Built-in `360×420` Emoji Picker modal & `400px` Rename modal
//!   - Mouse drag-and-drop reordering & reparenting (4px threshold, 30%/40%/30% Before/Into/After,
//!     horizontal reparenting, `DropIndicator`, 2px+8% `Into` highlight, single/deck ghost card, root drop zone)
//! - Quiet collapsible Recycle Bin (`回收站 (N)`).
//! - Account footer (`28×28` avatar `本` + `本地工作区`, plus `⚙` settings button).
//! - Exported `workspace_switcher_popover` (`320px`) & `rename_dialog_modal` (`400px`).

use crate::i18n::{t, text, tf, ui};
use std::{
  cell::{Cell, RefCell},
  rc::Rc,
  time::Duration,
};

use mica_client::{PageTreeModel, TreeRow};
use nsh_base::{HandleEdge, ResizeHandleState, button, input, resize_handle};
use nsh_core::{
  AccessibilityRole, ContextMenuEvent, MouseButton, MouseEvent, PointerEvents, PointerType,
  PressEvent, SubmitBehavior, TouchEvent, TouchPhase,
  color::Rgba,
  element::{
    Align, ClaimRequest, ElementRef, Placement, ResponderEvent, TouchClaim, element_ref, overlay,
    set_interval,
  },
  geometry::{Axis, Bounds, Point, Points},
  keymap::When,
  prelude::*,
};
use uuid::Uuid;

use crate::{
  emoji_picker::emoji_picker_modal,
  mica_icons,
  mica_theme::palette,
  sidebar_drag_fx::{
    DWELL_EXPAND_MS, DWELL_TICK_MS, DragFxLayout, DragFxTarget, DragGhostData, VisualTreeHit,
    collect_dragged_indices, compute_drag_fx_layout, drag_ghost_card, drag_slot_overlay,
    dwell_progress_eased, dwell_wash_bar, hit_test_visual_tree, initial_open_slot,
    receiving_zone_overlay, slot_spring,
  },
  tree_dnd::{
    ClickIntent, DropIndicatorState, DropMode, TREE_ROW_HEIGHT, TREE_ROW_PITCH, TreeDropPlanner,
    TreeSelection, compute_next_scroll_y, drop_indicator_inset, independent_selection, renamed_to,
    tree_click_intent, tree_drag_autoscroll_speed,
  },
};

pub const SIDEBAR_MIN_WIDTH: f32 = 220.0;
pub const SIDEBAR_MAX_WIDTH: f32 = 480.0;
pub const SIDEBAR_DEFAULT_WIDTH: f32 = 280.0;

const DRAG_THRESHOLD_PX: f32 = 4.0;
const WS_FILTER_THRESHOLD: usize = 8;

pub type OpenRenameModalCallback = Rc<dyn Fn(Uuid, String)>;
pub type OpenEmojiModalCallback = Rc<dyn Fn(Uuid, Option<String>)>;

/// Callbacks bridging sidebar user interactions back to the application shell.
///
/// Preserves all 12 original fields and extends cleanly with Domain 2 1:1 parity hooks.
pub struct SidebarCallbacks {
  // Existing fields (preserved 100%)
  pub on_select_doc: Rc<dyn Fn(Uuid, String)>,
  pub on_new_page: Rc<dyn Fn()>,
  pub on_new_folder: Rc<dyn Fn()>,
  pub on_rename_view: Rc<dyn Fn(Uuid, String)>,
  pub on_trash_view: Rc<dyn Fn(Uuid)>,
  pub on_move_view: Rc<dyn Fn(Uuid, i32)>,
  /// Double-click on a folder row: open its overview pane.
  pub on_open_folder_overview: Rc<dyn Fn(Uuid)>,
  pub on_open_search: Rc<dyn Fn()>,
  pub on_open_settings: Rc<dyn Fn()>,
  pub on_toggle_workspace_menu: Rc<dyn Fn()>,
  pub on_toggle_account_menu: Rc<dyn Fn()>,
  // Domain 2 1:1 parity callbacks
  pub on_open_graph: Rc<dyn Fn()>,
  pub on_open_workspace_settings: Rc<dyn Fn()>,
  pub on_remove_favorite: Rc<dyn Fn(Uuid)>,
  pub on_open_in_new_tab: Rc<dyn Fn(Uuid, String)>,
  pub on_open_in_split_pane: Rc<dyn Fn(Uuid, String)>,
  pub on_open_in_new_window: Rc<dyn Fn(Uuid, String)>,
  pub on_save_as_template: Rc<dyn Fn(Uuid, String)>,
  pub on_open_templates: Rc<dyn Fn(Option<Uuid>)>,
  pub on_new_child_page: Rc<dyn Fn(Uuid)>,
  pub on_new_child_folder: Rc<dyn Fn(Uuid)>,
  pub on_set_icon: Rc<dyn Fn(Uuid, Option<String>)>,
  pub on_duplicate_view: Rc<dyn Fn(Uuid)>,
  pub on_export_folder_backup: Rc<dyn Fn(Uuid)>,
  pub on_export_folder_markdown: Rc<dyn Fn(Uuid)>,
  pub on_export_page_markdown: Rc<dyn Fn(Uuid)>,
  pub on_export_page_html: Rc<dyn Fn(Uuid)>,
  pub on_import_files_into_folder: Rc<dyn Fn(Uuid)>,
  pub on_import_folder_into_folder: Rc<dyn Fn(Uuid)>,
  pub on_open_rename_modal: Option<OpenRenameModalCallback>,
  pub on_open_emoji_modal: Option<OpenEmojiModalCallback>,
  pub on_transfer_move: Rc<dyn Fn(Vec<Uuid>)>,
  pub on_transfer_copy: Rc<dyn Fn(Vec<Uuid>)>,
  pub on_batch_trash: Rc<dyn Fn(Vec<Uuid>)>,
  pub on_reorder_views: Rc<dyn Fn(Option<Uuid>, Vec<Uuid>)>,
  /// Optional shared sort-order signal & setter for the page tree and overview.
  pub sort_order: Option<Signal<mica_client::TreeSortOrder>>,
  pub on_change_sort: Rc<dyn Fn(mica_client::TreeSortOrder)>,
  /// Optional sidebar collapse button mounted in the workspace header on Web
  /// (where the 34px desktop tab bar is omitted to avoid double browser tabs).
  pub on_toggle_sidebar: Option<Rc<dyn Fn()>>,
  /// Optional folder public share callback (`view_id`).
  pub on_share_folder: Option<Rc<dyn Fn(Uuid)>>,
  /// Copy canonical slash-separated path (`<workspace>/<folder>/...`) for a view or workspace root (`None`).
  pub on_copy_path: Rc<dyn Fn(Option<Uuid>)>,
  /// Optional debounced hover-prefetch callback (`object_id`) to warm cloud
  /// Markdown previews before the user clicks a sidebar page.
  pub on_hover_doc: Option<Rc<dyn Fn(Uuid)>>,
}

impl Default for SidebarCallbacks {
  fn default() -> Self {
    let noop0 = || Rc::new(|| {}) as Rc<dyn Fn()>;
    let noop_u = || Rc::new(|_: Uuid| {}) as Rc<dyn Fn(Uuid)>;
    let noop_us = || Rc::new(|_: Uuid, _: String| {}) as Rc<dyn Fn(Uuid, String)>;
    let noop_v = || Rc::new(|_: Vec<Uuid>| {}) as Rc<dyn Fn(Vec<Uuid>)>;
    Self {
      on_select_doc: noop_us(),
      on_new_page: noop0(),
      on_new_folder: noop0(),
      on_rename_view: noop_us(),
      on_trash_view: noop_u(),
      on_move_view: Rc::new(|_, _| {}),
      on_open_folder_overview: noop_u(),
      on_open_search: noop0(),
      on_open_settings: noop0(),
      on_toggle_workspace_menu: noop0(),
      on_toggle_account_menu: noop0(),
      on_open_graph: noop0(),
      on_open_workspace_settings: noop0(),
      on_remove_favorite: noop_u(),
      on_open_in_new_tab: noop_us(),
      on_open_in_split_pane: noop_us(),
      on_open_in_new_window: noop_us(),
      on_save_as_template: noop_us(),
      on_open_templates: Rc::new(|_| {}),
      on_new_child_page: noop_u(),
      on_new_child_folder: noop_u(),
      on_set_icon: Rc::new(|_, _| {}),
      on_duplicate_view: noop_u(),
      on_export_folder_backup: noop_u(),
      on_export_folder_markdown: noop_u(),
      on_export_page_markdown: noop_u(),
      on_export_page_html: noop_u(),
      on_import_files_into_folder: noop_u(),
      on_import_folder_into_folder: noop_u(),
      on_open_rename_modal: None,
      on_open_emoji_modal: None,
      on_transfer_move: noop_v(),
      on_transfer_copy: noop_v(),
      on_batch_trash: noop_v(),
      on_reorder_views: Rc::new(|_, _| {}),
      sort_order: None,
      on_change_sort: Rc::new(|_| {}),
      on_toggle_sidebar: None,
      on_share_folder: None,
      on_copy_path: Rc::new(|_| {}),
      on_hover_doc: None,
    }
  }
}

/// Workspace item displayed in the `320px` [`workspace_switcher_popover`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceSwitcherItem {
  pub id: Uuid,
  pub name: String,
  pub is_local: bool,
  pub page_count: usize,
  pub is_encrypted: bool,
  pub is_locked: bool,
}

/// Callbacks for [`workspace_switcher_popover`].
pub struct WorkspaceSwitcherCallbacks {
  pub on_select: Rc<dyn Fn(Uuid)>,
  pub on_create: Rc<dyn Fn(String)>,
  pub on_open_create_e2ee: Rc<dyn Fn(String)>,
  pub on_rename: Rc<dyn Fn(Uuid, String)>,
  pub on_export_backup: Rc<dyn Fn(Uuid)>,
  pub on_export_markdown: Rc<dyn Fn(Uuid)>,
  pub on_import_files: Rc<dyn Fn(Uuid)>,
  pub on_import_folder: Rc<dyn Fn(Uuid)>,
  pub on_delete: Rc<dyn Fn(Uuid)>,
  pub on_import_workspace_zip: Rc<dyn Fn()>,
  pub on_import_workspace_notion: Rc<dyn Fn()>,
  pub on_close: Rc<dyn Fn()>,
}

impl Default for WorkspaceSwitcherCallbacks {
  fn default() -> Self {
    let noop0 = || Rc::new(|| {}) as Rc<dyn Fn()>;
    let noop_u = || Rc::new(|_: Uuid| {}) as Rc<dyn Fn(Uuid)>;
    Self {
      on_select: noop_u(),
      on_create: Rc::new(|_| {}),
      on_open_create_e2ee: Rc::new(|_| {}),
      on_rename: Rc::new(|_, _| {}),
      on_export_backup: noop_u(),
      on_export_markdown: noop_u(),
      on_import_files: noop_u(),
      on_import_folder: noop_u(),
      on_delete: noop_u(),
      on_import_workspace_zip: noop0(),
      on_import_workspace_notion: noop0(),
      on_close: noop0(),
    }
  }
}

// ── Internal State ────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
enum ContextMenuTarget {
  TreeRow {
    view_id: Uuid,
    object_id: Uuid,
    name: String,
    icon: Option<String>,
    is_folder: bool,
    expanded: bool,
  },
  Batch {
    ids: Vec<Uuid>,
  },
  Favorite {
    doc_id: Uuid,
  },
}

#[derive(Clone, Debug, PartialEq)]
struct ContextMenuState {
  target: ContextMenuTarget,
  x: f32,
  y: f32,
}

#[derive(Clone, Debug, PartialEq)]
struct PendingDrag {
  source_view_id: Uuid,
  start_page_x: f32,
  start_page_y: f32,
}

#[derive(Clone, Debug, PartialEq)]
enum DragTarget {
  Row {
    target_idx: usize,
    target_view_id: Uuid,
    mode: DropMode,
    level: usize,
    allowed: bool,
  },
  Root,
}

#[derive(Clone, Debug, PartialEq)]
struct ActiveDrag {
  dragged_ids: Vec<Uuid>,
  lead_name: String,
  lead_icon: Option<String>,
  lead_is_folder: bool,
  target: Option<DragTarget>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct DragState {
  pending: Option<PendingDrag>,
  active: Option<ActiveDrag>,
}

struct TreeRowContext {
  tree: Rc<RefCell<PageTreeModel>>,
  tree_rev: Signal<u64>,
  visible_rows: Memo<Rc<Vec<TreeRow>>>,
  active_doc: Signal<Option<Uuid>>,
  focused_nav_id: Signal<Option<Uuid>>,
  root_focused: Signal<bool>,
  dark_mode: Signal<bool>,
  sidebar_hovered: Signal<bool>,
  selection: Signal<TreeSelection>,
  context_menu: Signal<Option<ContextMenuState>>,
  page_to_local: Signal<(f32, f32)>,
  drag_state: Signal<DragState>,
  drag_fx: Signal<Option<DragFxLayout>>,
  drag_fallback_slot: Signal<usize>,
  drag_dwell: Signal<Option<(Uuid, f32)>>,
  drag_pointer: Signal<(f32, f32)>,
  drag_page_pointer: Signal<(f32, f32)>,
  drag_autoscroll_speed: Signal<f32>,
  tree_list_ref: ElementRef,
  tree_container_ref: ElementRef,
  tree_scroll_y: Signal<f32>,
  tree_content_h: Signal<f32>,
  tree_viewport_h: Signal<f32>,
  tree_page_origin: Signal<(f32, f32)>,
  just_dragged: Signal<bool>,
  last_pointer_is_touch: Signal<bool>,
  touch_down: Signal<bool>,
  touch_drag_active: Signal<bool>,
  rename_modal_open: Signal<bool>,
  rename_modal_view: Signal<Option<Uuid>>,
  rename_modal_initial: Signal<String>,
  emoji_modal_open: Signal<bool>,
  emoji_modal_view: Signal<Option<Uuid>>,
  emoji_modal_current: Signal<Option<String>>,
  inline_rename: SidebarInlineRenameSignal,
  cb: Rc<SidebarCallbacks>,
}

/// Ambient request signal asking the sidebar page tree to scroll a specific
/// `view_id` into view (e.g., after jumping from global search, backlinks, or
/// cross-workspace navigation).
#[derive(Clone, Copy)]
pub struct SidebarRevealSignal {
  pub target: Signal<Option<(Uuid, u64)>>,
}

impl Default for SidebarRevealSignal {
  fn default() -> Self {
    Self::new()
  }
}

impl SidebarRevealSignal {
  pub fn new() -> Self {
    Self {
      target: signal(None),
    }
  }

  /// Scroll the sidebar page tree to reveal `view_id` (monotonic generation ensures
  /// repeated reveals of the same row still re-center if the user scrolled away).
  pub fn request(&self, view_id: Uuid) {
    let next_gen = self
      .target
      .try_get()
      .flatten()
      .map(|(_, g)| g.wrapping_add(1))
      .unwrap_or(1);
    let _ = self.target.try_set(Some((view_id, next_gen)));
  }
}

/// Ambient controller identifying a sidebar tree row currently in inline rename
/// mode (e.g., immediately after creating a new folder), plus an outside-click
/// commit trigger so clicking non-input regions on desktop/web releases edit mode.
#[derive(Clone)]
pub struct SidebarInlineRenameSignal {
  pub active_view: Signal<Option<Uuid>>,
  pub commit_rev: Signal<u64>,
  pub hit_inside: Rc<std::cell::Cell<bool>>,
}

impl Default for SidebarInlineRenameSignal {
  fn default() -> Self {
    Self::new()
  }
}

impl SidebarInlineRenameSignal {
  pub fn new() -> Self {
    Self {
      active_view: signal(None),
      commit_rev: signal(0),
      hit_inside: Rc::new(std::cell::Cell::new(false)),
    }
  }

  /// Commit the current inline folder rename draft (if any) and exit edit mode.
  pub fn request_commit(&self) {
    if self.active_view.try_get().flatten().is_some() {
      let next = self.commit_rev.try_get().unwrap_or(0).wrapping_add(1);
      let _ = self.commit_rev.try_set(next);
    }
  }
}

// ── Main Sidebar View ─────────────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
pub fn sidebar_view(
  tree: Rc<RefCell<PageTreeModel>>,
  tree_rev: Signal<u64>,
  active_doc: Signal<Option<Uuid>>,
  focused_nav_id: Signal<Option<Uuid>>,
  root_focused: Signal<bool>,
  favorite_pages: Signal<Vec<(Uuid, String)>>,
  sidebar_width: Signal<f32>,
  workspace_name: Signal<String>,
  account_name: Signal<String>,
  dark_mode: Signal<bool>,
  cb: Rc<SidebarCallbacks>,
) -> impl IntoElement {
  let (show_favorites, show_pages, sidebar_hovered) = (signal(true), signal(true), signal(false));
  let sort_menu_open = signal(false);
  let sort_order_sig = cb
    .sort_order
    .unwrap_or_else(|| signal(mica_client::TreeSortOrder::manual()));
  let on_change_sort = cb.on_change_sort.clone();
  let selection: Signal<TreeSelection> = signal(TreeSelection::new());
  let context_menu: Signal<Option<ContextMenuState>> = signal(None);
  let page_to_local: Signal<(f32, f32)> = signal((0.0_f32, 36.0_f32));
  let drag_state: Signal<DragState> = signal(DragState::default());
  let drag_fx: Signal<Option<DragFxLayout>> = signal(None);
  let drag_fallback_slot: Signal<usize> = signal(0usize);
  let drag_dwell: Signal<Option<(Uuid, f32)>> = signal(None);
  let drag_pointer: Signal<(f32, f32)> = signal((0.0_f32, 0.0_f32));
  let drag_page_pointer: Signal<(f32, f32)> = signal((0.0_f32, 0.0_f32));
  let drag_autoscroll_speed: Signal<f32> = signal(0.0_f32);
  let tree_list_ref = element_ref();
  let tree_container_ref = element_ref();
  let sidebar_ref = element_ref();
  let tree_scroll_y: Signal<f32> = signal(0.0_f32);
  let tree_content_h: Signal<f32> = signal(0.0_f32);
  let tree_viewport_h: Signal<f32> = signal(0.0_f32);
  let tree_page_origin: Signal<(f32, f32)> = signal((0.0_f32, 0.0_f32));
  let just_dragged = signal(false);
  let last_pointer_is_touch = signal(cfg!(any(target_os = "android", target_os = "ios")));
  let touch_down = signal(false);
  let touch_drag_active = signal(false);
  let (rename_modal_open, rename_modal_view, rename_modal_initial) =
    (signal(false), signal(None::<Uuid>), signal(String::new()));
  let (emoji_modal_open, emoji_modal_view, emoji_modal_current) =
    (signal(false), signal(None::<Uuid>), signal(None::<String>));
  let inline_rename = use_context::<SidebarInlineRenameSignal>().unwrap_or_default();
  let inline_rename_view = inline_rename.active_view;
  let reveal_ctl = use_context::<SidebarRevealSignal>();

  {
    let tree_scroll = tree.clone();
    let list_ref_scroll = tree_list_ref;
    effect(move || {
      let Some(vid) = inline_rename_view.get() else {
        return;
      };
      if let Some(idx) = tree_scroll
        .borrow()
        .visible_rows()
        .iter()
        .position(|r| r.view_id == vid)
      {
        list_ref_scroll.scroll_to_index(idx as u32, Percentage(0.5), px(0.0), false);
      }
    });
  }

  if let Some(reveal_sig) = reveal_ctl {
    let tree_rev_scroll = tree.clone();
    let list_ref_reveal = tree_list_ref;
    effect(move || {
      let Some((vid, _)) = reveal_sig.target.get() else {
        return;
      };
      if let Some(idx) = tree_rev_scroll
        .borrow()
        .visible_rows()
        .iter()
        .position(|r| r.view_id == vid)
      {
        list_ref_reveal.scroll_to_index(idx as u32, Percentage(0.5), px(0.0), false);
      }
    });
  }

  // Esc closes inline rename, context menu, cancels active drag, or clears multi-selection.
  effect(move || {
    let active_any = inline_rename_view.get().is_some()
      || context_menu.get().is_some()
      || drag_state.get().active.is_some()
      || !selection.get().is_empty();
    if !active_any || rename_modal_open.get() || emoji_modal_open.get() {
      return;
    }
    on_key_with(
      "escape",
      KeyOptions {
        when: When::Always,
        repeat: false,
        pass_through: true,
        ..KeyOptions::default()
      },
      move |_| {
        if inline_rename_view.get_untracked().is_some() {
          inline_rename_view.set(None);
        } else if context_menu.get_untracked().is_some() {
          context_menu.set(None);
        } else if drag_state.get_untracked().active.is_some() {
          drag_autoscroll_speed.set(0.0);
          drag_state.set(DragState::default());
        } else {
          let mut s = selection.get_untracked();
          if s.clear() {
            selection.set(s);
          }
        }
      },
    );
  });

  {
    let tree_vis = tree.clone();
    effect(move || {
      tree_rev.get();
      let tree_borrow = tree_vis.borrow();
      let visible = tree_borrow.visible_rows();
      let mut s = selection.get_untracked();
      if s.retain_visible(&visible) {
        selection.set(s);
      }
      if let Some(fid) = focused_nav_id.get_untracked()
        && !tree_borrow.get(fid).is_some_and(|v| !v.is_deleted)
      {
        focused_nav_id.set(None);
      }
      // Clamp cached scroll offset whenever rows collapse or workspace switches
      // so stale scroll_y never shifts subsequent drag hit-testing.
      let vh = tree_viewport_h.get_untracked();
      let max_scroll = ((visible.len() as f32) * TREE_ROW_PITCH - vh).max(0.0);
      let cur_scroll = tree_scroll_y.get_untracked();
      if cur_scroll > max_scroll {
        tree_scroll_y.set(max_scroll);
      }
    });
  }

  let visible_rows: Memo<Rc<Vec<TreeRow>>> = {
    let tree_vr = tree.clone();
    computed(move || {
      tree_rev.get();
      Rc::new(tree_vr.borrow().visible_rows())
    })
  };

  let tree_ctx = Rc::new(TreeRowContext {
    tree: tree.clone(),
    tree_rev,
    visible_rows,
    active_doc,
    focused_nav_id,
    root_focused,
    dark_mode,
    sidebar_hovered,
    selection,
    context_menu,
    page_to_local,
    drag_state,
    drag_fx,
    drag_fallback_slot,
    drag_dwell,
    drag_pointer,
    drag_page_pointer,
    drag_autoscroll_speed,
    tree_list_ref,
    tree_container_ref,
    tree_scroll_y,
    tree_content_h,
    tree_viewport_h,
    tree_page_origin,
    just_dragged,
    last_pointer_is_touch,
    touch_down,
    touch_drag_active,
    rename_modal_open,
    rename_modal_view,
    rename_modal_initial,
    emoji_modal_open,
    emoji_modal_view,
    emoji_modal_current,
    inline_rename,
    cb: cb.clone(),
  });

  // Recompute spring drag layout (row shifts, open slot, receiving folder zone)
  // whenever drag target or tree structure changes.
  {
    let tree_fx = tree.clone();
    effect(move || {
      tree_rev.get();
      let st = drag_state.get();
      let Some(active) = st.active else {
        if drag_fx.get_untracked().is_some() {
          drag_fx.set(None);
        }
        if drag_dwell.get_untracked().is_some() {
          drag_dwell.set(None);
        }
        return;
      };
      let visible = tree_fx.borrow().visible_rows();
      let fx_target = active.target.as_ref().map(|t| match t {
        DragTarget::Root => DragFxTarget::Root,
        DragTarget::Row {
          target_idx,
          mode,
          level,
          allowed,
          ..
        } => DragFxTarget::Row {
          target_idx: *target_idx,
          mode: *mode,
          level: *level,
          allowed: *allowed,
        },
      });
      let fallback = drag_fallback_slot.get_untracked();
      let next = compute_drag_fx_layout(&visible, &active.dragged_ids, fx_target, fallback);
      if next.show_slot_pill && fallback != next.open_slot {
        drag_fallback_slot.set(next.open_slot);
      }
      drag_fx.set(Some(next));
    });
  }

  // Hovering a collapsed folder for 450ms sweeps a progress wash and auto-expands it.
  {
    let tree_dwell = tree.clone();
    let dwell_target = computed(move || -> Option<Uuid> {
      tree_rev.get();
      let st = drag_state.get();
      let active = st.active.as_ref()?;
      let Some(DragTarget::Row {
        target_view_id,
        mode: DropMode::Into,
        allowed: true,
        ..
      }) = active.target
      else {
        return None;
      };
      let visible = tree_dwell.borrow().visible_rows();
      visible
        .iter()
        .find(|r| r.view_id == target_view_id && r.is_folder && !r.expanded)
        .map(|r| r.view_id)
    });
    let tree_expand = tree.clone();
    effect(move || {
      let Some(folder_id) = dwell_target.get() else {
        if drag_dwell.get_untracked().is_some() {
          drag_dwell.set(None);
        }
        return;
      };
      let elapsed = Rc::new(Cell::new(0u64));
      drag_dwell.set(Some((folder_id, 0.0)));
      let elapsed_tick = elapsed.clone();
      let tree_tick = tree_expand.clone();
      let task = set_interval(Duration::from_millis(DWELL_TICK_MS), move || {
        let still_hovered = drag_state.get_untracked().active.as_ref().is_some_and(|a| {
          matches!(
            a.target,
            Some(DragTarget::Row {
              target_view_id,
              mode: DropMode::Into,
              allowed: true,
              ..
            }) if target_view_id == folder_id
          )
        });
        if !still_hovered {
          drag_dwell.set(None);
          return;
        }
        let next_ms = elapsed_tick.get().saturating_add(DWELL_TICK_MS);
        elapsed_tick.set(next_ms);
        if next_ms >= DWELL_EXPAND_MS {
          drag_dwell.set(None);
          tree_tick.borrow_mut().set_expanded(folder_id, true);
          tree_rev.set(tree_rev.get_untracked() + 1);
        } else {
          drag_dwell.set(Some((folder_id, dwell_progress_eased(next_ms))));
        }
      });
      cleanup(move || {
        task.cancel();
        if drag_dwell.try_get().flatten().is_some() {
          let _ = drag_dwell.try_set(None);
        }
      });
    });
  }

  // Smooth 60fps edge auto-scroll while dragging tree rows near/past top or bottom edge.
  // Gated on a boolean memo so speed changes never reset the 16ms interval.
  {
    let ctx_auto = tree_ctx.clone();
    let autoscroll_active = computed(move || {
      drag_state.get().active.is_some() && drag_autoscroll_speed.get().abs() >= 0.1
    });
    effect(move || {
      if !autoscroll_active.get() {
        return;
      }
      let ctx_tick = ctx_auto.clone();
      let task = set_interval(Duration::from_millis(16), move || {
        let speed = ctx_tick.drag_autoscroll_speed.get_untracked();
        if speed.abs() < 0.1 || ctx_tick.drag_state.get_untracked().active.is_none() {
          ctx_tick.drag_autoscroll_speed.set(0.0);
          return;
        }
        let row_count = ctx_tick.tree.borrow().visible_rows().len();
        let cur_y = ctx_tick.tree_scroll_y.get_untracked();
        let ch = (row_count as f32) * TREE_ROW_PITCH;
        let vh = ctx_tick.tree_viewport_h.get_untracked();
        let next_y = compute_next_scroll_y(cur_y, speed, ch, vh, row_count);
        if (next_y - cur_y).abs() >= 0.5 {
          ctx_tick.tree_scroll_y.set(next_y);
          ctx_tick.tree_list_ref.scroll_to_offset(px(next_y), false);
          update_drag_target_after_autoscroll(&ctx_tick, next_y, vh);
        }
      });
      cleanup(move || task.cancel());
    });
  }

  let (ctx_move, ctx_up, ctx_menu_overlay) = (tree_ctx.clone(), tree_ctx.clone(), tree_ctx.clone());
  let (ctx_resp_move, ctx_resp_rel, ctx_resp_term, ctx_touch) = (
    tree_ctx.clone(),
    tree_ctx.clone(),
    tree_ctx.clone(),
    tree_ctx.clone(),
  );
  let (cb_rename_submit, cb_emoji_pick) = (cb.clone(), cb.clone());

  view()
    .test_id("mica-sidebar")
    .element_ref(&sidebar_ref)
    .relative()
    .w(move || {
      px(
        sidebar_width
          .get()
          .clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH),
      )
    })
    .h_full()
    .flex_shrink_0()
    .border_r_1()
    .border_color(move || palette(dark_mode.get()).border_subtle)
    .bg(move || palette(dark_mode.get()).surface_raised)
    .on_mouse_enter(move |_: &MouseEvent| sidebar_hovered.set(true))
    .on_mouse_leave(move |_: &MouseEvent| {
      sidebar_hovered.set(false);
      drag_autoscroll_speed.set(0.0);
    })
    .claim_touches(
      TouchClaim::on_move()
        .block_native(true)
        .ask(move |req: &ClaimRequest| {
          if touch_drag_active.get_untracked() {
            req.claim();
          }
        }),
    )
    .keep_touches(true)
    .on_responder_move(move |e: &ResponderEvent| {
      if !ctx_resp_move.touch_drag_active.get_untracked() {
        return;
      }
      let (ox, oy) = ctx_resp_move.page_to_local.get_untracked();
      ctx_resp_move
        .drag_pointer
        .set((e.page.x.0 - ox, e.page.y.0 - oy));
      update_drag_autoscroll(&ctx_resp_move, e.page.x.0, e.page.y.0);
      update_drag_target_from_pointer(&ctx_resp_move, e.page.x.0, e.page.y.0);
    })
    .on_responder_release(move |_: &ResponderEvent| {
      finish_sidebar_drag(&ctx_resp_rel, true);
    })
    .on_responder_terminate(move |_: &ResponderEvent| {
      finish_sidebar_drag(&ctx_resp_term, false);
    })
    .on_touch(move |e: &TouchEvent| {
      let Some(pt) = e
        .points
        .iter()
        .find(|p| p.changed)
        .or_else(|| e.points.first())
      else {
        return;
      };
      let is_touch = matches!(pt.pointer_type, PointerType::Touch | PointerType::Pen);
      match e.phase {
        TouchPhase::Start => {
          ctx_touch.last_pointer_is_touch.set(is_touch);
          ctx_touch.touch_down.set(is_touch);
          let sref = sidebar_ref;
          let p2l = ctx_touch.page_to_local;
          spawn(async move {
            if let Some(pm) = sref.measure().await {
              p2l.set((pm.page.x.0, pm.page.y.0));
            }
          });
        }
        TouchPhase::Move if is_touch => {
          if ctx_touch.touch_drag_active.get_untracked() {
            let (ox, oy) = ctx_touch.page_to_local.get_untracked();
            ctx_touch
              .drag_pointer
              .set((pt.page.x.0 - ox, pt.page.y.0 - oy));
            update_drag_autoscroll(&ctx_touch, pt.page.x.0, pt.page.y.0);
            update_drag_target_from_pointer(&ctx_touch, pt.page.x.0, pt.page.y.0);
          }
        }
        TouchPhase::End if is_touch => {
          ctx_touch.touch_down.set(false);
          if ctx_touch.touch_drag_active.get_untracked() {
            finish_sidebar_drag(&ctx_touch, true);
          }
        }
        TouchPhase::Cancel if is_touch => {
          ctx_touch.touch_down.set(false);
          if ctx_touch.touch_drag_active.get_untracked() {
            finish_sidebar_drag(&ctx_touch, false);
          }
        }
        TouchPhase::Move | TouchPhase::End | TouchPhase::Cancel => {}
      }
    })
    .on_mouse_move(move |e: &MouseEvent| {
      ctx_move.page_to_local.set((
        e.page_position.x.0 - e.position.x.0,
        e.page_position.y.0 - e.position.y.0,
      ));
      if ctx_move.touch_drag_active.get_untracked() || ctx_move.touch_down.get_untracked() {
        return;
      }
      let st = ctx_move.drag_state.get_untracked();
      if st.active.is_none() && st.pending.is_none() {
        return;
      }
      if e.pressed_button != Some(MouseButton::Left) {
        // Mouse was released outside the sidebar (so `on_mouse_up` here did not fire):
        // cancel any dangling drag cleanly rather than committing a stale drop.
        ctx_move.drag_autoscroll_speed.set(0.0);
        ctx_move.drag_state.set(DragState::default());
        return;
      }
      if st.active.is_some() {
        ctx_move.drag_pointer.set((e.position.x.0, e.position.y.0));
        update_drag_autoscroll(&ctx_move, e.page_position.x.0, e.page_position.y.0);
        update_drag_target_from_pointer(&ctx_move, e.page_position.x.0, e.page_position.y.0);
      } else if let Some(pending) = st.pending.clone() {
        let dx = e.page_position.x.0 - pending.start_page_x;
        let dy = e.page_position.y.0 - pending.start_page_y;
        if dx.hypot(dy) >= DRAG_THRESHOLD_PX {
          start_active_drag(
            &ctx_move,
            pending.source_view_id,
            e.position.x.0,
            e.position.y.0,
            e.page_position.x.0,
            e.page_position.y.0,
          );
        }
      }
    })
    .on_mouse_up(move |_: &MouseEvent| {
      finish_sidebar_drag(&ctx_up, true);
    })
    .child(workspace_header(workspace_name, dark_mode, cb.clone()))
    .child(search_pill(dark_mode, cb.clone()))
    .child(crate::extension_views::sidebar(dark_mode))
    .child(favorites_section(
      tree.clone(),
      tree_rev,
      favorite_pages,
      active_doc,
      show_favorites,
      dark_mode,
      context_menu,
      page_to_local,
      cb.clone(),
    ))
    .child(pages_section_header(
      show_pages,
      sort_order_sig,
      sort_menu_open,
      dark_mode,
      cb.clone(),
    ))
    .child(
      view()
        .flex_1()
        .min_h(px(0.0))
        .px_2()
        .py_1()
        .child(when(move || show_pages.get(), {
          let ctx = tree_ctx.clone();
          move || page_tree_area(ctx.clone())
        })),
    )
    // Recycle Bin lives exclusively in `设置 → 回收站` (matching Flutter 1:1, hidden from sidebar footer).
    .child(account_footer(account_name, dark_mode, cb))
    .child(sidebar_resize_handle(sidebar_width, dark_mode))
    .child(context_menu_overlay(ctx_menu_overlay))
    .child(crate::overview_controls::sort_menu_popover(
      sort_menu_open,
      sort_order_sig,
      dark_mode,
      Some(10.0),
      None,
      128.0,
      on_change_sort,
    ))
    .child(drag_ghost_overlay(drag_state, drag_pointer, dark_mode))
    .child(rename_dialog_modal(
      rename_modal_open,
      rename_modal_initial,
      "重命名",
      dark_mode,
      Rc::new(move |new_name: String| {
        if let Some(vid) = rename_modal_view.get_untracked() {
          (cb_rename_submit.on_rename_view)(vid, new_name);
        }
        rename_modal_open.set(false);
        rename_modal_view.set(None);
      }),
      Rc::new(move || {
        rename_modal_open.set(false);
        rename_modal_view.set(None);
      }),
    ))
    .child(emoji_picker_modal(
      emoji_modal_open,
      emoji_modal_current,
      dark_mode,
      Rc::new(move |picked: Option<String>| {
        if let Some(vid) = emoji_modal_view.get_untracked() {
          (cb_emoji_pick.on_set_icon)(vid, picked);
        }
        emoji_modal_open.set(false);
        emoji_modal_view.set(None);
      }),
      Rc::new(move || {
        emoji_modal_open.set(false);
        emoji_modal_view.set(None);
      }),
    ))
}

// ── Header Row: WorkspaceSelector + 关系图 + 工作区设置 ────────────────────────

fn workspace_header(
  workspace_name: Signal<String>,
  dark_mode: Signal<bool>,
  cb: Rc<SidebarCallbacks>,
) -> impl IntoElement {
  let cb_ws = cb.clone();
  let cb_graph = cb.clone();
  let cb_ws_set = cb.clone();
  let on_toggle_sb = cb.on_toggle_sidebar.clone();

  view()
    .h(px(40.0))
    .px_2()
    .flex_row()
    .items_center()
    .justify_between()
    .gap_1()
    .child(
      button()
        .test_id("workspace-switcher-btn")
        .accessibility_label(ui("切换或新建工作区"))
        .flex_1()
        .min_w(px(0.0))
        .h(px(32.0))
        .px(px(6.0))
        .flex_row()
        .items_center()
        .gap_2()
        .rounded(px(6.0))
        .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
        .on_press(move || (cb_ws.on_toggle_workspace_menu)())
        .child(
          view()
            .w(px(22.0))
            .h(px(22.0))
            .flex_shrink_0()
            .rounded(px(6.0))
            .items_center()
            .justify_center()
            .bg(move || palette(dark_mode.get()).surface_hover)
            .child(dynamic(move || {
              mica_icons::cloud(palette(dark_mode.get()).text_primary_hex)
            })),
        )
        .child(
          text(move || crate::i18n::workspace_label(&workspace_name.get()))
            .flex_1()
            .text_size(px(14.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || palette(dark_mode.get()).text_primary)
            .truncate(),
        )
        .child(dynamic(move || {
          mica_icons::chevrons_up_down(palette(dark_mode.get()).text_faint_hex)
        })),
    )
    .child(
      view()
        .flex_row()
        .items_center()
        .gap_1()
        .flex_shrink_0()
        .child(crate::tooltip::with_tooltip(
          button()
            .test_id("open-graph-btn")
            .accessibility_label(ui("关系图"))
            .w(px(28.0))
            .h(px(28.0))
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
            .on_press(move || {
              crate::tooltip::hide_tooltip();
              (cb_graph.on_open_graph)();
            })
            .child(dynamic(move || {
              mica_icons::graph_nodes(palette(dark_mode.get()).text_muted_hex)
            })),
          "关系图谱",
        ))
        .child(crate::tooltip::with_tooltip(
          button()
            .test_id("open-ws-settings-btn")
            .accessibility_label(ui("工作区设置"))
            .w(px(28.0))
            .h(px(28.0))
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
            .on_press(move || {
              crate::tooltip::hide_tooltip();
              (cb_ws_set.on_open_workspace_settings)();
            })
            .child(dynamic(move || {
              mica_icons::settings_gear(palette(dark_mode.get()).text_muted_hex)
            })),
          "工作区设置",
        ))
        .child(when(
          {
            let has_toggle = on_toggle_sb.is_some();
            move || has_toggle
          },
          move || {
            let toggle = on_toggle_sb.clone();
            crate::tooltip::with_tooltip(
              button()
                .test_id("toggle-sidebar-btn")
                .accessibility_label(ui("折叠侧边栏"))
                .w(px(28.0))
                .h(px(28.0))
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                .on_press(move || {
                  crate::tooltip::hide_tooltip();
                  if let Some(ref f) = toggle {
                    f();
                  }
                })
                .child(dynamic(move || {
                  mica_icons::sidebar_toggle(palette(dark_mode.get()).text_muted_hex)
                })),
              "折叠侧边栏",
            )
          },
        )),
    )
}

// ── Search Pill ───────────────────────────────────────────────────────────────

fn search_pill(dark_mode: Signal<bool>, cb: Rc<SidebarCallbacks>) -> impl IntoElement {
  view().px_3().pb_2().child(
    button()
      .test_id("open-search-btn")
      .accessibility_label(ui("搜索工作区"))
      .w_full()
      .h(px(30.0))
      .px_2()
      .flex_row()
      .items_center()
      .justify_between()
      .rounded(px(6.0))
      .bg(move || palette(dark_mode.get()).surface_sunken)
      .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
      .on_press(move || (cb.on_open_search)())
      .child(
        view()
          .flex_row()
          .items_center()
          .gap_2()
          .child(dynamic(move || {
            mica_icons::search(palette(dark_mode.get()).text_ghost_hex)
          }))
          .child(
            text(move || crate::mica_theme::tr("搜索...", "Search..."))
              .text_size(move || px((13.0 * crate::mica_theme::ui_scale_factor()).round()))
              .text_color(move || palette(dark_mode.get()).text_ghost),
          ),
      )
      .child(
        text("Ctrl+Shift+F")
          .text_size(move || px((11.0 * crate::mica_theme::ui_scale_factor()).round()))
          .text_color(move || palette(dark_mode.get()).text_faint),
      ),
  )
}

// ── Favorites Section (`max_h(180)`, `30px` rows, `pl(20)`, Emoji/doc, ctx) ───

#[allow(clippy::too_many_arguments)]
fn favorites_section(
  tree: Rc<RefCell<PageTreeModel>>,
  tree_rev: Signal<u64>,
  favorite_pages: Signal<Vec<(Uuid, String)>>,
  active_doc: Signal<Option<Uuid>>,
  show_favorites: Signal<bool>,
  dark_mode: Signal<bool>,
  context_menu: Signal<Option<ContextMenuState>>,
  page_to_local: Signal<(f32, f32)>,
  cb: Rc<SidebarCallbacks>,
) -> impl IntoElement {
  when(move || !favorite_pages.get().is_empty(), {
    let cb_outer = cb.clone();
    let tree_outer = tree.clone();
    move || {
      let cb_list = cb_outer.clone();
      let tree_list = tree_outer.clone();
      view()
        .w_full()
        .pt(px(6.0))
        .pb_1()
        .child(section_toggle_header(
          "收藏",
          "toggle-favorites-section",
          "展开或收起收藏列表",
          show_favorites,
          dark_mode,
        ))
        .child(when(move || show_favorites.get(), {
          let cb_rows = cb_list.clone();
          let tree_rows = tree_list.clone();
          move || {
            let cb_dyn = cb_rows.clone();
            let tree_dyn = tree_rows.clone();
            scroll().w_full().max_h(px(180.0)).child(dynamic(move || {
              tree_rev.get();
              let items = favorite_pages.get();
              let curr = active_doc.get();
              let p = palette(dark_mode.get());
              let rows_snapshot = tree_dyn.borrow().visible_rows();
              let mut list = view().w_full().px_2();
              for (idx, (doc_id, raw_name)) in items.into_iter().enumerate() {
                let select_cb = cb_dyn.clone();
                let is_active = curr == Some(doc_id);
                let display_name = if raw_name.trim().is_empty() {
                  t!("新页面").to_string()
                } else {
                  raw_name.clone()
                };
                let icon_emoji = tree_dyn
                  .borrow()
                  .get(doc_id)
                  .and_then(|v| v.icon.clone())
                  .or_else(|| {
                    rows_snapshot
                      .iter()
                      .find(|r| r.object_id == doc_id || r.view_id == doc_id)
                      .and_then(|r| r.icon.clone())
                  })
                  .filter(|s| !s.trim().is_empty());
                let open_name = raw_name;
                let aux_name = open_name.clone();
                let aux_cb = select_cb.clone();
                list = list.child(
                  view()
                    .test_id(&format!("favorite-page-{idx}"))
                    .role(AccessibilityRole::Button)
                    .label(SharedString::from(tf!(
                      "打开收藏页面 {display_name}",
                      "Open favorite {display_name}"
                    )))
                    .w_full()
                    .h(px(TREE_ROW_HEIGHT))
                    .pl(px(20.0))
                    .pr(px(6.0))
                    .flex_row()
                    .items_center()
                    .rounded(px(6.0))
                    .bg(if is_active {
                      p.surface_hover
                    } else {
                      p.surface_raised
                    })
                    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                    .on_press(move |_: &PressEvent| {
                      context_menu.set(None);
                      (select_cb.on_select_doc)(doc_id, open_name.clone());
                    })
                    .on_aux_click(move |e: &AuxClickEvent| {
                      if e.button == AuxClickButton::Middle {
                        context_menu.set(None);
                        (aux_cb.on_open_in_new_tab)(doc_id, aux_name.clone());
                      }
                    })
                    .on_context_menu(move |e: &ContextMenuEvent| {
                      let _ = page_to_local.get_untracked();
                      context_menu.set(Some(ContextMenuState {
                        target: ContextMenuTarget::Favorite { doc_id },
                        x: e.page_position.x.0.max(8.0),
                        y: e.page_position.y.0.max(8.0),
                      }));
                    })
                    .child(
                      view()
                        .w(px(18.0))
                        .h(px(18.0))
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .child(if let Some(emoji) = icon_emoji {
                          view().child(text(emoji).text_size(px(15.0)))
                        } else {
                          view().child(mica_icons::file_doc(if is_active {
                            p.text_primary_hex
                          } else {
                            p.text_muted_hex
                          }))
                        }),
                    )
                    .child(
                      view().flex_1().min_w(px(0.0)).pl(px(6.0)).child(
                        text(display_name)
                          .text_size(px(14.0))
                          .text_color(p.text_primary)
                          .truncate(),
                      ),
                    ),
                );
              }
              list
            }))
          }
        }))
    }
  })
}

fn section_toggle_header(
  label: &'static str,
  tid: &'static str,
  a11y: &'static str,
  expanded: Signal<bool>,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  view()
    .h(px(26.0))
    .px_3()
    .flex_row()
    .items_center()
    .justify_between()
    .child(
      button()
        .test_id(tid)
        .accessibility_label(ui(a11y))
        .flex_row()
        .items_center()
        .gap_1()
        .px_1()
        .py_1()
        .rounded(px(4.0))
        .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
        .on_press(move || expanded.set(!expanded.get_untracked()))
        .child(
          text(label)
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || palette(dark_mode.get()).text_faint),
        )
        .child(dynamic(move || {
          let hex = palette(dark_mode.get()).text_faint_hex;
          if expanded.get() {
            mica_icons::chevron_down(hex)
          } else {
            mica_icons::chevron_right(hex)
          }
        })),
    )
}

// ── Pages Section Header ──────────────────────────────────────────────────────

fn pages_section_header(
  show_pages: Signal<bool>,
  sort_order: Signal<mica_client::TreeSortOrder>,
  sort_menu_open: Signal<bool>,
  dark_mode: Signal<bool>,
  cb: Rc<SidebarCallbacks>,
) -> impl IntoElement {
  let cb_p = cb.clone();
  let cb_f = cb;
  view()
    .h(px(28.0))
    .px_3()
    .flex_row()
    .items_center()
    .justify_between()
    .child(
      button()
        .test_id("toggle-pages-section")
        .accessibility_label(ui("展开或收起页面列表"))
        .flex_row()
        .items_center()
        .gap_1()
        .px_1()
        .py_1()
        .rounded(px(4.0))
        .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
        .on_press(move || show_pages.set(!show_pages.get_untracked()))
        .child(
          text(move || crate::mica_theme::tr("页面", "Pages"))
            .text_size(move || px((12.5 * crate::mica_theme::ui_scale_factor()).round()))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || palette(dark_mode.get()).text_faint),
        )
        .child(dynamic(move || {
          let hex = palette(dark_mode.get()).text_faint_hex;
          if show_pages.get() {
            mica_icons::chevron_down(hex)
          } else {
            mica_icons::chevron_right(hex)
          }
        })),
    )
    .child(
      view()
        .flex_row()
        .items_center()
        .gap_1()
        .child(crate::overview_controls::sort_trigger_button(
          "sidebar-sort-btn",
          sort_order,
          sort_menu_open,
          dark_mode,
        ))
        .child(crate::tooltip::with_tooltip(
          button()
            .test_id("new-page-btn")
            .accessibility_label(ui("新建页面"))
            .w(px(24.0))
            .h(px(24.0))
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
            .on_press(move || {
              crate::tooltip::hide_tooltip();
              show_pages.set(true); // or the new row stays out of sight
              (cb_p.on_new_page)();
            })
            .child(dynamic(move || {
              mica_icons::plus(palette(dark_mode.get()).text_faint_hex)
            })),
          "新建页面",
        ))
        .child(crate::tooltip::with_tooltip(
          button()
            .test_id("new-folder-btn")
            .accessibility_label(ui("新建文件夹"))
            .w(px(24.0))
            .h(px(24.0))
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
            .on_press(move || {
              crate::tooltip::hide_tooltip();
              show_pages.set(true);
              (cb_f.on_new_folder)();
            })
            .child(dynamic(move || {
              mica_icons::folder_plus(palette(dark_mode.get()).text_faint_hex)
            })),
          "新建文件夹",
        )),
    )
}

// ── Virtualized Page Tree + Root Drop Zone ────────────────────────────────────

fn page_tree_area(ctx: Rc<TreeRowContext>) -> impl IntoElement {
  let visible_rows_count = ctx.visible_rows;
  let visible_rows_keys = ctx.visible_rows;
  let row_ctx = ctx.clone();
  let root_ctx = ctx.clone();
  let root_click_ctx = ctx.clone();
  let empty_click_ctx = ctx.clone();
  let scroll_ctx = ctx.clone();
  let layout_ctx = ctx.clone();
  let dark_mode = ctx.dark_mode;

  view()
    .flex_1()
    .w_full()
    .min_h(px(0.0))
    .on_press(move |_: &PressEvent| {
      if empty_click_ctx.just_dragged.get_untracked() {
        empty_click_ctx.just_dragged.set(false);
        return;
      }
      empty_click_ctx.inline_rename.request_commit();
      empty_click_ctx.context_menu.set(None);
      empty_click_ctx.root_focused.set(true);
      empty_click_ctx.focused_nav_id.set(None);
      let mut s = empty_click_ctx.selection.get_untracked();
      if s.clear() {
        empty_click_ctx.selection.set(s);
      }
    })
    .child(
      view()
        .element_ref(&ctx.tree_container_ref)
        .relative()
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .overflow_hidden()
        .on_layout(move |b: &Bounds<Points>| {
          if b.size.height.0 > 0.0 {
            layout_ctx.tree_viewport_h.set(b.size.height.0);
          }
          refresh_tree_list_geometry(&layout_ctx);
        })
        .child(receiving_zone_overlay(
          ctx.drag_fx,
          ctx.tree_scroll_y,
          dark_mode,
        ))
        .child(drag_slot_overlay(ctx.drag_fx, ctx.tree_scroll_y, dark_mode))
        .child(
          list(
            move || visible_rows_count.get().len(),
            move |at: Position| render_tree_row(row_ctx.clone(), at),
          )
          .keys(move || {
            visible_rows_keys
              .get()
              .iter()
              .map(|r| r.view_id.to_string())
              .collect::<Vec<_>>()
          })
          .element_ref(&ctx.tree_list_ref)
          .estimated_item_size(px(TREE_ROW_PITCH))
          .on_scroll(move |e: &ScrollEvent| {
            scroll_ctx.tree_scroll_y.set(e.offset.y.0);
            if e.content_size.height.0 > 0.0 {
              scroll_ctx.tree_content_h.set(e.content_size.height.0);
            }
            if e.size.height.0 > 0.0 {
              scroll_ctx.tree_viewport_h.set(e.size.height.0);
            }
            if scroll_ctx.drag_state.get_untracked().active.is_some() {
              update_drag_target_after_autoscroll(
                &scroll_ctx,
                e.offset.y.0,
                scroll_ctx.tree_viewport_h.get_untracked(),
              );
            }
          })
          .size_full(),
        ),
    )
    .child(
      view()
        .test_id("sidebar-root-drop-zone")
        .w_full()
        .h(px(48.0))
        .flex_shrink_0()
        .pt(px(6.0))
        .on_press(move |_: &PressEvent| {
          if root_click_ctx.just_dragged.get_untracked() {
            root_click_ctx.just_dragged.set(false);
            return;
          }
          root_click_ctx.inline_rename.request_commit();
          root_click_ctx.context_menu.set(None);
          root_click_ctx.root_focused.set(true);
          root_click_ctx.focused_nav_id.set(None);
          let mut s = root_click_ctx.selection.get_untracked();
          if s.clear() {
            root_click_ctx.selection.set(s);
          }
        })
        .on_mouse_move(move |e: &MouseEvent| {
          if e.pressed_button != Some(MouseButton::Left) {
            return;
          }
          let mut st = root_ctx.drag_state.get_untracked();
          if let Some(active) = st.active.as_mut() {
            update_drag_autoscroll(&root_ctx, e.page_position.x.0, e.page_position.y.0);
            if active.target != Some(DragTarget::Root) {
              active.target = Some(DragTarget::Root);
              root_ctx.drag_state.set(st);
            }
          }
        }),
    )
}

// ── Account Footer (`28×28` avatar `本` + `本地工作区` + gear button) ─────────

/// Format the resident bottom-left account footer label without ever exposing
/// a full email address (`v0.14.11` privacy/compactness rule: details belong
/// inside the account popover, while the resident row shows only the owner name).
pub(crate) fn format_footer_account_label(raw: &str) -> String {
  let t = raw.trim();
  if matches!(t, "本地工作区" | "未登录") {
    return crate::i18n::stored_label(t);
  }
  if t.is_empty() || t.eq_ignore_ascii_case("local") {
    return if crate::web_runtime::is_web() {
      t!("未登录").to_string()
    } else {
      t!("本地工作区").to_string()
    };
  }
  if let Some((local_part, domain)) = t.split_once('@')
    && !local_part.trim().is_empty()
    && domain.contains('.')
  {
    return local_part.trim().to_string();
  }
  t.to_string()
}

/// Ambient desktop update state rendered in the bottom-left sidebar footer
/// when a newer release is available or an update check/download is in flight.
#[derive(Clone)]
pub struct SidebarUpdateState {
  pub available_update: Signal<Option<crate::updater::UpdateInfo>>,
  pub update_busy: Signal<bool>,
  pub update_status: Signal<String>,
  pub on_click_update: Rc<dyn Fn()>,
}

fn account_footer(
  account_name: Signal<String>,
  dark_mode: Signal<bool>,
  cb: Rc<SidebarCallbacks>,
) -> impl IntoElement {
  let cb_acct = cb.clone();
  let cb_set = cb;
  let avatar_ctx = use_context::<crate::user_avatar::AccountAvatarSignal>().unwrap_or_else(|| {
    crate::user_avatar::AccountAvatarSignal {
      url: signal(None),
      email: signal(String::new()),
    }
  });
  let update_ctx = use_context::<SidebarUpdateState>();
  view()
    .h(px(44.0))
    .px_2()
    .flex_row()
    .items_center()
    .justify_between()
    .gap_1()
    .border_t_1()
    .border_color(move || palette(dark_mode.get()).border_subtle)
    .child(
      button()
        .test_id("account-menu-btn")
        .accessibility_label(ui("打开账号菜单"))
        .flex_1()
        .min_w(px(0.0))
        .h(px(34.0))
        .px_1()
        .flex_row()
        .items_center()
        .gap_2()
        .rounded(px(6.0))
        .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
        .on_press(move || (cb_acct.on_toggle_account_menu)())
        .child(crate::user_avatar::user_avatar(
          dark_mode,
          avatar_ctx.url,
          account_name,
          avatar_ctx.email,
          28.0,
          12.0,
          None,
        ))
        .child(
          text(move || format_footer_account_label(&account_name.get()))
            .text_size(px(14.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || palette(dark_mode.get()).text_primary)
            .truncate(),
        )
        .child(dynamic(move || {
          let Some(ctl) = use_context::<crate::notifications_panel::NotificationsController>()
          else {
            return view().into_element();
          };
          let count = ctl.unread_count.get();
          if count <= 0 {
            return view().into_element();
          }
          let p = palette(dark_mode.get());
          let label = if count > 99 {
            "99+".to_string()
          } else {
            count.to_string()
          };
          view()
            .test_id("notifications-unread-badge")
            .px(px(5.0))
            .h(px(16.0))
            .min_w(px(16.0))
            .flex_shrink_0()
            .rounded(px(999.0))
            .bg(p.danger)
            .items_center()
            .justify_center()
            .child(
              text(label)
                .text_size(px(10.0))
                .font_weight(FontWeight::BOLD)
                .text_color(p.on_primary),
            )
            .into_element()
        })),
    )
    .child(
      view()
        .flex_row()
        .items_center()
        .gap_1()
        .flex_shrink_0()
        .child(when(
          {
            let update_vis = update_ctx.clone();
            move || {
              update_vis
                .as_ref()
                .is_some_and(|u| u.available_update.get().is_some() || u.update_busy.get())
            }
          },
          {
            let update_btn = update_ctx.clone();
            move || {
              let Some(u) = update_btn.as_ref() else {
                return view().into_element();
              };
              let u_tip = u.clone();
              let u_icon = u.clone();
              let on_click = u.on_click_update.clone();
              crate::tooltip::with_dynamic_tooltip(
                button()
                  .test_id("sidebar-update-btn")
                  .accessibility_label(ui("发现新版本，点击更新"))
                  .w(px(28.0))
                  .h(px(28.0))
                  .flex_shrink_0()
                  .items_center()
                  .justify_center()
                  .rounded_full()
                  .bg(move || palette(dark_mode.get()).accent_soft)
                  .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                  .on_press(move || {
                    crate::tooltip::hide_tooltip();
                    (on_click)();
                  })
                  .child(dynamic(move || {
                    let hex = palette(dark_mode.get()).accent_hex;
                    if u_icon.update_busy.get() {
                      mica_icons::refresh_icon(hex)
                    } else {
                      mica_icons::circle_arrow_up(hex)
                    }
                  })),
                move || {
                  if u_tip.update_busy.get_untracked() {
                    let status = u_tip.update_status.get_untracked();
                    if status.trim().is_empty() {
                      t!("正在检查更新…").to_string()
                    } else {
                      status
                    }
                  } else if let Some(info) = u_tip.available_update.get_untracked() {
                    tf!(
                      "发现新版本 v{}，点击更新",
                      "Version {} is available. Click to update",
                      info.version
                    )
                  } else {
                    t!("检查更新").to_string()
                  }
                },
              )
              .into_element()
            }
          },
        ))
        .child(crate::tooltip::with_tooltip(
          button()
            .test_id("open-settings-btn")
            .accessibility_label(ui("打开设置"))
            .w(px(28.0))
            .h(px(28.0))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
            .on_press(move || {
              crate::tooltip::hide_tooltip();
              (cb_set.on_open_settings)();
            })
            .child(dynamic(move || {
              mica_icons::settings_gear(palette(dark_mode.get()).text_muted_hex)
            })),
          "设置",
        )),
    )
}

// ── Resize Handle ─────────────────────────────────────────────────────────────

fn sidebar_resize_handle(sidebar_width: Signal<f32>, dark_mode: Signal<bool>) -> impl IntoElement {
  let drag_start_w = signal(SIDEBAR_DEFAULT_WIDTH);
  let handle_state = signal(ResizeHandleState::Idle);
  resize_handle()
    .axis(Axis::Horizontal)
    .edge(HandleEdge::Trailing)
    .accessibility_label(ui("拖拽调整侧边栏宽度"))
    .on_drag_start(move || drag_start_w.set(sidebar_width.get_untracked()))
    .on_drag_move(move |offset: &Points| {
      sidebar_width
        .set((drag_start_w.get_untracked() + offset.0).clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH));
    })
    .on_drag_end(move |offset: &Points| {
      sidebar_width
        .set((drag_start_w.get_untracked() + offset.0).clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH));
    })
    .on_state_change(move |st: &ResizeHandleState| handle_state.set(*st))
    .child(
      view()
        .test_id("sidebar-resize-handle")
        .w(px(2.0))
        .h_full()
        .bg(move || {
          let p = palette(dark_mode.get());
          match handle_state.get() {
            ResizeHandleState::Pressed | ResizeHandleState::Dragging => p.accent,
            ResizeHandleState::Hovered => p.border_strong,
            ResizeHandleState::Idle => Rgba {
              r: 0.0,
              g: 0.0,
              b: 0.0,
              a: 0.0,
            },
          }
        }),
    )
}

mod context_menu;
mod drag;
mod tree_row;
mod workspace_switcher;
use self::{context_menu::*, drag::*, tree_row::*};
pub use workspace_switcher::{rename_dialog_modal, workspace_switcher_popover};

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn footer_account_label_never_exposes_full_email() {
    assert_eq!(
      format_footer_account_label("willzhmic@outlook.com"),
      "willzhmic"
    );
    assert_eq!(format_footer_account_label("Will Zhang"), "Will Zhang");
    assert_eq!(format_footer_account_label("本地工作区"), "本地工作区");
    assert_eq!(format_footer_account_label(""), "本地工作区");
  }

  #[test]
  fn tree_row_bg_preserves_blue_selection_tint_on_hover() {
    for dark in [false, true] {
      let p = palette(dark);
      let sel_idle = tree_row_bg(&p, true, false, false, false);
      assert_eq!(sel_idle, p.selection_bg);

      let sel_hover = tree_row_bg(&p, true, false, false, true);
      assert_eq!(
        (sel_hover.r, sel_hover.g, sel_hover.b),
        (p.selection_bg.r, p.selection_bg.g, p.selection_bg.b)
      );
      assert!(
        sel_hover.a > p.selection_bg.a,
        "hovered multi-selected row should keep stronger blue tint"
      );
      assert_ne!(sel_hover, p.surface_hover);

      assert_eq!(tree_row_bg(&p, false, false, false, true), p.surface_hover);
      assert_eq!(tree_row_bg(&p, false, true, false, false), p.surface_hover);
      assert_eq!(tree_row_bg(&p, false, false, true, false), p.surface_hover);
      assert_eq!(
        tree_row_bg(&p, false, false, false, false),
        p.surface_raised
      );
    }
  }
}
