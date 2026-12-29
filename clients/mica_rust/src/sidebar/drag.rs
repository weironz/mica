//! Sidebar drag-and-drop engine, autoscroll, drop indicator, and ghost overlay.

use super::*;
use crate::i18n::t;

// ── Drag-and-Drop Engine & Indicators ─────────────────────────────────────────

pub(super) fn refresh_tree_list_geometry(ctx: &TreeRowContext) {
  let cref = ctx.tree_container_ref;
  let origin_sig = ctx.tree_page_origin;
  let vh_sig = ctx.tree_viewport_h;
  let drag_state = ctx.drag_state;
  let drag_page_pointer = ctx.drag_page_pointer;
  let drag_autoscroll_speed = ctx.drag_autoscroll_speed;
  spawn(async move {
    if let Some(m) = cref.measure().await {
      origin_sig.set((m.page.x.0, m.page.y.0));
      if m.frame.size.height.0 > 0.0 {
        vh_sig.set(m.frame.size.height.0);
      }
      if drag_state.get_untracked().active.is_some() {
        let (_, page_y) = drag_page_pointer.get_untracked();
        let speed = tree_drag_autoscroll_speed(page_y - m.page.y.0, vh_sig.get_untracked());
        if (drag_autoscroll_speed.get_untracked() - speed).abs() >= 0.05 {
          drag_autoscroll_speed.set(speed);
        }
      }
    }
  });
}

pub(super) fn update_drag_autoscroll(ctx: &TreeRowContext, page_x: f32, page_y: f32) {
  ctx.drag_page_pointer.set((page_x, page_y));
  let (_, origin_y) = ctx.tree_page_origin.get_untracked();
  let vh = ctx.tree_viewport_h.get_untracked();
  let local_y = page_y - origin_y;
  let speed = tree_drag_autoscroll_speed(local_y, vh);
  if (ctx.drag_autoscroll_speed.get_untracked() - speed).abs() >= 0.05 {
    ctx.drag_autoscroll_speed.set(speed);
  }
}

pub(super) fn update_drag_target_for_row(
  ctx: &TreeRowContext,
  target_view_id: Uuid,
  row_local_x: f32,
  row_local_y: f32,
) {
  let mut st = ctx.drag_state.get_untracked();
  let Some(active) = st.active.as_mut() else {
    return;
  };
  let (visible, is_manual) = {
    let t = ctx.tree.borrow();
    (t.visible_rows(), t.sort_order().is_manual())
  };
  let Some(cur_idx) = visible.iter().position(|r| r.view_id == target_view_id) else {
    return;
  };
  let row = &visible[cur_idx];
  let mode = TreeDropPlanner::drop_zone_for_row(row_local_y, TREE_ROW_PITCH, row.is_folder);
  let dragged_set = collect_dragged_indices(&visible, &active.dragged_ids);
  let next_kept_idx = ((cur_idx + 1)..visible.len()).find(|i| !dragged_set.contains(i));

  // Hovering the bottom edge of an expanded folder that has a visible kept child
  // visually sits directly above that first child, so redirect to `Before` that
  // child (inside the folder) rather than jumping past the folder's entire subtree.
  let next_target = if mode == DropMode::After
    && row.is_folder
    && row.expanded
    && let Some(first_child_idx) = next_kept_idx
    && visible[first_child_idx].parent_view_id == Some(row.view_id)
  {
    let child = &visible[first_child_idx];
    let allowed = is_manual
      && TreeDropPlanner::can_drop(&active.dragged_ids, child, DropMode::Before, &visible);
    Some(DragTarget::Row {
      target_idx: first_child_idx,
      target_view_id: child.view_id,
      mode: DropMode::Before,
      level: child.depth,
      allowed,
    })
  } else {
    let (level, allowed) = match mode {
      DropMode::Before => (
        row.depth,
        is_manual
          && TreeDropPlanner::can_drop(&active.dragged_ids, row, DropMode::Before, &visible),
      ),
      DropMode::Into => (
        row.depth + 1,
        TreeDropPlanner::can_drop(&active.dragged_ids, row, DropMode::Into, &visible),
      ),
      DropMode::After => {
        let next_depth = next_kept_idx.map(|i| visible[i].depth);
        let lvl = TreeDropPlanner::reparent_level_for(row_local_x, row.depth, next_depth);
        let resolved_id = TreeDropPlanner::resolve_after_target(cur_idx, lvl, &visible);
        let resolved_row = visible
          .iter()
          .find(|r| r.view_id == resolved_id)
          .unwrap_or(row);
        (
          lvl,
          is_manual
            && TreeDropPlanner::can_drop(
              &active.dragged_ids,
              resolved_row,
              DropMode::After,
              &visible,
            ),
        )
      }
    };
    Some(DragTarget::Row {
      target_idx: cur_idx,
      target_view_id,
      mode,
      level,
      allowed,
    })
  };
  if active.target != next_target {
    active.target = next_target;
    ctx.drag_state.set(st);
  }
}

/// Resolves the drag drop target in visual list coordinates (with open-slot
/// hysteresis so spring-translated rows never oscillate under the pointer).
///
/// Returns `true` when tree viewport geometry was measured and handled the pointer.
pub(super) fn update_drag_target_from_pointer(
  ctx: &TreeRowContext,
  page_x: f32,
  page_y: f32,
) -> bool {
  let vh = ctx.tree_viewport_h.get_untracked();
  if vh <= 1.0 {
    return false;
  }
  let (origin_x, origin_y) = ctx.tree_page_origin.get_untracked();
  let local_y = page_y - origin_y;
  if local_y < 0.0 || local_y > vh {
    return false;
  }
  let Some(fx) = ctx.drag_fx.get_untracked() else {
    return false;
  };
  let visible = ctx.tree.borrow().visible_rows();
  if visible.is_empty() {
    return false;
  }
  // Every tree row has fixed height `TREE_ROW_HEIGHT + 2px margin = TREE_ROW_PITCH`.
  // Never divide cached `tree_content_h / visible.len()` because `tree_content_h`
  // only updates on scroll and goes stale whenever folders expand or collapse.
  let max_scroll = ((visible.len() as f32) * TREE_ROW_PITCH - vh).max(0.0);
  let scroll_y = ctx.tree_scroll_y.get_untracked().clamp(0.0, max_scroll);
  let content_y = scroll_y + local_y;
  match hit_test_visual_tree(content_y, &fx.kept, fx.open_slot, TREE_ROW_PITCH) {
    VisualTreeHit::InOpenSlot(_) => true,
    VisualTreeHit::Row { orig_idx, local_y } => {
      if let Some(row) = visible.get(orig_idx) {
        let local_x = (page_x - origin_x).max(0.0);
        update_drag_target_for_row(ctx, row.view_id, local_x, local_y);
      }
      true
    }
    VisualTreeHit::Root => {
      let mut st = ctx.drag_state.get_untracked();
      if let Some(active) = st.active.as_mut()
        && active.target != Some(DragTarget::Root)
      {
        active.target = Some(DragTarget::Root);
        ctx.drag_state.set(st);
      }
      true
    }
  }
}

pub(super) fn update_drag_target_after_autoscroll(
  ctx: &TreeRowContext,
  next_scroll_y: f32,
  viewport_h: f32,
) {
  if viewport_h <= 1.0 {
    return;
  }
  let (page_x, page_y) = ctx.drag_page_pointer.get_untracked();
  let (origin_x, origin_y) = ctx.tree_page_origin.get_untracked();
  let local_y = page_y - origin_y;
  if local_y < 0.0 || local_y > viewport_h {
    return;
  }
  let Some(fx) = ctx.drag_fx.get_untracked() else {
    return;
  };
  let visible = ctx.tree.borrow().visible_rows();
  if visible.is_empty() {
    return;
  }
  let max_scroll = ((visible.len() as f32) * TREE_ROW_PITCH - viewport_h).max(0.0);
  let content_y = next_scroll_y.clamp(0.0, max_scroll) + local_y;
  match hit_test_visual_tree(content_y, &fx.kept, fx.open_slot, TREE_ROW_PITCH) {
    VisualTreeHit::InOpenSlot(_) => {}
    VisualTreeHit::Row { orig_idx, local_y } => {
      if let Some(row) = visible.get(orig_idx) {
        let row_local_x = (page_x - origin_x).max(0.0);
        update_drag_target_for_row(ctx, row.view_id, row_local_x, local_y);
      }
    }
    VisualTreeHit::Root => {
      let mut st = ctx.drag_state.get_untracked();
      if let Some(active) = st.active.as_mut()
        && active.target != Some(DragTarget::Root)
      {
        active.target = Some(DragTarget::Root);
        ctx.drag_state.set(st);
      }
    }
  }
}

pub(super) fn start_active_drag(
  ctx: &TreeRowContext,
  source_view_id: Uuid,
  local_x: f32,
  local_y: f32,
  page_x: f32,
  page_y: f32,
) {
  let visible = ctx.tree.borrow().visible_rows();
  let sel = ctx.selection.get_untracked();
  let dragged_ids = if sel.acts_on_selection(source_view_id) {
    independent_selection(&sel.ids, &visible)
  } else {
    vec![source_view_id]
  };
  let lead_id = dragged_ids.first().copied().unwrap_or(source_view_id);
  let lead = visible.iter().find(|r| r.view_id == lead_id);
  let lead_name = lead
    .map(|r| {
      if r.name.trim().is_empty() {
        t!("新页面").to_string()
      } else {
        r.name.clone()
      }
    })
    .unwrap_or_default();

  refresh_tree_list_geometry(ctx);
  let init_slot = initial_open_slot(&visible, &dragged_ids);
  let init_fx = compute_drag_fx_layout(&visible, &dragged_ids, None, init_slot);
  ctx.drag_fallback_slot.set(init_slot);
  ctx.drag_fx.set(Some(init_fx));
  ctx.drag_dwell.set(None);
  ctx.context_menu.set(None);
  ctx.drag_pointer.set((local_x, local_y));
  ctx.drag_page_pointer.set((page_x, page_y));
  ctx.drag_state.set(DragState {
    pending: None,
    active: Some(ActiveDrag {
      dragged_ids,
      lead_name,
      lead_icon: lead.and_then(|r| r.icon.clone()),
      lead_is_folder: lead.is_some_and(|r| r.is_folder),
      target: None,
    }),
  });
  update_drag_autoscroll(ctx, page_x, page_y);
}

pub(super) fn finish_sidebar_drag(ctx: &TreeRowContext, commit: bool) {
  ctx.touch_down.set(false);
  ctx.touch_drag_active.set(false);
  ctx.drag_autoscroll_speed.set(0.0);
  let mut st = ctx.drag_state.get_untracked();
  if st.active.is_none() && st.pending.is_none() {
    return;
  }
  if let Some(active) = st.active.take() {
    ctx.drag_state.set(DragState::default());
    if commit {
      ctx.just_dragged.set(true);
      commit_tree_drop(ctx, active);
    }
  } else {
    ctx.drag_state.set(DragState::default());
  }
}

pub(super) fn commit_tree_drop(ctx: &TreeRowContext, active: ActiveDrag) {
  let Some(target) = active.target else {
    return;
  };
  if active.dragged_ids.is_empty() {
    return;
  }
  let (visible, all_manual, is_manual) = {
    let t = ctx.tree.borrow();
    (
      t.visible_rows(),
      t.all_live_rows(),
      t.sort_order().is_manual(),
    )
  };

  match target {
    DragTarget::Root => {
      if !is_manual {
        let any_nested = active.dragged_ids.iter().any(|id| {
          all_manual
            .iter()
            .any(|r| r.view_id == *id && r.parent_view_id.is_some())
        });
        if !any_nested {
          return;
        }
      }
      let roots: Vec<Uuid> = all_manual
        .iter()
        .filter(|r| r.parent_view_id.is_none())
        .map(|r| r.view_id)
        .collect();
      (ctx.cb.on_reorder_views)(
        None,
        TreeDropPlanner::root_drop_order(&roots, &active.dragged_ids),
      );
    }
    DragTarget::Row {
      target_idx,
      target_view_id,
      mode,
      level,
      allowed,
    } => {
      if !allowed {
        return;
      }
      match mode {
        DropMode::Into => {
          ctx.tree.borrow_mut().set_expanded(target_view_id, true);
          let children: Vec<Uuid> = all_manual
            .iter()
            .filter(|r| r.parent_view_id == Some(target_view_id))
            .map(|r| r.view_id)
            .collect();
          let ordered = TreeDropPlanner::root_drop_order(&children, &active.dragged_ids);
          ctx.tree_rev.set(ctx.tree_rev.get_untracked() + 1);
          (ctx.cb.on_reorder_views)(Some(target_view_id), ordered);
        }
        DropMode::Before => {
          if !is_manual {
            return;
          }
          let Some(row) = visible.iter().find(|r| r.view_id == target_view_id) else {
            return;
          };
          let pid = row.parent_view_id;
          let sibs: Vec<Uuid> = all_manual
            .iter()
            .filter(|r| r.parent_view_id == pid)
            .map(|r| r.view_id)
            .collect();
          let ordered = TreeDropPlanner::sibling_order_after_drop(
            &sibs,
            &active.dragged_ids,
            target_view_id,
            true,
          );
          (ctx.cb.on_reorder_views)(pid, ordered);
        }
        DropMode::After => {
          if !is_manual {
            return;
          }
          let idx = visible
            .iter()
            .position(|r| r.view_id == target_view_id)
            .unwrap_or(target_idx);
          if idx >= visible.len() {
            return;
          }
          let resolved_id = TreeDropPlanner::resolve_after_target(idx, level, &visible);
          let Some(row) = visible.iter().find(|r| r.view_id == resolved_id) else {
            return;
          };
          let pid = row.parent_view_id;
          let sibs: Vec<Uuid> = all_manual
            .iter()
            .filter(|r| r.parent_view_id == pid)
            .map(|r| r.view_id)
            .collect();
          let ordered = TreeDropPlanner::sibling_order_after_drop(
            &sibs,
            &active.dragged_ids,
            resolved_id,
            false,
          );
          (ctx.cb.on_reorder_views)(pid, ordered);
        }
      }
    }
  }

  let mut sel = ctx.selection.get_untracked();
  if sel.clear() {
    ctx.selection.set(sel);
  }
}

/// 8px hollow circle + 2px horizontal line drop indicator.
pub(super) fn drop_indicator(
  inset: f32,
  state: DropIndicatorState,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  let p = palette(dark_mode.get());
  let color = match state {
    DropIndicatorState::Idle => Rgba {
      r: 0.0,
      g: 0.0,
      b: 0.0,
      a: 0.0,
    },
    DropIndicatorState::Allowed => p.accent,
    DropIndicatorState::Blocked => p.warning,
  };
  view()
    .w_full()
    .h(px(2.0))
    .pl(px(inset))
    .pr(px(4.0))
    .child(view().w_full().h(px(2.0)).rounded_full().bg(color))
}

/// Floating drag ghost card (single elevated pill or 3-layer stacked deck + `{N} 项` badge).
pub(super) fn drag_ghost_overlay(
  drag_state: Signal<DragState>,
  drag_pointer: Signal<(f32, f32)>,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  when(
    move || drag_state.get().active.is_some(),
    move || {
      view()
        .absolute()
        .inset_0()
        .z_index(70)
        .pointer_events(PointerEvents::None)
        .child(
          view()
            .absolute()
            .left(move || px((drag_pointer.get().0 + 12.0).max(4.0)))
            .top(move || px((drag_pointer.get().1 + 10.0).max(4.0)))
            .pointer_events(PointerEvents::None)
            .child(dynamic(move || {
              let Some(active) = drag_state.get().active else {
                return view().into_element();
              };
              let blocked = matches!(active.target, Some(DragTarget::Row { allowed: false, .. }));
              drag_ghost_card(
                DragGhostData {
                  count: active.dragged_ids.len(),
                  lead_name: active.lead_name,
                  lead_icon: active.lead_icon,
                  lead_is_folder: active.lead_is_folder,
                  blocked,
                },
                dark_mode.get(),
              )
              .into_element()
            })),
        )
    },
  )
}
