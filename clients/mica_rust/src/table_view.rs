//! Rich WYSIWYG table block renderer aligned with Mica's legacy table UX (`CAP-05`):
//! - **Zero visual shift on cell click**: focused & unfocused cells share the exact same
//!   wrapped rich `text()` (`build_inline_runs` + `EventKind::TextLayout`), inheriting row
//!   background (`table_header_bg` on header, subtle `table_stripe_bg` zebra striping on even data rows) and font weight (`SEMIBOLD` on header) while
//!   overlaying a crisp blinking caret, inline selection highlight, and a transparent
//!   caret-anchored IME `input()` proxy. Inline marks (`**bold**`, `` `code` ``, etc.) are
//!   preserved and shifted across edits via `splice_cell_marks`.
//! - **Full-height column resize handles across all rows**: every inner vertical divider
//!   (`1..col_count`) and the rightmost table edge (`col_count`) spans the full table grid
//!   height with `Cursor::ColResize`, live accent preview line, and persisted `SetColumnWidths`
//!   / `SetTableWidth`.
//! - **Proportional horizontal scrollbar**: tables wider than the page column (or manually
//!   widened past viewport) scroll smoothly horizontally with a visible `Axis::Horizontal`
//!   scrollbar beneath the table.
//! - **Legacy table chrome**: top-left corner anchor menu (`⋮⋮`), per-column top anchor pill
//!   with `overlay()` column menu, per-row left anchor pill with `overlay()` row menu, and
//!   right/bottom expand (`+`) bars hugging the outside of the grid.

use crate::i18n::{t, text, tf, ui};
use std::{
  borrow::Cow,
  cell::{Cell, RefCell},
  rc::Rc,
  time::Duration,
};

use mica_editor::{
  EditorBlock, TableCell, TableModel, TableNavDirection, TableOp, TableTextRange,
  marks::EditorMark, utf16::utf16_len,
};
use nsh_base::{ScrollbarMode, button, scrollbar};
use nsh_core::{
  PanActivation, SubmitBehavior, TextLine, TouchEvent, TouchPhase,
  color::Rgba,
  element::{
    Align, Composition, ElementRef, Placement, PointerEvents, Selection, element_ref, input,
    overlay, scroll, set_clipboard_text, text_measurer, view,
  },
  geometry::{Axis, Bounds, Point, Points, px},
  keymap::When,
  prelude::*,
};

use crate::{
  block_views::{
    BlockRenderEnv, OpenMicaPageCallback, TRANSPARENT_RGBA, build_inline_runs, hit_link_in_lines,
    live_index, open_editor_link, render_inline_span,
  },
  editor_bridge::MicaDocumentBridge,
  editor_keys::{EDITOR_KEYS, EditorKeyAction},
  mica_theme::palette,
  table_cell_keys::{CellSelection, bind_cell_selection_keys, caret_after_edit},
  text_geometry::{
    caret_rect_for_offset, lines_usable_for_text, offset_at_point, selection_rects_for_range,
    synthesize_wrapped_lines,
  },
};

const LEFT_GUTTER_PX: f32 = 16.0;
const TOP_GUTTER_PX: f32 = 12.0;
const RIGHT_ADD_GAP_PX: f32 = 4.0;
const RIGHT_ADD_BAR_W_PX: f32 = 10.0;
const RIGHT_ADD_W_PX: f32 = RIGHT_ADD_GAP_PX + RIGHT_ADD_BAR_W_PX;
const BOTTOM_ADD_GAP_PX: f32 = 2.0;
const BOTTOM_ADD_H_PX: f32 = 10.0;
const PROSE_STANDARD_MT_PX: f32 = 3.0;
const PROSE_STANDARD_MB_PX: f32 = 4.0;
const MAX_TABLE_WIDTH_FACTOR: f32 = 4.0;

#[derive(Clone, Debug, PartialEq)]
struct LiveResizeDrag {
  divider_col: usize,
  start_page_x: f32,
  start_col_pxs: Vec<f32>,
  current_col_pxs: Vec<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TableMenuKind {
  Table,
  Row(usize),
  Col(usize),
}

const MIN_CONTENT_COL_PX: f32 = 64.0;
const CELL_HORIZONTAL_CHROME_PX: f32 = 34.0;

fn visual_cell_content_px(cell: &TableCell, is_header: bool) -> f32 {
  let text = cell.text.trim();
  if text.is_empty() {
    return MIN_CONTENT_COL_PX;
  }
  let mut max_line_px = 0.0_f32;
  let mut cur_line_px = 0.0_f32;
  let mut u16_pos = 0u32;
  let mut active_code_span = false;

  for ch in text.chars() {
    let ch_u16 = ch.len_utf16() as u32;
    if ch == '\n' {
      max_line_px = max_line_px.max(cur_line_px);
      cur_line_px = 0.0;
      active_code_span = false;
      u16_pos += ch_u16;
      continue;
    }
    let in_code = cell
      .marks
      .iter()
      .any(|m| m.kind == "code" && m.start <= u16_pos && u16_pos < m.end);
    if in_code && !active_code_span {
      // Inline code pill adds `px(3.0)` on both sides.
      cur_line_px += 6.0;
    }
    active_code_span = in_code;

    let in_bold = is_header
      || cell
        .marks
        .iter()
        .any(|m| m.kind == "bold" && m.start <= u16_pos && u16_pos < m.end);

    let adv = if in_code {
      if ch.is_ascii() { 7.2_f32 } else { 13.5_f32 }
    } else if !ch.is_ascii() {
      14.2_f32
    } else if matches!(
      ch,
      ' '
        | '.'
        | ','
        | ':'
        | ';'
        | '/'
        | '-'
        | '('
        | ')'
        | '['
        | ']'
        | '!'
        | '|'
        | 'i'
        | 'l'
        | 'I'
        | 't'
        | 'f'
        | 'j'
        | 'r'
        | '1'
    ) {
      5.2_f32
    } else if ch.is_ascii_uppercase() || matches!(ch, '%' | '@' | '&' | '#' | '~' | '=') {
      9.0_f32
    } else {
      7.8_f32
    };
    cur_line_px += if in_bold && !in_code { adv * 1.06 } else { adv };
    u16_pos += ch_u16;
  }
  max_line_px = max_line_px.max(cur_line_px);
  (max_line_px + CELL_HORIZONTAL_CHROME_PX).max(MIN_CONTENT_COL_PX)
}

fn has_custom_column_widths(model: &TableModel) -> bool {
  let col_count = model.rows.first().map_or(0, Vec::len).max(1);
  let is_default_uniform = model.widths.iter().all(|&w| (w - 1.0).abs() <= 1e-4);
  model.widths.len() == col_count && col_count > 1 && !is_default_uniform
}

fn compute_column_max_content_pxs(model: &TableModel) -> Vec<f32> {
  let col_count = model.rows.first().map_or(0, Vec::len).max(1);
  let mut max_px = vec![MIN_CONTENT_COL_PX; col_count];
  for (r_idx, row) in model.rows.iter().enumerate() {
    for (c_idx, cell) in row.iter().enumerate().take(col_count) {
      let px = visual_cell_content_px(cell, r_idx == 0);
      if px > max_px[c_idx] {
        max_px[c_idx] = px;
      }
    }
  }
  max_px
}

/// Distributes `total_width` pixels across columns using CSS `table-layout: auto`
/// water-filling capped at each column's true single-line `max_content_px`:
/// - When every column fits on a single line (`sum(req) <= total_width`), short key
///   columns stay compact near their natural pixel width and extra slack flows mostly
///   to long content columns (or proportionally on small/symmetric tables).
/// - When wrapping is needed (`sum(req) > total_width`), short columns whose single-line
///   need is at or below the fair share are locked to their exact `max_content_px` (zero
///   dead whitespace, zero unnecessary wrapping), and all remaining width is distributed
///   among the long wrapping columns without ever stretching a column past its content need.
pub fn distribute_adaptive_col_pixels(max_content_pxs: &[f32], total_width: f32) -> Vec<f32> {
  let n = max_content_pxs.len();
  if n == 0 {
    return Vec::new();
  }
  let total = total_width.max(n as f32 * 40.0);
  if n == 1 {
    return vec![total];
  }
  let req: Vec<f32> = max_content_pxs
    .iter()
    .map(|&p| p.max(MIN_CONTENT_COL_PX))
    .collect();
  let sum_req: f32 = req.iter().sum();

  if sum_req <= total {
    let extra = total - sum_req;
    let min_r = req.iter().copied().fold(f32::INFINITY, f32::min);
    let max_r = req.iter().copied().fold(0.0_f32, f32::max);
    let asymmetric = max_r >= 320.0 && max_r >= min_r * 2.0;
    let weights: Vec<f32> = req
      .iter()
      .map(|&r| if asymmetric { r * r } else { r })
      .collect();
    let w_sum: f32 = weights.iter().sum::<f32>().max(0.001);
    return req
      .iter()
      .zip(weights.iter())
      .map(|(&r, &w)| r + extra * (w / w_sum))
      .collect();
  }

  let mut fixed = vec![false; n];
  let mut out = vec![0.0_f32; n];
  let mut budget = total;
  let mut remaining = n;

  loop {
    if remaining == 0 {
      break;
    }
    let fair = budget / remaining as f32;
    let mut locked_any = false;
    for i in 0..n {
      if !fixed[i] && req[i] <= fair {
        out[i] = req[i];
        fixed[i] = true;
        budget = (budget - req[i]).max(0.0);
        remaining -= 1;
        locked_any = true;
      }
    }
    if !locked_any {
      break;
    }
  }

  if remaining > 0 {
    let floor = MIN_CONTENT_COL_PX.min(budget / remaining as f32);
    loop {
      let mut weight_sum = 0.0_f32;
      for i in 0..n {
        if !fixed[i] {
          weight_sum += req[i].powf(0.85);
        }
      }
      let weight_sum = weight_sum.max(0.001);
      let mut clamped_any = false;
      for i in 0..n {
        if !fixed[i] {
          let w = budget * (req[i].powf(0.85) / weight_sum);
          if w > req[i] {
            out[i] = req[i];
            fixed[i] = true;
            budget = (budget - req[i]).max(0.0);
            remaining -= 1;
            clamped_any = true;
          } else if w < floor {
            out[i] = floor;
            fixed[i] = true;
            budget = (budget - floor).max(0.0);
            remaining -= 1;
            clamped_any = true;
          }
        }
      }
      if !clamped_any || remaining == 0 {
        if remaining > 0 {
          let mut rem_w_sum = 0.0_f32;
          for i in 0..n {
            if !fixed[i] {
              rem_w_sum += req[i].powf(0.85);
            }
          }
          let rem_w_sum = rem_w_sum.max(0.001);
          for i in 0..n {
            if !fixed[i] {
              out[i] = budget * (req[i].powf(0.85) / rem_w_sum);
            }
          }
        }
        break;
      }
    }
  }

  let actual_sum: f32 = out.iter().sum();
  if actual_sum > 0.001 && (actual_sum - total).abs() > 0.05 {
    let scale = total / actual_sum;
    for w in &mut out {
      *w *= scale;
    }
  }
  out
}

/// Computes content-adaptive column layout for a GFM table:
/// - Default tables (`model.table_width == 1.0`) fit the page column width cleanly without
///   overflowing (`use_horizontal_scroll == false`); only tables explicitly widened past
///   page width (`model.table_width > 1.0`) or very wide `>= 7` column tables enable overflow.
/// - Respects user-adjusted `model.widths` whenever they deviate from the default `[1.0; N]`.
/// - Otherwise measures every column's true single-line pixel requirement (`max_content_px`,
///   CJK + inline-code aware) and distributes widths via `distribute_adaptive_col_pixels` so
///   narrow key/timestamp columns stay compact while long content columns get the rest.
/// - Returns `(use_horizontal_scroll, col_shares, max_content_pixels)`.
pub fn compute_adaptive_table_layout(model: &TableModel) -> (bool, Vec<f32>, Vec<f32>) {
  let col_count = model.rows.first().map_or(0, Vec::len).max(1);
  let has_custom_widths = has_custom_column_widths(model);
  let max_content_pxs = compute_column_max_content_pxs(model);
  let clamped_natural_total: f32 = max_content_pxs.iter().map(|&p| p.min(320.0)).sum();

  // Tables with <= 6 columns fit page width cleanly by default unless manually
  // widened (`table_width > 1.0`). Very wide tables (>= 7 columns whose natural
  // width exceeds 960px) automatically enable horizontal scrolling so cells are
  // never crushed into unreadable single-character vertical columns.
  let wide_table = model.table_width > 1.001 || (col_count >= 7 && clamped_natural_total > 960.0);

  if has_custom_widths {
    let mut weights: Vec<f32> = model.widths.iter().map(|&w| (w as f32).max(0.01)).collect();
    let sum: f32 = weights.iter().sum::<f32>().max(0.001);
    let floor = (0.02_f32).min(0.5 / col_count as f32);
    for w in &mut weights {
      *w = (*w / sum).max(floor);
    }
    let norm: f32 = weights.iter().sum::<f32>().max(0.001);
    let shares: Vec<f32> = weights.into_iter().map(|w| w / norm).collect();
    let col_pixels: Vec<f32> = shares
      .iter()
      .map(|&s| (s * clamped_natural_total).max(48.0))
      .collect();
    return (wide_table, shares, col_pixels);
  }

  let reference_grid_w = 800.0_f32.max(col_count as f32 * 100.0);
  let ref_pxs = distribute_adaptive_col_pixels(&max_content_pxs, reference_grid_w);
  let ref_sum: f32 = ref_pxs.iter().sum::<f32>().max(0.001);
  let shares: Vec<f32> = ref_pxs.into_iter().map(|w| w / ref_sum).collect();
  (wide_table, shares, max_content_pxs)
}

/// Shifts & preserves UTF-16 inline [`EditorMark`]s when a cell's plain text is edited
/// from `old_text` to `new_text`, avoiding formatting loss in WYSIWYG cell editing.
pub fn splice_cell_marks(
  old_text: &str,
  old_marks: &[EditorMark],
  new_text: &str,
) -> Vec<EditorMark> {
  if old_marks.is_empty() || new_text.is_empty() {
    return Vec::new();
  }
  if old_text == new_text {
    return old_marks.to_vec();
  }

  let old_chars: Vec<(usize, char)> = old_text.char_indices().collect();
  let new_chars: Vec<(usize, char)> = new_text.char_indices().collect();

  let mut prefix_c = 0usize;
  while prefix_c < old_chars.len()
    && prefix_c < new_chars.len()
    && old_chars[prefix_c].1 == new_chars[prefix_c].1
  {
    prefix_c += 1;
  }

  let mut suffix_c = 0usize;
  while suffix_c < (old_chars.len() - prefix_c)
    && suffix_c < (new_chars.len() - prefix_c)
    && old_chars[old_chars.len() - 1 - suffix_c].1 == new_chars[new_chars.len() - 1 - suffix_c].1
  {
    suffix_c += 1;
  }

  let old_prefix_bytes = if prefix_c < old_chars.len() {
    old_chars[prefix_c].0
  } else {
    old_text.len()
  };
  let old_del_end_idx = old_chars.len() - suffix_c;
  let old_del_end_bytes = if old_del_end_idx < old_chars.len() {
    old_chars[old_del_end_idx].0
  } else {
    old_text.len()
  };
  let new_ins_end_idx = new_chars.len() - suffix_c;
  let new_ins_end_bytes = if new_ins_end_idx < new_chars.len() {
    new_chars[new_ins_end_idx].0
  } else {
    new_text.len()
  };

  let prefix_u16 = utf16_len(&old_text[..old_prefix_bytes]);
  let old_del_end_u16 = utf16_len(&old_text[..old_del_end_bytes]);
  let new_ins_end_u16 = utf16_len(&new_text[..new_ins_end_bytes]);
  let delta = new_ins_end_u16 as isize - old_del_end_u16 as isize;
  let new_total_u16 = utf16_len(new_text);

  let mut out = Vec::with_capacity(old_marks.len());
  for m in old_marks {
    let mut next = m.clone();
    if m.end <= prefix_u16 {
      // Strictly before edit: keep untouched.
    } else if m.start >= old_del_end_u16 {
      next.start = (m.start as isize + delta).clamp(0, new_total_u16 as isize) as u32;
      next.end = (m.end as isize + delta).clamp(0, new_total_u16 as isize) as u32;
    } else {
      // Overlapping edit: anchor start if before edit, shift end by delta.
      next.start = if m.start <= prefix_u16 {
        m.start
      } else {
        new_ins_end_u16.min(new_total_u16)
      };
      next.end = if m.end <= old_del_end_u16 {
        prefix_u16.min(new_total_u16)
      } else {
        (m.end as isize + delta).clamp(0, new_total_u16 as isize) as u32
      };
    }
    if next.start < next.end {
      out.push(next);
    }
  }
  out
}

/// Computes resized adjacent column shares when dragging divider `c` (`1..col_count`) by `dx`.
pub fn apply_column_divider_drag(
  shares: &[f32],
  col: usize,
  dx: f32,
  grid_w: f32,
) -> Option<Vec<f64>> {
  if col == 0 || col >= shares.len() || dx.abs() < 3.0 {
    return None;
  }
  let tw = grid_w.max(120.0);
  let delta_frac = (dx / tw) as f64;
  let mut next: Vec<f64> = shares.iter().map(|&w| w as f64).collect();
  let min_w = (60.0_f64 / tw as f64).clamp(0.06, 0.25);
  let pair = next[col - 1] + next[col];
  let left_w = (next[col - 1] + delta_frac).clamp(min_w, (pair - min_w).max(min_w));
  next[col - 1] = left_w;
  next[col] = (pair - left_w).max(min_w);
  Some(next)
}

/// Computes live per-column pixel widths while dragging either an inner divider
/// (`1..col_count`) or the rightmost table edge (`col_count`) by `dx` pixels:
/// - Inner divider (`1..col_count`): redistributes width between columns `c - 1` and `c`
///   keeping total table width fixed while column `c` has room above `min_col_px`; if
///   dragged right past column `c`'s floor, smoothly expands total table width (allowing
///   drag-to-overflow past the page column).
/// - Rightmost edge (`col_count`): widens or narrows the last column 1:1 with the pointer
///   (allowing expansion past page width up to `max_grid_w`); when narrowing past the last
///   column's floor, proportionally trims remaining slack from earlier columns.
pub fn compute_live_column_drag(
  start_col_pxs: &[f32],
  divider_col: usize,
  dx: f32,
  min_col_px: f32,
  max_grid_w: f32,
) -> Vec<f32> {
  let n = start_col_pxs.len();
  if n == 0 || divider_col == 0 || divider_col > n {
    return start_col_pxs.to_vec();
  }
  let mut next = start_col_pxs.to_vec();
  let start_total: f32 = start_col_pxs.iter().sum();
  let max_total = max_grid_w.max(start_total);

  if divider_col == n {
    let last = n - 1;
    if dx >= 0.0 {
      let add = dx.min((max_total - start_total).max(0.0));
      next[last] += add;
    } else {
      let want_shrink = -dx;
      let last_slack = (next[last] - min_col_px).max(0.0);
      let take_last = want_shrink.min(last_slack);
      next[last] -= take_last;
      let rem = want_shrink - take_last;
      if rem > 0.0 && last > 0 {
        let other_slack: f32 = next[..last]
          .iter()
          .map(|&w| (w - min_col_px).max(0.0))
          .sum();
        if other_slack > 0.001 {
          let ratio = (rem / other_slack).min(1.0);
          for w in &mut next[..last] {
            let slack = (*w - min_col_px).max(0.0);
            *w -= slack * ratio;
          }
        }
      }
    }
    return next;
  }

  let left = divider_col - 1;
  let right = divider_col;
  if dx < 0.0 {
    let shrink = (-dx).min((next[left] - min_col_px).max(0.0));
    next[left] -= shrink;
    next[right] += shrink;
  } else if dx > 0.0 {
    let borrow = dx.min((next[right] - min_col_px).max(0.0));
    next[left] += borrow;
    next[right] -= borrow;
    let overflow = dx - borrow;
    if overflow > 0.0 {
      let extra = overflow.min((max_total - start_total).max(0.0));
      next[left] += extra;
    }
  }
  next
}

use crate::floating_menu::{menu_divider, menu_item as table_menu_item};

fn grip_dots_svg(color: &str) -> impl IntoElement {
  nsh_core::element::svg(nsh_core::element::ImageSrc::svg_markup(&format!(
    r##"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="12" viewBox="0 0 16 16" fill="{color}"><circle cx="5.5" cy="3.5" r="1.25"/><circle cx="10.5" cy="3.5" r="1.25"/><circle cx="5.5" cy="8" r="1.25"/><circle cx="10.5" cy="8" r="1.25"/><circle cx="5.5" cy="12.5" r="1.25"/><circle cx="10.5" cy="12.5" r="1.25"/></svg>"##
  )))
  .w(px(12.0))
  .h(px(12.0))
}

/// Renders a GFM `table` block with WYSIWYG cell editing, full-height column resize
/// handles across all rows, horizontal scrollbar, and legacy top/left anchor menus +
/// right/bottom `+` expand bars.
pub(crate) fn render_table_block_view(
  env: &BlockRenderEnv,
  at: Position,
  block: EditorBlock,
) -> impl IntoElement {
  let init_idx = live_index(at);
  let dark_mode = env.dark_mode;
  let bridge = env.bridge.clone();
  let focused_cell = env.focused_table_cell;
  let table_selection = env.table_selection;
  let table_drag_anchor = env.table_drag_anchor;
  let marquee_selected = env.marquee_selected;
  let drag_anchor = env.drag_anchor;
  let editor_focused = env.editor_focused;
  let block_id = block.id.clone();

  follow_replaced_table(&bridge, focused_cell, table_selection, table_drag_anchor);
  keep_table_focus_inside(&bridge, focused_cell, table_selection);

  let model = TableModel::from_block_data(&block.data);
  let row_count = model.rows.len().max(1);
  let col_count = model.rows.first().map_or(0, Vec::len).max(1);
  let custom_col_widths = has_custom_column_widths(&model);
  let (_wide_table, col_shares, col_max_content_pxs) = compute_adaptive_table_layout(&model);
  let model_table_width = model.table_width as f32;
  let model_aligns: Vec<String> = (0..col_count)
    .map(|c| model.align_for(c).to_owned())
    .collect();

  // Interactive chrome state
  let hovered_table = signal(false);
  let hovered_cell: Signal<Option<(usize, usize)>> = signal(None);
  let hovered_row_handle: Signal<Option<usize>> = signal(None);
  let hovered_col_handle: Signal<Option<usize>> = signal(None);
  let hovered_resize_col: Signal<Option<usize>> = signal(None);
  let live_drag: Signal<Option<LiveResizeDrag>> = signal(None);
  let open_menu: Signal<Option<TableMenuKind>> = signal(None);
  let init_vp_w = {
    let pw = env.page_width.get_untracked();
    if pw > 200.0 {
      pw + LEFT_GUTTER_PX + RIGHT_ADD_W_PX
    } else {
      720.0_f32
    }
  };
  let viewport_w = signal(init_vp_w);

  // Dismiss any open table/row/column overlay menu on Escape or when focusing a cell.
  effect(move || {
    if open_menu.get().is_none() {
      return;
    }
    on_key_with(
      "escape",
      KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
      },
      move |_| {
        open_menu.set(None);
      },
    );
  });
  effect(move || {
    if focused_cell.get().is_some() && open_menu.get_untracked().is_some() {
      open_menu.set(None);
    }
  });

  // Local caret blink signal active while any cell of THIS table has focus.
  let table_caret_blink = signal(true);
  let blink_reset_rev = signal(0u64);
  {
    let bid_blink = block_id.clone();
    let task_slot: Rc<RefCell<Option<Spawned<()>>>> = Rc::new(RefCell::new(None));
    let task_cleanup = task_slot.clone();
    cleanup(move || {
      if let Some(t) = task_cleanup.borrow_mut().take() {
        t.cancel();
      }
    });
    effect(move || {
      let _ = blink_reset_rev.get();
      let active_here = focused_cell
        .get()
        .as_ref()
        .is_some_and(|(id, _, _)| id == &bid_blink);
      if let Some(prev) = task_slot.borrow_mut().take() {
        prev.cancel();
      }
      if !active_here {
        table_caret_blink.set(false);
        return;
      }
      table_caret_blink.set(true);
      let task = set_interval(Duration::from_millis(530), move || {
        table_caret_blink.update(|b| *b = !*b);
      });
      *task_slot.borrow_mut() = Some(task);
    });
  }

  let h_scroll_ref = element_ref();
  let corner_ref = element_ref();
  let col_handle_refs: Vec<ElementRef> = (0..col_count).map(|_| element_ref()).collect();
  let row_handle_refs: Vec<ElementRef> = (0..row_count).map(|_| element_ref()).collect();

  // Exact reactive per-column pixel widths and total table grid width:
  // - Default (`model_table_width == 1.0`) fits the page column cleanly (`avail`) for
  //   normal tables, and automatically expands past `avail` (activating the bottom
  //   horizontal scrollbar) when there are too many columns or the viewport is narrow
  //   so no column is crushed below a readable width (`MIN_AUTO_READABLE_COL_PX`).
  // - While dragging any inner divider or the rightmost edge, `live_drag` drives column
  //   widths and text reflow at 60fps in real time without touching the CRDT undo stack.
  const MIN_AUTO_READABLE_COL_PX: f32 = 100.0;
  let shares_for_memo = col_shares.clone();
  let max_pxs_for_memo = col_max_content_pxs;
  let live_col_pxs = computed(move || {
    if let Some(drag) = live_drag.get() {
      return drag.current_col_pxs;
    }
    let avail = (viewport_w.get() - LEFT_GUTTER_PX - RIGHT_ADD_W_PX).max(240.0);
    let min_grid_w = (avail * 0.15).max(120.0).min(avail);
    let max_grid_w = (avail * MAX_TABLE_WIDTH_FACTOR).max(avail);
    let auto_min_grid_w = (col_count as f32 * MIN_AUTO_READABLE_COL_PX).min(max_grid_w);
    let base_grid_w = if (model_table_width - 1.0).abs() <= 1e-4 {
      avail.max(auto_min_grid_w)
    } else {
      (avail * model_table_width).clamp(min_grid_w, max_grid_w)
    };
    if custom_col_widths {
      shares_for_memo
        .iter()
        .map(|&s| base_grid_w * s)
        .collect::<Vec<f32>>()
    } else {
      distribute_adaptive_col_pixels(&max_pxs_for_memo, base_grid_w)
    }
  });

  let grid_w = computed(move || live_col_pxs.get().iter().sum::<f32>().max(120.0));

  // ── 1. Top Gutter Row: Top-left corner menu handle + per-column anchor pills ──
  let mut top_gutter = view()
    .flex_row()
    .items_center()
    .h(px(TOP_GUTTER_PX))
    .w(move || px(LEFT_GUTTER_PX + grid_w.get() + RIGHT_ADD_W_PX));

  // Top-left corner anchor (`⋮⋮`) -> opens Table Menu
  top_gutter = top_gutter.child(
    view()
      .w(px(LEFT_GUTTER_PX))
      .h(px(TOP_GUTTER_PX))
      .flex_shrink_0()
      .items_center()
      .justify_center()
      .child(
        button()
          .element_ref(&corner_ref)
          .test_id("table-corner-handle")
          .accessibility_label(ui("表格操作菜单"))
          .w(px(14.0))
          .h(px(12.0))
          .rounded(px(3.0))
          .items_center()
          .justify_center()
          .cursor(Cursor::Pointer)
          .opacity(move || {
            if hovered_table.get() || open_menu.get() == Some(TableMenuKind::Table) {
              1.0_f32
            } else {
              0.0_f32
            }
          })
          .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
          .on_press(move || {
            focused_cell.set(None);
            open_menu.set(if open_menu.get_untracked() == Some(TableMenuKind::Table) {
              None
            } else {
              Some(TableMenuKind::Table)
            });
          })
          .child(dynamic(move || {
            grip_dots_svg(palette(dark_mode.get()).text_muted_hex)
          })),
      ),
  );

  // Per-column top anchor pills aligned directly above each column `c`
  for (c, col_handle_ref) in col_handle_refs.iter().enumerate().take(col_count) {
    let bid_col_click = block_id.clone();
    top_gutter = top_gutter.child(
      view()
        .w(move || px(live_col_pxs.get().get(c).copied().unwrap_or(80.0)))
        .h(px(TOP_GUTTER_PX))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .on_mouse_enter(move |_: &MouseEvent| hovered_col_handle.set(Some(c)))
        .on_mouse_leave(move |_: &MouseEvent| {
          if hovered_col_handle.get_untracked() == Some(c) {
            hovered_col_handle.set(None);
          }
        })
        .child(
          button()
            .element_ref(col_handle_ref)
            .test_id(&format!("table-col-handle-{c}"))
            .accessibility_label(tf!("第 {} 列操作", "Column {} actions", c + 1))
            .w(px(28.0))
            .h(px(10.0))
            .rounded(px(3.0))
            .items_center()
            .justify_center()
            .cursor(Cursor::Pointer)
            .on_press(move || {
              focused_cell.set(None);
              let next = if open_menu.get_untracked() == Some(TableMenuKind::Col(c)) {
                None
              } else {
                table_selection.set(Some((
                  bid_col_click.clone(),
                  (0, c),
                  (row_count.saturating_sub(1), c),
                )));
                Some(TableMenuKind::Col(c))
              };
              open_menu.set(next);
            })
            .child(view().w(px(22.0)).h(px(3.5)).rounded(px(2.0)).bg(move || {
              let p = palette(dark_mode.get());
              let active = open_menu.get() == Some(TableMenuKind::Col(c));
              let self_hov = hovered_col_handle.get() == Some(c);
              let col_hov = hovered_cell.get().is_some_and(|(_, hc)| hc == c);
              if active || self_hov {
                p.accent
              } else if col_hov {
                p.border_strong
              } else {
                TRANSPARENT_RGBA
              }
            })),
        ),
    );
  }
  top_gutter = top_gutter.child(view().w(px(RIGHT_ADD_W_PX)).flex_shrink_0());

  // ── 2. Middle Section: Left row handles + Bordered Grid + Full-height resize dividers + Right `+` bar ──
  let mut rows_col = view()
    .relative()
    .flex_col()
    .w(move || px(LEFT_GUTTER_PX + grid_w.get()))
    .flex_shrink_0();

  for (r, row_handle_ref) in row_handle_refs.iter().enumerate().take(row_count) {
    let is_header = r == 0;
    let is_last_row = r + 1 == row_count;
    let bid_row_click = block_id.clone();

    let mut row_cells = view()
      .w(move || px(grid_w.get()))
      .flex_row()
      .items_stretch()
      .flex_shrink_0()
      .border_l_1()
      .border_r_1()
      .border_color(move || palette(dark_mode.get()).border_normal)
      .bg(move || {
        let p = palette(dark_mode.get());
        if is_header {
          p.table_header_bg
        } else if r % 2 == 0 {
          p.table_stripe_bg
        } else {
          p.surface_base
        }
      });

    if r == 0 {
      row_cells = row_cells.border_t_1().rounded_t(px(6.0)).overflow_hidden();
    } else {
      row_cells = row_cells.border_t_1();
    }
    if is_last_row {
      row_cells = row_cells.border_b_1().rounded_b(px(6.0)).overflow_hidden();
    }

    for (c, align_c) in model_aligns.iter().enumerate().take(col_count) {
      let cell_obj = model
        .rows
        .get(r)
        .and_then(|row| row.get(c))
        .cloned()
        .unwrap_or_default();
      let col_align = align_c.clone();

      let cell_el = render_table_cell(TableCellCtx {
        init_idx,
        at,
        row: r,
        col: c,
        row_count,
        is_header,
        col_align,
        cell_obj,
        block_id: block_id.clone(),
        bridge: bridge.clone(),
        dark_mode,
        live_col_pxs,
        last_pointer_is_touch: env.last_pointer_is_touch,
        touch_tap_tracker: env.touch_tap_tracker.clone(),
        focused_cell,
        table_selection,
        table_drag_anchor,
        marquee_selected,
        drag_anchor,
        editor_focused,
        hovered_cell,
        table_caret_blink,
        blink_reset_rev,
      });
      row_cells = row_cells.child(cell_el);
    }

    // Row container: left row anchor pill + bordered cell strip (`items_stretch` guarantees
    // the left pill automatically stays vertically centered on multi-line wrapped rows!).
    let row_wrapper = view()
      .w(move || px(LEFT_GUTTER_PX + grid_w.get()))
      .flex_row()
      .items_stretch()
      .child(
        view()
          .w(px(LEFT_GUTTER_PX))
          .flex_shrink_0()
          .items_center()
          .justify_center()
          .on_mouse_enter(move |_: &MouseEvent| hovered_row_handle.set(Some(r)))
          .on_mouse_leave(move |_: &MouseEvent| {
            if hovered_row_handle.get_untracked() == Some(r) {
              hovered_row_handle.set(None);
            }
          })
          .child(
            button()
              .element_ref(row_handle_ref)
              .test_id(&format!("table-row-handle-{r}"))
              .accessibility_label(tf!("第 {} 行操作", "Row {} actions", r + 1))
              .w(px(12.0))
              .h(px(26.0))
              .rounded(px(4.0))
              .items_center()
              .justify_center()
              .cursor(Cursor::Pointer)
              .on_press(move || {
                focused_cell.set(None);
                let next = if open_menu.get_untracked() == Some(TableMenuKind::Row(r)) {
                  None
                } else {
                  table_selection.set(Some((
                    bid_row_click.clone(),
                    (r, 0),
                    (r, col_count.saturating_sub(1)),
                  )));
                  Some(TableMenuKind::Row(r))
                };
                open_menu.set(next);
              })
              .child(view().w(px(4.0)).h(px(16.0)).rounded(px(2.0)).bg(move || {
                let p = palette(dark_mode.get());
                let active = open_menu.get() == Some(TableMenuKind::Row(r));
                let self_hov = hovered_row_handle.get() == Some(r);
                let row_hov = hovered_cell.get().is_some_and(|(hr, _)| hr == r);
                if active || self_hov {
                  p.accent
                } else if row_hov {
                  p.border_strong
                } else {
                  TRANSPARENT_RGBA
                }
              })),
          ),
      )
      .child(row_cells);

    rows_col = rows_col.child(row_wrapper);
  }

  // Full-height column resize handles across ALL rows (`1..=col_count`):
  // - `1..col_count`: inner column borders (live column reflow + drag-to-overflow past min width)
  // - `col_count`: rightmost table border (live widening/narrowing past or within page width)
  // Mounted on `middle_row` with `+4px` right overhang so the rightmost 8px hit target
  // `[grid_w - 4, grid_w + 4]` is never clipped by `rows_col` and sits cleanly beside
  // `right_add_bar` (`ml(4.0)` -> `[grid_w + 4, grid_w + 14]`).
  let mut resize_layer = view()
    .absolute()
    .left(px(LEFT_GUTTER_PX))
    .w(move || px(grid_w.get() + 4.0))
    .top_0()
    .bottom_0()
    .z_index(16)
    .pointer_events(PointerEvents::BoxNone);

  for c in 1..=col_count {
    let br_r = bridge.clone();
    let start_down_x: Rc<Cell<Option<f32>>> = Rc::new(Cell::new(None));
    let start_down_x_touch = start_down_x.clone();
    let start_down_x_grant = start_down_x.clone();
    let start_down_x_rel = start_down_x.clone();
    let start_down_x_term = start_down_x;

    resize_layer = resize_layer.child(
      view()
        .test_id(&format!("table-col-resize-{init_idx}-{c}"))
        .absolute()
        .top_0()
        .bottom_0()
        .left(move || {
          let pxs = live_col_pxs.get();
          let x: f32 = pxs.iter().take(c).sum();
          px((x - 4.0).max(-4.0))
        })
        .w(px(8.0))
        .items_center()
        .cursor(Cursor::ColResize)
        .on_mouse_enter(move |_: &MouseEvent| hovered_resize_col.set(Some(c)))
        .on_mouse_leave(move |_: &MouseEvent| {
          if hovered_resize_col.get_untracked() == Some(c) {
            hovered_resize_col.set(None);
          }
        })
        .on_touch(move |e: &TouchEvent| match e.phase {
          TouchPhase::Start => {
            if let Some(pt) = e
              .points
              .iter()
              .find(|p| p.changed)
              .or_else(|| e.points.first())
            {
              start_down_x_touch.set(Some(f32::from(pt.page.x)));
            }
          }
          TouchPhase::End | TouchPhase::Cancel => {
            start_down_x_touch.set(None);
          }
          _ => {}
        })
        // Require intentional horizontal travel (`>10px` horizontally before `>6px`
        // vertically) so vertical page scrolling over a table never hijacks or
        // accidentally drags an inner column divider (`#207`). On Web this also
        // marks the divider with `touch-action: pan-y` for native compositor scroll.
        .claim_touches(TouchClaim::on_pan(PanActivation::horizontal(
          px(10.0),
          px(6.0),
        )))
        .keep_touches(true)
        .on_responder_grant(move |e: &ResponderEvent| {
          let start_col_pxs = live_col_pxs.get_untracked();
          let start_page_x = start_down_x_grant
            .get()
            .unwrap_or_else(|| f32::from(e.page.x));
          let avail = (viewport_w.get_untracked() - LEFT_GUTTER_PX - RIGHT_ADD_W_PX).max(240.0);
          let min_col_px = (avail / col_count as f32).clamp(48.0, 72.0);
          let max_grid_w = (avail * MAX_TABLE_WIDTH_FACTOR).max(avail);
          let dx = f32::from(e.page.x) - start_page_x;
          let current_col_pxs =
            compute_live_column_drag(&start_col_pxs, c, dx, min_col_px, max_grid_w);
          live_drag.set(Some(LiveResizeDrag {
            divider_col: c,
            start_page_x,
            current_col_pxs,
            start_col_pxs,
          }));
        })
        .on_responder_move(move |e: &ResponderEvent| {
          let Some(mut drag) = live_drag.get_untracked() else {
            return;
          };
          let avail = (viewport_w.get_untracked() - LEFT_GUTTER_PX - RIGHT_ADD_W_PX).max(240.0);
          let min_col_px = (avail / col_count as f32).clamp(48.0, 72.0);
          let max_grid_w = (avail * MAX_TABLE_WIDTH_FACTOR).max(avail);
          let dx = f32::from(e.page.x) - drag.start_page_x;
          drag.current_col_pxs =
            compute_live_column_drag(&drag.start_col_pxs, c, dx, min_col_px, max_grid_w);
          live_drag.set(Some(drag));
        })
        .on_responder_release(move |e: &ResponderEvent| {
          start_down_x_rel.set(None);
          let Some(drag) = live_drag.get_untracked() else {
            return;
          };
          let dx = f32::from(e.page.x) - drag.start_page_x;
          if dx.abs() < 2.0 {
            live_drag.set(None);
            return;
          }
          let avail = (viewport_w.get_untracked() - LEFT_GUTTER_PX - RIGHT_ADD_W_PX).max(240.0);
          let min_col_px = (avail / col_count as f32).clamp(48.0, 72.0);
          let max_grid_w = (avail * MAX_TABLE_WIDTH_FACTOR).max(avail);
          let final_pxs =
            compute_live_column_drag(&drag.start_col_pxs, c, dx, min_col_px, max_grid_w);
          let final_grid_w = final_pxs.iter().sum::<f32>().max(120.0);
          let next_shares: Vec<f64> = final_pxs
            .iter()
            .map(|&w| (w / final_grid_w) as f64)
            .collect();
          let next_table_width =
            if (final_grid_w - avail).abs() <= 1.5 && (model_table_width - 1.0).abs() <= 1e-4 {
              1.0
            } else {
              (final_grid_w / avail).clamp(0.15, MAX_TABLE_WIDTH_FACTOR) as f64
            };
          // The CRDT commit can synchronously unmount this table and dispose its signals.
          live_drag.set(None);
          br_r.table_op(
            live_index(at),
            TableOp::SetLayout {
              widths: next_shares,
              width: next_table_width,
            },
          );
        })
        .on_responder_terminate(move |_: &ResponderEvent| {
          start_down_x_term.set(None);
          live_drag.set(None);
        })
        .child(
          // Crisp 2px full-height vertical guide bar visible while hovering OR dragging ANY row
          view().w(px(2.0)).h_full().bg(move || {
            let active = hovered_resize_col.get() == Some(c)
              || live_drag.get().as_ref().is_some_and(|d| d.divider_col == c);
            if active {
              let mut a = palette(dark_mode.get()).accent;
              a.a = 0.72;
              a
            } else {
              TRANSPARENT_RGBA
            }
          }),
        ),
    );
  }

  // Right `+` slim vertical expand-column bar hugging the right edge of the table grid
  let reading_col = bridge.reading_mode();
  let br_add_col = bridge.clone();
  let add_col_hovered = signal(false);
  let right_add_bar = button()
    .test_id("table-add-col-bar")
    .accessibility_label(ui("右侧新增一列"))
    .w(px(RIGHT_ADD_BAR_W_PX))
    .ml(px(RIGHT_ADD_GAP_PX))
    .flex_shrink_0()
    .rounded(px(3.0))
    .items_center()
    .justify_center()
    .cursor(Cursor::Pointer)
    .on_mouse_enter(move |_: &MouseEvent| add_col_hovered.set(true))
    .on_mouse_leave(move |_: &MouseEvent| add_col_hovered.set(false))
    .opacity(move || {
      if reading_col.get() {
        return 0.0_f32;
      }
      let show = hovered_table.get() || add_col_hovered.get();
      if show { 1.0_f32 } else { 0.0_f32 }
    })
    .bg(move || {
      let dark = dark_mode.get();
      if add_col_hovered.get() {
        if dark {
          Rgba {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 0.14,
          }
        } else {
          Rgba {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.09,
          }
        }
      } else if dark {
        Rgba {
          r: 1.0,
          g: 1.0,
          b: 1.0,
          a: 0.06,
        }
      } else {
        Rgba {
          r: 0.0,
          g: 0.0,
          b: 0.0,
          a: 0.04,
        }
      }
    })
    .on_press(move || {
      open_menu.set(None);
      br_add_col.table_op(live_index(at), TableOp::InsertColumn { at: col_count });
    })
    .child(
      text("+")
        .text_size(px(10.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(move || palette(dark_mode.get()).text_muted),
    );

  let middle_row = view()
    .relative()
    .flex_row()
    .items_stretch()
    .w(move || px(LEFT_GUTTER_PX + grid_w.get() + RIGHT_ADD_W_PX))
    .child(rows_col)
    .child(right_add_bar)
    .child(resize_layer);

  // ── 3. Bottom `+` slim horizontal expand-row bar hugging the bottom edge of the grid ──
  let reading_row = bridge.reading_mode();
  let br_add_row = bridge.clone();
  let add_row_hovered = signal(false);
  let bottom_add_row = view()
    .flex_row()
    .items_center()
    .mt(px(BOTTOM_ADD_GAP_PX))
    .h(px(BOTTOM_ADD_H_PX))
    .w(move || px(LEFT_GUTTER_PX + grid_w.get() + RIGHT_ADD_W_PX))
    .child(view().w(px(LEFT_GUTTER_PX)).flex_shrink_0())
    .child(
      button()
        .test_id("table-add-row-bar")
        .accessibility_label(ui("底部新增一行"))
        .w(move || px(grid_w.get()))
        .h(px(BOTTOM_ADD_H_PX))
        .flex_shrink_0()
        .rounded(px(3.0))
        .items_center()
        .justify_center()
        .cursor(Cursor::Pointer)
        .on_mouse_enter(move |_: &MouseEvent| add_row_hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| add_row_hovered.set(false))
        .opacity(move || {
          if reading_row.get() {
            return 0.0_f32;
          }
          let show = hovered_table.get() || add_row_hovered.get();
          if show { 1.0_f32 } else { 0.0_f32 }
        })
        .bg(move || {
          let dark = dark_mode.get();
          if add_row_hovered.get() {
            if dark {
              Rgba {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 0.14,
              }
            } else {
              Rgba {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.09,
              }
            }
          } else if dark {
            Rgba {
              r: 1.0,
              g: 1.0,
              b: 1.0,
              a: 0.06,
            }
          } else {
            Rgba {
              r: 0.0,
              g: 0.0,
              b: 0.0,
              a: 0.04,
            }
          }
        })
        .on_press(move || {
          open_menu.set(None);
          br_add_row.table_op(live_index(at), TableOp::InsertRow { at: row_count });
        })
        .child(
          text("+")
            .text_size(px(10.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || palette(dark_mode.get()).text_muted),
        ),
    )
    .child(view().w(px(RIGHT_ADD_W_PX)).flex_shrink_0());

  let table_canvas = view()
    .flex_col()
    .w(move || px(LEFT_GUTTER_PX + grid_w.get() + RIGHT_ADD_W_PX))
    .child(top_gutter)
    .child(middle_row)
    .child(bottom_add_row);

  let needs_hscroll =
    computed(move || LEFT_GUTTER_PX + grid_w.get() + RIGHT_ADD_W_PX > viewport_w.get() + 1.0);

  // Horizontal scroll wrapper + proportional horizontal scrollbar with visible track
  // and pill thumb (occupies vertical height only when the table overflows viewport width).
  let scrollable_body = view()
    .w_full()
    .flex_col()
    .child(
      scroll()
        .element_ref(&h_scroll_ref)
        .horizontal()
        .scrollbar(false)
        .w_full()
        .child(table_canvas),
    )
    .child(
      view()
        .w_full()
        .pl(px(LEFT_GUTTER_PX))
        .pr(px(RIGHT_ADD_W_PX))
        .mt(move || {
          if needs_hscroll.get() {
            px(4.0)
          } else {
            px(0.0)
          }
        })
        .child(
          scrollbar()
            .test_id("table-horizontal-scrollbar")
            .scroll(h_scroll_ref)
            .axis(Axis::Horizontal)
            .mode(ScrollbarMode::Always)
            .min_thumb_length(px(48.0))
            .thumb_style(move |s| {
              let dark = dark_mode.get();
              let color = if dark {
                Rgba {
                  r: 1.0,
                  g: 1.0,
                  b: 1.0,
                  a: 0.36,
                }
              } else {
                Rgba {
                  r: 0.09,
                  g: 0.11,
                  b: 0.15,
                  a: 0.34,
                }
              };
              s.bg(color).rounded(px(4.0))
            })
            .w_full()
            .rounded(px(6.0))
            .bg(move || {
              if !needs_hscroll.get() {
                TRANSPARENT_RGBA
              } else if dark_mode.get() {
                Rgba {
                  r: 1.0,
                  g: 1.0,
                  b: 1.0,
                  a: 0.08,
                }
              } else {
                Rgba {
                  r: 0.09,
                  g: 0.11,
                  b: 0.15,
                  a: 0.06,
                }
              }
            })
            .h(move || {
              if needs_hscroll.get() {
                px(12.0)
              } else {
                px(1.0)
              }
            })
            .p(move || {
              if needs_hscroll.get() {
                px(2.0)
              } else {
                px(0.0)
              }
            }),
        ),
    );

  // ── 4. Top-level `overlay()` Menus (Table / Row / Column) ──
  let br_menus = bridge.clone();
  let col_refs_ov = col_handle_refs.clone();
  let row_refs_ov = row_handle_refs.clone();
  let taps = env.touch_tap_tracker.clone();
  let preceded_by_non_prose =
    crate::atomic_blocks::adjacent_non_prose_signal(bridge.clone(), at, -1);
  let followed_by_non_prose =
    crate::atomic_blocks::adjacent_non_prose_signal(bridge.clone(), at, 1);

  view()
    .test_id("node-view-table")
    .relative()
    .self_stretch()
    .ml(px(-LEFT_GUTTER_PX))
    .mr(px(-RIGHT_ADD_W_PX))
    .mt(move || {
      if preceded_by_non_prose.get() {
        // Keep the preceding non-prose block's 10px clickable insertion gap
        // uncovered by this table's top column-handle gutter (`#217`).
        px(0.0)
      } else if at.index() == 0 {
        px(-4.0)
      } else {
        px(PROSE_STANDARD_MT_PX - TOP_GUTTER_PX)
      }
    })
    .mb(move || {
      if followed_by_non_prose.get() {
        // Keep `table-add-row-bar` clear of the 10px inter-block insertion gap
        // directly below this table (`#217`).
        px(0.0)
      } else if needs_hscroll.get() {
        px(PROSE_STANDARD_MB_PX)
      } else {
        px(PROSE_STANDARD_MB_PX - BOTTOM_ADD_GAP_PX - BOTTOM_ADD_H_PX + 1.0)
      }
    })
    .on_layout(move |b: &Bounds<Points>| {
      if b.size.width.0 > 120.0 && (viewport_w.get_untracked() - b.size.width.0).abs() > 1.0 {
        viewport_w.set(b.size.width.0);
      }
    })
    .on_mouse_enter(move |_: &MouseEvent| hovered_table.set(true))
    .on_touch(move |e: &TouchEvent| {
      // When the browser takes a pointer for native scrolling it cancels
      // the press. Dismiss an existing cell IME as well as ignoring the tap.
      if e.phase == TouchPhase::Cancel
        && e
          .points
          .iter()
          .any(|p| p.changed && matches!(p.pointer_type, PointerType::Touch | PointerType::Pen))
      {
        taps.borrow_mut().reset();
        if focused_cell.get_untracked().is_some() {
          focused_cell.set(None);
        }
      }
    })
    .on_mouse_leave(move |_: &MouseEvent| {
      hovered_table.set(false);
      hovered_cell.set(None);
    })
    .child(scrollable_body)
    .child(when(
      move || open_menu.get().is_some(),
      move || {
        let kind = open_menu.get_untracked().unwrap_or(TableMenuKind::Table);
        let br_m = br_menus.clone();
        match kind {
          TableMenuKind::Table => {
            let (b1, b2, b3, b4, b5, b6) = (
              br_m.clone(),
              br_m.clone(),
              br_m.clone(),
              br_m.clone(),
              br_m.clone(),
              br_m.clone(),
            );
            let menu = view()
              .test_id("table-corner-menu")
              .w(px(156.0))
              .p_1()
              .rounded(px(8.0))
              .bg(move || palette(dark_mode.get()).surface_overlay)
              .border_1()
              .border_color(move || palette(dark_mode.get()).border_normal)
              .child(table_menu_item(
                "table-align-left",
                t!("整表左对齐"),
                false,
                dark_mode,
                move || {
                  open_menu.set(None);
                  b1.table_op(
                    live_index(at),
                    TableOp::SetAlign {
                      align: "left".to_owned(),
                    },
                  );
                },
              ))
              .child(table_menu_item(
                "table-align-center",
                t!("整表居中"),
                false,
                dark_mode,
                move || {
                  open_menu.set(None);
                  b2.table_op(
                    live_index(at),
                    TableOp::SetAlign {
                      align: "center".to_owned(),
                    },
                  );
                },
              ))
              .child(table_menu_item(
                "table-align-right",
                t!("整表右对齐"),
                false,
                dark_mode,
                move || {
                  open_menu.set(None);
                  b3.table_op(
                    live_index(at),
                    TableOp::SetAlign {
                      align: "right".to_owned(),
                    },
                  );
                },
              ))
              .child(menu_divider(dark_mode))
              .child(table_menu_item(
                "table-autofit",
                t!("自适应列宽"),
                false,
                dark_mode,
                move || {
                  open_menu.set(None);
                  b4.table_op(
                    live_index(at),
                    TableOp::SetLayout {
                      widths: vec![1.0; col_count],
                      width: 1.0,
                    },
                  );
                },
              ))
              .child(table_menu_item(
                "table-copy-all",
                t!("复制表格"),
                false,
                dark_mode,
                move || {
                  open_menu.set(None);
                  if let Some(payload) = b5.copy_table_area(
                    live_index(at),
                    0,
                    0,
                    row_count.saturating_sub(1),
                    col_count.saturating_sub(1),
                  ) {
                    let text_out = if !payload.markdown.is_empty() {
                      payload.markdown
                    } else {
                      payload.plain
                    };
                    drop(set_clipboard_text(text_out));
                  }
                },
              ))
              .child(menu_divider(dark_mode))
              .child(table_menu_item(
                "table-delete",
                t!("删除表格"),
                true,
                dark_mode,
                move || {
                  open_menu.set(None);
                  table_selection.set(None);
                  b6.delete_block_at(live_index(at));
                },
              ));
            overlay()
              .anchor(&corner_ref)
              .placement(Placement::Bottom)
              .align(Align::Start)
              .offset(px(4.0))
              .on_press_outside(move |_: &Point<Points>| open_menu.set(None))
              .on_cancel(move || open_menu.set(None))
              .child(menu)
          }
          TableMenuKind::Row(r) => {
            let anchor_ref = row_refs_ov.get(r).copied().unwrap_or(corner_ref);
            let (b1, b2, b3, b4, b5, b6) = (
              br_m.clone(),
              br_m.clone(),
              br_m.clone(),
              br_m.clone(),
              br_m.clone(),
              br_m.clone(),
            );
            let mut menu = view()
              .test_id("table-row-menu")
              .w(px(156.0))
              .p_1()
              .rounded(px(8.0))
              .bg(move || palette(dark_mode.get()).surface_overlay)
              .border_1()
              .border_color(move || palette(dark_mode.get()).border_normal);
            if r > 0 {
              menu = menu.child(table_menu_item(
                "table-row-move-up",
                t!("向上移动一行"),
                false,
                dark_mode,
                move || {
                  open_menu.set(None);
                  table_selection.set(None);
                  b1.table_op(live_index(at), TableOp::MoveRow { row: r, delta: -1 });
                },
              ));
            }
            if r + 1 < row_count {
              menu = menu.child(table_menu_item(
                "table-row-move-down",
                t!("向下移动一行"),
                false,
                dark_mode,
                move || {
                  open_menu.set(None);
                  table_selection.set(None);
                  b2.table_op(live_index(at), TableOp::MoveRow { row: r, delta: 1 });
                },
              ));
            }
            menu = menu
              .child(table_menu_item(
                "table-row-insert-above",
                t!("上方插入行"),
                false,
                dark_mode,
                move || {
                  open_menu.set(None);
                  table_selection.set(None);
                  b3.table_op(live_index(at), TableOp::InsertRow { at: r });
                },
              ))
              .child(table_menu_item(
                "table-row-insert-below",
                t!("下方插入行"),
                false,
                dark_mode,
                move || {
                  open_menu.set(None);
                  table_selection.set(None);
                  b4.table_op(live_index(at), TableOp::InsertRow { at: r + 1 });
                },
              ))
              .child(menu_divider(dark_mode))
              .child(table_menu_item(
                "table-row-clear",
                t!("清空整行内容"),
                false,
                dark_mode,
                move || {
                  open_menu.set(None);
                  table_selection.set(None);
                  b5.table_op(
                    live_index(at),
                    TableOp::ClearCells {
                      r0: r,
                      c0: 0,
                      r1: r,
                      c1: col_count.saturating_sub(1),
                    },
                  );
                },
              ));
            if row_count > 1 {
              menu = menu.child(table_menu_item(
                "table-row-delete",
                t!("删除此行"),
                true,
                dark_mode,
                move || {
                  open_menu.set(None);
                  table_selection.set(None);
                  b6.table_op(live_index(at), TableOp::DeleteRow { at: r });
                },
              ));
            }
            overlay()
              .anchor(&anchor_ref)
              .placement(Placement::Right)
              .align(Align::Start)
              .offset(px(4.0))
              .on_press_outside(move |_: &Point<Points>| open_menu.set(None))
              .on_cancel(move || open_menu.set(None))
              .child(menu)
          }
          TableMenuKind::Col(c) => {
            let anchor_ref = col_refs_ov.get(c).copied().unwrap_or(corner_ref);
            let (b1, b2, b3, b4, b5, b6, b7, b8, b9) = (
              br_m.clone(),
              br_m.clone(),
              br_m.clone(),
              br_m.clone(),
              br_m.clone(),
              br_m.clone(),
              br_m.clone(),
              br_m.clone(),
              br_m.clone(),
            );
            let mut menu = view()
              .test_id("table-col-menu")
              .w(px(156.0))
              .p_1()
              .rounded(px(8.0))
              .bg(move || palette(dark_mode.get()).surface_overlay)
              .border_1()
              .border_color(move || palette(dark_mode.get()).border_normal);
            if c > 0 {
              menu = menu.child(table_menu_item(
                "table-col-move-left",
                t!("向左移动一列"),
                false,
                dark_mode,
                move || {
                  open_menu.set(None);
                  table_selection.set(None);
                  b1.table_op(live_index(at), TableOp::MoveColumn { col: c, delta: -1 });
                },
              ));
            }
            if c + 1 < col_count {
              menu = menu.child(table_menu_item(
                "table-col-move-right",
                t!("向右移动一列"),
                false,
                dark_mode,
                move || {
                  open_menu.set(None);
                  table_selection.set(None);
                  b2.table_op(live_index(at), TableOp::MoveColumn { col: c, delta: 1 });
                },
              ));
            }
            menu = menu
              .child(table_menu_item(
                "table-col-insert-left",
                t!("左侧插入列"),
                false,
                dark_mode,
                move || {
                  open_menu.set(None);
                  table_selection.set(None);
                  b3.table_op(live_index(at), TableOp::InsertColumn { at: c });
                },
              ))
              .child(table_menu_item(
                "table-col-insert-right",
                t!("右侧插入列"),
                false,
                dark_mode,
                move || {
                  open_menu.set(None);
                  table_selection.set(None);
                  b4.table_op(live_index(at), TableOp::InsertColumn { at: c + 1 });
                },
              ))
              .child(menu_divider(dark_mode))
              .child(table_menu_item(
                "table-col-align-left",
                t!("列左对齐"),
                false,
                dark_mode,
                move || {
                  open_menu.set(None);
                  b5.table_op(
                    live_index(at),
                    TableOp::SetColumnAlign {
                      col: c,
                      align: "left".to_owned(),
                    },
                  );
                },
              ))
              .child(table_menu_item(
                "table-col-align-center",
                t!("列居中对齐"),
                false,
                dark_mode,
                move || {
                  open_menu.set(None);
                  b6.table_op(
                    live_index(at),
                    TableOp::SetColumnAlign {
                      col: c,
                      align: "center".to_owned(),
                    },
                  );
                },
              ))
              .child(table_menu_item(
                "table-col-align-right",
                t!("列右对齐"),
                false,
                dark_mode,
                move || {
                  open_menu.set(None);
                  b7.table_op(
                    live_index(at),
                    TableOp::SetColumnAlign {
                      col: c,
                      align: "right".to_owned(),
                    },
                  );
                },
              ))
              .child(menu_divider(dark_mode))
              .child(table_menu_item(
                "table-col-clear",
                t!("清空整列内容"),
                false,
                dark_mode,
                move || {
                  open_menu.set(None);
                  table_selection.set(None);
                  b8.table_op(
                    live_index(at),
                    TableOp::ClearCells {
                      r0: 0,
                      c0: c,
                      r1: row_count.saturating_sub(1),
                      c1: c,
                    },
                  );
                },
              ));
            if col_count > 1 {
              menu = menu.child(table_menu_item(
                "table-col-delete",
                t!("删除此列"),
                true,
                dark_mode,
                move || {
                  open_menu.set(None);
                  table_selection.set(None);
                  b9.table_op(live_index(at), TableOp::DeleteColumn { at: c });
                },
              ));
            }
            overlay()
              .anchor(&anchor_ref)
              .placement(Placement::Bottom)
              .align(Align::Center)
              .offset(px(4.0))
              .on_press_outside(move |_: &Point<Points>| open_menu.set(None))
              .on_cancel(move || open_menu.set(None))
              .child(menu)
          }
        }
      },
    ))
}

/// Undo, redo and inline formatting while a table cell or a rectangle of cells is
/// active. The body shortcuts are off then, and a native input keeps these keys to
/// itself: its own undo knows nothing of a row `Enter` added (#226).
pub(crate) fn bind_table_editing_keys(
  bridge: &Rc<MicaDocumentBridge>,
  focused_cell: Signal<Option<(String, usize, usize)>>,
  table_selection: Signal<Option<crate::block_views::TableCellSelection>>,
) {
  let br_target = bridge.clone();
  effect(move || {
    if focused_cell.get().is_some() {
      return; // The cell itself reports its text selection.
    }
    br_target.set_table_text(table_selection.get().map(|(id, a, f)| {
      let range = TableTextRange {
        r0: a.0.min(f.0),
        c0: a.1.min(f.1),
        r1: a.0.max(f.0),
        c1: a.1.max(f.1),
        text: None,
      };
      (id, range)
    }));
  });

  let active = computed(move || focused_cell.get().is_some() || table_selection.get().is_some());
  let bridge = bridge.clone();
  effect(move || {
    if !active.get() {
      return;
    }
    for &(stroke, repeat, action) in EDITOR_KEYS {
      if !matches!(
        action,
        EditorKeyAction::Undo | EditorKeyAction::Redo | EditorKeyAction::ToggleMark(_)
      ) {
        continue;
      }
      let br = bridge.clone();
      on_key_with(
        stroke,
        KeyOptions {
          when: When::Always,
          repeat,
          for_focus: true,
          ..KeyOptions::default()
        },
        move |_| {
          match action {
            EditorKeyAction::Undo => br.undo(),
            EditorKeyAction::Redo => br.redo(),
            EditorKeyAction::ToggleMark(kind) => return br.toggle_mark(kind),
            _ => return,
          }
          keep_table_focus_inside(&br, focused_cell, table_selection);
        },
      );
    }
  });
}

/// The synced document gives the blocks of the cached one new ids: stay in the same cells.
/// The table that is drawn again and the editor's own cleanup can each run first, so both
/// call this before they let go of a table that is gone.
pub(crate) fn follow_replaced_table(
  bridge: &MicaDocumentBridge,
  focused_cell: Signal<Option<(String, usize, usize)>>,
  table_selection: Signal<Option<crate::block_views::TableCellSelection>>,
  table_drag_anchor: Signal<Option<(String, usize, usize)>>,
) {
  if let Some((id, r, c)) = focused_cell.get_untracked()
    && let Some(id) = bridge.replaced_block_id(&id)
  {
    focused_cell.set(Some((id, r, c)));
  }
  if let Some((id, a, f)) = table_selection.get_untracked()
    && let Some(id) = bridge.replaced_block_id(&id)
  {
    table_selection.set(Some((id, a, f)));
  }
  if let Some((id, r, c)) = table_drag_anchor.get_untracked()
    && let Some(id) = bridge.replaced_block_id(&id)
  {
    table_drag_anchor.set(Some((id, r, c)));
  }
}

/// Undo, or another client, can take away the row, column or table that held
/// the focus.
fn keep_table_focus_inside(
  bridge: &Rc<MicaDocumentBridge>,
  focused_cell: Signal<Option<(String, usize, usize)>>,
  table_selection: Signal<Option<crate::block_views::TableCellSelection>>,
) {
  let last_cell = |id: &str| {
    let block = bridge.block_at(bridge.index_of_block_id(id)?)?;
    let table = TableModel::from_block_data(&block.data);
    Some((
      table.row_count().checked_sub(1)?,
      table.columns().checked_sub(1)?,
    ))
  };
  if let Some((id, r, c)) = focused_cell.get_untracked() {
    match last_cell(&id) {
      Some((max_r, max_c)) if r > max_r || c > max_c => {
        focused_cell.set(Some((id, r.min(max_r), c.min(max_c))));
      }
      Some(_) => {}
      None => {
        focused_cell.set(None);
        bridge.request_focus();
      }
    }
  }
  if let Some((id, a, f)) = table_selection.get_untracked()
    && last_cell(&id).is_none_or(|(max_r, max_c)| a.0.max(f.0) > max_r || a.1.max(f.1) > max_c)
  {
    table_selection.set(None);
  }
}

struct TableCellCtx {
  init_idx: usize,
  at: Position,
  row: usize,
  col: usize,
  row_count: usize,
  is_header: bool,
  col_align: String,
  cell_obj: TableCell,
  block_id: String,
  bridge: Rc<MicaDocumentBridge>,
  dark_mode: Signal<bool>,
  live_col_pxs: Memo<Vec<f32>>,
  last_pointer_is_touch: Signal<bool>,
  touch_tap_tracker: Rc<RefCell<crate::touch_selection::TouchTapTracker>>,
  focused_cell: Signal<Option<(String, usize, usize)>>,
  table_selection: Signal<Option<crate::block_views::TableCellSelection>>,
  table_drag_anchor: Signal<Option<(String, usize, usize)>>,
  marquee_selected: Signal<Option<(usize, usize)>>,
  drag_anchor: Signal<Option<mica_editor::DocPosition>>,
  editor_focused: Signal<bool>,
  hovered_cell: Signal<Option<(usize, usize)>>,
  table_caret_blink: Signal<bool>,
  blink_reset_rev: Signal<u64>,
}

fn render_table_cell(ctx: TableCellCtx) -> impl IntoElement {
  let TableCellCtx {
    init_idx,
    at,
    row: r,
    col: c,
    row_count,
    is_header,
    col_align,
    cell_obj,
    block_id,
    bridge,
    dark_mode,
    live_col_pxs,
    last_pointer_is_touch,
    touch_tap_tracker,
    focused_cell,
    table_selection,
    table_drag_anchor,
    marquee_selected,
    drag_anchor,
    editor_focused,
    hovered_cell,
    table_caret_blink,
    blink_reset_rev,
  } = ctx;

  let init_len_u16 = utf16_len(&cell_obj.text);
  // Formatting, alignment and undo rebuild the table: keep the text selection of
  // the cell being edited instead of jumping to its end.
  let init_sel = bridge
    .table_text()
    .filter(|(id, range)| *id == block_id && (range.r0, range.c0) == (r, c))
    .and_then(|(_, range)| range.text)
    .map_or((init_len_u16, init_len_u16), |(s, e)| {
      (s.min(init_len_u16), e.min(init_len_u16))
    });
  let live_text = signal(cell_obj.text);
  let live_marks = signal(cell_obj.marks);
  let cell_preedit: Signal<Option<(u32, String)>> = signal(None);
  let desired_sel: Signal<(u32, u32)> = signal(init_sel);
  let sel_push_rev = signal(0u64);
  let visual_sel: Signal<(u32, u32)> = signal(init_sel);
  let cell_text_drag_anchor: Signal<Option<u32>> = signal(None);
  let cell_input_ref = element_ref();
  let focus_return = use_context::<crate::focus_return::FocusReturn>();
  let cell_sel = CellSelection {
    text: live_text,
    preedit: cell_preedit,
    desired: desired_sel,
    visual: visual_sel,
    push_rev: sel_push_rev,
    blink_reset_rev,
    anchor: signal(init_sel.0),
    backward: signal(false),
    input: cell_input_ref,
  };
  let layout_rev = signal(0u64);
  let cell_layout: Rc<RefCell<(Vec<TextLine>, Bounds<Points>)>> =
    Rc::new(RefCell::new((Vec::new(), Bounds::default())));
  type CellMathGeometry = Rc<
    RefCell<
      Option<(
        u64,
        u32,
        nsh_core::TextGeometry,
        Rc<crate::inline_math::InlineMathLayoutMap>,
      )>,
    >,
  >;
  let cell_math_geom: CellMathGeometry = Rc::new(RefCell::new(None));
  let (cell_font_px, cell_line_h, cell_family) = crate::mica_theme::editor_table_typography();
  let cell_font: Rc<str> = format!(
    "{} {cell_font_px}px {cell_family}",
    if is_header { 600 } else { 400 }
  )
  .into();
  let cell_font_resolve = cell_font.clone();
  let cell_font_caret = cell_font.clone();
  let cell_font_hit = cell_font.clone();
  let cell_font_link = cell_font.clone();
  let cell_font_sel = cell_font;
  let cell_family_render: Rc<str> = cell_family.into();

  let bid_chk = block_id.clone();
  let bid_sel_chk = block_id.clone();
  let is_active = computed(move || {
    focused_cell
      .get()
      .as_ref()
      .is_some_and(|(id, fr, fc)| id == &bid_chk && *fr == r && *fc == c)
  });
  let is_in_multi_sel = computed(move || {
    table_selection.get().as_ref().is_some_and(|(id, a, f)| {
      if id != &bid_sel_chk {
        return false;
      }
      let (r0, r1) = (a.0.min(f.0), a.0.max(f.0));
      let (c0, c1) = (a.1.min(f.1), a.1.max(f.1));
      r >= r0 && r <= r1 && c >= c0 && c <= c1
    })
  });

  {
    let br_sel = bridge.clone();
    let bid_sel = block_id.clone();
    effect(move || {
      if is_active.get() {
        let text = Some(visual_sel.get());
        br_sel.set_table_text(Some((
          bid_sel.clone(),
          TableTextRange {
            r0: r,
            c0: c,
            r1: r,
            c1: c,
            text,
          },
        )));
      }
    });
  }

  // Helper: borrow native `EventKind::TextLayout` lines when usable, or
  // synthesize exact wrapped lines via `text_measurer` so clicking/dragging
  // works cleanly even before `TextLayout` arrives.
  let resolve_cell_lines = Rc::new(
    move |lines: &[TextLine], frame: Bounds<Points>, txt: &str| -> Vec<TextLine> {
      if lines_usable_for_text(lines, txt) {
        return lines.to_vec();
      }
      let wrap_w = if frame.size.width.0 > 24.0 {
        frame.size.width.0
      } else {
        let col_w = live_col_pxs.get_untracked().get(c).copied().unwrap_or(80.0);
        (col_w - 24.0).max(40.0)
      };
      let measurer = text_measurer();
      synthesize_wrapped_lines(txt, wrap_w, &cell_font_resolve, cell_line_h, &|f, s| {
        measurer(f, s)
      })
    },
  );
  let resolve_caret = resolve_cell_lines.clone();
  let resolve_hit = resolve_cell_lines.clone();
  let resolve_link = resolve_cell_lines.clone();
  let resolve_sel = resolve_cell_lines;

  // Compute live caret `(x, y, h)` inside the cell text container from real `TextLayout`.
  let cl_caret = cell_layout.clone();
  let cmg_caret = cell_math_geom.clone();
  let caret_rect = computed(move || {
    let _ = layout_rev.get();
    let (_, end_u16) = visual_sel.get();
    let txt = live_text.get();
    if let Some((h, len, geom, map)) = cmg_caret.borrow().as_ref()
      && *h == crate::text_geometry::text_content_hash(&txt)
    {
      if *len == 0 {
        return (0.0, 0.0, cell_line_h.max(18.0));
      }
      if let Some(rect) = map.caret_rect(geom, end_u16.min(*len), cell_line_h) {
        return rect;
      }
    }
    let (ref raw_lines, frame) = *cl_caret.borrow();
    let lines: Cow<'_, [TextLine]> = if lines_usable_for_text(raw_lines, &txt) {
      Cow::Borrowed(raw_lines.as_slice())
    } else {
      Cow::Owned(resolve_caret(raw_lines, frame, &txt))
    };
    let measurer = text_measurer();
    caret_rect_for_offset(&lines, end_u16, &cell_font_caret, cell_line_h, &|f, s| {
      measurer(f, s)
    })
  });

  // Hit-test pointer `(local_x, local_y)` in `cell_box`-local coordinates
  // (same coordinate space as `text_box.on_layout`'s `frame.origin`!) to the
  // exact UTF-16 offset in this cell.
  let hit_offset = {
    let cl_hit = cell_layout.clone();
    let cmg_hit = cell_math_geom.clone();
    move |local_x: f32, local_y: f32| -> u32 {
      let txt = live_text.get_untracked();
      let max_off = utf16_len(&txt);
      let (ref raw_lines, frame) = *cl_hit.borrow();
      let origin_x = if frame.size.width.0 > 0.5 {
        frame.origin.x.0
      } else {
        12.0
      };
      let origin_y = if frame.size.height.0 > 0.5 {
        frame.origin.y.0
      } else {
        8.0
      };
      let lx = (local_x - origin_x).max(0.0);
      let ly = (local_y - origin_y).max(0.0);
      if let Some((h, len, geom, map)) = cmg_hit.borrow().as_ref()
        && *h == crate::text_geometry::text_content_hash(&txt)
      {
        return if *len == 0 {
          0
        } else {
          map.hit_offset(geom, lx, ly).min(max_off)
        };
      }
      let lines: Cow<'_, [TextLine]> = if lines_usable_for_text(raw_lines, &txt) {
        Cow::Borrowed(raw_lines.as_slice())
      } else {
        Cow::Owned(resolve_hit(raw_lines, frame, &txt))
      };
      let measurer = text_measurer();
      offset_at_point(&lines, lx, ly, &cell_font_hit, &|f, s| measurer(f, s)).min(max_off)
    }
  };

  let hit_down = hit_offset.clone();
  let hit_move = hit_offset;

  let hit_cell_link = {
    let cl_link = cell_layout.clone();
    let cmg_link = cell_math_geom.clone();
    move |local_x: f32, local_y: f32| -> Option<String> {
      let marks = live_marks.get_untracked();
      if !marks.iter().any(|m| m.kind == "link" && m.end > m.start) {
        return None;
      }
      let txt = live_text.get_untracked();
      let (ref raw_lines, frame) = *cl_link.borrow();
      let origin_x = if frame.size.width.0 > 0.5 {
        frame.origin.x.0
      } else {
        12.0
      };
      let origin_y = if frame.size.height.0 > 0.5 {
        frame.origin.y.0
      } else {
        8.0
      };
      let lx = local_x - origin_x;
      let ly = local_y - origin_y;
      if let Some((h, _len, geom, map)) = cmg_link.borrow().as_ref()
        && *h == crate::text_geometry::text_content_hash(&txt)
      {
        for m in &marks {
          if m.kind != "link" || m.end <= m.start {
            continue;
          }
          let Some(href) = m.href.as_deref().filter(|s| !s.is_empty()) else {
            continue;
          };
          for (rx, ry, rw, rh) in map.selection_rects(geom, m.start, m.end) {
            if lx >= rx - 1.0 && lx <= rx + rw + 1.0 && ly >= ry - 1.0 && ly <= ry + rh + 1.0 {
              return Some(href.to_owned());
            }
          }
        }
        return None;
      }
      let lines: Cow<'_, [TextLine]> = if lines_usable_for_text(raw_lines, &txt) {
        Cow::Borrowed(raw_lines.as_slice())
      } else {
        Cow::Owned(resolve_link(raw_lines, frame, &txt))
      };
      let measurer = text_measurer();
      hit_link_in_lines(
        &lines,
        &txt,
        &marks,
        lx,
        ly,
        &cell_font_link,
        cell_line_h,
        &|f, s| measurer(f, s),
      )
    }
  };
  let hit_link_down = hit_cell_link.clone();
  let hit_link_move = hit_cell_link;
  let open_page_cb = use_context::<OpenMicaPageCallback>();
  let hovering_link = signal(false);
  let pending_link_click: Rc<RefCell<Option<(String, f32, f32)>>> = Rc::new(RefCell::new(None));
  let pending_link_down = pending_link_click.clone();
  let pending_link_move = pending_link_click.clone();
  let pending_link_press = pending_link_click;

  let bid_down = block_id.clone();
  let bid_move = block_id.clone();
  let bid_press = block_id.clone();
  let bid_nav = block_id;
  let br_down = bridge.clone();
  let br_chg = bridge.clone();
  let br_sub = bridge;

  // Inner text box: ALWAYS renders the exact same wrapped rich `text()` (zero layout
  // shift, zero white background, zero bold drop on click!), with scoped caret/selection
  // overlay + invisible caret-anchored IME `input()` proxy when active.
  let cl_tl = cell_layout.clone();
  let cl_frame = cell_layout.clone();
  let cl_sel = cell_layout;
  let cmg_tl = cell_math_geom.clone();
  let cmg_sel = cell_math_geom;
  let align_disp = col_align;

  let text_box = view()
    .relative()
    .w_full()
    .on_layout(move |b: &Bounds<Points>| {
      let mut cl = cl_frame.borrow_mut();
      let width_changed = (cl.1.size.width.0 - b.size.width.0).abs() > 0.5;
      cl.1 = *b;
      if width_changed && cl.0.is_empty() {
        drop(cl);
        layout_rev.update(|v| *v = v.wrapping_add(1));
      }
    })
    // 1. Unified WYSIWYG rich cell text (identical in focused & unfocused states!)
    .child(dynamic(move || {
      let txt = live_text.get();
      let marks = live_marks.get();
      let pre = cell_preedit.get();
      let pre_tuple = pre.as_ref().map(|(off, s)| (0usize, *off, s.clone()));
      let cl_inner = cl_tl.clone();
      let cmg_inner = cmg_tl.clone();
      let has_math_mark = marks.iter().any(|m| m.kind == "math" && m.end > m.start);
      let dark_now = if has_math_mark {
        let _ = crate::preview_render::preview_rev().get();
        dark_mode.get()
      } else {
        dark_mode.get_untracked()
      };
      let editing_math_pos = if has_math_mark && pre.is_none() && is_active.get() {
        let (vs, ve) = visual_sel.get();
        (vs == ve).then_some(vs)
      } else {
        None
      };

      let cell_txt_hash = crate::text_geometry::text_content_hash(&txt);
      let cell_txt_len = utf16_len(&txt);
      let cell_txt_for_geom = txt.clone();
      let has_preedit = pre.is_some();
      let display_txt = if txt.ends_with('\n') {
        format!("{txt}\u{200B}")
      } else {
        txt
      };
      let runs = build_inline_runs(&display_txt, &marks, pre_tuple.as_ref());
      let mut children: Vec<AnyElement> = Vec::with_capacity(runs.len());
      let mut math_entries: Vec<crate::inline_math::InlineMathReplacement> = Vec::new();
      let mut visual_pos = 0u32;
      for run in runs {
        let reveal_src = pre.is_some()
          || editing_math_pos.is_some_and(|off| off > run.model_start && off < run.model_end);
        if run.math
          && !run.code
          && !reveal_src
          && let Some(el) = crate::inline_math::render_inline_math_attachment(
            &run.text,
            cell_font_px,
            dark_now,
            false,
          )
        {
          math_entries.push(crate::inline_math::InlineMathReplacement {
            model_start: run.model_start,
            model_end: run.model_end,
            visual_pos,
          });
          visual_pos = visual_pos.saturating_add(1);
          children.push(el);
        } else {
          visual_pos = visual_pos.saturating_add(utf16_len(&run.text));
          children.push(render_inline_span(run, cell_font_px, dark_mode).into_element());
        }
      }

      let mut t = text("")
        .w_full()
        .min_h(px(cell_line_h))
        .text_size(px(cell_font_px))
        .line_height(px(cell_line_h))
        .font_family(cell_family_render.to_string())
        .font_weight(if is_header {
          FontWeight::SEMIBOLD
        } else {
          FontWeight::NORMAL
        })
        .text_color(move || palette(dark_mode.get()).text_primary);
      let math_map = Rc::new(crate::inline_math::InlineMathLayoutMap::new(math_entries));
      t = t.on_text_layout(move |geom: &nsh_core::TextGeometry| {
        let lines = geom.lines();
        let degenerate = crate::text_geometry::geom_is_degenerate_single_line(
          &cell_txt_for_geom,
          &lines,
          geom,
          Some(&math_map),
        );
        let prev_changed = cmg_inner
          .borrow()
          .as_ref()
          .is_none_or(|(ph, plen, _, _)| *ph != cell_txt_hash || *plen != cell_txt_len);
        if has_preedit || degenerate {
          *cmg_inner.borrow_mut() = None;
        } else {
          *cmg_inner.borrow_mut() =
            Some((cell_txt_hash, cell_txt_len, geom.clone(), math_map.clone()));
        }
        let mut cl = cl_inner.borrow_mut();
        let lines_changed = !(lines.is_empty() && !cl.0.is_empty()) && cl.0 != lines;
        if lines_changed {
          cl.0 = lines;
        }
        drop(cl);
        if prev_changed || lines_changed {
          layout_rev.update(|v| *v = v.wrapping_add(1));
        }
      });
      t = match align_disp.as_str() {
        "center" => t.text_center(),
        "right" => t.text_right(),
        _ => t,
      };
      if children.is_empty() {
        t = t.child(text("\u{200B}"));
      } else {
        for child in children {
          t = t.child(child);
        }
      }
      t
    }))
    // 2. Scoped inline selection rects + blinking caret overlay (zero background change!)
    .child(when(
      move || is_active.get(),
      move || {
        let cl_ov = cl_sel.clone();
        let cmg_ov = cmg_sel.clone();
        let resolve_sel_inner = resolve_sel.clone();
        let cell_font_sel_inner = cell_font_sel.clone();
        view()
          .absolute()
          .inset_0()
          .z_index(4)
          .pointer_events(PointerEvents::None)
          .child(dynamic(move || {
            let _ = layout_rev.get();
            let (s, e) = visual_sel.get();
            let dark = dark_mode.get();
            let p = palette(dark);
            let mut layer = view()
              .absolute()
              .inset_0()
              .pointer_events(PointerEvents::None);
            if s != e {
              let txt_sel = live_text.get_untracked();
              let rects = if let Some((h, len, geom, map)) = cmg_ov.borrow().as_ref()
                && *h == crate::text_geometry::text_content_hash(&txt_sel)
              {
                if *len == 0 {
                  Vec::new()
                } else {
                  map.selection_rects(geom, s.min(e).min(*len), s.max(e).min(*len))
                }
              } else {
                let (ref raw_lines, frame) = *cl_ov.borrow();
                let lines: Cow<'_, [TextLine]> = if lines_usable_for_text(raw_lines, &txt_sel) {
                  Cow::Borrowed(raw_lines.as_slice())
                } else {
                  Cow::Owned(resolve_sel_inner(raw_lines, frame, &txt_sel))
                };
                let measurer = text_measurer();
                selection_rects_for_range(
                  &lines,
                  s.min(e),
                  s.max(e),
                  &cell_font_sel_inner,
                  cell_line_h,
                  &|f, txt| measurer(f, txt),
                )
              };
              for (rx, ry, rw, rh) in rects {
                let inset_y = 1.5_f32;
                layer = layer.child(
                  view()
                    .test_id("mica-table-cell-selection-rect")
                    .absolute()
                    .left(px(rx))
                    .top(px(ry + inset_y))
                    .w(px(rw.max(4.0)))
                    .h(px((rh - inset_y * 2.0).max(14.0)))
                    .rounded(px(2.0))
                    .bg(p.selection_bg),
                );
              }
            } else {
              let (cx, cy, ch) = caret_rect.get();
              let caret_h = (ch - 3.0).clamp(14.0, 20.0);
              let caret_y = cy + ((ch - caret_h) * 0.5).max(0.0);
              layer = layer.child(
                view()
                  .test_id("mica-table-active-caret")
                  .absolute()
                  .left(px(cx))
                  .top(px(caret_y))
                  .w(px(1.5))
                  .h(px(caret_h))
                  .rounded(px(1.0))
                  .bg(move || {
                    if table_caret_blink.get() {
                      palette(dark_mode.get()).accent
                    } else {
                      crate::block_views::TRANSPARENT_RGBA
                    }
                  }),
              );
            }
            layer
          }))
      },
    ))
    // 3. Invisible caret-anchored IME input proxy (`test_id("table-cell-input-...")`)
    .child(when(
      {
        let reading_cell = br_chg.reading_mode();
        move || is_active.get() && !reading_cell.get()
      },
      {
        let br_c = br_chg.clone();
        let br_s = br_sub.clone();
        let bid_n = bid_nav.clone();
        move || {
          let br_c2 = br_c.clone();
          let br_s2 = br_s.clone();
          let br_sa = br_s.clone();
          let bid_n2 = bid_n.clone();
          let bid_sa = bid_n.clone();
          bind_cell_selection_keys(cell_sel);
          // Progressive `Mod+A` inside a focused table cell:
          // 1st press selects all text inside the cell; 2nd press (when already
          // fully selected or cell is empty) expands to the entire table (and a
          // 3rd press in `editor_view.rs` promotes to the full document).
          on_key_with(
            "mod+a",
            KeyOptions {
              when: When::Always,
              for_focus: true,
              ..KeyOptions::default()
            },
            move |_| {
              let text_len = utf16_len(&live_text.get_untracked());
              let (vs, ve) = visual_sel.get_untracked();
              let (lo, hi) = (vs.min(ve), vs.max(ve));
              if text_len > 0 && (lo > 0 || hi < text_len) {
                cell_sel.anchor.set(0);
                cell_sel.backward.set(false);
                desired_sel.set((0, text_len));
                visual_sel.set((0, text_len));
                sel_push_rev.update(|v| *v = v.wrapping_add(1));
                cell_input_ref.set_selection(0, text_len);
              } else {
                let (rows, cols) = br_sa
                  .block_at(live_index(at))
                  .map(|blk| {
                    let m = TableModel::from_block_data(&blk.data);
                    (m.row_count(), m.columns())
                  })
                  .unwrap_or((row_count, live_col_pxs.get_untracked().len()));
                let max_r = rows.saturating_sub(1);
                let max_c = cols.saturating_sub(1);
                focused_cell.set(None);
                table_selection.set(Some((bid_sa.clone(), (0, 0), (max_r, max_c))));
              }
            },
          );
          let init_val = live_text.get_untracked();
          let mount_synced = Rc::new(Cell::new(false));
          let mount_synced_sel = mount_synced.clone();
          let mount_synced_focus = mount_synced.clone();
          let mount_synced_chg = mount_synced;
          input()
            .element_ref(&cell_input_ref)
            .test_id(&format!("table-cell-input-{init_idx}-{r}-{c}"))
            .auto_focus(true)
            .absolute()
            .left(move || px(caret_rect.get().0))
            .top(move || px(caret_rect.get().1))
            .w(px(1.0))
            .h(px(18.0))
            .pointer_events(PointerEvents::None)
            .p_0()
            .border(px(0.0))
            .bg(TRANSPARENT_RGBA)
            .text_color(TRANSPARENT_RGBA)
            .caret(false)
            .multiline(true)
            .scrollbar(false)
            .submit_behavior(SubmitBehavior::Submit)
            .default_value(init_val)
            .selected_range(move || {
              let _ = sel_push_rev.get();
              desired_sel.get()
            })
            .on_focus(move || {
              if let Some(focus) = focus_return {
                focus.writing_in(cell_input_ref, None, last_pointer_is_touch.get_untracked());
              }
              // Focused again (a dialog closed): the caret stays where it was.
              if mount_synced_focus.get() {
                let (s, e) = visual_sel.get_untracked();
                cell_input_ref.set_selection(s, e);
                return;
              }
              // Sync native RichEdit/input selection to the exact clicked/dragged
              // offset so initial `default_value` mount cannot leave caret at end.
              let (s, e) = desired_sel.get_untracked();
              cell_input_ref.set_selection(s, e);
            })
            .on_selection_change(move |sel: &Selection| {
              let reported = (sel.start, sel.end);
              // Ignore asynchronous native selection echoes while the user is
              // actively dragging with the mouse inside this cell.
              if table_drag_anchor.get_untracked().is_some()
                && cell_text_drag_anchor.get_untracked().is_some()
              {
                return;
              }
              // On Windows RichEdit, initial `default_value` (`set_value`) calls
              // `EM_SETSEL` to end-of-text and emits `SelectionChange(end, end)`
              // before `selected_range` / `on_focus` settles. Do not let that
              // first spurious echo snap `visual_sel` back to the end of the cell.
              if !mount_synced_sel.get() {
                let desired = desired_sel.get_untracked();
                if reported == desired {
                  mount_synced_sel.set(true);
                } else {
                  mount_synced_sel.set(true);
                  cell_input_ref.set_selection(desired.0, desired.1);
                  return;
                }
              }
              cell_sel.platform_reported(reported);
              visual_sel.set(reported);
              blink_reset_rev.update(|v| *v = v.wrapping_add(1));
            })
            .on_composition_change(move |comp: &Composition| {
              if comp.composing && !comp.text.is_empty() {
                let off = visual_sel.get_untracked().0;
                cell_preedit.set(Some((off, comp.text.clone())));
              } else {
                cell_preedit.set(None);
              }
            })
            .on_change(move |v: &str| {
              mount_synced_chg.set(true);
              cell_text_drag_anchor.set(None);
              let prev = live_text.get_untracked();
              let next_marks = splice_cell_marks(&prev, &live_marks.get_untracked(), v);
              let caret = caret_after_edit(&prev, visual_sel.get_untracked(), v);
              visual_sel.set((caret, caret));
              live_text.set(v.to_owned());
              live_marks.set(next_marks.clone());
              cell_preedit.set(None);
              blink_reset_rev.update(|v| *v = v.wrapping_add(1));
              br_c2.table_op_live(
                live_index(at),
                TableOp::SetCell {
                  row: r,
                  col: c,
                  cell: TableCell::new(v, next_marks),
                },
              );
            })
            .on_submit(move |_: &str| {
              let next_r = r + 1;
              if next_r < row_count {
                focused_cell.set(Some((bid_n2.clone(), next_r, c)));
              } else {
                // Only Tab out of the last cell adds a row.
                br_s2.table_op(
                  live_index(at),
                  TableOp::Navigate {
                    row: r,
                    col: live_col_pxs.get_untracked().len().saturating_sub(1),
                    direction: TableNavDirection::Tab,
                  },
                );
                focused_cell.set(Some((bid_n2.clone(), next_r, 0)));
              }
            })
        }
      },
    ));

  let handled_pointer_down = Rc::new(Cell::new(false));
  let handled_down_flag = handled_pointer_down.clone();
  let handled_press_flag = handled_pointer_down;

  let place_cell_caret = Rc::new(move |e: &PressEvent, mouse_drag: bool| {
    *pending_link_down.borrow_mut() = None;
    drag_anchor.set(None);
    marquee_selected.set(None);
    br_down.clear_selection();
    editor_focused.set(false);
    table_selection.set(None);
    table_drag_anchor.set(mouse_drag.then(|| (bid_down.clone(), r, c)));

    let off = hit_down(e.position.x.0, e.position.y.0);
    let txt = live_text.get_untracked();
    let max_off = utf16_len(&txt);
    let clicks = if mouse_drag {
      touch_tap_tracker.borrow_mut().reset();
      e.clicks.clamp(1, 3)
    } else {
      let mut taps = touch_tap_tracker.borrow_mut();
      if !is_active.get_untracked() {
        taps.reset();
      }
      taps.bump(
        e.page_position.x.0,
        e.page_position.y.0,
        crate::touch_selection::now_ms(),
      )
    };
    if clicks == 1
      && !e.modifiers.alt
      && let Some(href) = hit_link_down(e.position.x.0, e.position.y.0)
    {
      *pending_link_down.borrow_mut() = Some((href, e.page_position.x.0, e.page_position.y.0));
    }
    let (sel_start, sel_end, anchor) = if clicks == 3 {
      (0, max_off, None)
    } else if clicks == 2 {
      let (ws, we) = crate::touch_selection::touch_word_bounds(&txt, off);
      (ws, we, Some(ws))
    } else {
      (off, off, Some(off))
    };
    cell_text_drag_anchor.set(if mouse_drag { anchor } else { None });
    cell_sel.anchor.set(sel_start);
    cell_sel.backward.set(false);
    desired_sel.set((sel_start, sel_end));
    visual_sel.set((sel_start, sel_end));
    sel_push_rev.update(|v| *v = v.wrapping_add(1));
    blink_reset_rev.update(|v| *v = v.wrapping_add(1));
    // The first tap mounts an auto-focused field. On later taps, explicitly
    // retaining its focus keeps the Web compatibility click from blurring it.
    if !mouse_drag && is_active.get_untracked() {
      cell_input_ref.focus();
    }
    focused_cell.set(Some((bid_down.clone(), r, c)));
  });
  let place_on_down = place_cell_caret.clone();

  let mut cell_box = view()
    .test_id(&format!("table-cell-{init_idx}-{r}-{c}"))
    .focusable(false)
    .w(move || px(live_col_pxs.get().get(c).copied().unwrap_or(80.0)))
    .flex_shrink_0()
    .min_w(px(0.0))
    .overflow_hidden()
    .px_3()
    .py_2()
    .cursor(Cursor::Text)
    .style_when(hovering_link, |s| s.cursor(Cursor::Pointer))
    .bg(move || {
      if is_in_multi_sel.get() {
        palette(dark_mode.get()).selection_bg
      } else {
        TRANSPARENT_RGBA
      }
    })
    .on_mouse_enter(move |_: &MouseEvent| {
      hovered_cell.set(Some((r, c)));
    })
    .on_mouse_leave(move |_: &MouseEvent| {
      if hovering_link.get_untracked() {
        hovering_link.set(false);
      }
    })
    .on_press_down(move |e: &PressEvent| {
      handled_down_flag.set(false);
      if !last_pointer_is_touch.get_untracked() {
        handled_down_flag.set(true);
        place_on_down(e, true);
      }
    })
    .on_mouse_move(move |e: &MouseEvent| {
      if e.pressed_button != Some(MouseButton::Left) {
        if cell_text_drag_anchor.get_untracked().is_some() {
          cell_text_drag_anchor.set(None);
        }
        if e.pressed_button.is_none() {
          let over = hit_link_move(e.position.x.0, e.position.y.0).is_some();
          if hovering_link.get_untracked() != over {
            hovering_link.set(over);
          }
        }
        return;
      }
      let moved_past_slop = pending_link_move
        .borrow()
        .as_ref()
        .is_some_and(|(_, px0, py0)| {
          (e.page_position.x.0 - *px0).hypot(e.page_position.y.0 - *py0) > 4.0
        });
      if moved_past_slop {
        *pending_link_move.borrow_mut() = None;
      }
      let Some((ref anchor_bid, ar, ac)) = table_drag_anchor.get_untracked() else {
        return;
      };
      if anchor_bid != &bid_move {
        return;
      }
      if ar != r || ac != c || table_selection.get_untracked().is_some() {
        *pending_link_move.borrow_mut() = None;
        cell_text_drag_anchor.set(None);
        if focused_cell.get_untracked().is_some() {
          focused_cell.set(None);
        }
        let next = Some((bid_move.clone(), (ar, ac), (r, c)));
        if table_selection.get_untracked() != next {
          table_selection.set(next);
        }
      } else if let Some(a_off) = cell_text_drag_anchor.get_untracked() {
        // Intra-cell text selection drag while staying inside the same cell
        let cur_off = hit_move(e.position.x.0, e.position.y.0);
        let range = (a_off.min(cur_off), a_off.max(cur_off));
        if visual_sel.get_untracked() != range {
          desired_sel.set(range);
          visual_sel.set(range);
          sel_push_rev.update(|v| *v = v.wrapping_add(1));
        }
      }
    })
    .on_mouse_up(move |_: &MouseEvent| {
      table_drag_anchor.set(None);
      cell_text_drag_anchor.set(None);
    })
    .on_press(move |e: &PressEvent| {
      // A scroll cancels the press. Only a completed touch tap opens the cell IME.
      let touch_tap = e.clicks > 0 && last_pointer_is_touch.get_untracked();
      if touch_tap {
        place_cell_caret(e, false);
      }
      if let Some((href, _, _)) = pending_link_press.borrow_mut().take() {
        let (vs, ve) = visual_sel.get_untracked();
        if vs == ve && table_selection.get_untracked().is_none() {
          open_editor_link(&href, open_page_cb.as_ref());
        }
      }
      // Keep the clicked offset; only keyboard/accessibility activation falls back to the end.
      if handled_press_flag.replace(false) || touch_tap {
        return;
      }
      if table_selection.get_untracked().is_none() {
        let end = utf16_len(&live_text.get_untracked());
        desired_sel.set((end, end));
        visual_sel.set((end, end));
        sel_push_rev.update(|v| *v = v.wrapping_add(1));
        blink_reset_rev.update(|v| *v = v.wrapping_add(1));
        focused_cell.set(Some((bid_press.clone(), r, c)));
      }
    })
    .child(text_box);

  if c > 0 {
    cell_box = cell_box
      .border_l_1()
      .border_color(move || palette(dark_mode.get()).border_subtle);
  }
  cell_box
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn adaptive_table_column_widths_give_long_content_more_space() {
    let model = TableModel::new(
      vec![
        vec![TableCell::plain("项"), TableCell::plain("值")],
        vec![
          TableCell::plain("版本"),
          TableCell::plain("Ubuntu 24.04.3 LTS / CUDA 13.0 / PyTorch 2.8 / NCCL 2.27"),
        ],
      ],
      true,
      "left",
      0.0,
      None,
      None,
    );
    let (wide, shares, _px) = compute_adaptive_table_layout(&model);
    assert!(!wide);
    assert_eq!(shares.len(), 2);
    assert!(
      shares[0] < 0.25 && shares[1] > 0.75,
      "short key column should stay compact (<25%), long value column >75%, got {:?}",
      shares
    );
  }

  #[test]
  fn wide_page_adaptive_table_caps_narrow_columns_to_max_content_without_dead_whitespace() {
    // Case 1: 2-column KV table on a wide 1350px page (repro of user screenshot 1).
    let kv_model = TableModel::new(
      vec![
        vec![TableCell::plain("项目"), TableCell::plain("内容")],
        vec![TableCell::plain("站点"), TableCell::plain("ReadyIDC")],
        vec![
          TableCell::plain("管理 IP / BMC IP"),
          TableCell::plain("10.1.10.25 (OS 管理口) / 10.1.40.25 (BMC)"),
        ],
        vec![
          TableCell::plain("标配存储基线"),
          TableCell::plain(
            "2 × 960 GB 系统盘 (SAMSUNG MZQL2960HCJR-00A07) + 8 × 3.84 TB 数据盘 (SAMSUNG MZQL23T8HCLS-00A07)",
          ),
        ],
        vec![
          TableCell::plain("故障硬件（待 RMA）"),
          TableCell::plain(
            "Samsung PM9A3 3.84TB U.2 NVMe SSD，型号 SAMSUNG MZQL23T8HCLS-00A07，原序列号 S64HNT0Y611507，原固件 GDC5A02Q",
          ),
        ],
      ],
      true,
      "left",
      1.0,
      None,
      None,
    );
    let (_, _, kv_max_pxs) = compute_adaptive_table_layout(&kv_model);
    let kv_wide = distribute_adaptive_col_pixels(&kv_max_pxs, 1350.0);
    assert!(
      kv_wide[0] >= 140.0 && kv_wide[0] <= 200.0,
      "narrow KV key column on 1350px page must stay tightly capped near max-content (140..=200px), got {:?}",
      kv_wide
    );
    assert!(
      kv_wide[1] >= 1150.0,
      "long KV value column must receive the remaining page width, got {:?}",
      kv_wide
    );

    // Case 2: 3-column timeline table on a wide 1350px page (repro of user screenshot 2).
    let timeline_model = TableModel::new(
      vec![
        vec![
          TableCell::plain("时间 (UTC+7)"),
          TableCell::plain("事件 / 阶段"),
          TableCell::plain("证据来源与说明"),
        ],
        vec![
          TableCell::new(
            "2026-12-25 23:56 ~ 12-26 00:12",
            vec![
              EditorMark::new(0, 16, "code"),
              EditorMark::new(19, 30, "code"),
            ],
          ),
          TableCell::plain("整机 AC 断电与 Power Cycle"),
          TableCell::plain(
            "boot -10 内核日志记录 nvme nvme2: controller is down; will reset: CSTS=0x3, PCI_STATUS=0x10，udisksd 捕获原 SN S64HNT0Y611507，随后 Device not ready; aborting reset, CSTS=0x3、Disabling device after reset failure: -19",
          ),
        ],
      ],
      true,
      "left",
      1.0,
      None,
      None,
    );
    let (_, _, tl_max_pxs) = compute_adaptive_table_layout(&timeline_model);
    let tl_wide = distribute_adaptive_col_pixels(&tl_max_pxs, 1350.0);
    assert!(
      tl_wide[0] >= 210.0 && tl_wide[0] <= 285.0,
      "timestamp column on 1350px page must fit single-line without >100px wasted gap, got {:?}",
      tl_wide
    );
    assert!(
      tl_wide[1] >= 180.0 && tl_wide[1] <= 265.0,
      "short event column must stay compact, got {:?}",
      tl_wide
    );
    assert!(
      tl_wide[2] >= 800.0,
      "long evidence column must receive >=800px (>60%) instead of being squeezed under 50%, got {:?}",
      tl_wide
    );
  }

  #[test]
  fn splice_cell_marks_preserves_and_shifts_bold_marks_across_edits() {
    // "单机柜可用功率 (kW)" with bold over "单机柜可用功率" (u16 0..7)
    let old = "单机柜可用功率 (kW)";
    let marks = vec![EditorMark::new(0, 7, "bold")];

    // Insert prefix "A: " (3 u16) -> bold shifts to 3..10
    let m1 = splice_cell_marks(old, &marks, "A: 单机柜可用功率 (kW)");
    assert_eq!(m1.len(), 1);
    assert_eq!((m1[0].start, m1[0].end), (3, 10));

    // Append suffix " / A+B" after bold -> bold stays 0..7
    let m2 = splice_cell_marks(old, &marks, "单机柜可用功率 (kW) / A+B");
    assert_eq!(m2.len(), 1);
    assert_eq!((m2[0].start, m2[0].end), (0, 7));
  }

  #[test]
  fn apply_column_divider_drag_redistributes_adjacent_columns_cleanly() {
    let shares = vec![0.3, 0.3, 0.4];
    let next = apply_column_divider_drag(&shares, 1, 60.0, 600.0).unwrap();
    assert!((next[0] - 0.4).abs() < 1e-4);
    assert!((next[1] - 0.2).abs() < 1e-4);
    assert!((next[2] - 0.4).abs() < 1e-4);
    assert!(apply_column_divider_drag(&shares, 1, 1.0, 600.0).is_none());
  }

  #[test]
  fn wide_five_column_table_fits_page_width_by_default_and_overflows_only_after_drag() {
    let rows = vec![
      vec![
        TableCell::plain("Fortinet 公告编号"),
        TableCell::plain("CVE 编号"),
        TableCell::plain("严重级别 / CVSSv3"),
        TableCell::plain("漏洞类型与受影响组件"),
        TableCell::plain("风险描述"),
      ],
      vec![
        TableCell::plain("FG-IR-26-268"),
        TableCell::plain("CVE-2026-126254"),
        TableCell::plain("Critical (9.6)"),
        TableCell::plain("数值截断错误 (CWE-197) / BGP Daemon"),
        TableCell::plain("已认证 iBGP 邻居可发送特制报文导致路由属性异常"),
      ],
    ];
    let default_model = TableModel::new(rows.clone(), true, "left", 1.0, None, None);
    let (wide_default, shares_default, _) = compute_adaptive_table_layout(&default_model);
    assert!(
      !wide_default,
      "5-column table must fit page width by default without forcing horizontal overflow"
    );
    assert!((shares_default.iter().sum::<f32>() - 1.0).abs() < 1e-4);

    // Very wide 8-column spec tables automatically enable horizontal scroll at
    // default table_width == 1.0 instead of crushing cells into 1-char columns.
    let eight_col_rows = vec![
      (1..=8)
        .map(|i| TableCell::plain(format!("Spec Column Header {i}")))
        .collect(),
      (1..=8)
        .map(|i| TableCell::plain(format!("NVIDIA H200 / InfiniBand NDR400 value #{i}")))
        .collect(),
    ];
    let eight_col_model = TableModel::new(eight_col_rows, true, "left", 1.0, None, None);
    let (wide_eight, _, px_eight) = compute_adaptive_table_layout(&eight_col_model);
    assert!(
      wide_eight,
      "8-column wide table must auto-enable horizontal scroll instead of squishing cells"
    );
    assert_eq!(px_eight.len(), 8);

    // Dragging wider than page width sets table_width > 1.0 and preserves near-equal custom shares.
    let widened_model = TableModel::new(
      rows,
      true,
      "left",
      1.35,
      Some(vec![0.20, 0.20, 0.20, 0.20, 0.20]),
      None,
    );
    let (wide_after, shares_after, _) = compute_adaptive_table_layout(&widened_model);
    assert!(
      wide_after,
      "widened table with table_width > 1.0 must allow horizontal overflow"
    );
    for s in shares_after {
      assert!(
        (s - 0.20).abs() < 1e-4,
        "custom near-equal shares must not snap back to auto: {s}"
      );
    }
  }

  #[test]
  fn compute_live_column_drag_handles_inner_dividers_overflow_and_right_edge() {
    let start = vec![150.0, 150.0, 200.0];

    // Inner divider right within slack: total width stays 500px, col0 grows, col1 shrinks.
    let inner = compute_live_column_drag(&start, 1, 40.0, 48.0, 2000.0);
    assert_eq!(inner, vec![190.0, 110.0, 200.0]);

    // Inner divider dragged past right column's floor: col1 clamps to 48px and total expands.
    let inner_overflow = compute_live_column_drag(&start, 1, 150.0, 48.0, 2000.0);
    assert!((inner_overflow[0] - 300.0).abs() < 1e-3);
    assert!((inner_overflow[1] - 48.0).abs() < 1e-3);
    assert!((inner_overflow[2] - 200.0).abs() < 1e-3);
    assert!(inner_overflow.iter().sum::<f32>() > 500.0);

    // Rightmost edge dragged right: last column grows 1:1, earlier columns stay unchanged.
    let right_grow = compute_live_column_drag(&start, 3, 180.0, 48.0, 2000.0);
    assert_eq!(right_grow, vec![150.0, 150.0, 380.0]);

    // Rightmost edge dragged left past last column's floor: trims last column then earlier columns.
    let right_shrink = compute_live_column_drag(&start, 3, -202.0, 48.0, 2000.0);
    assert!((right_shrink[2] - 48.0).abs() < 1e-3);
    assert!((right_shrink.iter().sum::<f32>() - 298.0).abs() < 1e-3);
    assert!(right_shrink[0] >= 48.0 && right_shrink[1] >= 48.0);
  }
}
