//! Application shell chrome widgets:
//! - Unified 34px frameless top bar (`TitleBarStyle::Hidden` + `window_drag`) & DocTabStrip
//! - Document loading skeleton overlay
//! - New-Tab `+` 2-item popup menu
//! - Embedded document board fullscreen modal with 3-way semantic merge

use std::{
  cell::{Cell, RefCell},
  rc::Rc,
};

use mica_board::BoardSession;
use nsh_base::button;
use nsh_core::{
  ContextMenuEvent,
  element::{ResponderEvent, TouchClaim, desktop::title_bar, overlay},
  geometry::px,
  prelude::*,
};
use uuid::Uuid;

use crate::{
  MODE_DOC, OpenTab, atomic_blocks, board_view, editor_bridge::MicaDocumentBridge, mica_icons,
  mica_theme::palette, responsive_shell, split_view::SplitPaneState, tooltip,
};

#[derive(Clone)]
pub(crate) struct EmbeddedBoardEdit {
  pub(crate) block_pos: usize,
  pub(crate) base_json: String,
  pub(crate) session: Rc<RefCell<BoardSession>>,
}

impl PartialEq for EmbeddedBoardEdit {
  fn eq(&self, other: &Self) -> bool {
    self.block_pos == other.block_pos
      && self.base_json == other.base_json
      && Rc::ptr_eq(&self.session, &other.session)
  }
}

pub(crate) struct TopBarProps {
  pub(crate) dark_mode: Signal<bool>,
  pub(crate) is_narrow: Memo<bool>,
  pub(crate) sidebar_open: Signal<bool>,
  pub(crate) sidebar_width: Signal<f32>,
  pub(crate) right_panel_open: Signal<bool>,
  pub(crate) app_menu_open: Signal<bool>,
  pub(crate) workspace_menu_open: Signal<bool>,
  pub(crate) account_menu_open: Signal<bool>,
  pub(crate) new_tab_menu_open: Signal<bool>,
  pub(crate) active_title: Signal<String>,
  pub(crate) narrow_tab_count: Signal<usize>,
  pub(crate) narrow_tabs_open: Signal<bool>,
  pub(crate) open_tabs: Signal<Vec<OpenTab>>,
  pub(crate) active_tab_idx: Signal<usize>,
  pub(crate) active_mode: Signal<u8>,
  pub(crate) can_go_back: Memo<bool>,
  pub(crate) can_go_forward: Memo<bool>,
  pub(crate) on_nav_back: Rc<dyn Fn()>,
  pub(crate) on_nav_forward: Rc<dyn Fn()>,
  pub(crate) on_select_tab: Rc<dyn Fn(Uuid, String)>,
  pub(crate) on_close_tab: Rc<dyn Fn(usize)>,
  pub(crate) split_pane: SplitPaneState,
  pub(crate) on_open_in_split: Rc<dyn Fn(Uuid, String)>,
  pub(crate) on_open_in_new_window: Rc<dyn Fn(Uuid, String)>,
}

/// 1. Unified 34px frameless top bar (`TitleBarStyle::Hidden` + `window_drag`).
pub(crate) fn render_top_bar(props: TopBarProps) -> impl IntoElement {
  let TopBarProps {
    dark_mode,
    is_narrow,
    sidebar_open,
    sidebar_width,
    right_panel_open,
    app_menu_open,
    workspace_menu_open,
    account_menu_open,
    new_tab_menu_open,
    active_title,
    narrow_tab_count,
    narrow_tabs_open,
    open_tabs,
    active_tab_idx,
    active_mode,
    can_go_back,
    can_go_forward,
    on_nav_back,
    on_nav_forward,
    on_select_tab,
    on_close_tab,
    split_pane,
    on_open_in_split,
    on_open_in_new_window,
  } = props;

  let tab_ctx_menu: Signal<Option<(usize, Uuid, String, f32)>> = signal(None);
  let on_split_for_menu = on_open_in_split.clone();
  let on_win_for_menu = on_open_in_new_window;
  let on_close_for_menu = on_close_tab.clone();

  view()
    .h(px(34.0))
    .w_full()
    .flex_row()
    .items_end()
    .window_drag(true)
    .bg(move || palette(dark_mode.get()).surface_sunken)
    .child(
      view()
        .w(move || {
          let raw = if !is_narrow.get() && sidebar_open.get() {
            sidebar_width.get() + 7.0
          } else {
            0.0
          };
          px(raw.max(84.0))
        })
        .h_full()
        .pl(move || {
          let inset = title_bar().left.0;
          px(if inset > 0.0 { inset + 8.0 } else { 8.0 })
        })
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .flex_shrink_0()
        .window_drag(true)
        .child(
          // Clickable top-left M logo opening 1:1 Application Menu
          view().window_drag(false).child(tooltip::with_tooltip(
            button()
              .test_id("app-menu-btn")
              .accessibility_label("应用菜单")
              .w(px(30.0))
              .h(px(30.0))
              .items_center()
              .justify_center()
              .rounded(px(6.0))
              .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
              .on_press(move || {
                tooltip::hide_tooltip();
                workspace_menu_open.set(false);
                account_menu_open.set(false);
                new_tab_menu_open.set(false);
                app_menu_open.set(!app_menu_open.get_untracked());
              })
              .child(mica_icons::mica_logo()),
            "应用菜单",
          )),
        )
        .child(
          view()
            .window_drag(false)
            .child(tooltip::with_dynamic_tooltip(
              button()
                .test_id("toggle-sidebar-btn")
                .accessibility_label("折叠或展开左侧边栏")
                .w(px(30.0))
                .h(px(30.0))
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                .on_press(move || {
                  tooltip::hide_tooltip();
                  sidebar_open.set(!sidebar_open.get_untracked());
                })
                .child(dynamic(move || {
                  mica_icons::sidebar_toggle(palette(dark_mode.get()).text_muted_hex)
                })),
              move || {
                if sidebar_open.get_untracked() {
                  "折叠侧边栏"
                } else {
                  "展开侧边栏"
                }
              },
            )),
        ),
    )
    .child(
      // DocTabStrip: per-tab `<` `>` history + scrollable tabs (`max_w 200px`) + `+` menu
      view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .pl_1()
        .pr(move || {
          let inset = title_bar().right.0;
          px(if inset > 0.0 { inset + 8.0 } else { 8.0 })
        })
        .flex_row()
        .items_end()
        .gap_1()
        .window_drag(true)
        .child(
          view()
            .h_full()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .pr_1()
            .window_drag(false)
            .child(tooltip::with_tooltip(
              button()
                .test_id("nav-back-btn")
                .accessibility_label("后退")
                .w(px(26.0))
                .h(px(26.0))
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                .on_press(move || {
                  tooltip::hide_tooltip();
                  on_nav_back();
                })
                .child(dynamic(move || {
                  let p = palette(dark_mode.get());
                  mica_icons::chevron_left(if can_go_back.get() {
                    p.text_muted_hex
                  } else {
                    p.text_ghost_hex
                  })
                })),
              "后退",
            ))
            .child(tooltip::with_tooltip(
              button()
                .test_id("nav-forward-btn")
                .accessibility_label("前进")
                .w(px(26.0))
                .h(px(26.0))
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                .on_press(move || {
                  tooltip::hide_tooltip();
                  on_nav_forward();
                })
                .child(dynamic(move || {
                  let p = palette(dark_mode.get());
                  mica_icons::chevron_right(if can_go_forward.get() {
                    p.text_muted_hex
                  } else {
                    p.text_ghost_hex
                  })
                })),
              "前进",
            )),
        )
        .child(dynamic(move || {
          if is_narrow.get() {
            return view()
              .h_full()
              .flex_1()
              .min_w(px(0.0))
              .items_center()
              .justify_center()
              .window_drag(false)
              .child(responsive_shell::narrow_tab_switcher_button(
                active_title,
                narrow_tab_count,
                narrow_tabs_open,
                dark_mode,
              ))
              .into_element();
          }
          let tabs = open_tabs.get();
          let active_idx = active_tab_idx.get();
          let mode = active_mode.get();
          let p = palette(dark_mode.get());
          let mut strip = view()
            .flex_shrink(1.0)
            .min_w(px(0.0))
            .overflow_hidden()
            .flex_row()
            .items_end()
            .gap(px(2.0))
            .window_drag(false);
          for (idx, tab) in tabs.iter().enumerate() {
            let is_active = mode == MODE_DOC && idx == active_idx;
            let sel_cb = on_select_tab.clone();
            let close_cb = on_close_tab.clone();
            let split_cb_drop = on_open_in_split.clone();
            let doc_id = tab.doc_id;
            let title_for_sel = tab.title.clone();
            let title_for_ctx = tab.title.clone();
            let title_for_drag = tab.title.clone();
            let title_display = if tab.title.trim().is_empty() {
              "新页面".to_string()
            } else {
              tab.title.clone()
            };
            let title_for_tooltip = title_display.clone();
            let can_close = tabs.len() > 1;
            let drag_start = Rc::new(Cell::new((0.0_f32, 0.0_f32)));
            let drag_started = Rc::new(Cell::new(false));
            let ds_grant = drag_start.clone();
            let df_grant = drag_started.clone();
            let ds_move = drag_start;
            let df_move = drag_started.clone();
            let df_rel = drag_started.clone();
            let df_term = drag_started;

            let mut tab_el = view()
              .h(px(28.0))
              .min_w(px(56.0))
              .max_w(px(200.0))
              .flex_shrink(1.0)
              .overflow_hidden()
              .px_3()
              .flex_row()
              .items_center()
              .gap_2()
              .rounded_t(px(8.0))
              .bg(if is_active {
                p.surface_base
              } else {
                p.surface_sunken
              })
              .on_context_menu(move |e: &ContextMenuEvent| {
                tooltip::hide_tooltip();
                tab_ctx_menu.set(Some((
                  idx,
                  doc_id,
                  title_for_ctx.clone(),
                  e.page_position.x.0,
                )));
              })
              .claim_touches(TouchClaim::on_move().block_native(true))
              .keep_touches(true)
              .on_responder_grant(move |e: &ResponderEvent| {
                ds_grant.set((e.page.x.0, e.page.y.0));
                df_grant.set(false);
              })
              .on_responder_move(move |e: &ResponderEvent| {
                let (sx, sy) = ds_move.get();
                let dist = (e.page.x.0 - sx).hypot(e.page.y.0 - sy);
                if !df_move.get() && dist >= 12.0 {
                  df_move.set(true);
                  tooltip::hide_tooltip();
                  tab_ctx_menu.set(None);
                  split_pane.begin_tab_drag(doc_id, title_for_drag.clone());
                }
                if df_move.get() {
                  split_pane.update_tab_drag(e.page.x.0, e.page.y.0);
                }
              })
              .on_responder_release(move |_: &ResponderEvent| {
                if df_rel.replace(false)
                  && let Some((did, t)) = split_pane.finish_tab_drag()
                {
                  split_cb_drop(did, t);
                }
              })
              .on_responder_terminate(move |_: &ResponderEvent| {
                if df_term.replace(false) {
                  let _ = split_pane.finish_tab_drag();
                }
              });

            tab_el = tab_el.child(tooltip::with_shrinkable_tooltip(
              button()
                .test_id(&format!("doc-tab-{idx}"))
                .accessibility_label(format!("切换到标签 {}", title_display))
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .overflow_hidden()
                .flex_row()
                .items_center()
                .on_press(move || {
                  tooltip::hide_tooltip();
                  active_tab_idx.set(idx);
                  sel_cb(doc_id, title_for_sel.clone());
                })
                .child(
                  text(title_display)
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .text_size(px(12.0))
                    .font_weight(if is_active {
                      FontWeight::MEDIUM
                    } else {
                      FontWeight::NORMAL
                    })
                    .text_color(if is_active {
                      p.text_primary
                    } else {
                      p.text_muted
                    })
                    .truncate(),
                ),
              move || title_for_tooltip.clone(),
            ));
            if can_close && is_active {
              tab_el = tab_el.child(
                button()
                  .test_id(&format!("doc-tab-close-{idx}"))
                  .accessibility_label("关闭标签页")
                  .w(px(18.0))
                  .h(px(18.0))
                  .flex_shrink_0()
                  .items_center()
                  .justify_center()
                  .rounded(px(4.0))
                  .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                  .on_press(move || close_cb(idx))
                  .child(mica_icons::close_sm(p.text_faint_hex)),
              );
            }
            strip = strip.child(tab_el);
          }
          strip
            .child(crate::extension_views::tab_strip(dark_mode))
            .into_element()
        }))
        .child(
          view()
            .h_full()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .pl_1()
            .window_drag(false)
            .child(tooltip::with_tooltip(
              button()
                .test_id("tab-new-page-btn")
                .accessibility_label("新建标签页")
                .w(px(28.0))
                .h(px(26.0))
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                .on_press(move || {
                  tooltip::hide_tooltip();
                  app_menu_open.set(false);
                  workspace_menu_open.set(false);
                  account_menu_open.set(false);
                  new_tab_menu_open.set(!new_tab_menu_open.get_untracked());
                })
                .child(dynamic(move || {
                  mica_icons::plus(palette(dark_mode.get()).text_muted_hex)
                })),
              "新建标签页",
            )),
        )
        .child(when(
          move || tab_ctx_menu.get().is_some(),
          move || {
            let split_a = on_split_for_menu.clone();
            let split_b = on_split_for_menu.clone();
            let win_a = on_win_for_menu.clone();
            let close_a = on_close_for_menu.clone();
            let close_b = on_close_for_menu.clone();
            overlay().child(dynamic(move || {
              let Some((idx, did, title, page_x)) = tab_ctx_menu.get() else {
                return view().into_element();
              };
              let p = palette(dark_mode.get());
              let can_close = open_tabs.get_untracked().len() > 1;
              let left_x = page_x.max(12.0);
              let s1 = split_a.clone();
              let s2 = split_b.clone();
              let w1 = win_a.clone();
              let c1 = close_a.clone();
              let c2 = close_b.clone();
              let t1 = title.clone();
              let t2 = title.clone();
              let t3 = title;

              let mut panel = view()
                .test_id("doc-tab-ctx-menu")
                .absolute()
                .top(px(36.0))
                .left(px(left_x))
                .w(px(184.0))
                .p(px(6.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(p.border_normal)
                .bg(p.surface_overlay)
                .flex_col()
                .gap(px(2.0))
                .z_index(80)
                .child(
                  button()
                    .test_id("doc-tab-ctx-split")
                    .w_full()
                    .h(px(30.0))
                    .px_2()
                    .rounded(px(6.0))
                    .items_center()
                    .justify_start()
                    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                    .on_press(move || {
                      tab_ctx_menu.set(None);
                      s1(did, t1.clone());
                    })
                    .child(
                      text("◫ 在右侧分屏打开")
                        .text_size(px(12.5))
                        .text_color(p.text_primary),
                    ),
                )
                .child(
                  button()
                    .test_id("doc-tab-ctx-new-window")
                    .w_full()
                    .h(px(30.0))
                    .px_2()
                    .rounded(px(6.0))
                    .items_center()
                    .justify_start()
                    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                    .on_press(move || {
                      tab_ctx_menu.set(None);
                      w1(did, t3.clone());
                    })
                    .child(
                      text("↗ 在新窗口中打开")
                        .text_size(px(12.5))
                        .text_color(p.text_primary),
                    ),
                );
              if can_close {
                panel = panel
                  .child(
                    button()
                      .test_id("doc-tab-ctx-move-split")
                      .w_full()
                      .h(px(30.0))
                      .px_2()
                      .rounded(px(6.0))
                      .items_center()
                      .justify_start()
                      .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                      .on_press(move || {
                        tab_ctx_menu.set(None);
                        s2(did, t2.clone());
                        c1(idx);
                      })
                      .child(
                        text("⇄ 移至右侧分屏")
                          .text_size(px(12.5))
                          .text_color(p.text_primary),
                      ),
                  )
                  .child(
                    button()
                      .test_id("doc-tab-ctx-close")
                      .w_full()
                      .h(px(30.0))
                      .px_2()
                      .rounded(px(6.0))
                      .items_center()
                      .justify_start()
                      .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                      .on_press(move || {
                        tab_ctx_menu.set(None);
                        c2(idx);
                      })
                      .child(text("关闭标签页").text_size(px(12.5)).text_color(p.danger)),
                  );
              }
              view()
                .absolute()
                .inset_0()
                .z_index(79)
                .child(
                  button()
                    .absolute()
                    .inset_0()
                    .on_press(move || tab_ctx_menu.set(None)),
                )
                .child(panel)
                .into_element()
            }))
          },
        ))
        .child(when(
          move || !is_narrow.get(),
          move || view().flex_1().min_w(px(16.0)).h_full().window_drag(true),
        ))
        .child(
          view()
            .h_full()
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .window_drag(false)
            .child(tooltip::with_dynamic_tooltip(
              button()
                .test_id("toggle-right-panel-btn")
                .accessibility_label("页面大纲与信息")
                .w(px(30.0))
                .h(px(30.0))
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .bg(move || {
                  if right_panel_open.get() {
                    palette(dark_mode.get()).surface_hover
                  } else {
                    nsh_core::color::Rgba {
                      r: 0.0,
                      g: 0.0,
                      b: 0.0,
                      a: 0.0,
                    }
                  }
                })
                .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                .on_press(move || {
                  tooltip::hide_tooltip();
                  right_panel_open.set(!right_panel_open.get_untracked());
                })
                .child(dynamic(move || {
                  let p = palette(dark_mode.get());
                  let hex = if right_panel_open.get() {
                    p.text_primary_hex
                  } else {
                    p.text_muted_hex
                  };
                  mica_icons::sidebar_toggle_right(hex)
                })),
              move || {
                if right_panel_open.get_untracked() {
                  "折叠右侧边栏"
                } else {
                  "展开右侧边栏"
                }
              },
            )),
        ),
    )
}

/// Full-pane document loading skeleton displayed while initial cloud content fetches.
pub(crate) fn render_doc_loading_skeleton(
  active_title: Signal<String>,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  view()
    .test_id("doc-loading-skeleton")
    .absolute()
    .top(px(0.0))
    .left(px(0.0))
    .right(px(0.0))
    .bottom(px(0.0))
    .bg(move || palette(dark_mode.get()).surface_base)
    .items_center()
    .pt(px(72.0))
    .px(px(32.0))
    .child(
      view()
        .flex_col()
        .w_full()
        .max_w(px(640.0))
        .gap(px(14.0))
        .child(
          text(move || {
            let t = active_title.get();
            if t.trim().is_empty() {
              "正在加载页面内容…".to_string()
            } else {
              format!("正在加载「{t}」…")
            }
          })
          .text_size(px(13.0))
          .text_color(move || palette(dark_mode.get()).text_muted),
        )
        .child(
          view()
            .w(px(260.0))
            .h(px(22.0))
            .rounded(px(6.0))
            .bg(move || palette(dark_mode.get()).surface_sunken),
        )
        .child(
          view()
            .w_full()
            .h(px(14.0))
            .rounded(px(4.0))
            .bg(move || palette(dark_mode.get()).surface_sunken),
        )
        .child(
          view()
            .w_full()
            .max_w(px(480.0))
            .h(px(14.0))
            .rounded(px(4.0))
            .bg(move || palette(dark_mode.get()).surface_sunken),
        )
        .child(
          view()
            .w_full()
            .max_w(px(380.0))
            .h(px(14.0))
            .rounded(px(4.0))
            .bg(move || palette(dark_mode.get()).surface_sunken),
        ),
    )
}

/// Slim top warning banner displayed above cloud workspaces when the saved
/// session has expired, preventing silent offline staleness.
pub(crate) fn render_cloud_relogin_banner(
  dark_mode: Signal<bool>,
  on_relogin: Rc<dyn Fn()>,
) -> impl IntoElement {
  view()
    .test_id("cloud-relogin-banner")
    .w_full()
    .h(px(36.0))
    .px_4()
    .flex_row()
    .items_center()
    .justify_between()
    .gap_3()
    .bg(move || palette(dark_mode.get()).warning_wash)
    .border_b_1()
    .border_color(move || palette(dark_mode.get()).border_normal)
    .child(
      text(
        "云端登录已过期 — 当前仅显示本地缓存，无法同步或加载未缓存的云端页面（云端数据安全无损）",
      )
      .flex_1()
      .text_size(px(12.5))
      .text_color(move || palette(dark_mode.get()).warning)
      .truncate(),
    )
    .child(
      button()
        .test_id("cloud-relogin-btn")
        .h(px(24.0))
        .px_3()
        .rounded(px(5.0))
        .bg(move || palette(dark_mode.get()).accent)
        .hover(move |s| s.bg(palette(dark_mode.get_untracked()).accent_hover))
        .on_press(move || on_relogin())
        .child(
          text("重新登录")
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || palette(dark_mode.get()).on_primary),
        ),
    )
}

/// Full-pane error/relogin card shown when an uncached cloud page cannot be
/// fetched, so an expired session or network failure never masquerades as a
/// blank empty document.
pub(crate) fn render_doc_load_error_overlay(
  active_title: Signal<String>,
  doc_load_error: Signal<Option<String>>,
  is_cloud_signed_in: Signal<bool>,
  dark_mode: Signal<bool>,
  on_relogin: Rc<dyn Fn()>,
  on_retry: Rc<dyn Fn()>,
) -> impl IntoElement {
  view()
    .test_id("doc-load-error-overlay")
    .absolute()
    .top(px(0.0))
    .left(px(0.0))
    .right(px(0.0))
    .bottom(px(0.0))
    .bg(move || palette(dark_mode.get()).surface_base)
    .items_center()
    .justify_center()
    .px(px(32.0))
    .child(
      view()
        .flex_col()
        .w_full()
        .max_w(px(460.0))
        .p_6()
        .gap_3()
        .rounded(px(10.0))
        .border_1()
        .border_color(move || palette(dark_mode.get()).border_normal)
        .bg(move || palette(dark_mode.get()).surface_raised)
        .child(
          text(move || {
            let t = active_title.get();
            if t.trim().is_empty() {
              "暂无法加载云端页面".to_string()
            } else {
              format!("暂无法加载「{t}」")
            }
          })
          .text_size(px(16.0))
          .font_weight(FontWeight::SEMIBOLD)
          .text_color(move || palette(dark_mode.get()).text_primary),
        )
        .child(
          text(move || {
            doc_load_error
              .get()
              .unwrap_or_else(|| "云端登录已过期，请重新登录后加载该页面内容。".to_string())
          })
          .text_size(px(13.0))
          .text_color(move || palette(dark_mode.get()).text_muted),
        )
        .child(
          view()
            .flex_row()
            .items_center()
            .gap_2()
            .pt_2()
            .child(when(move || !is_cloud_signed_in.get(), {
              let relogin = on_relogin.clone();
              move || {
                let relogin = relogin.clone();
                button()
                  .test_id("doc-error-relogin-btn")
                  .h(px(32.0))
                  .px_4()
                  .rounded(px(6.0))
                  .bg(move || palette(dark_mode.get()).accent)
                  .hover(move |s| s.bg(palette(dark_mode.get_untracked()).accent_hover))
                  .on_press(move || relogin())
                  .child(
                    text("重新登录云端")
                      .text_size(px(13.0))
                      .font_weight(FontWeight::MEDIUM)
                      .text_color(move || palette(dark_mode.get()).on_primary),
                  )
              }
            }))
            .child(when(move || is_cloud_signed_in.get(), {
              let retry = on_retry.clone();
              move || {
                let retry = retry.clone();
                button()
                  .test_id("doc-error-retry-btn")
                  .h(px(32.0))
                  .px_4()
                  .rounded(px(6.0))
                  .bg(move || palette(dark_mode.get()).accent)
                  .hover(move |s| s.bg(palette(dark_mode.get_untracked()).accent_hover))
                  .on_press(move || retry())
                  .child(
                    text("重试加载")
                      .text_size(px(13.0))
                      .font_weight(FontWeight::MEDIUM)
                      .text_color(move || palette(dark_mode.get()).on_primary),
                  )
              }
            })),
        ),
    )
}

/// New-Tab `+` 2-item popup menu (`新建页面` / `打开已有页面…`) with full-screen
/// transparent backdrop so clicking anywhere outside dismisses it immediately.
pub(crate) fn render_new_tab_menu_popover(
  new_tab_menu_open: Signal<bool>,
  dark_mode: Signal<bool>,
  on_new_page: Rc<dyn Fn()>,
  on_open_search: Rc<dyn Fn(Option<String>, bool)>,
) -> impl IntoElement {
  view()
    .test_id("new-tab-menu-root")
    .absolute()
    .inset_0()
    .z_index(45)
    .child(
      button()
        .test_id("new-tab-menu-backdrop")
        .accessibility_label("关闭新建标签页菜单")
        .absolute()
        .inset_0()
        .on_press(move || new_tab_menu_open.set(false)),
    )
    .child(
      view()
        .test_id("new-tab-menu-popover")
        .absolute()
        .top(px(36.0))
        .left(px(340.0))
        .w(px(172.0))
        .p_1()
        .rounded(px(8.0))
        .border_1()
        .border_color(move || palette(dark_mode.get()).border_normal)
        .bg(move || palette(dark_mode.get()).surface_overlay)
        .shadow_md()
        .child(
          button()
            .test_id("new-tab-create-page")
            .w_full()
            .h(px(30.0))
            .px_2()
            .flex_row()
            .items_center()
            .gap_2()
            .rounded(px(5.0))
            .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
            .on_press(move || {
              new_tab_menu_open.set(false);
              on_new_page();
            })
            .child(
              text("新建页面")
                .text_size(px(13.0))
                .text_color(move || palette(dark_mode.get()).text_primary),
            ),
        )
        .child(
          button()
            .test_id("new-tab-open-existing")
            .w_full()
            .h(px(30.0))
            .px_2()
            .flex_row()
            .items_center()
            .gap_2()
            .rounded(px(5.0))
            .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
            .on_press(move || {
              new_tab_menu_open.set(false);
              on_open_search(None, true);
            })
            .child(
              text("打开已有页面…")
                .text_size(px(13.0))
                .text_color(move || palette(dark_mode.get()).text_primary),
            ),
        ),
    )
}

/// Embedded document board fullscreen modal mounted below the 34px titlebar.
pub(crate) fn render_embedded_board_modal(
  embedded_board_edit: Signal<Option<EmbeddedBoardEdit>>,
  bridge: Rc<MicaDocumentBridge>,
  dark_mode: Signal<bool>,
) -> AnyElement {
  let Some(ed) = embedded_board_edit.get_untracked() else {
    return view().into_element();
  };
  let rev = signal(0u64);
  let bs = ed.session.clone();
  let bs_close = ed.session.clone();
  let base_json_persist = ed.base_json.clone();
  let base_json_close = ed.base_json.clone();
  let pos = ed.block_pos;
  let br_persist = bridge.clone();
  let br_close = bridge;
  view()
    .test_id("embedded-board-modal")
    .absolute()
    .top(px(if crate::web_runtime::is_web() {
      0.0
    } else {
      34.0
    }))
    .left(px(0.0))
    .right(px(0.0))
    .bottom(px(0.0))
    .z_index(60)
    .bg(move || palette(dark_mode.get()).surface_base)
    .child(board_view::board_view_with_rev_and_close(
      bs,
      rev,
      dark_mode,
      Rc::new(move |local_json: String| {
        let merged = atomic_blocks::merge_embedded_board_json(
          &base_json_persist,
          &local_json,
          &base_json_persist,
        );
        br_persist.update_block_source_at(pos, &merged);
      }),
      Some(Rc::new(move || {
        let local_json = bs_close.borrow().export_compact_json();
        let merged =
          atomic_blocks::merge_embedded_board_json(&base_json_close, &local_json, &base_json_close);
        br_close.update_block_source_at(pos, &merged);
        embedded_board_edit.set(None);
      })),
    ))
    .into_element()
}

/// Floating top-left sidebar toggle shown on Web / narrow viewports when no doc header owns it.
pub(crate) fn render_web_sidebar_toggle(
  sidebar_open: Signal<bool>,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  view()
    .absolute()
    .top(px(8.0))
    .left(px(10.0))
    .z_index(12)
    .child(tooltip::with_tooltip(
      button()
        .test_id("toggle-sidebar-btn")
        .accessibility_label("展开侧边栏")
        .w(px(30.0))
        .h(px(30.0))
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .bg(move || palette(dark_mode.get()).surface_overlay)
        .border_1()
        .border_color(move || palette(dark_mode.get()).border_subtle)
        .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
        .on_press(move || {
          tooltip::hide_tooltip();
          sidebar_open.set(!sidebar_open.get_untracked());
        })
        .child(dynamic(move || {
          mica_icons::sidebar_toggle(palette(dark_mode.get()).text_muted_hex)
        })),
      "展开侧边栏",
    ))
}
