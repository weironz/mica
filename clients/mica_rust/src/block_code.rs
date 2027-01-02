//! Code block view: warm-gray surface, hover toolbar, top-level overlay
//! language/AI/more pickers, lazy `nsh_base::editor()` focus mounting, and
//! incremental syntax highlighting.

use crate::i18n::{t, text, tf, ui};
use std::{cell::RefCell, rc::Rc, time::Duration};

use mica_editor::{DocPosition, DocSelection, utf16::utf16_len};
use nsh_base::{ScrollbarMode, button, input, scrollbar};
use nsh_core::{
  SubmitBehavior,
  color::Rgba,
  element::{
    Align, ElementRef, OverlayPosition, Placement, element_ref, overlay, scroll, text_measurer,
  },
  geometry::{Axis, Bounds, Length, Point, Points, px, relative},
  prelude::*,
};
use serde_json::Value;

use crate::{
  block_views::{
    BlockRenderEnv, CodeAiAction, CodeAiCallback, TRANSPARENT_RGBA, TextMeasureFn, copy_with_reset,
    live_index, mini_chip,
  },
  mica_icons,
  mica_theme::palette,
  text_geometry::{
    VisibleLayoutCache, caret_rect_for_offset, offset_at_point, selection_rects_for_range,
  },
};

// ── 2. Code Block (Lazy Editor + `min_rows(1)` + Top-Level `overlay()` Menus) ─

#[derive(Clone, Copy, Debug)]
struct CodeLanguageOption {
  id: &'static str,
  label: &'static str,
  aliases: &'static [&'static str],
}

const CODE_LANGUAGES: &[CodeLanguageOption] = &[
  CodeLanguageOption {
    id: "plain",
    label: "纯文本",
    aliases: &["plaintext", "text", "txt"],
  },
  CodeLanguageOption {
    id: "bash",
    label: "Bash",
    aliases: &[],
  },
  CodeLanguageOption {
    id: "batch",
    label: "Batch",
    aliases: &["bat", "cmd", "dos"],
  },
  CodeLanguageOption {
    id: "c",
    label: "C",
    aliases: &[],
  },
  CodeLanguageOption {
    id: "cmake",
    label: "CMake",
    aliases: &[],
  },
  CodeLanguageOption {
    id: "cpp",
    label: "C++",
    aliases: &["cxx", "cc", "hpp"],
  },
  CodeLanguageOption {
    id: "cuda",
    label: "CUDA",
    aliases: &["cu", "cuh"],
  },
  CodeLanguageOption {
    id: "csharp",
    label: "C#",
    aliases: &["cs", "dotnet"],
  },
  CodeLanguageOption {
    id: "css",
    label: "CSS",
    aliases: &[],
  },
  CodeLanguageOption {
    id: "csv",
    label: "CSV / TSV",
    aliases: &["tsv"],
  },
  CodeLanguageOption {
    id: "dart",
    label: "Dart",
    aliases: &[],
  },
  CodeLanguageOption {
    id: "diff",
    label: "Diff",
    aliases: &["patch"],
  },
  CodeLanguageOption {
    id: "dockerfile",
    label: "Dockerfile",
    aliases: &["docker"],
  },
  CodeLanguageOption {
    id: "elixir",
    label: "Elixir",
    aliases: &["ex", "exs"],
  },
  CodeLanguageOption {
    id: "env",
    label: "Env (.env)",
    aliases: &["dotenv"],
  },
  CodeLanguageOption {
    id: "go",
    label: "Go",
    aliases: &["golang"],
  },
  CodeLanguageOption {
    id: "graphql",
    label: "GraphQL",
    aliases: &["gql"],
  },
  CodeLanguageOption {
    id: "groovy",
    label: "Groovy",
    aliases: &["gradle"],
  },
  CodeLanguageOption {
    id: "haskell",
    label: "Haskell",
    aliases: &["hs", "lhs"],
  },
  CodeLanguageOption {
    id: "hcl",
    label: "Terraform (HCL)",
    aliases: &["tf", "terraform", "tfvars", "opentofu"],
  },
  CodeLanguageOption {
    id: "html",
    label: "HTML",
    aliases: &["htm", "vue", "svelte"],
  },
  CodeLanguageOption {
    id: "http",
    label: "HTTP",
    aliases: &["https", "rest"],
  },
  CodeLanguageOption {
    id: "ini",
    label: "INI",
    aliases: &["conf", "cfg", "systemd", "service", "unit", "properties"],
  },
  CodeLanguageOption {
    id: "java",
    label: "Java",
    aliases: &[],
  },
  CodeLanguageOption {
    id: "javascript",
    label: "JavaScript",
    aliases: &["js", "jsx", "mjs", "cjs"],
  },
  CodeLanguageOption {
    id: "json",
    label: "JSON",
    aliases: &["jsonc"],
  },
  CodeLanguageOption {
    id: "kotlin",
    label: "Kotlin",
    aliases: &["kt", "kts"],
  },
  CodeLanguageOption {
    id: "latex",
    label: "LaTeX",
    aliases: &["tex"],
  },
  CodeLanguageOption {
    id: "log",
    label: "Log (日志)",
    aliases: &["syslog", "dmesg", "journal", "journalctl", "logs"],
  },
  CodeLanguageOption {
    id: "lua",
    label: "Lua",
    aliases: &[],
  },
  CodeLanguageOption {
    id: "makefile",
    label: "Makefile",
    aliases: &["make", "mk"],
  },
  CodeLanguageOption {
    id: "markdown",
    label: "Markdown",
    aliases: &["md"],
  },
  CodeLanguageOption {
    id: "mermaid",
    label: "Mermaid",
    aliases: &[],
  },
  CodeLanguageOption {
    id: "mica-board",
    label: "Mica Board",
    aliases: &["board", "whiteboard"],
  },
  CodeLanguageOption {
    id: "nginx",
    label: "Nginx",
    aliases: &[],
  },
  CodeLanguageOption {
    id: "nix",
    label: "Nix",
    aliases: &[],
  },
  CodeLanguageOption {
    id: "objective-c",
    label: "Objective-C",
    aliases: &["objc", "mm"],
  },
  CodeLanguageOption {
    id: "perl",
    label: "Perl",
    aliases: &["pl", "pm"],
  },
  CodeLanguageOption {
    id: "php",
    label: "PHP",
    aliases: &[],
  },
  CodeLanguageOption {
    id: "powershell",
    label: "PowerShell",
    aliases: &["ps1", "pwsh"],
  },
  CodeLanguageOption {
    id: "promql",
    label: "PromQL",
    aliases: &["prometheus"],
  },
  CodeLanguageOption {
    id: "protobuf",
    label: "Protobuf",
    aliases: &["proto", "proto3"],
  },
  CodeLanguageOption {
    id: "python",
    label: "Python",
    aliases: &["py"],
  },
  CodeLanguageOption {
    id: "r",
    label: "R",
    aliases: &["rlang"],
  },
  CodeLanguageOption {
    id: "ruby",
    label: "Ruby",
    aliases: &["rb"],
  },
  CodeLanguageOption {
    id: "rust",
    label: "Rust",
    aliases: &["rs"],
  },
  CodeLanguageOption {
    id: "scala",
    label: "Scala",
    aliases: &[],
  },
  CodeLanguageOption {
    id: "scss",
    label: "SCSS / Less",
    aliases: &["sass", "less"],
  },
  CodeLanguageOption {
    id: "shell",
    label: "Shell",
    aliases: &["sh", "zsh"],
  },
  CodeLanguageOption {
    id: "sql",
    label: "SQL",
    aliases: &[],
  },
  CodeLanguageOption {
    id: "swift",
    label: "Swift",
    aliases: &[],
  },
  CodeLanguageOption {
    id: "toml",
    label: "TOML",
    aliases: &[],
  },
  CodeLanguageOption {
    id: "typescript",
    label: "TypeScript",
    aliases: &["ts", "tsx"],
  },
  CodeLanguageOption {
    id: "xml",
    label: "XML",
    aliases: &["svg"],
  },
  CodeLanguageOption {
    id: "yaml",
    label: "YAML",
    aliases: &["yml"],
  },
  CodeLanguageOption {
    id: "zig",
    label: "Zig",
    aliases: &[],
  },
];

fn code_language_matches_query(opt: &CodeLanguageOption, query_lower: &str) -> bool {
  if query_lower.is_empty() {
    return true;
  }
  opt.id.contains(query_lower)
    || opt.label.to_lowercase().contains(query_lower)
    || opt.aliases.iter().any(|alias| alias.contains(query_lower))
}

fn code_language_is_selected(opt: &CodeLanguageOption, current: &str) -> bool {
  let norm = current.trim().to_ascii_lowercase();
  opt.id == norm || opt.aliases.contains(&norm.as_str())
}

fn code_language_badge_label(raw_badge: &str) -> &str {
  let norm = raw_badge.trim().to_ascii_lowercase();
  if norm.is_empty() || norm == "auto" {
    return t!("纯文本");
  }
  CODE_LANGUAGES
    .iter()
    .find(|opt| opt.id == norm || opt.aliases.contains(&norm.as_str()))
    .map(|opt| t!(opt.label))
    .unwrap_or(raw_badge)
}

/// Resolves `(highlight_lang, toolbar_badge_label)` for a code block:
/// - Explicit user choice (non-empty and not legacy `"auto"`) is preserved verbatim.
/// - Empty / legacy `"auto"` runs `mica_md::highlight::detect_code_language` on a bounded
///   prefix of `source` silently in the background: whenever a concrete language (other
///   than `"plaintext"`) is detected, both syntax highlighting and the badge show that
///   detected language; otherwise fall back to `"plain"` (`纯文本`) so `"auto"` /
///   `"自动识别"` never leaks into the toolbar or language picker.
pub fn resolve_code_block_language_display(raw_lang: &str, source: &str) -> (String, String) {
  let trimmed = raw_lang.trim();
  if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("auto") {
    return (trimmed.to_string(), trimmed.to_string());
  }
  let sample = if source.len() > 4096 {
    let mut cut = 4096;
    while cut > 0 && !source.is_char_boundary(cut) {
      cut -= 1;
    }
    &source[..cut]
  } else {
    source
  };
  let detected = mica_md::highlight::detect_code_language(sample);
  if !detected.is_empty() && detected != "plaintext" {
    (detected.clone(), detected)
  } else {
    ("plaintext".to_string(), "plain".to_string())
  }
}

pub(crate) fn render_code_block_view(
  env: &BlockRenderEnv,
  at: Position,
  block_id: String,
  rev_sig: Signal<u64>,
) -> impl IntoElement {
  let dark_mode = env.dark_mode;
  let bridge = env.bridge.clone();
  let reading_mode = bridge.reading_mode();
  let layouts = env.layouts.clone();
  let focused_code = env.focused_code_block;
  let title_drag_anchor = env.title_drag_anchor;
  let drag_anchor = env.drag_anchor;
  let marquee_selected = env.marquee_selected;
  let table_sel = env.table_selection;
  let table_drag = env.table_drag_anchor;
  let focused_cell = env.focused_table_cell;
  let blank_marquee_ready = env.body_blank_marquee_ready;
  let marquee_origin_page = env.marquee_origin_page;
  let editor_focused = env.editor_focused;
  let caret_blink_on = env.caret_blink_on;
  let sink_clear_rev = env.sink_clear_rev;
  let paper_page_top = env.paper_page_top;
  let ai_cb = use_context::<CodeAiCallback>();

  let card_hovered = signal(false);
  let toolbar_hovered = signal(false);
  let hover_active = signal(false);
  let toolbar_clipped_top = signal(false);
  let hover_leave_gen = Rc::new(std::cell::Cell::new(0u64));
  let lang_open = signal(false);
  let lang_query = signal(String::new());
  let lang_search_focused = signal(false);
  let ai_open = signal(false);
  let more_open = signal(false);
  let copied = signal(false);
  let copy_gen = signal(0u64);
  let ai_notice: Signal<Option<String>> = signal(None);
  let ai_notice_gen = signal(0u64);
  let layout_rev = signal(0u64);
  let scroll_viewport_w = signal(0.0_f32);
  let code_content_w = signal(0.0_f32);
  let row_alive = Rc::new(std::cell::Cell::new(true));
  {
    let alive_cleanup = row_alive.clone();
    cleanup(move || alive_cleanup.set(false));
  }
  let schedule_hover_clear = {
    let alive_hover = row_alive.clone();
    let gen_cell = hover_leave_gen.clone();
    Rc::new(move || {
      let tok = gen_cell.get().wrapping_add(1);
      gen_cell.set(tok);
      let alive_chk = alive_hover.clone();
      let gen_chk = gen_cell.clone();
      spawn(async move {
        timer(Duration::from_millis(75)).await;
        if alive_chk.get()
          && gen_chk.get() == tok
          && !card_hovered.get_untracked()
          && !toolbar_hovered.get_untracked()
        {
          let _ = hover_active.try_set(false);
        }
      });
    })
  };
  let alive_editor_layout = row_alive.clone();
  let alive_scroll_layout = row_alive;

  let card_ref: ElementRef = element_ref();
  let lang_btn_ref: ElementRef = element_ref();
  let ai_btn_ref: ElementRef = element_ref();
  let more_btn_ref: ElementRef = element_ref();
  let text_ref = element_ref();
  layouts.borrow_mut().register_text_ref(&block_id, text_ref);

  let br_snap = bridge.clone();
  let bid_snap = block_id.clone();
  let live_block = computed(move || {
    rev_sig.get();
    br_snap.block_by_id(&bid_snap)
  });
  let live_src = computed(move || live_block.get().map(|b| b.text).unwrap_or_default());
  let live_meta = computed(move || {
    live_block
      .get()
      .map(|b| {
        let raw_lang = b
          .data
          .get("language")
          .and_then(Value::as_str)
          .unwrap_or("")
          .trim()
          .to_string();
        let wrap = b.data.get("wrap").and_then(Value::as_bool).unwrap_or(false);
        let line_numbers = b
          .data
          .get("lineNumbers")
          .and_then(Value::as_bool)
          .unwrap_or(false);
        let title = b
          .data
          .get("title")
          .and_then(Value::as_str)
          .unwrap_or("")
          .to_string();
        (raw_lang, wrap, line_numbers, title)
      })
      .unwrap_or_else(|| (String::new(), false, false, String::new()))
  });
  let live_lang = computed(move || {
    let (raw_lang, _, _, _) = live_meta.get();
    let src = live_src.get();
    resolve_code_block_language_display(&raw_lang, &src)
  });
  let live_wrap = computed(move || live_meta.get().1);
  let live_line_numbers = computed(move || live_meta.get().2);
  let live_title = computed(move || live_meta.get().3);

  let title_editing = signal(false);
  crate::focus_return::return_focus_after(move || {
    lang_open.get() || ai_open.get() || more_open.get() || title_editing.get()
  });
  let title_draft = signal(live_title.get_untracked());
  // Local-only fold state for long code blocks (> 6 lines); never mutates Markdown.
  const CODE_COLLAPSE_THRESHOLD_LINES: usize = 6;
  const CODE_COLLAPSED_VISIBLE_LINES: f32 = 4.0;
  let collapsed = signal(false);
  let live_line_count = computed(move || {
    let s = live_src.get();
    if s.is_empty() {
      1
    } else {
      s.bytes().filter(|&b| b == b'\n').count() + 1
    }
  });

  let br_caret_chk = bridge.clone();
  let is_caret_in_block = computed(move || {
    let idx = at.index();
    br_caret_chk
      .selection_signal()
      .get()
      .is_some_and(|s| s.focus_node() == idx)
  });

  let br_lang = bridge.clone();
  let br_wrap = bridge.clone();
  let br_ln = bridge.clone();
  let br_title = bridge.clone();
  let br_del = bridge.clone();

  let (code_font_px, code_line_h) = crate::mica_theme::editor_code_typography();
  let code_font: Rc<str> = format!(
    "{code_font_px}px {}",
    crate::mica_theme::CODE_MONO_FONT_FAMILY
  )
  .into();
  let code_font_hit = code_font.clone();
  let code_font_sel = code_font.clone();
  let code_font_tl = code_font;

  let preceded_by_non_prose =
    crate::atomic_blocks::adjacent_non_prose_signal(bridge.clone(), at, -1);
  let followed_by_non_prose =
    crate::atomic_blocks::adjacent_non_prose_signal(bridge.clone(), at, 1);

  let code_text_box = {
    let layouts_f = layouts.clone();
    let layouts_l = layouts.clone();
    let layouts_sel = layouts.clone();
    let layouts_click = layouts.clone();
    let layouts_move = layouts.clone();
    let bid_f = block_id.clone();
    let bid_l = block_id.clone();
    let bid_sel = block_id.clone();
    let bid_click = block_id.clone();
    let bid_move = block_id.clone();
    let br_layout = bridge.clone();
    let br_click = bridge.clone();
    let br_press = bridge.clone();
    let br_move = bridge.clone();
    let br_sel = bridge.clone();
    let br_find = bridge.clone();
    let preedit_overlay_sig = bridge.ime_preedit_signal();
    let local_preedit = computed(move || {
      if !editor_focused.get() {
        return None;
      }
      let idx = at.index();
      preedit_overlay_sig
        .get()
        .and_then(|(bi, off, comp)| (bi == idx && !comp.is_empty()).then_some((off, comp)))
    });
    let measure: TextMeasureFn = Rc::new(text_measurer());
    let measure_sel = measure.clone();
    let measure_click = measure.clone();
    let measure_lp = measure.clone();
    let measure_press = measure.clone();
    let measure_move = measure;
    let inner_drag_hit_code = env.inner_drag_hit.clone();
    let last_ptr_touch_code = env.last_pointer_is_touch;
    let last_ptr_touch_code_lp = env.last_pointer_is_touch;
    let touch_sel_code_press = env.touch_selection_active;
    let touch_sel_code_lp = env.touch_selection_active;
    let touch_lp_drag_code = env.touch_long_press_drag.clone();
    let tap_tracker_code_down = env.touch_tap_tracker.clone();
    let tap_tracker_code_press = env.touch_tap_tracker.clone();
    let tap_tracker_code_unmount = env.touch_tap_tracker.clone();
    cleanup(move || {
      tap_tracker_code_unmount.borrow_mut().reset();
    });
    let pending_code_touch_tap: Rc<RefCell<Option<crate::touch_selection::PendingTouchTap>>> =
      Rc::new(RefCell::new(None));
    let pending_code_touch_down = pending_code_touch_tap.clone();
    let pending_code_touch_lp = pending_code_touch_tap.clone();
    let pending_code_touch_press = pending_code_touch_tap;
    let layouts_press = layouts.clone();
    let bid_press = block_id.clone();
    let layouts_code_lp = layouts.clone();
    let bid_code_lp = block_id.clone();
    let br_code_lp = bridge.clone();

    let code_page_w = env.page_width;
    let code_sel_page_w = env.page_width;
    let hit_code_offset = Rc::new(
      move |layouts_ref: &Rc<RefCell<VisibleLayoutCache>>,
            bid: &str,
            block_text: &str,
            meas: &TextMeasureFn,
            lx: f32,
            ly: f32|
            -> u32 {
        let cache = layouts_ref.borrow();
        let eff = code_page_w.get_untracked();
        let fallback_w = if live_wrap.get_untracked() {
          if crate::page_width::is_full_width(eff) {
            820.0
          } else {
            (eff - 80.0).max(200.0)
          }
        } else {
          f32::INFINITY
        };
        let lines = cache.resolve_lines_cached(
          bid,
          block_text,
          fallback_w,
          &code_font_hit,
          code_line_h,
          &|f, t| meas(f, t),
        );
        offset_at_point(&lines, lx, ly, &code_font_hit, &|f, t| meas(f, t))
          .min(utf16_len(block_text))
      },
    );
    let hit_code_down = hit_code_offset.clone();
    let hit_code_lp = hit_code_offset.clone();
    let hit_code_press = hit_code_offset.clone();
    let hit_code_move = hit_code_offset;

    view()
      .element_ref(&text_ref)
      .test_id("code-block-editor")
      .role(AccessibilityRole::Button)
      .label(ui("代码块编辑器"))
      .min_w(relative(1.0))
      .w(move || {
        if live_wrap.get() {
          Length::from(relative(1.0))
        } else {
          Length::Auto
        }
      })
      .min_h(px(code_line_h))
      .relative()
      .cursor(Cursor::Text)
      .on_layout(move |b: &Bounds<Points>| {
        if !alive_editor_layout.get() {
          return;
        }
        if (code_content_w.get_untracked() - b.size.width.0).abs() > 0.5 {
          code_content_w.set(b.size.width.0);
        }
        // Account for top margin on `node-view-code-block` so row-level
        // cross-block mouse dragging aligns with the exact code line coordinates.
        let idx = at.index();
        let top_margin = if idx > 0
          && br_layout
            .block_at(idx - 1)
            .is_some_and(|p| crate::atomic_blocks::block_needs_inter_block_gap(&p))
        {
          0.0
        } else {
          8.0
        };
        let adjusted = Bounds {
          origin: point(b.origin.x, px(b.origin.y.0 + top_margin)),
          size: b.size,
        };
        if layouts_f.borrow_mut().update_text_frame(&bid_f, adjusted) {
          layout_rev.update(|v| *v = v.wrapping_add(1));
        }
      })
      .on_press_down(move |e: &PressEvent| {
        *pending_code_touch_down.borrow_mut() = None;
        if last_ptr_touch_code.get_untracked() {
          *pending_code_touch_down.borrow_mut() = Some(crate::touch_selection::PendingTouchTap {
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
        marquee_selected.set(None);
        blank_marquee_ready.set(false);
        marquee_origin_page.set(None);
        sink_clear_rev.update(|v| *v = v.wrapping_add(1));

        let text_click = live_src.get_untracked();
        let text_u16_len = utf16_len(&text_click);
        let off = hit_code_down(
          &layouts_click,
          &bid_click,
          &text_click,
          &measure_click,
          e.position.x.0,
          e.position.y.0,
        );
        tap_tracker_code_down.borrow_mut().reset();
        let click_count = e.clicks.clamp(1, 3);
        let idx = live_index(at);
        if click_count == 3 {
          let sel = DocSelection::from_positions(
            DocPosition::new(idx, 0),
            DocPosition::new(idx, text_u16_len),
          );
          drag_anchor.set(Some(sel.anchor_pos()));
          touch_sel_code_press.set(false);
          br_click.set_selection(sel);
        } else if click_count == 2 {
          let (ws, we) = crate::touch_selection::touch_word_bounds(&text_click, off);
          let sel =
            DocSelection::from_positions(DocPosition::new(idx, ws), DocPosition::new(idx, we));
          drag_anchor.set(Some(sel.anchor_pos()));
          touch_sel_code_press.set(false);
          br_click.set_selection(sel);
        } else {
          let pos = DocPosition::new(idx, off);
          drag_anchor.set(Some(pos));
          touch_sel_code_press.set(false);
          br_click.set_selection(DocSelection::caret(idx, off));
        }
        br_click.request_focus();
      })
      .on_long_press(move |e: &PressEvent| {
        *pending_code_touch_lp.borrow_mut() = None;
        if !last_ptr_touch_code_lp.get_untracked() {
          return;
        }
        focused_code.set(None);
        focused_cell.set(None);
        table_sel.set(None);
        table_drag.set(None);
        marquee_selected.set(None);
        blank_marquee_ready.set(false);
        marquee_origin_page.set(None);
        drag_anchor.set(None);
        let text_code_lp = live_src.get_untracked();
        let off = hit_code_lp(
          &layouts_code_lp,
          &bid_code_lp,
          &text_code_lp,
          &measure_lp,
          e.position.x.0,
          e.position.y.0,
        );
        let idx = live_index(at);
        let (ws, we) = crate::touch_selection::touch_word_bounds(&text_code_lp, off);
        if we > ws {
          let ws_pos = DocPosition::new(idx, ws);
          let we_pos = DocPosition::new(idx, we);
          let sel = DocSelection::from_positions(ws_pos, we_pos);
          touch_sel_code_lp.set(true);
          br_code_lp.set_selection(sel);
          touch_lp_drag_code.arm(ws_pos, we_pos, (0.0, 0.0));
        }
      })
      .on_press(move |e: &PressEvent| {
        if let Some(tap) = pending_code_touch_press.borrow_mut().take() {
          focused_code.set(None);
          focused_cell.set(None);
          table_sel.set(None);
          table_drag.set(None);
          marquee_selected.set(None);
          blank_marquee_ready.set(false);
          marquee_origin_page.set(None);
          sink_clear_rev.update(|v| *v = v.wrapping_add(1));
          drag_anchor.set(None);

          let text_click = live_src.get_untracked();
          let text_u16_len = utf16_len(&text_click);
          let off = hit_code_press(
            &layouts_press,
            &bid_press,
            &text_click,
            &measure_press,
            tap.local_x,
            tap.local_y,
          );
          let click_count = tap_tracker_code_press.borrow_mut().bump(
            tap.page_x,
            tap.page_y,
            crate::touch_selection::now_ms(),
          );
          let idx = live_index(at);
          if click_count == 3 {
            let sel = DocSelection::from_positions(
              DocPosition::new(idx, 0),
              DocPosition::new(idx, text_u16_len),
            );
            touch_sel_code_press.set(!sel.is_collapsed());
            br_press.set_selection(sel);
          } else if click_count == 2 {
            let (ws, we) = crate::touch_selection::touch_word_bounds(&text_click, off);
            let sel =
              DocSelection::from_positions(DocPosition::new(idx, ws), DocPosition::new(idx, we));
            touch_sel_code_press.set(!sel.is_collapsed());
            br_press.set_selection(sel);
          } else {
            touch_sel_code_press.set(false);
            br_press.set_selection(DocSelection::caret(idx, off));
          }
          if crate::touch_selection::should_focus_keyboard_after_touch(
            click_count,
            false,
            br_press.reading_mode().get_untracked(),
            (tap.page_x, tap.page_y),
            (f32::from(e.page_position.x), f32::from(e.page_position.y)),
          ) {
            br_press.request_focus();
          }
          return;
        }
        // Accessibility / headless test press fallback when `on_press_down` wasn't synthesized.
        let idx = live_index(at);
        if br_press.selection().is_none_or(|s| s.focus_node() != idx) {
          marquee_selected.set(None);
          focused_code.set(None);
          focused_cell.set(None);
          let end = utf16_len(&live_src.get_untracked());
          br_press.set_selection(DocSelection::caret(idx, end));
          br_press.request_focus();
        }
      })
      .on_mouse_move(move |e: &MouseEvent| {
        if e.pressed_button != Some(MouseButton::Left) || blank_marquee_ready.get_untracked() {
          return;
        }
        let Some(anchor) = drag_anchor.get_untracked() else {
          return;
        };
        inner_drag_hit_code.set(Some((e.page_position.x.0, e.page_position.y.0)));
        let idx = live_index(at);
        let text_code_move = live_src.get_untracked();
        let off = hit_code_move(
          &layouts_move,
          &bid_move,
          &text_code_move,
          &measure_move,
          e.position.x.0,
          e.position.y.0,
        );
        let next = DocSelection::from_positions(anchor, DocPosition::new(idx, off));
        crate::page_title_selection::drag_into_body(&br_move, title_drag_anchor, next);
      })
      // 1. Scoped selection highlight, find matches, IME preedit, and blinking caret
      .child({
        let br_ov_sel = br_sel.clone();
        let br_ov_find = br_find.clone();
        let local_overlay = computed(move || {
          let idx = at.index();
          let rev = rev_sig.get();
          let in_marquee = marquee_selected
            .get()
            .is_some_and(|(lo, hi)| idx >= lo && idx <= hi);
          let sel_relevant = if in_marquee {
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
              rev,
              layout_rev.get(),
              dark_mode.get(),
              sel_relevant,
              has_find,
              find_active,
            ))
          }
        });
        dynamic(move || {
          let Some((idx, _rev, _lrev, dark, sel_relevant, has_find, find_active)) =
            local_overlay.get()
          else {
            return view()
              .absolute()
              .inset_0()
              .pointer_events(PointerEvents::None);
          };
          let p = palette(dark);
          let code_sel_text = live_src.get_untracked();
          let text_u16_len = utf16_len(&code_sel_text);
          let cache = layouts_sel.borrow();
          let eff = code_sel_page_w.get_untracked();
          let fallback_w = if live_wrap.get_untracked() {
            if crate::page_width::is_full_width(eff) {
              820.0
            } else {
              (eff - 80.0).max(200.0)
            }
          } else {
            f32::INFINITY
          };
          let lines = cache.resolve_lines_cached(
            &bid_sel,
            &code_sel_text,
            fallback_w,
            &code_font_sel,
            code_line_h,
            &|f, t| measure_sel(f, t),
          );
          let lines: &[nsh_core::TextLine] = &lines;

          let mut layer = view()
            .absolute()
            .inset_0()
            .pointer_events(PointerEvents::None);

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
              for (rx, ry, rw, rh) in selection_rects_for_range(
                lines,
                fm.start,
                fm.end,
                &code_font_sel,
                code_line_h,
                &|f, t| measure_sel(f, t),
              ) {
                layer = layer.child(
                  view()
                    .absolute()
                    .left(px(rx))
                    .top(px(ry + 1.5))
                    .w(px(rw))
                    .h(px((rh - 3.0).max(14.0)))
                    .rounded(px(3.0))
                    .bg(bg),
                );
              }
            }
          }

          if let Some((sel, focused, active_preedit)) = sel_relevant {
            let start_p = sel.start_pos();
            let end_p = sel.end_pos();
            let focus_p = sel.focus_pos();
            if !sel.is_collapsed() && idx >= start_p.node && idx <= end_p.node {
              let s_u16 = if idx == start_p.node {
                start_p.offset
              } else {
                0
              };
              let e_u16 = if idx == end_p.node {
                end_p.offset
              } else {
                text_u16_len.max(1)
              };
              for (rx, ry, rw, rh) in selection_rects_for_range(
                lines,
                s_u16,
                e_u16,
                &code_font_sel,
                code_line_h,
                &|f, t| measure_sel(f, t),
              ) {
                layer = layer.child(
                  view()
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
              let (cx, cy, ch) = caret_rect_for_offset(
                lines,
                focus_p.offset,
                &code_font_sel,
                code_line_h,
                &|f, t| measure_sel(f, t),
              );
              layer = layer.child(
                view()
                  .test_id("mica-active-caret")
                  .absolute()
                  .left(px(cx))
                  .top(px(cy + 1.5))
                  .w(px(2.0))
                  .h(px((ch - 3.0).max(14.0)))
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
      // 2. Ghost placeholder when empty (hidden while IME preedit is active so it never overlaps)
      .child(when(
        move || live_src.get().is_empty() && local_preedit.get().is_none(),
        move || {
          view()
            .absolute()
            .left_0()
            .top_0()
            .pointer_events(PointerEvents::None)
            .child(
              text("输入代码...")
                .text_size(px(code_font_px))
                .line_height(px(code_line_h))
                .font_family(crate::mica_theme::CODE_MONO_FONT_FAMILY)
                .text_color(move || palette(dark_mode.get()).text_ghost),
            )
        },
      ))
      // 3. Single unified syntax-highlighted code text (updates in-place on typing /
      //    Backspace / inline IME preedit without tearing down the outer card!)
      .child(dynamic(move || {
        let text_render = live_src.get();
        let (lang_hl, _) = live_lang.get();
        let wrap = live_wrap.get();
        let preedit = local_preedit.get();
        let has_preedit = preedit.is_some();
        render_highlighted_code_text(
          &text_render,
          &lang_hl,
          wrap,
          code_font_px,
          code_line_h,
          dark_mode,
          preedit.as_ref(),
        )
        .on(EventKind::TextLayout, {
          let layouts_tl = layouts_l.clone();
          let bid_tl = bid_l.clone();
          let cf_tl = code_font_tl.clone();
          move |p: &EventPayload| {
            if has_preedit {
              return;
            }
            if let EventPayload::TextLayout(lines) = p
              && layouts_tl.borrow_mut().update_lines(
                &bid_tl,
                lines.clone(),
                cf_tl.to_string(),
                code_line_h,
              )
            {
              layout_rev.update(|v| *v = v.wrapping_add(1));
            }
          }
        })
      }))
  };

  let touch_sel_card = env.touch_selection_active;
  let last_ptr_touch_card = env.last_pointer_is_touch;
  let br_card_down = bridge.clone();
  let br_card_press = bridge.clone();
  let pending_card_touch_tap: Rc<RefCell<Option<u32>>> = Rc::new(RefCell::new(None));
  let pending_card_touch_down = pending_card_touch_tap.clone();
  let pending_card_touch_press = pending_card_touch_tap;
  let h_overflow = computed(move || {
    !live_wrap.get()
      && scroll_viewport_w.get() > 1.0
      && code_content_w.get() > scroll_viewport_w.get() + 1.0
  });
  const CODE_CARD_PAD_TOP: f32 = 12.0;
  const CODE_CARD_PAD_BOTTOM_NORMAL: f32 = 12.0;
  const CODE_CARD_PAD_BOTTOM_OVERFLOW: f32 = 6.0;
  let code_h_scroll_ref = element_ref();

  let code_row = view()
    .w_full()
    .flex_row()
    .items_start()
    .child(when(
      move || live_line_numbers.get(),
      move || {
        view()
          .min_w(px(28.0))
          .pr(px(12.0))
          .flex_shrink_0()
          .items_end()
          .pointer_events(PointerEvents::None)
          .child(
            text(move || {
              let line_count = live_src.get().bytes().filter(|&b| b == b'\n').count() + 1;
              (1..=line_count)
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join("\n")
            })
            .text_size(px((code_font_px - 1.0).max(11.5)))
            .line_height(px(code_line_h))
            .font_family(crate::mica_theme::CODE_MONO_FONT_FAMILY)
            .text_color(move || palette(dark_mode.get()).text_faint),
          )
      },
    ))
    .child(
      scroll()
        .element_ref(&code_h_scroll_ref)
        .test_id("code-block-scroll")
        .horizontal()
        .scrollbar(false)
        .flex_1()
        .min_w(px(0.0))
        .on_layout(move |b: &Bounds<Points>| {
          if !alive_scroll_layout.get() {
            return;
          }
          if (scroll_viewport_w.get_untracked() - b.size.width.0).abs() > 0.5 {
            scroll_viewport_w.set(b.size.width.0);
          }
        })
        .child(
          view()
            .min_w(relative(1.0))
            .w(move || {
              if live_wrap.get() {
                Length::from(relative(1.0))
              } else {
                Length::Auto
              }
            })
            .child(code_text_box),
        ),
    );

  // Always-visible horizontal scrollbar when code overflows horizontally (even when
  // the pointer is NOT hovering over the card) so truncated lines are immediately
  // discoverable; unmounted when code fits or soft-wrap is enabled (zero overhead).
  let code_h_scrollbar = when(
    move || h_overflow.get(),
    move || {
      view()
        .w_full()
        .mt(px(6.0))
        .h(px(10.0))
        .on_press_down(|_: &PressEvent| {})
        .child(
          scrollbar()
            .test_id("code-block-horizontal-scrollbar")
            .scroll(code_h_scroll_ref)
            .axis(Axis::Horizontal)
            .mode(ScrollbarMode::Always)
            .min_thumb_length(px(40.0))
            .w_full()
            .h_full()
            .rounded(px(5.0))
            .p(px(2.0))
            .bg(move || {
              if dark_mode.get() {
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
                  a: 0.07,
                }
              }
            })
            .thumb_style(move |s| {
              let color = if dark_mode.get() {
                Rgba {
                  r: 1.0,
                  g: 1.0,
                  b: 1.0,
                  a: 0.34,
                }
              } else {
                Rgba {
                  r: 0.09,
                  g: 0.11,
                  b: 0.15,
                  a: 0.32,
                }
              };
              s.bg(color).rounded(px(3.0))
            }),
        )
    },
  );

  let layouts_row = layouts;
  let bid_row = block_id;

  view()
    .test_id("node-view-code-block")
    .relative()
    .w_full()
    .mt(move || {
      px(if preceded_by_non_prose.get() {
        0.0
      } else {
        8.0
      })
    })
    .mb(move || {
      px(if followed_by_non_prose.get() {
        0.0
      } else {
        8.0
      })
    })
    .on_layout(move |b: &Bounds<Points>| {
      layouts_row.borrow_mut().update_row_frame(&bid_row, *b);
    })
    .child(
      view()
        .element_ref(&card_ref)
        .test_id("code-block-card")
        .focusable(false)
        .relative()
        .w_full()
        .rounded(px(6.0))
        .bg(move || palette(dark_mode.get()).code_bg)
        .px(px(14.0))
        .pt(px(CODE_CARD_PAD_TOP))
        .pb(move || {
          px(if h_overflow.get() {
            CODE_CARD_PAD_BOTTOM_OVERFLOW
          } else {
            CODE_CARD_PAD_BOTTOM_NORMAL
          })
        })
        .on_mouse_enter({
          let gen_card_enter = hover_leave_gen.clone();
          move |_: &MouseEvent| {
            if drag_anchor.get_untracked().is_none()
              && table_drag.get_untracked().is_none()
              && !blank_marquee_ready.get_untracked()
            {
              gen_card_enter.set(gen_card_enter.get().wrapping_add(1));
              card_hovered.set(true);
              hover_active.set(true);
            }
          }
        })
        .on_mouse_leave({
          let clear_card = schedule_hover_clear.clone();
          move |_: &MouseEvent| {
            card_hovered.set(false);
            clear_card();
          }
        })
        .on_press_down(move |e: &PressEvent| {
          *pending_card_touch_down.borrow_mut() = None;
          let text_u16_len = utf16_len(&live_src.get_untracked());
          let off = if e.position.x.0 < 14.0 {
            0
          } else {
            text_u16_len
          };
          if last_ptr_touch_card.get_untracked() {
            *pending_card_touch_down.borrow_mut() = Some(off);
            return;
          }
          focused_code.set(None);
          focused_cell.set(None);
          table_sel.set(None);
          table_drag.set(None);
          marquee_selected.set(None);
          blank_marquee_ready.set(false);
          marquee_origin_page.set(None);
          touch_sel_card.set(false);
          sink_clear_rev.update(|v| *v = v.wrapping_add(1));
          let idx = live_index(at);
          let pos = DocPosition::new(idx, off);
          drag_anchor.set(Some(pos));
          br_card_down.set_selection(DocSelection::caret(idx, off));
          br_card_down.request_focus();
        })
        .on_press(move || {
          let Some(off) = pending_card_touch_press.borrow_mut().take() else {
            return;
          };
          focused_code.set(None);
          focused_cell.set(None);
          table_sel.set(None);
          table_drag.set(None);
          marquee_selected.set(None);
          blank_marquee_ready.set(false);
          marquee_origin_page.set(None);
          touch_sel_card.set(false);
          sink_clear_rev.update(|v| *v = v.wrapping_add(1));
          drag_anchor.set(None);
          let idx = live_index(at);
          br_card_press.set_selection(DocSelection::caret(idx, off));
          br_card_press.request_focus();
        })
        .child(
          view()
            .w_full()
            .max_h(move || {
              if collapsed.get() && live_line_count.get() > CODE_COLLAPSE_THRESHOLD_LINES {
                Length::from(px(code_line_h * CODE_COLLAPSED_VISIBLE_LINES + 4.0))
              } else {
                Length::Auto
              }
            })
            .overflow_hidden()
            .child(code_row),
        )
        .child(when(
          move || collapsed.get() && live_line_count.get() > CODE_COLLAPSE_THRESHOLD_LINES,
          move || {
            button()
              .test_id("code-expand-pill")
              .w_full()
              .mt(px(6.0))
              .py(px(4.0))
              .rounded(px(5.0))
              .items_center()
              .justify_center()
              .bg(move || palette(dark_mode.get()).surface_hover)
              .on_press(move || collapsed.set(false))
              .child(
                text(move || {
                  tf!(
                    "展开全部 {} 行 ▾",
                    "Show all {} lines ▾",
                    live_line_count.get()
                  )
                })
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || palette(dark_mode.get()).accent),
              )
          },
        ))
        .child(code_h_scrollbar)
        // Floating top-right hover/active toolbar rendered in a top-level
        // `overlay()` anchored above `code-block-card` (`Placement::Top`,
        // `Align::End`, `offset(-1px)`) so the shaded code surface keeps its
        // exact content height, never obscures line 1, and NEVER gets clipped
        // or loses hover to an earlier recycled `virtual_list` cell above it
        // (`#229`). The 4px bottom padding + 1px overlap bridges any DPI gap;
        // dual hover tracking with a 75ms leave debounce keeps the toolbar
        // alive across the transition. Suppressed during drag-selection so
        // toolbar buttons never intercept pointer hits mid-drag.
        .child(when(
          move || {
            drag_anchor.get().is_none()
              && (hover_active.get()
                || is_caret_in_block.get()
                || (!reading_mode.get() && (lang_open.get() || ai_open.get() || more_open.get()))
                || copied.get())
          },
          {
            let gen_tb = hover_leave_gen.clone();
            let clear_tb = schedule_hover_clear.clone();
            move || {
              let gen_enter = gen_tb.clone();
              let clear_leave = clear_tb.clone();
              overlay()
                .anchor(&card_ref)
                .placement(Placement::Top)
                .align(Align::End)
                .offset(px(-1.0))
                .margin(px(4.0))
                .on_position(move |pos: &OverlayPosition| {
                  let clipped = pos.placement != Placement::Top
                    || pos.bounds.origin.y.0 + pos.bounds.size.height.0
                      < paper_page_top.get_untracked() + 4.0;
                  if toolbar_clipped_top.get_untracked() != clipped {
                    toolbar_clipped_top.set(clipped);
                  }
                })
                .child(
                  view()
                    .pb(px(4.0))
                    .opacity(move || {
                      if toolbar_clipped_top.get()
                        && !lang_open.get()
                        && !ai_open.get()
                        && !more_open.get()
                      {
                        0.0_f32
                      } else {
                        1.0_f32
                      }
                    })
                    .pointer_events(move || {
                      if toolbar_clipped_top.get()
                        && !lang_open.get()
                        && !ai_open.get()
                        && !more_open.get()
                      {
                        nsh_core::PointerEvents::None
                      } else {
                        nsh_core::PointerEvents::Auto
                      }
                    })
                    .on_mouse_enter(move |_: &MouseEvent| {
                      gen_enter.set(gen_enter.get().wrapping_add(1));
                      toolbar_hovered.set(true);
                      hover_active.set(true);
                    })
                    .on_mouse_leave(move |_: &MouseEvent| {
                      toolbar_hovered.set(false);
                      clear_leave();
                    })
                    .on_press_down(|_: &PressEvent| {})
                    .child(
                      view()
                        .test_id("code-block-toolbar")
                        .h(px(24.0))
                        .px(px(4.0))
                        .rounded(px(5.0))
                        .bg(move || palette(dark_mode.get()).code_bg)
                        .border_1()
                        .border_color(move || palette(dark_mode.get()).border_normal)
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .child(when(
                          move || !reading_mode.get(),
                          move || {
                            button()
                              .element_ref(&lang_btn_ref)
                              .test_id("code-lang-btn")
                              .accessibility_label(ui("选择代码语言"))
                              .h(px(20.0))
                              .px(px(6.0))
                              .rounded(px(3.0))
                              .flex_row()
                              .items_center()
                              .gap(px(3.0))
                              .hover(move |s| {
                                s.bg(palette(dark_mode.get_untracked()).surface_hover)
                              })
                              .on_press(move || {
                                ai_open.set(false);
                                more_open.set(false);
                                lang_query.set(String::new());
                                lang_search_focused.set(false);
                                lang_open.set(!lang_open.get_untracked());
                              })
                              .child(
                                text(move || {
                                  let badge = live_lang.get().1;
                                  format!("{} ▾", code_language_badge_label(&badge))
                                })
                                .text_size(px(12.0))
                                .text_color(move || palette(dark_mode.get()).text_muted),
                              )
                          },
                        ))
                        .child(when(
                          move || {
                            reading_mode.get() && {
                              let badge = live_lang.get().1;
                              !badge.trim().is_empty() && !badge.eq_ignore_ascii_case("auto")
                            }
                          },
                          move || {
                            view()
                              .test_id("code-lang-readonly")
                              .h(px(20.0))
                              .px(px(6.0))
                              .rounded(px(3.0))
                              .items_center()
                              .justify_center()
                              .child(
                                text(move || {
                                  let badge = live_lang.get().1;
                                  code_language_badge_label(&badge).to_string()
                                })
                                .text_size(px(12.0))
                                .text_color(move || palette(dark_mode.get()).text_muted),
                              )
                          },
                        ))
                        .child(when(
                          move || live_line_count.get() > CODE_COLLAPSE_THRESHOLD_LINES,
                          move || {
                            button()
                              .test_id("code-collapse-btn")
                              .accessibility_label(ui("折叠或展开代码块"))
                              .h(px(20.0))
                              .px(px(6.0))
                              .rounded(px(3.0))
                              .items_center()
                              .justify_center()
                              .hover(move |s| {
                                s.bg(palette(dark_mode.get_untracked()).surface_hover)
                              })
                              .on_press(move || collapsed.set(!collapsed.get_untracked()))
                              .child(
                                text(move || if collapsed.get() { "展开" } else { "折叠" })
                                  .text_size(px(11.5))
                                  .text_color(move || palette(dark_mode.get()).text_muted),
                              )
                          },
                        ))
                        .child(when(
                          move || {
                            !reading_mode.get()
                              || live_line_count.get() > CODE_COLLAPSE_THRESHOLD_LINES
                              || {
                                let badge = live_lang.get().1;
                                !badge.trim().is_empty() && !badge.eq_ignore_ascii_case("auto")
                              }
                          },
                          move || {
                            view()
                              .w(px(1.0))
                              .h(px(12.0))
                              .mx(px(2.0))
                              .bg(move || palette(dark_mode.get()).border_normal)
                          },
                        ))
                        .child(when(
                          move || !reading_mode.get(),
                          move || {
                            button()
                              .element_ref(&ai_btn_ref)
                              .test_id("code-ai-btn")
                              .accessibility_label(ui("AI 代码助手"))
                              .w(px(22.0))
                              .h(px(20.0))
                              .rounded(px(3.0))
                              .items_center()
                              .justify_center()
                              .hover(move |s| {
                                s.bg(palette(dark_mode.get_untracked()).surface_hover)
                              })
                              .on_press(move || {
                                lang_open.set(false);
                                more_open.set(false);
                                ai_open.set(!ai_open.get_untracked());
                              })
                              .child(dynamic(move || {
                                mica_icons::sparkles_icon(palette(dark_mode.get()).text_muted_hex)
                              }))
                          },
                        ))
                        .child(
                          button()
                            .test_id("code-copy-btn")
                            .accessibility_label(ui("复制代码"))
                            .w(px(22.0))
                            .h(px(20.0))
                            .rounded(px(3.0))
                            .items_center()
                            .justify_center()
                            .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                            .on_press(move || {
                              copy_with_reset(live_src.get_untracked(), copied, copy_gen)
                            })
                            .child(dynamic(move || {
                              let dark = dark_mode.get();
                              if copied.get() {
                                mica_icons::check_icon(if dark { "#4ADE80" } else { "#16A34A" })
                              } else {
                                mica_icons::copy_icon(palette(dark).text_muted_hex)
                              }
                            })),
                        )
                        .child(when(
                          move || !reading_mode.get(),
                          move || {
                            button()
                              .element_ref(&more_btn_ref)
                              .test_id("code-more-btn")
                              .accessibility_label(ui("代码块更多操作"))
                              .w(px(22.0))
                              .h(px(20.0))
                              .rounded(px(3.0))
                              .items_center()
                              .justify_center()
                              .hover(move |s| {
                                s.bg(palette(dark_mode.get_untracked()).surface_hover)
                              })
                              .on_press(move || {
                                lang_open.set(false);
                                ai_open.set(false);
                                more_open.set(!more_open.get_untracked());
                              })
                              .child(dynamic(move || {
                                mica_icons::more_dots(palette(dark_mode.get()).text_muted_hex)
                              }))
                          },
                        )),
                    ),
                )
            }
          },
        ))
        // Top-level `overlay()` Language Picker — NEVER occluded by boards below!
        .child(when(move || !reading_mode.get() && lang_open.get(), {
          let br_l = br_lang.clone();
          move || {
            let br_l2 = br_l.clone();
            let search_ref = element_ref();
            let did_focus = Rc::new(std::cell::Cell::new(false));
            let did_focus_layout = did_focus.clone();
            overlay()
              .anchor(&lang_btn_ref)
              .placement(Placement::Bottom)
              .align(Align::End)
              .offset(px(4.0))
              .on_press_outside(move |_: &Point<Points>| lang_open.set(false))
              .on_cancel(move || lang_open.set(false))
              .child(
                view()
                  .test_id("code-lang-picker")
                  .w(px(220.0))
                  .p(px(6.0))
                  .gap(px(6.0))
                  .rounded(px(10.0))
                  .bg(move || palette(dark_mode.get()).surface_overlay)
                  .border_1()
                  .border_color(move || palette(dark_mode.get()).border_normal)
                  .shadow_md()
                  .child(
                    input()
                      .element_ref(&search_ref)
                      .test_id("code-lang-search")
                      .placeholder(ui("搜索语言..."))
                      .w_full()
                      .h(px(30.0))
                      .px(px(10.0))
                      .rounded(px(6.0))
                      .border_1()
                      .border_color(move || {
                        let p = palette(dark_mode.get());
                        if lang_search_focused.get() {
                          p.accent
                        } else {
                          p.border_normal
                        }
                      })
                      .text_size(px(13.0))
                      .text_color(move || palette(dark_mode.get()).text_primary)
                      .bg(move || palette(dark_mode.get()).surface_base)
                      .value(move || lang_query.get())
                      .on_layout(move |bounds: &Bounds<Points>| {
                        crate::focus_utils::focus_once_after_layout(
                          bounds,
                          &did_focus_layout,
                          search_ref,
                          move || lang_open.try_get() == Some(true),
                        );
                      })
                      .on_focus(move || {
                        let _ = lang_search_focused.try_set(true);
                      })
                      .on_blur(move || {
                        let _ = lang_search_focused.try_set(false);
                      })
                      .on_key_press(move |k: &str| {
                        if k == "Escape" {
                          let _ = lang_open.try_set(false);
                        }
                      })
                      .on_change(move |v: &str| lang_query.set(v.to_owned())),
                  )
                  .child(scroll().w_full().max_h(px(268.0)).child(dynamic(move || {
                    let q = lang_query.get().trim().to_lowercase();
                    let cur_l2 = live_lang.get().1;
                    let p = palette(dark_mode.get());
                    let mut list = view().w_full().gap(px(2.0));
                    let mut count = 0usize;
                    for opt in CODE_LANGUAGES {
                      if !code_language_matches_query(opt, &q) {
                        continue;
                      }
                      count += 1;
                      let is_cur = code_language_is_selected(opt, &cur_l2);
                      let br_item = br_l2.clone();
                      let lang_id = opt.id;
                      let mut row = button()
                        .test_id(&format!("code-lang-{lang_id}"))
                        .w_full()
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded(px(6.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                        .on_press(move || {
                          lang_open.set(false);
                          br_item.update_block_data_attr_at(
                            live_index(at),
                            "language",
                            Value::String(lang_id.to_string()),
                          );
                        })
                        .child(
                          text(opt.label)
                            .test_id(&format!("code-lang-label-{lang_id}"))
                            .text_size(px(13.0))
                            .font_weight(if is_cur {
                              FontWeight::MEDIUM
                            } else {
                              FontWeight::NORMAL
                            })
                            .text_color(p.text_primary),
                        );
                      if is_cur {
                        row = row
                          .bg(p.surface_hover)
                          .child(mica_icons::check_icon(p.accent_hex));
                      }
                      list = list.child(row);
                    }
                    if count == 0 {
                      list = list.child(
                        view().w_full().py_4().items_center().child(
                          text("无匹配结果")
                            .text_size(px(12.5))
                            .text_color(p.text_faint),
                        ),
                      );
                    }
                    list
                  }))),
              )
          }
        }))
        // Top-level `overlay()` Ask AI menu
        .child(when(move || !reading_mode.get() && ai_open.get(), {
          let ai_cb_m = ai_cb.clone();
          move || {
            let ai_cb_i = ai_cb_m.clone();
            let items: [(CodeAiAction, &str, &str); 4] = [
              (CodeAiAction::Explain, "解释代码", "code-ai-explain"),
              (CodeAiAction::Improve, "优化代码", "code-ai-improve"),
              (CodeAiAction::Fix, "查找问题", "code-ai-fix"),
              (CodeAiAction::Custom, "自定义提问", "code-ai-custom"),
            ];
            let mut menu = view()
              .test_id("code-ai-menu")
              .w(px(160.0))
              .p_1()
              .rounded(px(8.0))
              .bg(move || palette(dark_mode.get()).surface_overlay)
              .border_1()
              .border_color(move || palette(dark_mode.get()).border_normal);
            for (action, label, tid) in items {
              let cb = ai_cb_i.clone();
              menu = menu.child(
                button()
                  .test_id(tid)
                  .w_full()
                  .h(px(30.0))
                  .px_2()
                  .rounded(px(5.0))
                  .flex_row()
                  .items_center()
                  .gap_2()
                  .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                  .on_press(move || {
                    ai_open.set(false);
                    if let Some(c) = &cb {
                      (c.0)(action, live_index(at), live_src.get_untracked());
                    } else {
                      ai_notice.set(Some(t!("请先在设置中配置 AI 模型").to_string()));
                      let g = ai_notice_gen.get_untracked().wrapping_add(1);
                      ai_notice_gen.set(g);
                      spawn(async move {
                        timer(Duration::from_millis(2200)).await;
                        if ai_notice_gen.get_untracked() == g {
                          ai_notice.set(None);
                        }
                      });
                    }
                  })
                  .child(
                    text(label)
                      .text_size(px(12.5))
                      .text_color(move || palette(dark_mode.get()).text_primary),
                  ),
              );
            }
            overlay()
              .anchor(&ai_btn_ref)
              .placement(Placement::Bottom)
              .align(Align::End)
              .offset(px(4.0))
              .on_press_outside(move |_: &Point<Points>| ai_open.set(false))
              .on_cancel(move || ai_open.set(false))
              .child(menu)
          }
        }))
        // Top-level `overlay()` More menu
        .child(when(move || !reading_mode.get() && more_open.get(), {
          let bw = br_wrap.clone();
          let bl = br_ln.clone();
          let bd = br_del.clone();
          move || {
            let bw = bw.clone();
            let bl = bl.clone();
            let bd = bd.clone();
            overlay()
              .anchor(&more_btn_ref)
              .placement(Placement::Bottom)
              .align(Align::End)
              .offset(px(4.0))
              .on_press_outside(move |_: &Point<Points>| more_open.set(false))
              .on_cancel(move || more_open.set(false))
              .child(
                view()
                  .test_id("code-more-menu")
                  .w(px(164.0))
                  .p_1()
                  .rounded(px(8.0))
                  .bg(move || palette(dark_mode.get()).surface_overlay)
                  .border_1()
                  .border_color(move || palette(dark_mode.get()).border_normal)
                  .child(
                    button()
                      .test_id("code-menu-wrap")
                      .w_full()
                      .h(px(30.0))
                      .px_2()
                      .rounded(px(5.0))
                      .flex_row()
                      .items_center()
                      .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                      .on_press(move || {
                        bw.update_block_data_attr_at(
                          live_index(at),
                          "wrap",
                          Value::Bool(!live_wrap.get_untracked()),
                        );
                        more_open.set(false);
                      })
                      .child(
                        text(move || {
                          if live_wrap.get() {
                            "取消换行"
                          } else {
                            "自动换行"
                          }
                        })
                        .text_size(px(12.5))
                        .text_color(move || palette(dark_mode.get()).text_primary),
                      ),
                  )
                  .child(
                    button()
                      .test_id("code-menu-line-numbers")
                      .w_full()
                      .h(px(30.0))
                      .px_2()
                      .rounded(px(5.0))
                      .flex_row()
                      .items_center()
                      .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                      .on_press(move || {
                        bl.update_block_data_attr_at(
                          live_index(at),
                          "lineNumbers",
                          Value::Bool(!live_line_numbers.get_untracked()),
                        );
                        more_open.set(false);
                      })
                      .child(
                        text(move || {
                          if live_line_numbers.get() {
                            "隐藏行号"
                          } else {
                            "显示行号"
                          }
                        })
                        .text_size(px(12.5))
                        .text_color(move || palette(dark_mode.get()).text_primary),
                      ),
                  )
                  .child(
                    button()
                      .test_id("code-menu-title")
                      .w_full()
                      .h(px(30.0))
                      .px_2()
                      .rounded(px(5.0))
                      .flex_row()
                      .items_center()
                      .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                      .on_press(move || {
                        more_open.set(false);
                        title_draft.set(live_title.get_untracked());
                        title_editing.set(true);
                      })
                      .child(
                        text(move || {
                          if live_title.get().trim().is_empty() {
                            "添加标题"
                          } else {
                            "编辑标题"
                          }
                        })
                        .text_size(px(12.5))
                        .text_color(move || palette(dark_mode.get()).text_primary),
                      ),
                  )
                  .child(
                    button()
                      .test_id("code-menu-delete")
                      .w_full()
                      .h(px(30.0))
                      .px_2()
                      .rounded(px(5.0))
                      .flex_row()
                      .items_center()
                      .hover(move |s| s.bg(palette(dark_mode.get_untracked()).danger_wash))
                      .on_press(move || {
                        more_open.set(false);
                        bd.delete_block_at(live_index(at));
                      })
                      .child(
                        text("删除代码块")
                          .text_size(px(12.5))
                          .text_color(move || palette(dark_mode.get()).danger),
                      ),
                  ),
              )
          }
        }))
        .child(when(
          move || ai_notice.get().is_some(),
          move || {
            view()
              .absolute()
              .bottom(px(8.0))
              .right(px(8.0))
              .z_index(30)
              .px_2()
              .py_1()
              .rounded(px(5.0))
              .bg(move || palette(dark_mode.get()).surface_overlay)
              .border_1()
              .border_color(move || palette(dark_mode.get()).border_normal)
              .child(
                text(move || ai_notice.get().unwrap_or_default())
                  .text_size(px(11.5))
                  .text_color(move || palette(dark_mode.get()).text_muted),
              )
          },
        )),
    )
    .child(when(move || title_editing.get(), {
      let br_t = br_title.clone();
      move || {
        let br_save = br_t.clone();
        let br_sub = br_t.clone();
        let br_rm = br_t.clone();
        view()
          .w_full()
          .pt_1()
          .flex_row()
          .items_center()
          .justify_center()
          .gap_2()
          .child(
            input()
              .test_id("code-title-input")
              .auto_focus(true)
              .submit_behavior(SubmitBehavior::Submit)
              .placeholder(ui("输入代码块标题..."))
              .w(px(260.0))
              .h(px(28.0))
              .px_2()
              .rounded(px(5.0))
              .border_1()
              .border_color(move || palette(dark_mode.get()).border_normal)
              .bg(move || palette(dark_mode.get()).surface_base)
              .text_size(px(12.5))
              .text_color(move || palette(dark_mode.get()).text_primary)
              .value(move || title_draft.get())
              .on_change(move |v: &str| title_draft.set(v.to_owned()))
              .on_submit(move |v: &str| {
                let clean = v.trim();
                let val = if clean.is_empty() {
                  Value::Null
                } else {
                  Value::String(clean.to_owned())
                };
                br_sub.update_block_data_attr_at(live_index(at), "title", val);
                title_editing.set(false);
              }),
          )
          .child(mini_chip("保存", dark_mode, move || {
            let cur = title_draft.get_untracked();
            let clean = cur.trim();
            let val = if clean.is_empty() {
              Value::Null
            } else {
              Value::String(clean.to_owned())
            };
            br_save.update_block_data_attr_at(live_index(at), "title", val);
            title_editing.set(false);
          }))
          .child(mini_chip("移除", dark_mode, move || {
            title_draft.set(String::new());
            br_rm.update_block_data_attr_at(live_index(at), "title", Value::Null);
            title_editing.set(false);
          }))
      }
    }))
    .child(when(
      move || !live_title.get().trim().is_empty() && !title_editing.get(),
      move || {
        view()
          .test_id("code-block-caption")
          .w_full()
          .h(px(22.0))
          .items_center()
          .justify_center()
          .child(
            text(move || live_title.get())
              .text_size(px(12.0))
              .text_color(move || palette(dark_mode.get()).text_muted),
          )
      },
    ))
}

// Token offsets come from md-core. Unclassified runs inherit the normal text
// color and can additionally use a theme's punctuation ink.
fn plain_code(mut root: Text, text_run: &str, p: &crate::mica_theme::MicaPalette) -> Text {
  if p.code_punctuation == p.text_primary {
    return root.child(text(text_run.to_owned()));
  }
  let mut remaining = text_run;
  while let Some(first) = remaining.chars().next() {
    let punctuation = first.is_ascii_punctuation();
    let end = remaining
      .char_indices()
      .find(|(_, c)| c.is_ascii_punctuation() != punctuation)
      .map_or(remaining.len(), |(end, _)| end);
    root = root.child(
      text(remaining[..end].to_owned()).text_color(if punctuation {
        p.code_punctuation
      } else {
        p.text_primary
      }),
    );
    remaining = &remaining[end..];
  }
  root
}

fn push_code_preedit_span(root: Text, comp: &str, p: &crate::mica_theme::MicaPalette) -> Text {
  root.child(
    text(comp.to_owned())
      .test_id("mica-ime-preedit")
      .underline()
      .rounded(px(2.0))
      .bg(p.accent_soft)
      .text_color(p.text_primary),
  )
}

/// Single-pass monotonic UTF-16 -> UTF-8 cursor scanner for O(N) syntax-highlight
/// slicing over `code` without re-scanning from byte 0 on every token.
struct Utf16CodeScanner<'a> {
  code: &'a str,
  byte_cursor: usize,
  u16_cursor: u32,
}

impl<'a> Utf16CodeScanner<'a> {
  fn new(code: &'a str) -> Self {
    Self {
      code,
      byte_cursor: 0,
      u16_cursor: 0,
    }
  }

  /// Advance to `target_u16` (monotonically non-decreasing). When `target_u16`
  /// lands strictly inside a 2-unit surrogate pair:
  /// - `round_up == false` stops before the scalar value;
  /// - `round_up == true` advances past the scalar value.
  fn advance_to(&mut self, target_u16: u32, round_up: bool) -> usize {
    if target_u16 <= self.u16_cursor {
      return self.byte_cursor;
    }
    let rest = &self.code[self.byte_cursor..];
    for (rel_byte, ch) in rest.char_indices() {
      let next_u16 = self.u16_cursor + ch.len_utf16() as u32;
      if next_u16 > target_u16 {
        if round_up {
          self.u16_cursor = next_u16;
          self.byte_cursor += rel_byte + ch.len_utf8();
        } else {
          self.byte_cursor += rel_byte;
        }
        return self.byte_cursor;
      }
      self.u16_cursor = next_u16;
      if self.u16_cursor == target_u16 {
        self.byte_cursor += rel_byte + ch.len_utf8();
        return self.byte_cursor;
      }
    }
    self.byte_cursor = self.code.len();
    self.byte_cursor
  }

  /// Extract `&code[start_u16..end_u16]` in amortized O(end - start) time,
  /// matching `utf16_slice` surrogate-pair snapping semantics.
  fn slice(&mut self, start_u16: u32, end_u16: u32) -> &'a str {
    if end_u16 <= start_u16 {
      return "";
    }
    let lo = self.advance_to(start_u16, false);
    let hi = self.advance_to(end_u16, true).max(lo);
    &self.code[lo..hi]
  }
}

fn is_type_keyword(seg: &str) -> bool {
  matches!(
    seg,
    "bool"
      | "byte"
      | "char"
      | "double"
      | "float"
      | "int"
      | "long"
      | "short"
      | "signed"
      | "unsigned"
      | "void"
      | "boolean"
      | "string"
  )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HighlightSpanKind {
  Plain,
  Role(mica_md::highlight::Role),
  TypeKeyword,
  Preedit,
}

fn push_segment_with_preedit<'a>(
  out: &mut Vec<(&'a str, HighlightSpanKind)>,
  slice: &'a str,
  seg: (u32, u32),
  kind: HighlightSpanKind,
  preedit: &mut Option<(u32, &'a str)>,
) {
  let (seg_start, seg_end) = seg;
  if let Some((poff, comp)) = *preedit
    && poff >= seg_start
    && poff <= seg_end
  {
    *preedit = None;
    let rel_u16 = poff - seg_start;
    let mut local = Utf16CodeScanner::new(slice);
    let split_at = local.advance_to(rel_u16, true);
    let (before, after) = slice.split_at(split_at);
    if !before.is_empty() {
      out.push((before, kind));
    }
    out.push((comp, HighlightSpanKind::Preedit));
    if !after.is_empty() {
      out.push((after, kind));
    }
    return;
  }
  if !slice.is_empty() {
    out.push((slice, kind));
  }
}

fn collect_highlighted_code_spans<'a>(
  code: &'a str,
  lang: &str,
  preedit: Option<(u32, &'a str)>,
) -> Vec<(&'a str, HighlightSpanKind)> {
  let total_u16 = utf16_len(code);
  let mut pending_preedit = preedit
    .filter(|(_, s)| !s.is_empty())
    .map(|(off, s)| (off.min(total_u16), s));
  let mut out = Vec::new();
  if code.is_empty() {
    if let Some((_, comp)) = pending_preedit {
      out.push((comp, HighlightSpanKind::Preedit));
    }
    return out;
  }
  // Skip tokenizing gigantic snippets (>12KB) to keep 60fps virtual scrolling.
  if code.len() > 12_000 {
    push_segment_with_preedit(
      &mut out,
      code,
      (0, total_u16),
      HighlightSpanKind::Plain,
      &mut pending_preedit,
    );
    if let Some((_, comp)) = pending_preedit {
      out.push((comp, HighlightSpanKind::Preedit));
    }
    return out;
  }
  let tokens = mica_md::highlight::highlight_code(code, lang);
  if tokens.is_empty() {
    push_segment_with_preedit(
      &mut out,
      code,
      (0, total_u16),
      HighlightSpanKind::Plain,
      &mut pending_preedit,
    );
    if let Some((_, comp)) = pending_preedit {
      out.push((comp, HighlightSpanKind::Preedit));
    }
    return out;
  }
  let mut scanner = Utf16CodeScanner::new(code);
  let mut cursor = 0u32;
  for tok in tokens {
    let s = tok.start.max(cursor).min(total_u16);
    let e = tok.end.min(total_u16);
    if s > cursor {
      let gap = scanner.slice(cursor, s);
      push_segment_with_preedit(
        &mut out,
        gap,
        (cursor, s),
        HighlightSpanKind::Plain,
        &mut pending_preedit,
      );
    }
    if e > s {
      let seg = scanner.slice(s, e);
      if !seg.is_empty() {
        let kind = match tok.role {
          mica_md::highlight::Role::Keyword if is_type_keyword(seg) => {
            HighlightSpanKind::TypeKeyword
          }
          role => HighlightSpanKind::Role(role),
        };
        push_segment_with_preedit(&mut out, seg, (s, e), kind, &mut pending_preedit);
      }
    }
    cursor = cursor.max(e);
  }
  if cursor < total_u16 {
    let tail = scanner.slice(cursor, total_u16);
    push_segment_with_preedit(
      &mut out,
      tail,
      (cursor, total_u16),
      HighlightSpanKind::Plain,
      &mut pending_preedit,
    );
  }
  if let Some((_, comp)) = pending_preedit {
    out.push((comp, HighlightSpanKind::Preedit));
  }
  out
}

fn render_highlighted_code_text(
  code: &str,
  lang: &str,
  wrap: bool,
  font_px: f32,
  line_h: f32,
  dark_mode: Signal<bool>,
  preedit: Option<&(u32, String)>,
) -> Text {
  let p = palette(dark_mode.get());
  let mut root = text("")
    .text_size(px(font_px))
    .line_height(px(line_h))
    .font_family(crate::mica_theme::CODE_MONO_FONT_FAMILY)
    .text_color(p.text_primary);
  root = if wrap {
    root.w_full().whitespace_normal()
  } else {
    root.min_w(relative(1.0)).whitespace_nowrap()
  };
  let preedit_ref = preedit.map(|(off, s)| (*off, s.as_str()));
  for (seg, kind) in collect_highlighted_code_spans(code, lang, preedit_ref) {
    root = match kind {
      HighlightSpanKind::Plain => plain_code(root, seg, &p),
      HighlightSpanKind::Preedit => push_code_preedit_span(root, seg, &p),
      HighlightSpanKind::TypeKeyword => {
        root.child(text(seg.to_owned()).text_color(p.code_type.unwrap_or(p.code_keyword)))
      }
      HighlightSpanKind::Role(role) => {
        let color = match role {
          mica_md::highlight::Role::Keyword => p.code_keyword,
          mica_md::highlight::Role::String => p.code_string,
          mica_md::highlight::Role::Comment => p.code_comment,
          mica_md::highlight::Role::Number => p.code_number,
          mica_md::highlight::Role::Function => p.code_function,
          mica_md::highlight::Role::Key => p.code_key,
        };
        root.child(text(seg.to_owned()).text_color(color))
      }
    };
  }
  if !code.is_empty() && code.ends_with('\n') {
    root = root.child(text("\u{200B}"));
  }
  root
}

#[cfg(test)]
mod tests {
  use super::*;
  use mica_editor::utf16::utf16_slice;

  #[test]
  fn code_language_lookup_handles_aliases_and_display_labels() {
    assert_eq!(code_language_badge_label("sh"), "Shell");
    assert_eq!(code_language_badge_label("bash"), "Bash");
    assert_eq!(code_language_badge_label("plain"), "纯文本");
    assert_eq!(code_language_badge_label("auto"), "纯文本");
    assert_eq!(code_language_badge_label(""), "纯文本");
    assert_eq!(code_language_badge_label("customlang"), "customlang");
    assert!(
      !CODE_LANGUAGES
        .iter()
        .any(|o| o.id == "auto" || o.label == "自动识别"),
      "auto-detect is a background capability and must not appear in the language picker"
    );

    let shell = CODE_LANGUAGES.iter().find(|o| o.id == "shell").unwrap();
    assert!(code_language_is_selected(shell, "sh"));
    assert!(code_language_is_selected(shell, "Shell"));
    assert!(code_language_matches_query(shell, "sh"));
    assert!(code_language_matches_query(shell, "shell"));

    let cpp = CODE_LANGUAGES.iter().find(|o| o.id == "cpp").unwrap();
    assert!(code_language_matches_query(cpp, "c++"));
    assert!(code_language_matches_query(cpp, "cpp"));

    let plain = CODE_LANGUAGES.iter().find(|o| o.id == "plain").unwrap();
    assert!(code_language_matches_query(plain, "纯文本"));
    assert!(code_language_matches_query(plain, "txt"));

    // Every concrete language in `mica_md::highlight::code_languages()` must be
    // reachable in the UI picker `CODE_LANGUAGES` (no hidden engine languages).
    for engine_lang in mica_md::highlight::code_languages() {
      if matches!(engine_lang.as_str(), "auto" | "plaintext") {
        continue;
      }
      assert!(
        CODE_LANGUAGES
          .iter()
          .any(|opt| opt.id == engine_lang || opt.aliases.contains(&engine_lang.as_str())),
        "engine language `{engine_lang}` is missing from UI picker CODE_LANGUAGES"
      );
    }
  }

  #[test]
  fn single_pass_highlight_scanner_matches_utf16_slice_with_cjk_emoji_types_and_preedit() {
    let code = "int count = 42; // 注释😀\nreturn \"hello🌍\";\n";
    let total = utf16_len(code);
    let tokens = mica_md::highlight::highlight_code(code, "cpp");
    assert!(!tokens.is_empty());

    // 1. Verify single-pass scanner matches `utf16_slice` for every gap and token.
    let mut scanner = Utf16CodeScanner::new(code);
    let mut cursor = 0u32;
    let mut reconstructed = String::new();
    for tok in &tokens {
      let s = tok.start.max(cursor).min(total);
      let e = tok.end.min(total);
      if s > cursor {
        let gap = scanner.slice(cursor, s);
        assert_eq!(gap, utf16_slice(code, cursor, s));
        reconstructed.push_str(gap);
      }
      if e > s {
        let seg = scanner.slice(s, e);
        assert_eq!(seg, utf16_slice(code, s, e));
        reconstructed.push_str(seg);
      }
      cursor = cursor.max(e);
    }
    if cursor < total {
      let tail = scanner.slice(cursor, total);
      assert_eq!(tail, utf16_slice(code, cursor, total));
      reconstructed.push_str(tail);
    }
    assert_eq!(reconstructed, code);

    // 2. Verify keyword vs type-keyword classification.
    let spans = collect_highlighted_code_spans(code, "cpp", None);
    assert!(
      spans
        .iter()
        .any(|&(s, k)| s == "int" && k == HighlightSpanKind::TypeKeyword),
      "expected `int` to be classified as TypeKeyword: {spans:?}"
    );
    assert!(
      spans
        .iter()
        .any(|&(s, k)| s == "return"
          && k == HighlightSpanKind::Role(mica_md::highlight::Role::Keyword)),
      "expected `return` to be classified as Keyword: {spans:?}"
    );
    let joined: String = spans.iter().map(|(s, _)| *s).collect();
    assert_eq!(joined, code);

    // 3. Verify IME preedit splits inside a token, inside a plain gap, and at end.
    let mid_return = utf16_len("int count = 42; // 注释😀\nret");
    let with_pre = collect_highlighted_code_spans(code, "cpp", Some((mid_return, "中文")));
    assert_eq!(
      with_pre
        .iter()
        .filter(|(_, k)| *k == HighlightSpanKind::Preedit)
        .count(),
      1
    );
    let combined: String = with_pre.iter().map(|(s, _)| *s).collect();
    assert_eq!(
      combined,
      "int count = 42; // 注释😀\nret中文urn \"hello🌍\";\n"
    );

    let at_end = collect_highlighted_code_spans(code, "cpp", Some((total + 10, "尾")));
    assert_eq!(at_end.last(), Some(&("尾", HighlightSpanKind::Preedit)));
  }
}
