//! Shared overview & sidebar controls:
//! - Multi-dimension sort menu popover (`排序`: 手动排序 / 标题 / 创建时间 / 最近修改时间 / 最近访问时间 / 类型)
//! - Overview card & row floating action menu (`⋯` top-right button & right-click menu)
//! - Multi-column directory list view (`标题` | `修改时间` | `创建时间` | `最近访问` | `⋯`)
//! - Friendly local-time formatting (`今天 HH:MM`, `昨天 HH:MM`, `M月D日 HH:MM`, `YYYY/MM/DD`)

use std::rc::Rc;

use chrono::{DateTime, Datelike, Local, Timelike, Utc};
use mica_client::{TreeSortMode, TreeSortOrder};
use nsh_base::button;
use nsh_core::{
  AccessibilityRole, ContextMenuEvent, PressEvent,
  color::Rgba,
  element::{KeyOptions, on_key_with},
  geometry::px,
  keymap::When,
  prelude::*,
};
use uuid::Uuid;

use crate::{
  mica_icons,
  mica_theme::{MicaPalette, palette},
  sidebar::SidebarCallbacks,
  workspace_views::OverviewItem,
};

const TRANSPARENT: Rgba = Rgba {
  r: 0.0,
  g: 0.0,
  b: 0.0,
  a: 0.0,
};

// ============================================================================
// 1. Friendly Overview Datetime Formatting
// ============================================================================

/// Formats a UTC timestamp into Quiet.md-style Chinese local date strings:
/// - `UNIX_EPOCH` (legacy unknown date) -> `"—"`
/// - Same local calendar day -> `"今天 HH:MM"`
/// - Yesterday -> `"昨天 HH:MM"`
/// - Same local year -> `"M月D日 HH:MM"`
/// - Earlier year -> `"YYYY/MM/DD"`
pub fn format_overview_datetime(dt: DateTime<Utc>, now_utc: DateTime<Utc>) -> String {
  if dt == DateTime::UNIX_EPOCH {
    return "—".to_string();
  }
  let local_dt = dt.with_timezone(&Local);
  let local_now = now_utc.with_timezone(&Local);
  let today = local_now.date_naive();
  let date = local_dt.date_naive();
  let days_diff = today.signed_duration_since(date).num_days();

  if days_diff == 0 {
    format!("今天 {:02}:{:02}", local_dt.hour(), local_dt.minute())
  } else if days_diff == 1 {
    format!("昨天 {:02}:{:02}", local_dt.hour(), local_dt.minute())
  } else if local_dt.year() == local_now.year() {
    format!(
      "{}月{}日 {:02}:{:02}",
      local_dt.month(),
      local_dt.day(),
      local_dt.hour(),
      local_dt.minute()
    )
  } else {
    format!(
      "{:04}/{:02}/{:02}",
      local_dt.year(),
      local_dt.month(),
      local_dt.day()
    )
  }
}

/// Formats an optional epoch-millisecond visit timestamp.
pub fn format_overview_timestamp_ms(ts_ms: Option<i64>, now_utc: DateTime<Utc>) -> String {
  let Some(ms) = ts_ms.filter(|&v| v > 0) else {
    return "—".to_string();
  };
  let Some(dt) = DateTime::from_timestamp_millis(ms) else {
    return "—".to_string();
  };
  format_overview_datetime(dt, now_utc)
}

// ============================================================================
// 2. Multi-Dimension Sort Trigger Button & Popover
// ============================================================================

/// Compact toolbar trigger button for opening the sort menu popover.
pub fn sort_trigger_button(
  tid: &'static str,
  sort_order: Signal<TreeSortOrder>,
  menu_open: Signal<bool>,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  crate::tooltip::with_tooltip(
    button()
      .test_id(tid)
      .accessibility_label("排序方式")
      .w(px(26.0))
      .h(px(26.0))
      .items_center()
      .justify_center()
      .rounded(px(6.0))
      .bg(move || {
        let p = palette(dark_mode.get());
        if menu_open.get() || !sort_order.get().is_manual() {
          p.surface_hover
        } else {
          TRANSPARENT
        }
      })
      .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
      .on_press(move || {
        crate::tooltip::hide_tooltip();
        menu_open.set(!menu_open.get_untracked());
      })
      .child(dynamic(move || {
        let p = palette(dark_mode.get());
        let hex = if !sort_order.get().is_manual() {
          p.accent_hex
        } else {
          p.text_faint_hex
        };
        mica_icons::sort_arrows(hex)
      })),
    "排序方式",
  )
}

/// Floating Quiet.md-style sort menu popover (`排序`: 手动排序 / 标题 / 创建时间 /
/// 最近修改时间 / 最近访问时间 / 类型).
///
/// Positioned inside its nearest `.relative()` ancestor at `(left_px, top_px)` or
/// right-aligned at `(right_px, top_px)`.
#[allow(clippy::too_many_arguments)]
pub fn sort_menu_popover(
  open: Signal<bool>,
  sort_order: Signal<TreeSortOrder>,
  dark_mode: Signal<bool>,
  anchor_left: Option<f32>,
  anchor_right: Option<f32>,
  anchor_top: f32,
  on_select: Rc<dyn Fn(TreeSortOrder)>,
) -> impl IntoElement {
  effect(move || {
    if !open.get() {
      return;
    }
    on_key_with(
      "escape",
      KeyOptions {
        when: When::Always,
        repeat: false,
        pass_through: false,
        ..KeyOptions::default()
      },
      move |_| open.set(false),
    );
  });

  when(move || open.get(), {
    let on_sel = on_select;
    move || {
      let on_sel_inner = on_sel.clone();
      let p = palette(dark_mode.get());
      let cur = sort_order.get();

      let mut card = view()
        .test_id("sort-menu-popover")
        .absolute()
        .top(px(anchor_top))
        .w(px(208.0))
        .p(px(6.0))
        .gap(px(2.0))
        .rounded(px(12.0))
        .border_curve(BorderCurve::Continuous)
        .border_1()
        .border_color(p.border_normal)
        .bg(p.surface_overlay)
        .shadow_lg()
        .child(
          view().px(px(10.0)).pt(px(4.0)).pb(px(5.0)).child(
            text("排序")
              .text_size(px(12.0))
              .font_weight(FontWeight::MEDIUM)
              .text_color(p.text_faint),
          ),
        );
      if let Some(l) = anchor_left {
        card = card.left(px(l));
      }
      if let Some(r) = anchor_right {
        card = card.right(px(r));
      }

      for mode in TreeSortMode::ALL {
        let mode = *mode;
        let selected = cur.mode == mode;
        let sel_cb = on_sel_inner.clone();
        let next_order = cur.select_mode(mode);
        let tid = format!("sort-opt-{}", mode.key());
        let dir_badge = if selected && !mode.eq(&TreeSortMode::Manual) {
          if cur.ascending { "↑" } else { "↓" }
        } else {
          ""
        };

        card = card.child(
          button()
            .test_id(&tid)
            .accessibility_label(mode.label_zh())
            .w_full()
            .h(px(32.0))
            .px(px(10.0))
            .flex_row()
            .items_center()
            .justify_between()
            .rounded(px(7.0))
            .bg(if selected {
              p.surface_sunken
            } else {
              TRANSPARENT
            })
            .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
            .on_press(move || {
              sel_cb(next_order);
              open.set(false);
            })
            .child(
              text(mode.label_zh())
                .text_size(px(13.0))
                .font_weight(if selected {
                  FontWeight::MEDIUM
                } else {
                  FontWeight::NORMAL
                })
                .text_color(p.text_primary),
            )
            .child(
              view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(when(
                  move || !dir_badge.is_empty(),
                  move || text(dir_badge).text_size(px(11.5)).text_color(p.text_faint),
                ))
                .child(when(
                  move || selected,
                  move || mica_icons::check_sm(p.text_primary_hex),
                )),
            ),
        );
      }

      view()
        .absolute()
        .inset_0()
        .child(
          view()
            .test_id("sort-menu-backdrop")
            .absolute()
            .inset_0()
            .on_press_down(move |_: &PressEvent| open.set(false)),
        )
        .child(card)
    }
  })
}

// ============================================================================
// 3. Overview Card & List-Row Floating Context Menu (`⋯`)
// ============================================================================

/// Active target and anchor coordinates for the overview item action popover.
#[derive(Clone, Debug, PartialEq)]
pub struct OverviewItemMenuState {
  pub view_id: Uuid,
  pub object_id: Uuid,
  pub name: String,
  pub icon: Option<String>,
  pub is_folder: bool,
  pub x: f32,
  pub y: f32,
}

/// Floating action popover for any overview card or list row (opened from the
/// card top-right `⋯` button, row trailing `⋯` button, or right-click).
pub fn overview_item_menu_overlay(
  menu_state: Signal<Option<OverviewItemMenuState>>,
  pane_width: Signal<f32>,
  pane_height: Signal<f32>,
  dark_mode: Signal<bool>,
  cb: Rc<SidebarCallbacks>,
) -> impl IntoElement {
  effect(move || {
    if menu_state.get().is_none() {
      return;
    }
    on_key_with(
      "escape",
      KeyOptions {
        when: When::Always,
        repeat: false,
        pass_through: false,
        ..KeyOptions::default()
      },
      move |_| menu_state.set(None),
    );
  });

  when(move || menu_state.get().is_some(), {
    let cb_outer = cb;
    move || {
      let Some(st) = menu_state.get() else {
        return view().into_element();
      };
      let p = palette(dark_mode.get());
      let menu_w = 212.0_f32;
      let est_h = if st.is_folder { 356.0_f32 } else { 326.0_f32 };
      let max_x = (pane_width.get_untracked() - menu_w - 12.0).max(12.0);
      let max_y = (pane_height.get_untracked() - est_h - 12.0).max(12.0);
      let left = st.x.clamp(12.0, max_x);
      let top = st.y.clamp(12.0, max_y);

      let mut panel = view()
        .test_id("overview-item-menu")
        .absolute()
        .left(px(left))
        .top(px(top))
        .w(px(menu_w))
        .p(px(5.0))
        .gap(px(2.0))
        .rounded(px(12.0))
        .border_curve(BorderCurve::Continuous)
        .border_1()
        .border_color(p.border_normal)
        .bg(p.surface_overlay)
        .shadow_lg();

      let vid = st.view_id;
      let oid = st.object_id;
      let name = st.name.clone();
      let icon = st.icon.clone();

      if st.is_folder {
        panel = panel
          .child(ov_menu_item(
            "ov-ctx-new-page",
            "新建子页面",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              move || {
                menu_state.set(None);
                (cb.on_new_child_page)(vid);
              }
            },
          ))
          .child(ov_menu_item(
            "ov-ctx-new-from-template",
            "从模板新建子页面…",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              move || {
                menu_state.set(None);
                (cb.on_open_templates)(Some(vid));
              }
            },
          ))
          .child(ov_menu_item(
            "ov-ctx-new-folder",
            "新建子文件夹",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              move || {
                menu_state.set(None);
                (cb.on_new_child_folder)(vid);
              }
            },
          ))
          .child(ov_menu_item(
            "ov-ctx-copy-path",
            "复制路径",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              move || {
                menu_state.set(None);
                (cb.on_copy_path)(Some(vid));
              }
            },
          ))
          .child(ov_menu_item(
            "ov-ctx-duplicate",
            "创建副本",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              move || {
                menu_state.set(None);
                (cb.on_duplicate_view)(vid);
              }
            },
          ))
          .child(ov_menu_divider(p))
          .child(ov_menu_item(
            "ov-ctx-rename",
            "重命名",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              let name_c = name.clone();
              move || {
                menu_state.set(None);
                if let Some(open_rename) = &cb.on_open_rename_modal {
                  open_rename(vid, name_c.clone());
                }
              }
            },
          ))
          .child(ov_menu_item(
            "ov-ctx-set-icon",
            "设置图标",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              let icon_c = icon.clone();
              move || {
                menu_state.set(None);
                if let Some(open_emoji) = &cb.on_open_emoji_modal {
                  open_emoji(vid, icon_c.clone());
                }
              }
            },
          ))
          .child(ov_menu_divider(p))
          .child(ov_menu_item(
            "ov-ctx-export-backup",
            "导出备份 (.zip)",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              move || {
                menu_state.set(None);
                (cb.on_export_folder_backup)(vid);
              }
            },
          ))
          .child(ov_menu_item(
            "ov-ctx-export-md",
            "导出 Markdown (.zip)",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              move || {
                menu_state.set(None);
                (cb.on_export_folder_markdown)(vid);
              }
            },
          ))
          .child(ov_menu_item(
            "ov-ctx-transfer-move",
            "移动到其他工作区",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              move || {
                menu_state.set(None);
                (cb.on_transfer_move)(vec![vid]);
              }
            },
          ))
          .child(ov_menu_item(
            "ov-ctx-transfer-copy",
            "复制到其他工作区",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              move || {
                menu_state.set(None);
                (cb.on_transfer_copy)(vec![vid]);
              }
            },
          ))
          .child(ov_menu_divider(p))
          .child(ov_menu_item(
            "ov-ctx-delete",
            "删除",
            true,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              move || {
                menu_state.set(None);
                (cb.on_trash_view)(vid);
              }
            },
          ));
      } else {
        panel = panel
          .child(ov_menu_item(
            "ov-ctx-open-new-tab",
            "在新标签页中打开",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              let name_c = name.clone();
              move || {
                menu_state.set(None);
                (cb.on_open_in_new_tab)(oid, name_c.clone());
              }
            },
          ))
          .child(ov_menu_item(
            "ov-ctx-open-split-pane",
            "在右侧打开",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              let name_c = name.clone();
              move || {
                menu_state.set(None);
                (cb.on_open_in_split_pane)(oid, name_c.clone());
              }
            },
          ))
          .child(ov_menu_item(
            "ov-ctx-open-new-window",
            "在新窗口中打开",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              let name_c = name.clone();
              move || {
                menu_state.set(None);
                (cb.on_open_in_new_window)(oid, name_c.clone());
              }
            },
          ))
          .child(ov_menu_item(
            "ov-ctx-save-template",
            "存为模板",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              let name_c = name.clone();
              move || {
                menu_state.set(None);
                (cb.on_save_as_template)(oid, name_c.clone());
              }
            },
          ))
          .child(ov_menu_item(
            "ov-ctx-copy-path",
            "复制路径",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              move || {
                menu_state.set(None);
                (cb.on_copy_path)(Some(vid));
              }
            },
          ))
          .child(ov_menu_item(
            "ov-ctx-duplicate",
            "创建副本",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              move || {
                menu_state.set(None);
                (cb.on_duplicate_view)(vid);
              }
            },
          ))
          .child(ov_menu_divider(p))
          .child(ov_menu_item(
            "ov-ctx-rename",
            "重命名",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              let name_c = name.clone();
              move || {
                menu_state.set(None);
                if let Some(open_rename) = &cb.on_open_rename_modal {
                  open_rename(vid, name_c.clone());
                }
              }
            },
          ))
          .child(ov_menu_item(
            "ov-ctx-set-icon",
            "设置图标",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              let icon_c = icon.clone();
              move || {
                menu_state.set(None);
                if let Some(open_emoji) = &cb.on_open_emoji_modal {
                  open_emoji(vid, icon_c.clone());
                }
              }
            },
          ))
          .child(ov_menu_divider(p))
          .child(ov_menu_item(
            "ov-ctx-export-md",
            "导出 Markdown",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              move || {
                menu_state.set(None);
                (cb.on_export_page_markdown)(vid);
              }
            },
          ))
          .child(ov_menu_item(
            "ov-ctx-export-html",
            "导出 HTML",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              move || {
                menu_state.set(None);
                (cb.on_export_page_html)(vid);
              }
            },
          ))
          .child(ov_menu_item(
            "ov-ctx-transfer-move",
            "移动到其他工作区",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              move || {
                menu_state.set(None);
                (cb.on_transfer_move)(vec![vid]);
              }
            },
          ))
          .child(ov_menu_item(
            "ov-ctx-transfer-copy",
            "复制到其他工作区",
            false,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              move || {
                menu_state.set(None);
                (cb.on_transfer_copy)(vec![vid]);
              }
            },
          ))
          .child(ov_menu_divider(p))
          .child(ov_menu_item(
            "ov-ctx-delete",
            "删除",
            true,
            dark_mode,
            p,
            {
              let cb = cb_outer.clone();
              move || {
                menu_state.set(None);
                (cb.on_trash_view)(vid);
              }
            },
          ));
      }

      view()
        .absolute()
        .inset_0()
        .child(
          view()
            .test_id("overview-item-menu-backdrop")
            .absolute()
            .inset_0()
            .on_press_down(move |_: &PressEvent| menu_state.set(None)),
        )
        .child(panel)
        .into_element()
    }
  })
}

fn ov_menu_divider(p: MicaPalette) -> impl IntoElement {
  view().w_full().h(px(1.0)).my(px(3.0)).bg(p.border_subtle)
}

fn ov_menu_item(
  tid: &'static str,
  label: &'static str,
  danger: bool,
  dark_mode: Signal<bool>,
  p: MicaPalette,
  on_press: impl Fn() + 'static,
) -> impl IntoElement {
  button()
    .test_id(tid)
    .accessibility_label(label)
    .w_full()
    .h(px(30.0))
    .px(px(10.0))
    .flex_row()
    .items_center()
    .rounded(px(7.0))
    .hover(move |s| {
      let pal = palette(dark_mode.get_untracked());
      s.bg(if danger {
        pal.danger_wash
      } else {
        pal.surface_hover
      })
    })
    .on_press(on_press)
    .child(text(label).text_size(px(13.0)).text_color(if danger {
      p.danger
    } else {
      p.text_primary
    }))
}

// ============================================================================
// 4. Multi-Column Overview List View (`标题 | 修改时间 | 创建时间 | 最近访问 | ⋯`)
// ============================================================================

/// Multi-column table-style overview list matching Quiet.md's directory list:
/// clickable sort column headers, responsive column collapsing on narrow panes,
/// subtle row hairlines, trailing `⋯` action buttons, and right-click context menu.
#[allow(clippy::too_many_arguments)]
pub fn overview_multi_column_list(
  items: Vec<OverviewItem>,
  width: f32,
  sort_order: TreeSortOrder,
  dark_mode: Signal<bool>,
  p: MicaPalette,
  on_open_item: Rc<dyn Fn(Uuid, bool)>,
  on_change_sort: Rc<dyn Fn(TreeSortOrder)>,
  on_open_item_menu: Rc<dyn Fn(OverviewItem, f32, f32)>,
) -> impl IntoElement {
  let show_created = width >= 620.0;
  let show_visited = width >= 760.0;
  let col_w = if width >= 920.0 { 150.0 } else { 126.0 };

  let mut header = view()
    .test_id("overview-list-header")
    .w_full()
    .h(px(34.0))
    .px(px(10.0))
    .flex_row()
    .items_center()
    .gap(px(12.0))
    .border_b_1()
    .border_color(p.border_subtle)
    .child(list_col_header(
      "overview-col-title",
      "标题",
      None,
      TreeSortMode::Title,
      sort_order,
      dark_mode,
      p,
      on_change_sort.clone(),
    ))
    .child(list_col_header(
      "overview-col-updated",
      "修改时间",
      Some(col_w),
      TreeSortMode::Updated,
      sort_order,
      dark_mode,
      p,
      on_change_sort.clone(),
    ));

  if show_created {
    header = header.child(list_col_header(
      "overview-col-created",
      "创建时间",
      Some(col_w),
      TreeSortMode::Created,
      sort_order,
      dark_mode,
      p,
      on_change_sort.clone(),
    ));
  }
  if show_visited {
    header = header.child(list_col_header(
      "overview-col-visited",
      "最近访问",
      Some(col_w),
      TreeSortMode::Visited,
      sort_order,
      dark_mode,
      p,
      on_change_sort,
    ));
  }
  header = header.child(view().w(px(32.0)).flex_shrink_0());

  let mut table = view().test_id("overview-list-table").w_full().child(header);

  for (i, item) in items.into_iter().enumerate() {
    let open = on_open_item.clone();
    let open_menu_btn = on_open_item_menu.clone();
    let open_menu_ctx = on_open_item_menu.clone();
    let item_for_btn = item.clone();
    let item_for_ctx = item.clone();

    let target_id = if item.is_folder {
      item.view_id
    } else {
      item.object_id
    };
    let is_folder = item.is_folder;
    let display_name = if item.name.trim().is_empty() {
      if is_folder {
        "未命名文件夹".to_string()
      } else {
        "新页面".to_string()
      }
    } else {
      item.name.clone()
    };

    let mut main_area = view()
      .flex_1()
      .min_w(px(0.0))
      .min_h(px(32.0))
      .flex_row()
      .items_center()
      .gap(px(12.0))
      .cursor_pointer()
      .on_press(move |_: &PressEvent| open(target_id, is_folder))
      .child(
        view()
          .flex_1()
          .min_w(px(0.0))
          .flex_row()
          .items_center()
          .gap(px(10.0))
          .child(list_item_glyph(&item, p))
          .child(
            text(display_name)
              .flex_1()
              .text_size(px(13.5))
              .font_weight(if is_folder {
                FontWeight::MEDIUM
              } else {
                FontWeight::NORMAL
              })
              .text_color(p.text_primary)
              .truncate(),
          )
          .child(when(
            move || is_folder,
            move || {
              text(format!("{} 项", item.child_count))
                .flex_shrink_0()
                .text_size(px(11.5))
                .text_color(p.text_ghost)
            },
          )),
      )
      .child(
        view().w(px(col_w)).flex_shrink_0().child(
          text(item.modified_col_label.clone())
            .text_size(px(12.5))
            .text_color(p.text_faint)
            .truncate(),
        ),
      );

    if show_created {
      main_area = main_area.child(
        view().w(px(col_w)).flex_shrink_0().child(
          text(item.created_label.clone())
            .text_size(px(12.5))
            .text_color(p.text_faint)
            .truncate(),
        ),
      );
    }
    if show_visited {
      main_area = main_area.child(
        view().w(px(col_w)).flex_shrink_0().child(
          text(item.visited_label.clone())
            .text_size(px(12.5))
            .text_color(p.text_faint)
            .truncate(),
        ),
      );
    }

    let row = view()
      .test_id(&format!("overview-row-{i}"))
      .w_full()
      .min_h(px(44.0))
      .px(px(10.0))
      .py(px(6.0))
      .flex_row()
      .items_center()
      .gap(px(12.0))
      .border_b_1()
      .border_color(p.border_subtle)
      .rounded(px(6.0))
      .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_sunken))
      .on_context_menu(move |e: &ContextMenuEvent| {
        open_menu_ctx(
          item_for_ctx.clone(),
          e.page_position.x.0,
          e.page_position.y.0,
        );
      })
      .child(main_area)
      .child(
        view()
          .test_id(&format!("overview-row-menu-{i}"))
          .role(AccessibilityRole::Button)
          .label("更多操作")
          .w(px(30.0))
          .h(px(28.0))
          .flex_shrink_0()
          .items_center()
          .justify_center()
          .rounded(px(6.0))
          .cursor_pointer()
          .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
          .on_press(move |e: &PressEvent| {
            open_menu_btn(
              item_for_btn.clone(),
              e.page_position.x.0 - 170.0,
              e.page_position.y.0 + 14.0,
            );
          })
          .child(mica_icons::more_dots(p.text_faint_hex)),
      );

    table = table.child(row);
  }

  table
}

#[allow(clippy::too_many_arguments)]
fn list_col_header(
  tid: &'static str,
  label: &'static str,
  fixed_w: Option<f32>,
  mode: TreeSortMode,
  cur: TreeSortOrder,
  dark_mode: Signal<bool>,
  p: MicaPalette,
  on_change_sort: Rc<dyn Fn(TreeSortOrder)>,
) -> impl IntoElement {
  let active = cur.mode == mode;
  let next = cur.select_mode(mode);
  let suffix = if active {
    if cur.ascending { " ↑" } else { " ↓" }
  } else {
    ""
  };
  let mut btn = button()
    .test_id(tid)
    .accessibility_label(format!("按{label}排序"))
    .h(px(26.0))
    .px(px(4.0))
    .flex_row()
    .items_center()
    .rounded(px(5.0))
    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
    .on_press(move || on_change_sort(next))
    .child(
      text(format!("{label}{suffix}"))
        .text_size(px(12.0))
        .font_weight(if active {
          FontWeight::MEDIUM
        } else {
          FontWeight::NORMAL
        })
        .text_color(if active { p.text_primary } else { p.text_faint })
        .truncate(),
    );
  if let Some(w) = fixed_w {
    btn = btn.w(px(w)).flex_shrink_0();
  } else {
    btn = btn.flex_1().min_w(px(0.0));
  }
  btn
}

fn list_item_glyph(item: &OverviewItem, p: MicaPalette) -> impl IntoElement {
  if let Some(emoji) = item.icon.as_deref()
    && !emoji.is_empty()
  {
    return text(emoji.to_string()).text_size(px(16.0)).into_element();
  }
  if item.is_folder {
    mica_icons::folder(p.text_faint_hex).into_element()
  } else {
    mica_icons::file_doc(p.text_faint_hex).into_element()
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use chrono::{Duration, TimeZone};

  #[test]
  fn format_overview_datetime_handles_epoch_today_yesterday_same_year_and_older() {
    let now_local = Local.with_ymd_and_hms(2026, 11, 15, 14, 30, 0).unwrap();
    let now_utc = now_local.with_timezone(&Utc);

    assert_eq!(format_overview_datetime(DateTime::UNIX_EPOCH, now_utc), "—");
    assert_eq!(format_overview_timestamp_ms(None, now_utc), "—");

    let today_utc = Local
      .with_ymd_and_hms(2026, 11, 15, 9, 5, 0)
      .unwrap()
      .with_timezone(&Utc);
    assert_eq!(format_overview_datetime(today_utc, now_utc), "今天 09:05");

    let yesterday_utc = (now_local - Duration::days(1))
      .date_naive()
      .and_hms_opt(17, 18, 0)
      .unwrap();
    let yesterday_local = Local.from_local_datetime(&yesterday_utc).unwrap();
    assert_eq!(
      format_overview_datetime(yesterday_local.with_timezone(&Utc), now_utc),
      "昨天 17:18"
    );

    let earlier_year_utc = Local
      .with_ymd_and_hms(2026, 8, 14, 9, 16, 0)
      .unwrap()
      .with_timezone(&Utc);
    assert_eq!(
      format_overview_datetime(earlier_year_utc, now_utc),
      "8月14日 09:16"
    );

    let last_year_utc = Local
      .with_ymd_and_hms(2025, 12, 31, 23, 59, 0)
      .unwrap()
      .with_timezone(&Utc);
    assert_eq!(
      format_overview_datetime(last_year_utc, now_utc),
      "2025/12/31"
    );
  }
}
