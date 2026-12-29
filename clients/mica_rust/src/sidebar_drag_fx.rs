//! Smooth sidebar tree drag-and-drop motion & visual feedback (Phase 1).
//!
//! Pure geometry/state helpers + NSH 0.9.0 spring-driven overlays:
//! - Permutation-based row shifting inside `list()` (`translate_y` + native UI-thread
//!   `ease_spring`) so siblings glide apart to open a full-height rounded slot without
//!   breaking virtualization or overflowing list bounds.
//! - Visual-coordinate hit testing with open-slot hysteresis to eliminate oscillation
//!   when rows translate under the pointer.
//! - Soft rounded receiving-folder container (`sidebar-drag-receiving-zone`) wrapping
//!   the target folder and its visible descendants.
//! - 450ms hover-dwell progress wash (`sidebar-drag-dwell-wash`) that smoothly sweeps
//!   across a collapsed folder before auto-expanding it.
//! - Elevated floating drag card (`tree-drag-ghost` / `tree-drag-ghost-deck`) with
//!   continuous-curve corners, soft multi-layer shadow, and multi-select stack deck.

use crate::i18n::{text, tf};
use std::collections::HashSet;

use mica_client::TreeRow;
use nsh_core::{PointerEvents, color::Rgba, geometry::px, prelude::*};
use uuid::Uuid;

use crate::{
  mica_icons,
  mica_theme::palette,
  tree_dnd::{DropMode, TREE_ROW_HEIGHT, TREE_ROW_PITCH, drop_indicator_inset},
};

/// Hover dwell duration (ms) before a collapsed folder auto-expands during drag.
pub const DWELL_EXPAND_MS: u64 = 450;

/// Polling step (ms) for smooth dwell-progress bar updates.
pub const DWELL_TICK_MS: u64 = 16;

/// Snappy damped spring for sibling row parting and slot gliding (`k=420, ζ=0.84`).
pub fn slot_spring() -> Spring {
  Spring::from_stiffness(420.0).damping_ratio(0.84)
}

/// Smooth damped spring for the receiving folder subtree container (`k=380, ζ=0.86`).
pub fn zone_spring() -> Spring {
  Spring::from_stiffness(380.0).damping_ratio(0.86)
}

/// Pure summary of the current sidebar drag drop target used by [`compute_drag_fx_layout`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragFxTarget {
  Row {
    target_idx: usize,
    mode: DropMode,
    level: usize,
    allowed: bool,
  },
  Root,
}

/// Receiving folder subtree span in visual row coordinates `[start, end)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReceivingZone {
  pub folder_view_id: Uuid,
  pub start_visual_idx: usize,
  pub end_visual_idx: usize,
  pub depth: usize,
}

/// Complete visual layout snapshot for one drag state frame.
#[derive(Clone, Debug, PartialEq)]
pub struct DragFxLayout {
  /// Indices in `visible` that are lifted (dragged rows + visible descendants of dragged folders).
  pub dragged_indices: HashSet<usize>,
  /// Indices in `visible` that remain in the list during drag, in tree order.
  pub kept: Vec<usize>,
  /// Open visual gap index in `0..=kept.len()`.
  pub open_slot: usize,
  /// Whether to render the recessed rounded gray slot pill at `open_slot`.
  pub show_slot_pill: bool,
  /// Nesting depth of the rounded gray slot pill (drives its left indent).
  pub slot_level: usize,
  /// Vertical `translate_y` (px) for each row in `visible`.
  pub row_shifts: Vec<f32>,
  /// Receiving folder subtree highlight, if any.
  pub receiving_zone: Option<ReceivingZone>,
}

/// Result of hit-testing a visual content-Y coordinate against the shifted tree.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VisualTreeHit {
  /// Pointer rests inside the currently opened slot gap (hold steady to prevent jitter).
  InOpenSlot(usize),
  /// Pointer is over `visible[orig_idx]` at row-local offset `local_y` (`0..TREE_ROW_PITCH`).
  Row { orig_idx: usize, local_y: f32 },
  /// Pointer is below the last visual row (workspace root drop zone).
  Root,
}

/// Collects indices of all dragged rows plus any visible descendants of dragged folders.
pub fn collect_dragged_indices(visible: &[TreeRow], dragged_ids: &[Uuid]) -> HashSet<usize> {
  let roots: HashSet<Uuid> = dragged_ids.iter().copied().collect();
  let mut out = HashSet::with_capacity(dragged_ids.len());
  let mut i = 0;
  while i < visible.len() {
    if roots.contains(&visible[i].view_id) {
      let root_depth = visible[i].depth;
      out.insert(i);
      i += 1;
      while i < visible.len() && visible[i].depth > root_depth {
        out.insert(i);
        i += 1;
      }
    } else {
      i += 1;
    }
  }
  out
}

/// Computes the initial open slot index (in `kept` coordinates) when drag begins.
pub fn initial_open_slot(visible: &[TreeRow], dragged_ids: &[Uuid]) -> usize {
  let dragged_set = collect_dragged_indices(visible, dragged_ids);
  let first_dragged = visible
    .iter()
    .enumerate()
    .find(|(i, _)| dragged_set.contains(i))
    .map(|(i, _)| i)
    .unwrap_or(0);
  (0..first_dragged)
    .filter(|i| !dragged_set.contains(i))
    .count()
}

/// Computes visual row shifts, open slot geometry, and receiving folder highlight.
pub fn compute_drag_fx_layout(
  visible: &[TreeRow],
  dragged_ids: &[Uuid],
  target: Option<DragFxTarget>,
  fallback_slot: usize,
) -> DragFxLayout {
  let dragged_indices = collect_dragged_indices(visible, dragged_ids);
  let kept: Vec<usize> = (0..visible.len())
    .filter(|i| !dragged_indices.contains(i))
    .collect();
  let kept_len = kept.len();
  let clamped_fallback = fallback_slot.min(kept_len);

  let (open_slot, show_slot_pill, slot_level) = match target {
    Some(DragFxTarget::Root) => (kept_len, true, 0),
    Some(DragFxTarget::Row {
      target_idx,
      mode: DropMode::Before,
      level,
      allowed: true,
    }) => {
      let slot = kept
        .iter()
        .position(|&orig| orig >= target_idx)
        .unwrap_or(kept_len);
      (slot, true, level)
    }
    Some(DragFxTarget::Row {
      target_idx,
      mode: DropMode::After,
      level,
      allowed: true,
    }) => {
      // Match `commit_tree_drop`: an `After` drop resolves to the ancestor at `level`
      // and lands after that ancestor's entire visible subtree.
      let resolved_idx = if target_idx < visible.len() {
        let resolved_id =
          crate::tree_dnd::TreeDropPlanner::resolve_after_target(target_idx, level, visible);
        visible
          .iter()
          .position(|r| r.view_id == resolved_id)
          .unwrap_or(target_idx)
      } else {
        target_idx
      };
      let mut subtree_end = (resolved_idx + 1).min(visible.len());
      if let Some(resolved_row) = visible.get(resolved_idx) {
        while subtree_end < visible.len() && visible[subtree_end].depth > resolved_row.depth {
          subtree_end += 1;
        }
      }
      let slot = kept
        .iter()
        .position(|&orig| orig >= subtree_end)
        .unwrap_or(kept_len);
      (slot, true, level)
    }
    Some(DragFxTarget::Row {
      mode: DropMode::Into,
      ..
    })
    | Some(DragFxTarget::Row { allowed: false, .. }) => (clamped_fallback, false, 0),
    None => {
      let initial_depth = visible
        .iter()
        .find(|r| dragged_ids.first() == Some(&r.view_id))
        .map(|r| r.depth)
        .unwrap_or(0);
      (clamped_fallback, true, initial_depth)
    }
  };

  let mut row_shifts = vec![0.0_f32; visible.len()];
  let mut visual_pos_of: Vec<Option<usize>> = vec![None; visible.len()];
  for (j, &orig_idx) in kept.iter().enumerate() {
    let visual_idx = if j < open_slot { j } else { j + 1 };
    visual_pos_of[orig_idx] = Some(visual_idx);
    row_shifts[orig_idx] = ((visual_idx as isize - orig_idx as isize) as f32) * TREE_ROW_PITCH;
  }

  let receiving_zone = resolve_receiving_zone(
    visible,
    &dragged_indices,
    &visual_pos_of,
    target,
    open_slot,
    show_slot_pill,
  );

  DragFxLayout {
    dragged_indices,
    kept,
    open_slot,
    show_slot_pill,
    slot_level,
    row_shifts,
    receiving_zone,
  }
}

fn resolve_receiving_zone(
  visible: &[TreeRow],
  dragged_indices: &HashSet<usize>,
  visual_pos_of: &[Option<usize>],
  target: Option<DragFxTarget>,
  open_slot: usize,
  show_slot_pill: bool,
) -> Option<ReceivingZone> {
  let folder_idx = match target? {
    DragFxTarget::Row {
      target_idx,
      mode: DropMode::Into,
      allowed: true,
      ..
    } => Some(target_idx),
    DragFxTarget::Row {
      target_idx,
      mode: DropMode::Before,
      allowed: true,
      ..
    } => visible
      .get(target_idx)
      .and_then(|r| r.parent_view_id)
      .and_then(|pid| visible.iter().position(|r| r.view_id == pid)),
    DragFxTarget::Row {
      target_idx,
      mode: DropMode::After,
      level,
      allowed: true,
    } => {
      if level == 0 {
        None
      } else {
        let resolved_id =
          crate::tree_dnd::TreeDropPlanner::resolve_after_target(target_idx, level, visible);
        visible
          .iter()
          .find(|r| r.view_id == resolved_id)
          .and_then(|r| r.parent_view_id)
          .and_then(|pid| visible.iter().position(|r| r.view_id == pid))
      }
    }
    _ => None,
  }?;

  let folder_row = visible.get(folder_idx)?;
  if !folder_row.is_folder || dragged_indices.contains(&folder_idx) {
    return None;
  }
  let start_vis = visual_pos_of.get(folder_idx).copied().flatten()?;
  let mut end_vis = start_vis + 1;
  let mut cursor = folder_idx + 1;
  while cursor < visible.len() && visible[cursor].depth > folder_row.depth {
    if let Some(v) = visual_pos_of.get(cursor).copied().flatten() {
      end_vis = end_vis.max(v + 1);
    }
    cursor += 1;
  }
  // If the open slot sits directly inside this folder's visual span, include it.
  if show_slot_pill && open_slot > start_vis && open_slot <= end_vis {
    end_vis = end_vis.max(open_slot + 1);
  }
  Some(ReceivingZone {
    folder_view_id: folder_row.view_id,
    start_visual_idx: start_vis,
    end_visual_idx: end_vis,
    depth: folder_row.depth,
  })
}

/// Maps a scroll-adjusted vertical coordinate (`scroll_y + local_y`) to the exact
/// visually displayed tree row (or open slot) after permutation shifting.
pub fn hit_test_visual_tree(
  content_y: f32,
  kept: &[usize],
  open_slot: usize,
  row_pitch: f32,
) -> VisualTreeHit {
  if row_pitch <= 0.0 || kept.is_empty() {
    return VisualTreeHit::Root;
  }
  let clamped_y = content_y.max(0.0);
  let visual_slot = (clamped_y / row_pitch).floor() as usize;
  let local_y = (clamped_y - (visual_slot as f32) * row_pitch).clamp(0.0, row_pitch);
  let clamped_open = open_slot.min(kept.len());

  if visual_slot == clamped_open {
    return VisualTreeHit::InOpenSlot(clamped_open);
  }
  if visual_slot < clamped_open {
    return VisualTreeHit::Row {
      orig_idx: kept[visual_slot],
      local_y,
    };
  }
  let kept_idx = visual_slot - 1;
  if kept_idx < kept.len() {
    VisualTreeHit::Row {
      orig_idx: kept[kept_idx],
      local_y,
    }
  } else {
    VisualTreeHit::Root
  }
}

/// Quadratic ease-out progress (`0.0..=1.0`) for the 450ms folder hover-expand sweep.
pub fn dwell_progress_eased(elapsed_ms: u64) -> f32 {
  let t = (elapsed_ms as f32 / DWELL_EXPAND_MS as f32).clamp(0.0, 1.0);
  1.0 - (1.0 - t) * (1.0 - t)
}

/// Spring-gliding soft tinted container wrapping the receiving folder and its visible children.
pub fn receiving_zone_overlay(
  drag_fx: Signal<Option<DragFxLayout>>,
  scroll_y: Signal<f32>,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  when(
    move || drag_fx.get().and_then(|fx| fx.receiving_zone).is_some(),
    move || {
      let top_px = move || {
        let Some(z) = drag_fx.get().and_then(|fx| fx.receiving_zone) else {
          return px(0.0);
        };
        px((z.start_visual_idx as f32) * TREE_ROW_PITCH - scroll_y.get() - 2.0)
      };
      let height_px = move || {
        let Some(z) = drag_fx.get().and_then(|fx| fx.receiving_zone) else {
          return px(0.0);
        };
        let rows = z.end_visual_idx.saturating_sub(z.start_visual_idx).max(1);
        px((rows as f32) * TREE_ROW_PITCH + 4.0)
      };
      let left_px = move || {
        let Some(z) = drag_fx.get().and_then(|fx| fx.receiving_zone) else {
          return px(0.0);
        };
        px((z.depth as f32) * 16.0)
      };

      view()
        .test_id("sidebar-drag-receiving-zone")
        .absolute()
        .top(px(0.0))
        .left(left_px)
        .right(px(0.0))
        .h(height_px)
        .translate_y(top_px)
        .transition_transform()
        .ease_spring(zone_spring())
        .rounded(px(8.0))
        .border_curve(BorderCurve::Continuous)
        .border_1()
        .border_color(move || {
          let p = palette(dark_mode.get());
          Rgba {
            a: 0.22,
            ..p.accent
          }
        })
        .bg(move || {
          let dark = dark_mode.get();
          let p = palette(dark);
          Rgba {
            a: if dark { 0.11 } else { 0.065 },
            ..p.accent
          }
        })
        .z_index(10)
        .pointer_events(PointerEvents::None)
    },
  )
}

/// Spring-gliding recessed rounded gray placeholder slot in the opened gap.
pub fn drag_slot_overlay(
  drag_fx: Signal<Option<DragFxLayout>>,
  scroll_y: Signal<f32>,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  when(
    move || drag_fx.get().is_some_and(|fx| fx.show_slot_pill),
    move || {
      view()
        .test_id("sidebar-drag-slot")
        .absolute()
        .top(px(0.0))
        .left(move || {
          let lvl = drag_fx.get().map(|fx| fx.slot_level).unwrap_or(0);
          px((drop_indicator_inset(lvl) - 18.0).max(2.0))
        })
        .right(px(4.0))
        .h(px(TREE_ROW_HEIGHT))
        .translate_y(move || {
          let idx = drag_fx.get().map(|fx| fx.open_slot).unwrap_or(0);
          px((idx as f32) * TREE_ROW_PITCH - scroll_y.get() + 1.0)
        })
        .transition_transform()
        .ease_spring(slot_spring())
        .rounded(px(6.0))
        .border_curve(BorderCurve::Continuous)
        .border_1()
        .border_color(move || {
          let dark = dark_mode.get();
          if dark {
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
              a: 0.06,
            }
          }
        })
        .bg(move || {
          let dark = dark_mode.get();
          if dark {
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
              a: 0.055,
            }
          }
        })
        .z_index(12)
        .pointer_events(PointerEvents::None)
    },
  )
}

/// Sweeping progress wash rendered inside a collapsed folder row during the 450ms dwell.
pub fn dwell_wash_bar(progress: f32, dark_mode: bool) -> impl IntoElement {
  let p = palette(dark_mode);
  let clamped = progress.clamp(0.0, 1.0);
  view()
    .test_id("sidebar-drag-dwell-wash")
    .absolute()
    .inset_0()
    .rounded(px(6.0))
    .border_curve(BorderCurve::Continuous)
    .overflow_hidden()
    .z_index(26)
    .pointer_events(PointerEvents::None)
    .child(view().h_full().w(relative(clamped)).bg(Rgba {
      a: if dark_mode { 0.22 } else { 0.14 },
      ..p.accent
    }))
}

/// Descriptor for the elevated floating drag pill (single item or multi-select stack deck).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DragGhostData {
  pub count: usize,
  pub lead_name: String,
  pub lead_icon: Option<String>,
  pub lead_is_folder: bool,
  pub blocked: bool,
}

/// Floating elevated white pill card (or 3-layer multi-select stacked deck + `{N} 项` badge).
pub fn drag_ghost_card(data: DragGhostData, dark_mode: bool) -> impl IntoElement {
  let p = palette(dark_mode);
  let border_col = if data.blocked {
    p.warning
  } else {
    p.border_normal
  };

  let lead_card = view()
    .min_w(px(144.0))
    .max_w(px(248.0))
    .px_3()
    .py_2()
    .flex_row()
    .items_center()
    .gap_2()
    .rounded(px(8.0))
    .border_curve(BorderCurve::Continuous)
    .border_1()
    .border_color(border_col)
    .bg(p.surface_overlay)
    .shadow_lg()
    .child(
      view()
        .w(px(18.0))
        .h(px(18.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(
          if let Some(emoji) = data.lead_icon.filter(|s| !s.trim().is_empty()) {
            view().child(text(emoji).text_size(px(15.0)))
          } else if data.lead_is_folder {
            view().child(mica_icons::folder(p.text_muted_hex))
          } else {
            view().child(mica_icons::file_doc(p.text_muted_hex))
          },
        ),
    )
    .child(
      text(data.lead_name)
        .flex_1()
        .text_size(px(13.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.text_primary)
        .truncate(),
    );

  if data.count <= 1 {
    return view().test_id("tree-drag-ghost").child(lead_card);
  }

  view().test_id("tree-drag-ghost-deck").gap_1().child(
    view()
      .relative()
      .child(
        view()
          .absolute()
          .top(px(0.0))
          .left(px(0.0))
          .w(px(186.0))
          .h(px(36.0))
          .rounded(px(8.0))
          .border_curve(BorderCurve::Continuous)
          .border_1()
          .border_color(p.border_normal)
          .bg(p.surface_overlay)
          .opacity(0.62),
      )
      .child(
        view()
          .absolute()
          .top(px(4.0))
          .left(px(4.0))
          .w(px(186.0))
          .h(px(36.0))
          .rounded(px(8.0))
          .border_curve(BorderCurve::Continuous)
          .border_1()
          .border_color(p.border_normal)
          .bg(p.surface_overlay)
          .opacity(0.82),
      )
      .child(view().pl(px(8.0)).pt(px(8.0)).child(lead_card))
      .child(
        view()
          .absolute()
          .top(px(2.0))
          .right(px(-10.0))
          .px(px(7.0))
          .py(px(2.0))
          .rounded_full()
          .bg(if data.blocked { p.warning } else { p.accent })
          .shadow_sm()
          .child(
            text(tf!("{} 项", "{} items", data.count))
              .text_size(px(11.0))
              .font_weight(FontWeight::SEMIBOLD)
              .text_color(p.on_primary),
          ),
      ),
  )
}

#[cfg(test)]
mod tests {
  use super::*;

  fn row(id: u128, parent: Option<u128>, depth: usize, is_folder: bool) -> TreeRow {
    TreeRow {
      view_id: Uuid::from_u128(id),
      object_id: Uuid::from_u128(id + 1000),
      parent_view_id: parent.map(Uuid::from_u128),
      name: format!("row-{id}"),
      icon: None,
      is_folder,
      depth,
      has_children: is_folder,
      expanded: is_folder,
    }
  }

  #[test]
  fn single_row_drag_shifts_siblings_without_overflow() {
    let visible = vec![
      row(1, None, 0, false),
      row(2, None, 0, false),
      row(3, None, 0, false),
      row(4, None, 0, false),
      row(5, None, 0, false),
    ];
    let dragged = vec![Uuid::from_u128(3)];
    let init = initial_open_slot(&visible, &dragged);
    assert_eq!(init, 2);

    // Dragged down to after row(4) (orig_idx 3): row(4) glides up by -TREE_ROW_PITCH.
    let down = compute_drag_fx_layout(
      &visible,
      &dragged,
      Some(DragFxTarget::Row {
        target_idx: 3,
        mode: DropMode::After,
        level: 0,
        allowed: true,
      }),
      init,
    );
    assert_eq!(down.open_slot, 3);
    assert!(down.show_slot_pill);
    assert_eq!(down.row_shifts, vec![0.0, 0.0, 0.0, -TREE_ROW_PITCH, 0.0]);

    // Dragged up to before row(2) (orig_idx 1): row(2) glides down by +TREE_ROW_PITCH.
    let up = compute_drag_fx_layout(
      &visible,
      &dragged,
      Some(DragFxTarget::Row {
        target_idx: 1,
        mode: DropMode::Before,
        level: 0,
        allowed: true,
      }),
      init,
    );
    assert_eq!(up.open_slot, 1);
    assert!(up.show_slot_pill);
    assert_eq!(up.row_shifts, vec![0.0, TREE_ROW_PITCH, 0.0, 0.0, 0.0]);
  }

  #[test]
  fn expanded_folder_drag_masks_descendants_and_keeps_indices_in_bounds() {
    let visible = vec![
      row(1, None, 0, true),     // folder A
      row(2, Some(1), 1, false), // child A1
      row(3, Some(1), 1, false), // child A2
      row(4, None, 0, false),    // page B
      row(5, None, 0, false),    // page C
    ];
    let dragged = vec![Uuid::from_u128(1)];
    let fx = compute_drag_fx_layout(
      &visible,
      &dragged,
      Some(DragFxTarget::Row {
        target_idx: 4,
        mode: DropMode::After,
        level: 0,
        allowed: true,
      }),
      0,
    );
    assert_eq!(fx.dragged_indices, HashSet::from([0, 1, 2]));
    assert_eq!(fx.kept, vec![3, 4]);
    assert_eq!(fx.open_slot, 2);
    // Page B moves from idx 3 -> visual 0; Page C moves from idx 4 -> visual 1.
    assert_eq!(fx.row_shifts[3], -3.0 * TREE_ROW_PITCH);
    assert_eq!(fx.row_shifts[4], -3.0 * TREE_ROW_PITCH);
  }

  #[test]
  fn receiving_zone_covers_folder_and_visible_subtree() {
    let visible = vec![
      row(1, None, 0, false),    // dragged page
      row(2, None, 0, true),     // target folder
      row(3, Some(2), 1, false), // child 1
      row(4, Some(2), 1, false), // child 2
      row(5, None, 0, false),    // sibling after folder
    ];
    let dragged = vec![Uuid::from_u128(1)];
    let fx = compute_drag_fx_layout(
      &visible,
      &dragged,
      Some(DragFxTarget::Row {
        target_idx: 1,
        mode: DropMode::Into,
        level: 1,
        allowed: true,
      }),
      0,
    );
    assert!(!fx.show_slot_pill);
    let zone = fx.receiving_zone.expect("receiving folder zone expected");
    assert_eq!(zone.folder_view_id, Uuid::from_u128(2));
    // With open_slot=0 parked at lifted row 0, kept=[1,2,3,4] sit at visual 1,2,3,4.
    assert_eq!(zone.start_visual_idx, 1);
    assert_eq!(zone.end_visual_idx, 4);
    assert_eq!(zone.depth, 0);
  }

  #[test]
  fn visual_hit_test_holds_open_slot_and_maps_shifted_rows_accurately() {
    // visible=[A(0), B(1), C(2 dragged), D(3), E(4)], kept=[0, 1, 3, 4], open_slot=3
    // Visual layout: A@0, B@1, D@2, [SLOT]@3, E@4
    let kept = vec![0, 1, 3, 4];
    let p = TREE_ROW_PITCH;
    assert_eq!(
      hit_test_visual_tree(3.0 * p + 12.0, &kept, 3, p),
      VisualTreeHit::InOpenSlot(3)
    );
    assert_eq!(
      hit_test_visual_tree(2.0 * p + 14.0, &kept, 3, p),
      VisualTreeHit::Row {
        orig_idx: 3,
        local_y: 14.0
      }
    );
    assert_eq!(
      hit_test_visual_tree(4.0 * p + 6.0, &kept, 3, p),
      VisualTreeHit::Row {
        orig_idx: 4,
        local_y: 6.0
      }
    );
    assert_eq!(
      hit_test_visual_tree(5.0 * p + 2.0, &kept, 3, p),
      VisualTreeHit::Root
    );
  }

  #[test]
  fn dwell_progress_is_monotonic_eased_and_clamped() {
    assert_eq!(dwell_progress_eased(0), 0.0);
    let mid = dwell_progress_eased(DWELL_EXPAND_MS / 2);
    assert!(
      mid > 0.5 && mid < 1.0,
      "ease-out midpoint should exceed 0.5: {mid}"
    );
    assert_eq!(dwell_progress_eased(DWELL_EXPAND_MS), 1.0);
    assert_eq!(dwell_progress_eased(DWELL_EXPAND_MS * 3), 1.0);
  }

  #[test]
  fn reorder_inside_folder_highlights_parent_receiving_zone_including_open_slot() {
    let visible = vec![
      row(1, None, 0, true),     // folder A
      row(2, Some(1), 1, false), // child A1
      row(3, Some(1), 1, false), // child A2
      row(4, None, 0, false),    // root page B (dragged)
    ];
    let dragged = vec![Uuid::from_u128(4)];
    let fx = compute_drag_fx_layout(
      &visible,
      &dragged,
      Some(DragFxTarget::Row {
        target_idx: 2,
        mode: DropMode::After,
        level: 1,
        allowed: true,
      }),
      3,
    );
    assert!(fx.show_slot_pill);
    assert_eq!(fx.open_slot, 3);
    assert_eq!(fx.slot_level, 1);
    let zone = fx.receiving_zone.expect("parent folder zone expected");
    assert_eq!(zone.folder_view_id, Uuid::from_u128(1));
    assert_eq!(zone.start_visual_idx, 0);
    // Covers folder(0), child1(1), child2(2), and the opened slot(3).
    assert_eq!(zone.end_visual_idx, 4);
  }

  #[test]
  fn blocked_page_into_hides_slot_and_receiving_zone() {
    let visible = vec![row(1, None, 0, false), row(2, None, 0, false)];
    let dragged = vec![Uuid::from_u128(1)];
    let fx = compute_drag_fx_layout(
      &visible,
      &dragged,
      Some(DragFxTarget::Row {
        target_idx: 1,
        mode: DropMode::Into,
        level: 1,
        allowed: false,
      }),
      0,
    );
    assert!(!fx.show_slot_pill);
    assert!(fx.receiving_zone.is_none());
  }

  #[test]
  fn after_expanded_folder_places_open_slot_after_its_entire_subtree() {
    let visible = vec![
      row(1, None, 0, true),     // expanded folder A (idx 0)
      row(2, Some(1), 1, false), // child A1 (idx 1)
      row(3, Some(1), 1, false), // child A2 (idx 2)
      row(4, None, 0, false),    // page B (idx 3)
      row(5, None, 0, false),    // page C (idx 4, dragged)
    ];
    let dragged = vec![Uuid::from_u128(5)];
    let fx = compute_drag_fx_layout(
      &visible,
      &dragged,
      Some(DragFxTarget::Row {
        target_idx: 0,
        mode: DropMode::After,
        level: 0,
        allowed: true,
      }),
      4,
    );
    // `commit_tree_drop` puts page C after folder A's subtree (after idx 2),
    // so `open_slot` must sit at slot 3 (between A2 and B), never at slot 1.
    assert_eq!(fx.open_slot, 3);
    assert!(fx.show_slot_pill);
  }

  #[test]
  fn multi_select_drag_shifts_kept_rows_and_hit_tests_each_target_accurately() {
    let visible = vec![
      row(1, None, 0, false), // P1 (selected)
      row(2, None, 0, false), // P2 (selected)
      row(3, None, 0, false), // P3
      row(4, None, 0, false), // P4
      row(5, None, 0, false), // P5
    ];
    let dragged = vec![Uuid::from_u128(1), Uuid::from_u128(2)];
    let init = initial_open_slot(&visible, &dragged);
    assert_eq!(init, 0);

    // Dropping After P4 (orig_idx 3): kept = [2, 3, 4], open_slot = 2 (between P4 and P5).
    let fx = compute_drag_fx_layout(
      &visible,
      &dragged,
      Some(DragFxTarget::Row {
        target_idx: 3,
        mode: DropMode::After,
        level: 0,
        allowed: true,
      }),
      init,
    );
    assert_eq!(fx.kept, vec![2, 3, 4]);
    assert_eq!(fx.open_slot, 2);
    // P3 (orig 2 -> vis 0): -2*32; P4 (orig 3 -> vis 1): -2*32; P5 (orig 4 -> vis 3): -1*32.
    assert_eq!(
      fx.row_shifts,
      vec![
        0.0,
        0.0,
        -2.0 * TREE_ROW_PITCH,
        -2.0 * TREE_ROW_PITCH,
        -TREE_ROW_PITCH,
      ]
    );
    assert_eq!(
      hit_test_visual_tree(
        2.0 * TREE_ROW_PITCH + 10.0,
        &fx.kept,
        fx.open_slot,
        TREE_ROW_PITCH
      ),
      VisualTreeHit::InOpenSlot(2)
    );
    assert_eq!(
      hit_test_visual_tree(
        3.0 * TREE_ROW_PITCH + 10.0,
        &fx.kept,
        fx.open_slot,
        TREE_ROW_PITCH
      ),
      VisualTreeHit::Row {
        orig_idx: 4,
        local_y: 10.0
      }
    );
  }
}
