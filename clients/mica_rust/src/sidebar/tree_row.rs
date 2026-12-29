//! Page tree row renderer.

use super::*;
use crate::i18n::{t, text, tf, ui};

pub(super) fn tree_row_bg(
  p: &crate::mica_theme::MicaPalette,
  is_multi_selected: bool,
  is_active: bool,
  is_menu_open: bool,
  is_hovered: bool,
) -> Rgba {
  if is_multi_selected {
    if is_hovered {
      Rgba {
        a: (p.selection_bg.a + 0.06).min(1.0),
        ..p.selection_bg
      }
    } else {
      p.selection_bg
    }
  } else if is_active || is_menu_open || is_hovered {
    p.surface_hover
  } else {
    p.surface_raised
  }
}

pub(super) fn render_tree_row(ctx: Rc<TreeRowContext>, at: Position) -> impl IntoElement {
  let visible_rows = ctx.visible_rows;
  let active_doc = ctx.active_doc;
  let focused_nav_id = ctx.focused_nav_id;
  let root_focused = ctx.root_focused;
  let dark_mode = ctx.dark_mode;
  let sidebar_hovered = ctx.sidebar_hovered;
  let selection = ctx.selection;
  let context_menu = ctx.context_menu;
  let drag_state = ctx.drag_state;
  let drag_fx = ctx.drag_fx;
  let drag_dwell = ctx.drag_dwell;
  let row_idx = at.index();
  let row_hovered = signal(false);

  let row_test_id = visible_rows
    .get_untracked()
    .get(row_idx)
    .map(|r| format!("tree-row-{}", r.view_id))
    .unwrap_or_else(|| format!("tree-row-idx-{row_idx}"));

  let row_info = computed(move || visible_rows.get().get(at.index()).cloned());
  let row_view_id = computed(move || row_info.get().map(|r| r.view_id));
  let is_active = computed(move || {
    if root_focused.get() {
      return false;
    }
    let focused = focused_nav_id.get();
    let curr = active_doc.get();
    row_info.get().is_some_and(|r| {
      if let Some(fid) = focused {
        r.view_id == fid
      } else {
        !r.is_folder && Some(r.object_id) == curr
      }
    })
  });
  let inline_rename_view = ctx.inline_rename.active_view;
  let is_inline_renaming =
    computed(move || row_view_id.get().is_some() && row_view_id.get() == inline_rename_view.get());
  let is_multi_selected = computed(move || {
    row_view_id
      .get()
      .is_some_and(|vid| selection.get().contains(vid))
  });
  let is_menu_open = computed(move || {
    row_view_id.get().is_some_and(|vid| {
      matches!(
        context_menu.get(),
        Some(ContextMenuState { target: ContextMenuTarget::TreeRow { view_id, .. }, .. }) if view_id == vid
      )
    })
  });
  let is_dragged_source = computed(move || {
    if let Some(fx) = drag_fx.get() {
      return fx.dragged_indices.contains(&at.index());
    }
    row_view_id.get().is_some_and(|vid| {
      drag_state
        .get()
        .active
        .as_ref()
        .is_some_and(|a| a.dragged_ids.contains(&vid))
    })
  });
  let row_shift_y = computed(move || {
    drag_fx
      .get()
      .and_then(|fx| fx.row_shifts.get(at.index()).copied())
      .unwrap_or(0.0_f32)
  });
  let row_dwell_progress = computed(move || {
    let vid = row_view_id.get()?;
    let (dwell_vid, progress) = drag_dwell.get()?;
    (dwell_vid == vid).then_some(progress)
  });
  let drop_overlay = computed(move || -> Option<(DropMode, usize, DropIndicatorState)> {
    let vid = row_view_id.get()?;
    let st = drag_state.get();
    let active = st.active.as_ref()?;
    match active.target {
      Some(DragTarget::Row {
        target_view_id,
        mode,
        level,
        allowed,
        ..
      }) if target_view_id == vid => Some((
        mode,
        level,
        if allowed {
          DropIndicatorState::Allowed
        } else {
          DropIndicatorState::Blocked
        },
      )),
      _ => None,
    }
  });
  let row_label = computed(move || {
    row_info
      .get()
      .map(|r| {
        if r.name.trim().is_empty() {
          t!("新页面").to_string()
        } else {
          r.name
        }
      })
      .unwrap_or_default()
  });
  let indent_px = computed(move || {
    row_info
      .get()
      .map(|r| 2.0 + (r.depth as f32) * 16.0)
      .unwrap_or(2.0)
  });

  let ctx_press = ctx.clone();
  let ctx_down = ctx.clone();
  let ctx_row_down = ctx.clone();
  let ctx_touch_row = ctx.clone();
  let ctx_move = ctx.clone();
  let ctx_context = ctx.clone();
  let ctx_aux = ctx.clone();
  let ctx_chevron = ctx.clone();
  let ctx_more = ctx.clone();
  let ctx_add_page = ctx.clone();
  let ctx_add_folder = ctx.clone();
  let ctx_inline_title = ctx.clone();

  let hover_prefetch_seq = Rc::new(std::cell::Cell::new(0u64));
  let hover_prefetch_cb = ctx.cb.on_hover_doc.clone();
  let hover_seq_enter = hover_prefetch_seq.clone();
  let hover_seq_leave = hover_prefetch_seq;

  view()
    .test_id(&row_test_id)
    .relative()
    .w_full()
    .translate_y(move || px(row_shift_y.get()))
    .transition_transform()
    .ease_spring(slot_spring())
    .opacity(move || {
      if is_dragged_source.get() {
        0.0_f32
      } else {
        1.0_f32
      }
    })
    .on_mouse_enter(move |_: &MouseEvent| {
      row_hovered.set(true);
      if let Some(ref on_hover) = hover_prefetch_cb
        && let Some(row) = row_info.get_untracked()
        && !row.is_folder
      {
        let token = hover_seq_enter.get().wrapping_add(1);
        hover_seq_enter.set(token);
        let seq_check = hover_seq_enter.clone();
        let on_hover_c = on_hover.clone();
        let doc_id = row.object_id;
        spawn(async move {
          timer(Duration::from_millis(120)).await;
          if seq_check.get() == token && row_hovered.get_untracked() {
            on_hover_c(doc_id);
          }
        });
      }
    })
    .on_mouse_leave(move |_: &MouseEvent| {
      row_hovered.set(false);
      hover_seq_leave.set(hover_seq_leave.get().wrapping_add(1));
    })
    .on_long_press(move |e: &PressEvent| {
      if is_inline_renaming.get_untracked() || !ctx_touch_row.last_pointer_is_touch.get_untracked()
      {
        return;
      }
      let Some(row) = row_info.get_untracked() else {
        return;
      };
      let (px0, py0) = (e.page_position.x.0, e.page_position.y.0);
      let (ox, oy) = ctx_touch_row.page_to_local.get_untracked();
      ctx_touch_row.just_dragged.set(true);
      ctx_touch_row.touch_drag_active.set(true);
      start_active_drag(&ctx_touch_row, row.view_id, px0 - ox, py0 - oy, px0, py0);
    })
    .on_press_down(move |e: &PressEvent| {
      ctx_down.just_dragged.set(false);
      if is_inline_renaming.get_untracked() || ctx_down.touch_down.get_untracked() {
        return;
      }
      ctx_down.inline_rename.request_commit();
      refresh_tree_list_geometry(&ctx_down);
      if let Some(row) = row_info.get_untracked() {
        ctx_down.drag_state.set(DragState {
          pending: Some(PendingDrag {
            source_view_id: row.view_id,
            start_page_x: e.page_position.x.0,
            start_page_y: e.page_position.y.0,
          }),
          active: None,
        });
      }
    })
    .on_mouse_move(move |e: &MouseEvent| {
      if e.pressed_button != Some(MouseButton::Left) {
        return;
      }
      let Some(row) = row_info.get_untracked() else {
        return;
      };
      let st = ctx_move.drag_state.get_untracked();
      if st.active.is_none() {
        if let Some(pending) = st.pending.clone() {
          let dx = e.page_position.x.0 - pending.start_page_x;
          let dy = e.page_position.y.0 - pending.start_page_y;
          if dx.hypot(dy) >= DRAG_THRESHOLD_PX {
            let (ox, oy) = ctx_move.page_to_local.get_untracked();
            start_active_drag(
              &ctx_move,
              pending.source_view_id,
              e.page_position.x.0 - ox,
              e.page_position.y.0 - oy,
              e.page_position.x.0,
              e.page_position.y.0,
            );
          }
        }
        return;
      }
      update_drag_autoscroll(&ctx_move, e.page_position.x.0, e.page_position.y.0);
      if !update_drag_target_from_pointer(&ctx_move, e.page_position.x.0, e.page_position.y.0) {
        update_drag_target_for_row(&ctx_move, row.view_id, e.position.x.0, e.position.y.0);
      }
    })
    .on_context_menu(move |e: &ContextMenuEvent| {
      if let Some(row) = row_info.get_untracked() {
        open_tree_context_menu(
          &ctx_context,
          row,
          e.page_position.x.0.max(8.0),
          e.page_position.y.0.max(8.0),
        );
      }
    })
    .on_aux_click(move |e: &AuxClickEvent| {
      if e.button == AuxClickButton::Middle
        && let Some(row) = row_info.get_untracked()
        && !row.is_folder
      {
        ctx_aux.context_menu.set(None);
        (ctx_aux.cb.on_open_in_new_tab)(row.object_id, row.name);
      }
    })
    // Before indicator (only rendered when drop is blocked; allowed drops open a spring gray slot)
    .child(dynamic(move || match drop_overlay.get() {
      Some((DropMode::Before, level, state @ DropIndicatorState::Blocked)) => view()
        .absolute()
        .top(px(0.0))
        .left(px(0.0))
        .right(px(0.0))
        .z_index(30)
        .pointer_events(PointerEvents::None)
        .child(drop_indicator(
          drop_indicator_inset(level),
          state,
          dark_mode,
        )),
      _ => view(),
    }))
    // Main row body
    .child(
      view()
        .test_id(&format!("sidebar-row-body-{row_idx}"))
        .w_full()
        .h(px(TREE_ROW_HEIGHT))
        .my(px(1.0))
        .pl(move || px(indent_px.get()))
        .pr(px(4.0))
        .flex_row()
        .items_center()
        .rounded(px(5.0))
        .transition_colors()
        .duration(130.0)
        .bg(move || {
          let p = palette(dark_mode.get());
          tree_row_bg(
            &p,
            is_multi_selected.get(),
            is_active.get(),
            is_menu_open.get(),
            row_hovered.get(),
          )
        })
        // Fixed 18px chevron slot (clicking chevron preserves multi-select)
        .child(
          view()
            .w(px(18.0))
            .h(px(TREE_ROW_HEIGHT))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .child(dynamic(move || {
              let info = row_info.get();
              let has_children = info.as_ref().is_some_and(|r| r.has_children);
              let expanded = info.as_ref().is_some_and(|r| r.expanded);
              let vid = info.as_ref().map(|r| r.view_id);
              if !has_children {
                return view().w(px(18.0)).h(px(TREE_ROW_HEIGHT));
              }
              let show = sidebar_hovered.get() || row_hovered.get();
              let p = palette(dark_mode.get());
              let ctx_ch = ctx_chevron.clone();
              view().w(px(18.0)).h(px(TREE_ROW_HEIGHT)).child(
                button()
                  .accessibility_label(ui(if expanded { "收起" } else { "展开" }))
                  .w(px(18.0))
                  .h(px(TREE_ROW_HEIGHT))
                  .items_center()
                  .justify_center()
                  .opacity(if show { 1.0 } else { 0.0 })
                  .on_press(move || {
                    if let Some(id) = vid {
                      ctx_ch.tree.borrow_mut().toggle_expanded(id);
                      ctx_ch.tree_rev.set(ctx_ch.tree_rev.get_untracked() + 1);
                    }
                  })
                  .child(if expanded {
                    mica_icons::chevron_down(p.text_faint_hex)
                  } else {
                    mica_icons::chevron_right(p.text_faint_hex)
                  }),
              )
            })),
        )
        // Row body (icon + title)
        .child(
          view()
            .test_id(&format!("sidebar-row-{row_idx}"))
            .role(AccessibilityRole::Button)
            .optional_label(move || {
              let label = row_label.get();
              if row_info.get().is_some_and(|r| r.is_folder) {
                Some(SharedString::from(tf!(
                  "展开或收起文件夹 {label}",
                  "Expand or collapse folder {label}"
                )))
              } else {
                Some(SharedString::from(tf!(
                  "打开页面 {label}",
                  "Open page {label}"
                )))
              }
            })
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .flex_row()
            .items_center()
            // `nsh` dispatches press events only to the innermost pressable view,
            // so `on_press_down` MUST live right beside `on_press`.
            // Note: do NOT cancel drag in `on_press_up` because `nsh` fires
            // `cancel_press` -> `on_press_up` as soon as pointer movement exceeds `PRESS_SLOP`.
            .on_press_down(move |e: &PressEvent| {
              ctx_row_down.just_dragged.set(false);
              if is_inline_renaming.get_untracked() {
                return;
              }
              refresh_tree_list_geometry(&ctx_row_down);
              if let Some(row) = row_info.get_untracked() {
                ctx_row_down.drag_state.set(DragState {
                  pending: Some(PendingDrag {
                    source_view_id: row.view_id,
                    start_page_x: e.page_position.x.0,
                    start_page_y: e.page_position.y.0,
                  }),
                  active: None,
                });
              }
            })
            .on_press(move |e: &PressEvent| {
              if ctx_press.just_dragged.get_untracked() {
                ctx_press.just_dragged.set(false);
                return;
              }
              if is_inline_renaming.get_untracked() {
                return;
              }
              ctx_press.context_menu.set(None);
              let Some(row) = row_info.get_untracked() else {
                return;
              };
              match tree_click_intent(e.modifiers.shift, e.modifiers.ctrl || e.modifiers.cmd) {
                ClickIntent::Range => {
                  let visible = ctx_press.tree.borrow().visible_rows();
                  let mut sel = ctx_press.selection.get_untracked();
                  sel.select_range(row.view_id, &visible);
                  ctx_press.selection.set(sel);
                }
                ClickIntent::Toggle => {
                  let mut sel = ctx_press.selection.get_untracked();
                  sel.toggle(row.view_id);
                  ctx_press.selection.set(sel);
                }
                ClickIntent::Open => {
                  ctx_press.root_focused.set(false);
                  ctx_press.focused_nav_id.set(Some(row.view_id));
                  let mut sel = ctx_press.selection.get_untracked();
                  if sel.anchor_on(row.view_id) {
                    ctx_press.selection.set(sel);
                  }
                  if !row.is_folder && e.clicks >= 2 {
                    if let Some(open_r) = &ctx_press.cb.on_open_rename_modal {
                      open_r(row.view_id, row.name);
                    } else {
                      ctx_press.rename_modal_view.set(Some(row.view_id));
                      ctx_press.rename_modal_initial.set(row.name);
                      ctx_press.rename_modal_open.set(true);
                    }
                    return;
                  }
                  if row.is_folder && e.clicks >= 2 {
                    // The first click already toggled; the second opens the
                    // overview instead of toggling back.
                    (ctx_press.cb.on_open_folder_overview)(row.view_id);
                    return;
                  }
                  if row.is_folder {
                    ctx_press.tree.borrow_mut().toggle_expanded(row.view_id);
                    ctx_press
                      .tree_rev
                      .set(ctx_press.tree_rev.get_untracked() + 1);
                  } else {
                    (ctx_press.cb.on_select_doc)(row.object_id, row.name);
                  }
                }
              }
            })
            // 18×18 Emoji or Folder/Page icon
            .child(
              view()
                .w(px(18.0))
                .h(px(18.0))
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .child(dynamic(move || {
                  let p = palette(dark_mode.get());
                  let info = row_info.get();
                  let icon_hex = if is_active.get() {
                    p.text_primary_hex
                  } else {
                    p.text_muted_hex
                  };
                  if let Some(emoji) = info
                    .as_ref()
                    .and_then(|r| r.icon.as_ref())
                    .filter(|s| !s.trim().is_empty())
                  {
                    view().child(text(emoji.clone()).text_size(px(15.0)))
                  } else if info.as_ref().is_some_and(|r| r.is_folder) {
                    view().child(mica_icons::folder(icon_hex))
                  } else {
                    view().child(mica_icons::file_doc(icon_hex))
                  }
                })),
            )
            // 6px gap + 14px title (or inline rename input immediately after folder creation)
            .child(
              view()
                .flex_1()
                .min_w(px(0.0))
                .pl(px(6.0))
                .child(dynamic(move || {
                  let p = palette(dark_mode.get());
                  if is_inline_renaming.get()
                    && let Some(row) = row_info.get_untracked()
                  {
                    let vid = row.view_id;
                    let initial_name = if row.name.trim().is_empty() {
                      t!("新文件夹").to_string()
                    } else {
                      row.name
                    };
                    let is_default = crate::i18n::is_message(&initial_name, "新文件夹");
                    let initial_draft = if is_default {
                      String::new()
                    } else {
                      initial_name.clone()
                    };
                    let draft_buf = Rc::new(RefCell::new(initial_draft.clone()));
                    let draft_sig = signal(initial_draft);
                    let committed = Rc::new(std::cell::Cell::new(false));
                    let inline_sig = ctx_inline_title.inline_rename.active_view;
                    let commit_rev_sig = ctx_inline_title.inline_rename.commit_rev;
                    let hit_inside_up = ctx_inline_title.inline_rename.hit_inside.clone();
                    let cb_submit = ctx_inline_title.cb.clone();
                    let cb_blur = ctx_inline_title.cb.clone();
                    let init_submit = initial_name.clone();
                    let init_blur = initial_name.clone();
                    let draft_chg = draft_buf.clone();
                    let draft_blur = draft_buf;
                    let committed_sub = committed.clone();
                    let committed_blur = committed.clone();
                    let committed_key = committed;
                    let input_ref = element_ref();
                    let did_focus = Rc::new(std::cell::Cell::new(false));
                    let inline_focus = inline_sig;
                    let commit_current: Rc<dyn Fn()> = Rc::new(move || {
                      if committed_blur.get() || inline_sig.try_get() != Some(Some(vid)) {
                        return;
                      }
                      committed_blur.set(true);
                      let draft = draft_blur.borrow().clone();
                      if let Some(next) = renamed_to(&draft, &init_blur) {
                        (cb_blur.on_rename_view)(vid, next);
                      }
                      if inline_sig.try_get() == Some(Some(vid)) {
                        let _ = inline_sig.try_set(None);
                      }
                    });
                    let mount_commit_rev = commit_rev_sig.get_untracked();
                    {
                      let commit_outside = commit_current.clone();
                      let iref_outside = input_ref;
                      effect(move || {
                        if commit_rev_sig.get() != mount_commit_rev {
                          iref_outside.blur();
                          commit_outside();
                        }
                      });
                    }
                    let commit_on_blur = commit_current;
                    return view()
                      .w_full()
                      .on_mouse_up(move |_: &MouseEvent| {
                        hit_inside_up.set(true);
                      })
                      .child(
                        input()
                          .element_ref(&input_ref)
                          .test_id("sidebar-inline-rename-input")
                          // Avoid `.auto_focus(true)` inside an already-attached `virtual_list` row:
                          // on Windows (`nsh-platform-windows 0.6.1`), `text_input::config` invokes
                          // `RichEdit::set_focus` synchronously before `Frame`/`InputContent`/`place()`
                          // give the control a non-zero client rect, causing `msftedit.dll` to throw
                          // `CxxThrowException` across WndProc (`0xc0000409`).
                          .submit_behavior(SubmitBehavior::Submit)
                          .placeholder(ui(initial_name))
                          .w_full()
                          .h(px(24.0))
                          .px(px(6.0))
                          .rounded(px(4.0))
                          .border_1()
                          .border_color(p.accent)
                          .bg(p.surface_base)
                          .text_size(px((13.5 * crate::mica_theme::ui_scale_factor()).round()))
                          .text_color(p.text_primary)
                          .value(move || draft_sig.try_get().unwrap_or_default())
                          .on_layout(move |b: &Bounds<Points>| {
                            crate::focus_utils::focus_once_after_layout(
                              b,
                              &did_focus,
                              input_ref,
                              move || inline_focus.try_get() == Some(Some(vid)),
                            );
                          })
                          .on_change(move |v: &str| {
                            *draft_chg.borrow_mut() = v.to_owned();
                            let _ = draft_sig.try_set(v.to_owned());
                          })
                          .on_submit(move |submitted: &str| {
                            if committed_sub.get() || inline_sig.try_get() != Some(Some(vid)) {
                              return;
                            }
                            committed_sub.set(true);
                            if let Some(next) = renamed_to(submitted, &init_submit) {
                              (cb_submit.on_rename_view)(vid, next);
                            }
                            if inline_sig.try_get() == Some(Some(vid)) {
                              let _ = inline_sig.try_set(None);
                            }
                          })
                          .on_blur(move || {
                            // Unmounting after Enter/Escape on Windows dispatches Blur; skip if already
                            // handled or dismissed so stale dynamic owner teardown never panics.
                            commit_on_blur();
                          })
                          .on_key_press(move |k: &str| {
                            if k == "Escape" {
                              committed_key.set(true);
                              if inline_sig.try_get() == Some(Some(vid)) {
                                let _ = inline_sig.try_set(None);
                              }
                            }
                          }),
                      )
                      .into_element();
                  }
                  let active = is_active.get();
                  text(row_label.get())
                    .text_size(px((14.0 * crate::mica_theme::ui_scale_factor()).round()))
                    .font_weight(if active {
                      FontWeight::MEDIUM
                    } else {
                      FontWeight::NORMAL
                    })
                    .text_color(if active { p.text_primary } else { p.text_muted })
                    .truncate()
                    .into_element()
                })),
            ),
        )
        // Hover actions: `⋯` + folder `+` / `folder+`
        .child(when(move || row_hovered.get() || is_menu_open.get(), {
          let ctx_m = ctx_more.clone();
          let ctx_p = ctx_add_page.clone();
          let ctx_f = ctx_add_folder.clone();
          move || {
            let ctx_m2 = ctx_m.clone();
            let ctx_p2 = ctx_p.clone();
            let ctx_f2 = ctx_f.clone();
            view()
              .flex_row()
              .items_center()
              .flex_shrink_0()
              .child(
                view()
                  .test_id(&format!("sidebar-row-menu-{row_idx}"))
                  .role(AccessibilityRole::Button)
                  .label(ui("更多操作"))
                  .w(px(24.0))
                  .h(px(24.0))
                  .items_center()
                  .justify_center()
                  .rounded(px(4.0))
                  .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_sunken))
                  .on_press(move |e: &PressEvent| {
                    if let Some(row) = row_info.get_untracked() {
                      open_tree_context_menu(
                        &ctx_m2,
                        row,
                        e.page_position.x.0.max(8.0),
                        (e.page_position.y.0 + 14.0).max(8.0),
                      );
                    }
                  })
                  .child(dynamic(move || {
                    mica_icons::more_dots(palette(dark_mode.get()).text_muted_hex)
                  })),
              )
              .child(when(move || row_info.get().is_some_and(|r| r.is_folder), {
                let cp = ctx_p2.clone();
                let cf = ctx_f2.clone();
                move || {
                  let cp2 = cp.clone();
                  let cf2 = cf.clone();
                  view()
                    .flex_row()
                    .items_center()
                    .child(
                      button()
                        .test_id(&format!("sidebar-row-new-page-{row_idx}"))
                        .accessibility_label(ui("新建子页面"))
                        .w(px(22.0))
                        .h(px(22.0))
                        .items_center()
                        .justify_center()
                        .rounded(px(4.0))
                        .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_sunken))
                        .on_press(move || {
                          if let Some(vid) = row_view_id.get_untracked() {
                            (cp2.cb.on_new_child_page)(vid);
                          }
                        })
                        .child(dynamic(move || {
                          mica_icons::plus(palette(dark_mode.get()).text_faint_hex)
                        })),
                    )
                    .child(
                      button()
                        .test_id(&format!("sidebar-row-new-folder-{row_idx}"))
                        .accessibility_label(ui("新建子文件夹"))
                        .w(px(22.0))
                        .h(px(22.0))
                        .items_center()
                        .justify_center()
                        .rounded(px(4.0))
                        .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_sunken))
                        .on_press(move || {
                          if let Some(vid) = row_view_id.get_untracked() {
                            (cf2.cb.on_new_child_folder)(vid);
                          }
                        })
                        .child(dynamic(move || {
                          mica_icons::folder_plus(palette(dark_mode.get()).text_faint_hex)
                        })),
                    )
                }
              }))
          }
        })),
    )
    // Hover-dwell sweep wash for collapsed folders (450ms -> auto-expand)
    .child(dynamic(move || match row_dwell_progress.get() {
      Some(progress) => dwell_wash_bar(progress, dark_mode.get()).into_element(),
      None => view().into_element(),
    }))
    // Into indicator (2px rounded border + 8% tint box)
    .child(dynamic(move || match drop_overlay.get() {
      Some((DropMode::Into, _, state)) => {
        let p = palette(dark_mode.get());
        let color = match state {
          DropIndicatorState::Allowed => p.accent,
          DropIndicatorState::Blocked => p.warning,
          DropIndicatorState::Idle => Rgba {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
          },
        };
        view()
          .absolute()
          .inset_0()
          .rounded(px(6.0))
          .border_curve(BorderCurve::Continuous)
          .border_2()
          .border_color(color)
          .bg(Rgba { a: 0.08, ..color })
          .z_index(28)
          .pointer_events(PointerEvents::None)
      }
      _ => view(),
    }))
    // After indicator (only rendered when drop is blocked; allowed drops open a spring gray slot)
    .child(dynamic(move || match drop_overlay.get() {
      Some((DropMode::After, level, state @ DropIndicatorState::Blocked)) => view()
        .absolute()
        .bottom(px(0.0))
        .left(px(0.0))
        .right(px(0.0))
        .z_index(30)
        .pointer_events(PointerEvents::None)
        .child(drop_indicator(
          drop_indicator_inset(level),
          state,
          dark_mode,
        )),
      _ => view(),
    }))
}
