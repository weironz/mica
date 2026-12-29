//! Prose block renderer (paragraph, heading, list, todo, quote, callout).

use super::*;
use crate::i18n::{text, ui};

// ── 1. Prose Blocks (paragraph / heading / lists / todo / single-layer quote) ─

pub(super) fn render_prose_block_view(
  env: &BlockRenderEnv,
  at: Position,
  block: EditorBlock,
) -> impl IntoElement {
  let dark_mode = env.dark_mode;
  let bridge = env.bridge.clone();
  let layouts = env.layouts.clone();
  let block_id = block.id.clone();
  let kind = block.kind.clone();
  let init_idx = live_index(at);
  let indent = block
    .data
    .get("indent")
    .and_then(Value::as_u64)
    .unwrap_or(0)
    .min(8) as f32;
  let heading_level = if kind == "heading" {
    block
      .data
      .get("level")
      .and_then(Value::as_u64)
      .unwrap_or(1)
      .clamp(1, 6)
  } else {
    0
  };
  let callout = if kind == "quote" {
    block
      .data
      .get("alert")
      .and_then(Value::as_str)
      .and_then(CalloutKind::from_attr)
  } else {
    None
  };
  let todo_checked = block
    .data
    .get("checked")
    .and_then(Value::as_bool)
    .unwrap_or(false);

  let (base_px, font_family, body_lh, para_spacing) =
    use_context::<crate::mica_theme::UiAppearance>()
      .map(|a| {
        (
          a.editor_font_px.get() as f32 * a.editor_zoom_factor(),
          a.editor_font_family.get(),
          a.editor_line_height.get(),
          a.editor_paragraph_spacing.get(),
        )
      })
      .unwrap_or((16.0, "", 1.65, 1.0));
  let theme_fonts;
  let font_family = if font_family == "theme" {
    theme_fonts = crate::extension_themes::font_stack(kind == "heading");
    theme_fonts.as_str()
  } else if font_family == "monospace" {
    crate::mica_theme::CODE_MONO_FONT_FAMILY
  } else {
    font_family
  };
  let (font_px, line_h, weight_num, css_font) =
    block_typography_with_line_height(&kind, heading_level, base_px, font_family, body_lh);
  let font_weight = match weight_num {
    600..=900 => FontWeight::SEMIBOLD,
    500..=599 => FontWeight::MEDIUM,
    _ => FontWeight::NORMAL,
  };

  let spacing = para_spacing.clamp(0.5, 2.0);
  let (base_mt, base_mb) = match kind.as_str() {
    "heading" => match heading_level {
      1 => (18.0, 6.0),
      2 => (14.0, 4.0),
      3 => (10.0, 4.0),
      _ => (8.0, 2.0),
    },
    "quote" => (6.0, 6.0),
    "bulleted_list" | "numbered_list" | "todo" => (2.0, 2.0),
    _ => (3.0, 4.0),
  };
  let (raw_mt, mb) = ((base_mt * spacing).round(), (base_mb * spacing).round());

  let marks = block_marks(&block);
  let text_str = block.text.clone();
  let is_muted_ink =
    (kind == "quote" && callout.is_none()) || (kind == "heading" && heading_level == 6);
  let has_math_mark = marks.iter().any(|m| m.kind == "math" && m.end > m.start);
  let text_ref = element_ref();
  {
    let mut cache = layouts.borrow_mut();
    cache.register_text_ref(&block_id, text_ref);
    cache.update_typography(&block_id, &css_font, line_h);
    if !has_math_mark {
      cache.clear_inline_math(&block_id);
    }
  }

  // Text container with exact `EventKind::TextLayout` + scoped selection/caret overlay
  let text_box = {
    let layouts_l = layouts.clone();
    let layouts_f = layouts.clone();
    let layouts_sel = layouts.clone();
    let layouts_click = layouts.clone();
    let layouts_move = layouts.clone();
    let bid_l = block_id.clone();
    let bid_f = block_id.clone();
    let bid_sel = block_id.clone();
    let bid_click = block_id.clone();
    let bid_move = block_id.clone();
    let font_l = css_font.clone();
    let font_sel = css_font.clone();
    let font_click = css_font.clone();
    let font_move = css_font.clone();
    let text_click = text_str.clone();
    let text_spans = text_str.clone();
    let br_click = bridge.clone();
    let br_move = bridge.clone();
    let br_sel = bridge.clone();
    let br_find = bridge.clone();
    let preedit_overlay_sig = bridge.ime_preedit_signal();
    let drag_anchor_d = env.drag_anchor;
    let title_drag_anchor = env.title_drag_anchor;
    let drag_anchor_m = env.drag_anchor;
    let last_click = env.last_click;
    let focused_code = env.focused_code_block;
    let focused_cell = env.focused_table_cell;
    let table_sel = env.table_selection;
    let table_drag = env.table_drag_anchor;
    let marquee_sel_click = env.marquee_selected;
    let blank_marquee_ready = env.body_blank_marquee_ready;
    let marquee_origin_page = env.marquee_origin_page;
    let editor_focused = env.editor_focused;
    let caret_blink_on = env.caret_blink_on;
    let sink_clear_rev = env.sink_clear_rev;
    let inline_math_edit = env.inline_math_edit;
    let inner_drag_hit_m = env.inner_drag_hit.clone();
    let last_ptr_touch_down = env.last_pointer_is_touch;
    let last_ptr_touch_lp = env.last_pointer_is_touch;
    let touch_sel_down = env.touch_selection_active;
    let touch_sel_lp = env.touch_selection_active;
    let touch_lp_drag = env.touch_long_press_drag.clone();
    let tap_tracker_down = env.touch_tap_tracker.clone();
    let layouts_lp = layouts.clone();
    let bid_lp = block_id.clone();
    let font_lp = css_font.clone();
    let text_lp = text_str.clone();
    let br_lp = bridge.clone();
    let drag_anchor_lp = env.drag_anchor;
    let focused_code_lp = env.focused_code_block;
    let focused_cell_lp = env.focused_table_cell;
    let table_sel_lp = env.table_selection;
    let table_drag_lp = env.table_drag_anchor;
    let marquee_sel_lp = env.marquee_selected;
    let blank_marquee_lp = env.body_blank_marquee_ready;
    let marquee_origin_lp = env.marquee_origin_page;
    let marks_click = marks.clone();
    let marks_move = marks.clone();
    let marks_spans = marks.clone();
    let local_preedit = computed(move || {
      if !editor_focused.get() {
        return None;
      }
      let idx = at.index();
      preedit_overlay_sig
        .get()
        .and_then(|(bi, off, comp)| (bi == idx && !comp.is_empty()).then_some((off, comp)))
    });
    let has_links = marks.iter().any(|m| m.kind == "link" && m.end > m.start);
    let open_page_cb = use_context::<OpenMicaPageCallback>();
    let hovering_link = signal(false);
    let pending_link_click: Rc<RefCell<Option<(String, f32, f32)>>> = Rc::new(RefCell::new(None));
    let pending_link_down = pending_link_click.clone();
    let pending_link_move = pending_link_click.clone();
    let pending_link_press = pending_link_click;
    let pending_touch_tap: Rc<RefCell<Option<crate::touch_selection::PendingTouchTap>>> =
      Rc::new(RefCell::new(None));
    let pending_touch_down = pending_touch_tap.clone();
    let pending_touch_lp = pending_touch_tap.clone();
    let pending_touch_press = pending_touch_tap;
    let br_link_press = bridge.clone();
    let br_touch_press = bridge.clone();
    let layouts_touch_press = layouts.clone();
    let bid_touch_press = block_id.clone();
    let text_touch_press = text_str.clone();
    let marks_touch_press = marks.clone();
    let font_touch_press = css_font.clone();
    let tap_tracker_press = env.touch_tap_tracker.clone();
    let touch_sel_press = env.touch_selection_active;
    let open_page_touch_press = open_page_cb.clone();
    let layout_rev = signal(0u64);
    let kind_color = kind.clone();
    let measure: TextMeasureFn = Rc::new(text_measurer());
    let measure_peer = measure.clone();
    let measure_sel = measure.clone();
    let measure_click = measure.clone();
    let measure_lp = measure.clone();
    let measure_touch_press = measure.clone();
    let measure_move = measure;

    let hit_page_w = env.page_width;
    let sel_text = text_str.clone();
    let peer_text = text_str.clone();
    let peer_block = block_id.clone();
    let peer_layouts = layouts.clone();
    let peer_font = css_font.clone();
    let peer_page_w = env.page_width;
    let sel_page_w = env.page_width;
    let text_move = text_str.clone();
    let hit_offset = move |layouts_ref: &Rc<RefCell<VisibleLayoutCache>>,
                           bid: &str,
                           block_text: &str,
                           font: &str,
                           meas: &TextMeasureFn,
                           lx: f32,
                           ly: f32|
          -> u32 {
      let cache = layouts_ref.borrow();
      if let Some(off) = cache.hit_offset_from_geom(bid, block_text, lx, ly) {
        return off;
      }
      let eff = hit_page_w.get_untracked();
      let fallback_w = if crate::page_width::is_full_width(eff) {
        820.0
      } else {
        (eff - 48.0).max(200.0)
      };
      let lines = resolve_lines_for_block(
        cache.blocks.get(bid),
        block_text,
        fallback_w,
        font,
        line_h,
        &|f, t| meas(f, t),
      );
      offset_at_point(&lines, lx, ly, font, &|f, t| meas(f, t))
    };
    let hit_link = move |layouts_ref: &Rc<RefCell<VisibleLayoutCache>>,
                         bid: &str,
                         block_text: &str,
                         block_marks: &[EditorMark],
                         font: &str,
                         meas: &TextMeasureFn,
                         lx: f32,
                         ly: f32|
          -> Option<String> {
      let cache = layouts_ref.borrow();
      if let Some(hit) = cache.hit_link_from_geom(bid, block_text, block_marks, lx, ly, line_h) {
        return hit;
      }
      let eff = hit_page_w.get_untracked();
      let fallback_w = if crate::page_width::is_full_width(eff) {
        820.0
      } else {
        (eff - 48.0).max(200.0)
      };
      let lines = resolve_lines_for_block(
        cache.blocks.get(bid),
        block_text,
        fallback_w,
        font,
        line_h,
        &|f, t| meas(f, t),
      );
      hit_link_in_lines(
        &lines,
        block_text,
        block_marks,
        lx,
        ly,
        font,
        line_h,
        &|f, t| meas(f, t),
      )
    };

    view()
      .element_ref(&text_ref)
      .test_id(&format!("block-text-{init_idx}"))
      // Keep the hidden IME proxy input focused across Web's trailing
      // `mousedown` (NSH #3846 blurs active `.nsh-field` on primary mousedown
      // unless an ancestor sets `focusable(false)`).
      .focusable(false)
      .flex_1()
      .min_w(px(0.0))
      .min_h(px(line_h))
      .relative()
      .cursor(Cursor::Text)
      .style_when(hovering_link, |s| s.cursor(Cursor::Pointer))
      .on_layout(move |b: &Bounds<Points>| {
        if layouts_f.borrow_mut().update_text_frame(&bid_f, *b) {
          layout_rev.update(|v| *v = v.wrapping_add(1));
        }
      })
      .on_press_down(move |e: &PressEvent| {
        *pending_link_down.borrow_mut() = None;
        *pending_touch_down.borrow_mut() = None;

        // Touch/pen: defer caret placement and IME `request_focus()` until clean
        // release (`on_press`) so finger-down to scroll a long document never
        // pops up the mobile soft keyboard.
        let is_touch = last_ptr_touch_down.get_untracked();
        if is_touch {
          *pending_touch_down.borrow_mut() = Some(crate::touch_selection::PendingTouchTap {
            local_x: e.position.x.0,
            local_y: e.position.y.0,
            page_x: e.page_position.x.0,
            page_y: e.page_position.y.0,
            alt: e.modifiers.alt,
          });
          return;
        }

        focused_code.set(None);
        focused_cell.set(None);
        table_sel.set(None);
        table_drag.set(None);
        marquee_sel_click.set(None);
        sink_clear_rev.update(|v| *v = v.wrapping_add(1));

        // Pressing inside any prose row always performs normal text/line
        // selection (never hijacked into a block marquee box — marquee is
        // reserved for the left/right margins and bottom blank area).
        blank_marquee_ready.set(false);
        marquee_origin_page.set(None);

        let off = hit_offset(
          &layouts_click,
          &bid_click,
          &text_click,
          &font_click,
          &measure_click,
          e.position.x.0,
          e.position.y.0,
        );
        tap_tracker_down.borrow_mut().reset();
        let click_count = e.clicks.clamp(1, 3);
        let _ = last_click;
        let idx = live_index(at);

        if click_count == 3 {
          inline_math_edit.set(None);
          let end_u16 = utf16_len(&text_click);
          let sel =
            DocSelection::from_positions(DocPosition::new(idx, 0), DocPosition::new(idx, end_u16));
          drag_anchor_d.set(Some(sel.anchor_pos()));
          touch_sel_down.set(false);
          br_click.set_selection(sel);
        } else if click_count == 2 {
          inline_math_edit.set(None);
          let (ws, we) = crate::touch_selection::touch_word_bounds(&text_click, off);
          let sel =
            DocSelection::from_positions(DocPosition::new(idx, ws), DocPosition::new(idx, we));
          drag_anchor_d.set(Some(sel.anchor_pos()));
          touch_sel_down.set(false);
          br_click.set_selection(sel);
        } else {
          // Arm link navigation on a clean single click (Alt+Click places caret
          // inside the link for typing without opening; dragging cancels it).
          if has_links
            && !e.modifiers.alt
            && let Some(href) = hit_link(
              &layouts_click,
              &bid_click,
              &text_click,
              &marks_click,
              &font_click,
              &measure_click,
              e.position.x.0,
              e.position.y.0,
            )
          {
            *pending_link_down.borrow_mut() =
              Some((href, e.page_position.x.0, e.page_position.y.0));
          }
          let hit_math = layouts_click.borrow().inline_math_hit_entry(
            &bid_click,
            e.position.x.0,
            e.position.y.0,
          );
          let mut caret_off = off;
          if let Some(entry) = hit_math {
            inline_math_edit.set(Some(crate::editor_positioning::InlineMathEdit {
              block_index: idx,
              start: entry.model_start,
              end: entry.model_end,
              draft: utf16_slice(&text_click, entry.model_start, entry.model_end).to_owned(),
            }));
            caret_off = entry.model_end;
          } else if let Some(m) = marks_click.iter().find(|m| {
            m.kind == "math"
              && m.end > m.start
              && !layouts_click
                .borrow()
                .inline_math_is_rendered(&bid_click, m.start, m.end)
              && ((off > m.start && off < m.end) || (m.end - m.start == 1 && off == m.start))
          }) {
            inline_math_edit.set(Some(crate::editor_positioning::InlineMathEdit {
              block_index: idx,
              start: m.start,
              end: m.end,
              draft: utf16_slice(&text_click, m.start, m.end).to_owned(),
            }));
          } else {
            inline_math_edit.set(None);
          }
          let pos = DocPosition::new(idx, caret_off);
          drag_anchor_d.set(Some(pos));
          touch_sel_down.set(false);
          br_click.set_selection(DocSelection::caret(idx, caret_off));
        }
        br_click.request_focus();
      })
      .on_press(move |e: &PressEvent| {
        if let Some(tap) = pending_touch_press.borrow_mut().take() {
          focused_code.set(None);
          focused_cell.set(None);
          table_sel.set(None);
          table_drag.set(None);
          marquee_sel_click.set(None);
          sink_clear_rev.update(|v| *v = v.wrapping_add(1));
          blank_marquee_ready.set(false);
          marquee_origin_page.set(None);
          drag_anchor_d.set(None);

          let off = hit_offset(
            &layouts_touch_press,
            &bid_touch_press,
            &text_touch_press,
            &font_touch_press,
            &measure_touch_press,
            tap.local_x,
            tap.local_y,
          );
          let click_count = tap_tracker_press.borrow_mut().bump(
            tap.page_x,
            tap.page_y,
            crate::touch_selection::now_ms(),
          );
          let idx = live_index(at);
          let mut opened_link = false;

          if click_count == 3 {
            inline_math_edit.set(None);
            let end_u16 = utf16_len(&text_touch_press);
            let sel = DocSelection::from_positions(
              DocPosition::new(idx, 0),
              DocPosition::new(idx, end_u16),
            );
            touch_sel_press.set(!sel.is_collapsed());
            br_touch_press.set_selection(sel);
          } else if click_count == 2 {
            inline_math_edit.set(None);
            let (ws, we) = crate::touch_selection::touch_word_bounds(&text_touch_press, off);
            let sel =
              DocSelection::from_positions(DocPosition::new(idx, ws), DocPosition::new(idx, we));
            touch_sel_press.set(!sel.is_collapsed());
            br_touch_press.set_selection(sel);
          } else {
            if has_links
              && !tap.alt
              && let Some(href) = hit_link(
                &layouts_touch_press,
                &bid_touch_press,
                &text_touch_press,
                &marks_touch_press,
                &font_touch_press,
                &measure_touch_press,
                tap.local_x,
                tap.local_y,
              )
            {
              opened_link = open_editor_link(&href, open_page_touch_press.as_ref());
            }
            if !opened_link {
              let hit_math = layouts_touch_press.borrow().inline_math_hit_entry(
                &bid_touch_press,
                tap.local_x,
                tap.local_y,
              );
              let mut caret_off = off;
              if let Some(entry) = hit_math {
                inline_math_edit.set(Some(crate::editor_positioning::InlineMathEdit {
                  block_index: idx,
                  start: entry.model_start,
                  end: entry.model_end,
                  draft: utf16_slice(&text_touch_press, entry.model_start, entry.model_end)
                    .to_owned(),
                }));
                caret_off = entry.model_end;
              } else if let Some(m) = marks_touch_press.iter().find(|m| {
                m.kind == "math"
                  && m.end > m.start
                  && !layouts_touch_press.borrow().inline_math_is_rendered(
                    &bid_touch_press,
                    m.start,
                    m.end,
                  )
                  && ((off > m.start && off < m.end) || (m.end - m.start == 1 && off == m.start))
              }) {
                inline_math_edit.set(Some(crate::editor_positioning::InlineMathEdit {
                  block_index: idx,
                  start: m.start,
                  end: m.end,
                  draft: utf16_slice(&text_touch_press, m.start, m.end).to_owned(),
                }));
              } else {
                inline_math_edit.set(None);
              }
              touch_sel_press.set(false);
              br_touch_press.set_selection(DocSelection::caret(idx, caret_off));
            }
          }
          if crate::touch_selection::should_focus_keyboard_after_touch(
            click_count,
            opened_link,
            br_touch_press.reading_mode().get_untracked(),
            (tap.page_x, tap.page_y),
            (f32::from(e.page_position.x), f32::from(e.page_position.y)),
          ) {
            br_touch_press.request_focus();
          }
          return;
        }

        let Some((href, _, _)) = pending_link_press.borrow_mut().take() else {
          return;
        };
        if br_link_press.selection().is_none_or(|s| s.is_collapsed()) {
          open_editor_link(&href, open_page_cb.as_ref());
        }
      })
      .on_long_press(move |e: &PressEvent| {
        *pending_touch_lp.borrow_mut() = None;
        // Mobile / touch long-press selects a 1-2 char CJK word or full Latin word
        // and raises teardrop drag handles (never hijacking desktop mouse drag-select).
        if !last_ptr_touch_lp.get_untracked() {
          return;
        }
        focused_code_lp.set(None);
        focused_cell_lp.set(None);
        table_sel_lp.set(None);
        table_drag_lp.set(None);
        marquee_sel_lp.set(None);
        blank_marquee_lp.set(false);
        marquee_origin_lp.set(None);
        drag_anchor_lp.set(None);

        let off = hit_offset(
          &layouts_lp,
          &bid_lp,
          &text_lp,
          &font_lp,
          &measure_lp,
          e.position.x.0,
          e.position.y.0,
        );
        let idx = live_index(at);
        let (ws, we) = crate::touch_selection::touch_word_bounds(&text_lp, off);
        if we > ws {
          let ws_pos = DocPosition::new(idx, ws);
          let we_pos = DocPosition::new(idx, we);
          let sel = DocSelection::from_positions(ws_pos, we_pos);
          touch_sel_lp.set(true);
          br_lp.set_selection(sel);
          touch_lp_drag.arm(ws_pos, we_pos, (0.0, 0.0));
        }
      })
      .on_mouse_move(move |e: &MouseEvent| {
        if e.pressed_button != Some(MouseButton::Left) {
          if (has_links || has_math_mark) && e.pressed_button.is_none() {
            let over_link = has_links
              && hit_link(
                &layouts_move,
                &bid_move,
                &text_move,
                &marks_move,
                &font_move,
                &measure_move,
                e.position.x.0,
                e.position.y.0,
              )
              .is_some();
            let over_math = has_math_mark
              && layouts_move
                .borrow()
                .inline_math_hit_entry(&bid_move, e.position.x.0, e.position.y.0)
                .is_some();
            let over = over_link || over_math;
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
        if blank_marquee_ready.get_untracked() {
          return;
        }
        let Some(anchor) = drag_anchor_m.get_untracked() else {
          return;
        };
        inner_drag_hit_m.set(Some((e.page_position.x.0, e.page_position.y.0)));
        let idx = live_index(at);
        let off = hit_offset(
          &layouts_move,
          &bid_move,
          &text_move,
          &font_move,
          &measure_move,
          e.position.x.0,
          e.position.y.0,
        );
        let next = DocSelection::from_positions(anchor, DocPosition::new(idx, off));
        crate::page_title_selection::drag_into_body(&br_move, title_drag_anchor, next);
      })
      .on_mouse_leave(move |_: &MouseEvent| {
        if hovering_link.get_untracked() {
          hovering_link.set(false);
        }
      })
      // 1. Scoped selection highlight & primary caret layer (NEVER rebuilds text spans!
      // Memoized `local_overlay` short-circuits all ~25 non-active visible rows to `None`.)
      .child({
        let br_ov_sel = br_sel.clone();
        let br_ov_find = br_find.clone();
        let marquee_sel_ov = env.marquee_selected;
        let local_overlay = computed(move || {
          let idx = at.index();
          let in_marquee = marquee_sel_ov
            .get()
            .is_some_and(|(lo, hi)| idx >= lo && idx <= hi);
          let sel_relevant = if in_marquee {
            // Suppress inline text highlight when the row's full-width block
            // selection pill is active so the two layers never double-paint.
            None
          } else {
            br_ov_sel.selection_signal().get().and_then(|sel| {
              let start_p = sel.start_pos();
              let end_p = sel.end_pos();
              let focus_p = sel.focus_pos();
              let has_range = !sel.is_collapsed() && idx >= start_p.node && idx <= end_p.node;
              let has_caret = sel.is_collapsed() && focus_p.node == idx;
              if has_range || has_caret {
                let focused = if has_caret {
                  editor_focused.get()
                } else {
                  false
                };
                let has_preedit = if has_caret && focused {
                  local_preedit.get().is_some()
                } else {
                  false
                };
                if has_range || focused {
                  Some((sel, focused, has_preedit))
                } else {
                  None
                }
              } else {
                None
              }
            })
          };
          let find_all = br_ov_find.find_matches_signal().get();
          let has_find = find_all.iter().any(|fm| fm.block_index == idx);
          let find_active = if has_find {
            br_ov_find.find_active_idx_signal().get()
          } else {
            0
          };
          if sel_relevant.is_none() && !has_find {
            None
          } else {
            Some((
              idx,
              layout_rev.get(),
              dark_mode.get(),
              sel_relevant,
              has_find,
              find_active,
            ))
          }
        });
        dynamic(move || {
          let Some((idx, _lrev, dark, sel_relevant, has_find, find_active)) = local_overlay.get()
          else {
            return view()
              .absolute()
              .inset_0()
              .pointer_events(PointerEvents::None);
          };
          let p = palette(dark);
          let cache = layouts_sel.borrow();
          let eff = sel_page_w.get_untracked();
          let fallback_w = if crate::page_width::is_full_width(eff) {
            820.0
          } else {
            (eff - 48.0).max(200.0)
          };
          let lines = cache.resolve_lines_cached(
            &bid_sel,
            &sel_text,
            fallback_w,
            &font_sel,
            line_h,
            &|f, t| measure_sel(f, t),
          );
          let lines: &[nsh_core::TextLine] = &lines;

          let mut layer = view()
            .absolute()
            .inset_0()
            .pointer_events(PointerEvents::None);

          // Find match highlights in this block
          if has_find {
            let find_all = br_find.find_matches_signal().get_untracked();
            for (mi, fm) in find_all.iter().enumerate() {
              if fm.block_index != idx {
                continue;
              }
              let bg = if mi == find_active {
                Rgba {
                  r: 0.96,
                  g: 0.62,
                  b: 0.04,
                  a: 0.42,
                }
              } else {
                Rgba {
                  r: 0.98,
                  g: 0.80,
                  b: 0.08,
                  a: 0.28,
                }
              };
              for (rx, ry, rw, rh) in cache
                .selection_rects_from_geom(&bid_sel, &sel_text, fm.start, fm.end, line_h)
                .unwrap_or_else(|| {
                  selection_rects_for_range(lines, fm.start, fm.end, &font_sel, line_h, &|f, t| {
                    measure_sel(f, t)
                  })
                })
              {
                layer = layer.child(
                  view()
                    .absolute()
                    .left(px(rx))
                    .top(px(ry))
                    .w(px(rw))
                    .h(px(rh))
                    .rounded(px(2.0))
                    .bg(bg),
                );
              }
            }
          }

          // Selection range & blinking caret (hidden when unfocused; zero-rebuild blink via reactive bg)
          if let Some((sel, focused, active_preedit)) = sel_relevant {
            let start_p = sel.start_pos();
            let end_p = sel.end_pos();
            let focus_p = sel.focus_pos();
            if !sel.is_collapsed() && idx >= start_p.node && idx <= end_p.node {
              let b_len = br_sel
                .block_at(idx)
                .map(|b| utf16_len(&b.text))
                .unwrap_or(0);
              let s_u16 = if idx == start_p.node {
                start_p.offset
              } else {
                0
              };
              let e_u16 = if idx == end_p.node {
                end_p.offset
              } else {
                b_len.max(1)
              };
              for (rx, ry, rw, rh) in cache
                .selection_rects_from_geom(&bid_sel, &sel_text, s_u16, e_u16, line_h)
                .unwrap_or_else(|| {
                  selection_rects_for_range(lines, s_u16, e_u16, &font_sel, line_h, &|f, t| {
                    measure_sel(f, t)
                  })
                })
              {
                layer = layer.child(
                  view()
                    .test_id("mica-editor-selection-rect")
                    .absolute()
                    .left(px(rx))
                    .top(px(ry + 1.5))
                    .w(px(rw))
                    .h(px((rh - 3.0).max(14.0)))
                    .rounded(px(3.0))
                    .bg(p.selection_bg),
                );
              }
            }
            if sel.is_collapsed() && focus_p.node == idx && focused && !active_preedit {
              let (cx, cy, ch) = cache
                .caret_rect_from_geom(&bid_sel, &sel_text, focus_p.offset, line_h)
                .unwrap_or_else(|| {
                  caret_rect_for_offset(lines, focus_p.offset, &font_sel, line_h, &|f, t| {
                    measure_sel(f, t)
                  })
                });
              layer = layer.child(
                view()
                  .test_id("mica-active-caret")
                  .absolute()
                  .left(px(cx))
                  .top(px(cy + 1.0))
                  .w(px(2.0))
                  .h(px((ch - 2.0).max(14.0)))
                  .rounded(px(1.0))
                  .bg(move || {
                    if caret_blink_on.get() {
                      palette(dark_mode.get()).accent
                    } else {
                      TRANSPARENT_RGBA
                    }
                  }),
              );
            }
          }
          layer
        })
      })
      // 2. Native rich inline spans backed by `Text::on_text_layout` (`TextGeometry`),
      //    so hit-testing, caret rects, and selection rects use exact platform glyph
      //    positions across inline code `.px(3px)`, highlight `.px(2px)`, bold, emoji,
      //    footnotes, inline RaTeX SVG attachments, and inline IME preedit (which flows
      //    inside the line and pushes subsequent text right instead of ghosting over it).
      .child({
        let base_color_kind = kind_color;
        let font_family_owned = font_family.to_owned();
        dynamic(move || {
          let pre = local_preedit.get();
          let has_preedit = pre.is_some();
          let pre_tuple = pre.as_ref().map(|(off, s)| (0usize, *off, s.clone()));
          let pre_off = pre.as_ref().map(|(off, _)| *off);
          let dark_now = dark_mode.get_untracked();
          let runs = build_inline_runs(&text_spans, &marks_spans, pre_tuple.as_ref());
          let mut span_children: Vec<AnyElement> = Vec::with_capacity(runs.len());
          let mut math_entries: Vec<crate::inline_math::InlineMathReplacement> = Vec::new();
          let mut visual_pos = 0u32;
          for run in runs {
            let split_by_preedit = pre_off.is_some_and(|poff| {
              marks_spans.iter().any(|m| {
                m.kind == "math"
                  && poff > m.start
                  && poff < m.end
                  && run.model_start >= m.start
                  && run.model_end <= m.end
              })
            });
            if run.math
              && !run.code
              && !split_by_preedit
              && let Some(el) = crate::inline_math::render_inline_math_attachment(
                &run.text,
                font_px,
                dark_now,
                is_muted_ink,
              )
            {
              math_entries.push(crate::inline_math::InlineMathReplacement {
                model_start: run.model_start,
                model_end: run.model_end,
                visual_pos,
              });
              visual_pos = visual_pos.saturating_add(1);
              span_children.push(el);
            } else {
              visual_pos = visual_pos.saturating_add(utf16_len(&run.text));
              span_children.push(render_inline_span(run, font_px, dark_mode).into_element());
            }
          }
          let math_map = Rc::new(crate::inline_math::InlineMathLayoutMap::new(math_entries));
          let has_rendered_math = !math_map.is_empty();
          let kind_for_color = base_color_kind.clone();
          let mut t = text("")
            .w_full()
            .text_size(px(font_px))
            .line_height(px(line_h))
            .font_weight(font_weight)
            .text_color(move || {
              let p = palette(dark_mode.get());
              if (kind_for_color == "quote" && callout.is_none())
                || (kind_for_color == "heading" && heading_level == 6)
              {
                p.text_muted
              } else {
                p.text_primary
              }
            });
          let layouts_tl = layouts_l.clone();
          let bid_tl = bid_l.clone();
          let font_tl = font_l.clone();
          let math_map_l = has_rendered_math.then(|| math_map.clone());
          let text_geom_src = text_spans.clone();
          t = t.on_text_layout(move |geom: &nsh_core::TextGeometry| {
            // Keep cached model TextGeometry clean while uncommitted IME preedit
            // temporarily stretches the visual run.
            if has_preedit {
              return;
            }
            if layouts_tl.borrow_mut().set_text_geometry(
              &bid_tl,
              &text_geom_src,
              geom.clone(),
              math_map_l.clone(),
              font_tl.clone(),
              line_h,
            ) {
              layout_rev.update(|v| *v = v.wrapping_add(1));
            }
          });

          if !font_family_owned.is_empty() {
            t = t.font_family(font_family_owned.clone());
          }
          if span_children.is_empty() {
            // Keep 1 line height even on blank paragraphs (no placeholder hint text)
            t = t.child(text("\u{200B}"));
          } else {
            for child in span_children {
              t = t.child(child);
            }
          }
          t
        })
      })
      .child(crate::peer_cursors::layer(
        env.presence_users,
        block_id.clone(),
        dark_mode,
        move |offset, _| {
          layout_rev.get();
          let clamped = offset.min(utf16_len(&peer_text));
          let cache = peer_layouts.borrow();
          if let Some(rect) = cache.caret_rect_from_geom(&peer_block, &peer_text, clamped, line_h) {
            return rect;
          }
          let page_w = peer_page_w.get();
          let fallback_w = if crate::page_width::is_full_width(page_w) {
            820.0
          } else {
            (page_w - 48.0).max(200.0)
          };
          let lines = cache.resolve_lines_cached(
            &peer_block,
            &peer_text,
            fallback_w,
            &peer_font,
            line_h,
            &|f, t| measure_peer(f, t),
          );
          caret_rect_for_offset(&lines, clamped, &peer_font, line_h, &|f, t| {
            measure_peer(f, t)
          })
        },
      ))
  };

  // Optional block prefix gutter (bullet dot, ordered number, todo checkbox)
  let row_content: AnyElement = match kind.as_str() {
    "bulleted_list" => {
      let glyph = match (indent as usize) % 3 {
        0 => "•",
        1 => "◦",
        _ => "▪",
      };
      view()
        .w_full()
        .flex_row()
        .items_start()
        .gap(px(8.0))
        .child(
          view()
            .w(px(18.0))
            .h(px(line_h))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .child(
              text(glyph)
                .text_size(px(font_px))
                .text_color(move || palette(dark_mode.get()).text_muted),
            ),
        )
        .child(text_box)
        .into_element()
    }
    "numbered_list" => {
      let br_ord = bridge.clone();
      let struct_rev_ord = bridge.structure_rev_signal();
      view()
        .w_full()
        .flex_row()
        .items_start()
        .gap(px(6.0))
        .child(
          view()
            .min_w(px(22.0))
            .h(px(line_h))
            .flex_shrink_0()
            .items_end()
            .justify_center()
            .child(
              text(move || {
                struct_rev_ord.get();
                format!("{}.", br_ord.visible_ordinal_at(at.index()))
              })
              .text_size(px((font_px - 1.0).max(12.0)))
              .text_color(move || palette(dark_mode.get()).text_muted),
            ),
        )
        .child(text_box)
        .into_element()
    }
    "todo" => {
      let br_todo = bridge.clone();
      view()
        .w_full()
        .flex_row()
        .items_start()
        .gap(px(8.0))
        .child(
          view()
            .h(px(line_h))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .child(
              button()
                .test_id(&format!("todo-checkbox-{init_idx}"))
                .accessibility_label(ui("切换待办完成状态"))
                .w(px(16.0))
                .h(px(16.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(move || {
                  let p = palette(dark_mode.get());
                  if todo_checked {
                    p.accent
                  } else {
                    p.border_strong
                  }
                })
                .bg(move || {
                  let p = palette(dark_mode.get());
                  if todo_checked {
                    p.accent
                  } else {
                    p.surface_base
                  }
                })
                .items_center()
                .justify_center()
                .on_press(move || br_todo.toggle_todo_at(live_index(at)))
                .child(when(
                  move || todo_checked,
                  move || mica_icons::check_icon("#FFFFFF"),
                )),
            ),
        )
        .child(text_box)
        .into_element()
    }
    "quote" => {
      // SINGLE-LAYER quote bar (3px left border + optional GFM callout wash & header).
      // Continuous vertical bar across consecutive `quote` blocks in the same
      // quote group (broken only when `data.qbreak == true` or indent/callout changes).
      let br_q_pt = bridge.clone();
      let br_q_pb = bridge.clone();
      let struct_rev_q = bridge.structure_rev_signal();
      let mut q = view()
        .test_id("node-view-quote")
        .w_full()
        .border_l(px(3.0))
        .border_color(move || {
          let dark = dark_mode.get();
          match callout {
            Some(c) => c.accent(dark).0,
            None => palette(dark).quote_bar,
          }
        })
        .bg(move || {
          let dark = dark_mode.get();
          match callout {
            Some(c) => Rgba {
              a: 0.06,
              ..c.accent(dark).0
            },
            None => TRANSPARENT_RGBA,
          }
        })
        .rounded_r(px(if callout.is_some() { 6.0 } else { 0.0 }))
        .pl(px(14.0))
        .pr(px(if callout.is_some() { 12.0 } else { 0.0 }))
        .pt(move || {
          struct_rev_q.get();
          let (from_prev, _) = quote_edges_at(&br_q_pt, at.index());
          if callout.is_some() {
            px(8.0)
          } else if from_prev {
            px(5.0)
          } else {
            px(2.0)
          }
        })
        .pb(move || {
          struct_rev_q.get();
          let (_, to_next) = quote_edges_at(&br_q_pb, at.index());
          if to_next {
            px(5.0)
          } else if callout.is_some() {
            px(8.0)
          } else {
            px(2.0)
          }
        });

      if let Some(c) = callout {
        q = q.child(
          view()
            .test_id("quote-callout-header")
            .w_full()
            .h(px(22.0))
            .mb(px(4.0))
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(dynamic(move || {
              let (_, hex) = c.accent(dark_mode.get());
              match c {
                CalloutKind::Note => mica_icons::info_icon(hex),
                CalloutKind::Tip => icon_lightbulb(hex),
                CalloutKind::Important => icon_important_badge(hex),
                CalloutKind::Warning => icon_warning_triangle(hex),
                CalloutKind::Caution => icon_caution_octagon(hex),
              }
            }))
            .child(
              text(c.label())
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || c.accent(dark_mode.get()).0),
            ),
        );
      }
      q.child(text_box).into_element()
    }
    _ => text_box.into_element(),
  };

  let layouts_row = layouts;
  let bid_row = block_id;
  let is_quote_row = kind == "quote";
  let br_mt = bridge.clone();
  let br_mb = bridge.clone();
  let struct_rev_m = bridge.structure_rev_signal();
  view()
    .test_id(&format!("block-row-{init_idx}"))
    .w_full()
    .mt(move || {
      let idx = at.index();
      if idx == 0 {
        return px(2.0);
      }
      if is_quote_row {
        struct_rev_m.get();
        let (from_prev, _) = quote_edges_at(&br_mt, idx);
        return px(if from_prev { 0.0 } else { raw_mt });
      }
      px(raw_mt)
    })
    .mb(move || {
      if is_quote_row {
        struct_rev_m.get();
        let (_, to_next) = quote_edges_at(&br_mb, at.index());
        return px(if to_next { 0.0 } else { mb });
      }
      px(mb)
    })
    .pl(px(indent * 24.0))
    .on_layout(move |b: &Bounds<Points>| {
      layouts_row.borrow_mut().update_row_frame(&bid_row, *b);
    })
    .child(row_content)
}
