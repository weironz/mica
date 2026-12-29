//! Caret & selection visual anchor measurement for Mica's virtualized editor:
//! - Floating selection bubble menu positioning (above/below selected text)
//! - Caret-anchored `/` slash menu positioning (below/above caret)
//! - Hidden native IME proxy positioning (tracks active caret so OS CJK
//!   candidate windows open right beside the caret rather than at `(0, 0)`)
//! - Cross-block vertical arrow navigation preserving visual `preferred_x`

use crate::i18n::{text, ui};
use std::{
  cell::{Cell, RefCell},
  rc::Rc,
  time::Duration,
};

use mica_editor::{DocPosition, DocSelection, EditorCommand, utf16::utf16_len};
use nsh_base::{button, input};
use nsh_core::{
  SubmitBehavior, WheelDelta, WheelEvent,
  color::Rgba,
  element::{
    AnimatedValue, ClaimRequest, ElementRef, ImageSrc, PointerEvents, ResponderEvent, ScrollEvent,
    TouchClaim, animated_value, svg, text_measurer, watch_scroll,
  },
  geometry::{Bounds, Points, px},
  prelude::*,
};

use crate::{
  editor_bridge::MicaDocumentBridge,
  mica_theme::palette,
  text_geometry::{
    VisibleLayoutCache, caret_rect_for_offset, offset_at_point, resolve_lines_for_block,
    selection_rects_for_range, vertical_move_offset,
  },
};

/// Schedules a coalesced async measurement to place the hidden native IME input
/// sink at the active caret's local coordinates inside `paper_ref`, so
/// Windows/macOS CJK IME candidate windows follow the typing caret accurately
/// without flooding the platform measure bridge during rapid key-repeat bursts.
pub fn schedule_ime_sink_pos_update(
  bridge: &MicaDocumentBridge,
  layouts: &Rc<RefCell<VisibleLayoutCache>>,
  paper_ref: ElementRef,
  pos: DocPosition,
  ime_sink_pos: Signal<(f32, f32)>,
) {
  thread_local! {
    static IME_POS_GEN: Cell<u64> = const { Cell::new(0) };
  }
  let seq = IME_POS_GEN.with(|c| {
    let next = c.get().wrapping_add(1);
    c.set(next);
    next
  });
  let Some(bid) = bridge.block_id_at(pos.node) else {
    return;
  };
  let (text_ref, row_ref, caret_local) = {
    let cache = layouts.borrow();
    let tref = cache.text_refs.get(&bid).copied();
    let rref = cache.row_refs.get(&bid).map(|(_, r)| *r);
    let measure = text_measurer();
    let block_text = bridge
      .block_at(pos.node)
      .map(|b| b.text)
      .unwrap_or_default();
    let caret = cache.blocks.get(&bid).map(|info| {
      if let Some(rect) =
        cache.caret_rect_from_geom(&bid, &block_text, pos.offset, info.line_height.max(24.0))
      {
        return rect;
      }
      let lines = cache.resolve_lines_cached(
        &bid,
        &block_text,
        760.0,
        &info.font,
        info.line_height.max(24.0),
        &measure,
      );
      caret_rect_for_offset(&lines, pos.offset, &info.font, info.line_height, &measure)
    });
    (tref, rref, caret)
  };
  if text_ref.is_none() && row_ref.is_none() {
    return;
  }
  spawn(async move {
    timer(Duration::from_millis(16)).await;
    if IME_POS_GEN.with(Cell::get) != seq {
      return;
    }
    let Some(pm) = paper_ref.measure().await else {
      return;
    };
    if IME_POS_GEN.with(Cell::get) != seq {
      return;
    }
    let vw = pm.frame.size.width.0.max(120.0);
    let vh = pm.frame.size.height.0.max(80.0);
    let anchor_m = if let Some(tref) = text_ref {
      tref.measure().await
    } else if let Some(rref) = row_ref {
      rref.measure().await
    } else {
      None
    };
    if IME_POS_GEN.with(Cell::get) != seq {
      return;
    }
    let Some(tm) = anchor_m else {
      return;
    };
    let base_x = tm.page.x.0 - pm.page.x.0;
    let base_y = tm.page.y.0 - pm.page.y.0;
    let (cx, cy) = match caret_local {
      Some((lx, ly, _)) => (base_x + lx, base_y + ly),
      None => (base_x, base_y),
    };
    let clamped_x = cx.clamp(4.0, (vw - 8.0).max(4.0));
    let clamped_y = cy.clamp(4.0, (vh - 24.0).max(4.0));
    ime_sink_pos.set((clamped_x, clamped_y));
  });
}

/// Schedules an async measurement to anchor the `/` slash command menu directly
/// below (or above, when near the bottom edge) the active caret.
pub fn schedule_slash_anchor_update(
  bridge: &MicaDocumentBridge,
  layouts: &Rc<RefCell<VisibleLayoutCache>>,
  paper_ref: ElementRef,
  menu_w: f32,
  menu_h: f32,
  anchor_sig: Signal<(f32, f32)>,
) {
  let Some(sel) = bridge.selection() else {
    return;
  };
  let pos = sel.focus_pos();
  let Some(bid) = bridge.block_id_at(pos.node) else {
    return;
  };
  let (text_ref, row_ref, caret_local) = {
    let cache = layouts.borrow();
    let tref = cache.text_refs.get(&bid).copied();
    let rref = cache.row_refs.get(&bid).map(|(_, r)| *r);
    let measure = text_measurer();
    let block_text = bridge
      .block_at(pos.node)
      .map(|b| b.text)
      .unwrap_or_default();
    let caret = cache.blocks.get(&bid).map(|info| {
      if let Some(rect) =
        cache.caret_rect_from_geom(&bid, &block_text, pos.offset, info.line_height.max(24.0))
      {
        return rect;
      }
      let lines = resolve_lines_for_block(
        Some(info),
        &block_text,
        760.0,
        &info.font,
        info.line_height.max(24.0),
        &measure,
      );
      caret_rect_for_offset(&lines, pos.offset, &info.font, info.line_height, &measure)
    });
    (tref, rref, caret)
  };
  spawn(async move {
    let Some(pm) = paper_ref.measure().await else {
      return;
    };
    let vw = pm.frame.size.width.0.max(menu_w + 32.0);
    let vh = pm.frame.size.height.0.max(menu_h + 32.0);
    let tm = if let Some(tref) = text_ref {
      tref.measure().await
    } else if let Some(rref) = row_ref {
      rref.measure().await
    } else {
      None
    };
    let (cx, caret_top, caret_bottom) = if let Some(m) = tm {
      let bx = m.page.x.0 - pm.page.x.0;
      let by = m.page.y.0 - pm.page.y.0;
      match caret_local {
        Some((lx, ly, lh)) => (bx + lx, by + ly, by + ly + lh.max(20.0)),
        None => (bx, by, by + 24.0),
      }
    } else {
      ((vw - menu_w) * 0.5, 56.0, 80.0)
    };
    let left = cx.clamp(12.0, (vw - menu_w - 12.0).max(12.0));
    let below = caret_bottom + 6.0;
    let above = caret_top - menu_h - 6.0;
    let top = if below + menu_h <= vh - 8.0 || above < 8.0 {
      below.clamp(8.0, (vh - menu_h - 8.0).max(8.0))
    } else {
      above.max(8.0)
    };
    anchor_sig.set((left, top));
  });
}

/// Schedules an async measurement to position the floating selection bubble
/// toolbar directly ABOVE (or below, when near top edge) the selected text.
pub fn schedule_bubble_anchor_update(
  bridge: &MicaDocumentBridge,
  layouts: &Rc<RefCell<VisibleLayoutCache>>,
  paper_ref: ElementRef,
  page_width: f32,
  sel: DocSelection,
  bubble_anchor: Signal<(f32, f32)>,
) {
  let start_p = sel.start_pos();
  let end_p = sel.end_pos();
  let focus_p = sel.focus_pos();

  let pick_block = |idx: usize| -> Option<(usize, String, ElementRef, Option<ElementRef>)> {
    let bid = bridge.block_id_at(idx)?;
    let cache = layouts.borrow();
    let (_, row_ref) = *cache.row_refs.get(&bid)?;
    let text_ref = cache.text_refs.get(&bid).copied();
    Some((idx, bid, row_ref, text_ref))
  };

  let Some((target_idx, bid, row_ref, text_ref)) =
    pick_block(start_p.node).or_else(|| pick_block(focus_p.node))
  else {
    return;
  };

  let local_rect_opt = {
    let block_text = bridge
      .block_at(target_idx)
      .map(|b| b.text)
      .unwrap_or_default();
    let b_len = utf16_len(&block_text);
    let s_u16 = if target_idx == start_p.node {
      start_p.offset
    } else {
      0
    };
    let e_u16 = if target_idx == end_p.node {
      end_p.offset
    } else {
      b_len.max(1)
    };
    let cache = layouts.borrow();
    let measure = text_measurer();
    cache.blocks.get(&bid).and_then(|info| {
      let fallback_w = if crate::page_width::is_full_width(page_width) {
        820.0
      } else {
        (page_width - 48.0).max(200.0)
      };
      let lines = resolve_lines_for_block(
        Some(info),
        &block_text,
        fallback_w,
        &info.font,
        info.line_height.max(24.0),
        &measure,
      );
      let rects = cache
        .selection_rects_from_geom(&bid, &block_text, s_u16, e_u16, info.line_height.max(24.0))
        .unwrap_or_else(|| {
          selection_rects_for_range(&lines, s_u16, e_u16, &info.font, info.line_height, &measure)
        });
      rects.first().copied()
    })
  };

  spawn(async move {
    let Some(pm) = paper_ref.measure().await else {
      return;
    };
    let vw = pm.frame.size.width.0.max(260.0);
    let vh = pm.frame.size.height.0.max(200.0);
    let bubble_w: f32 = if vw < 640.0 { 236.0 } else { 468.0 };
    const BUBBLE_H: f32 = 40.0;

    let anchor_m = if let Some(tref) = text_ref {
      tref.measure().await
    } else {
      None
    };
    let (sel_center_x, sel_top, sel_bottom) = if let Some(tm) = anchor_m {
      let base_x = tm.page.x.0 - pm.page.x.0;
      let base_y = tm.page.y.0 - pm.page.y.0;
      if let Some((rx, ry, rw, rh)) = local_rect_opt {
        (base_x + rx + rw * 0.5, base_y + ry, base_y + ry + rh)
      } else {
        (
          base_x + tm.frame.size.width.0 * 0.5,
          base_y,
          base_y + tm.frame.size.height.0.min(36.0),
        )
      }
    } else if let Some(rm) = row_ref.measure().await {
      let base_y = rm.page.y.0 - pm.page.y.0;
      let _ = crate::page_width::rendered_column_width(page_width, (vw - 24.0).max(0.0));
      (vw * 0.5, base_y, base_y + rm.frame.size.height.0.min(48.0))
    } else {
      return;
    };

    let left = (sel_center_x - bubble_w * 0.5).clamp(12.0, (vw - bubble_w - 12.0).max(12.0));
    let above_top = sel_top - BUBBLE_H - 8.0;
    let below_top = sel_bottom + 8.0;
    let top = if above_top >= 8.0 {
      above_top.min((vh - BUBBLE_H - 8.0).max(8.0))
    } else {
      below_top.clamp(8.0, (vh - BUBBLE_H - 8.0).max(8.0))
    };
    bubble_anchor.set((left, top));
  });
}

/// Schedules an async measurement to place the start (left) and end (right)
/// mobile teardrop selection handles at the exact visual edges of `sel` inside
/// `paper_ref` (`CAP-16-06`).
pub fn schedule_touch_handles_update(
  bridge: &MicaDocumentBridge,
  layouts: &Rc<RefCell<VisibleLayoutCache>>,
  paper_ref: ElementRef,
  page_width: f32,
  sel: DocSelection,
  keep_collapsed: bool,
  anchors: Signal<crate::touch_selection::TouchHandleAnchors>,
) {
  thread_local! {
    static TOUCH_HANDLES_GEN: Cell<u64> = const { Cell::new(0) };
  }
  let seq = TOUCH_HANDLES_GEN.with(|c| {
    let next = c.get().wrapping_add(1);
    c.set(next);
    next
  });
  if sel.is_collapsed() && !keep_collapsed {
    anchors.set(crate::touch_selection::TouchHandleAnchors::default());
    return;
  }
  let start_p = sel.start_pos();
  let end_p = sel.end_pos();
  let collapsed = sel.is_collapsed();
  let fallback_w = if crate::page_width::is_full_width(page_width) {
    820.0
  } else {
    (page_width - 48.0).max(200.0)
  };

  struct HandleEndpointRef {
    row_ref: Option<ElementRef>,
    text_ref: Option<ElementRef>,
    local_pt: Option<(f32, f32)>,
  }

  let measure = text_measurer();
  let endpoint_info = |pos: DocPosition, is_start: bool| -> Option<HandleEndpointRef> {
    let bid = bridge.block_id_at(pos.node)?;
    let cache = layouts.borrow();
    let row_ref = cache.row_refs.get(&bid).map(|(_, r)| *r);
    let text_ref = cache.text_refs.get(&bid).copied();
    let block_text = bridge
      .block_at(pos.node)
      .map(|b| b.text)
      .unwrap_or_default();
    let b_len = utf16_len(&block_text);
    let local_pt = cache.blocks.get(&bid).and_then(|info| {
      let font = if info.font.is_empty() {
        "16px sans-serif"
      } else {
        info.font.as_str()
      };
      let lh = info.line_height.max(24.0);
      if collapsed || (start_p.node != end_p.node && !is_start && end_p.offset == 0) {
        let (cx, cy, ch) = cache
          .caret_rect_from_geom(&bid, &block_text, pos.offset, lh)
          .unwrap_or_else(|| {
            let lines =
              cache.resolve_lines_cached(&bid, &block_text, fallback_w, font, lh, &measure);
            caret_rect_for_offset(&lines, pos.offset, font, lh, &measure)
          });
        return Some((cx, cy + ch));
      }
      let (s_u16, e_u16) = if start_p.node == end_p.node {
        (start_p.offset, end_p.offset)
      } else if is_start {
        (start_p.offset, b_len.max(start_p.offset.saturating_add(1)))
      } else {
        (0, end_p.offset)
      };
      let rects = cache
        .selection_rects_from_geom(&bid, &block_text, s_u16, e_u16, lh)
        .unwrap_or_else(|| {
          let lines = cache.resolve_lines_cached(&bid, &block_text, fallback_w, font, lh, &measure);
          selection_rects_for_range(&lines, s_u16, e_u16, font, lh, &measure)
        });
      let from_rect = if is_start {
        rects.first().map(|&(rx, ry, _, rh)| (rx, ry + rh))
      } else {
        rects.last().map(|&(rx, ry, rw, rh)| (rx + rw, ry + rh))
      };
      from_rect.or_else(|| {
        let (cx, cy, ch) = cache
          .caret_rect_from_geom(&bid, &block_text, pos.offset, lh)
          .unwrap_or_else(|| {
            let lines =
              cache.resolve_lines_cached(&bid, &block_text, fallback_w, font, lh, &measure);
            caret_rect_for_offset(&lines, pos.offset, font, lh, &measure)
          });
        Some((cx, cy + ch))
      })
    });
    Some(HandleEndpointRef {
      row_ref,
      text_ref,
      local_pt,
    })
  };

  let start_ep = endpoint_info(start_p, true);
  let end_ep = endpoint_info(end_p, false);

  // Queue all measurements up front so they resolve in a single layout commit
  // instead of 3 sequential async round-trips.
  let pm_fut = paper_ref.measure();
  let start_t_fut = start_ep
    .as_ref()
    .and_then(|e| e.text_ref)
    .map(|r| r.measure());
  let start_r_fut = start_ep
    .as_ref()
    .and_then(|e| e.row_ref)
    .map(|r| r.measure());
  let end_t_fut = end_ep
    .as_ref()
    .and_then(|e| e.text_ref)
    .map(|r| r.measure());
  let end_r_fut = end_ep.as_ref().and_then(|e| e.row_ref).map(|r| r.measure());
  let start_local = start_ep.as_ref().and_then(|e| e.local_pt);
  let end_local = end_ep.as_ref().and_then(|e| e.local_pt);

  spawn(async move {
    let Some(pm) = pm_fut.await else {
      return;
    };
    if TOUCH_HANDLES_GEN.with(Cell::get) != seq {
      return;
    }
    let vw = pm.frame.size.width.0.max(200.0);
    let vh = pm.frame.size.height.0.max(120.0);

    let st_m = match start_t_fut {
      Some(f) => f.await,
      None => None,
    };
    let sr_m = match start_r_fut {
      Some(f) => f.await,
      None => None,
    };
    let et_m = match end_t_fut {
      Some(f) => f.await,
      None => None,
    };
    let er_m = match end_r_fut {
      Some(f) => f.await,
      None => None,
    };
    if TOUCH_HANDLES_GEN.with(Cell::get) != seq {
      return;
    }

    let resolve_ep = |tm: Option<nsh_core::Measurement>,
                      rm: Option<nsh_core::Measurement>,
                      local_pt: Option<(f32, f32)>,
                      is_start: bool|
     -> Option<(f32, f32)> {
      let (ex, ey) = if let Some(tm) = tm {
        let bx = tm.page.x.0 - pm.page.x.0;
        let by = tm.page.y.0 - pm.page.y.0;
        match local_pt {
          Some((lx, ly)) => (bx + lx, by + ly),
          None if is_start => (bx, by + tm.frame.size.height.0.min(28.0)),
          None => (bx + tm.frame.size.width.0, by + tm.frame.size.height.0),
        }
      } else {
        let rm = rm?;
        let bx = rm.page.x.0 - pm.page.x.0;
        let by = rm.page.y.0 - pm.page.y.0;
        if is_start {
          (bx + 24.0, by + rm.frame.size.height.0)
        } else {
          (
            bx + (rm.frame.size.width.0 - 24.0).max(24.0),
            by + rm.frame.size.height.0,
          )
        }
      };
      if ey < -12.0 || ey > vh + 12.0 {
        return None;
      }
      Some((ex.clamp(8.0, (vw - 8.0).max(8.0)), ey.clamp(0.0, vh)))
    };

    let start = resolve_ep(st_m, sr_m, start_local, true);
    let end = resolve_ep(et_m, er_m, end_local, false);
    anchors.set(crate::touch_selection::TouchHandleAnchors { start, end });
  });
}

/// Moves the caret vertically (`dir = -1` Up, `+1` Down) while preserving the
/// horizontal visual column `preferred_x` across both wrapped lines AND
/// consecutive top-level blocks (CAP-01-03).
pub fn move_caret_vertical_preserving_x(
  bridge: &MicaDocumentBridge,
  layouts: &Rc<RefCell<VisibleLayoutCache>>,
  preferred_x: Signal<Option<f32>>,
  dir: i32,
  shift: bool,
) {
  let Some(sel) = bridge.selection() else {
    return;
  };
  let focus = sel.focus_pos();
  let bi = focus.node;
  let count = bridge.block_len();
  let Some(block) = bridge.block_at(bi) else {
    return;
  };

  let measure = text_measurer();
  let desired_x = preferred_x.get_untracked().or_else(|| {
    let cache = layouts.borrow();
    cache.get(&block.id).map(|layout| {
      if let Some((cx, _, _)) = cache.caret_rect_from_geom(
        &block.id,
        &block.text,
        focus.offset,
        layout.line_height.max(24.0),
      ) {
        return cx;
      }
      let (cx, _, _) = caret_rect_for_offset(
        &layout.lines,
        focus.offset,
        &layout.font,
        layout.line_height,
        &measure,
      );
      cx
    })
  });
  if preferred_x.get_untracked().is_none()
    && let Some(dx) = desired_x
  {
    preferred_x.set(Some(dx));
  }

  // 1. Try moving within wrapped lines of the current block first.
  {
    let cache = layouts.borrow();
    let in_block_next = if let Some(layout) = cache.get(&block.id) {
      match cache.vertical_move_from_geom(
        &block.id,
        &block.text,
        focus.offset,
        dir,
        desired_x,
        layout.line_height.max(24.0),
      ) {
        Some(res) => res,
        None => vertical_move_offset(
          &layout.lines,
          focus.offset,
          dir,
          desired_x,
          &layout.font,
          &measure,
        ),
      }
    } else {
      None
    };
    if let Some(next_off) = in_block_next {
      drop(cache);
      let next = DocPosition::new(bi, next_off);
      let anchor = if shift { sel.anchor_pos() } else { next };
      bridge.set_selection(DocSelection::from_positions(anchor, next));
      return;
    }
  }

  // 2. Step into the previous / next block and land at the visually nearest
  //    column (`desired_x`) on its bottom line (moving up) or top line (moving down).
  let target_bi = if dir < 0 {
    bi.saturating_sub(1)
  } else {
    (bi + 1).min(count.saturating_sub(1))
  };
  if target_bi == bi {
    return;
  }
  let Some(target_block) = bridge.block_at(target_bi) else {
    return;
  };
  let target_len = utf16_len(&target_block.text);
  let target_off = {
    let cache = layouts.borrow();
    if let (Some(dx), Some(t_layout)) = (desired_x, cache.get(&target_block.id))
      && !t_layout.lines.is_empty()
    {
      let target_line = if dir < 0 {
        t_layout.lines.last().unwrap()
      } else {
        &t_layout.lines[0]
      };
      let mid_y = target_line.y.0 + target_line.height.0 * 0.5;
      cache
        .hit_offset_from_geom(&target_block.id, &target_block.text, dx, mid_y)
        .unwrap_or_else(|| {
          offset_at_point(&t_layout.lines, dx, mid_y, &t_layout.font, &measure).min(target_len)
        })
    } else {
      focus.offset.min(target_len)
    }
  };
  let next = DocPosition::new(target_bi, target_off);
  let anchor = if shift { sel.anchor_pos() } else { next };
  bridge.set_selection(DocSelection::from_positions(anchor, next));
  bridge.request_keep_block_visible(target_bi);
}

/// Active inline math (`$...$`) click-to-edit state (`CAP-07-05`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineMathEdit {
  pub block_index: usize,
  pub start: u32,
  pub end: u32,
  pub draft: String,
}

/// Interactive floating popover for inline LaTeX formulas (`$...$`):
/// shows a live RaTeX SVG preview alongside a LaTeX source editor with
/// `保存` / `删除` / `取消` actions (`CAP-07-05`).
pub fn inline_math_popover_view(
  edit_sig: Signal<Option<InlineMathEdit>>,
  anchor: Signal<(f32, f32)>,
  bridge: Rc<MicaDocumentBridge>,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  when(
    move || edit_sig.get().is_some(),
    move || {
      let br_save = bridge.clone();
      let br_enter = bridge.clone();
      let br_del = bridge.clone();
      let br_cancel = bridge.clone();
      let (ax, ay) = anchor.get();
      let left = ax.clamp(12.0, 420.0);
      let top = (ay + 28.0).max(16.0);

      view()
        .test_id("inline-math-popover")
        .absolute()
        .left(px(left))
        .top(px(top))
        .w(px(320.0))
        .p(px(10.0))
        .gap(px(8.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(move || palette(dark_mode.get()).border_normal)
        .bg(move || palette(dark_mode.get()).surface_overlay)
        .z_index(40)
        .child(
          // Live RaTeX inline SVG preview
          view()
            .w_full()
            .min_h(px(34.0))
            .px_2()
            .py_1()
            .rounded(px(6.0))
            .bg(move || palette(dark_mode.get()).surface_sunken)
            .items_center()
            .justify_center()
            .child(dynamic(move || {
              let _ = crate::preview_render::preview_rev().get();
              let src = edit_sig.get().map(|e| e.draft).unwrap_or_default();
              let p = palette(dark_mode.get());
              if src.trim().is_empty() {
                text("输入 LaTeX 行内公式")
                  .text_size(px(12.0))
                  .text_color(p.text_faint)
                  .into_element()
              } else if let Some(m) = crate::preview_render::render_math_cached(
                src.trim(),
                false,
                crate::extension_themes::role(dark_mode.get(), "text")
                  .as_deref()
                  .unwrap_or(p.text_primary_hex),
              ) {
                let w = (m.width * 18.0).clamp(16.0, 290.0) as f32;
                let h = (m.height * 18.0).clamp(18.0, 84.0) as f32;
                svg(ImageSrc::svg_markup(&m.svg))
                  .w(px(w))
                  .h(px(h))
                  .into_element()
              } else {
                text(src)
                  .text_size(px(13.0))
                  .text_color(p.accent)
                  .into_element()
              }
            })),
        )
        .child(
          input()
            .test_id("inline-math-input")
            .placeholder(ui("例如: E = mc^2"))
            .submit_behavior(SubmitBehavior::Submit)
            .w_full()
            .h(px(30.0))
            .px_2()
            .rounded(px(6.0))
            .border_1()
            .border_color(move || palette(dark_mode.get()).border_normal)
            .bg(move || palette(dark_mode.get()).surface_base)
            .text_size(px(12.5))
            .text_color(move || palette(dark_mode.get()).text_primary)
            .value(move || edit_sig.get().map(|e| e.draft).unwrap_or_default())
            .on_change(move |v: &str| {
              if let Some(mut cur) = edit_sig.get_untracked() {
                cur.draft = v.to_owned();
                edit_sig.set(Some(cur));
              }
            })
            .on_submit(move |v: &str| {
              if let Some(cur) = edit_sig.get_untracked() {
                br_enter.dispatch(EditorCommand::SetInlineMath {
                  block_index: cur.block_index,
                  start: cur.start,
                  end: cur.end,
                  source: v.trim().to_owned(),
                });
                edit_sig.set(None);
                br_enter.request_focus();
              }
            }),
        )
        .child(
          view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
              button()
                .test_id("inline-math-delete")
                .h(px(26.0))
                .px_2()
                .rounded(px(5.0))
                .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                .on_press(move || {
                  if let Some(cur) = edit_sig.get_untracked() {
                    br_del.dispatch(EditorCommand::SetInlineMath {
                      block_index: cur.block_index,
                      start: cur.start,
                      end: cur.end,
                      source: String::new(),
                    });
                    edit_sig.set(None);
                    br_del.request_focus();
                  }
                })
                .child(
                  text("删除")
                    .text_size(px(12.0))
                    .text_color(move || palette(dark_mode.get()).danger),
                ),
            )
            .child(
              view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                  button()
                    .test_id("inline-math-cancel")
                    .h(px(26.0))
                    .px_2()
                    .rounded(px(5.0))
                    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                    .on_press(move || {
                      edit_sig.set(None);
                      br_cancel.request_focus();
                    })
                    .child(
                      text("取消")
                        .text_size(px(12.0))
                        .text_color(move || palette(dark_mode.get()).text_muted),
                    ),
                )
                .child(
                  button()
                    .test_id("inline-math-save")
                    .h(px(26.0))
                    .px_3()
                    .rounded(px(5.0))
                    .bg(move || palette(dark_mode.get()).accent)
                    .on_press(move || {
                      if let Some(cur) = edit_sig.get_untracked() {
                        br_save.dispatch(EditorCommand::SetInlineMath {
                          block_index: cur.block_index,
                          start: cur.start,
                          end: cur.end,
                          source: cur.draft.trim().to_owned(),
                        });
                        edit_sig.set(None);
                        br_save.request_focus();
                      }
                    })
                    .child(text("保存").text_size(px(12.0)).text_color(rgb(0xFFFFFF))),
                ),
            ),
        )
    },
  )
}

/// Computes the minimal new `scroll_offset_y` needed to keep a vertical target
/// span `[rel_top, rel_bottom]` (relative to the viewport top) visible inside a
/// viewport of height `viewport_h`, returning `None` when no scroll is needed.
///
/// Crucially, when editing near the bottom of a tall code block whose top half
/// is scrolled above the viewport, the caller passes the active **caret** span
/// rather than the whole block's bounds — so pressing Enter never yanks the
/// hidden top of the code block back into view!
pub fn compute_keep_visible_scroll_target(
  cur_scroll_y: f32,
  viewport_h: f32,
  rel_top: f32,
  rel_bottom: f32,
) -> Option<f32> {
  if viewport_h <= 1.0 {
    return None;
  }
  let top_pad = 12.0_f32;
  let bottom_pad = 16.0_f32;
  if rel_top >= top_pad && rel_bottom <= viewport_h - bottom_pad {
    return None;
  }
  let target_h = (rel_bottom - rel_top).max(0.0);
  // Fallback guard for tall atomic/unmeasured blocks already spanning across
  // the viewport: never yank their clipped top back into view.
  if target_h > (viewport_h - top_pad - bottom_pad)
    && rel_top < top_pad
    && rel_bottom > viewport_h - bottom_pad
  {
    return None;
  }
  let margin = 24.0_f32.min(viewport_h * 0.15);
  if rel_top < top_pad {
    let next = (cur_scroll_y + rel_top - margin).max(0.0);
    ((next - cur_scroll_y).abs() > 0.5).then_some(next)
  } else if rel_bottom > viewport_h - bottom_pad {
    let next = (cur_scroll_y + (rel_bottom - (viewport_h - margin))).max(0.0);
    ((next - cur_scroll_y).abs() > 0.5).then_some(next)
  } else {
    None
  }
}

pub use mica_editor::interaction::edge_autoscroll_speed;

/// Per-line scroll step (pt) for desktop mouse wheels on the document editor
/// (`3 lines × 32pt = 96pt/notch` on Windows default, matching Chromium/Notion
/// ~100px/notch instead of NSH's 16pt/line = 48px/notch default).
pub const EDITOR_WHEEL_LINE_HEIGHT_PX: f32 = 32.0;

/// Computes `(thumb_height, max_travel, scroll_range)` for a vertical scrollbar.
pub fn compute_vertical_scrollbar_metrics(
  rail_h: f32,
  viewport_h: f32,
  content_h: f32,
  min_thumb: f32,
) -> (f32, f32, f32) {
  let rail = rail_h.max(0.0);
  let range = (content_h - viewport_h).max(0.0);
  if rail <= 0.0 || range <= 1.0 {
    return (rail, 0.0, 0.0);
  }
  let min_t = min_thumb.min(rail);
  let thumb_h = (rail * viewport_h / content_h.max(1.0)).clamp(min_t, rail);
  let travel = (rail - thumb_h).max(0.0);
  (thumb_h, travel, range)
}

/// Render-thread-locked vertical scrollbar for the editor `virtual_list`:
/// - Drives thumb `translate_y` directly from `scroll_anim` (bound via
///   `virtual_list.scroll_value(&scroll_anim)`) so the thumb moves on the exact
///   same render frame as mouse-wheel / touchpad scrolling with zero
///   UI→Engine→UI round-trip lag (unlike reactive `nsh_base::scrollbar()`).
/// - Keeps proportional thumb sizing, drag-to-scroll, click-on-track jump, and
///   forwards mouse-wheel events when hovering directly over the 14px bar.
pub fn render_sync_vertical_scrollbar(
  list_ref: ElementRef,
  scroll_anim: AnimatedValue,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  const MIN_THUMB_PX: f32 = 56.0;

  let rail_h = signal(0.0_f32);
  let rail_origin_y = Rc::new(Cell::new(0.0_f32));
  let viewport_h = signal(0.0_f32);
  let content_h = signal(0.0_f32);
  let last_offset_y = Rc::new(Cell::new(0.0_f32));
  let drag_from: Rc<Cell<Option<f32>>> = Rc::new(Cell::new(None));
  let hovered = signal(false);
  let dragging = signal(false);

  let inv_range_anim = animated_value(0.0);
  let travel_anim = animated_value(0.0);
  // Native render-thread animation graph:
  // `clamp(scroll_anim / range, 0..1) * travel` — updates in lockstep with
  // every platform scroll frame with zero engine round-trip.
  let thumb_y = scroll_anim
    .mul(&inv_range_anim)
    .interpolate(&[0.0, 1.0], &[0.0, 1.0])
    .mul(&travel_anim);

  {
    let last_off = last_offset_y.clone();
    let drag_chk = drag_from.clone();
    watch_scroll(
      move || list_ref.node(),
      move |e: &ScrollEvent| {
        let vh = e.size.height.0;
        let ch = e.content_size.height.0;
        if (viewport_h.get_untracked() - vh).abs() > 0.5 {
          viewport_h.set(vh);
        }
        if (content_h.get_untracked() - ch).abs() > 0.5 {
          content_h.set(ch);
        }
        if drag_chk.get().is_none() {
          last_off.set(e.offset.y.0);
        }
      },
    );
  }

  let metrics = computed(move || {
    compute_vertical_scrollbar_metrics(
      rail_h.get(),
      viewport_h.get(),
      content_h.get(),
      MIN_THUMB_PX,
    )
  });
  let scrolls = computed(move || metrics.get().2 > 1.0);

  effect(move || {
    let (_, travel, range) = metrics.get();
    inv_range_anim.set(if range > 1.0 { 1.0 / range } else { 0.0 });
    travel_anim.set(travel);
  });

  let apply_scroll = {
    let last_off = last_offset_y.clone();
    let s_anim = scroll_anim;
    move |offset: f32| {
      let (_, _, range) = metrics.get_untracked();
      let clamped = offset.clamp(0.0, range);
      last_off.set(clamped);
      list_ref.scroll_to_offset(px(clamped), false);
      s_anim.set(clamped);
    }
  };

  let apply_thumb_drag = apply_scroll.clone();
  let apply_track_press = apply_scroll.clone();
  let apply_track_drag = apply_scroll.clone();
  let apply_wheel = apply_scroll;

  let drag_thumb_start = drag_from.clone();
  let drag_thumb_move = drag_from.clone();
  let drag_thumb_rel = drag_from.clone();
  let drag_thumb_term = drag_from.clone();
  let drag_track_start = drag_from.clone();
  let drag_track_move = drag_from.clone();
  let drag_track_rel = drag_from.clone();
  let drag_track_term = drag_from;

  let last_off_thumb = last_offset_y.clone();
  let last_off_wheel = last_offset_y;
  let rail_origin_layout = rail_origin_y.clone();

  let thumb = view()
    .test_id("editor-vertical-scrollbar-thumb")
    .flex_1()
    .rounded(px(4.0))
    .bg(move || {
      let dark = dark_mode.get();
      let a = if dragging.get() || hovered.get() {
        0.44
      } else {
        0.28
      };
      if dark {
        Rgba {
          r: 1.0,
          g: 1.0,
          b: 1.0,
          a,
        }
      } else {
        Rgba {
          r: 0.09,
          g: 0.11,
          b: 0.15,
          a,
        }
      }
    })
    .claim_touches(TouchClaim::on_start().ask(|req: &ClaimRequest| req.claim()))
    .keep_touches(true)
    .on_responder_grant(move |_: &ResponderEvent| {
      let (_, _, range) = metrics.get_untracked();
      let from = last_off_thumb.get().clamp(0.0, range);
      drag_thumb_start.set(Some(from));
      dragging.set(true);
    })
    .on_responder_move(move |e: &ResponderEvent| {
      let Some(from) = drag_thumb_move.get() else {
        return;
      };
      let (_, travel, range) = metrics.get_untracked();
      if travel <= 0.0 || range <= 0.0 {
        return;
      }
      apply_thumb_drag(from + e.gesture.delta.y.0 * range / travel);
    })
    .on_responder_release(move |_: &ResponderEvent| {
      drag_thumb_rel.set(None);
      dragging.set(false);
    })
    .on_responder_terminate(move |_: &ResponderEvent| {
      drag_thumb_term.set(None);
      dragging.set(false);
    });

  let holder = view()
    .flex_shrink_0()
    .flex_col()
    .h(move || Length::from(px(metrics.get().0)))
    .bind_translate_y(&thumb_y)
    .pointer_events(move || {
      if scrolls.get() {
        PointerEvents::BoxNone
      } else {
        PointerEvents::None
      }
    })
    .child(thumb);

  let rail = view()
    .flex_1()
    .flex_col()
    .pointer_events(move || {
      if scrolls.get() {
        PointerEvents::BoxNone
      } else {
        PointerEvents::None
      }
    })
    .on_layout(move |frame: &Bounds<Points>| {
      rail_origin_layout.set(frame.origin.y.0);
      let h = frame.size.height.0;
      if (rail_h.get_untracked() - h).abs() > 0.5 {
        rail_h.set(h);
      }
    })
    .child(holder);

  view()
    .test_id("editor-vertical-scrollbar")
    .absolute()
    .top_0()
    .bottom_0()
    .right_0()
    .w(px(14.0))
    .px(px(3.0))
    .py(px(4.0))
    .z_index(16)
    .flex_col()
    .overflow_hidden()
    .opacity(move || if scrolls.get() { 1.0_f32 } else { 0.0_f32 })
    .pointer_events(move || {
      if scrolls.get() {
        PointerEvents::Auto
      } else {
        PointerEvents::None
      }
    })
    .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
    .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
    .on_wheel(move |ev: &WheelEvent| {
      if ev.modifiers.ctrl || ev.modifiers.cmd {
        return;
      }
      let dy = match ev.delta {
        WheelDelta::Points(pt) => f32::from(pt.y),
        WheelDelta::Lines(pt) => pt.y * EDITOR_WHEEL_LINE_HEIGHT_PX,
      };
      if dy.abs() > 0.01 {
        apply_wheel(last_off_wheel.get() + dy);
      }
    })
    .claim_touches(TouchClaim::on_start().ask(|req: &ClaimRequest| req.claim()))
    .keep_touches(true)
    .on_responder_grant(move |e: &ResponderEvent| {
      let (thumb_h, travel, range) = metrics.get_untracked();
      if travel <= 0.0 || range <= 0.0 {
        return;
      }
      let along = e.location.y.0 - rail_origin_y.get();
      let pos = (along - thumb_h * 0.5).clamp(0.0, travel);
      let offset = (pos / travel) * range;
      drag_track_start.set(Some(offset));
      dragging.set(true);
      apply_track_press(offset);
    })
    .on_responder_move(move |e: &ResponderEvent| {
      let Some(from) = drag_track_move.get() else {
        return;
      };
      let (_, travel, range) = metrics.get_untracked();
      if travel <= 0.0 || range <= 0.0 {
        return;
      }
      apply_track_drag(from + e.gesture.delta.y.0 * range / travel);
    })
    .on_responder_release(move |_: &ResponderEvent| {
      drag_track_rel.set(None);
      dragging.set(false);
    })
    .on_responder_terminate(move |_: &ResponderEvent| {
      drag_track_term.set(None);
      dragging.set(false);
    })
    .child(rail)
}
#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn edge_autoscroll_speed_ramps_smoothly_near_and_past_edges() {
    assert_eq!(edge_autoscroll_speed(300.0, 600.0), 0.0);
    let top_inner = edge_autoscroll_speed(50.0, 600.0);
    let top_outside = edge_autoscroll_speed(-40.0, 600.0);
    assert!(top_inner < 0.0 && top_outside < top_inner);
    let bot_inner = edge_autoscroll_speed(550.0, 600.0);
    let bot_outside = edge_autoscroll_speed(650.0, 600.0);
    assert!(bot_inner > 0.0 && bot_outside > bot_inner);
  }

  #[test]
  fn keep_visible_scroll_never_yanks_clipped_tall_code_block_upward() {
    // Tall code block top is scrolled 300px above viewport (`rel_top = -300`),
    // while active caret at bottom of code block sits at `[360, 382]` inside a
    // 700px viewport -> ZERO scroll!
    assert_eq!(
      compute_keep_visible_scroll_target(500.0, 700.0, 360.0, 382.0),
      None
    );

    // Pressing Enter pushes caret just past the bottom edge (`[690, 712]`):
    // scroll DOWN minimally by ~36px, NEVER upward!
    let next_down = compute_keep_visible_scroll_target(500.0, 700.0, 690.0, 712.0)
      .expect("caret past bottom edge should scroll down slightly");
    assert!(
      next_down > 500.0 && next_down < 560.0,
      "expected minimal downward nudge from 500.0, got {next_down}"
    );

    // Caret moving above top edge (`[-10, 12]`): scroll UP minimally by ~34px.
    let next_up = compute_keep_visible_scroll_target(500.0, 700.0, -10.0, 12.0)
      .expect("caret above top edge should scroll up slightly");
    assert!(
      next_up < 500.0 && next_up > 440.0,
      "expected minimal upward nudge from 500.0, got {next_up}"
    );

    // Fallback atomic block taller than viewport spanning `[-250, 820]`: ZERO jump!
    assert_eq!(
      compute_keep_visible_scroll_target(500.0, 700.0, -250.0, 820.0),
      None
    );
  }

  #[test]
  fn vertical_scrollbar_metrics_scale_proportionally_and_respect_min_thumb() {
    // Fits inside viewport -> zero range & zero travel
    let (_, travel_fit, range_fit) = compute_vertical_scrollbar_metrics(800.0, 800.0, 600.0, 56.0);
    assert_eq!(range_fit, 0.0);
    assert_eq!(travel_fit, 0.0);

    // 2x viewport content -> thumb is half rail, travel is half rail
    let (thumb_2x, travel_2x, range_2x) =
      compute_vertical_scrollbar_metrics(800.0, 800.0, 1600.0, 56.0);
    assert!((thumb_2x - 400.0).abs() < 0.1);
    assert!((travel_2x - 400.0).abs() < 0.1);
    assert!((range_2x - 800.0).abs() < 0.1);

    // Very long document -> thumb clamps to min_thumb (56px)
    let (thumb_long, travel_long, range_long) =
      compute_vertical_scrollbar_metrics(800.0, 800.0, 40000.0, 56.0);
    assert!((thumb_long - 56.0).abs() < 0.1);
    assert!((travel_long - 744.0).abs() < 0.1);
    assert!((range_long - 39200.0).abs() < 0.1);
  }
}
