//! Virtualized block renderers for Mica's pure-Rust `mica-editor` + `virtual_list`
//! document view (`AGENTS.md` Route 2-B).
//!
//! Key guarantees:
//! - **Zero non-virtualized `RichEditor` dependency**: every block renders inside
//!   a recycled `virtual_list` cell subscribed ONLY to its own per-block `Signal<u64>`.
//! - **Scoped selection & caret overlay**: moving the caret or dragging selection
//!   never rebuilds text spans, code blocks, boards, or tables.
//! - **Top-level `overlay()` popovers**: code-block language picker, AI menu, and
//!   more menu render in NSH's top overlay layer anchored to their trigger buttons,
//!   so embedded whiteboards or sibling blocks never clip or cover them.
//! - **Lazy heavy editors**: code blocks render lightweight monospace text when
//!   unfocused and mount `nsh_base::editor()` (`min_rows(1)`) on click/focus.
//! - **Single-layer cards**: zero double-bordered quotes, zero top gray strip on
//!   embedded boards (snug 20px auto-fit + draggable resize handles), and fullscreen
//!   zoom lightbox modals for Mermaid diagrams and images.

use std::{
  cell::{Cell, RefCell},
  rc::Rc,
  time::Duration,
};

use mica_editor::{
  DocPosition, DocSelection, EditorBlock,
  marks::EditorMark,
  utf16::{utf16_len, utf16_slice},
};
use nsh_base::{button, input};
use nsh_core::{
  color::{Rgba, rgba},
  element::{
    ImageSrc, KeyOptions, Svg, on_key_with, open_url, set_clipboard_text, svg, text_measurer,
  },
  geometry::{Bounds, Points, px},
  keymap::When,
  prelude::*,
};
use serde_json::Value;

use crate::{
  editor_bridge::{MicaDocumentBridge, block_marks, effective_block_kind},
  mica_icons,
  mica_theme::palette,
  text_geometry::{
    VisibleLayoutCache, block_typography, block_typography_with_line_height, caret_rect_for_offset,
    offset_at_point, resolve_lines_for_block, selection_rects_for_range,
  },
};

pub(crate) type TextMeasureFn = Rc<dyn Fn(&str, &str) -> Points>;

pub(crate) const TRANSPARENT_RGBA: Rgba = Rgba {
  r: 0.0,
  g: 0.0,
  b: 0.0,
  a: 0.0,
};
pub(crate) const MATH_LIGHT_BG: Rgba = Rgba {
  r: 0xF5 as f32 / 255.0,
  g: 0xF3 as f32 / 255.0,
  b: 0xFF as f32 / 255.0,
  a: 1.0,
};

// ── Public Context Callbacks & Lightbox State ────────────────────────────────

/// Block-aware context handle passing `(block_index, board_json)` when opening an
/// embedded `board` block for 3-way merge editing in the full whiteboard modal.
#[derive(Clone)]
pub struct OpenBoardWithBlockCallback(pub Rc<dyn Fn(usize, String)>);

/// Preset actions offered by a code block's floating "Ask AI" menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeAiAction {
  Explain,
  Improve,
  Fix,
  Custom,
}

/// Optional context handle invoked when the user triggers a code-block AI action.
/// Receives `(action, block_index, code_source)`.
#[derive(Clone)]
pub struct CodeAiCallback(pub Rc<dyn Fn(CodeAiAction, usize, String)>);

/// Ambient callback invoked when the user clicks an internal `mica://page/<uuid>`
/// link inside the editor or a table cell.
#[derive(Clone)]
pub struct OpenMicaPageCallback(pub Rc<dyn Fn(uuid::Uuid)>);

/// Validated target for an inline hyperlink click.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
  MicaPage(uuid::Uuid),
  ExternalUrl(String),
}

/// Validates and classifies a raw hyperlink target (`https://`, `http://`,
/// `mailto:`, `tel:`, `www.*`, or internal `mica://page/<uuid>`). Rejects
/// empty strings and unsafe schemes such as `javascript:` or `data:`.
pub fn resolve_link_target(raw: &str) -> Option<LinkTarget> {
  let trimmed = raw.trim();
  if trimmed.is_empty() {
    return None;
  }
  let lower = trimmed.to_ascii_lowercase();
  if lower.starts_with("mica://page/") {
    let rest = &trimmed["mica://page/".len()..];
    let id_part = rest.split(['?', '#', '/']).next().unwrap_or("");
    return uuid::Uuid::parse_str(id_part)
      .ok()
      .map(LinkTarget::MicaPage);
  }
  if lower.starts_with("https://")
    || lower.starts_with("http://")
    || lower.starts_with("mailto:")
    || lower.starts_with("tel:")
  {
    return Some(LinkTarget::ExternalUrl(trimmed.to_owned()));
  }
  if lower.starts_with("www.") {
    return Some(LinkTarget::ExternalUrl(format!("https://{trimmed}")));
  }
  None
}

/// Opens a validated inline hyperlink: internal `mica://page/<uuid>` links jump
/// directly within Mica when `open_page` is provided, while safe external URLs
/// launch via `nsh_core::open_url`.
pub(crate) fn open_editor_link(raw_href: &str, open_page: Option<&OpenMicaPageCallback>) -> bool {
  match resolve_link_target(raw_href) {
    Some(LinkTarget::MicaPage(id)) => {
      if let Some(cb) = open_page {
        (cb.0)(id);
        true
      } else {
        false
      }
    }
    Some(LinkTarget::ExternalUrl(url)) => {
      drop(open_url(url));
      true
    }
    None => false,
  }
}

/// Pixel-exact hit test for inline `link` marks at text-local `(lx, ly)`:
/// returns the resolved raw href only when the pointer lands inside the visual
/// bounding box of a link mark (so clicking blank margin space past the end of
/// a link places the caret normally without opening the URL).
#[allow(clippy::too_many_arguments)]
pub(crate) fn hit_link_in_lines(
  lines: &[nsh_core::TextLine],
  text: &str,
  marks: &[EditorMark],
  lx: f32,
  ly: f32,
  font: &str,
  line_h: f32,
  measure: &impl Fn(&str, &str) -> Points,
) -> Option<String> {
  if marks.is_empty() || lx < -2.0 || ly < -2.0 {
    return None;
  }
  for m in marks {
    if m.kind != "link" || m.end <= m.start {
      continue;
    }
    let rects = selection_rects_for_range(lines, m.start, m.end, font, line_h, measure);
    let inside = rects.into_iter().any(|(rx, ry, rw, rh)| {
      lx >= rx - 1.0 && lx <= rx + rw + 2.0 && ly >= ry - 1.0 && ly <= ry + rh + 1.0
    });
    if !inside {
      continue;
    }
    let raw = m
      .href
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .unwrap_or_else(|| utf16_slice(text, m.start, m.end).trim());
    if resolve_link_target(raw).is_some() {
      return Some(raw.to_owned());
    }
  }
  None
}

/// Content shown inside the fullscreen pan/zoom lightbox modal.
#[derive(Clone, Debug, PartialEq)]
pub enum LightboxContent {
  Mermaid {
    block_index: usize,
    source: String,
  },
  Math {
    block_index: usize,
    source: String,
  },
  Image {
    url: String,
    alt: String,
    natural_size: Option<(f32, f32)>,
    block_id: Option<String>,
    resolved: Option<Box<crate::image_blocks::ResolvedImage>>,
  },
}

/// Rectangular multi-cell selection inside a table block: `(block_id, anchor, focus)`.
pub type TableCellSelection = (String, (usize, usize), (usize, usize));

/// Shared reactive environment passed into every recycled `virtual_list` block cell.
#[derive(Clone)]
pub struct BlockRenderEnv {
  pub presence_users: Signal<Vec<mica_sync::PresenceUser>>,
  pub bridge: Rc<MicaDocumentBridge>,
  pub dark_mode: Signal<bool>,
  pub layouts: Rc<RefCell<VisibleLayoutCache>>,
  pub drag_anchor: Signal<Option<DocPosition>>,
  pub title_drag_anchor: Signal<Option<u32>>,
  pub lightbox: Signal<Option<LightboxContent>>,
  pub image_ctx: crate::image_blocks::ImageContext,
  pub focused_code_block: Signal<Option<String>>,
  pub focused_table_cell: Signal<Option<(String, usize, usize)>>,
  pub table_selection: Signal<Option<TableCellSelection>>,
  pub table_drag_anchor: Signal<Option<(String, usize, usize)>>,
  pub body_blank_marquee_ready: Signal<bool>,
  pub marquee_origin_page: Signal<Option<(f32, f32)>>,
  pub last_click: Signal<(usize, u32, f64, u8)>,
  pub page_width: Signal<f32>,
  pub editor_focused: Signal<bool>,
  pub caret_blink_on: Signal<bool>,
  pub sink_clear_rev: Signal<u64>,
  pub marquee_selected: Signal<Option<(usize, usize)>>,
  pub inline_math_edit: Signal<Option<crate::editor_positioning::InlineMathEdit>>,
  /// Records `(page_x, page_y)` when an inner `text_box` / `code_text_box`
  /// already handled the current `on_mouse_move` so the enclosing full-width
  /// row handler never overwrites the exact character hit with approximate
  /// margin coordinates.
  pub inner_drag_hit: Rc<Cell<Option<(f32, f32)>>>,
  /// `true` when the latest pointer-down originated from touch or stylus.
  pub last_pointer_is_touch: Signal<bool>,
  /// `true` when the active selection was started via touch (long-press /
  /// touch double-tap), displaying teardrop handles and compact action bar.
  pub touch_selection_active: Signal<bool>,
  /// Multi-tap counter for touch pointers (Web `nsh.js` reports `clicks = 1`
  /// for touch events).
  pub touch_tap_tracker: Rc<RefCell<crate::touch_selection::TouchTapTracker>>,
  /// Coordinates continuous touch selection when the user long-presses on prose
  /// or code and immediately drags without lifting their finger (`#171`).
  pub touch_long_press_drag: crate::touch_selection::TouchLongPressDrag,
}

fn is_non_prose_block(block: &EditorBlock) -> bool {
  crate::touch_selection::is_atomic_selection_kind(effective_block_kind(block))
}

/// Computes the `(text_left, text_top)` origin of `block`'s text container in
/// row-local coordinates when dragging across margins, list prefixes, quote
/// borders, or code-block card padding where the inner text box did not fire.
pub(crate) fn row_text_origin_offset(
  block: &EditorBlock,
  content_left: f32,
  text_frame_origin: (f32, f32),
) -> (f32, f32) {
  let kind = effective_block_kind(block);
  let li_inset = list_continuation_inset_px(block);
  let indent = block
    .data
    .get("indent")
    .and_then(Value::as_u64)
    .unwrap_or(0)
    .min(8) as f32;
  match kind {
    "code_block" => {
      let line_numbers = block
        .data
        .get("lineNumbers")
        .and_then(Value::as_bool)
        .unwrap_or(false);
      let ln_w = if line_numbers { 28.0 } else { 0.0 };
      let has_title = block
        .data
        .get("title")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
      let title_h = if has_title { 22.0 } else { 0.0 };
      // `node-view-code-block` (`my_2` = 8px) + card (`px(14)`, `py(12)`) + optional line numbers/title
      (content_left + li_inset + 14.0 + ln_w, 20.0 + title_h)
    }
    "quote" => {
      let has_callout = block
        .data
        .get("alert")
        .and_then(Value::as_str)
        .and_then(CalloutKind::from_attr)
        .is_some();
      let top_extra = if has_callout { 36.0 } else { 8.0 };
      (content_left + li_inset + 17.0, top_extra)
    }
    "bulleted_list" | "todo" => (
      content_left + indent * 24.0 + 26.0,
      text_frame_origin.1.max(2.0),
    ),
    "numbered_list" => (
      content_left + indent * 24.0 + 28.0,
      text_frame_origin.1.max(2.0),
    ),
    _ => (
      content_left + li_inset + indent * 24.0 + text_frame_origin.0,
      text_frame_origin.1,
    ),
  }
}

#[inline]
pub(crate) fn live_index(at: Position) -> usize {
  nsh_core::element::untracked(|| at.index())
}

// ── Virtual List Row Entry Point ─────────────────────────────────────────────

/// Renders one recycled `virtual_list` row cell for block position `at`.
/// Subscribes ONLY to `cell_block_id` (short-circuits when a block merely shifts
/// index on Enter/Backspace!) and that single block's `block_rev` signal.
pub fn render_virtual_block_row(env: BlockRenderEnv, at: Position) -> impl IntoElement {
  let bridge = env.bridge.clone();
  let bridge_id = env.bridge.clone();
  let bridge_drag = env.bridge.clone();
  let bridge_sel = env.bridge.clone();
  let layouts_reg = env.layouts.clone();
  let layouts_drag = env.layouts.clone();
  let title_drag_anchor = env.title_drag_anchor;
  let drag_anchor = env.drag_anchor;
  let table_drag_guard = env.table_drag_anchor;
  let blank_marquee_guard = env.body_blank_marquee_ready;
  let marquee_origin_page_row = env.marquee_origin_page;
  let br_row_clear = env.bridge.clone();
  let focused_code_row = env.focused_code_block;
  let focused_cell_row = env.focused_table_cell;
  let table_sel_row = env.table_selection;
  let page_width = env.page_width;
  let dark_mode = env.dark_mode;
  let marquee_selected = env.marquee_selected;
  let inner_drag_hit_row = env.inner_drag_hit.clone();
  let touch_sel_row = env.touch_selection_active;
  let structure_rev = bridge.structure_rev_signal();
  let doc_epoch = bridge.doc_epoch_signal();
  let row_ref = element_ref();
  let row_width = signal(960.0_f32);
  let drag_measure: TextMeasureFn = Rc::new(text_measurer());

  // Memoized cell identity: NEVER runs on typing (`structure_rev` stays flat);
  // on Enter/Backspace/splice, unchanged rows that merely shift index keep the
  // exact same `block_id`, so `cell_block_id` short-circuits and NEVER rebuilds
  // sibling Mermaid diagrams, tables, code blocks, or paragraphs!
  let cell_block_id = computed(move || {
    structure_rev.get();
    bridge_id.block_id_at(at.index())
  });

  // Lightweight zero-DOM index sync so `layouts.row_refs` stays current across
  // Enter/Backspace shifts without triggering any element tree rebuild.
  {
    let layouts_sync = layouts_reg.clone();
    effect(move || {
      let idx = at.index();
      if let Some(bid) = cell_block_id.get() {
        layouts_sync
          .borrow_mut()
          .register_row_ref(&bid, idx, row_ref);
      }
    });
  }

  // Memoized boolean gate for the non-prose block selection highlight overlay.
  // Short-circuits to `false` on every collapsed caret move, Enter, or Backspace.
  let show_block_overlay = computed(move || {
    let idx = at.index();
    let in_marquee = marquee_selected
      .get()
      .is_some_and(|(lo, hi)| idx >= lo && idx <= hi);
    if in_marquee {
      return true;
    }
    if let Some(sel) = bridge_sel.selection_signal().get() {
      // A block selected as a whole; tables and images mark that themselves.
      let whole = matches!(sel, DocSelection::BlockAtom { .. });
      (whole || !sel.is_collapsed())
        && idx >= sel.start_pos().node
        && idx <= sel.end_pos().node
        && bridge_sel.block_at(idx).is_some_and(|b| {
          is_non_prose_block(&b)
            && !(whole && matches!(effective_block_kind(&b), "table" | "image"))
        })
    } else {
      false
    }
  });

  view()
    .element_ref(&row_ref)
    .w_full()
    .items_center()
    .on_layout(move |b: &Bounds<Points>| {
      if (row_width.get_untracked() - b.size.width.0).abs() > 0.5 {
        row_width.set(b.size.width.0);
      }
    })
    // Pressing in the left/right blank margins (outside the prose text area)
    // arms block marquee drag; presses inside the prose column itself always
    // stay in normal text/line selection mode.
    .on_press_down(move |e: &PressEvent| {
      br_row_clear.clear_selection();
      marquee_selected.set(None);
      drag_anchor.set(None);
      touch_sel_row.set(false);
      focused_code_row.set(None);
      focused_cell_row.set(None);
      table_sel_row.set(None);
      table_drag_guard.set(None);
      let rw = row_width.get_untracked();
      let eff = page_width.get_untracked();
      let col_w = if crate::page_width::is_full_width(eff) {
        rw
      } else {
        rw.min(eff)
      };
      let col_left = ((rw - col_w) * 0.5).max(0.0);
      let col_right = col_left + col_w;
      let in_side_margin = crate::block_marquee::starts_marquee_in_margin(
        e.position.x.0,
        0.0,
        rw,
        col_left,
        col_right,
        f32::INFINITY,
      );
      blank_marquee_guard.set(in_side_margin);
      marquee_origin_page_row
        .set(in_side_margin.then_some((e.page_position.x.0, e.page_position.y.0)));
    })
    // Unified full-width cross-block drag handler: covers left/right margins AND
    // every block kind (prose, tables, dividers, code blocks, images, boards,
    // Mermaid, math) so upward/downward drag selection NEVER stalls!
    .on_mouse_move(move |e: &MouseEvent| {
      let page_xy = (e.page_position.x.0, e.page_position.y.0);
      if inner_drag_hit_row.take() == Some(page_xy) {
        // Inner `text_box` / `code_text_box` already resolved the exact glyph
        // for this pointer move; never overwrite it with outer margin math.
        return;
      }
      if e.pressed_button != Some(MouseButton::Left) || blank_marquee_guard.get_untracked() {
        return;
      }
      let idx = at.index();
      let Some(block) = bridge_drag.block_at(idx) else {
        return;
      };
      // Seamless table-to-document drag upgrade: when dragging started inside a
      // table cell and the pointer leaves the table upward or downward into a
      // neighboring block, smoothly upgrade to cross-block document selection
      // anchored on the table so selection NEVER stalls at the table boundary!
      if let Some((ref t_bid, _, _)) = table_drag_guard.get_untracked() {
        if t_bid == &block.id {
          return;
        }
        let Some(table_idx) = bridge_drag.index_of_block_id(t_bid) else {
          table_drag_guard.set(None);
          return;
        };
        let table_end = bridge_drag
          .block_at(table_idx)
          .map(|b| utf16_len(&b.text))
          .unwrap_or(0);
        let upgraded_anchor = if idx < table_idx {
          DocPosition::new(table_idx, table_end)
        } else {
          DocPosition::new(table_idx, 0)
        };
        table_drag_guard.set(None);
        table_sel_row.set(None);
        focused_cell_row.set(None);
        drag_anchor.set(Some(upgraded_anchor));
      }
      let Some(anchor) = drag_anchor.get_untracked() else {
        return;
      };
      let focus_pos = if is_non_prose_block(&block) {
        if idx < anchor.node {
          DocPosition::new(idx, 0)
        } else if idx > anchor.node {
          DocPosition::new(idx, utf16_len(&block.text))
        } else {
          anchor
        }
      } else {
        let rw = row_width.get_untracked();
        let eff = page_width.get_untracked();
        let col_w = if crate::page_width::is_full_width(eff) {
          rw
        } else {
          rw.min(eff)
        };
        let col_left = ((rw - col_w) * 0.5).max(0.0);
        let content_left = col_left + 24.0;
        let content_right = (col_left + col_w - 24.0).max(content_left + 1.0);
        let block_u16_len = utf16_len(&block.text);
        let off = {
          let cache = layouts_drag.borrow();
          let info_opt = cache.blocks.get(&block.id);
          let text_frame_origin = info_opt
            .map(|i| (i.text_frame.origin.x.0, i.text_frame.origin.y.0))
            .unwrap_or((0.0, 0.0));
          let (text_left, text_top) =
            row_text_origin_offset(&block, content_left, text_frame_origin);
          let fallback_w = (content_right - text_left).max(160.0);
          let (_, fallback_lh, _, fallback_font) = block_typography(
            &block.kind,
            block.data.get("level").and_then(Value::as_u64).unwrap_or(1),
            16.0,
            "",
          );
          let eff_font = info_opt
            .map(|i| i.font.as_str())
            .filter(|f| !f.is_empty())
            .unwrap_or(fallback_font.as_str());
          let eff_lh = info_opt
            .map(|i| i.line_height)
            .filter(|&h| h > 1.0)
            .unwrap_or(fallback_lh);
          let local_x = e.position.x.0 - text_left;
          let local_y = (e.position.y.0 - text_top).max(0.0);
          let target_x = if e.position.x.0 <= text_left {
            0.0
          } else if e.position.x.0 >= content_right {
            f32::MAX * 0.25
          } else {
            local_x
          };
          if let Some(off) = cache.hit_offset_from_geom(&block.id, &block.text, target_x, local_y) {
            off.min(block_u16_len)
          } else {
            let lines = resolve_lines_for_block(
              info_opt,
              &block.text,
              fallback_w,
              eff_font,
              eff_lh,
              &|f, t| drag_measure(f, t),
            );
            offset_at_point(&lines, target_x, local_y, eff_font, &|f, t| {
              drag_measure(f, t)
            })
            .min(block_u16_len)
          }
        };
        DocPosition::new(idx, off)
      };
      let next = DocSelection::from_positions(anchor, focus_pos);
      crate::page_title_selection::drag_into_body(&bridge_drag, title_drag_anchor, next);
    })
    .child(
      view()
        .w_full()
        .max_w(move || {
          let eff = page_width.get();
          if crate::page_width::is_full_width(eff) {
            Length::from(relative(1.0))
          } else {
            Length::from(px(eff))
          }
        })
        .px_6()
        .relative()
        .child({
          // Keep code, Mermaid and math blocks mounted across in-block typing / Enter /
          // Backspace so it never tears down and rebuilds the whole card, toolbar,
          // overlays, or the source editor being typed in. Other block kinds keep their exact
          // per-block `rev_sig` rebuild path; kind or `li` changes still switch cleanly.
          let br_id_check = bridge.clone();
          let cell_render_key = computed(move || {
            let epoch = doc_epoch.get();
            let block_id = cell_block_id.get()?;
            let rev_sig = br_id_check.block_rev_signal(&block_id);
            let rev = rev_sig.get();
            let block = br_id_check.block_by_id(&block_id)?;
            let kind = effective_block_kind(&block);
            let mounted = crate::atomic_blocks::follows_its_block(kind).then(|| kind.to_owned());
            let li_bits = list_continuation_inset_px(&block).to_bits();
            let has_inline_math = mounted.is_none()
              && block_marks(&block)
                .iter()
                .any(|m| m.kind == "math" && m.end > m.start);
            let math_theme_rev = if has_inline_math {
              (dark_mode.get(), crate::preview_render::preview_rev().get())
            } else {
              (false, 0)
            };
            Some((
              epoch,
              block_id,
              if mounted.is_some() { 0 } else { rev },
              mounted,
              li_bits,
              math_theme_rev,
            ))
          });
          dynamic(move || {
            let Some((_, block_id, _, _, _, _)) = cell_render_key.get() else {
              return view().h(px(1.0)).into_element();
            };
            let idx_now = live_index(at);
            layouts_reg
              .borrow_mut()
              .register_row_ref(&block_id, idx_now, row_ref);
            let Some(block) = bridge.block_by_id(&block_id) else {
              return view().h(px(1.0)).into_element();
            };
            render_block_body(&env, at, block)
          })
        })
        // Scoped non-interactive selection highlight for marquee block selection
        // AND cross-block range selections spanning non-prose blocks (tables,
        // dividers, code blocks, images, boards, Mermaid, math).
        .child(when(
          move || show_block_overlay.get(),
          move || {
            view()
              .test_id("block-selection-overlay")
              .absolute()
              .left(px(20.0))
              .right(px(20.0))
              .top(px(2.5))
              .bottom(px(2.5))
              .rounded(px(4.0))
              .bg(move || palette(dark_mode.get()).selection_bg)
              .pointer_events(PointerEvents::None)
          },
        )),
    )
}

/// Left inset in pixels for a non-list block attached as a child of a list item
/// (`data.li = level`), aligning its left edge with the owning list item's text
/// column (matches `origin/main` Flutter `26.0 + 24.0 * li`).
pub(crate) fn list_continuation_inset_px(block: &EditorBlock) -> f32 {
  block
    .li_level()
    .map(|lv| 26.0 + 24.0 * lv as f32)
    .unwrap_or(0.0)
}

fn render_block_body(env: &BlockRenderEnv, at: Position, block: EditorBlock) -> AnyElement {
  let li_inset = list_continuation_inset_px(&block);
  let kind = effective_block_kind(&block).to_owned();
  let inner = crate::atomic_blocks::render_atomic_block(env, at, &kind, block, |prose| {
    render_prose_block_view(env, at, prose).into_element()
  });
  if li_inset > 0.0 {
    view()
      .test_id("list-nested-block")
      .w_full()
      .pl(px(li_inset))
      .child(inner)
      .into_element()
  } else {
    inner
  }
}

mod inline_runs;
mod lightbox;
mod prose;

pub use crate::block_atomic_views::{parse_svg_aspect_size, render_mermaid_svg_for_theme};
pub use crate::block_code::resolve_code_block_language_display;
use inline_runs::quote_edges_at;
#[cfg(test)]
use inline_runs::quote_group_edges;
pub(crate) use inline_runs::{
  build_inline_runs, mini_chip, render_divider_block_view, render_inline_span,
  split_emoji_font_segments,
};
#[cfg(test)]
use lightbox::compute_image_lightbox_fit;
pub use lightbox::render_lightbox_modal;
use prose::render_prose_block_view;

// ── Callout, Code Editor Styles & Small Helpers ──────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalloutKind {
  Note,
  Tip,
  Important,
  Warning,
  Caution,
}

impl CalloutKind {
  pub fn from_attr(raw: &str) -> Option<Self> {
    match raw.trim().to_ascii_lowercase().as_str() {
      "note" => Some(Self::Note),
      "tip" => Some(Self::Tip),
      "important" => Some(Self::Important),
      "warning" => Some(Self::Warning),
      "caution" => Some(Self::Caution),
      _ => None,
    }
  }

  pub fn label(self) -> &'static str {
    match self {
      Self::Note => "Note",
      Self::Tip => "Tip",
      Self::Important => "Important",
      Self::Warning => "Warning",
      Self::Caution => "Caution",
    }
  }

  pub fn accent(self, dark: bool) -> (Rgba, &'static str) {
    let p = palette(dark);
    match self {
      Self::Note => (p.alert_note, if dark { "#58A6FF" } else { "#0969DA" }),
      Self::Tip => (p.alert_tip, if dark { "#3FB950" } else { "#1A7F37" }),
      Self::Important => (p.alert_important, if dark { "#A371F7" } else { "#8250DF" }),
      Self::Warning => (p.alert_warning, if dark { "#D29922" } else { "#9A6700" }),
      Self::Caution => (p.alert_caution, if dark { "#F85149" } else { "#CF222E" }),
    }
  }
}

pub(crate) fn copy_with_reset(text: String, copied: Signal<bool>, copy_gen: Signal<u64>) {
  drop(set_clipboard_text(text));
  copied.set(true);
  let next_gen = copy_gen.get_untracked().wrapping_add(1);
  copy_gen.set(next_gen);
  spawn(async move {
    timer(Duration::from_millis(1600)).await;
    if copy_gen.get_untracked() == next_gen {
      copied.set(false);
    }
  });
}

fn stroked_icon(color: &str, body: &str) -> Svg {
  svg(ImageSrc::svg_markup(&format!(
    r##"<svg xmlns="http://www.w3.org/2000/svg" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="{color}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"##
  )))
  .w(px(14.0))
  .h(px(14.0))
}

fn icon_lightbulb(c: &str) -> Svg {
  stroked_icon(
    c,
    r##"<path d="M9 18h6"/><path d="M10 22h4"/><path d="M12 2a7 7 0 0 0-4 12.7V17h8v-2.3A7 7 0 0 0 12 2z"/>"##,
  )
}
fn icon_important_badge(c: &str) -> Svg {
  stroked_icon(
    c,
    r##"<circle cx="12" cy="12" r="10"/><line x1="12" y1="8" x2="12" y2="12"/><line x1="12" y1="16" x2="12.01" y2="16"/>"##,
  )
}
fn icon_warning_triangle(c: &str) -> Svg {
  stroked_icon(
    c,
    r##"<path d="M10.3 3.9L1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z"/><line x1="12" y1="9" x2="12" y2="13"/><line x1="12" y1="17" x2="12.01" y2="17"/>"##,
  )
}
fn icon_caution_octagon(c: &str) -> Svg {
  stroked_icon(
    c,
    r##"<polygon points="7.9 2 16.1 2 22 7.9 22 16.1 16.1 22 7.9 22 2 16.1 2 7.9 7.9 2"/><line x1="12" y1="8" x2="12" y2="12"/><line x1="12" y1="16" x2="12.01" y2="16"/>"##,
  )
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn callout_kind_and_svg_viewbox_parsing() {
    assert_eq!(CalloutKind::from_attr("NOTE"), Some(CalloutKind::Note));
    assert_eq!(CalloutKind::from_attr("tip"), Some(CalloutKind::Tip));
    assert_eq!(CalloutKind::from_attr("unknown"), None);
    let (w, h) = parse_svg_aspect_size(r#"<svg viewBox="0 0 800 200"></svg>"#, 680.0, 320.0);
    assert!((w - 680.0).abs() < 1.0);
    assert!((h - 170.0).abs() < 1.0);
  }

  #[test]
  fn quote_group_edges_join_adjacent_quotes_and_break_on_qbreak_or_callout() {
    let q1 = EditorBlock::new("q1", "quote", "line 1");
    let q2 = EditorBlock::new("q2", "quote", "line 2");
    let mut q3_break = EditorBlock::new("q3", "quote", "separate quote");
    q3_break.data = serde_json::json!({ "qbreak": true });
    let mut q4_callout = EditorBlock::new("q4", "quote", "note");
    q4_callout.data = serde_json::json!({ "alert": "note" });

    assert_eq!(quote_group_edges(None, &q1, Some(&q2)), (false, true));
    assert_eq!(
      quote_group_edges(Some(&q1), &q2, Some(&q3_break)),
      (true, false)
    );
    assert_eq!(
      quote_group_edges(Some(&q2), &q3_break, Some(&q4_callout)),
      (false, false)
    );
    assert_eq!(
      quote_group_edges(Some(&q3_break), &q4_callout, None),
      (false, false)
    );
  }

  #[test]
  fn list_continuation_inset_matches_list_text_column() {
    let plain = EditorBlock::new("b0", "code_block", "fn main() {}");
    assert_eq!(list_continuation_inset_px(&plain), 0.0);

    for (li, expected) in [(0u32, 26.0f32), (1, 50.0), (2, 74.0)] {
      let mut blk = EditorBlock::new("b1", "code_block", "let x = 1;");
      blk.data = serde_json::json!({ "li": li });
      assert_eq!(list_continuation_inset_px(&blk), expected);
    }
  }

  #[test]
  fn row_text_origin_offset_accounts_for_code_block_quote_and_list_padding() {
    let mut code = EditorBlock::new("c0", "code_block", "fn main() {}");
    assert_eq!(
      row_text_origin_offset(&code, 100.0, (0.0, 0.0)),
      (114.0, 20.0)
    );

    code.data = serde_json::json!({ "lineNumbers": true, "li": 0, "title": "demo.rs" });
    assert_eq!(
      row_text_origin_offset(&code, 100.0, (0.0, 0.0)),
      (168.0, 42.0)
    );

    let quote = EditorBlock::new("q0", "quote", "cited");
    assert_eq!(
      row_text_origin_offset(&quote, 100.0, (0.0, 0.0)),
      (117.0, 8.0)
    );

    let mut bullet = EditorBlock::new("l0", "bulleted_list", "item");
    bullet.data = serde_json::json!({ "indent": 1 });
    assert_eq!(
      row_text_origin_offset(&bullet, 100.0, (0.0, 2.0)),
      (150.0, 2.0)
    );
  }

  #[test]
  fn mermaid_cjk_svg_rasterizes_dark_text_pixels() {
    let src = "flowchart LR\n  P0[阶段0 准备与到货验收] --> P1[阶段1 上架与布线]";
    let svg = render_mermaid_svg_for_theme(src, false).expect("merman should render flowchart");
    assert!(
      svg.contains("阶段0"),
      "SVG should contain Chinese label text"
    );
    assert!(
      svg.contains("<text"),
      "resvg-safe Mermaid SVG should contain <text> nodes"
    );
    let raster = nsh_core::svg::rasterize(svg.as_bytes(), 900)
      .expect("nsh_core::svg::rasterize should rasterize Mermaid SVG");
    let dark_pixels = raster
      .pixels
      .as_chunks::<4>()
      .0
      .iter()
      .filter(|px| px[3] > 200 && px[0] < 80 && px[1] < 80 && px[2] < 80)
      .count();
    assert!(
      dark_pixels > 150,
      "Chinese Mermaid labels must render visible dark glyph pixels (got {dark_pixels} dark pixels on {}x{}, svg snippet: {})",
      raster.width,
      raster.height,
      &svg[..svg.len().min(600)]
    );
  }

  #[test]
  fn build_inline_runs_marks_highlight_and_combinations() {
    let marks = vec![
      EditorMark::new(2, 6, "highlight"),
      EditorMark::new(2, 4, "bold"),
    ];
    let runs = build_inline_runs("这是核心重点内容", &marks, None);
    assert_eq!(runs.len(), 4);
    assert_eq!(runs[0].text, "这是");
    assert!(!runs[0].highlight);
    assert_eq!(runs[1].text, "核心");
    assert!(runs[1].highlight && runs[1].bold);
    assert_eq!(runs[2].text, "重点");
    assert!(runs[2].highlight && !runs[2].bold);
    assert_eq!(runs[3].text, "内容");
    assert!(!runs[3].highlight);
  }

  #[test]
  fn build_inline_runs_isolates_keycap_and_vs16_emoji_without_changing_text() {
    let sample = "1️⃣ 低时延 & 2️⃣ 高带宽 ⚠️ ❤️‍🔥 123 #️⃣ *️⃣ 1\u{20E3}";
    let segs = split_emoji_font_segments(sample);
    assert_eq!(
      segs,
      vec![
        ("1\u{FE0F}\u{20E3}", true),
        (" 低时延 & ", false),
        ("2\u{FE0F}\u{20E3}", true),
        (" 高带宽 ", false),
        ("\u{26A0}\u{FE0F}", true),
        (" ", false),
        ("\u{2764}\u{FE0F}\u{200D}\u{1F525}", true),
        (" 123 ", false),
        ("#\u{FE0F}\u{20E3}", true),
        (" ", false),
        ("*\u{FE0F}\u{20E3}", true),
        (" ", false),
        ("1\u{20E3}", true),
      ]
    );
    // Concatenating all inline runs must reproduce the original string byte-for-byte.
    let runs = build_inline_runs(sample, &[], None);
    let joined: String = runs.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(joined, sample);
    assert!(runs[0].emoji);
    assert!(!runs[1].emoji);
    assert!(runs[2].emoji);

    // Ordinary prose without VS16 or U+20E3 takes the zero-split fast path.
    let plain = "普通中文 123 👇 👉";
    assert_eq!(split_emoji_font_segments(plain), vec![(plain, false)]);
  }

  #[cfg(target_os = "windows")]
  #[test]
  fn windows_dwrite_keycap_emoji_span_measures_as_single_cluster() {
    use nsh_core::{
      AttributedText, FontFamily, ResolvedTextStyle, TextEngine, TextPosition, TextSpan,
    };

    let engine = nsh_platform_windows::DWriteTextEngine::default();
    let sample = "1\u{FE0F}\u{20E3} 低时延";
    let keycap_end = "1\u{FE0F}\u{20E3}".encode_utf16().count() as u32;
    let total_end = sample.encode_utf16().count() as u32;

    let mut emoji_style = ResolvedTextStyle {
      font_size: px(20.0),
      font_weight: 400,
      ..Default::default()
    };
    emoji_style.font_family = Some(FontFamily::new(crate::mica_theme::EMOJI_FONT_FAMILY));
    let heading_style = ResolvedTextStyle {
      font_size: px(20.0),
      font_weight: 600,
      ..Default::default()
    };

    let t = AttributedText {
      text: sample.to_owned(),
      spans: vec![
        TextSpan {
          start: 0,
          end: keycap_end,
          style: emoji_style,
        },
        TextSpan {
          start: keycap_end,
          end: total_end,
          style: heading_style,
        },
      ],
      ..Default::default()
    };
    let prepared = engine.prepare(&t);
    let measured = engine.measure(&prepared, None);
    let layout = engine.layout(&prepared, measured);
    let caret_after = engine
      .caret_rect(
        &layout,
        TextPosition::new(keycap_end, nsh_core::Affinity::Downstream),
      )
      .expect("caret rect after keycap must resolve");
    let caret_mid = engine
      .caret_rect(
        &layout,
        TextPosition::new(1, nsh_core::Affinity::Downstream),
      )
      .expect("caret rect inside keycap must resolve");
    // In `Segoe UI Emoji` at 20px, `1️⃣` is shaped as one atomic cluster:
    // offset 1 (mid-cluster) snaps to cluster edge 0.0 (NOT split at '1' ~11px!),
    // and the end of the cluster advances ~1em (~18..34px).
    assert!(
      caret_mid.origin.x.0.abs() < 0.5,
      "1️⃣ must be shaped as a single atomic cluster (offset 1 should snap to x=0, not split onto Segoe UI), got mid_x={} end_x={}",
      caret_mid.origin.x.0,
      caret_after.origin.x.0
    );
    assert!(
      caret_after.origin.x.0 >= 16.0 && caret_after.origin.x.0 <= 34.0,
      "expected unified Segoe UI Emoji keycap advance at 20px, got x={}",
      caret_after.origin.x.0
    );
  }

  #[test]
  fn resolve_link_target_validates_external_mica_and_rejects_unsafe_schemes() {
    assert_eq!(
      resolve_link_target("https://docs.nvidia.com/dgx/"),
      Some(LinkTarget::ExternalUrl(
        "https://docs.nvidia.com/dgx/".to_owned()
      ))
    );
    assert_eq!(
      resolve_link_target("www.example.com/docs"),
      Some(LinkTarget::ExternalUrl(
        "https://www.example.com/docs".to_owned()
      ))
    );
    let page_id = uuid::Uuid::new_v4();
    assert_eq!(
      resolve_link_target(&format!("mica://page/{page_id}")),
      Some(LinkTarget::MicaPage(page_id))
    );
    assert_eq!(resolve_link_target("javascript:alert(1)"), None);
    assert_eq!(resolve_link_target("data:text/html,hi"), None);
    assert_eq!(resolve_link_target("   "), None);
  }

  #[test]
  fn hit_link_in_lines_hits_link_rect_and_ignores_trailing_blank_margin() {
    let text = "https://docs.nvidia.com/dgx/";
    let mut link = EditorMark::new(0, utf16_len(text), "link");
    link.href = Some(text.to_owned());
    let marks = vec![link];
    let measure = |_: &str, s: &str| Points((s.chars().count() as f32) * 8.0);
    let lines = crate::text_geometry::synthesize_wrapped_lines(
      text,
      600.0,
      "400 15px sans-serif",
      24.0,
      &measure,
    );
    // Inside the link text (width ~224px) -> hits link
    assert_eq!(
      hit_link_in_lines(
        &lines,
        text,
        &marks,
        64.0,
        10.0,
        "400 15px sans-serif",
        24.0,
        &measure
      )
      .as_deref(),
      Some(text)
    );
    // Blank whitespace well to the right of the link -> returns None so user can click end-of-line
    assert_eq!(
      hit_link_in_lines(
        &lines,
        text,
        &marks,
        320.0,
        10.0,
        "400 15px sans-serif",
        24.0,
        &measure
      ),
      None
    );
  }

  #[test]
  fn resolve_code_block_language_display_detects_bash_and_hides_auto() {
    let bash_cmd = "ping -D 8.8.8.8 | tee -a /tmp/fgt_upgrade_ping_$(date +%Y%m%d_%H%M).log";
    assert_eq!(
      resolve_code_block_language_display("", bash_cmd),
      ("bash".to_string(), "bash".to_string())
    );
    assert_eq!(
      resolve_code_block_language_display("auto", bash_cmd),
      ("bash".to_string(), "bash".to_string())
    );
    assert_eq!(
      resolve_code_block_language_display("", ""),
      ("plaintext".to_string(), "plain".to_string())
    );
    assert_eq!(
      resolve_code_block_language_display("plain", bash_cmd),
      ("plain".to_string(), "plain".to_string())
    );
    assert_eq!(
      resolve_code_block_language_display("python", bash_cmd),
      ("python".to_string(), "python".to_string())
    );
  }

  #[test]
  fn compute_image_lightbox_fit_preserves_small_images_and_fits_large_without_card_margin() {
    // Small image renders at crisp 1:1 natural size rather than stretching into a fixed card.
    assert_eq!(
      compute_image_lightbox_fit(Some((420.0, 260.0)), (1280.0, 820.0)),
      (420.0, 260.0)
    );
    // Large landscape image scales proportionally inside viewport minus comfortable edge margin.
    let (w, h) = compute_image_lightbox_fit(Some((2400.0, 1200.0)), (1280.0, 820.0));
    assert!(
      (w - 1200.0).abs() < 0.5 && (h - 600.0).abs() < 0.5,
      "got ({w}, {h})"
    );
    // Unloaded fallback uses bounded default size.
    assert_eq!(
      compute_image_lightbox_fit(None, (1280.0, 820.0)),
      (720.0, 480.0)
    );
  }

  #[test]
  fn build_inline_runs_marks_footnote_for_superscript_alignment() {
    let marks = vec![EditorMark {
      start: 4,
      end: 7,
      kind: "footnote".to_string(),
      href: None,
      title: None,
    }];
    let runs = build_inline_runs("Text[1] tail", &marks, None);
    assert_eq!(runs.len(), 3);
    assert!(!runs[0].footnote && runs[0].text == "Text");
    assert!(runs[1].footnote && runs[1].text == "[1]");
    assert!(!runs[2].footnote && runs[2].text == " tail");
  }
}
