//! Same-window Split View Phase 2:
//! - Independent right-pane multi-tab group (`SplitTab` strip with per-tab close)
//! - Drag-a-top-tab-to-split translucent right-half drop zone overlay
//! - Draggable vertical splitter (`0.25..=0.75`, double-click / `1:1` resets 50/50)
//! - Rich block preview with interactive Todo checkbox toggling (live-saved and
//!   bidirectionally synced with the left main editor)
//! - One-click Markdown quick-edit mode & swap-to-main (`⇄ 交换`)
//! - Auto-collapses cleanly back to single-pane when the last right tab closes

use crate::i18n::{t, text, tf, ui};
use std::{
  cell::{Cell, RefCell},
  collections::HashMap,
  rc::Rc,
};

use mica_client::page_edit::PageEdit;
use mica_client::storage::VaultStore;
use mica_md::{
  Block, ParseMode, SerializeOptions, parse_body, properties::PropertyValue, serialize_body,
};
use nsh_base::{button, input};
use nsh_core::{
  DragEvent, DragValue, PointerEvents, PressEvent,
  color::Rgba,
  element::{ImageSrc, ResponderEvent, TouchClaim},
  geometry::{Bounds, Points, px},
  prelude::*,
};
use uuid::Uuid;

use crate::{
  cloud_sync, e2ee_runtime,
  e2ee_views::E2eeAppState,
  editor_bridge::MicaDocumentBridge,
  mica_icons,
  mica_theme::{MicaPalette, palette},
  preview_render::{render_math_cached, render_mermaid_cached},
  tooltip,
};

pub const SPLIT_RATIO_MIN: f32 = 0.25;
pub const SPLIT_RATIO_MAX: f32 = 0.75;
pub const SPLIT_RATIO_DEFAULT: f32 = 0.50;
const SPLIT_RATIO_PREF_KEY: &str = "splitViewRatio";

/// Saves an edit made on a Markdown copy of a page.
pub(crate) type SaveCopy = Rc<dyn Fn(Uuid, PageEdit)>;

const TRANSPARENT: Rgba = Rgba {
  r: 0.0,
  g: 0.0,
  b: 0.0,
  a: 0.0,
};

/// Pure helper clamping split ratio within `[0.25, 0.75]`.
pub fn clamp_split_ratio(raw: f32) -> f32 {
  if !raw.is_finite() {
    SPLIT_RATIO_DEFAULT
  } else {
    raw.clamp(SPLIT_RATIO_MIN, SPLIT_RATIO_MAX)
  }
}

/// Pure helper computing updated left-pane ratio from a horizontal drag delta.
pub fn split_ratio_from_drag(start_ratio: f32, delta_x: f32, container_width: f32) -> f32 {
  let w = container_width.max(320.0);
  clamp_split_ratio(start_ratio + delta_x / w)
}

/// Typed NSH `DragValue` payload carried while dragging a top-bar document tab
/// onto the workspace container to open it in Split View.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabDragPayload {
  pub doc_id: Uuid,
  pub title: String,
}

/// Pure helper checking whether a dragged tab pointer `(page_x, page_y)` is
/// inside the right-half split drop zone of the workspace container.
pub fn is_pointer_in_split_drop_zone(
  page_x: f32,
  page_y: f32,
  container_origin: (f32, f32),
  container_width: f32,
) -> bool {
  let right_half_left = container_origin.0 + container_width * 0.48;
  page_x >= right_half_left && page_y >= container_origin.1 - 8.0
}

/// Pure helper checking whether a container-local `DragEvent` pointer
/// `(local_x, local_y)` lies inside the right-half split drop zone.
pub fn is_local_point_in_split_drop_zone(local_x: f32, local_y: f32, container_width: f32) -> bool {
  container_width > 0.0 && local_x >= container_width * 0.48 && local_y >= -8.0
}

/// Toggle the `todo` checkbox at `block_idx` inside a Markdown document,
/// preserving every other block via `mica-md` round-trip serialization.
pub fn toggle_todo_block_in_markdown(md: &str, block_idx: usize) -> Option<String> {
  let mut blocks = parse_body(md, ParseMode::Document);
  let blk = blocks.get_mut(block_idx)?;
  if blk.kind != "todo" {
    return None;
  }
  let cur = blk
    .data
    .get("checked")
    .and_then(|v| v.as_bool())
    .unwrap_or(false);
  if let Some(obj) = blk.data.as_object_mut() {
    obj.insert("checked".to_string(), serde_json::Value::Bool(!cur));
  } else {
    blk.data = serde_json::json!({ "checked": !cur });
  }
  // `parse_body` / `serialize_body` cover the body only; keep the properties.
  let (front_matter, _) = crate::tags::split_front_matter_and_body(md);
  Some(mica_editor::join_front_matter(
    &front_matter,
    serialize_body(&blocks, &SerializeOptions::default()),
  ))
}

/// Single open tab inside the right split-pane tab group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitTab {
  pub doc_id: Uuid,
  pub title: String,
  pub markdown: String,
}

/// Reactive state bundle owning the right split pane multi-tab group & drag-to-split overlay.
#[derive(Clone, Copy)]
pub struct SplitPaneState {
  pub open: Signal<bool>,
  pub tabs: Signal<Vec<SplitTab>>,
  pub active_idx: Signal<usize>,
  pub doc_id: Signal<Option<Uuid>>,
  pub title: Signal<String>,
  pub markdown: Signal<String>,
  pub edit_mode: Signal<bool>,
  /// Phase 3: Full WYSIWYG rich block editor mode inside the right split pane.
  pub rich_edit_mode: Signal<bool>,
  pub ratio: Signal<f32>,
  pub content_origin: Signal<(f32, f32)>,
  pub content_width: Signal<f32>,
  /// Active top-bar tab drag payload `(doc_id, title)` for drag-to-split.
  pub drag_tab: Signal<Option<(Uuid, String)>>,
  /// True while dragged top-bar tab hovers over the right-half split drop zone.
  pub drag_over_right: Signal<bool>,
}

impl SplitPaneState {
  pub fn new(vault: &VaultStore) -> Self {
    let saved_ratio = vault
      .get_pref(SPLIT_RATIO_PREF_KEY)
      .and_then(|s| s.parse::<f32>().ok())
      .map(clamp_split_ratio)
      .unwrap_or(SPLIT_RATIO_DEFAULT);
    Self {
      open: signal(false),
      tabs: signal(Vec::new()),
      active_idx: signal(0),
      doc_id: signal(None),
      title: signal(String::new()),
      markdown: signal(String::new()),
      edit_mode: signal(false),
      rich_edit_mode: signal(false),
      ratio: signal(saved_ratio),
      content_origin: signal((0.0, 0.0)),
      content_width: signal(960.0),
      drag_tab: signal(None),
      drag_over_right: signal(false),
    }
  }

  fn sync_active_signals(&self, tabs: &[SplitTab], idx: usize) {
    if let Some(tab) = tabs.get(idx) {
      self.active_idx.set(idx);
      self.doc_id.set(Some(tab.doc_id));
      self.title.set(tab.title.clone());
      self.markdown.set(tab.markdown.clone());
    } else {
      self.active_idx.set(0);
      self.doc_id.set(None);
      self.title.set(String::new());
      self.markdown.set(String::new());
    }
  }

  /// Open `doc_id` inside the right split-pane tab group (activating an
  /// existing tab if already open, or appending a new tab).
  pub fn open_doc(&self, doc_id: Uuid, title: String, markdown: String) {
    let mut list = self.tabs.get_untracked();
    let idx = if let Some(pos) = list.iter().position(|t| t.doc_id == doc_id) {
      list[pos].title = title;
      list[pos].markdown = markdown;
      pos
    } else {
      list.push(SplitTab {
        doc_id,
        title,
        markdown,
      });
      list.len() - 1
    };
    self.sync_active_signals(&list, idx);
    self.tabs.set(list);
    self.edit_mode.set(false);
    self.rich_edit_mode.set(false);
    self.open.set(true);
  }

  /// Switch active tab within the right split-pane tab group.
  pub fn select_tab(&self, idx: usize) {
    let list = self.tabs.get_untracked();
    if idx < list.len() {
      self.sync_active_signals(&list, idx);
      self.edit_mode.set(false);
      self.rich_edit_mode.set(false);
    }
  }

  /// Close a single tab in the right split-pane tab group; collapses Split View
  /// back to single-pane automatically when the last right tab is closed.
  pub fn close_tab(&self, idx: usize) {
    let mut list = self.tabs.get_untracked();
    if idx >= list.len() {
      return;
    }
    list.remove(idx);
    if list.is_empty() {
      self.tabs.set(list);
      self.sync_active_signals(&[], 0);
      self.close();
      return;
    }
    let cur = self.active_idx.get_untracked();
    let next_idx = if cur >= list.len() {
      list.len() - 1
    } else if idx < cur {
      cur - 1
    } else {
      cur
    };
    self.sync_active_signals(&list, next_idx);
    self.tabs.set(list);
    self.edit_mode.set(false);
  }

  /// Replace the active right tab's Markdown (e.g. from quick-edit or todo toggle).
  pub fn update_active_markdown(&self, doc_id: Uuid, next_md: String) {
    let mut list = self.tabs.get_untracked();
    for t in &mut list {
      if t.doc_id == doc_id {
        t.markdown = next_md.clone();
      }
    }
    self.tabs.set(list);
    if self.doc_id.get_untracked() == Some(doc_id) {
      self.markdown.set(next_md);
    }
  }

  /// Close the right split pane cleanly and collapse back to single-pane mode.
  pub fn close(&self) {
    self.open.set(false);
    self.edit_mode.set(false);
    self.drag_tab.set(None);
    self.drag_over_right.set(false);
  }

  /// Persist and apply a new left/right ratio.
  pub fn set_ratio(&self, vault: &VaultStore, ratio: f32) {
    let clamped = clamp_split_ratio(ratio);
    self.ratio.set(clamped);
    let _ = vault.set_pref(SPLIT_RATIO_PREF_KEY, &format!("{clamped:.4}"));
  }

  /// Reset ratio to 50/50.
  pub fn reset_ratio(&self, vault: &VaultStore) {
    self.set_ratio(vault, SPLIT_RATIO_DEFAULT);
  }

  /// Live-sync matching right-pane tab(s) when the main editor updates a doc.
  pub fn sync_from_main(&self, doc_id: Uuid, title: Option<&str>, markdown: &str) {
    let mut list = self.tabs.get_untracked();
    let mut changed = false;
    for tab in &mut list {
      if tab.doc_id == doc_id {
        if let Some(t) = title
          && tab.title != t
        {
          tab.title = t.to_string();
          changed = true;
        }
        if tab.markdown != markdown {
          tab.markdown = markdown.to_string();
          changed = true;
        }
      }
    }
    if changed {
      self.tabs.set(list);
    }
    if self.open.get_untracked() && self.doc_id.get_untracked() == Some(doc_id) {
      if let Some(t) = title
        && self.title.get_untracked() != t
      {
        self.title.set(t.to_string());
      }
      if self.markdown.get_untracked() != markdown {
        self.markdown.set(markdown.to_string());
      }
    }
  }

  /// Update displayed title if an open split tab doc was renamed elsewhere.
  pub fn sync_title(&self, doc_id: Uuid, title: &str) {
    let mut list = self.tabs.get_untracked();
    let mut changed = false;
    for tab in &mut list {
      if tab.doc_id == doc_id && tab.title != title {
        tab.title = title.to_string();
        changed = true;
      }
    }
    if changed {
      self.tabs.set(list);
    }
    if self.doc_id.get_untracked() == Some(doc_id) && self.title.get_untracked() != title {
      self.title.set(title.to_string());
    }
  }

  /// Remove a trashed/deleted doc from the right split tab group (collapsing
  /// Split View if it was the only right tab).
  pub fn close_if_doc(&self, doc_id: Uuid) {
    let list = self.tabs.get_untracked();
    if let Some(pos) = list.iter().position(|t| t.doc_id == doc_id) {
      self.close_tab(pos);
    }
  }
}

pub struct SplitRightPaneProps {
  pub state: SplitPaneState,
  pub active_main_doc: Signal<Option<Uuid>>,
  pub dark_mode: Signal<bool>,
  pub vault: Rc<VaultStore>,
  pub image_ctx: crate::image_blocks::ImageContext,
  pub on_swap_to_main: Rc<dyn Fn(Uuid, String)>,
  pub on_popout_window: Rc<dyn Fn(Uuid, String)>,
  pub(crate) on_save_markdown: SaveCopy,
}

/// Draggable 6px vertical splitter between left main pane and right split pane.
/// Double-clicking resets the ratio to 50/50.
pub fn render_split_divider(
  state: SplitPaneState,
  vault: Rc<VaultStore>,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  let dragging = signal(false);
  let drag_start_x = Rc::new(Cell::new(0.0_f32));
  let drag_start_ratio = Rc::new(Cell::new(SPLIT_RATIO_DEFAULT));
  let last_click_ms = Rc::new(Cell::new(0.0_f64));

  let start_x_grant = drag_start_x.clone();
  let start_r_grant = drag_start_ratio.clone();
  let start_x_move = drag_start_x;
  let start_r_move = drag_start_ratio;
  let v_move = vault.clone();
  let v_dbl = vault;

  view()
    .test_id("split-view-divider")
    .w(px(6.0))
    .h_full()
    .flex_shrink_0()
    .items_center()
    .justify_center()
    .cursor(nsh_core::Cursor::ColResize)
    .bg(TRANSPARENT)
    .on_press(move |_: &PressEvent| {
      let now = crate::touch_selection::now_ms();
      let prev = last_click_ms.replace(now);
      if prev > 0.0 && (now - prev) <= 360.0 {
        state.reset_ratio(&v_dbl);
        last_click_ms.set(0.0);
      }
    })
    .claim_touches(TouchClaim::on_start().block_native(true))
    .keep_touches(true)
    .on_responder_grant(move |e: &ResponderEvent| {
      dragging.set(true);
      start_x_grant.set(e.page.x.0);
      start_r_grant.set(state.ratio.get_untracked());
    })
    .on_responder_move(move |e: &ResponderEvent| {
      if !dragging.get_untracked() {
        return;
      }
      let dx = e.page.x.0 - start_x_move.get();
      let next = split_ratio_from_drag(start_r_move.get(), dx, state.content_width.get_untracked());
      state.set_ratio(&v_move, next);
    })
    .on_responder_release(move |_: &ResponderEvent| {
      dragging.set(false);
    })
    .on_responder_terminate(move |_: &ResponderEvent| {
      dragging.set(false);
    })
    .child(
      view()
        .w(move || px(if dragging.get() { 2.0 } else { 1.0 }))
        .h_full()
        .bg(move || {
          let p = palette(dark_mode.get());
          if dragging.get() {
            p.accent
          } else {
            p.border_normal
          }
        }),
    )
}

/// Right split pane view: independent multi-tab strip + compact actions +
/// scrollable rich block preview (with interactive todo checkboxes) or live
/// Markdown quick-edit area.
pub fn render_split_right_pane(props: SplitRightPaneProps) -> impl IntoElement {
  let SplitRightPaneProps {
    state,
    active_main_doc,
    dark_mode,
    vault,
    image_ctx,
    on_swap_to_main,
    on_popout_window,
    on_save_markdown,
  } = props;
  let on_save_rich = on_save_markdown.clone();

  view()
    .test_id("split-right-pane")
    .flex_1()
    .min_w(px(240.0))
    .min_h(px(0.0))
    .h_full()
    .flex_col()
    .overflow_hidden()
    .bg(move || palette(dark_mode.get()).surface_base)
    .child(
      // 1. Independent 32px right-pane multi-tab strip (`split-pane-tab-strip`)
      view()
        .test_id("split-pane-tab-strip")
        .w_full()
        .h(px(32.0))
        .px_2()
        .flex_row()
        .items_end()
        .gap(px(2.0))
        .bg(move || palette(dark_mode.get()).surface_sunken)
        .border_b_1()
        .border_color(move || palette(dark_mode.get()).border_subtle)
        .child(dynamic(move || {
          let p = palette(dark_mode.get());
          let tabs = state.tabs.get();
          let active_i = state.active_idx.get();
          let mut row = view()
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .flex_row()
            .items_end()
            .gap(px(2.0));
          for (idx, tab) in tabs.iter().enumerate() {
            let is_active = idx == active_i;
            let disp = if tab.title.trim().is_empty() {
              t!("未命名").to_string()
            } else {
              tab.title.clone()
            };
            row = row.child(
              view()
                .h(px(26.0))
                .min_w(px(56.0))
                .max_w(px(180.0))
                .flex_shrink(1.0)
                .px_2()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .rounded_t(px(6.0))
                .bg(if is_active {
                  p.surface_base
                } else {
                  p.surface_sunken
                })
                .child(
                  button()
                    .test_id(&format!("split-tab-{idx}"))
                    .accessibility_label(tf!(
                      "切换到右侧分屏标签 {disp}",
                      "Switch to right split tab {disp}"
                    ))
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .on_press(move || state.select_tab(idx))
                    .child(
                      text(disp)
                        .text_size(px(11.5))
                        .font_weight(if is_active {
                          FontWeight::MEDIUM
                        } else {
                          FontWeight::NORMAL
                        })
                        .truncate()
                        .text_color(if is_active {
                          p.text_primary
                        } else {
                          p.text_muted
                        }),
                    ),
                )
                .child(
                  button()
                    .test_id(&format!("split-tab-close-{idx}"))
                    .accessibility_label(ui("关闭右侧分屏标签"))
                    .w(px(16.0))
                    .h(px(16.0))
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                    .on_press(move || state.close_tab(idx))
                    .child(mica_icons::close_sm(p.text_faint_hex)),
                ),
            );
          }
          row
        })),
    )
    .child(
      // 2. Compact 38px pane toolbar (title + sync badge + edit/swap/ratio/close)
      view()
        .test_id("split-pane-header")
        .w_full()
        .h(px(38.0))
        .px_3()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .border_b_1()
        .border_color(move || palette(dark_mode.get()).border_subtle)
        .bg(move || palette(dark_mode.get()).surface_base)
        .child(
          view()
            .flex_1()
            .min_w(px(0.0))
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .overflow_hidden()
            .child(
              view()
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .bg(move || palette(dark_mode.get()).surface_hover)
                .flex_shrink_0()
                .child(
                  text("分屏")
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || palette(dark_mode.get()).text_muted),
                ),
            )
            .child(
              text(move || {
                let t = state.title.get();
                if t.trim().is_empty() {
                  t!("未命名").to_string()
                } else {
                  t
                }
              })
              .test_id("split-pane-title")
              .text_size(px(12.5))
              .font_weight(FontWeight::MEDIUM)
              .truncate()
              .text_color(move || palette(dark_mode.get()).text_primary),
            )
            .child(when(
              move || state.doc_id.get().is_some() && state.doc_id.get() == active_main_doc.get(),
              move || {
                view()
                  .test_id("split-pane-same-doc-badge")
                  .px(px(6.0))
                  .py(px(2.0))
                  .rounded(px(4.0))
                  .bg(move || palette(dark_mode.get()).accent_soft)
                  .flex_shrink_0()
                  .child(
                    text("同步对照")
                      .text_size(px(11.0))
                      .text_color(move || palette(dark_mode.get()).accent),
                  )
              },
            )),
        )
        .child(
          view()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .flex_shrink_0()
            .child(tooltip::with_tooltip(
              button()
                .test_id("split-pane-rich-toggle-btn")
                .accessibility_label(ui("切换右侧分屏完整富文本块编辑器"))
                .h(px(24.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .items_center()
                .justify_center()
                .bg(move || {
                  let p = palette(dark_mode.get());
                  if state.rich_edit_mode.get() {
                    p.accent_soft
                  } else {
                    TRANSPARENT
                  }
                })
                .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                .on_press(move || {
                  tooltip::hide_tooltip();
                  let next = !state.rich_edit_mode.get_untracked();
                  if next {
                    state.edit_mode.set(false);
                  }
                  state.rich_edit_mode.set(next);
                })
                .child(
                  text(move || {
                    if state.rich_edit_mode.get() {
                      "富文本中"
                    } else {
                      "富文本"
                    }
                  })
                  .text_size(px(12.0))
                  .text_color(move || {
                    let p = palette(dark_mode.get());
                    if state.rich_edit_mode.get() {
                      p.accent
                    } else {
                      p.text_muted
                    }
                  }),
                ),
              "右侧分屏完整所见即所得富文本块编辑",
            ))
            .child(tooltip::with_tooltip(
              button()
                .test_id("split-pane-edit-toggle-btn")
                .accessibility_label(ui("切换右侧分屏快速编辑模式"))
                .h(px(24.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .items_center()
                .justify_center()
                .bg(move || {
                  let p = palette(dark_mode.get());
                  if state.edit_mode.get() {
                    p.accent_soft
                  } else {
                    TRANSPARENT
                  }
                })
                .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                .on_press(move || {
                  tooltip::hide_tooltip();
                  let next = !state.edit_mode.get_untracked();
                  if next {
                    state.rich_edit_mode.set(false);
                  }
                  state.edit_mode.set(next);
                })
                .child(
                  text(move || {
                    if state.edit_mode.get() {
                      "预览"
                    } else {
                      "编辑"
                    }
                  })
                  .text_size(px(12.0))
                  .text_color(move || {
                    let p = palette(dark_mode.get());
                    if state.edit_mode.get() {
                      p.accent
                    } else {
                      p.text_muted
                    }
                  }),
                ),
              "切换预览 / Markdown 快速编辑",
            ))
            .child({
              let pop = on_popout_window.clone();
              tooltip::with_tooltip(
                button()
                  .test_id("split-pane-popout-btn")
                  .accessibility_label(ui("在新窗口中打开此分屏文档"))
                  .h(px(24.0))
                  .px(px(7.0))
                  .rounded(px(6.0))
                  .items_center()
                  .justify_center()
                  .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                  .on_press(move || {
                    tooltip::hide_tooltip();
                    if let Some(did) = state.doc_id.get_untracked() {
                      pop(did, state.title.get_untracked());
                    }
                  })
                  .child(
                    text("↗")
                      .text_size(px(12.5))
                      .text_color(move || palette(dark_mode.get()).text_muted),
                  ),
                "在新窗口中打开",
              )
            })
            .child({
              let swap = on_swap_to_main.clone();
              tooltip::with_tooltip(
                button()
                  .test_id("split-pane-swap-btn")
                  .accessibility_label(ui("切换到主栏打开"))
                  .h(px(24.0))
                  .px(px(8.0))
                  .rounded(px(6.0))
                  .items_center()
                  .justify_center()
                  .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                  .on_press(move || {
                    tooltip::hide_tooltip();
                    if let Some(did) = state.doc_id.get_untracked() {
                      swap(did, state.title.get_untracked());
                    }
                  })
                  .child(
                    text("⇄ 交换")
                      .text_size(px(12.0))
                      .text_color(move || palette(dark_mode.get()).text_muted),
                  ),
                "与主栏交换文档",
              )
            })
            .child({
              let v_reset = vault.clone();
              tooltip::with_tooltip(
                button()
                  .test_id("split-pane-reset-ratio-btn")
                  .accessibility_label(ui("恢复左右均分宽度"))
                  .h(px(24.0))
                  .px(px(6.0))
                  .rounded(px(6.0))
                  .items_center()
                  .justify_center()
                  .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                  .on_press(move || {
                    tooltip::hide_tooltip();
                    state.reset_ratio(&v_reset);
                  })
                  .child(
                    text("1:1")
                      .text_size(px(11.0))
                      .text_color(move || palette(dark_mode.get()).text_muted),
                  ),
                "恢复 50/50 均分",
              )
            })
            .child(tooltip::with_tooltip(
              button()
                .test_id("split-pane-close-btn")
                .accessibility_label(ui("关闭右侧分屏"))
                .w(px(24.0))
                .h(px(24.0))
                .rounded(px(6.0))
                .items_center()
                .justify_center()
                .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                .on_press(move || {
                  tooltip::hide_tooltip();
                  state.close();
                })
                .child(
                  text("×")
                    .text_size(px(16.0))
                    .text_color(move || palette(dark_mode.get()).text_muted),
                ),
              "关闭分屏 (Ctrl+\\)",
            )),
        ),
    )
    .child(
      // 3A. Phase 3 full WYSIWYG rich block editor mode (virtualized, isolated IME sink)
      when(
        move || state.rich_edit_mode.get(),
        move || {
          let save = on_save_rich.clone();
          crate::secondary_editor::secondary_rich_editor_view(
            crate::secondary_editor::SecondaryEditorProps {
              id_prefix: "split-ed".to_string(),
              doc_id: state.doc_id,
              external_markdown: state.markdown,
              dark_mode,
              image_ctx: image_ctx.clone(),
              on_markdown_change: Rc::new(move |did, edit| {
                state.update_active_markdown(did, edit.after.clone());
                save(did, edit);
              }),
            },
          )
        },
      ),
    )
    .child(
      // 3B. Scrollable body: rich preview (interactive todo toggles) OR live Markdown quick editor
      when(
        move || !state.rich_edit_mode.get(),
        move || {
          let on_save_markdown = on_save_markdown.clone();
          scroll()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .px(px(28.0))
            .py(px(20.0))
            .child(dynamic(move || {
              let dark = dark_mode.get();
              let p = palette(dark);
              let title = state.title.get();
              let md = state.markdown.get();
              if state.edit_mode.get() {
                let save = on_save_markdown.clone();
                return view()
                  .w_full()
                  .flex_col()
                  .gap(px(12.0))
                  .child(
                    text(if title.trim().is_empty() {
                      t!("未命名").to_string()
                    } else {
                      title
                    })
                    .text_size(px(24.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_primary),
                  )
                  .child(
                    input()
                      .test_id("split-pane-md-editor")
                      .value(md)
                      .placeholder(ui("在此直接编辑 Markdown，实时保存并与主栏同步…"))
                      .multiline(true)
                      .w_full()
                      .min_h(px(420.0))
                      .p(px(12.0))
                      .rounded(px(8.0))
                      .border_1()
                      .border_color(p.border_normal)
                      .bg(p.surface_raised)
                      .text_size(px(14.0))
                      .text_color(p.text_primary)
                      .on_change(move |next: &str| {
                        if let Some(did) = state.doc_id.get_untracked() {
                          let edit = PageEdit {
                            before: state.markdown.get_untracked(),
                            after: next.to_string(),
                            ..Default::default()
                          };
                          state.update_active_markdown(did, edit.after.clone());
                          save(did, edit);
                        }
                      }),
                  )
                  .into_element();
              }

              let _ = crate::preview_render::preview_rev().get();
              let blocks = parse_body(&md, ParseMode::Document);
              let mut col = view()
                .test_id("split-pane-preview-body")
                .w_full()
                .max_w(px(760.0))
                .flex_col()
                .gap(px(8.0))
                .pb(px(64.0));

              col = col.child(
                text(if title.trim().is_empty() {
                  t!("未命名").to_string()
                } else {
                  title
                })
                .text_size(px(26.0))
                .font_weight(FontWeight::SEMIBOLD)
                .pb(px(6.0))
                .text_color(p.text_primary),
              );

              if blocks.is_empty() {
                col = col.child(
                  text("此文档暂无正文，点击右上角「富文本」或「编辑」即可直接写作。")
                    .text_size(px(14.0))
                    .text_color(p.text_muted),
                );
              } else {
                for (bi, b) in blocks.iter().enumerate() {
                  let save_todo = on_save_markdown.clone();
                  col = col.child(render_split_block(b, bi, dark, p, state, save_todo));
                }
              }
              col.into_element()
            }))
        },
      ),
    )
}

fn render_split_block(
  b: &Block,
  block_idx: usize,
  dark: bool,
  p: MicaPalette,
  state: SplitPaneState,
  on_save: SaveCopy,
) -> AnyElement {
  let indent_px = b
    .data
    .get("indent")
    .and_then(|v| v.as_u64())
    .unwrap_or(0)
    .min(6) as f32
    * 20.0;

  match b.kind.as_str() {
    "heading" => {
      let level = b.data.get("level").and_then(|v| v.as_u64()).unwrap_or(1);
      let fs = match level {
        1 => 22.0,
        2 => 18.5,
        3 => 16.0,
        _ => 14.5,
      };
      render_split_inline_text(b, fs, dark, false, p)
        .font_weight(FontWeight::SEMIBOLD)
        .pt(px(if level <= 2 { 10.0 } else { 6.0 }))
        .into_element()
    }
    "divider" => view()
      .w_full()
      .h(px(1.0))
      .my(px(8.0))
      .bg(p.border_normal)
      .into_element(),
    "code" | "code_block" => {
      let lang = b
        .data
        .get("language")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
      if lang == "mermaid"
        && let Some(svg_markup) = render_mermaid_cached(&b.text, dark)
      {
        return view()
          .w_full()
          .p(px(10.0))
          .rounded(px(8.0))
          .border_1()
          .border_color(p.border_subtle)
          .bg(p.surface_raised)
          .child(
            nsh_core::prelude::svg(ImageSrc::svg_markup(&svg_markup))
              .w_full()
              .min_h(px(120.0)),
          )
          .into_element();
      }
      let mut box_v = view()
        .w_full()
        .p(px(12.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.code_bg)
        .flex_col()
        .gap(px(4.0));
      if !lang.is_empty() {
        box_v = box_v.child(
          text(lang.to_string())
            .text_size(px(11.0))
            .text_color(p.text_muted),
        );
      }
      box_v
        .child(
          text(b.text.clone())
            .text_size(px(13.0))
            .text_color(p.text_primary),
        )
        .into_element()
    }
    "math" | "math_block" => {
      if let Some(m) = render_math_cached(&b.text, true, p.text_primary_hex) {
        view()
          .w_full()
          .py(px(8.0))
          .items_center()
          .child(nsh_core::prelude::svg(ImageSrc::svg_markup(&m.svg)).min_h(px(32.0)))
          .into_element()
      } else {
        view()
          .w_full()
          .p(px(10.0))
          .rounded(px(6.0))
          .bg(p.code_bg)
          .child(
            text(b.text.clone())
              .text_size(px(13.0))
              .text_color(p.text_primary),
          )
          .into_element()
      }
    }
    "quote" => view()
      .w_full()
      .pl(px(12.0 + indent_px))
      .py(px(4.0))
      .border_l_1()
      .border_color(p.quote_bar)
      .child(render_split_inline_text(b, 14.5, dark, true, p))
      .into_element(),
    "callout" => view()
      .w_full()
      .p(px(12.0))
      .rounded(px(8.0))
      .border_1()
      .border_color(p.border_subtle)
      .bg(p.surface_raised)
      .child(render_split_inline_text(b, 14.0, dark, false, p))
      .into_element(),
    "bulleted_list" | "bullet_list" => view()
      .w_full()
      .pl(px(indent_px))
      .flex_row()
      .gap(px(8.0))
      .child(text("•").text_size(px(14.5)).text_color(p.text_muted))
      .child(render_split_inline_text(b, 14.5, dark, false, p).flex_1())
      .into_element(),
    "numbered_list" | "number_list" => {
      let n = b.data.get("start").and_then(|v| v.as_u64()).unwrap_or(1);
      view()
        .w_full()
        .pl(px(indent_px))
        .flex_row()
        .gap(px(8.0))
        .child(
          text(format!("{n}."))
            .text_size(px(14.5))
            .text_color(p.text_muted),
        )
        .child(render_split_inline_text(b, 14.5, dark, false, p).flex_1())
        .into_element()
    }
    "todo" => {
      let checked = b
        .data
        .get("checked")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
      view()
        .w_full()
        .pl(px(indent_px))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
          button()
            .test_id(&format!("split-todo-toggle-{block_idx}"))
            .accessibility_label(ui("切换右侧分屏待办勾选状态"))
            .w(px(22.0))
            .h(px(22.0))
            .items_center()
            .justify_center()
            .rounded(px(4.0))
            .on_press(move || {
              let cur_md = state.markdown.get_untracked();
              if let (Some(did), Some(next_md)) = (
                state.doc_id.get_untracked(),
                toggle_todo_block_in_markdown(&cur_md, block_idx),
              ) {
                state.update_active_markdown(did, next_md.clone());
                on_save(
                  did,
                  PageEdit {
                    before: cur_md,
                    after: next_md,
                    ..Default::default()
                  },
                );
              }
            })
            .child(
              text(if checked { "☑" } else { "☐" })
                .text_size(px(14.5))
                .text_color(if checked { p.accent } else { p.text_muted }),
            ),
        )
        .child(render_split_inline_text(b, 14.5, dark, checked, p).flex_1())
        .into_element()
    }
    "table" => {
      let rows = b
        .data
        .get("rows")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
      let mut tbl = view()
        .w_full()
        .flex_col()
        .rounded(px(6.0))
        .border_1()
        .border_color(p.border_normal)
        .overflow_hidden();
      for (ri, row) in rows.iter().enumerate() {
        let mut r_view = view()
          .w_full()
          .flex_row()
          .bg(if ri == 0 {
            p.surface_raised
          } else {
            p.surface_base
          })
          .border_b_1()
          .border_color(p.border_subtle);
        if let Some(cells) = row.as_array() {
          for cell in cells {
            let decoded = mica_md::decode_cell(cell);
            let math_spans: Vec<(u32, u32)> = decoded
              .marks
              .iter()
              .filter(|m| m.kind == "math" && m.end > m.start)
              .map(|m| (m.start as u32, m.end as u32))
              .collect();
            r_view = r_view.child(
              view()
                .flex_1()
                .min_w(px(60.0))
                .px(px(8.0))
                .py(px(6.0))
                .child(render_split_inline_spans(
                  &decoded.text,
                  &math_spans,
                  13.0,
                  dark,
                  false,
                  p,
                )),
            );
          }
        }
        tbl = tbl.child(r_view);
      }
      tbl.into_element()
    }
    "image" => {
      let caption = b
        .data
        .get("caption")
        .and_then(|v| v.as_str())
        .or_else(|| b.data.get("alt").and_then(|v| v.as_str()))
        .unwrap_or(t!("图片"));
      view()
        .w_full()
        .p(px(10.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.surface_raised)
        .child(
          text(format!("🖼 {caption}"))
            .text_size(px(13.0))
            .text_color(p.text_muted),
        )
        .into_element()
    }
    _ => view()
      .w_full()
      .pl(px(indent_px))
      .child(render_split_inline_text(b, 14.5, dark, false, p))
      .into_element(),
  }
}

fn render_split_inline_text(
  b: &Block,
  font_px: f32,
  dark: bool,
  is_muted: bool,
  p: MicaPalette,
) -> nsh_core::element::Text {
  let total = mica_editor::utf16_len(&b.text);
  let math_spans: Vec<(u32, u32)> = b
    .data
    .get("marks")
    .and_then(|v| v.as_array())
    .map(|arr| {
      arr
        .iter()
        .filter(|m| m.get("type").and_then(|t| t.as_str()) == Some("math"))
        .filter_map(|m| {
          let s = (m.get("start")?.as_u64()? as u32).min(total);
          let e = (m.get("end")?.as_u64()? as u32).min(total);
          (s < e).then_some((s, e))
        })
        .collect()
    })
    .unwrap_or_default();
  render_split_inline_spans(&b.text, &math_spans, font_px, dark, is_muted, p)
}

fn render_split_inline_spans(
  raw_text: &str,
  raw_math_spans: &[(u32, u32)],
  font_px: f32,
  dark: bool,
  is_muted: bool,
  p: MicaPalette,
) -> nsh_core::element::Text {
  let color = if is_muted {
    p.text_muted
  } else {
    p.text_primary
  };
  let total = mica_editor::utf16_len(raw_text);
  let mut math_spans: Vec<(u32, u32)> = raw_math_spans
    .iter()
    .map(|&(s, e)| (s.min(total), e.min(total)))
    .filter(|(s, e)| s < e)
    .collect();
  if math_spans.is_empty() {
    return text(if raw_text.is_empty() {
      " ".to_string()
    } else {
      raw_text.to_owned()
    })
    .text_size(px(font_px))
    .text_color(color);
  }
  math_spans.sort_unstable();
  let mut t = text("").text_size(px(font_px)).text_color(color);
  let mut cur = 0u32;
  for (s, e) in math_spans {
    if s < cur {
      continue;
    }
    if s > cur {
      let plain = mica_editor::utf16_slice(raw_text, cur, s);
      if !plain.is_empty() {
        t = t.child(text(plain.to_owned()));
      }
    }
    let latex = mica_editor::utf16_slice(raw_text, s, e);
    if let Some(el) =
      crate::inline_math::render_inline_math_attachment(latex, font_px, dark, is_muted)
    {
      t = t.child(el);
    } else if !latex.is_empty() {
      t = t.child(
        text(latex.to_owned())
          .text_color(p.accent)
          .bg(p.accent_soft),
      );
    }
    cur = e;
  }
  if cur < total {
    let tail = mica_editor::utf16_slice(raw_text, cur, total);
    if !tail.is_empty() {
      t = t.child(text(tail.to_owned()));
    }
  }
  t
}

pub struct SplitHandlersCtx {
  pub state: SplitPaneState,
  pub popout_windows: crate::popout_windows::PopoutWindowsState,
  pub template_lib: crate::templates::TemplateLibraryState,
  pub vault: Rc<VaultStore>,
  pub bridge: Rc<MicaDocumentBridge>,
  pub docs_store: Rc<RefCell<HashMap<Uuid, String>>>,
  pub e2ee_state: E2eeAppState,
  pub(crate) cloud_session: crate::cloud_sync::CloudSessionHandles,
  pub toast_host: crate::toast::ToastHost,
  pub active_origin: Signal<String>,
  pub active_workspace_id: Signal<Uuid>,
  pub active_doc: Signal<Option<Uuid>>,
  pub active_title: Signal<String>,
  pub doc_dirty_gen: Signal<u64>,
  pub docs_saved_gen: Signal<u64>,
  pub open_doc_internal: Rc<dyn Fn(Uuid, String, bool, bool)>,
}

#[derive(Clone)]
pub struct SplitHandlers {
  pub on_open_in_split: Rc<dyn Fn(Uuid, String)>,
  pub on_toggle_split: Rc<dyn Fn()>,
  pub on_swap_to_main: Rc<dyn Fn(Uuid, String)>,
  pub on_save_right_md: SaveCopy,
  /// Set one property of any page, open or not.
  pub on_set_doc_property: Rc<dyn Fn(Uuid, String, PropertyValue)>,
  pub on_open_in_new_window: Rc<dyn Fn(Uuid, String)>,
  pub on_save_as_template: Rc<dyn Fn(Uuid, String)>,
  pub on_save_active_as_template: Rc<dyn Fn()>,
  pub on_open_templates: Rc<dyn Fn(Option<Uuid>)>,
}

/// Build all Split View, Popout Multi-Window, and Template Library callbacks.
pub fn build_split_handlers(ctx: SplitHandlersCtx) -> SplitHandlers {
  let SplitHandlersCtx {
    state,
    popout_windows,
    template_lib,
    vault,
    bridge,
    docs_store,
    e2ee_state,
    cloud_session,
    toast_host,
    active_origin,
    active_workspace_id,
    active_doc,
    active_title,
    doc_dirty_gen,
    docs_saved_gen,
    open_doc_internal,
  } = ctx;

  let load_doc_md = {
    let br = bridge.clone();
    let docs = docs_store.clone();
    let v = vault.clone();
    let e2 = e2ee_state.clone();
    Rc::new(move |doc_id: Uuid| -> String {
      if active_doc.get_untracked() == Some(doc_id) {
        br.export_markdown()
      } else if let Some(md) = docs.borrow().get(&doc_id).cloned() {
        md
      } else {
        let orig = active_origin.get_untracked();
        let ws_id = active_workspace_id.get_untracked();
        e2ee_runtime::load_local_doc_for_workspace(&v, &e2, &orig, ws_id, doc_id)
          .unwrap_or_default()
      }
    })
  };

  let on_open_in_split: Rc<dyn Fn(Uuid, String)> = {
    let loader = load_doc_md.clone();
    Rc::new(move |doc_id: Uuid, title: String| {
      let md = loader(doc_id);
      state.open_doc(doc_id, title, md);
    })
  };

  let on_open_in_new_window: Rc<dyn Fn(Uuid, String)> = {
    let loader = load_doc_md.clone();
    Rc::new(move |doc_id: Uuid, title: String| {
      let md = loader(doc_id);
      popout_windows.open_doc(doc_id, title, md);
    })
  };

  let on_save_as_template: Rc<dyn Fn(Uuid, String)> = {
    let loader = load_doc_md.clone();
    let v = vault.clone();
    Rc::new(move |doc_id: Uuid, title: String| {
      let md = loader(doc_id);
      let saved = template_lib.save_current_as_template(&v, &title, &md);
      toast_host.show(tf!(
        "已将「{}」存为页面模板",
        "“{}” saved as a page template",
        saved.name
      ));
    })
  };

  let on_save_active_as_template: Rc<dyn Fn()> = {
    let save_tpl = on_save_as_template.clone();
    Rc::new(move || {
      if let Some(did) = active_doc.get_untracked() {
        save_tpl(did, active_title.get_untracked());
      }
    })
  };

  let on_open_templates: Rc<dyn Fn(Option<Uuid>)> =
    Rc::new(move |folder_id: Option<Uuid>| template_lib.open_gallery(folder_id));

  let on_toggle_split: Rc<dyn Fn()> = {
    let open_s = on_open_in_split.clone();
    Rc::new(move || {
      if state.open.get_untracked() {
        state.close();
      } else if let Some(did) = active_doc.get_untracked() {
        open_s(did, active_title.get_untracked());
      } else if let Some(prev_id) = state.doc_id.get_untracked() {
        open_s(prev_id, state.title.get_untracked());
      }
    })
  };

  let on_swap_to_main: Rc<dyn Fn(Uuid, String)> = {
    let open_main = open_doc_internal;
    let loader = load_doc_md;
    Rc::new(move |right_id: Uuid, right_title: String| {
      let prev_main_id = active_doc.get_untracked();
      let prev_main_title = active_title.get_untracked();
      let prev_main_md = prev_main_id.map(&*loader);
      open_main(right_id, right_title, false, true);
      if let (Some(pid), Some(pmd)) = (prev_main_id, prev_main_md)
        && pid != right_id
      {
        state.open_doc(pid, prev_main_title, pmd);
      }
    })
  };

  let on_save_right_md: SaveCopy = {
    let br = bridge.clone();
    let docs = docs_store.clone();
    let v = vault.clone();
    let e2 = e2ee_state.clone();
    let cs = cloud_session.clone();
    Rc::new(move |doc_id: Uuid, edit: PageEdit| {
      let next_md = edit.after.clone();
      docs.borrow_mut().insert(doc_id, next_md.clone());
      doc_dirty_gen.set(doc_dirty_gen.get_untracked().wrapping_add(1));
      docs_saved_gen.set(docs_saved_gen.get_untracked().wrapping_add(1));
      let orig = active_origin.get_untracked();
      let ws_id = active_workspace_id.get_untracked();
      let is_cloud = cloud_sync::is_cloud_origin(&orig);
      // A cloud page's cache row is the sync engine's own CRDT state. Replacing it
      // with a document parsed from Markdown would duplicate the page on reopen.
      if !is_cloud {
        e2ee_runtime::save_local_doc_for_workspace(&v, &e2, &orig, ws_id, doc_id, &next_md, true);
      }
      state.sync_from_main(doc_id, None, &next_md);
      popout_windows.sync_doc_content(doc_id, None, &next_md);
      if is_cloud {
        // The live document already shares its history with the server: merge
        // there. Loading the Markdown would cut the page off from sync.
        if active_doc.get_untracked() == Some(doc_id)
          && br.is_crdt_synced()
          && cs.doc_sync.is_ready_for(&orig, ws_id, doc_id)
        {
          if let Some(update) = br.merge_page_edit(&edit) {
            cs.doc_sync.push_local_diff(update);
          }
          docs.borrow_mut().insert(doc_id, br.export_markdown());
        } else {
          cs.save_page_edit(toast_host, orig, ws_id, doc_id, edit);
        }
      } else if active_doc.get_untracked() == Some(doc_id) {
        let cur_md = br.export_markdown();
        if cur_md != next_md {
          let (cur_fm, cur_body) = crate::tags::split_front_matter_and_body(&cur_md);
          let (next_fm, next_body) = crate::tags::split_front_matter_and_body(&next_md);
          if cur_body.trim() == next_body.trim() && cur_fm != next_fm {
            br.set_front_matter(&next_fm);
          } else {
            br.load_markdown(&next_md);
          }
        }
      }
    })
  };

  let on_set_doc_property: Rc<dyn Fn(Uuid, String, PropertyValue)> = {
    let save_md = on_save_right_md.clone();
    Rc::new(move |doc_id: Uuid, key: String, value: PropertyValue| {
      if active_doc.get_untracked() == Some(doc_id) {
        let front_matter = bridge.front_matter_signal().get_untracked();
        bridge.set_front_matter(&mica_md::properties::upsert_property(
          &front_matter,
          &key,
          &value,
        ));
        return;
      }
      let orig = active_origin.get_untracked();
      let ws_id = active_workspace_id.get_untracked();
      let cached = docs_store.borrow().get(&doc_id).cloned().or_else(|| {
        e2ee_runtime::load_local_doc_for_workspace(&vault, &e2ee_state, &orig, ws_id, doc_id)
      });
      let next_md =
        |md: &str| crate::database_view::update_page_property_in_markdown(md, &key, value.clone());
      if !cloud_sync::is_cloud_origin(&orig) {
        let before = cached.unwrap_or_default();
        let after = next_md(&before);
        let edit = PageEdit {
          before,
          after,
          ..Default::default()
        };
        save_md(doc_id, edit);
        return;
      }
      // Send the one property, never the page: this device may hold an old copy
      // of a page it has not opened lately, or no copy at all.
      let edited = cached.as_deref().map(next_md);
      let held = docs_store.borrow().get(&doc_id).cloned();
      cloud_session.edit_page_copy(doc_id, held.as_deref(), edited.as_deref(), next_md);
      if let Some(md) = edited {
        docs_store.borrow_mut().insert(doc_id, md.clone());
        doc_dirty_gen.set(doc_dirty_gen.get_untracked().wrapping_add(1));
        docs_saved_gen.set(docs_saved_gen.get_untracked().wrapping_add(1));
        state.sync_from_main(doc_id, None, &md);
        popout_windows.sync_doc_content(doc_id, None, &md);
      }
      e2ee_runtime::save_page_property_to_cloud(
        &cloud_session,
        &e2ee_state,
        toast_host,
        orig,
        ws_id,
        doc_id,
        key,
        value,
      );
    })
  };

  SplitHandlers {
    on_open_in_split,
    on_toggle_split,
    on_swap_to_main,
    on_save_right_md,
    on_set_doc_property,
    on_open_in_new_window,
    on_save_as_template,
    on_save_active_as_template,
    on_open_templates,
  }
}

/// Center workspace container that wraps `primary_pane` and dynamically mounts
/// the draggable vertical splitter, right multi-tab split pane, and translucent
/// drag-a-tab-to-split right-half drop overlay.
#[allow(clippy::too_many_arguments)]
pub fn render_split_container(
  state: SplitPaneState,
  is_narrow: Memo<bool>,
  active_main_doc: Signal<Option<Uuid>>,
  dark_mode: Signal<bool>,
  vault: Rc<VaultStore>,
  image_ctx: crate::image_blocks::ImageContext,
  on_open_in_split: Rc<dyn Fn(Uuid, String)>,
  on_swap_to_main: Rc<dyn Fn(Uuid, String)>,
  on_popout_window: Rc<dyn Fn(Uuid, String)>,
  on_save_markdown: SaveCopy,
  primary_pane: impl IntoElement,
) -> impl IntoElement {
  let v_div = vault.clone();
  view()
    .test_id("split-workspace-container")
    .relative()
    .flex_1()
    .flex_row()
    .min_w(px(0.0))
    .min_h(px(0.0))
    .w_full()
    .h_full()
    .overflow_hidden()
    .can_drop(|v: &DragValue| v.downcast_ref::<TabDragPayload>().is_some())
    .on_drag_enter(move |e: &DragEvent| {
      if is_narrow.get_untracked() {
        return;
      }
      if let Some(payload) = e.value.downcast_ref::<TabDragPayload>() {
        state
          .drag_tab
          .set(Some((payload.doc_id, payload.title.clone())));
        state.drag_over_right.set(false);
      }
    })
    .on_drag_over(move |e: &DragEvent| {
      if is_narrow.get_untracked() {
        state.drag_tab.set(None);
        state.drag_over_right.set(false);
        return;
      }
      if let Some(payload) = e.value.downcast_ref::<TabDragPayload>() {
        if state.drag_tab.get_untracked().is_none() {
          state
            .drag_tab
            .set(Some((payload.doc_id, payload.title.clone())));
        }
        let w = if e.size.width.0 > 0.0 {
          e.size.width.0
        } else {
          state.content_width.get_untracked()
        };
        let over = is_local_point_in_split_drop_zone(e.position.x.0, e.position.y.0, w);
        if state.drag_over_right.get_untracked() != over {
          state.drag_over_right.set(over);
        }
      }
    })
    .on_drag_leave(move |_: &DragEvent| {
      state.drag_tab.set(None);
      state.drag_over_right.set(false);
    })
    .on_drop(move |e: &DragEvent| {
      let was_over = state.drag_over_right.get_untracked();
      state.drag_tab.set(None);
      state.drag_over_right.set(false);
      if is_narrow.get_untracked() {
        return;
      }
      if let Some(payload) = e.value.downcast_ref::<TabDragPayload>() {
        let w = if e.size.width.0 > 0.0 {
          e.size.width.0
        } else {
          state.content_width.get_untracked()
        };
        let over = was_over || is_local_point_in_split_drop_zone(e.position.x.0, e.position.y.0, w);
        if over {
          on_open_in_split(payload.doc_id, payload.title.clone());
        }
      }
    })
    .on_layout(move |bounds: &Bounds<Points>| {
      let w = bounds.size.width.0;
      let ox = bounds.origin.x.0;
      let oy = bounds.origin.y.0;
      if w > 0.0 && (state.content_width.get_untracked() - w).abs() > 1.0 {
        state.content_width.set(w);
      }
      let prev_o = state.content_origin.get_untracked();
      if (prev_o.0 - ox).abs() > 1.0 || (prev_o.1 - oy).abs() > 1.0 {
        state.content_origin.set((ox, oy));
      }
    })
    .child(
      view()
        .test_id("split-left-pane")
        .min_w(px(240.0))
        .min_h(px(0.0))
        .h_full()
        .flex_col()
        .overflow_hidden()
        .flex_1()
        .w(move || {
          if state.open.get() && !is_narrow.get() {
            let total = (state.content_width.get() - 6.0).max(480.0);
            px(
              (total * state.ratio.get())
                .round()
                .clamp(240.0, total - 240.0),
            )
          } else {
            px(state.content_width.get().max(320.0))
          }
        })
        .child(primary_pane),
    )
    .child(when(
      move || state.open.get() && !is_narrow.get(),
      move || render_split_divider(state, v_div.clone(), dark_mode),
    ))
    .child(when(
      move || state.open.get() && !is_narrow.get(),
      move || {
        view()
          .min_w(px(240.0))
          .min_h(px(0.0))
          .h_full()
          .flex_col()
          .overflow_hidden()
          .w(move || {
            let total = (state.content_width.get() - 6.0).max(480.0);
            let left = (total * state.ratio.get())
              .round()
              .clamp(240.0, total - 240.0);
            px((total - left).max(240.0))
          })
          .child(render_split_right_pane(SplitRightPaneProps {
            state,
            active_main_doc,
            dark_mode,
            vault: vault.clone(),
            image_ctx: image_ctx.clone(),
            on_swap_to_main: on_swap_to_main.clone(),
            on_popout_window: on_popout_window.clone(),
            on_save_markdown: on_save_markdown.clone(),
          }))
      },
    ))
    .child(when(
      move || state.drag_tab.get().is_some() && !is_narrow.get(),
      move || {
        view()
          .test_id("split-tab-drop-zone")
          .absolute()
          .top(px(8.0))
          .bottom(px(8.0))
          .right(px(8.0))
          .w(move || px((state.content_width.get() * 0.48).max(220.0)))
          .z_index(45)
          .rounded(px(12.0))
          .border_1()
          .border_color(move || {
            let p = palette(dark_mode.get());
            if state.drag_over_right.get() {
              p.accent
            } else {
              p.border_normal
            }
          })
          .bg(move || {
            let p = palette(dark_mode.get());
            if state.drag_over_right.get() {
              p.accent_soft
            } else {
              p.surface_overlay
            }
          })
          .items_center()
          .justify_center()
          .pointer_events(PointerEvents::None)
          .child(
            text(move || {
              let title = state
                .drag_tab
                .get()
                .map(|(_, t)| {
                  if t.trim().is_empty() {
                    t!("新页面").to_string()
                  } else {
                    t
                  }
                })
                .unwrap_or_default();
              if state.drag_over_right.get() {
                tf!(
                  "◫ 松手在右侧分屏打开「{title}」",
                  "◫ Drop to open “{title}” in the right split"
                )
              } else {
                tf!(
                  "拖到此处在右侧分屏打开「{title}」",
                  "Drag here to open “{title}” in the right split"
                )
              }
            })
            .text_size(px(14.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || {
              let p = palette(dark_mode.get());
              if state.drag_over_right.get() {
                p.accent
              } else {
                p.text_muted
              }
            }),
          )
      },
    ))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn split_ratio_clamps_and_drags_predictably() {
    assert_eq!(clamp_split_ratio(f32::NAN), SPLIT_RATIO_DEFAULT);
    assert_eq!(clamp_split_ratio(0.05), SPLIT_RATIO_MIN);
    assert_eq!(clamp_split_ratio(0.95), SPLIT_RATIO_MAX);
    assert!((split_ratio_from_drag(0.5, 100.0, 1000.0) - 0.6).abs() < 1e-4);
    assert_eq!(split_ratio_from_drag(0.5, -500.0, 1000.0), SPLIT_RATIO_MIN);
  }

  #[test]
  fn split_drop_zone_and_todo_toggle_roundtrip() {
    assert!(!is_pointer_in_split_drop_zone(
      400.0,
      200.0,
      (280.0, 34.0),
      1000.0
    ));
    assert!(is_pointer_in_split_drop_zone(
      800.0,
      200.0,
      (280.0, 34.0),
      1000.0
    ));
    assert!(!is_local_point_in_split_drop_zone(200.0, 100.0, 1000.0));
    assert!(is_local_point_in_split_drop_zone(600.0, 100.0, 1000.0));
    let payload_id = Uuid::new_v4();
    let dv = DragValue::new(TabDragPayload {
      doc_id: payload_id,
      title: "分屏页".to_string(),
    });
    let extracted = dv
      .downcast_ref::<TabDragPayload>()
      .expect("typed TabDragPayload round-trip");
    assert_eq!(extracted.doc_id, payload_id);
    assert_eq!(extracted.title, "分屏页");

    let md = "# 计划\n\n- [ ] 写单测\n- [x] 写代码\n";
    let toggled = toggle_todo_block_in_markdown(md, 1).expect("todo block toggled");
    assert!(toggled.contains("[x] 写单测"));
    let toggled_back = toggle_todo_block_in_markdown(&toggled, 1).expect("todo toggled back");
    assert!(toggled_back.contains("[ ] 写单测"));
    assert!(toggle_todo_block_in_markdown(md, 0).is_none());
  }
}
