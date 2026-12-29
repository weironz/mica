//! Skeuomorphic folder cards, portrait document cards, and 2D spring drag-and-drop
//! for the workspace/folder overview pane (Phase 2).
//!
//! Visual anatomy (100% pure Rust + NSH 0.9.0 native UI-thread springs & Canvas,
//! identical across Desktop & Web with zero platform-private blur shaders):
//! - **Folder card**: 40%-tab cubic-bezier backplate -> up to 3 stacked paper sheets
//!   (rear two tilted & fanned out with deterministic text-line sketches; front sheet
//!   upright 0° carrying the first child's real icon/title) -> translucent S-curve
//!   front flap (`0.78 -> 0.97` vertical gradient + `1.5px` lit top rim) tipping
//!   forward on hover/drag-over -> title & `{N} 项` count label.
//! - **Document card**: portrait elevated card with continuous-curve corners, icon,
//!   title, miniature skeleton lines (ready for Phase 3 real content thumbnails),
//!   and relative timestamp footer.
//! - **2D grid drag-and-drop**: 4px threshold, open rounded gray slot placeholder
//!   (`overview-drag-slot`), 2D spring permutation shifts (`translate_x` / `translate_y`
//!   with `ease_spring`), miniature white paper ghost (`overview-drag-ghost-doc`) or
//!   folder pill ghost (`overview-drag-ghost-folder`), open-slot hysteresis, and
//!   drop-into-folder receive bounce (`dip` spring) wired through `TreeDropPlanner`
//!   and `on_reorder_views`.

use crate::i18n::{t, text, tf, ui};
use std::{
  collections::HashSet,
  hash::{Hash, Hasher},
  rc::Rc,
  time::Duration,
};

use nsh_core::{
  AccessibilityRole, ContextMenuEvent, MouseButton, MouseEvent, PointerEvents, PointerType,
  PressEvent, TouchEvent, TouchPhase,
  canvas::CanvasGradient,
  color::Rgba,
  element::{
    CanvasArg, ClaimRequest, KeyOptions, ResponderEvent, TouchClaim, element_ref, on_key_with,
    set_timeout,
  },
  geometry::{Bounds, Percentage, point, px, size},
  keymap::When,
  prelude::*,
};
use uuid::Uuid;

use crate::{
  doc_thumb_view::{ThumbDensity, render_doc_thumb_body},
  mica_icons,
  mica_theme::{MicaPalette, palette},
  workspace_views::{OverviewChildPeek, OverviewItem},
};

/// Minimum pointer travel (px) before a card press becomes an active grid drag.
const CARD_DRAG_THRESHOLD_PX: f32 = 4.0;

/// Grid gutter between cards (px).
pub const GRID_GAP: f32 = 18.0;

/// Folder top-left tab height as a fraction of full card height.
const FOLDER_TAB_RATIO: f32 = 0.115;

/// Lively damped spring for card 2D grid reordering (`k=380, ζ=0.84`).
pub fn grid_spring() -> Spring {
  Spring::from_stiffness(380.0).damping_ratio(0.84)
}

/// Tactile slightly underdamped spring for folder hover/open/mouth/dip (`k=360, ζ=0.72`).
pub fn folder_fx_spring() -> Spring {
  Spring::from_stiffness(360.0).damping_ratio(0.72)
}

/// Snappy spring for drop-arrival receive dip impulse (`k=460, ζ=0.58`).
pub fn arrival_dip_spring() -> Spring {
  Spring::from_stiffness(460.0).damping_ratio(0.58)
}

// ============================================================================
// 1. Pure Grid Metrics, Hit Testing & 2D Permutation Math
// ============================================================================

/// Computed responsive grid cell metrics for a given content width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridMetrics {
  pub columns: usize,
  pub card_w: f32,
  pub card_h: f32,
  pub gap: f32,
}

impl GridMetrics {
  /// Computes responsive 1..=4 column portrait card dimensions for `width`.
  pub fn compute(width: f32) -> Self {
    let w = width.max(200.0);
    let columns = if w >= 1020.0 {
      4
    } else if w >= 720.0 {
      3
    } else if w >= 440.0 {
      2
    } else {
      1
    };
    let gap = GRID_GAP;
    let card_w = ((w - gap * (columns as f32 - 1.0)) / columns as f32)
      .floor()
      .clamp(168.0, 272.0);
    let card_h = (card_w * 1.12).round();
    Self {
      columns,
      card_w,
      card_h,
      gap,
    }
  }

  /// Top-left `(x, y)` origin of grid slot `slot_idx` inside the grid container.
  pub fn slot_origin(&self, slot_idx: usize) -> (f32, f32) {
    let col = slot_idx % self.columns;
    let row = slot_idx / self.columns;
    (
      (col as f32) * (self.card_w + self.gap),
      (row as f32) * (self.card_h + self.gap),
    )
  }

  /// Total vertical height (px) required to hold `count` cards.
  pub fn total_height(&self, count: usize) -> f32 {
    if count == 0 {
      return 0.0;
    }
    let rows = count.div_ceil(self.columns);
    (rows as f32) * self.card_h + ((rows.saturating_sub(1)) as f32) * self.gap
  }
}

/// Where a dragged overview card currently targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverviewDragTarget {
  /// Reorder into sibling slot `slot` (index among non-dragged siblings `0..=kept.len()`).
  ReorderSlot(usize),
  /// Drop inside folder card `folder_view_id`.
  IntoFolder(Uuid),
}

/// Result of hit-testing a grid-local pointer coordinate `(grid_x, grid_y)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverviewDragHit {
  /// Pointer is inside the currently opened slot gap (hold steady to prevent jitter).
  InOpenSlot(usize),
  /// Pointer targets sibling insertion slot `slot`.
  ReorderSlot(usize),
  /// Pointer rests inside the receiving pocket of folder `folder_view_id`.
  IntoFolder(Uuid),
}

/// Complete 2D visual layout snapshot while dragging an overview card.
#[derive(Clone, Debug, PartialEq)]
pub struct GridDragLayout {
  pub dragged_idx: usize,
  pub open_slot: usize,
  pub hover_folder: Option<Uuid>,
  /// Per-item 2D `(dx, dy)` translation offset in px (`(0, 0)` for the lifted card).
  pub shifts: Vec<(f32, f32)>,
}

/// Hit-tests `(grid_x, grid_y)` against the shifted 2D card grid with open-slot hysteresis.
pub fn hit_test_grid(
  grid_x: f32,
  grid_y: f32,
  items: &[OverviewItem],
  dragged_id: Uuid,
  open_slot: usize,
  metrics: GridMetrics,
) -> OverviewDragHit {
  let kept: Vec<usize> = items
    .iter()
    .enumerate()
    .filter(|(_, it)| it.view_id != dragged_id)
    .map(|(i, _)| i)
    .collect();
  if kept.is_empty() {
    return OverviewDragHit::ReorderSlot(0);
  }
  let pitch_x = metrics.card_w + metrics.gap;
  let pitch_y = metrics.card_h + metrics.gap;
  let col = ((grid_x.max(0.0)) / pitch_x).floor() as usize;
  let col = col.min(metrics.columns.saturating_sub(1));
  let row = ((grid_y.max(0.0)) / pitch_y).floor() as usize;
  let visual_slot = row * metrics.columns + col;
  let clamped_open = open_slot.min(kept.len());

  if visual_slot == clamped_open {
    return OverviewDragHit::InOpenSlot(clamped_open);
  }
  let kept_idx = if visual_slot < clamped_open {
    visual_slot
  } else {
    visual_slot - 1
  };
  let Some(&orig_idx) = kept.get(kept_idx) else {
    return OverviewDragHit::ReorderSlot(kept.len());
  };
  let target = &items[orig_idx];
  let lx = (grid_x - (col as f32) * pitch_x).clamp(0.0, metrics.card_w);
  let ly = (grid_y - (row as f32) * pitch_y).clamp(0.0, metrics.card_h);

  // Middle pocket of a folder card accepts drop-into; outer edges reorder before/after.
  if target.is_folder
    && lx >= metrics.card_w * 0.16
    && lx <= metrics.card_w * 0.84
    && ly >= metrics.card_h * 0.14
    && ly <= metrics.card_h * 0.90
  {
    return OverviewDragHit::IntoFolder(target.view_id);
  }

  let place_before = if metrics.columns == 1 {
    ly < metrics.card_h * 0.5
  } else {
    lx < metrics.card_w * 0.5
  };
  if place_before {
    OverviewDragHit::ReorderSlot(kept_idx)
  } else {
    OverviewDragHit::ReorderSlot(kept_idx + 1)
  }
}

/// Computes exact 2D `(dx, dy)` permutation shifts for all cards in the grid.
pub fn compute_grid_drag_layout(
  items: &[OverviewItem],
  dragged_id: Uuid,
  target: Option<OverviewDragTarget>,
  fallback_slot: usize,
  metrics: GridMetrics,
) -> Option<GridDragLayout> {
  let dragged_idx = items.iter().position(|it| it.view_id == dragged_id)?;
  let kept: Vec<usize> = (0..items.len()).filter(|&i| i != dragged_idx).collect();
  let (open_slot, hover_folder) = match target {
    Some(OverviewDragTarget::ReorderSlot(s)) => (s.min(kept.len()), None),
    Some(OverviewDragTarget::IntoFolder(fid)) => {
      let valid = items
        .iter()
        .any(|it| it.view_id == fid && it.is_folder && it.view_id != dragged_id);
      (fallback_slot.min(kept.len()), valid.then_some(fid))
    }
    None => (fallback_slot.min(kept.len()), None),
  };

  let mut shifts = vec![(0.0_f32, 0.0_f32); items.len()];
  for (j, &orig_idx) in kept.iter().enumerate() {
    let visual_idx = if j < open_slot { j } else { j + 1 };
    let (fx, fy) = metrics.slot_origin(orig_idx);
    let (tx, ty) = metrics.slot_origin(visual_idx);
    shifts[orig_idx] = (tx - fx, ty - fy);
  }

  Some(GridDragLayout {
    dragged_idx,
    open_slot,
    hover_folder,
    shifts,
  })
}

/// Plans the new sibling `view_id` order after moving `dragged_id` to `slot`.
///
/// Returns `None` if the order is unchanged (no-op drop).
pub fn plan_reorder_ids(
  items: &[OverviewItem],
  dragged_id: Uuid,
  slot: usize,
) -> Option<Vec<Uuid>> {
  let before_ids: Vec<Uuid> = items.iter().map(|it| it.view_id).collect();
  let mut rest: Vec<Uuid> = before_ids
    .iter()
    .copied()
    .filter(|&id| id != dragged_id)
    .collect();
  if rest.len() == before_ids.len() {
    return None;
  }
  let insert_at = slot.min(rest.len());
  rest.insert(insert_at, dragged_id);
  if rest == before_ids { None } else { Some(rest) }
}

/// Deterministic 64-bit seed from a UUID so paper skeleton lines never flicker across renders.
fn seed_from_uuid(id: Uuid) -> u64 {
  let mut h = std::collections::hash_map::DefaultHasher::new();
  id.hash(&mut h);
  h.finish()
}

/// Deterministic xorshift step returning a float in `[0.0, 1.0)`.
fn next_unit(rng: &mut u64) -> f32 {
  let mut x = *rng;
  if x == 0 {
    x = 0x9e37_79b9_7f4a_7c15;
  }
  x ^= x << 13;
  x ^= x >> 7;
  x ^= x << 17;
  *rng = x;
  (x % 1000) as f32 / 1000.0
}

// ============================================================================
// 2. Skeuomorphic Folder Card Canvas Drawing (Backplate + Papers + Frosted Flap)
// ============================================================================

/// Builds the animated backplate + up-to-3 stacked rotated paper sheets drawing.
fn folder_back_painter(
  w: f32,
  h: f32,
  dark: bool,
  papers: &[OverviewChildPeek],
  open: &AnimatedValue,
  mouth: &AnimatedValue,
  dip: &AnimatedValue,
) -> Painter {
  let p = palette(dark);
  let r = 16.0_f32.min(w * 0.12);
  let tab_x = 0.40 * w;
  let tab_y = FOLDER_TAB_RATIO * h;

  // Lift: -5*open - 2*mouth + 3*dip (UI-thread animated node graph).
  let lift = open.mul(-5.0).add(&mouth.mul(-2.0)).add(&dip.mul(3.0));

  let back_top_col = if dark {
    Rgba {
      r: 1.0,
      g: 1.0,
      b: 1.0,
      a: 0.13,
    }
  } else {
    Rgba {
      r: 0.0,
      g: 0.0,
      b: 0.0,
      a: 0.105,
    }
  };
  let back_bot_col = if dark {
    Rgba {
      r: 1.0,
      g: 1.0,
      b: 1.0,
      a: 0.075,
    }
  } else {
    Rgba {
      r: 0.0,
      g: 0.0,
      b: 0.0,
      a: 0.065,
    }
  };
  let back_grad = CanvasGradient::linear(point(px(0.0), px(0.0)), point(px(0.0), px(h)))
    .add_color_stop(Percentage(0.0), back_top_col)
    .add_color_stop(Percentage(1.0), back_bot_col);

  let mut painter = Painter::new()
    .save()
    .translate(0.0, &lift)
    .begin_path()
    .move_to(0.0, h - r)
    .line_to(0.0, r)
    .quadratic_curve_to(point(px(0.0), px(0.0)), point(px(r), px(0.0)))
    .line_to(tab_x - 20.0, 0.0)
    .bezier_curve_to(
      point(px(tab_x - 4.0), px(0.0)),
      point(px(tab_x - 1.0), px(tab_y)),
      point(px(tab_x + 14.0), px(tab_y)),
    )
    .line_to(w - r, tab_y)
    .quadratic_curve_to(point(px(w), px(tab_y)), point(px(w), px(tab_y + r)))
    .line_to(w, h - r)
    .quadratic_curve_to(point(px(w), px(h)), point(px(w - r), px(h)))
    .line_to(r, h)
    .quadratic_curve_to(point(px(0.0), px(h)), point(px(0.0), px(h - r)))
    .close_path()
    .fill_style(back_grad)
    .fill()
    .restore();

  // Up to 3 stacked papers, painted back-to-front (2 -> 1 -> 0).
  // (rest_dx, rest_top, rest_deg), (rise_dx, rise_top, rise_deg), (part_dx, part_top, part_deg)
  type PaperPoseSpec = ((f32, f32, f32), (f32, f32, f32), (f32, f32, f32));
  const POSES: [PaperPoseSpec; 3] = [
    ((0.0, 0.16, 0.0), (0.0, -0.065, 0.0), (0.0, -0.03, 0.0)),
    (
      (0.03, 0.135, 2.6),
      (0.025, -0.055, 2.0),
      (0.012, -0.02, 1.5),
    ),
    (
      (-0.035, 0.115, -3.1),
      (-0.025, -0.05, -2.4),
      (-0.012, -0.02, -1.5),
    ),
  ];

  let pw = (0.80 * w).round();
  let ph = (0.64 * h).round();
  let paper_r = 9.0_f32;
  let paper_fill = p.surface_overlay;
  let paper_border = if dark {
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
  };
  let paper_shadow = Rgba {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: if dark { 0.32 } else { 0.08 },
  };
  let heading_col = if dark {
    Rgba {
      r: 1.0,
      g: 1.0,
      b: 1.0,
      a: 0.34,
    }
  } else {
    Rgba {
      r: 0.0,
      g: 0.0,
      b: 0.0,
      a: 0.24,
    }
  };
  let line_col = if dark {
    Rgba {
      r: 1.0,
      g: 1.0,
      b: 1.0,
      a: 0.13,
    }
  } else {
    Rgba {
      r: 0.0,
      g: 0.0,
      b: 0.0,
      a: 0.095,
    }
  };

  let count = papers.len().min(3);
  for i in (0..count).rev() {
    let (rest, rise, part) = POSES[i];
    // Combine open + 0.35 * mouth for smooth paper fan-out.
    let fan = open.add(&mouth.mul(0.35));
    let cx = fan
      .mul(rise.0 * w)
      .add(&mouth.mul(part.0 * w))
      .add(w * 0.5 + rest.0 * w);
    let cy = fan
      .mul(rise.1 * h)
      .add(&mouth.mul(part.1 * h))
      .add(&lift)
      .add(rest.1 * h + ph * 0.5);
    let rot_rad = fan
      .mul(rise.2.to_radians())
      .add(&mouth.mul(part.2.to_radians()))
      .add(rest.2.to_radians());

    let sheet_bounds = Bounds::new(point(px(-pw * 0.5), px(-ph * 0.5)), size(px(pw), px(ph)));

    // Sheet body + soft shadow + hairline border.
    painter = painter
      .save()
      .translate(&cx, &cy)
      .rotate(&rot_rad)
      .save()
      .shadow(paper_shadow, px(10.0), point(px(0.0), px(3.0)))
      .begin_path()
      .round_rect(sheet_bounds, px(paper_r))
      .fill_color(paper_fill)
      .fill()
      .restore()
      .begin_path()
      .round_rect(sheet_bounds, px(paper_r))
      .stroke_color(paper_border)
      .line_width(px(1.0))
      .stroke();

    // When the upright front paper (i == 0) carries real miniature content, leave the
    // canvas sheet clean so Layer 2 renders crisp real blocks without ghost lines underneath.
    if i == 0 && papers[0].preview.as_ref().is_some_and(|p| !p.is_empty()) {
      painter = painter.restore();
      continue;
    }

    // Deterministic miniature skeleton text lines (front paper leaves room at top for real title).
    let mut rng = seed_from_uuid(papers[i].view_id);
    let pad = 11.0_f32;
    let inner_w = (pw - 2.0 * pad).max(24.0);
    let mut y = if i == 0 {
      34.0
    } else {
      let h_len = inner_w * (0.44 + 0.28 * next_unit(&mut rng));
      let hb = Bounds::new(
        point(px(-pw * 0.5 + pad), px(-ph * 0.5 + 13.0)),
        size(px(h_len), px(4.0)),
      );
      painter = painter
        .begin_path()
        .round_rect(hb, px(2.0))
        .fill_color(heading_col)
        .fill();
      26.0
    };

    while y < ph - 16.0 {
      let frac = if next_unit(&mut rng) < 0.22 {
        0.34 + 0.28 * next_unit(&mut rng)
      } else {
        0.72 + 0.26 * next_unit(&mut rng)
      };
      let lb = Bounds::new(
        point(px(-pw * 0.5 + pad), px(-ph * 0.5 + y)),
        size(px(inner_w * frac), px(3.0)),
      );
      painter = painter
        .begin_path()
        .round_rect(lb, px(1.5))
        .fill_color(line_col)
        .fill();
      y += 8.0;
    }

    painter = painter.restore();
  }

  painter
}

/// Builds the translucent S-curve front flap drawing (milky top -> opaque label base + lit rim).
fn folder_front_flap_painter(
  w: f32,
  h: f32,
  dark: bool,
  drag_over: bool,
  open: &AnimatedValue,
  mouth: &AnimatedValue,
  dip: &AnimatedValue,
) -> Painter {
  let p = palette(dark);
  let r = 16.0_f32.min(w * 0.12);
  let step = 0.44 * w;

  // Lift & lean animated on UI thread.
  let lift = open.mul(-5.0).add(&mouth.mul(-2.0)).add(&dip.mul(3.0));
  let lean = open
    .mul(0.03 * h)
    .add(&mouth.mul(0.045 * h))
    .add(&dip.mul(0.05 * h));
  let yl = lean.add(&lift).add(0.49 * h);
  let yr = lean.add(&lift).add(0.54 * h);
  let bottom = lift.add(h);
  let bottom_r = lift.add(h - r);

  // Negative inset tips top corners outward toward the viewer as the flap opens.
  let inset = open.mul(-3.0).add(&mouth.mul(-7.0));
  let left_r = inset.add(r);
  let right_edge = inset.mul(-1.0).add(w);
  let right_r = inset.mul(-1.0).add(w - r);
  let yl_r = yl.add(r);
  let yr_r = yr.add(r);

  let face = p.surface_overlay;
  let grad_face = CanvasGradient::linear(point(px(0.0), px(0.46 * h)), point(px(0.0), px(h)))
    .add_color_stop(Percentage(0.0), Rgba { a: 0.78, ..face })
    .add_color_stop(Percentage(0.42), Rgba { a: 0.97, ..face })
    .add_color_stop(Percentage(1.0), Rgba { a: 0.99, ..face });

  let tint_top = if dark {
    Rgba {
      r: 1.0,
      g: 1.0,
      b: 1.0,
      a: 0.035,
    }
  } else {
    Rgba {
      r: 0.0,
      g: 0.0,
      b: 0.0,
      a: 0.014,
    }
  };
  let tint_bot = if dark {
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
  };
  let grad_tint = CanvasGradient::linear(point(px(0.0), px(0.46 * h)), point(px(0.0), px(h)))
    .add_color_stop(Percentage(0.0), tint_top)
    .add_color_stop(Percentage(1.0), tint_bot);

  let drop_shadow = Rgba {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: if dark { 0.34 } else { 0.08 },
  };
  let rim_hairline = if drag_over {
    Rgba {
      a: 0.78,
      ..p.accent
    }
  } else if dark {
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
      a: 0.085,
    }
  };
  let lit_top_edge = if drag_over {
    Rgba {
      a: 0.92,
      ..p.accent
    }
  } else if dark {
    Rgba {
      r: 1.0,
      g: 1.0,
      b: 1.0,
      a: 0.22,
    }
  } else {
    Rgba {
      r: 1.0,
      g: 1.0,
      b: 1.0,
      a: 0.88,
    }
  };

  let trace_top_lip = |p_in: Painter| -> Painter {
    p_in
      .move_to(&inset, &yl_r)
      .quadratic_curve_to(
        point(CanvasArg::from(&inset), CanvasArg::from(&yl)),
        point(CanvasArg::from(&left_r), CanvasArg::from(&yl)),
      )
      .line_to(step - 16.0, &yl)
      .bezier_curve_to(
        point((step + 6.0).into(), CanvasArg::from(&yl)),
        point((step + 6.0).into(), CanvasArg::from(&yr)),
        point((step + 26.0).into(), CanvasArg::from(&yr)),
      )
      .line_to(&right_r, &yr)
      .quadratic_curve_to(
        point(CanvasArg::from(&right_edge), CanvasArg::from(&yr)),
        point(CanvasArg::from(&right_edge), CanvasArg::from(&yr_r)),
      )
  };

  let trace_full_flap = |p_in: Painter| -> Painter {
    trace_top_lip(p_in)
      .line_to(w, &bottom_r)
      .quadratic_curve_to(
        point(w.into(), CanvasArg::from(&bottom)),
        point((w - r).into(), CanvasArg::from(&bottom)),
      )
      .line_to(r, &bottom)
      .quadratic_curve_to(
        point(0.0.into(), CanvasArg::from(&bottom)),
        point(0.0.into(), CanvasArg::from(&bottom_r)),
      )
      .close_path()
  };

  let mut painter = Painter::new();
  // 1. Flap main fill + soft drop shadow underneath.
  painter = trace_full_flap(
    painter
      .save()
      .shadow(drop_shadow, px(18.0), point(px(0.0), px(7.0)))
      .begin_path(),
  )
  .fill_style(grad_face)
  .fill()
  .restore();

  // 2. Subtle cool glass tint overlay to separate front flap from white sheets behind it.
  painter = trace_full_flap(painter.begin_path())
    .fill_style(grad_tint)
    .fill();

  // 3. Hairline outer outline (or accent ring on drag-over).
  painter = trace_full_flap(painter.begin_path())
    .stroke_color(rim_hairline)
    .line_width(px(if drag_over { 2.0 } else { 1.0 }))
    .stroke();

  // 4. Crisp 1.5px lit top edge along the S-curve lip.
  painter = trace_top_lip(painter.begin_path())
    .stroke_color(lit_top_edge)
    .line_width(px(1.5))
    .stroke();

  painter
}

// ============================================================================
// 3. Interactive Drag State & Overview Card Grid View
// ============================================================================

#[derive(Clone, Debug, PartialEq)]
struct PendingCardDrag {
  view_id: Uuid,
  start_page_x: f32,
  start_page_y: f32,
}

#[derive(Clone, Debug, PartialEq)]
struct ActiveCardDrag {
  view_id: Uuid,
  name: String,
  icon: Option<String>,
  is_folder: bool,
  child_count: usize,
  target: Option<OverviewDragTarget>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct CardDragState {
  pending: Option<PendingCardDrag>,
  active: Option<ActiveCardDrag>,
}

/// Callbacks bridging overview card interactions back to the workspace shell.
#[derive(Clone)]
pub struct OverviewGridCallbacks {
  pub on_open_item: Rc<dyn Fn(Uuid, bool)>,
  pub on_reorder_current: Rc<dyn Fn(Vec<Uuid>)>,
  pub on_move_into_folder: Rc<dyn Fn(Uuid, Uuid)>,
  pub on_open_item_menu: Rc<dyn Fn(OverviewItem, f32, f32)>,
  /// True only when `TreeSortMode::Manual` is active; when false, sibling
  /// reorder slots are disabled so persisted manual order is never overwritten,
  /// while dropping cards into folders remains enabled.
  pub manual_sort_enabled: Memo<bool>,
}

/// Interactive portrait card grid with skeuomorphic folder cards & 2D spring drag-and-drop.
pub fn overview_card_grid_view(
  items: Signal<Vec<OverviewItem>>,
  content_width: Signal<f32>,
  dark_mode: Signal<bool>,
  cb: OverviewGridCallbacks,
) -> impl IntoElement {
  let drag_state: Signal<CardDragState> = signal(CardDragState::default());
  let drag_layout: Signal<Option<GridDragLayout>> = signal(None);
  let fallback_slot: Signal<usize> = signal(0usize);
  let drag_pointer: Signal<(f32, f32)> = signal((0.0_f32, 0.0_f32));
  let grid_ref = element_ref();
  let grid_page_origin: Signal<(f32, f32)> = signal((0.0_f32, 0.0_f32));
  let just_dragged = signal(false);
  let last_pointer_is_touch = signal(cfg!(any(target_os = "android", target_os = "ios")));
  let touch_down = signal(false);
  let touch_drag_active = signal(false);
  // `(folder_view_id, seq)` bumped when a card lands inside a folder to trigger dip-bounce.
  let recent_arrival: Signal<Option<(Uuid, u64)>> = signal(None);
  let arrival_seq: Signal<u64> = signal(0u64);

  let metrics_memo = computed(move || GridMetrics::compute(content_width.get()));
  let always_show_card_menu =
    computed(move || last_pointer_is_touch.get() || content_width.get() < 640.0);

  // Escape cancels an active card drag cleanly.
  effect(move || {
    if drag_state.get().active.is_none() {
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
        drag_state.set(CardDragState::default());
        drag_layout.set(None);
      },
    );
  });

  // Recompute 2D grid drag layout whenever active target, items, or grid metrics change.
  effect(move || {
    let list = items.get();
    let m = metrics_memo.get();
    let st = drag_state.get();
    let Some(active) = st.active else {
      if drag_layout.get_untracked().is_some() {
        drag_layout.set(None);
      }
      return;
    };
    let fb = fallback_slot.get_untracked();
    let next = compute_grid_drag_layout(&list, active.view_id, active.target, fb, m);
    if let Some(ref lay) = next
      && lay.hover_folder.is_none()
      && fb != lay.open_slot
    {
      fallback_slot.set(lay.open_slot);
    }
    drag_layout.set(next);
  });

  let manual_enabled_move = cb.manual_sort_enabled;
  let update_target_at_local = move |gx: f32, gy: f32| {
    let mut st = drag_state.get_untracked();
    let Some(active) = st.active.as_mut() else {
      return;
    };
    drag_pointer.set((gx, gy));

    let list = items.get_untracked();
    let m = metrics_memo.get_untracked();
    let cur_open = drag_layout
      .get_untracked()
      .map(|l| l.open_slot)
      .unwrap_or_else(|| fallback_slot.get_untracked());
    let allow_reorder = manual_enabled_move.get_untracked();
    let next_target = match hit_test_grid(gx, gy, &list, active.view_id, cur_open, m) {
      OverviewDragHit::InOpenSlot(_) => return,
      OverviewDragHit::ReorderSlot(s) => {
        if allow_reorder {
          Some(OverviewDragTarget::ReorderSlot(s))
        } else {
          None
        }
      }
      OverviewDragHit::IntoFolder(fid) => Some(OverviewDragTarget::IntoFolder(fid)),
    };
    if active.target != next_target {
      active.target = next_target;
      drag_state.set(st);
    }
  };

  let cb_up = cb.clone();
  let commit_active_drag = Rc::new(move || {
    touch_down.set(false);
    touch_drag_active.set(false);
    let mut st = drag_state.get_untracked();
    if st.active.is_none() && st.pending.is_none() {
      return;
    }
    if let Some(active) = st.active.take() {
      drag_state.set(CardDragState::default());
      drag_layout.set(None);
      just_dragged.set(true);
      let list = items.get_untracked();
      match active.target {
        Some(OverviewDragTarget::IntoFolder(folder_id)) if folder_id != active.view_id => {
          let next_seq = arrival_seq.get_untracked().wrapping_add(1);
          arrival_seq.set(next_seq);
          recent_arrival.set(Some((folder_id, next_seq)));
          (cb_up.on_move_into_folder)(active.view_id, folder_id);
        }
        Some(OverviewDragTarget::ReorderSlot(slot))
          if cb_up.manual_sort_enabled.get_untracked() =>
        {
          if let Some(ordered) = plan_reorder_ids(&list, active.view_id, slot) {
            (cb_up.on_reorder_current)(ordered);
          }
        }
        _ => {}
      }
    } else {
      drag_state.set(CardDragState::default());
    }
  });
  let cancel_active_drag = Rc::new(move || {
    touch_down.set(false);
    touch_drag_active.set(false);
    drag_state.set(CardDragState::default());
    drag_layout.set(None);
  });

  let activate_touch_drag: Rc<dyn Fn(Uuid, f32, f32)> = {
    let manual_en = cb.manual_sort_enabled;
    Rc::new(move |vid: Uuid, page_x: f32, page_y: f32| {
      if !last_pointer_is_touch.get_untracked() {
        return;
      }
      let list = items.get_untracked();
      if let Some((idx, it)) = list.iter().enumerate().find(|(_, x)| x.view_id == vid) {
        let (ox, oy) = grid_page_origin.get_untracked();
        let (gx, gy) = (page_x - ox, page_y - oy);
        fallback_slot.set(idx);
        drag_pointer.set((gx, gy));
        just_dragged.set(true);
        touch_drag_active.set(true);
        drag_state.set(CardDragState {
          pending: None,
          active: Some(ActiveCardDrag {
            view_id: it.view_id,
            name: it.name.clone(),
            icon: it.icon.clone(),
            is_folder: it.is_folder,
            child_count: it.child_count,
            target: if manual_en.get_untracked() {
              Some(OverviewDragTarget::ReorderSlot(idx))
            } else {
              None
            },
          }),
        });
        update_target_at_local(gx, gy);
      }
    })
  };

  let commit_mouse_up = commit_active_drag.clone();
  let commit_resp_rel = commit_active_drag.clone();
  let commit_touch_end = commit_active_drag;
  let cancel_resp_term = cancel_active_drag.clone();
  let cancel_touch = cancel_active_drag;

  view()
    .test_id("overview-card-grid")
    .element_ref(&grid_ref)
    .relative()
    .w_full()
    .min_h(move || {
      px(
        metrics_memo
          .get()
          .total_height(items.get().len())
          .max(180.0),
      )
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
      if !touch_drag_active.get_untracked() {
        return;
      }
      let (ox, oy) = grid_page_origin.get_untracked();
      update_target_at_local(e.page.x.0 - ox, e.page.y.0 - oy);
    })
    .on_responder_release(move |_: &ResponderEvent| {
      commit_resp_rel();
    })
    .on_responder_terminate(move |_: &ResponderEvent| {
      cancel_resp_term();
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
          last_pointer_is_touch.set(is_touch);
          touch_down.set(is_touch);
          let gref = grid_ref;
          spawn(async move {
            if let Some(pm) = gref.measure().await {
              grid_page_origin.set((pm.page.x.0, pm.page.y.0));
            }
          });
        }
        TouchPhase::Move if is_touch => {
          if touch_drag_active.get_untracked() {
            let (ox, oy) = grid_page_origin.get_untracked();
            update_target_at_local(pt.page.x.0 - ox, pt.page.y.0 - oy);
          }
        }
        TouchPhase::End if is_touch => {
          touch_down.set(false);
          if touch_drag_active.get_untracked() {
            commit_touch_end();
          }
        }
        TouchPhase::Cancel if is_touch => {
          touch_down.set(false);
          if touch_drag_active.get_untracked() {
            cancel_touch();
          }
        }
        TouchPhase::Move | TouchPhase::End | TouchPhase::Cancel => {}
      }
    })
    .on_mouse_move(move |e: &MouseEvent| {
      grid_page_origin.set((
        e.page_position.x.0 - e.position.x.0,
        e.page_position.y.0 - e.position.y.0,
      ));
      if touch_drag_active.get_untracked() || touch_down.get_untracked() {
        return;
      }
      let st = drag_state.get_untracked();
      if st.active.is_none() && st.pending.is_none() {
        return;
      }
      if e.pressed_button != Some(MouseButton::Left) {
        drag_state.set(CardDragState::default());
        drag_layout.set(None);
        return;
      }
      let (gx, gy) = (e.position.x.0, e.position.y.0);
      if st.active.is_some() {
        update_target_at_local(gx, gy);
      } else if let Some(pending) = st.pending.clone() {
        let dx = e.page_position.x.0 - pending.start_page_x;
        let dy = e.page_position.y.0 - pending.start_page_y;
        if dx.hypot(dy) >= CARD_DRAG_THRESHOLD_PX {
          let list = items.get_untracked();
          if let Some((idx, it)) = list
            .iter()
            .enumerate()
            .find(|(_, x)| x.view_id == pending.view_id)
          {
            fallback_slot.set(idx);
            drag_pointer.set((gx, gy));
            drag_state.set(CardDragState {
              pending: None,
              active: Some(ActiveCardDrag {
                view_id: it.view_id,
                name: it.name.clone(),
                icon: it.icon.clone(),
                is_folder: it.is_folder,
                child_count: it.child_count,
                target: if manual_enabled_move.get_untracked() {
                  Some(OverviewDragTarget::ReorderSlot(idx))
                } else {
                  None
                },
              }),
            });
            update_target_at_local(gx, gy);
          }
        }
      }
    })
    .on_mouse_up(move |_: &MouseEvent| {
      commit_mouse_up();
    })
    // Rounded recessed gray placeholder slot gliding in 2D during drag.
    .child(overview_drag_slot_overlay(
      drag_layout,
      metrics_memo,
      dark_mode,
    ))
    // Cards positioned in a responsive 2D grid with native UI-thread spring transitions.
    .child(dynamic(move || {
      let list = items.get();
      let m = metrics_memo.get();
      let mut container = view()
        .relative()
        .w_full()
        .h(px(m.total_height(list.len()).max(180.0)));

      for (idx, item) in list.into_iter().enumerate() {
        let (base_x, base_y) = m.slot_origin(idx);
        let vid = item.view_id;
        let is_lifted = computed(move || {
          drag_state
            .get()
            .active
            .as_ref()
            .is_some_and(|a| a.view_id == vid)
        });
        let shift_x = computed(move || {
          drag_layout
            .get()
            .and_then(|l| l.shifts.get(idx).map(|s| s.0))
            .unwrap_or(0.0)
        });
        let shift_y = computed(move || {
          drag_layout
            .get()
            .and_then(|l| l.shifts.get(idx).map(|s| s.1))
            .unwrap_or(0.0)
        });
        let is_drag_over = computed(move || {
          drag_layout
            .get()
            .and_then(|l| l.hover_folder)
            .is_some_and(|fid| fid == vid)
        });

        let open_cb = cb.on_open_item.clone();
        let menu_cb = cb.on_open_item_menu.clone();
        let menu_cb_btn = cb.on_open_item_menu.clone();
        let target_id = if item.is_folder {
          item.view_id
        } else {
          item.object_id
        };
        let is_folder = item.is_folder;
        let card_hovered = signal(false);
        let item_for_btn = item.clone();
        let menu_top = if is_folder {
          (FOLDER_TAB_RATIO * m.card_h + 6.0).round()
        } else {
          (FOLDER_TAB_RATIO * m.card_h * 0.45 + 10.0).round()
        };

        let card_el: AnyElement = if item.is_folder {
          render_folder_card(
            idx,
            item,
            m.card_w,
            m.card_h,
            dark_mode,
            card_hovered,
            is_drag_over,
            recent_arrival,
            drag_state,
            just_dragged,
            Rc::new(move || open_cb(target_id, is_folder)),
            menu_cb,
            activate_touch_drag.clone(),
            touch_down,
          )
          .into_element()
        } else {
          render_doc_card(
            idx,
            item,
            m.card_w,
            m.card_h,
            dark_mode,
            card_hovered,
            drag_state,
            just_dragged,
            Rc::new(move || open_cb(target_id, is_folder)),
            menu_cb,
            activate_touch_drag.clone(),
            touch_down,
          )
          .into_element()
        };

        container = container.child(
          view()
            .test_id(&format!("overview-card-slot-{idx}"))
            .absolute()
            .left(px(base_x))
            .top(px(base_y))
            .w(px(m.card_w))
            .h(px(m.card_h))
            .translate_x(move || px(shift_x.get()))
            .translate_y(move || px(shift_y.get()))
            .transition_transform()
            .ease_spring(grid_spring())
            .opacity(move || if is_lifted.get() { 0.0_f32 } else { 1.0_f32 })
            .child(card_el)
            .child(card_more_button(
              idx,
              card_hovered,
              always_show_card_menu,
              drag_state,
              dark_mode,
              menu_top,
              8.0,
              item_for_btn,
              menu_cb_btn,
            )),
        );
      }
      container
    }))
    // Floating miniature document paper icon or folder pill following cursor.
    .child(overview_drag_ghost_overlay(
      drag_state,
      drag_pointer,
      dark_mode,
    ))
}

#[allow(clippy::too_many_arguments)]
fn render_folder_card(
  idx: usize,
  item: OverviewItem,
  w: f32,
  h: f32,
  dark_mode: Signal<bool>,
  hovered: Signal<bool>,
  is_drag_over: Memo<bool>,
  recent_arrival: Signal<Option<(Uuid, u64)>>,
  drag_state: Signal<CardDragState>,
  just_dragged: Signal<bool>,
  on_open: Rc<dyn Fn()>,
  on_open_item_menu: Rc<dyn Fn(OverviewItem, f32, f32)>,
  on_touch_long_press: Rc<dyn Fn(Uuid, f32, f32)>,
  last_pointer_is_touch: Signal<bool>,
) -> impl IntoElement {
  let vid = item.view_id;
  let item_for_ctx = item.clone();
  let menu_cb_ctx = on_open_item_menu;
  let open_anim = animated_value(0.0);
  let mouth_anim = animated_value(0.0);
  let dip_anim = animated_value(0.0);

  // Drive UI-thread springs for hover & drag-over pocket opening.
  effect(move || {
    let over = is_drag_over.get();
    let dragging_any = drag_state.get().active.is_some();
    let hot = hovered.get() && !dragging_any;
    open_anim.spring(if hot || over { 1.0 } else { 0.0 }, folder_fx_spring());
    mouth_anim.spring(if over { 1.0 } else { 0.0 }, folder_fx_spring());
  });

  // Receive dip-bounce when a dragged card lands inside this folder.
  effect(move || {
    let Some((arr_vid, _)) = recent_arrival.get() else {
      return;
    };
    if arr_vid != vid {
      return;
    }
    dip_anim.set(1.35);
    dip_anim.spring(0.0, arrival_dip_spring());
  });

  let name_label = if item.name.trim().is_empty() {
    t!("未命名文件夹").to_string()
  } else {
    item.name.clone()
  };
  let count_label = tf!("{} 项", "{} items", item.child_count);
  let papers = item.preview_children.clone();
  let front_child = papers.first().cloned();
  let folder_icon = item.icon.clone();
  let pw = (0.80 * w).round();
  let front_left = ((w - pw) * 0.5).round();
  let front_top = (0.16 * h).round();

  let papers_back = papers;
  let front_title_lift = computed(move || {
    let over = is_drag_over.get();
    let hot = hovered.get() && drag_state.get().active.is_none();
    let o = if hot || over { 1.0_f32 } else { 0.0_f32 };
    let m = if over { 1.0_f32 } else { 0.0_f32 };
    -5.0 * o - 2.0 * m - (0.065 * (o + 0.35 * m) + 0.03 * m) * h
  });
  let label_lift = computed(move || {
    let over = is_drag_over.get();
    let hot = hovered.get() && drag_state.get().active.is_none();
    let o = if hot || over { 1.0_f32 } else { 0.0_f32 };
    let m = if over { 1.0_f32 } else { 0.0_f32 };
    -5.0 * o - 2.0 * m + (0.03 * o + 0.045 * m) * h * 0.35
  });

  view()
    .test_id(&format!("overview-card-{idx}"))
    .role(AccessibilityRole::Button)
    .label(name_label.clone())
    .relative()
    .w(px(w))
    .h(px(h))
    .cursor_pointer()
    .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
    .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
    .on_long_press(move |e: &PressEvent| {
      on_touch_long_press(vid, e.page_position.x.0, e.page_position.y.0);
    })
    .on_press_down(move |e: &PressEvent| {
      just_dragged.set(false);
      // Tactile press dip that springs back immediately.
      dip_anim.set(0.65);
      let dip_release = dip_anim;
      drop(set_timeout(Duration::from_millis(85), move || {
        dip_release.spring(0.0, folder_fx_spring());
      }));
      if !last_pointer_is_touch.get_untracked() {
        drag_state.set(CardDragState {
          pending: Some(PendingCardDrag {
            view_id: vid,
            start_page_x: e.page_position.x.0,
            start_page_y: e.page_position.y.0,
          }),
          active: None,
        });
      }
    })
    .on_press(move |_: &PressEvent| {
      if just_dragged.get_untracked() {
        just_dragged.set(false);
        return;
      }
      on_open();
    })
    .on_context_menu(move |e: &ContextMenuEvent| {
      menu_cb_ctx(
        item_for_ctx.clone(),
        e.page_position.x.0,
        e.page_position.y.0,
      );
    })
    // Layer 1: Folder backplate + up to 3 stacked rotated paper sheets.
    .child(
      canvas(move || {
        folder_back_painter(
          w,
          h,
          dark_mode.get(),
          &papers_back,
          &open_anim,
          &mouth_anim,
          &dip_anim,
        )
      })
      .absolute()
      .inset_0()
      .pointer_events(PointerEvents::None),
    )
    // Layer 2: Upright front paper real title + miniature content preview (Paper 0 is always 0°).
    .child(when(
      {
        let has_front = front_child.is_some();
        move || has_front
      },
      {
        let fc = front_child;
        let ph = (0.64 * h).round();
        move || {
          let Some(child) = fc.clone() else {
            return view().into_element();
          };
          let title_s = if child.name.trim().is_empty() {
            t!("新页面").to_string()
          } else {
            child.name
          };
          let child_emoji = child.icon;
          let child_is_folder = child.is_folder;
          let child_preview = child.preview;
          let mut sheet = view()
            .absolute()
            .left(px(front_left))
            .top(px(front_top))
            .w(px(pw))
            .h(px(ph))
            .px(px(11.0))
            .pt(px(9.0))
            .pb(px(10.0))
            .gap(px(4.5))
            .rounded(px(9.0))
            .translate_y(move || px(front_title_lift.get()))
            .transition_transform()
            .ease_spring(folder_fx_spring())
            .overflow_hidden()
            .pointer_events(PointerEvents::None)
            .child(
              view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .flex_shrink_0()
                .child(dynamic(move || {
                  let p = palette(dark_mode.get());
                  if let Some(em) = child_emoji.as_deref().filter(|s| !s.trim().is_empty()) {
                    text(em.to_string()).text_size(px(11.0)).into_element()
                  } else if child_is_folder {
                    mica_icons::folder(p.text_faint_hex).into_element()
                  } else {
                    view().into_element()
                  }
                }))
                .child(
                  text(title_s)
                    .flex_1()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || palette(dark_mode.get()).text_primary)
                    .truncate(),
                ),
            );
          if let Some(ref thumb) = child_preview
            && !thumb.is_empty()
          {
            sheet = sheet.child(render_doc_thumb_body(
              thumb,
              ThumbDensity::FolderPeek,
              dark_mode,
            ));
          }
          sheet.into_element()
        }
      },
    ))
    // Layer 3: Translucent S-curve front flap + lit top edge.
    .child(
      canvas(move || {
        folder_front_flap_painter(
          w,
          h,
          dark_mode.get(),
          is_drag_over.get(),
          &open_anim,
          &mouth_anim,
          &dip_anim,
        )
      })
      .absolute()
      .inset_0()
      .pointer_events(PointerEvents::None),
    )
    // Layer 4: Folder title & item count pinned on the lower front flap.
    .child(
      view()
        .test_id(&format!("overview-folder-label-{idx}"))
        .absolute()
        .left(px(14.0))
        .right(px(14.0))
        .bottom(px(13.0))
        .translate_y(move || px(label_lift.get()))
        .transition_transform()
        .ease_spring(folder_fx_spring())
        .gap(px(2.0))
        .pointer_events(PointerEvents::None)
        .child(
          view()
            .w_full()
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .child(when(
              {
                let has_emoji = folder_icon.as_deref().is_some_and(|s| !s.trim().is_empty());
                move || has_emoji
              },
              {
                let icon_s = folder_icon.unwrap_or_default();
                move || text(icon_s.clone()).text_size(px(13.0))
              },
            ))
            .child(
              text(name_label)
                .flex_1()
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || palette(dark_mode.get()).text_primary)
                .truncate(),
            ),
        )
        .child(
          text(count_label)
            .text_size(px(11.5))
            .text_color(move || palette(dark_mode.get()).text_faint)
            .truncate(),
        ),
    )
}

#[allow(clippy::too_many_arguments)]
fn render_doc_card(
  idx: usize,
  item: OverviewItem,
  w: f32,
  h: f32,
  dark_mode: Signal<bool>,
  hovered: Signal<bool>,
  drag_state: Signal<CardDragState>,
  just_dragged: Signal<bool>,
  on_open: Rc<dyn Fn()>,
  on_open_item_menu: Rc<dyn Fn(OverviewItem, f32, f32)>,
  on_touch_long_press: Rc<dyn Fn(Uuid, f32, f32)>,
  last_pointer_is_touch: Signal<bool>,
) -> impl IntoElement {
  let vid = item.view_id;
  let item_for_ctx = item.clone();
  let menu_cb_ctx = on_open_item_menu;
  let name_label = if item.name.trim().is_empty() {
    t!("新页面").to_string()
  } else {
    item.name.clone()
  };
  let updated_label = item.updated_label.clone();
  let icon_opt = item.icon.clone();
  let doc_preview = item.preview.clone();
  let seed = seed_from_uuid(vid);

  view()
    .test_id(&format!("overview-card-{idx}"))
    .role(AccessibilityRole::Button)
    .label(name_label.clone())
    .w(px(w))
    .h(px(h))
    .pt(px((FOLDER_TAB_RATIO * h * 0.45).round()))
    .cursor_pointer()
    .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
    .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
    .on_long_press(move |e: &PressEvent| {
      on_touch_long_press(vid, e.page_position.x.0, e.page_position.y.0);
    })
    .on_press_down(move |e: &PressEvent| {
      just_dragged.set(false);
      if !last_pointer_is_touch.get_untracked() {
        drag_state.set(CardDragState {
          pending: Some(PendingCardDrag {
            view_id: vid,
            start_page_x: e.page_position.x.0,
            start_page_y: e.page_position.y.0,
          }),
          active: None,
        });
      }
    })
    .on_press(move |_: &PressEvent| {
      if just_dragged.get_untracked() {
        just_dragged.set(false);
        return;
      }
      on_open();
    })
    .on_context_menu(move |e: &ContextMenuEvent| {
      menu_cb_ctx(
        item_for_ctx.clone(),
        e.page_position.x.0,
        e.page_position.y.0,
      );
    })
    .child(
      view()
        .relative()
        .w_full()
        .flex_1()
        .px(px(15.0))
        .py(px(14.0))
        .justify_between()
        .rounded(px(14.0))
        .border_curve(BorderCurve::Continuous)
        .border_1()
        .border_color(move || {
          let p = palette(dark_mode.get());
          if hovered.get() && drag_state.get().active.is_none() {
            p.border_strong
          } else {
            p.border_subtle
          }
        })
        .bg(move || palette(dark_mode.get()).surface_overlay)
        .shadow_sm()
        .translate_y(move || {
          if hovered.get() && drag_state.get().active.is_none() {
            px(-3.0)
          } else {
            px(0.0)
          }
        })
        .transition_transform()
        .ease_spring(folder_fx_spring())
        .overflow_hidden()
        .child(
          view()
            .w_full()
            .flex_1()
            .min_h(px(0.0))
            .gap(px(8.0))
            .overflow_hidden()
            .child(
              view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .child(dynamic(move || {
                  let p = palette(dark_mode.get());
                  if let Some(em) = icon_opt.as_deref().filter(|s| !s.trim().is_empty()) {
                    text(em.to_string()).text_size(px(15.0)).into_element()
                  } else {
                    mica_icons::file_doc(p.text_faint_hex).into_element()
                  }
                }))
                .child(
                  text(name_label)
                    .flex_1()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || palette(dark_mode.get()).text_primary)
                    .truncate(),
                ),
            )
            // Live miniature document preview when cached; deterministic skeleton fallback otherwise.
            .child(match doc_preview {
              Some(ref thumb) if !thumb.is_empty() => {
                render_doc_thumb_body(thumb, ThumbDensity::Card, dark_mode).into_element()
              }
              _ => doc_card_skeleton_lines(seed, w - 30.0, dark_mode).into_element(),
            }),
        )
        .child(
          text(updated_label)
            .pt(px(6.0))
            .flex_shrink_0()
            .text_size(px(11.0))
            .text_color(move || palette(dark_mode.get()).text_faint)
            .truncate(),
        ),
    )
}

#[allow(clippy::too_many_arguments)]
fn card_more_button(
  idx: usize,
  hovered: Signal<bool>,
  always_visible: Memo<bool>,
  drag_state: Signal<CardDragState>,
  dark_mode: Signal<bool>,
  top_px: f32,
  right_px: f32,
  item: OverviewItem,
  on_open_item_menu: Rc<dyn Fn(OverviewItem, f32, f32)>,
) -> impl IntoElement {
  let btn_hovered = signal(false);
  view()
    .test_id(&format!("overview-card-menu-{idx}"))
    .role(AccessibilityRole::Button)
    .label(ui("更多操作"))
    .absolute()
    .top(px(top_px))
    .right(px(right_px))
    .w(px(26.0))
    .h(px(24.0))
    .items_center()
    .justify_center()
    .rounded(px(6.0))
    .border_1()
    .border_color(move || palette(dark_mode.get()).border_subtle)
    .bg(move || {
      let p = palette(dark_mode.get());
      if btn_hovered.get() {
        p.surface_hover
      } else {
        p.surface_overlay
      }
    })
    .shadow_sm()
    .cursor_pointer()
    .opacity(move || {
      if drag_state.get().active.is_some() {
        0.0_f32
      } else if hovered.get() || btn_hovered.get() {
        1.0_f32
      } else if always_visible.get() {
        0.92_f32
      } else {
        0.0_f32
      }
    })
    .on_mouse_enter(move |_: &MouseEvent| {
      btn_hovered.set(true);
      hovered.set(true);
    })
    .on_mouse_leave(move |_: &MouseEvent| {
      btn_hovered.set(false);
    })
    .on_press(move |e: &PressEvent| {
      on_open_item_menu(
        item.clone(),
        e.page_position.x.0 - 170.0,
        e.page_position.y.0 + 14.0,
      );
    })
    .child(dynamic(move || {
      mica_icons::more_dots(palette(dark_mode.get()).text_muted_hex)
    }))
}

fn doc_card_skeleton_lines(seed: u64, inner_w: f32, dark_mode: Signal<bool>) -> impl IntoElement {
  let mut rng = seed;
  let bar_w = inner_w.max(60.0);
  let widths: Vec<f32> = (0..5)
    .map(|i| {
      let f = if i == 4 {
        0.42 + 0.25 * next_unit(&mut rng)
      } else if next_unit(&mut rng) < 0.25 {
        0.58 + 0.22 * next_unit(&mut rng)
      } else {
        0.78 + 0.20 * next_unit(&mut rng)
      };
      (bar_w * f).round()
    })
    .collect();

  let mut col = view().w_full().gap(px(7.0)).pt(px(2.0));
  for lw in widths {
    col = col.child(view().w(px(lw)).h(px(4.5)).rounded_full().bg(move || {
      if dark_mode.get() {
        Rgba {
          r: 1.0,
          g: 1.0,
          b: 1.0,
          a: 0.08,
        }
      } else {
        Rgba {
          r: 0.0,
          g: 0.0,
          b: 0.0,
          a: 0.065,
        }
      }
    }));
  }
  col
}

/// Recessed rounded gray placeholder card gliding to the opened 2D slot.
fn overview_drag_slot_overlay(
  drag_layout: Signal<Option<GridDragLayout>>,
  metrics: Memo<GridMetrics>,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  when(
    move || drag_layout.get().is_some(),
    move || {
      view()
        .test_id("overview-drag-slot")
        .absolute()
        .top(px(0.0))
        .left(px(0.0))
        .w(move || px(metrics.get().card_w))
        .h(move || {
          let h = metrics.get().card_h;
          px(h - (FOLDER_TAB_RATIO * h * 0.45).round())
        })
        .translate_x(move || {
          let m = metrics.get();
          let slot = drag_layout.get().map(|l| l.open_slot).unwrap_or(0);
          px(m.slot_origin(slot).0)
        })
        .translate_y(move || {
          let m = metrics.get();
          let slot = drag_layout.get().map(|l| l.open_slot).unwrap_or(0);
          px(m.slot_origin(slot).1 + (FOLDER_TAB_RATIO * m.card_h * 0.45).round())
        })
        .transition_transform()
        .ease_spring(grid_spring())
        .rounded(px(14.0))
        .border_curve(BorderCurve::Continuous)
        .border_1()
        .border_color(move || {
          if dark_mode.get() {
            Rgba {
              r: 1.0,
              g: 1.0,
              b: 1.0,
              a: 0.07,
            }
          } else {
            Rgba {
              r: 0.0,
              g: 0.0,
              b: 0.0,
              a: 0.05,
            }
          }
        })
        .bg(move || {
          if dark_mode.get() {
            Rgba {
              r: 1.0,
              g: 1.0,
              b: 1.0,
              a: 0.055,
            }
          } else {
            Rgba {
              r: 0.0,
              g: 0.0,
              b: 0.0,
              a: 0.045,
            }
          }
        })
        .z_index(1)
        .pointer_events(PointerEvents::None)
    },
  )
}

/// Floating drag ghost: miniature white document sheet (for pages) or elevated folder pill.
fn overview_drag_ghost_overlay(
  drag_state: Signal<CardDragState>,
  drag_pointer: Signal<(f32, f32)>,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  when(
    move || drag_state.get().active.is_some(),
    move || {
      view()
        .absolute()
        .inset_0()
        .z_index(60)
        .pointer_events(PointerEvents::None)
        .child(
          view()
            .absolute()
            .left(move || px((drag_pointer.get().0 - 28.0).max(0.0)))
            .top(move || px((drag_pointer.get().1 - 34.0).max(0.0)))
            .pointer_events(PointerEvents::None)
            .child(dynamic(move || {
              let Some(active) = drag_state.get().active else {
                return view().into_element();
              };
              let dark = dark_mode.get();
              let p = palette(dark);
              if active.is_folder {
                folder_drag_pill(&active, p).into_element()
              } else {
                mini_paper_drag_ghost(p, dark).into_element()
              }
            })),
        )
    },
  )
}

/// Cute `66×80` miniature white paper icon with gray lines (matching Quiet.md Screenshot 2).
fn mini_paper_drag_ghost(p: MicaPalette, dark: bool) -> impl IntoElement {
  let heading = if dark {
    Rgba {
      r: 1.0,
      g: 1.0,
      b: 1.0,
      a: 0.55,
    }
  } else {
    Rgba {
      r: 0.0,
      g: 0.0,
      b: 0.0,
      a: 0.48,
    }
  };
  let line = if dark {
    Rgba {
      r: 1.0,
      g: 1.0,
      b: 1.0,
      a: 0.16,
    }
  } else {
    Rgba {
      r: 0.0,
      g: 0.0,
      b: 0.0,
      a: 0.12,
    }
  };
  let widths: &[f32] = &[40.0, 44.0, 36.0, 44.0, 32.0, 42.0];

  let mut col = view()
    .test_id("overview-drag-ghost-doc")
    .w(px(66.0))
    .h(px(80.0))
    .px(px(10.0))
    .py(px(11.0))
    .gap(px(5.5))
    .rounded(px(10.0))
    .border_curve(BorderCurve::Continuous)
    .border_1()
    .border_color(p.border_normal)
    .bg(p.surface_overlay)
    .shadow_xl()
    .child(view().w(px(26.0)).h(px(3.5)).rounded_full().bg(heading));

  for &lw in widths {
    col = col.child(view().w(px(lw)).h(px(2.5)).rounded_full().bg(line));
  }
  col
}

/// Compact elevated folder pill carried while dragging a folder card.
fn folder_drag_pill(active: &ActiveCardDrag, p: MicaPalette) -> impl IntoElement {
  let title = if active.name.trim().is_empty() {
    t!("未命名文件夹").to_string()
  } else {
    active.name.clone()
  };
  view()
    .test_id("overview-drag-ghost-folder")
    .min_w(px(148.0))
    .max_w(px(230.0))
    .px_3()
    .py_2()
    .flex_row()
    .items_center()
    .gap_2()
    .rounded(px(10.0))
    .border_curve(BorderCurve::Continuous)
    .border_1()
    .border_color(p.border_normal)
    .bg(p.surface_overlay)
    .shadow_xl()
    .child(
      if let Some(em) = active.icon.as_deref().filter(|s| !s.trim().is_empty()) {
        text(em.to_string()).text_size(px(14.0)).into_element()
      } else {
        mica_icons::folder(p.text_muted_hex).into_element()
      },
    )
    .child(
      text(title)
        .flex_1()
        .text_size(px(13.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.text_primary)
        .truncate(),
    )
    .child(
      text(format!("{}", active.child_count))
        .text_size(px(11.5))
        .text_color(p.text_faint),
    )
}

/// Helper used by `lib.rs` to guard against dropping a folder into its own subtree.
pub fn can_move_into_folder(
  dragged_id: Uuid,
  target_folder_id: Uuid,
  all_rows: &[mica_client::TreeRow],
) -> bool {
  if dragged_id == target_folder_id {
    return false;
  }
  let mut visited = HashSet::new();
  let mut cursor = Some(target_folder_id);
  while let Some(cur) = cursor {
    if !visited.insert(cur) {
      return false;
    }
    if cur == dragged_id {
      return false;
    }
    cursor = all_rows
      .iter()
      .find(|r| r.view_id == cur)
      .and_then(|r| r.parent_view_id);
  }
  all_rows
    .iter()
    .any(|r| r.view_id == target_folder_id && r.is_folder)
}

#[cfg(test)]
mod tests {
  use super::*;

  fn make_item(id: u128, is_folder: bool) -> OverviewItem {
    OverviewItem {
      view_id: Uuid::from_u128(id),
      object_id: Uuid::from_u128(id + 1000),
      name: format!("item-{id}"),
      icon: None,
      is_folder,
      child_count: if is_folder { 3 } else { 0 },
      updated_label: "刚刚".to_string(),
      created_label: "今天 10:00".to_string(),
      modified_col_label: "今天 10:00".to_string(),
      visited_label: "—".to_string(),
      preview_children: Vec::new(),
      preview: None,
    }
  }

  #[test]
  fn grid_metrics_scales_columns_and_computes_slot_origins() {
    let m1 = GridMetrics::compute(380.0);
    assert_eq!(m1.columns, 1);
    let m2 = GridMetrics::compute(560.0);
    assert_eq!(m2.columns, 2);
    let m3 = GridMetrics::compute(820.0);
    assert_eq!(m3.columns, 3);
    let m4 = GridMetrics::compute(1180.0);
    assert_eq!(m4.columns, 4);

    assert_eq!(m3.slot_origin(0), (0.0, 0.0));
    assert_eq!(m3.slot_origin(1), (m3.card_w + m3.gap, 0.0));
    assert_eq!(m3.slot_origin(3), (0.0, m3.card_h + m3.gap));
    assert!(m3.total_height(4) > m3.card_h * 2.0);
  }

  #[test]
  fn hit_test_grid_detects_open_slot_hysteresis_folder_pocket_and_reorder_halves() {
    let items = vec![
      make_item(1, false), // dragged doc (orig 0)
      make_item(2, true),  // folder (kept 0)
      make_item(3, false), // doc (kept 1)
    ];
    let m = GridMetrics::compute(820.0);
    let dragged = Uuid::from_u128(1);
    let pitch_x = m.card_w + m.gap;

    // Visual layout with open_slot=0: [SLOT@0], [Folder2@1], [Doc3@2]
    assert_eq!(
      hit_test_grid(m.card_w * 0.5, m.card_h * 0.5, &items, dragged, 0, m),
      OverviewDragHit::InOpenSlot(0)
    );
    // Middle pocket of Folder2 at visual col 1 -> IntoFolder(2)
    assert_eq!(
      hit_test_grid(
        pitch_x + m.card_w * 0.5,
        m.card_h * 0.5,
        &items,
        dragged,
        0,
        m
      ),
      OverviewDragHit::IntoFolder(Uuid::from_u128(2))
    );
    // Far left edge of Folder2 -> ReorderSlot(0)
    assert_eq!(
      hit_test_grid(pitch_x + 6.0, m.card_h * 0.5, &items, dragged, 0, m),
      OverviewDragHit::ReorderSlot(0)
    );
    // Right half of Doc3 at visual col 2 -> ReorderSlot(2) (after Doc3)
    assert_eq!(
      hit_test_grid(
        2.0 * pitch_x + m.card_w * 0.75,
        m.card_h * 0.5,
        &items,
        dragged,
        0,
        m
      ),
      OverviewDragHit::ReorderSlot(2)
    );
  }

  #[test]
  fn compute_grid_drag_layout_shifts_cards_across_rows_in_2d() {
    let items = vec![
      make_item(1, false), // 0 (row 0, col 0) - dragged
      make_item(2, false), // 1 (row 0, col 1)
      make_item(3, false), // 2 (row 0, col 2)
      make_item(4, false), // 3 (row 1, col 0)
    ];
    let m = GridMetrics::compute(820.0);
    assert_eq!(m.columns, 3);
    let lay = compute_grid_drag_layout(
      &items,
      Uuid::from_u128(1),
      Some(OverviewDragTarget::ReorderSlot(3)),
      0,
      m,
    )
    .expect("layout computed");

    assert_eq!(lay.open_slot, 3);
    assert_eq!(lay.hover_folder, None);
    // Card 1 (orig 1 -> visual 0) shifts left by -(card_w + gap)
    assert_eq!(lay.shifts[1], (-(m.card_w + m.gap), 0.0));
    // Card 3 (orig 3 -> visual 2, row 1 col 0 -> row 0 col 2) shifts right & up in 2D!
    assert_eq!(
      lay.shifts[3],
      (2.0 * (m.card_w + m.gap), -(m.card_h + m.gap))
    );
  }

  #[test]
  fn hover_folder_parks_open_slot_so_cards_do_not_jump_under_cursor() {
    let items = vec![make_item(1, false), make_item(2, true), make_item(3, false)];
    let m = GridMetrics::compute(820.0);
    let lay = compute_grid_drag_layout(
      &items,
      Uuid::from_u128(1),
      Some(OverviewDragTarget::IntoFolder(Uuid::from_u128(2))),
      0,
      m,
    )
    .expect("layout");
    assert_eq!(lay.open_slot, 0);
    assert_eq!(lay.hover_folder, Some(Uuid::from_u128(2)));
    assert_eq!(lay.shifts[1], (0.0, 0.0));
    assert_eq!(lay.shifts[2], (0.0, 0.0));
  }

  #[test]
  fn plan_reorder_ids_moves_item_and_skips_noop() {
    let items = vec![
      make_item(1, false),
      make_item(2, false),
      make_item(3, false),
    ];
    assert_eq!(plan_reorder_ids(&items, Uuid::from_u128(1), 0), None);
    assert_eq!(
      plan_reorder_ids(&items, Uuid::from_u128(1), 2),
      Some(vec![
        Uuid::from_u128(2),
        Uuid::from_u128(3),
        Uuid::from_u128(1)
      ])
    );
  }

  #[test]
  fn can_move_into_folder_enforces_folder_only_and_anti_cycle() {
    let f1 = Uuid::from_u128(1);
    let f2 = Uuid::from_u128(2);
    let p1 = Uuid::from_u128(3);
    let f3 = Uuid::from_u128(4);
    let mk = |id, parent, is_folder| mica_client::TreeRow {
      view_id: id,
      object_id: id,
      parent_view_id: parent,
      name: String::new(),
      icon: None,
      is_folder,
      depth: usize::from(parent.is_some()),
      has_children: false,
      expanded: true,
    };
    let rows = vec![
      mk(f1, None, true),
      mk(f2, Some(f1), true),
      mk(p1, None, false),
      mk(f3, None, true),
    ];
    assert!(
      !can_move_into_folder(f1, f1, &rows),
      "cannot drop into self"
    );
    assert!(
      !can_move_into_folder(f1, f2, &rows),
      "cannot drop folder into its own descendant"
    );
    assert!(
      !can_move_into_folder(f1, p1, &rows),
      "cannot drop into a page"
    );
    assert!(
      can_move_into_folder(p1, f1, &rows),
      "page can drop into folder"
    );
    assert!(
      can_move_into_folder(f1, f3, &rows),
      "folder can drop into sibling folder"
    );
  }

  #[test]
  fn single_column_hit_test_splits_vertically_for_mobile_drag() {
    let items = vec![make_item(1, false), make_item(2, false)];
    let m = GridMetrics::compute(340.0);
    assert_eq!(m.columns, 1);

    // Dragging card 2 straight up over the top half of card 1 (even at center X) -> slot 0.
    let top_hit = hit_test_grid(
      m.card_w * 0.5,
      m.card_h * 0.25,
      &items,
      items[1].view_id,
      1,
      m,
    );
    assert_eq!(top_hit, OverviewDragHit::ReorderSlot(0));

    // Bottom half of card 1 -> slot 1.
    let bottom_hit = hit_test_grid(
      m.card_w * 0.5,
      m.card_h * 0.75,
      &items,
      items[1].view_id,
      1,
      m,
    );
    assert_eq!(bottom_hit, OverviewDragHit::ReorderSlot(1));
  }
}
