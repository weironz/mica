//! Scoped, reusable WYSIWYG rich block editor built on `MicaDocumentBridge` +
//! `block_views::render_virtual_block_row` + NSH native `virtual_list`.
//!
//! Used by both:
//! - **Split View Phase 3** (right split-pane full rich block editor with live
//!   bidirectional sync to the left main editor)
//! - **Popout Multi-Window** (`desktop::window()` standalone document windows)
//!
//! Isolation invariants:
//! - **Zero global `When::Always` keybindings**: every key/IME event is handled
//!   on this pane's own hidden native IME sink (`{id_prefix}-ime-sink`), so
//!   typing or pressing `Enter`/`Backspace`/`Ctrl+B` never collides with the
//!   main left `editor_view`.
//! - **Scoped `test_id`s**: every interactive control is prefixed with `id_prefix`.
//! - **Virtualization red line**: `list` `count` and `keys` subscribe ONLY to
//!   `structure_rev`, never to body typing signals.

use std::{
  cell::{Cell, RefCell},
  rc::Rc,
  time::Duration,
};

use mica_client::page_edit::PageEdit;
use mica_editor::{DocPosition, DocSelection, EditorCommand, utf16::utf16_len};
use nsh_base::{button, input};
use nsh_core::{
  PointerEvents, SubmitBehavior,
  color::Rgba,
  element::{ElementRef, Spawned, element_ref, list, set_interval},
  geometry::{Bounds, Points, px},
  prelude::*,
};
use uuid::Uuid;

use crate::{
  block_views::{BlockRenderEnv, LightboxContent, TableCellSelection, render_virtual_block_row},
  editor_bridge::MicaDocumentBridge,
  editor_keys::{empty_ime_sink, ensure_active_caret, move_caret_horizontal},
  editor_positioning::{
    EDITOR_WHEEL_LINE_HEIGHT_PX, move_caret_vertical_preserving_x, schedule_ime_sink_pos_update,
  },
  editor_view::ImeSinkState,
  image_blocks::ImageContext,
  mica_theme::palette,
  text_geometry::VisibleLayoutCache,
  touch_selection::{TouchLongPressDrag, TouchTapTracker},
};

const TRANSPARENT: Rgba = Rgba {
  r: 0.0,
  g: 0.0,
  b: 0.0,
  a: 0.0,
};

fn common_prefix_bytes(a: &str, b: &str) -> usize {
  let mut idx = 0usize;
  for (ca, cb) in a.chars().zip(b.chars()) {
    if ca != cb {
      break;
    }
    idx += ca.len_utf8();
  }
  idx
}

fn apply_secondary_sink_diff(
  text: &str,
  sink_state: &Rc<RefCell<ImeSinkState>>,
  sink_value: Signal<String>,
  bridge: &MicaDocumentBridge,
) {
  let (deleted, inserted) = {
    let mut st = sink_state.borrow_mut();
    let base = match st.emptied.take() {
      Some(old) if text != old && text.starts_with(old.as_str()) => old,
      Some(_) => String::new(),
      None => std::mem::take(&mut st.text),
    };
    let prefix = common_prefix_bytes(&base, text);
    let deleted = base[prefix..].chars().count();
    let inserted = text[prefix..].to_owned();
    st.text = text.to_owned();
    (deleted, inserted)
  };
  sink_value.set(text.to_owned());
  if deleted > 0 || !inserted.is_empty() {
    ensure_active_caret(bridge);
  }
  for _ in 0..deleted {
    bridge.dispatch(EditorCommand::DeleteBackward);
  }
  if !inserted.is_empty() {
    bridge.dispatch(EditorCommand::InsertText { text: inserted });
  }
}

/// Configuration for mounting a secondary WYSIWYG rich block editor pane.
pub struct SecondaryEditorProps {
  pub id_prefix: String,
  pub doc_id: Signal<Option<Uuid>>,
  pub external_markdown: Signal<String>,
  pub dark_mode: Signal<bool>,
  pub image_ctx: ImageContext,
  /// Invoked whenever the user edits content inside this secondary editor.
  pub on_markdown_change: Rc<dyn Fn(Uuid, PageEdit)>,
}

/// Mounts a complete, isolated WYSIWYG rich block editor surface backed by its
/// own `MicaDocumentBridge` + `virtual_list` + compact formatting bar.
pub fn secondary_rich_editor_view(props: SecondaryEditorProps) -> impl IntoElement {
  let id_prefix = props.id_prefix;
  let doc_id_sig = props.doc_id;
  let ext_md_sig = props.external_markdown;
  let dark_mode = props.dark_mode;
  let on_change_cb = props.on_markdown_change;

  let initial_md = ext_md_sig.get_untracked();
  let bridge = MicaDocumentBridge::from_markdown(&initial_md);
  let last_synced_doc: Rc<Cell<Option<Uuid>>> = Rc::new(Cell::new(doc_id_sig.get_untracked()));
  let last_emitted_md: Rc<RefCell<String>> = Rc::new(RefCell::new(initial_md));
  let suppress_persist: Rc<Cell<bool>> = Rc::new(Cell::new(false));

  // Emit local edits upstream immediately (suppressing self-echo loops).
  {
    let last_md = last_emitted_md.clone();
    let sup = suppress_persist.clone();
    let cb = on_change_cb.clone();
    bridge.set_on_persist(Rc::new(move |md: String, _update| {
      if sup.get() {
        return;
      }
      if let Some(did) = doc_id_sig.get_untracked() {
        let before = last_md.replace(md.clone());
        cb(did, PageEdit { before, after: md });
      }
    }));
  }

  // Sync external document switches or peer-pane edits cleanly into this bridge.
  {
    let br = bridge.clone();
    let last_doc = last_synced_doc.clone();
    let last_md = last_emitted_md.clone();
    let sup = suppress_persist.clone();
    effect(move || {
      let cur_doc = doc_id_sig.get();
      let ext_md = ext_md_sig.get();
      let doc_changed = last_doc.get() != cur_doc;
      if !doc_changed && *last_md.borrow() == ext_md {
        return;
      }
      last_doc.set(cur_doc);
      *last_md.borrow_mut() = ext_md.clone();
      sup.set(true);
      br.load_markdown(&ext_md);
      sup.set(false);
    });
  }

  // Local editor runtime signals (completely isolated from the main left editor).
  let layouts = Rc::new(RefCell::new(VisibleLayoutCache::default()));
  let drag_anchor: Signal<Option<DocPosition>> = signal(None);
  let title_drag_anchor: Signal<Option<u32>> = signal(None);
  let lightbox: Signal<Option<LightboxContent>> = signal(None);
  let focused_code_block: Signal<Option<String>> = signal(None);
  let focused_table_cell: Signal<Option<(String, usize, usize)>> = signal(None);
  let table_selection: Signal<Option<TableCellSelection>> = signal(None);
  let table_drag_anchor: Signal<Option<(String, usize, usize)>> = signal(None);
  let body_blank_marquee_ready = signal(false);
  let marquee_origin_page: Signal<Option<(f32, f32)>> = signal(None);
  let last_click: Signal<(usize, u32, f64, u8)> = signal((0, 0, 0.0, 0));
  let page_width = signal(640.0_f32);
  let editor_focused = signal(false);
  let caret_blink_on = signal(true);
  let sink_clear_rev = signal(0u64);
  let marquee_selected: Signal<Option<(usize, usize)>> = signal(None);
  let inline_math_edit: Signal<Option<crate::editor_positioning::InlineMathEdit>> = signal(None);
  let inner_drag_hit: Rc<Cell<Option<(f32, f32)>>> = Rc::new(Cell::new(None));
  let last_pointer_is_touch = signal(false);
  let touch_selection_active = signal(false);
  let touch_tap_tracker = Rc::new(RefCell::new(TouchTapTracker::default()));
  let sink_ref: ElementRef = element_ref();
  let paper_ref: ElementRef = element_ref();
  let paper_bounds = signal((640.0_f32, 520.0_f32));
  let scroll_offset_y = signal(0.0_f32);
  let autoscroll_speed = signal(0.0_f32);
  let bubble_recalc_rev = signal(0u64);
  let touch_handle_dragging = signal(false);
  let preferred_caret_x: Signal<Option<f32>> = signal(None);
  let touch_long_press_drag = TouchLongPressDrag::new(
    bridge.clone(),
    layouts.clone(),
    paper_ref,
    paper_bounds,
    scroll_offset_y,
    autoscroll_speed,
    bubble_recalc_rev,
    touch_handle_dragging,
  );
  let presence_users: Signal<Vec<mica_sync::PresenceUser>> = signal(Vec::new());

  let sink_value = signal(String::new());
  let sink_state = Rc::new(RefCell::new(ImeSinkState::default()));
  let ime_sink_pos: Signal<(f32, f32)> = signal((0.0, 0.0));
  let blink_task: Rc<RefCell<Option<Spawned<()>>>> = Rc::new(RefCell::new(None));

  // Focus hidden IME sink whenever bridge requests focus (e.g. clicking a block).
  {
    let focus_rev = bridge.focus_sink_rev_signal();
    effect(move || {
      if focus_rev.get() > 0 {
        sink_ref.focus();
      }
    });
  }

  // Clear hidden IME sink on explicit click repositions.
  {
    let st_clear = sink_state.clone();
    effect(move || {
      if sink_clear_rev.get() > 0 {
        empty_ime_sink(&st_clear, sink_value);
      }
    });
  }

  // Caret blink + IME sink anchoring beside the active caret.
  {
    let sel_sig = bridge.selection_signal();
    let bt = blink_task.clone();
    let br_pos = bridge.clone();
    let l_pos = layouts.clone();
    effect(move || {
      let focused = editor_focused.get();
      let sel = sel_sig.get();
      if let Some(prev) = bt.borrow_mut().take() {
        prev.cancel();
      }
      if let Some(s) = sel.as_ref()
        && s.is_collapsed()
      {
        schedule_ime_sink_pos_update(&br_pos, &l_pos, paper_ref, s.focus_pos(), ime_sink_pos);
      }
      let collapsed = sel.as_ref().is_some_and(|s| s.is_collapsed());
      if !focused || !collapsed {
        caret_blink_on.set(false);
        return;
      }
      caret_blink_on.set(true);
      let task = set_interval(Duration::from_millis(530), move || {
        caret_blink_on.update(|b| *b = !*b);
      });
      *bt.borrow_mut() = Some(task);
    });
  }

  // Prune stale layouts when block structure changes.
  {
    let struct_rev = bridge.structure_rev_signal();
    let b_prune = bridge.clone();
    let l_prune = layouts.clone();
    effect(move || {
      let _ = struct_rev.get();
      let ids = b_prune.block_ids();
      let live: std::collections::HashSet<&str> = ids.iter().map(String::as_str).collect();
      l_prune.borrow_mut().prune_to_live(&live);
    });
  }

  let block_env = BlockRenderEnv {
    presence_users,
    bridge: bridge.clone(),
    dark_mode,
    layouts: layouts.clone(),
    drag_anchor,
    title_drag_anchor,
    lightbox,
    image_ctx: props.image_ctx,
    focused_code_block,
    focused_table_cell,
    table_selection,
    table_drag_anchor,
    body_blank_marquee_ready,
    marquee_origin_page,
    last_click,
    page_width,
    editor_focused,
    caret_blink_on,
    sink_clear_rev,
    marquee_selected,
    inline_math_edit,
    inner_drag_hit,
    last_pointer_is_touch,
    touch_selection_active,
    touch_tap_tracker: touch_tap_tracker.clone(),
    touch_long_press_drag,
  };

  let structure_rev = bridge.structure_rev_signal();
  let can_undo = bridge.can_undo_signal();
  let can_redo = bridge.can_redo_signal();
  let active_kind = bridge.active_kind_signal();
  let active_level = bridge.active_level_signal();
  let active_marks = bridge.active_marks_signal();

  let br_count = bridge.clone();
  let br_keys = bridge.clone();
  let br_sink_focus = bridge.clone();
  let br_chg = bridge.clone();
  let br_comp = bridge.clone();
  let br_key = bridge.clone();
  let br_kpress = bridge.clone();
  let br_submit = bridge.clone();
  let br_append = bridge.clone();
  let st_chg = sink_state.clone();
  let st_comp = sink_state.clone();
  let st_key = sink_state.clone();
  let st_kpress = sink_state.clone();
  let st_submit = sink_state.clone();
  let enter_dispatched_this_tick: Rc<Cell<bool>> = Rc::new(Cell::new(false));
  let enter_tick_kp = enter_dispatched_this_tick.clone();
  let enter_tick_sub = enter_dispatched_this_tick.clone();
  let enter_tick_kd = enter_dispatched_this_tick;
  let layouts_key = layouts.clone();

  let toolbar_btn =
    |tid: String, label: &'static str, active: Memo<bool>, on_click: Rc<dyn Fn()>| {
      button()
        .test_id(&tid)
        .px(px(6.0))
        .h(px(22.0))
        .items_center()
        .justify_center()
        .rounded(px(4.0))
        .bg(move || {
          let p = palette(dark_mode.get());
          if active.get() {
            p.surface_hover
          } else {
            TRANSPARENT
          }
        })
        .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
        .on_press(move || on_click())
        .child(
          text(label)
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || {
              let p = palette(dark_mode.get());
              if active.get() { p.accent } else { p.text_muted }
            }),
        )
    };

  let fmt_bar = {
    let b_u = bridge.clone();
    let b_r = bridge.clone();
    let b_h1 = bridge.clone();
    let b_h2 = bridge.clone();
    let b_b = bridge.clone();
    let b_i = bridge.clone();
    let b_c = bridge.clone();
    let b_td = bridge.clone();
    let b_ul = bridge.clone();
    let b_q = bridge.clone();
    let pfx = id_prefix.clone();
    view()
      .test_id(&format!("{pfx}-toolbar"))
      .w_full()
      .h(px(30.0))
      .px(px(10.0))
      .border_b_1()
      .border_color(move || palette(dark_mode.get()).border_subtle)
      .bg(move || palette(dark_mode.get()).surface_sunken)
      .flex_row()
      .items_center()
      .gap(px(3.0))
      .child(toolbar_btn(
        format!("{pfx}-undo"),
        "↶",
        computed(move || can_undo.get()),
        Rc::new(move || b_u.undo()),
      ))
      .child(toolbar_btn(
        format!("{pfx}-redo"),
        "↷",
        computed(move || can_redo.get()),
        Rc::new(move || b_r.redo()),
      ))
      .child(toolbar_btn(
        format!("{pfx}-h1"),
        "H1",
        computed(move || active_kind.get() == "heading" && active_level.get() == 1),
        Rc::new(move || {
          ensure_active_caret(&b_h1);
          b_h1.set_block_type("heading", Some(1));
          b_h1.request_focus();
        }),
      ))
      .child(toolbar_btn(
        format!("{pfx}-h2"),
        "H2",
        computed(move || active_kind.get() == "heading" && active_level.get() == 2),
        Rc::new(move || {
          ensure_active_caret(&b_h2);
          b_h2.set_block_type("heading", Some(2));
          b_h2.request_focus();
        }),
      ))
      .child(toolbar_btn(
        format!("{pfx}-bold"),
        "B",
        computed(move || active_marks.get().iter().any(|m| m == "bold")),
        Rc::new(move || {
          ensure_active_caret(&b_b);
          b_b.toggle_mark("bold");
          b_b.request_focus();
        }),
      ))
      .child(toolbar_btn(
        format!("{pfx}-italic"),
        "I",
        computed(move || active_marks.get().iter().any(|m| m == "italic")),
        Rc::new(move || {
          ensure_active_caret(&b_i);
          b_i.toggle_mark("italic");
          b_i.request_focus();
        }),
      ))
      .child(toolbar_btn(
        format!("{pfx}-code"),
        "</>",
        computed(move || active_marks.get().iter().any(|m| m == "code")),
        Rc::new(move || {
          ensure_active_caret(&b_c);
          b_c.toggle_mark("code");
          b_c.request_focus();
        }),
      ))
      .child(toolbar_btn(
        format!("{pfx}-todo"),
        "☑",
        computed(move || active_kind.get() == "todo"),
        Rc::new(move || {
          ensure_active_caret(&b_td);
          b_td.set_block_type("todo", None);
          b_td.request_focus();
        }),
      ))
      .child(toolbar_btn(
        format!("{pfx}-list"),
        "•",
        computed(move || active_kind.get() == "bullet_list"),
        Rc::new(move || {
          ensure_active_caret(&b_ul);
          b_ul.set_block_type("bullet_list", None);
          b_ul.request_focus();
        }),
      ))
      .child(toolbar_btn(
        format!("{pfx}-quote"),
        "❝",
        computed(move || active_kind.get() == "quote"),
        Rc::new(move || {
          ensure_active_caret(&b_q);
          b_q.set_block_type("quote", None);
          b_q.request_focus();
        }),
      ))
  };

  let pfx_root = id_prefix.clone();
  let pfx_sink = id_prefix.clone();
  let pfx_append = id_prefix;

  view()
    .test_id(&format!("{pfx_root}-root"))
    .flex_1()
    .min_w(px(0.0))
    .min_h(px(0.0))
    .h_full()
    .overflow_hidden()
    .bg(move || palette(dark_mode.get()).surface_base)
    .on_mouse_up(move |_: &MouseEvent| {
      drag_anchor.set(None);
      table_drag_anchor.set(None);
    })
    .child(fmt_bar)
    .child(
      view()
        .element_ref(&paper_ref)
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .w_full()
        .relative()
        .overflow_hidden()
        .on_layout(move |b: &Bounds<Points>| {
          let w = (b.size.width.0 - 48.0).clamp(280.0, 820.0);
          if (page_width.get_untracked() - w).abs() > 4.0 {
            page_width.set(w);
          }
        })
        .child(
          // Scoped hidden native IME sink (all keyboard events scoped to this sink!).
          input()
            .element_ref(&sink_ref)
            .test_id(&format!("{pfx_sink}-ime-sink"))
            .label("分屏/独立窗口正文输入代理")
            .absolute()
            .left(move || px(ime_sink_pos.get().0))
            .top(move || px(ime_sink_pos.get().1))
            .w(px(200.0))
            .h(px(22.0))
            .pointer_events(PointerEvents::None)
            .p_0()
            .border(px(0.0))
            .bg(TRANSPARENT)
            .text_color(TRANSPARENT)
            .caret(false)
            .multiline(false)
            .submit_behavior(SubmitBehavior::Submit)
            .scrollbar(false)
            .auto_correct(false)
            .auto_capitalize(AutoCapitalize::None)
            .value(move || sink_value.get())
            .on_focus(move || {
              editor_focused.set(true);
              if br_sink_focus.selection().is_none() && br_sink_focus.block_len() > 0 {
                ensure_active_caret(&br_sink_focus);
              }
            })
            .on_blur(move || {
              editor_focused.set(false);
            })
            .on_change(move |txt: &str| {
              if st_chg.borrow().composing {
                st_chg.borrow_mut().held = Some(txt.to_owned());
                sink_value.set(txt.to_owned());
                return;
              }
              apply_secondary_sink_diff(txt, &st_chg, sink_value, &br_chg);
            })
            .on_composition_change(move |c: &Composition| {
              let held = {
                let mut st = st_comp.borrow_mut();
                st.composing = c.composing;
                if c.composing { None } else { st.held.take() }
              };
              if c.composing && !c.text.is_empty() {
                if let Some(sel) = br_comp.selection() {
                  let sp = sel.start_pos();
                  br_comp.set_ime_preedit(Some((sp.node, sp.offset, c.text.clone())));
                }
              } else {
                br_comp.set_ime_preedit(None);
              }
              if let Some(committed) = held {
                apply_secondary_sink_diff(&committed, &st_comp, sink_value, &br_comp);
              }
            })
            .on_key_press({
              let br_kp_enter = br_kpress.clone();
              let st_kp_enter = st_kpress.clone();
              let tick_kp = enter_tick_kp;
              move |k: &str| {
                if k == "Enter" {
                  if !st_kp_enter.borrow().composing && !tick_kp.get() {
                    tick_kp.set(true);
                    let reset = tick_kp.clone();
                    spawn(async move {
                      timer(Duration::from_millis(0)).await;
                      reset.set(false);
                    });
                    empty_ime_sink(&st_kp_enter, sink_value);
                    ensure_active_caret(&br_kp_enter);
                    br_kp_enter.dispatch(EditorCommand::SplitBlock);
                  }
                  return;
                }
                if !st_kpress.borrow().composing && st_kpress.borrow().text.is_empty() {
                  if k == "Backspace" {
                    br_kpress.dispatch(EditorCommand::DeleteBackward);
                  } else if k == "Delete" {
                    br_kpress.dispatch(EditorCommand::DeleteForward);
                  }
                }
              }
            })
            .on_submit({
              let br_sub = br_submit;
              let st_sub = st_submit;
              let tick_sub = enter_tick_sub;
              move |_: &str| {
                if !st_sub.borrow().composing && !tick_sub.get() {
                  tick_sub.set(true);
                  let reset = tick_sub.clone();
                  spawn(async move {
                    timer(Duration::from_millis(0)).await;
                    reset.set(false);
                  });
                  empty_ime_sink(&st_sub, sink_value);
                  ensure_active_caret(&br_sub);
                  br_sub.dispatch(EditorCommand::SplitBlock);
                }
              }
            })
            .on_key_down(move |e: &KeyEvent| {
              if e.is_composing || st_key.borrow().composing {
                return;
              }
              let mod_key = e.modifiers.ctrl || e.modifiers.cmd;
              match e.key.as_str() {
                "Enter" => {
                  enter_tick_kd.set(true);
                  let reset = enter_tick_kd.clone();
                  spawn(async move {
                    timer(Duration::from_millis(0)).await;
                    reset.set(false);
                  });
                  empty_ime_sink(&st_key, sink_value);
                  ensure_active_caret(&br_key);
                  if e.modifiers.shift {
                    br_key.dispatch(EditorCommand::InsertText {
                      text: "\n".to_string(),
                    });
                  } else {
                    br_key.dispatch(EditorCommand::SplitBlock);
                  }
                }
                "Tab" => {
                  empty_ime_sink(&st_key, sink_value);
                  ensure_active_caret(&br_key);
                  br_key.dispatch(EditorCommand::Indent {
                    delta: if e.modifiers.shift { -1 } else { 1 },
                  });
                }
                "ArrowLeft" => {
                  empty_ime_sink(&st_key, sink_value);
                  move_caret_horizontal(&br_key, -1, e.modifiers.shift, mod_key);
                }
                "ArrowRight" => {
                  empty_ime_sink(&st_key, sink_value);
                  move_caret_horizontal(&br_key, 1, e.modifiers.shift, mod_key);
                }
                "ArrowUp" => {
                  empty_ime_sink(&st_key, sink_value);
                  move_caret_vertical_preserving_x(
                    &br_key,
                    &layouts_key,
                    preferred_caret_x,
                    -1,
                    e.modifiers.shift,
                  );
                }
                "ArrowDown" => {
                  empty_ime_sink(&st_key, sink_value);
                  move_caret_vertical_preserving_x(
                    &br_key,
                    &layouts_key,
                    preferred_caret_x,
                    1,
                    e.modifiers.shift,
                  );
                }
                "b" | "B" if mod_key => {
                  br_key.toggle_mark("bold");
                }
                "i" | "I" if mod_key => {
                  br_key.toggle_mark("italic");
                }
                "z" | "Z" if mod_key && !e.modifiers.shift => {
                  empty_ime_sink(&st_key, sink_value);
                  br_key.undo();
                }
                "y" | "Y" if mod_key => {
                  empty_ime_sink(&st_key, sink_value);
                  br_key.redo();
                }
                "z" | "Z" if mod_key && e.modifiers.shift => {
                  empty_ime_sink(&st_key, sink_value);
                  br_key.redo();
                }
                "a" | "A" if mod_key => {
                  empty_ime_sink(&st_key, sink_value);
                  br_key.select_all();
                }
                _ => {}
              }
            }),
        )
        .child(
          list(
            move || {
              structure_rev.get();
              br_count.block_len()
            },
            move |at| render_virtual_block_row(block_env.clone(), at),
          )
          .keys(move || {
            structure_rev.get();
            br_keys.session_block_keys()
          })
          .smooth_wheel(true)
          .wheel_line_height(px(EDITOR_WHEEL_LINE_HEIGHT_PX))
          .estimated_item_size(px(44.0))
          .footer({
            let br_a = br_append;
            let pfx_a = pfx_append;
            button()
              .test_id(&format!("{pfx_a}-bottom-append-zone"))
              .w_full()
              .h(px(120.0))
              .on_press(move || {
                let last = br_a.block_len().saturating_sub(1);
                let end_off = br_a.block_at(last).map(|b| utf16_len(&b.text)).unwrap_or(0);
                br_a.set_selection(DocSelection::caret(last, end_off));
                br_a.request_focus();
              })
          })
          .w_full()
          .h_full(),
        ),
    )
}
