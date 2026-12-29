//! Feishu-Board-inspired infinite whiteboard, mind map, and flowchart editor backed
//! directly by `mica_board::BoardSession` and rendered via `nsh_core::canvas::Painter`.
//!
//! Layout & chrome parity (`board_editor_screen.dart` / `board_chrome.dart` / `board_painter.dart`):
//! - 50px top bar: editable title, Undo/Redo, Auto Layout, Import (draw.io/JSON & Markdown outline),
//!   Export (SVG / Markdown / JSON), node/edge count, primary `#3370FF` Done button.
//! - Left vertical 10-tool dock (`left: 14, top: 64`) with 12-shape & 20-tech-icon flyouts.
//! - Top-center contextual floating inspector for selected node(s) or edge.
//! - Bottom-right zoom pill (`-`, `{zoom}%`, `+`, `Fit`) & bottom-left shortcut hint pill.
//! - World-anchored inline node editor, edge label modal, Markdown outline import modal,
//!   unified `BoardCommand::KeyDown` + `UiEffect` loop, and 3-way semantic merge helper.

use crate::i18n::{t, text, tf, ui};
use std::{
  cell::RefCell,
  collections::{HashMap, HashSet},
  f32::consts::{PI, TAU},
  rc::Rc,
};

use mica_board::{
  BoardCommand, BoardEdge, BoardNode, BoardPatch, BoardSession, BoardSnapshot, BoardSvgTheme,
  BoardTool, PendingConnector, SnapGuide, UiEffect,
  session::{BOARD_SHAPES, BOARD_TECH_ICONS, GestureState},
  tech_icon_svg_inner,
};
use nsh_base::{button, input};
#[cfg(not(target_arch = "wasm32"))]
use nsh_core::file_dialog::{FileFilter, SaveDialog};
use nsh_core::{
  canvas::{CanvasTextAlign, CanvasTextBaseline, LineCap, LineJoin},
  color::Rgba,
  element::{ImageSrc, KeyOptions, Svg, on_key_with, set_clipboard_text, svg},
  geometry::{point, px, radians, size},
  keymap::When,
  prelude::*,
};

use crate::{atomic_blocks::board_svg_theme, mica_icons};

// ============================================================================
// Exact Feishu-Inspired Palette (`BoardColors` from `board_models.dart`)
// ============================================================================

const fn rgb_const(hex: u32) -> Rgba {
  rgba_const(hex, 1.0)
}
const fn rgba_const(hex: u32, a: f32) -> Rgba {
  Rgba {
    r: ((hex >> 16) & 0xff) as f32 / 255.0,
    g: ((hex >> 8) & 0xff) as f32 / 255.0,
    b: (hex & 0xff) as f32 / 255.0,
    a,
  }
}

mod bc {
  use super::{Rgba, rgb_const, rgba_const};

  pub const BRAND: Rgba = rgb_const(0x3370FF);
  pub const BRAND_WASH_LIGHT: Rgba = rgba_const(0x2383E2, 0.14);
  pub const BRAND_WASH_DARK: Rgba = rgba_const(0x3B82F6, 0.22);
  pub const BRAND_MARQUEE: Rgba = rgba_const(0x2383E2, 0.10);
  pub const GUIDE: Rgba = rgba_const(0x3370FF, 0.65);
  pub const DANGER: Rgba = rgb_const(0xCF222E);
  pub const INK_LIGHT: Rgba = rgb_const(0x1F2329);
  pub const INK_DARK: Rgba = rgb_const(0xE6E9EF);
  pub const MUTED_LIGHT: Rgba = rgb_const(0x646A73);
  pub const MUTED_DARK: Rgba = rgb_const(0x9CA3AF);
  pub const BORDER_LIGHT: Rgba = rgb_const(0xE5E7EB);
  pub const BORDER_DARK: Rgba = rgb_const(0x343944);
  pub const DOT_LIGHT: Rgba = rgb_const(0xD5DBE3);
  pub const DOT_DARK: Rgba = rgb_const(0x343944);
  pub const CANVAS_LIGHT: Rgba = rgb_const(0xF7F8FA);
  pub const CANVAS_DARK: Rgba = rgb_const(0x16191E);
  pub const PANEL_LIGHT: Rgba = rgb_const(0xFFFFFF);
  pub const PANEL_DARK: Rgba = rgb_const(0x1F2329);
  pub const CHIP_LIGHT: Rgba = rgb_const(0xF0F2F5);
  pub const CHIP_DARK: Rgba = rgb_const(0x2A2F38);
  pub const SURFACE_DARK: Rgba = rgb_const(0x252830);
  pub const DEFAULT_STROKE: Rgba = rgb_const(0x8C959F);

  pub fn canvas(d: bool) -> Rgba {
    if let Some(color) = crate::extension_themes::role_rgba(d, "surface") {
      return color;
    }
    if d { CANVAS_DARK } else { CANVAS_LIGHT }
  }
  pub fn panel(d: bool) -> Rgba {
    if let Some(color) = crate::extension_themes::role_rgba(d, "sidebar") {
      return color;
    }
    if d { PANEL_DARK } else { PANEL_LIGHT }
  }
  pub fn border(d: bool) -> Rgba {
    if let Some(color) = crate::extension_themes::role_rgba(d, "border") {
      return color;
    }
    if d { BORDER_DARK } else { BORDER_LIGHT }
  }
  pub fn ink(d: bool) -> Rgba {
    if let Some(color) = crate::extension_themes::role_rgba(d, "text") {
      return color;
    }
    if d { INK_DARK } else { INK_LIGHT }
  }
  pub fn muted(d: bool) -> Rgba {
    if let Some(color) = crate::extension_themes::role_rgba(d, "text_muted") {
      return color;
    }
    if d { MUTED_DARK } else { MUTED_LIGHT }
  }
  pub fn chip(d: bool) -> Rgba {
    if d { CHIP_DARK } else { CHIP_LIGHT }
  }
  pub fn icon_hex(d: bool) -> &'static str {
    if d { "#D0D5DD" } else { "#374151" }
  }
  pub fn brand_wash(d: bool) -> Rgba {
    if d { BRAND_WASH_DARK } else { BRAND_WASH_LIGHT }
  }
}

const FILL_SWATCHES: &[(&str, &str, Rgba)] = &[
  ("#FFFFFF", "board-fill-white", rgb_const(0xFFFFFF)),
  ("#E8F3FF", "board-fill-blue", rgb_const(0xE8F3FF)),
  ("#EDF7ED", "board-fill-green", rgb_const(0xEDF7ED)),
  ("#FFF7CC", "board-fill-yellow", rgb_const(0xFFF7CC)),
  ("#FFF7E6", "board-fill-orange", rgb_const(0xFFF7E6)),
  ("#F5F0FF", "board-fill-purple", rgb_const(0xF5F0FF)),
  ("#FFF0F0", "board-fill-red", rgb_const(0xFFF0F0)),
  ("#E6F7F7", "board-fill-teal", rgb_const(0xE6F7F7)),
];

const STROKE_SWATCHES: &[(&str, &str, Rgba)] = &[
  ("#646A73", "board-stroke-gray", rgb_const(0x646A73)),
  ("#3370FF", "board-stroke-blue", rgb_const(0x3370FF)),
  ("#2DA44E", "board-stroke-green", rgb_const(0x2DA44E)),
  ("#D9822B", "board-stroke-orange", rgb_const(0xD9822B)),
  ("#8250DF", "board-stroke-purple", rgb_const(0x8250DF)),
  ("#CF222E", "board-stroke-red", rgb_const(0xCF222E)),
];

const DEFAULT_MD_OUTLINE: &str =
  "# 中心主题\n- 核心模块\n  - 数据模型\n  - 渲染引擎\n- 交付验收\n  - 自动化测试\n";

// ============================================================================
// Public 3-Way Merge Helpers & View Entry Points
// ============================================================================

/// Apply a 3-way semantic merge between `base_json`, the current `session`
/// state, and `remote_json`. Returns `true` if the session snapshot changed.
pub fn merge_session_with_remote(
  session: &mut BoardSession,
  base_json: &str,
  remote_json: &str,
) -> bool {
  let local_json = session.export_compact_json();
  let merged_json = mica_board::merge_board_json(base_json, &local_json, remote_json);
  if merged_json == local_json {
    return false;
  }
  if let Ok(snapshot) = BoardSnapshot::parse_json(&merged_json) {
    session.dispatch(BoardCommand::ReplaceSnapshot {
      snapshot,
      record_undo: false,
    });
    return true;
  }
  false
}

/// Full Feishu-style whiteboard view accepting external `rev`, a JSON
/// persistence callback, and an optional `on_close` callback (invoked by
/// `#3370FF` `完成` and idle `Escape`).
pub fn board_view_with_rev_and_close(
  session: Rc<RefCell<BoardSession>>,
  rev: Signal<u64>,
  dark_mode: Signal<bool>,
  on_persist_board: Rc<dyn Fn(String)>,
  on_close: Option<Rc<dyn Fn()>>,
) -> impl IntoElement {
  let (
    initial_title,
    initial_mode,
    initial_tool,
    initial_undo,
    initial_redo,
    initial_counts,
    initial_zoom,
    initial_insp,
  ) = {
    let s = session.borrow();
    let snap = s.snapshot();
    (
      snap.title.clone(),
      snap.mode.clone(),
      s.tool(),
      s.can_undo(),
      s.can_redo(),
      (snap.nodes.len(), snap.edges.len()),
      (s.zoom() * 100.0).round() as i32,
      compute_inspector_state(&s, false),
    )
  };
  let ctx = BoardCtx {
    owner: Owner::current(),
    session,
    rev,
    dark_mode,
    tool_sig: signal(initial_tool),
    board_mode_sig: signal(initial_mode),
    can_undo_sig: signal(initial_undo),
    can_redo_sig: signal(initial_redo),
    counts_sig: signal(initial_counts),
    zoom_pct_sig: signal(initial_zoom),
    inspector_state: signal(initial_insp),
    title_draft: signal(initial_title),
    editing_node_id: signal(None),
    editing_draft: signal(String::new()),
    editing_edge_id: signal(None),
    editing_edge_draft: signal(String::new()),
    show_shape_panel: signal(false),
    show_icon_panel: signal(false),
    show_import_menu: signal(false),
    show_export_menu: signal(false),
    show_md_import_modal: signal(false),
    md_import_draft: signal(t!(DEFAULT_MD_OUTLINE).to_string()),
    active_shape_kind: signal("rounded".to_string()),
    active_icon_id: signal("server".to_string()),
    toast_host: use_context::<crate::toast::ToastHost>(),
    last_svg_bytes: signal(0),
    viewport_size: signal((1040.0, 680.0)),
    did_initial_fit: signal(false),
    space_held: signal(false),
    last_move_ms: Rc::new(std::cell::Cell::new(0)),
    #[cfg(not(target_arch = "wasm32"))]
    mounted_at: std::time::Instant::now(),
    on_persist: on_persist_board,
    on_close,
  };

  register_board_shortcuts(&ctx);

  let (space_down, space_up) = (ctx.space_held, ctx.space_held);
  let (c_paint, c_layout, c_pdown) = (ctx.clone(), ctx.clone(), ctx.clone());
  let (c_pmove, c_pup, c_root_up, c_wheel) = (ctx.clone(), ctx.clone(), ctx.clone(), ctx.clone());
  let (c_inline_cond, c_inline_body, c_insp) = (ctx.clone(), ctx.clone(), ctx.clone());
  let (c_edge_cond, c_edge_body) = (ctx.clone(), ctx.clone());
  let (c_md_cond, c_md_body) = (ctx.clone(), ctx.clone());
  let (c_imp_cond, c_imp_body) = (ctx.clone(), ctx.clone());
  let (c_exp_cond, c_exp_body) = (ctx.clone(), ctx.clone());

  view()
    .flex_1()
    .w_full()
    .h_full()
    .relative()
    .overflow_hidden()
    .bg(move || bc::canvas(dark_mode.get()))
    .on_mouse_up(move |_: &MouseEvent| c_root_up.finish_gesture_if_active())
    .on_key_down(move |ev: &KeyEvent| {
      if ev.is_composing {
        return;
      }
      if ev.key == " " || ev.code == "Space" {
        space_down.set(true);
      }
    })
    .on_key_up(move |ev: &KeyEvent| {
      if ev.key == " " || ev.code == "Space" {
        space_up.set(false);
      }
    })
    .child(build_top_bar(&ctx))
    .child(
      view()
        .flex_1()
        .w_full()
        .relative()
        .overflow_hidden()
        .child(
          canvas(move || {
            c_paint.rev.get();
            paint_board(
              &c_paint.session.borrow(),
              c_paint.dark_mode.get(),
              c_paint.viewport_size.get(),
            )
          })
          .test_id("board-canvas")
          .focusable(false)
          .on_layout(move |b: &Bounds<Points>| {
            if !c_layout.owner.is_live() {
              return;
            }
            let w = f32::from(b.size.width).max(320.0);
            let h = f32::from(b.size.height).max(240.0);
            let (pw, ph) = c_layout.viewport_size.get_untracked();
            if (pw - w).abs() > 1.0 || (ph - h).abs() > 1.0 {
              c_layout.viewport_size.set((w, h));
              c_layout
                .session
                .borrow_mut()
                .dispatch(BoardCommand::SetViewportSize {
                  width: w as f64,
                  height: h as f64,
                });
            }
            if !c_layout.did_initial_fit.get_untracked() && w > 80.0 && h > 80.0 {
              c_layout.did_initial_fit.set(true);
              c_layout.dispatch_and_handle(BoardCommand::FitToContent {
                viewport: Some([w as f64, h as f64]),
              });
            }
          })
          .on_press_down(move |ev: &PressEvent| {
            if !c_pdown.owner.is_live() {
              return;
            }
            c_pdown.close_popups();
            let patch = c_pdown.dispatch_and_handle(BoardCommand::PointerDown {
              screen_x: f32::from(ev.position.x) as f64,
              screen_y: f32::from(ev.position.y) as f64,
              button: 0,
              shift: ev.modifiers.shift,
              alt: ev.modifiers.alt,
              space: c_pdown.space_held.get_untracked(),
              read_only: false,
              timestamp_ms: Some(c_pdown.now_ms()),
            });
            if ev.clicks >= 2 && patch.ui_effects.is_empty() {
              let (sel_node, sel_edge) = {
                let s = c_pdown.session.borrow();
                (
                  s.selected_node_ids().first().cloned(),
                  s.selected_edge_id().map(str::to_owned),
                )
              };
              if let Some(nid) = sel_node {
                c_pdown.dispatch_and_handle(BoardCommand::StartEditingNode { node_id: nid });
              } else if let Some(eid) = sel_edge {
                let lbl = c_pdown
                  .session
                  .borrow()
                  .snapshot()
                  .edges
                  .iter()
                  .find(|e| e.id == eid)
                  .map(|e| e.label.clone())
                  .unwrap_or_default();
                c_pdown.finish_gesture_if_active();
                c_pdown.editing_edge_draft.set(lbl);
                c_pdown.editing_edge_id.set(Some(eid));
                c_pdown.sync_chrome();
              }
            }
          })
          .on_mouse_move(move |ev: &MouseEvent| {
            if !c_pmove.owner.is_live() {
              return;
            }
            let (sx, sy) = (
              f32::from(ev.position.x) as f64,
              f32::from(ev.position.y) as f64,
            );
            if let Some(btn) = ev.pressed_button {
              let is_idle = matches!(c_pmove.session.borrow().gesture(), GestureState::Idle);
              if is_idle {
                if btn == MouseButton::Middle {
                  c_pmove.dispatch_and_handle(BoardCommand::PointerDown {
                    screen_x: sx,
                    screen_y: sy,
                    button: 1,
                    shift: ev.modifiers.shift,
                    alt: ev.modifiers.alt,
                    space: false,
                    read_only: false,
                    timestamp_ms: None,
                  });
                }
                return;
              }
              let now = c_pmove.now_ms();
              let prev = c_pmove.last_move_ms.get();
              if now > prev && now - prev < 8 {
                return;
              }
              c_pmove.last_move_ms.set(now);
              let changed = {
                let mut s = c_pmove.session.borrow_mut();
                let before = s.active_rev();
                s.dispatch(BoardCommand::PointerMove {
                  screen_x: sx,
                  screen_y: sy,
                  alt: ev.modifiers.alt,
                });
                s.active_rev() != before
              };
              if changed {
                c_pmove.bump();
              }
            } else {
              // Auto-recover if mouse button was released outside window or over a floating overlay.
              c_pmove.finish_gesture_if_active();
              let changed = {
                let mut s = c_pmove.session.borrow_mut();
                let before = s.active_rev();
                s.dispatch(BoardCommand::PointerHover {
                  screen_x: sx,
                  screen_y: sy,
                });
                s.active_rev() != before
              };
              if changed {
                c_pmove.bump();
              }
            }
          })
          .on_mouse_up(move |ev: &MouseEvent| {
            if !c_pup.owner.is_live() {
              return;
            }
            let active = !matches!(c_pup.session.borrow().gesture(), GestureState::Idle);
            if active {
              c_pup
                .session
                .borrow_mut()
                .dispatch(BoardCommand::PointerMove {
                  screen_x: f32::from(ev.position.x) as f64,
                  screen_y: f32::from(ev.position.y) as f64,
                  alt: ev.modifiers.alt,
                });
              c_pup.dispatch_and_handle(BoardCommand::PointerUp);
            }
          })
          .on_wheel(move |ev: &WheelEvent| {
            if !c_wheel.owner.is_live() {
              return;
            }
            let dy = match ev.delta {
              WheelDelta::Points(pt) => f32::from(pt.y),
              WheelDelta::Lines(pt) => pt.y * 24.0,
            };
            c_wheel.dispatch_and_handle(BoardCommand::WheelZoom {
              factor: if dy < 0.0 { 1.12 } else { 1.0 / 1.12 },
              focal_screen_x: f32::from(ev.position.x) as f64,
              focal_screen_y: f32::from(ev.position.y) as f64,
            });
          })
          .flex_1()
          .w_full()
          .h_full(),
        )
        .child(build_left_dock(&ctx))
        .child(dynamic(move || {
          let Some(state) = c_insp.inspector_state.get() else {
            return view().into_element();
          };
          let dark = c_insp.dark_mode.get();
          build_contextual_inspector_for(&c_insp, &state, dark).into_element()
        }))
        .child(dynamic(move || {
          let Some(edit_id) = c_inline_cond.editing_node_id.get() else {
            return view().into_element();
          };
          build_world_inline_editor(&c_inline_body, edit_id).into_element()
        }))
        .child(build_zoom_pill(&ctx))
        .child(build_shortcut_hint_pill(dark_mode)),
    )
    .child(when(
      move || c_imp_cond.show_import_menu.get(),
      move || build_import_menu(&c_imp_body),
    ))
    .child(when(
      move || c_exp_cond.show_export_menu.get(),
      move || build_export_menu(&c_exp_body),
    ))
    .child(when(
      move || c_edge_cond.editing_edge_id.get().is_some(),
      move || build_edge_label_modal(&c_edge_body),
    ))
    .child(when(
      move || c_md_cond.show_md_import_modal.get(),
      move || build_md_import_modal(&c_md_body),
    ))
}

// ============================================================================
// Board Context & Unified Command + UiEffect Loop
// ============================================================================

#[derive(Clone, PartialEq)]
enum InspectorState {
  Node {
    is_icon: bool,
    fill: String,
    stroke: String,
    dashed: bool,
    font_size_tenths: i32,
  },
  Edge {
    edge_id: String,
    routing: String,
    stroke: String,
    dashed: bool,
    arrow_end: String,
    label: String,
  },
}

fn compute_inspector_state(s: &BoardSession, editing_any: bool) -> Option<InspectorState> {
  if editing_any {
    return None;
  }
  let busy = matches!(
    s.gesture(),
    GestureState::Drag(_)
      | GestureState::Resize(_)
      | GestureState::Connector(_)
      | GestureState::Marquee(_)
  );
  if busy {
    return None;
  }
  if let Some(first) = s
    .selected_node_ids()
    .first()
    .and_then(|id| s.node_by_id(id))
  {
    return Some(InspectorState::Node {
      is_icon: first.kind == "icon_card",
      fill: first.style.fill.clone(),
      stroke: first.style.stroke.clone(),
      dashed: first.style.dashed,
      font_size_tenths: (first.style.font_size * 10.0).round() as i32,
    });
  }
  if let Some(eid) = s.selected_edge_id()
    && let Some(edge) = s.snapshot().edges.iter().find(|e| e.id == eid)
  {
    return Some(InspectorState::Edge {
      edge_id: edge.id.clone(),
      routing: edge.routing.clone(),
      stroke: edge.style.stroke.clone(),
      dashed: edge.style.dashed,
      arrow_end: edge.arrow_end.clone(),
      label: edge.label.clone(),
    });
  }
  None
}

#[derive(Clone)]
struct BoardCtx {
  owner: Owner,
  session: Rc<RefCell<BoardSession>>,
  rev: Signal<u64>,
  dark_mode: Signal<bool>,
  tool_sig: Signal<BoardTool>,
  board_mode_sig: Signal<String>,
  can_undo_sig: Signal<bool>,
  can_redo_sig: Signal<bool>,
  counts_sig: Signal<(usize, usize)>,
  zoom_pct_sig: Signal<i32>,
  inspector_state: Signal<Option<InspectorState>>,
  title_draft: Signal<String>,
  editing_node_id: Signal<Option<String>>,
  editing_draft: Signal<String>,
  editing_edge_id: Signal<Option<String>>,
  editing_edge_draft: Signal<String>,
  show_shape_panel: Signal<bool>,
  show_icon_panel: Signal<bool>,
  show_import_menu: Signal<bool>,
  show_export_menu: Signal<bool>,
  show_md_import_modal: Signal<bool>,
  md_import_draft: Signal<String>,
  active_shape_kind: Signal<String>,
  active_icon_id: Signal<String>,
  toast_host: Option<crate::toast::ToastHost>,
  last_svg_bytes: Signal<usize>,
  viewport_size: Signal<(f32, f32)>,
  did_initial_fit: Signal<bool>,
  space_held: Signal<bool>,
  last_move_ms: Rc<std::cell::Cell<u64>>,
  #[cfg(not(target_arch = "wasm32"))]
  mounted_at: std::time::Instant,
  on_persist: Rc<dyn Fn(String)>,
  on_close: Option<Rc<dyn Fn()>>,
}

impl BoardCtx {
  fn bump(&self) {
    if !self.owner.is_live() {
      return;
    }
    self.rev.set(self.rev.get_untracked() + 1);
  }

  fn sync_chrome(&self) {
    if !self.owner.is_live() {
      return;
    }
    let editing_any = self.editing_node_id.get_untracked().is_some()
      || self.editing_edge_id.get_untracked().is_some();
    let (tool, mode, can_undo, can_redo, counts, zoom_pct, insp) = {
      let s = self.session.borrow();
      let snap = s.snapshot();
      (
        s.tool(),
        snap.mode.clone(),
        s.can_undo(),
        s.can_redo(),
        (snap.nodes.len(), snap.edges.len()),
        (s.zoom() * 100.0).round() as i32,
        compute_inspector_state(&s, editing_any),
      )
    };
    if self.tool_sig.get_untracked() != tool {
      self.tool_sig.set(tool);
    }
    if self.board_mode_sig.get_untracked() != mode {
      self.board_mode_sig.set(mode);
    }
    if self.can_undo_sig.get_untracked() != can_undo {
      self.can_undo_sig.set(can_undo);
    }
    if self.can_redo_sig.get_untracked() != can_redo {
      self.can_redo_sig.set(can_redo);
    }
    if self.counts_sig.get_untracked() != counts {
      self.counts_sig.set(counts);
    }
    if self.zoom_pct_sig.get_untracked() != zoom_pct {
      self.zoom_pct_sig.set(zoom_pct);
    }
    if self.inspector_state.get_untracked() != insp {
      self.inspector_state.set(insp);
    }
  }

  fn finish_gesture_if_active(&self) {
    if !self.owner.is_live() {
      return;
    }
    let active = !matches!(self.session.borrow().gesture(), GestureState::Idle);
    if active {
      self.dispatch_and_handle(BoardCommand::PointerUp);
    }
  }

  fn now_ms(&self) -> u64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
      self.mounted_at.elapsed().as_millis() as u64
    }
    #[cfg(target_arch = "wasm32")]
    {
      0
    }
  }

  fn close_popups(&self) {
    for sig in [
      self.show_shape_panel,
      self.show_icon_panel,
      self.show_import_menu,
      self.show_export_menu,
    ] {
      if sig.get_untracked() {
        sig.set(false);
      }
    }
  }

  fn show_toast(&self, msg: impl Into<String>) {
    if let Some(host) = self.toast_host {
      host.show(msg);
    }
  }

  /// Single unified entry point for all `BoardCommand` dispatches and `UiEffect`s.
  fn dispatch_and_handle(&self, cmd: BoardCommand) -> BoardPatch {
    let (patch, next_json) = {
      let mut s = self.session.borrow_mut();
      let patch = s.dispatch(cmd);
      let json = patch.snapshot_changed.then(|| s.export_compact_json());
      (patch, json)
    };
    if !self.owner.is_live() {
      return patch;
    }

    let was_editing = self.editing_node_id.get_untracked().is_some();
    let overlay_edit = patch.active_overlay.editing_node_id.clone();
    let mut persist_json = next_json;
    if overlay_edit != self.editing_node_id.get_untracked() {
      if let Some(ref nid) = overlay_edit {
        let txt = self
          .session
          .borrow()
          .node_by_id(nid)
          .map(|n| n.text.clone())
          .unwrap_or_default();
        self.editing_draft.set(txt);
      } else if was_editing && persist_json.is_none() {
        persist_json = Some(self.session.borrow().export_compact_json());
      }
      self.editing_node_id.set(overlay_edit);
    }
    if self.title_draft.get_untracked() != patch.active_overlay.title {
      self.title_draft.set(patch.active_overlay.title.clone());
    }
    if self.active_shape_kind.get_untracked() != patch.active_overlay.active_shape_kind {
      self
        .active_shape_kind
        .set(patch.active_overlay.active_shape_kind.clone());
    }
    if self.active_icon_id.get_untracked() != patch.active_overlay.active_icon_id {
      self
        .active_icon_id
        .set(patch.active_overlay.active_icon_id.clone());
    }

    for eff in &patch.ui_effects {
      match eff {
        UiEffect::StartInlineEdit { node_id, text } => {
          self.editing_draft.set(text.clone());
          self.editing_node_id.set(Some(node_id.clone()));
          self.editing_edge_id.set(None);
        }
        UiEffect::PromptEdgeLabel {
          edge_id,
          current_label,
        } => {
          self.editing_edge_draft.set(current_label.clone());
          self.editing_edge_id.set(Some(edge_id.clone()));
          self.editing_node_id.set(None);
        }
        UiEffect::CloseEditor => self.close_and_save(),
      }
    }

    self.sync_chrome();
    self.bump();
    if let Some(json) = persist_json {
      (self.on_persist)(json);
    }
    patch
  }

  fn style_nodes(
    &self,
    fill: Option<&str>,
    stroke: Option<&str>,
    dashed: Option<bool>,
    font_size: Option<f64>,
  ) {
    self.dispatch_and_handle(BoardCommand::UpdateSelectedNodesStyle {
      fill: fill.map(str::to_string),
      stroke: stroke.map(str::to_string),
      dashed,
      font_size,
      text_color: None,
      align: None,
      kind: None,
    });
  }

  fn style_edge(
    &self,
    routing: Option<&str>,
    stroke: Option<&str>,
    dashed: Option<bool>,
    arrow_end: Option<&str>,
  ) {
    self.dispatch_and_handle(BoardCommand::UpdateSelectedEdge {
      routing: routing.map(str::to_string),
      stroke: stroke.map(str::to_string),
      dashed,
      arrow_end: arrow_end.map(str::to_string),
      arrow_start: None,
    });
  }

  fn has_modal_or_edit_open(&self) -> bool {
    self.editing_node_id.get_untracked().is_some()
      || self.editing_edge_id.get_untracked().is_some()
      || self.show_md_import_modal.get_untracked()
  }

  fn add_node_in_view(&self, kind: &str, prefix: &str, fill: Option<&str>, stroke: Option<&str>) {
    let (vw, vh) = self.viewport_size.get_untracked();
    let (wx, wy, count) = {
      let s = self.session.borrow();
      let count = s.snapshot().nodes.len();
      let center = s.screen_to_world([(vw as f64) * 0.48, (vh as f64) * 0.45]);
      (
        (center[0] + ((count % 4) as f64 - 1.5) * 185.0).max(-2000.0),
        (center[1] + (((count / 4) % 3) as f64 - 1.0) * 115.0).max(-2000.0),
        count,
      )
    };
    self.dispatch_and_handle(BoardCommand::AddNode {
      world_x: wx,
      world_y: wy,
      kind: kind.to_string(),
      icon: None,
      text: Some(format!("{prefix} {}", count + 1)),
      width: None,
      height: None,
      fill: fill.map(str::to_string),
      stroke: stroke.map(str::to_string),
      start_editing: false,
    });
  }

  fn add_mind_child(&self, start_editing: bool) {
    let pid = {
      let s = self.session.borrow();
      s.selected_node_ids()
        .first()
        .cloned()
        .or_else(|| s.snapshot().nodes.first().map(|n| n.id.clone()))
    };
    if let Some(parent_id) = pid {
      self.dispatch_and_handle(BoardCommand::AddMindChild {
        parent_id,
        start_editing,
      });
    }
  }

  fn add_mind_sibling(&self, start_editing: bool) {
    let nid = {
      let s = self.session.borrow();
      s.selected_node_ids()
        .first()
        .cloned()
        .or_else(|| s.snapshot().nodes.first().map(|n| n.id.clone()))
    };
    if let Some(node_id) = nid {
      self.dispatch_and_handle(BoardCommand::AddMindSibling {
        node_id,
        start_editing,
      });
    }
  }

  fn start_editing_selected(&self) {
    let target = {
      let s = self.session.borrow();
      s.selected_node_ids()
        .first()
        .cloned()
        .or_else(|| s.snapshot().nodes.first().map(|n| n.id.clone()))
    };
    if let Some(node_id) = target {
      self.dispatch_and_handle(BoardCommand::StartEditingNode { node_id });
    }
  }

  fn finish_editing(&self) {
    if self.editing_node_id.get_untracked().is_none() {
      return;
    }
    let json = {
      let mut s = self.session.borrow_mut();
      s.dispatch(BoardCommand::FinishEditing);
      s.export_compact_json()
    };
    self.editing_node_id.set(None);
    self.sync_chrome();
    self.bump();
    (self.on_persist)(json);
  }

  fn zoom_by(&self, factor: f64) {
    let (vw, vh) = self.viewport_size.get_untracked();
    self.dispatch_and_handle(BoardCommand::WheelZoom {
      factor,
      focal_screen_x: (vw as f64) * 0.5,
      focal_screen_y: (vh as f64) * 0.5,
    });
  }

  fn reset_zoom(&self) {
    let pan = self.session.borrow().pan();
    self.dispatch_and_handle(BoardCommand::SetViewport {
      zoom: 1.0,
      pan,
      viewport: None,
    });
  }

  fn fit_to_content(&self) {
    let (vw, vh) = self.viewport_size.get_untracked();
    self.dispatch_and_handle(BoardCommand::FitToContent {
      viewport: Some([vw.max(320.0) as f64, vh.max(240.0) as f64]),
    });
  }

  fn close_and_save(&self) {
    self.close_popups();
    self.finish_editing();
    let title = self.title_draft.get_untracked();
    let json = {
      let mut s = self.session.borrow_mut();
      s.dispatch(BoardCommand::SetTitle { title });
      s.export_compact_json()
    };
    (self.on_persist)(json);
    if let Some(ref cb) = self.on_close {
      cb();
    }
  }

  fn save_text_with_fallback(
    &self,
    file_name: String,
    filter_name: &'static str,
    ext: &'static str,
    dialog_title: &'static str,
    content: String,
    label: &'static str,
  ) {
    let (ctx, label, dialog_title) = (self.clone(), t!(label), t!(dialog_title));
    spawn(async move {
      #[cfg(target_arch = "wasm32")]
      {
        let _ = (filter_name, dialog_title);
        let mime = crate::transfer::infer_mime_type(&file_name, &[ext]);
        match crate::web_runtime::web_download_bytes(&file_name, mime, content.as_bytes()) {
          Ok(()) => ctx.show_toast(tf!(
            "已下载 {label}：{file_name}",
            "Downloaded {label}: {file_name}"
          )),
          Err(_) => {
            drop(set_clipboard_text(content));
            ctx.show_toast(tf!("已复制 {label} 到剪贴板", "{label} copied"));
          }
        }
      }
      #[cfg(not(target_arch = "wasm32"))]
      {
        let answer = pick_save_path(
          SaveDialog::new()
            .file_name(file_name)
            .filter(FileFilter::new(filter_name, [ext]))
            .title(dialog_title),
        )
        .await;
        match answer {
          Ok(Some(path)) => match std::fs::write(&path, content.as_bytes()) {
            Ok(()) => ctx.show_toast(tf!(
              "已导出 {label}：{}",
              "Exported {label}: {}",
              path.display()
            )),
            Err(e) => {
              drop(set_clipboard_text(content));
              ctx.show_toast(tf!(
                "写入失败 ({e})，已复制 {label} 到剪贴板",
                "Could not write the file ({e}). {label} was copied instead"
              ));
            }
          },
          Ok(None) => {}
          Err(_) => {
            drop(set_clipboard_text(content));
            ctx.show_toast(tf!("已复制 {label} 到剪贴板", "{label} copied"));
          }
        }
      }
    });
  }

  fn export_svg(&self) {
    self.close_popups();
    let svg_theme: BoardSvgTheme = board_svg_theme(self.dark_mode.get_untracked());
    let (markup, title) = {
      let s = self.session.borrow();
      (
        mica_board::render_board_svg_with_source(s.snapshot(), Some(&svg_theme)),
        s.snapshot().title.clone(),
      )
    };
    self.last_svg_bytes.set(markup.len());
    self.save_text_with_fallback(
      format!("{}.svg", sanitize_filename(&title)),
      "SVG Vector",
      "svg",
      "导出高清矢量 SVG",
      markup,
      "SVG",
    );
  }

  fn export_markdown_outline(&self) {
    self.close_popups();
    let md = mica_board::mindmap_to_markdown(self.session.borrow().snapshot());
    if md.trim().is_empty() {
      self.show_toast(t!("没有可导出的节点文本"));
      return;
    }
    drop(set_clipboard_text(md));
    self.show_toast(t!("已复制 Markdown 大纲到剪贴板"));
  }

  fn export_json(&self) {
    self.close_popups();
    let (json, title) = {
      let s = self.session.borrow();
      (s.export_compact_json(), s.snapshot().title.clone())
    };
    self.save_text_with_fallback(
      format!("{}.mica-board.json", sanitize_filename(&title)),
      "Mica Board JSON",
      "json",
      "导出 .mica-board.json",
      json,
      "JSON",
    );
  }

  fn import_drawio_or_json(&self) {
    self.close_popups();
    let ctx = self.clone();
    spawn(async move {
      let picked = match crate::transfer::pick_import_file_bytes(
        "draw.io / Mica Board",
        &["drawio", "xml", "svg", "png", "json"],
        false,
      )
      .await
      {
        Ok(files) => files,
        Err(err) => {
          ctx.show_toast(err);
          return;
        }
      };
      let Some(file) = picked.into_iter().next() else {
        return;
      };
      let is_json = file
        .name
        .rsplit('.')
        .next()
        .filter(|_| file.name.contains('.'))
        .is_some_and(|e| e.eq_ignore_ascii_case("json"));
      let imported = if is_json {
        String::from_utf8(file.bytes)
          .ok()
          .and_then(|s| BoardSnapshot::parse_json(&s).ok())
          .ok_or_else(|| t!("JSON 格式无法识别为 Mica 画板").to_string())
      } else if let Some(snap) = mica_board::extract_board_snapshot_from_svg(&file.bytes) {
        Ok(snap)
      } else {
        mica_board::import_drawio_bytes(&file.bytes)
          .map_err(|e| tf!("导入 draw.io 失败：{e}", "Could not import draw.io: {e}"))
      };
      match imported {
        Ok(snap) => {
          let (n, e) = (snap.nodes.len(), snap.edges.len());
          ctx.dispatch_and_handle(BoardCommand::ReplaceSnapshot {
            snapshot: snap,
            record_undo: true,
          });
          ctx.fit_to_content();
          ctx.show_toast(tf!(
            "已导入画板（{n} 个图形，{e} 条连线）",
            "Board imported ({n} shapes, {e} connectors)"
          ));
        }
        Err(msg) => ctx.show_toast(msg),
      }
    });
  }

  fn apply_markdown_outline(&self) {
    let md = self.md_import_draft.get_untracked();
    if md.trim().is_empty() {
      self.show_md_import_modal.set(false);
      return;
    }
    let title = self.session.borrow().snapshot().title.clone();
    let snap = mica_board::markdown_to_mindmap(&md, Some(&title));
    let n = snap.nodes.len();
    self.show_md_import_modal.set(false);
    self.dispatch_and_handle(BoardCommand::ReplaceSnapshot {
      snapshot: snap,
      record_undo: true,
    });
    self.fit_to_content();
    self.show_toast(tf!(
      "已由 Markdown 大纲生成思维导图（{n} 节点）",
      "Mind map created from the outline ({n} nodes)"
    ));
  }
}

fn sanitize_filename(raw: &str) -> String {
  let cleaned: String = raw
    .trim()
    .chars()
    .map(|c| {
      if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
        '_'
      } else {
        c
      }
    })
    .collect();
  if cleaned.is_empty() {
    t!("未命名画板").to_string()
  } else {
    cleaned
  }
}

// ============================================================================
// Keyboard Routing -> `BoardCommand::KeyDown`
// ============================================================================

fn bind_key_cmd(ctx: &BoardCtx, binding: &str, key: &'static str, ctrl_or_meta: bool, shift: bool) {
  let c = ctx.clone();
  on_key_with(
    binding,
    KeyOptions {
      when: When::NotEditing,
      ..KeyOptions::default()
    },
    move |_| {
      if !c.has_modal_or_edit_open() {
        c.dispatch_and_handle(BoardCommand::KeyDown {
          key: key.to_string(),
          ctrl_or_meta,
          shift,
          read_only: false,
        });
      }
    },
  );
}

fn register_board_shortcuts(ctx: &BoardCtx) {
  for (binding, key) in [
    ("v", "v"),
    ("h", "h"),
    ("s", "s"),
    ("t", "t"),
    ("l", "l"),
    ("p", "p"),
    ("f", "f"),
    ("m", "m"),
    ("tab", "tab"),
    ("return", "enter"),
    ("delete", "delete"),
    ("backspace", "backspace"),
  ] {
    bind_key_cmd(ctx, binding, key, false, false);
  }
  for (binding, key, shift) in [
    ("mod+z", "z", false),
    ("shift+mod+z", "z", true),
    ("mod+y", "y", false),
    ("mod+c", "c", false),
    ("mod+v", "v", false),
    ("mod+d", "d", false),
    ("mod+a", "a", false),
  ] {
    bind_key_cmd(ctx, binding, key, true, shift);
  }

  let c_esc = ctx.clone();
  on_key_with(
    "escape",
    KeyOptions {
      when: When::Always,
      pass_through: true,
      ..KeyOptions::default()
    },
    move |_| {
      if c_esc.show_md_import_modal.get_untracked() {
        c_esc.show_md_import_modal.set(false);
        return;
      }
      if c_esc.editing_edge_id.get_untracked().is_some() {
        c_esc.editing_edge_id.set(None);
        c_esc.sync_chrome();
        return;
      }
      if c_esc.show_shape_panel.get_untracked()
        || c_esc.show_icon_panel.get_untracked()
        || c_esc.show_import_menu.get_untracked()
        || c_esc.show_export_menu.get_untracked()
      {
        c_esc.close_popups();
        return;
      }
      c_esc.dispatch_and_handle(BoardCommand::KeyDown {
        key: "escape".into(),
        ctrl_or_meta: false,
        shift: false,
        read_only: false,
      });
    },
  );
}

// ============================================================================
// Shared Chrome Primitives & 50px Top Bar
// ============================================================================

fn floating_panel(dm: Signal<bool>, tid: &'static str, radius: f32) -> View {
  view()
    .test_id(tid)
    .rounded(px(radius))
    .border_1()
    .border_color(move || bc::border(dm.get()))
    .bg(move || bc::panel(dm.get()))
    .shadow_md()
}

fn build_top_bar(ctx: &BoardCtx) -> impl IntoElement {
  let (dm, title_draft) = (ctx.dark_mode, ctx.title_draft);
  let (mode_sig, can_undo_sig, can_redo_sig, counts_sig) = (
    ctx.board_mode_sig,
    ctx.can_undo_sig,
    ctx.can_redo_sig,
    ctx.counts_sig,
  );
  let (c_title_sub, c_undo, c_redo, c_layout) =
    (ctx.clone(), ctx.clone(), ctx.clone(), ctx.clone());
  let (c_imp_btn, c_exp_btn, c_svg_quick, c_done) =
    (ctx.clone(), ctx.clone(), ctx.clone(), ctx.clone());

  view()
    .test_id("board-top-bar")
    .w_full()
    .h(px(50.0))
    .px(px(14.0))
    .flex_row()
    .items_center()
    .gap_2()
    .border_b_1()
    .border_color(move || bc::border(dm.get()))
    .bg(move || bc::panel(dm.get()))
    .child(dynamic(move || {
      let glyph = if mode_sig.get() == "mindmap" {
        ICON_MINDMAP
      } else {
        ICON_DRAW
      };
      dock_svg(19.0, "#3370FF", glyph)
    }))
    .child(
      input()
        .test_id("board-title-input")
        .w(px(220.0))
        .px_2()
        .py_1()
        .rounded(px(6.0))
        .bg(move || bc::panel(dm.get()))
        .text_size(px(14.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(move || bc::ink(dm.get()))
        .placeholder(ui("未命名画板"))
        .value(move || title_draft.get())
        .on_change(move |v: &str| title_draft.set(v.to_owned()))
        .on_submit(move |v: &str| {
          c_title_sub.dispatch_and_handle(BoardCommand::SetTitle {
            title: v.to_owned(),
          });
        }),
    )
    .child(
      button()
        .test_id("board-undo")
        .accessibility_label(ui("撤销 (Ctrl+Z)"))
        .w(px(30.0))
        .h(px(30.0))
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .hover(move |s| s.bg(bc::chip(dm.get_untracked())))
        .on_press(move || {
          c_undo.dispatch_and_handle(BoardCommand::Undo);
        })
        .child(dynamic(move || {
          mica_icons::undo(if can_undo_sig.get() {
            bc::icon_hex(dm.get())
          } else {
            "#9CA3AF"
          })
        })),
    )
    .child(
      button()
        .test_id("board-redo")
        .accessibility_label(ui("重做 (Ctrl+Shift+Z)"))
        .w(px(30.0))
        .h(px(30.0))
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .hover(move |s| s.bg(bc::chip(dm.get_untracked())))
        .on_press(move || {
          c_redo.dispatch_and_handle(BoardCommand::Redo);
        })
        .child(dynamic(move || {
          mica_icons::redo(if can_redo_sig.get() {
            bc::icon_hex(dm.get())
          } else {
            "#9CA3AF"
          })
        })),
    )
    .child(
      button()
        .test_id("board-layout")
        .accessibility_label(ui("整理导图 Auto Layout"))
        .px_2()
        .h(px(30.0))
        .flex_row()
        .items_center()
        .gap_1()
        .rounded(px(6.0))
        .hover(move |s| s.bg(bc::chip(dm.get_untracked())))
        .on_press(move || {
          c_layout.dispatch_and_handle(BoardCommand::LayoutMindmap);
        })
        .child(dock_svg(15.0, "#3370FF", ICON_WAND))
        .child(
          text("Auto Layout")
            .text_size(px(12.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || bc::ink(dm.get())),
        ),
    )
    .child(
      button()
        .test_id("board-import-btn")
        .accessibility_label(ui("导入画板或 Markdown 大纲"))
        .px_2()
        .h(px(30.0))
        .flex_row()
        .items_center()
        .gap_1()
        .rounded(px(6.0))
        .hover(move |s| s.bg(bc::chip(dm.get_untracked())))
        .on_press(move || {
          let next = !c_imp_btn.show_import_menu.get_untracked();
          c_imp_btn.close_popups();
          c_imp_btn.show_import_menu.set(next);
        })
        .child(dynamic(move || {
          dock_svg(15.0, bc::icon_hex(dm.get()), ICON_UPLOAD)
        }))
        .child(
          text("导入")
            .text_size(px(12.5))
            .text_color(move || bc::ink(dm.get())),
        ),
    )
    .child(
      button()
        .test_id("board-export-btn")
        .accessibility_label(ui("导出画板"))
        .px_2()
        .h(px(30.0))
        .flex_row()
        .items_center()
        .gap_1()
        .rounded(px(6.0))
        .hover(move |s| s.bg(bc::chip(dm.get_untracked())))
        .on_press(move || {
          let next = !c_exp_btn.show_export_menu.get_untracked();
          c_exp_btn.close_popups();
          c_exp_btn.show_export_menu.set(next);
        })
        .child(dynamic(move || {
          dock_svg(15.0, bc::icon_hex(dm.get()), ICON_DOWNLOAD)
        }))
        .child(
          text("导出")
            .text_size(px(12.5))
            .text_color(move || bc::ink(dm.get())),
        ),
    )
    .child(
      button()
        .test_id("board-export-svg")
        .accessibility_label(ui("导出高清矢量 SVG"))
        .px_2()
        .h(px(28.0))
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .bg(move || bc::chip(dm.get()))
        .hover(move |s| s.bg(bc::brand_wash(dm.get_untracked())))
        .on_press(move || c_svg_quick.export_svg())
        .child(
          text("SVG")
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || bc::ink(dm.get())),
        ),
    )
    .child(view().flex_1())
    .child(
      text(move || {
        let (nodes, edges) = counts_sig.get();
        tf!(
          "{nodes} 图形 · {edges} 连线",
          "{nodes} shapes · {edges} connectors"
        )
      })
      .text_size(px(12.0))
      .text_color(move || bc::muted(dm.get())),
    )
    .child(
      button()
        .test_id("board-done-btn")
        .accessibility_label(ui("完成并保存画板"))
        .px(px(16.0))
        .py(px(6.0))
        .rounded(px(6.0))
        .bg(bc::BRAND)
        .on_press(move || c_done.close_and_save())
        .child(
          text("完成")
            .text_size(px(13.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb_const(0xFFFFFF)),
        ),
    )
}

fn build_import_menu(ctx: &BoardCtx) -> impl IntoElement + use<> {
  let (dm, c_drawio, c_md) = (ctx.dark_mode, ctx.clone(), ctx.clone());
  floating_panel(dm, "board-import-menu", 10.0)
    .absolute()
    .top(px(52.0))
    .left(px(400.0))
    .w(px(290.0))
    .z_index(45)
    .p_1()
    .gap_1()
    .child(crate::floating_menu::menu_item(
      "board-import-drawio",
      t!("导入 draw.io (.drawio/.xml/.svg/.png) 或 JSON"),
      false,
      dm,
      move || c_drawio.import_drawio_or_json(),
    ))
    .child(crate::floating_menu::menu_item(
      "board-import-md",
      t!("从 Markdown 大纲生成思维导图"),
      false,
      dm,
      move || {
        c_md.close_popups();
        c_md.show_md_import_modal.set(true);
      },
    ))
}

fn build_export_menu(ctx: &BoardCtx) -> impl IntoElement + use<> {
  let (dm, c_svg, c_md, c_json) = (ctx.dark_mode, ctx.clone(), ctx.clone(), ctx.clone());
  floating_panel(dm, "board-export-menu", 10.0)
    .absolute()
    .top(px(52.0))
    .left(px(465.0))
    .w(px(220.0))
    .z_index(45)
    .p_1()
    .gap_1()
    .child(crate::floating_menu::menu_item(
      "board-export-svg-item",
      t!("导出高清矢量 SVG"),
      false,
      dm,
      move || c_svg.export_svg(),
    ))
    .child(crate::floating_menu::menu_item(
      "board-export-md",
      t!("复制为 Markdown 大纲"),
      false,
      dm,
      move || c_md.export_markdown_outline(),
    ))
    .child(crate::floating_menu::menu_item(
      "board-export-json",
      t!("导出 .mica-board.json"),
      false,
      dm,
      move || c_json.export_json(),
    ))
}

// ============================================================================
// Left Vertical 10-Tool Dock + 12-Shape & 20-Tech-Icon Flyouts
// ============================================================================

fn build_left_dock(ctx: &BoardCtx) -> impl IntoElement {
  let (dm, show_shapes, show_icons) = (ctx.dark_mode, ctx.show_shape_panel, ctx.show_icon_panel);
  let (c_sel, c_hand, c_shape, c_icon) = (ctx.clone(), ctx.clone(), ctx.clone(), ctx.clone());
  let (c_sticky, c_text, c_conn, c_pen) = (ctx.clone(), ctx.clone(), ctx.clone(), ctx.clone());
  let (c_frame, c_mind, c_shape_fly, c_icon_fly) =
    (ctx.clone(), ctx.clone(), ctx.clone(), ctx.clone());

  view()
    .test_id("board-left-dock-wrap")
    .absolute()
    .left(px(14.0))
    .top(px(14.0))
    .z_index(25)
    .flex_row()
    .items_start()
    .gap_2()
    .child(
      floating_panel(dm, "board-left-dock", 12.0)
        .py_2()
        .px(px(6.0))
        .gap(px(2.0))
        .items_center()
        .child(dock_tool_btn(
          ctx,
          "board-tool-select",
          "选择 / 框选 (V)",
          ICON_CURSOR,
          |t, sp, ip| t == BoardTool::Select && !sp && !ip,
          move || {
            c_sel.close_popups();
            c_sel.dispatch_and_handle(BoardCommand::SetTool {
              tool: BoardTool::Select,
            });
          },
        ))
        .child(dock_tool_btn(
          ctx,
          "board-tool-hand",
          "抓手平移 (H / 按住空格)",
          ICON_HAND,
          |t, _, _| t == BoardTool::Hand,
          move || {
            c_hand.close_popups();
            c_hand.dispatch_and_handle(BoardCommand::SetTool {
              tool: BoardTool::Hand,
            });
          },
        ))
        .child(
          view()
            .w(px(24.0))
            .h(px(1.0))
            .my(px(4.0))
            .bg(move || bc::border(dm.get())),
        )
        .child(dock_tool_btn(
          ctx,
          "board-tool-shape",
          "图形库（白板 / 流程图）",
          ICON_SHAPES,
          |t, sp, _| t == BoardTool::Shape || sp,
          move || {
            let next = !c_shape.show_shape_panel.get_untracked();
            c_shape.close_popups();
            c_shape.show_shape_panel.set(next);
          },
        ))
        .child(dock_tool_btn(
          ctx,
          "board-tool-icon",
          "架构图标库（20 个技术组件）",
          ICON_SERVER,
          |t, _, ip| t == BoardTool::Icon || ip,
          move || {
            let next = !c_icon.show_icon_panel.get_untracked();
            c_icon.close_popups();
            c_icon.show_icon_panel.set(next);
          },
        ))
        .child(dock_tool_btn(
          ctx,
          "board-add-sticky",
          "便签 (S)",
          ICON_STICKY,
          |t, _, _| t == BoardTool::Sticky,
          move || {
            c_sticky.close_popups();
            c_sticky.add_node_in_view("sticky", t!("便签"), Some("#FFF7CC"), Some("#E0B422"));
          },
        ))
        .child(dock_tool_btn(
          ctx,
          "board-tool-text",
          "文本 (T)",
          ICON_TEXT,
          |t, _, _| t == BoardTool::Text,
          move || {
            c_text.close_popups();
            c_text.dispatch_and_handle(BoardCommand::SetTool {
              tool: BoardTool::Text,
            });
          },
        ))
        .child(dock_tool_btn(
          ctx,
          "board-tool-connector",
          "连线 / 箭头 (L)",
          ICON_CONNECTOR,
          |t, _, _| t == BoardTool::Connector,
          move || {
            c_conn.close_popups();
            c_conn.dispatch_and_handle(BoardCommand::SetTool {
              tool: BoardTool::Connector,
            });
          },
        ))
        .child(dock_tool_btn(
          ctx,
          "board-tool-pen",
          "自由画笔 (P)",
          ICON_PEN,
          |t, _, _| t == BoardTool::Pen,
          move || {
            c_pen.close_popups();
            c_pen.dispatch_and_handle(BoardCommand::SetTool {
              tool: BoardTool::Pen,
            });
          },
        ))
        .child(dock_tool_btn(
          ctx,
          "board-tool-frame",
          "分组容器 Frame (F)",
          ICON_FRAME,
          |t, _, _| t == BoardTool::Frame,
          move || {
            c_frame.close_popups();
            c_frame.dispatch_and_handle(BoardCommand::SetTool {
              tool: BoardTool::Frame,
            });
          },
        ))
        .child(
          view()
            .w(px(24.0))
            .h(px(1.0))
            .my(px(4.0))
            .bg(move || bc::border(dm.get())),
        )
        .child(dock_tool_btn(
          ctx,
          "board-add-node",
          "插入思维导图 (M)",
          ICON_MINDMAP,
          |t, _, _| t == BoardTool::Mindmap,
          move || {
            c_mind.close_popups();
            c_mind.add_node_in_view(
              "mind_root",
              t!("中心主题"),
              Some("#3370FF"),
              Some("#245BDB"),
            );
          },
        )),
    )
    .child(when(
      move || show_shapes.get(),
      move || build_shape_flyout(&c_shape_fly),
    ))
    .child(when(
      move || show_icons.get(),
      move || build_tech_icon_flyout(&c_icon_fly),
    ))
}

fn dock_tool_btn(
  ctx: &BoardCtx,
  tid: &'static str,
  tooltip_text: &'static str,
  svg_inner: &'static str,
  is_active: impl Fn(BoardTool, bool, bool) -> bool + Copy + 'static,
  on_click: impl Fn() + 'static,
) -> impl IntoElement {
  let (dm, tool_sig, sp, ip) = (
    ctx.dark_mode,
    ctx.tool_sig,
    ctx.show_shape_panel,
    ctx.show_icon_panel,
  );
  button()
    .test_id(tid)
    .accessibility_label(ui(tooltip_text))
    .w(px(36.0))
    .h(px(36.0))
    .items_center()
    .justify_center()
    .rounded(px(8.0))
    .bg(move || {
      if is_active(tool_sig.get(), sp.get(), ip.get()) {
        bc::brand_wash(dm.get())
      } else {
        rgba_const(0x000000, 0.0)
      }
    })
    .hover(move |s| s.bg(bc::chip(dm.get_untracked())))
    .on_press(on_click)
    .child(dynamic(move || {
      let col = if is_active(tool_sig.get(), sp.get(), ip.get()) {
        "#3370FF"
      } else {
        bc::icon_hex(dm.get())
      };
      dock_svg(19.0, col, svg_inner)
    }))
}

fn build_shape_flyout(ctx: &BoardCtx) -> impl IntoElement + use<> {
  let (dm, active_shape) = (ctx.dark_mode, ctx.active_shape_kind);
  let build_group = |category: &'static str| {
    let mut grid = view().w_full().flex_row().flex_wrap().gap(px(6.0));
    for meta in BOARD_SHAPES.iter().filter(|m| m.category == category) {
      let c_pick = ctx.clone();
      let (kind, label, tid) = (meta.kind, meta.label, format!("board-shape-{}", meta.kind));
      grid = grid.child(
        button()
          .test_id(&tid)
          .accessibility_label(ui(label))
          .w(px(80.0))
          .py(px(7.0))
          .px(px(4.0))
          .gap(px(4.0))
          .items_center()
          .rounded(px(8.0))
          .border_1()
          .border_color(move || {
            if active_shape.get() == kind {
              bc::BRAND
            } else {
              rgba_const(0x000000, 0.0)
            }
          })
          .bg(move || {
            if active_shape.get() == kind {
              bc::brand_wash(dm.get())
            } else {
              bc::chip(dm.get())
            }
          })
          .on_press(move || {
            c_pick.dispatch_and_handle(BoardCommand::SetActiveShape {
              kind: kind.to_string(),
            });
            c_pick.dispatch_and_handle(BoardCommand::SetTool {
              tool: BoardTool::Shape,
            });
            c_pick.show_shape_panel.set(false);
          })
          .child(mini_shape_svg(kind, meta.default_fill, meta.default_stroke))
          .child(
            text(label)
              .text_size(px(11.0))
              .text_color(move || bc::ink(dm.get())),
          ),
      );
    }
    grid
  };

  floating_panel(dm, "board-shape-flyout", 12.0)
    .w(px(280.0))
    .p_3()
    .gap_2()
    .child(
      text("基础图形（选后点击画布放置）")
        .text_size(px(11.0))
        .text_color(move || bc::muted(dm.get())),
    )
    .child(build_group("basic"))
    .child(
      text("流程图标准图形")
        .text_size(px(11.0))
        .text_color(move || bc::muted(dm.get())),
    )
    .child(build_group("flowchart"))
}

fn build_tech_icon_flyout(ctx: &BoardCtx) -> impl IntoElement + use<> {
  let (dm, active_icon) = (ctx.dark_mode, ctx.active_icon_id);
  let mut grid = view().w_full().flex_row().flex_wrap().gap(px(6.0));
  for meta in BOARD_TECH_ICONS {
    let c_pick = ctx.clone();
    let (id, label, tid) = (meta.id, meta.label, format!("board-tech-icon-{}", meta.id));
    grid = grid.child(
      button()
        .test_id(&tid)
        .accessibility_label(ui(label))
        .w(px(68.0))
        .py(px(7.0))
        .px(px(4.0))
        .gap(px(4.0))
        .items_center()
        .rounded(px(8.0))
        .border_1()
        .border_color(move || {
          if active_icon.get() == id {
            bc::BRAND
          } else {
            rgba_const(0x000000, 0.0)
          }
        })
        .bg(move || {
          if active_icon.get() == id {
            bc::brand_wash(dm.get())
          } else {
            bc::chip(dm.get())
          }
        })
        .on_press(move || {
          c_pick.dispatch_and_handle(BoardCommand::SetActiveIcon {
            icon_id: id.to_string(),
          });
          c_pick.dispatch_and_handle(BoardCommand::SetTool {
            tool: BoardTool::Icon,
          });
          c_pick.show_icon_panel.set(false);
        })
        .child(mini_tech_icon_svg(id, meta.default_stroke))
        .child(
          text(label)
            .text_size(px(10.5))
            .text_color(move || bc::ink(dm.get())),
        ),
    );
  }
  floating_panel(dm, "board-icon-flyout", 12.0)
    .w(px(312.0))
    .max_h(px(420.0))
    .p_3()
    .gap_2()
    .child(
      text("技术架构图标库（选后点击画布放置）")
        .text_size(px(11.0))
        .text_color(move || bc::muted(dm.get())),
    )
    .child(scroll().w_full().max_h(px(368.0)).child(grid))
}

// ============================================================================
// Top-Center Contextual Floating Inspector (Node Mode + Edge Mode)
// ============================================================================

fn build_contextual_inspector_for(
  ctx: &BoardCtx,
  state: &InspectorState,
  dark: bool,
) -> impl IntoElement + use<> {
  let body = match state {
    InspectorState::Node {
      is_icon,
      fill,
      stroke,
      dashed,
      font_size_tenths,
    } => build_node_inspector_row(
      ctx,
      *is_icon,
      fill,
      stroke,
      *dashed,
      (*font_size_tenths as f64) / 10.0,
      dark,
    )
    .into_element(),
    InspectorState::Edge {
      edge_id,
      routing,
      stroke,
      dashed,
      arrow_end,
      label,
    } => build_edge_inspector_row(
      ctx, edge_id, routing, stroke, *dashed, arrow_end, label, dark,
    )
    .into_element(),
  };
  view()
    .test_id("board-inspector-wrap")
    .absolute()
    .top(px(14.0))
    .left(px(68.0))
    .right(px(68.0))
    .z_index(24)
    .pointer_events(PointerEvents::BoxNone)
    .flex_row()
    .justify_center()
    .child(
      floating_panel(ctx.dark_mode, "board-inspector-card", 10.0)
        .px(px(10.0))
        .py(px(6.0))
        .child(body),
    )
}

#[allow(clippy::too_many_arguments)]
fn build_node_inspector_row(
  ctx: &BoardCtx,
  is_icon: bool,
  fill: &str,
  stroke: &str,
  dashed: bool,
  fs: f64,
  dark: bool,
) -> impl IntoElement {
  let bcol = bc::border(dark);
  let mut row = view().flex_row().flex_wrap().items_center().gap(px(5.0));

  if !is_icon {
    for &(hex, tid, col) in FILL_SWATCHES {
      let c = ctx.clone();
      row = row.child(color_dot_btn(
        tid,
        hex,
        col,
        false,
        fill.eq_ignore_ascii_case(hex),
        move || {
          c.style_nodes(Some(hex), None, None, None);
        },
      ));
    }
    row = row.child(v_sep(bcol));
  }
  for &(hex, tid, col) in STROKE_SWATCHES {
    let c = ctx.clone();
    row = row.child(color_dot_btn(
      tid,
      hex,
      col,
      !is_icon,
      stroke.eq_ignore_ascii_case(hex),
      move || {
        c.style_nodes(None, Some(hex), None, None);
      },
    ));
  }

  let (c_dash, c_fdec, c_finc) = (ctx.clone(), ctx.clone(), ctx.clone());
  let (c_child, c_sib, c_edit) = (ctx.clone(), ctx.clone(), ctx.clone());
  let (c_front, c_back, c_dup, c_del) = (ctx.clone(), ctx.clone(), ctx.clone(), ctx.clone());

  row = row.child(v_sep(bcol));
  if !is_icon {
    row = row.child(insp_chip(
      "board-node-dashed",
      if dashed { "实线" } else { "虚线" },
      "切换虚线边框",
      dashed,
      false,
      dark,
      move || {
        c_dash.style_nodes(None, None, Some(!dashed), None);
      },
    ));
  }
  row
    .child(insp_chip(
      "board-font-dec",
      "A-",
      "缩小字号",
      false,
      false,
      dark,
      move || {
        c_fdec.style_nodes(None, None, None, Some((fs - 1.5).clamp(10.0, 28.0)));
      },
    ))
    .child(insp_chip(
      "board-font-inc",
      "A+",
      "增大字号",
      false,
      false,
      dark,
      move || {
        c_finc.style_nodes(None, None, None, Some((fs + 1.5).clamp(10.0, 28.0)));
      },
    ))
    .child(v_sep(bcol))
    .child(insp_chip(
      "board-add-child",
      "+子",
      "添加子节点 (Tab)",
      false,
      false,
      dark,
      move || c_child.add_mind_child(false),
    ))
    .child(insp_chip(
      "board-add-sibling",
      "+同级",
      "添加同级节点 (Enter)",
      false,
      false,
      dark,
      move || c_sib.add_mind_sibling(false),
    ))
    .child(insp_chip(
      "board-edit-label",
      "编辑文字",
      "编辑选中节点文字",
      false,
      false,
      dark,
      move || c_edit.start_editing_selected(),
    ))
    .child(v_sep(bcol))
    .child(insp_chip(
      "board-front",
      "置顶",
      "置于顶层",
      false,
      false,
      dark,
      move || {
        c_front.dispatch_and_handle(BoardCommand::BringToFront);
      },
    ))
    .child(insp_chip(
      "board-back",
      "置底",
      "置于底层",
      false,
      false,
      dark,
      move || {
        c_back.dispatch_and_handle(BoardCommand::SendToBack);
      },
    ))
    .child(insp_chip(
      "board-duplicate",
      "克隆",
      "克隆 (Ctrl+D)",
      false,
      false,
      dark,
      move || {
        c_dup.dispatch_and_handle(BoardCommand::DuplicateSelection);
      },
    ))
    .child(insp_chip(
      "board-delete",
      "删除",
      "删除 (Delete)",
      false,
      true,
      dark,
      move || {
        c_del.dispatch_and_handle(BoardCommand::DeleteSelection);
      },
    ))
}

#[allow(clippy::too_many_arguments)]
fn build_edge_inspector_row(
  ctx: &BoardCtx,
  edge_id: &str,
  routing: &str,
  stroke: &str,
  dashed: bool,
  arrow_end: &str,
  label: &str,
  dark: bool,
) -> impl IntoElement {
  let bcol = bc::border(dark);
  let mut row = view().flex_row().flex_wrap().items_center().gap(px(5.0));

  for (rkey, rlabel, tid) in [
    ("orthogonal", "折线", "board-edge-ortho"),
    ("curved", "曲线", "board-edge-curved"),
    ("straight", "直线", "board-edge-straight"),
  ] {
    let (c, active) = (ctx.clone(), routing == rkey);
    row = row.child(
      button()
        .test_id(tid)
        .accessibility_label(ui(rlabel))
        .px_2()
        .py(px(4.0))
        .rounded(px(6.0))
        .bg(if active { bc::BRAND } else { bc::chip(dark) })
        .on_press(move || c.style_edge(Some(rkey), None, None, None))
        .child(text(rlabel).text_size(px(12.0)).text_color(if active {
          rgb_const(0xFFFFFF)
        } else {
          bc::ink(dark)
        })),
    );
  }
  row = row.child(v_sep(bcol));
  for &(hex, tid, col) in STROKE_SWATCHES {
    let c = ctx.clone();
    row = row.child(color_dot_btn(
      tid,
      hex,
      col,
      false,
      stroke.eq_ignore_ascii_case(hex),
      move || {
        c.style_edge(None, Some(hex), None, None);
      },
    ));
  }

  let (has_arrow, eid, elbl) = (arrow_end == "arrow", edge_id.to_owned(), label.to_owned());
  let (c_dash, c_arr, c_lbl, c_del) = (ctx.clone(), ctx.clone(), ctx.clone(), ctx.clone());

  row
    .child(v_sep(bcol))
    .child(insp_chip(
      "board-edge-dashed",
      if dashed { "实线" } else { "虚线" },
      "切换虚线",
      dashed,
      false,
      dark,
      move || {
        c_dash.style_edge(None, None, Some(!dashed), None);
      },
    ))
    .child(insp_chip(
      "board-edge-arrow",
      if has_arrow {
        "隐藏箭头"
      } else {
        "显示箭头"
      },
      "切换终点箭头",
      has_arrow,
      false,
      dark,
      move || {
        c_arr.style_edge(
          None,
          None,
          None,
          Some(if has_arrow { "none" } else { "arrow" }),
        );
      },
    ))
    .child(insp_chip(
      "board-edge-edit-label",
      "编辑标签",
      "编辑连线标签",
      false,
      false,
      dark,
      move || {
        c_lbl.editing_edge_draft.set(elbl.clone());
        c_lbl.editing_edge_id.set(Some(eid.clone()));
        c_lbl.sync_chrome();
      },
    ))
    .child(insp_chip(
      "board-edge-delete",
      "删除连线",
      "删除选中连线",
      false,
      true,
      dark,
      move || {
        c_del.dispatch_and_handle(BoardCommand::DeleteSelection);
      },
    ))
}

fn color_dot_btn(
  tid: &'static str,
  a11y: &'static str,
  col: Rgba,
  outlined: bool,
  selected: bool,
  on_click: impl Fn() + 'static,
) -> impl IntoElement {
  button()
    .test_id(tid)
    .accessibility_label(ui(a11y))
    .w(px(18.0))
    .h(px(18.0))
    .rounded_full()
    .bg(if outlined {
      rgba_const(0x000000, 0.0)
    } else {
      col
    })
    .border_2()
    .border_color(if selected {
      bc::BRAND
    } else if outlined {
      col
    } else {
      rgb_const(0xD0D5DD)
    })
    .on_press(on_click)
}

fn insp_chip(
  tid: &'static str,
  label: &'static str,
  a11y: &'static str,
  active: bool,
  danger: bool,
  dark: bool,
  on_click: impl Fn() + 'static,
) -> impl IntoElement {
  let fg = if danger {
    bc::DANGER
  } else if active {
    bc::BRAND
  } else {
    bc::ink(dark)
  };
  let bg = if active {
    bc::brand_wash(dark)
  } else {
    rgba_const(0x000000, 0.0)
  };
  button()
    .test_id(tid)
    .accessibility_label(ui(a11y))
    .px(px(6.0))
    .h(px(26.0))
    .items_center()
    .justify_center()
    .rounded(px(6.0))
    .bg(bg)
    .hover(move |s| s.bg(bc::chip(dark)))
    .on_press(on_click)
    .child(text(label).text_size(px(11.5)).text_color(fg))
}

fn v_sep(col: Rgba) -> impl IntoElement {
  view().w(px(1.0)).h(px(18.0)).mx(px(1.0)).bg(col)
}

// ============================================================================
// World-Anchored Inline Node Editor & Modals (Edge Label / Markdown Import)
// ============================================================================

fn inline_edit_metrics(
  node: &BoardNode,
  zoom: f32,
  pan: [f64; 2],
  dark: bool,
) -> (f32, f32, f32, f32, f32, Rgba) {
  let sx0 = node.x as f32 * zoom + pan[0] as f32;
  let sy0 = node.y as f32 * zoom + pan[1] as f32;
  let sw0 = node.w as f32 * zoom;
  let sh0 = node.h as f32 * zoom;
  let cx = sx0 + sw0 * 0.5;
  let cy = sy0 + sh0 * 0.5;

  let fs_world = if node.kind == "frame" {
    12.5
  } else {
    (node.style.font_size as f32).clamp(9.0, 32.0)
  };
  let fs_screen = (fs_world * zoom).clamp(10.0, 48.0);

  let (left, top, width, height) = if node.kind == "frame" {
    (
      sx0 + 10.0 * zoom,
      sy0 + 2.0 * zoom,
      (sw0 - 20.0 * zoom).max(120.0),
      (26.0 * zoom).max(24.0),
    )
  } else if node.kind == "icon_card" {
    let label_h_world = (fs_world * 1.45).clamp(16.0, (node.h as f32) * 0.42);
    let label_h = (label_h_world * zoom).max(24.0);
    let w = sw0.max(112.0);
    let label_cy = sy0 + sh0 - (label_h_world * zoom) * 0.5;
    (cx - w * 0.5, label_cy - label_h * 0.5, w, label_h)
  } else {
    let pad_x = (if node.kind == "diamond" { 22.0 } else { 10.0 }) * zoom;
    let inner_w = (sw0 - pad_x * 2.0).max(24.0);
    let w = inner_w.max(108.0);
    let left = match node.style.align.as_str() {
      "left" => sx0 + pad_x,
      "right" => sx0 + sw0 - pad_x - w,
      _ => cx - w * 0.5,
    };
    let h = sh0.max(28.0);
    (left, cy - h * 0.5, w, h)
  };

  let is_frameless =
    node.kind == "icon_card" || node.style.fill == "transparent" || node.style.fill == "none";
  let adapted_white = dark && node.style.fill.eq_ignore_ascii_case("#FFFFFF");
  let fg = if dark
    && node.style.text_color.eq_ignore_ascii_case("#1F2329")
    && (adapted_white || is_frameless)
  {
    bc::INK_DARK
  } else {
    parse_hex_rgba(&node.style.text_color).unwrap_or_else(|| bc::ink(dark))
  };
  (left, top, width, height, fs_screen, fg)
}

fn build_world_inline_editor(ctx: &BoardCtx, edit_id: String) -> impl IntoElement + use<> {
  let (dm, rev, draft) = (ctx.dark_mode, ctx.rev, ctx.editing_draft);
  let (align_mode, is_bold) = {
    let s = ctx.session.borrow();
    if let Some(n) = s.node_by_id(&edit_id) {
      let align = if n.kind == "frame" {
        "left".to_string()
      } else if n.kind == "icon_card" {
        "center".to_string()
      } else {
        n.style.align.clone()
      };
      (align, n.kind == "mind_root" || n.kind == "frame")
    } else {
      ("center".to_string(), false)
    }
  };
  let (s_pos, c_change, c_submit, c_blur) =
    (ctx.session.clone(), ctx.clone(), ctx.clone(), ctx.clone());

  let node_box = move || -> (f32, f32, f32, f32, f32, Rgba) {
    rev.get();
    let dark = dm.get();
    let s = s_pos.borrow();
    let (zoom, pan) = (s.zoom() as f32, s.pan());
    if let Some(node) = s.node_by_id(&edit_id) {
      inline_edit_metrics(node, zoom, pan, dark)
    } else {
      (80.0, 64.0, 160.0, 36.0, 14.0, bc::ink(dark))
    }
  };
  let (nb_l, nb_t, nb_w, nb_h, nb_fs, nb_fg) = (
    node_box.clone(),
    node_box.clone(),
    node_box.clone(),
    node_box.clone(),
    node_box.clone(),
    node_box,
  );

  let field = input()
    .test_id("board-node-text-input")
    .w_full()
    .h_full()
    .bg(rgba_const(0x000000, 0.0))
    .text_size(move || px(nb_fs().4))
    .font_weight(if is_bold {
      FontWeight::SEMIBOLD
    } else {
      FontWeight::NORMAL
    })
    .text_color(move || nb_fg().5)
    .auto_focus(true)
    .select_text_on_focus(true)
    .value(move || draft.get())
    .on_change(move |v: &str| {
      draft.set(v.to_owned());
      if let Some(nid) = c_change.editing_node_id.get_untracked() {
        c_change
          .session
          .borrow_mut()
          .dispatch(BoardCommand::SetNodeText {
            node_id: nid,
            text: v.to_owned(),
            measured_height: None,
          });
        c_change.bump();
      }
    })
    .on_submit(move |_: &str| c_submit.finish_editing())
    .on_blur(move || c_blur.finish_editing());

  let field = match align_mode.as_str() {
    "left" => field.text_left(),
    "right" => field.text_right(),
    _ => field.text_center(),
  };

  view()
    .test_id("board-inline-edit-bar")
    .absolute()
    .left(move || px(nb_l().0))
    .top(move || px(nb_t().1))
    .w(move || px(nb_w().2))
    .h(move || px(nb_h().3))
    .z_index(30)
    .items_center()
    .justify_center()
    .bg(rgba_const(0x000000, 0.0))
    .child(field)
}

#[allow(clippy::too_many_arguments)]
fn modal_overlay(
  dm: Signal<bool>,
  tid: &'static str,
  width: f32,
  title: &'static str,
  body: impl IntoElement,
  cancel_tid: &'static str,
  confirm_tid: &'static str,
  confirm_label: &'static str,
  on_cancel: impl Fn() + 'static,
  on_confirm: impl Fn() + 'static,
) -> impl IntoElement {
  view()
    .test_id(tid)
    .absolute()
    .top(px(0.0))
    .left(px(0.0))
    .right(px(0.0))
    .bottom(px(0.0))
    .z_index(50)
    .bg(rgba_const(0x000000, 0.35))
    .items_center()
    .justify_center()
    .child(
      floating_panel(dm, "board-modal-card", 12.0)
        .w(px(width))
        .p_4()
        .gap_3()
        .child(
          text(title)
            .text_size(px(15.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(move || bc::ink(dm.get())),
        )
        .child(body)
        .child(
          view()
            .w_full()
            .flex_row()
            .justify_end()
            .gap_2()
            .child(
              button()
                .test_id(cancel_tid)
                .px_3()
                .py(px(6.0))
                .rounded(px(6.0))
                .hover(move |s| s.bg(bc::chip(dm.get_untracked())))
                .on_press(on_cancel)
                .child(
                  text("取消")
                    .text_size(px(13.0))
                    .text_color(move || bc::muted(dm.get())),
                ),
            )
            .child(
              button()
                .test_id(confirm_tid)
                .px_3()
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(bc::BRAND)
                .on_press(on_confirm)
                .child(
                  text(confirm_label)
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb_const(0xFFFFFF)),
                ),
            ),
        ),
    )
}

fn build_edge_label_modal(ctx: &BoardCtx) -> impl IntoElement + use<> {
  let (dm, draft) = (ctx.dark_mode, ctx.editing_edge_draft);
  let (c_cancel, c_ok, c_sub) = (ctx.clone(), ctx.clone(), ctx.clone());
  let commit = move |c: &BoardCtx| {
    if let Some(edge_id) = c.editing_edge_id.get_untracked() {
      let label = c.editing_edge_draft.get_untracked();
      c.editing_edge_id.set(None);
      c.dispatch_and_handle(BoardCommand::SetEdgeLabel { edge_id, label });
    }
  };
  let field = input()
    .test_id("board-edge-label-input")
    .w_full()
    .px_3()
    .py_2()
    .rounded(px(8.0))
    .border_1()
    .border_color(move || bc::border(dm.get()))
    .bg(move || bc::canvas(dm.get()))
    .text_size(px(13.0))
    .text_color(move || bc::ink(dm.get()))
    .placeholder(ui("例如：是 / 否 / HTTP 请求"))
    .auto_focus(true)
    .value(move || draft.get())
    .on_change(move |v: &str| draft.set(v.to_owned()))
    .on_submit(move |_: &str| commit(&c_sub));

  modal_overlay(
    dm,
    "board-edge-label-modal",
    360.0,
    "编辑连线文字",
    field,
    "board-edge-label-cancel",
    "board-edge-label-confirm",
    "确定",
    move || {
      c_cancel.editing_edge_id.set(None);
      c_cancel.sync_chrome();
    },
    move || commit(&c_ok),
  )
}

fn build_md_import_modal(ctx: &BoardCtx) -> impl IntoElement + use<> {
  let (dm, draft, c_cancel, c_ok) = (ctx.dark_mode, ctx.md_import_draft, ctx.clone(), ctx.clone());
  let field = input()
    .test_id("board-md-import-input")
    .w_full()
    .h(px(200.0))
    .p_3()
    .multiline(true)
    .rounded(px(8.0))
    .border_1()
    .border_color(move || bc::border(dm.get()))
    .bg(move || bc::canvas(dm.get()))
    .text_size(px(13.0))
    .text_color(move || bc::ink(dm.get()))
    .placeholder(ui("粘贴 # 标题 或 - 缩进列表..."))
    .auto_focus(true)
    .value(move || draft.get())
    .on_change(move |v: &str| draft.set(v.to_owned()));

  modal_overlay(
    dm,
    "board-md-import-modal",
    480.0,
    "从 Markdown 大纲生成思维导图",
    field,
    "board-md-import-cancel",
    "board-md-import-confirm",
    "生成导图",
    move || c_cancel.show_md_import_modal.set(false),
    move || c_ok.apply_markdown_outline(),
  )
}

// ============================================================================
// Bottom-Right Zoom Pill & Bottom-Left Shortcut Hint Pill
// ============================================================================

fn build_zoom_pill(ctx: &BoardCtx) -> impl IntoElement {
  let (dm, zoom_pct) = (ctx.dark_mode, ctx.zoom_pct_sig);
  let (c_out, c_reset, c_in, c_fit) = (ctx.clone(), ctx.clone(), ctx.clone(), ctx.clone());

  floating_panel(dm, "board-zoom-pill", 10.0)
    .absolute()
    .right(px(16.0))
    .bottom(px(16.0))
    .z_index(22)
    .flex_row()
    .items_center()
    .gap(px(2.0))
    .px(px(6.0))
    .py(px(4.0))
    .child(zoom_btn(dm, "board-zoom-out", "缩小", "-", move || {
      c_out.zoom_by(1.0 / 1.15)
    }))
    .child(
      button()
        .test_id("board-zoom-reset")
        .accessibility_label(ui("重置缩放为 100%"))
        .px(px(6.0))
        .h(px(28.0))
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .hover(move |s| s.bg(bc::chip(dm.get_untracked())))
        .on_press(move || c_reset.reset_zoom())
        .child(
          text(move || format!("{}%", zoom_pct.get()))
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || bc::ink(dm.get())),
        ),
    )
    .child(zoom_btn(dm, "board-zoom-in", "放大", "+", move || {
      c_in.zoom_by(1.15)
    }))
    .child(
      button()
        .test_id("board-fit")
        .accessibility_label(ui("自适应视图"))
        .px(px(6.0))
        .h(px(28.0))
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .hover(move |s| s.bg(bc::chip(dm.get_untracked())))
        .on_press(move || c_fit.fit_to_content())
        .child(
          text("Fit")
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || bc::ink(dm.get())),
        ),
    )
}

fn zoom_btn(
  dm: Signal<bool>,
  tid: &'static str,
  a11y: &'static str,
  glyph: &'static str,
  on_click: impl Fn() + 'static,
) -> impl IntoElement {
  button()
    .test_id(tid)
    .accessibility_label(ui(a11y))
    .w(px(28.0))
    .h(px(28.0))
    .items_center()
    .justify_center()
    .rounded(px(6.0))
    .hover(move |s| s.bg(bc::chip(dm.get_untracked())))
    .on_press(on_click)
    .child(
      text(glyph)
        .text_size(px(14.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(move || bc::ink(dm.get())),
    )
}

fn build_shortcut_hint_pill(dm: Signal<bool>) -> impl IntoElement {
  view()
    .test_id("board-shortcut-hint")
    .absolute()
    .left(px(16.0))
    .bottom(px(16.0))
    .z_index(20)
    .px(px(10.0))
    .py(px(5.0))
    .rounded(px(8.0))
    .border_1()
    .border_color(move || bc::border(dm.get()))
    .bg(move || Rgba {
      a: 0.92,
      ..bc::panel(dm.get())
    })
    .child(
      text("双击编辑文字 · 导图 Tab 加子节点 / Enter 加同级 · 空格+拖拽平移 · 滚轮缩放")
        .text_size(px(11.0))
        .text_color(move || bc::muted(dm.get())),
    )
}

mod painter;
use painter::*;
pub use painter::{
  board_natural_aspect, board_natural_aspect_session, paint_board_preview,
  paint_board_preview_session, parse_board_preview_session,
};

#[cfg(test)]
mod tests;
