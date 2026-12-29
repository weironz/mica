//! Inline mark runs, quote group edges, emoji segmentation, chips, and divider renderer.

use super::*;
use crate::i18n::text;

/// Determine whether a `quote` block joins seamlessly with the previous/next
/// `quote` block in the same group (no `qbreak`, same indent/list nesting, and
/// not starting a separate callout).
pub(crate) fn quote_group_edges(
  prev: Option<&EditorBlock>,
  cur: &EditorBlock,
  next: Option<&EditorBlock>,
) -> (bool, bool) {
  if cur.kind != "quote" {
    return (false, false);
  }
  let indent_of = |b: &EditorBlock| b.data.get("indent").and_then(Value::as_u64).unwrap_or(0);
  let li_of = |b: &EditorBlock| b.data.get("li").and_then(Value::as_u64);
  let qbreak_of = |b: &EditorBlock| {
    b.data
      .get("qbreak")
      .and_then(Value::as_bool)
      .unwrap_or(false)
  };
  let has_callout = |b: &EditorBlock| {
    b.data
      .get("alert")
      .and_then(Value::as_str)
      .and_then(CalloutKind::from_attr)
      .is_some()
  };

  let cur_ind = indent_of(cur);
  let cur_li = li_of(cur);
  let from_prev = !qbreak_of(cur)
    && !has_callout(cur)
    && prev.is_some_and(|p| p.kind == "quote" && indent_of(p) == cur_ind && li_of(p) == cur_li);
  let to_next = next.is_some_and(|n| {
    n.kind == "quote"
      && !qbreak_of(n)
      && !has_callout(n)
      && indent_of(n) == cur_ind
      && li_of(n) == cur_li
  });
  (from_prev, to_next)
}

pub(super) fn quote_edges_at(bridge: &MicaDocumentBridge, idx: usize) -> (bool, bool) {
  let Some(cur) = bridge.block_at(idx) else {
    return (false, false);
  };
  let prev = idx.checked_sub(1).and_then(|i| bridge.block_at(i));
  let next = bridge.block_at(idx + 1);
  quote_group_edges(prev.as_ref(), &cur, next.as_ref())
}

#[derive(Clone)]
pub(crate) struct InlineRun {
  pub(crate) text: String,
  pub(crate) model_start: u32,
  pub(crate) model_end: u32,
  pub(super) bold: bool,
  pub(super) italic: bool,
  pub(super) strike: bool,
  pub(super) highlight: bool,
  pub(super) underline: bool,
  pub(crate) code: bool,
  pub(super) link: bool,
  pub(crate) math: bool,
  pub(super) footnote: bool,
  pub(super) preedit: bool,
  /// True for keycap emoji (`1️⃣`..`9️⃣`, `#️⃣`, `*️⃣`) and Variation Selector-16
  /// (`U+FE0F`) emoji clusters that must be assigned an explicit color emoji font
  /// family so Windows DirectWrite does not split the base glyph onto `Segoe UI`.
  pub(super) emoji: bool,
}

/// Split a text slice into `(segment, is_emoji_cluster)` parts without altering
/// a single character or UTF-16 offset. Fast-paths to a single non-emoji slice
/// whenever neither `U+20E3` (Combining Enclosing Keycap) nor `U+FE0F` (VS16)
/// appears.
pub(crate) fn split_emoji_font_segments(s: &str) -> Vec<(&str, bool)> {
  if s.is_empty() {
    return Vec::new();
  }
  if !s.contains('\u{20E3}') && !s.contains('\u{FE0F}') {
    return vec![(s, false)];
  }
  let mut out: Vec<(&str, bool)> = Vec::new();
  let mut plain_start = 0usize;
  let mut idx = 0usize;
  while idx < s.len() {
    let rest = &s[idx..];
    let Some(ch) = rest.chars().next() else {
      break;
    };
    let ch_len = ch.len_utf8();
    let after_ch = &rest[ch_len..];
    let emoji_len: Option<usize> = if matches!(ch, '0'..='9' | '#' | '*') {
      if let Some(after_vs) = after_ch.strip_prefix('\u{FE0F}') {
        after_vs
          .starts_with('\u{20E3}')
          .then_some(ch_len + '\u{FE0F}'.len_utf8() + '\u{20E3}'.len_utf8())
      } else if after_ch.starts_with('\u{20E3}') {
        Some(ch_len + '\u{20E3}'.len_utf8())
      } else {
        None
      }
    } else if ch >= '\u{0080}'
      && ch != '\u{FE0F}'
      && ch != '\u{200D}'
      && after_ch.starts_with('\u{FE0F}')
    {
      let mut len = ch_len + '\u{FE0F}'.len_utf8();
      // Keep ZWJ emoji chains (e.g. `❤️‍🔥`, `🏳️‍🌈`, `⛹️‍♀️`) intact in one run.
      while let Some(after_zwj) = rest[len..].strip_prefix('\u{200D}') {
        let Some(next_c) = after_zwj.chars().next() else {
          break;
        };
        len += '\u{200D}'.len_utf8() + next_c.len_utf8();
        while let Some(mod_c) = rest[len..].chars().next() {
          if mod_c == '\u{FE0F}' || matches!(mod_c, '\u{1F3FB}'..='\u{1F3FF}') {
            len += mod_c.len_utf8();
          } else {
            break;
          }
        }
      }
      Some(len)
    } else {
      None
    };

    if let Some(elen) = emoji_len {
      if plain_start < idx {
        out.push((&s[plain_start..idx], false));
      }
      let seg = &s[idx..idx + elen];
      if let Some((prev, true)) = out.last_mut() {
        let start = prev.as_ptr() as usize - s.as_ptr() as usize;
        *prev = &s[start..idx + elen];
      } else {
        out.push((seg, true));
      }
      idx += elen;
      plain_start = idx;
    } else {
      idx += ch_len;
    }
  }
  if plain_start < s.len() {
    out.push((&s[plain_start..], false));
  }
  out
}

pub(crate) fn build_inline_runs(
  text: &str,
  marks: &[EditorMark],
  preedit: Option<&(usize, u32, String)>,
) -> Vec<InlineRun> {
  let total = utf16_len(text) as u32;
  if total == 0 && preedit.is_none() {
    return Vec::new();
  }
  let mut cuts = vec![0u32, total];
  let math_ranges: Vec<(u32, u32)> = marks
    .iter()
    .filter(|m| m.kind == "math" && m.end > m.start)
    .map(|m| (m.start.min(total), m.end.min(total)))
    .filter(|(s, e)| s < e)
    .collect();
  for m in marks {
    let s = m.start.min(total);
    let e = m.end.min(total);
    if s < e {
      let allow = |pt: u32| {
        m.kind == "math"
          || m.kind == "code"
          || !math_ranges.iter().any(|&(ms, me)| pt > ms && pt < me)
      };
      if allow(s) {
        cuts.push(s);
      }
      if allow(e) {
        cuts.push(e);
      }
    }
  }
  if let Some((_, poff, _)) = preedit {
    cuts.push((*poff).min(total));
  }
  cuts.sort_unstable();
  cuts.dedup();

  let mut runs = Vec::new();
  for win in cuts.windows(2) {
    let (a, b) = (win[0], win[1]);
    if let Some((_, poff, ptxt)) = preedit
      && *poff == a
      && !ptxt.is_empty()
    {
      runs.push(InlineRun {
        text: ptxt.clone(),
        model_start: a,
        model_end: a,
        bold: false,
        italic: false,
        strike: false,
        highlight: false,
        underline: true,
        code: false,
        link: false,
        math: false,
        footnote: false,
        preedit: true,
        emoji: false,
      });
    }
    if a == b {
      continue;
    }
    let slice = utf16_slice(text, a, b);
    if slice.is_empty() {
      continue;
    }
    let mut base = InlineRun {
      text: String::new(),
      model_start: a,
      model_end: b,
      bold: false,
      italic: false,
      strike: false,
      highlight: false,
      underline: false,
      code: false,
      link: false,
      math: false,
      footnote: false,
      preedit: false,
      emoji: false,
    };
    for m in marks {
      if m.start <= a && m.end >= b {
        match m.kind.as_str() {
          "bold" => base.bold = true,
          "italic" => base.italic = true,
          "strike" => base.strike = true,
          "highlight" => base.highlight = true,
          "underline" => base.underline = true,
          "code" => base.code = true,
          "link" => base.link = true,
          "math" => base.math = true,
          "footnote" => base.footnote = true,
          _ => {}
        }
      }
    }
    if base.math && !base.code {
      let mut r = base;
      r.text = slice.to_owned();
      runs.push(r);
    } else {
      let mut cur = a;
      for (seg, is_emoji) in split_emoji_font_segments(slice) {
        let next = cur.saturating_add(utf16_len(seg));
        let mut r = base.clone();
        r.text = seg.to_owned();
        r.model_start = cur;
        r.model_end = next;
        r.emoji = is_emoji;
        runs.push(r);
        cur = next;
      }
    }
  }
  if let Some((_, poff, ptxt)) = preedit
    && *poff >= total
    && !ptxt.is_empty()
  {
    runs.push(InlineRun {
      text: ptxt.clone(),
      model_start: total,
      model_end: total,
      bold: false,
      italic: false,
      strike: false,
      highlight: false,
      underline: true,
      code: false,
      link: false,
      math: false,
      footnote: false,
      preedit: true,
      emoji: false,
    });
  }
  runs
}

pub(crate) fn render_inline_span(
  run: InlineRun,
  font_px: f32,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  let mut t = text(run.text);
  if run.emoji {
    // Explicit color emoji font family + Normal weight so DirectWrite shapes
    // keycap (`1️⃣`) and VS16 (`⚠️`, `❤️`) clusters atomically in `Segoe UI Emoji`
    // without splitting onto `Segoe UI` or synthesizing bold distortion.
    t = t
      .font_family(crate::mica_theme::EMOJI_FONT_FAMILY)
      .font_weight(FontWeight::NORMAL);
  } else if run.bold {
    t = t.font_weight(FontWeight::BOLD);
  }
  if run.italic && !run.emoji {
    t = t.italic();
  }
  if run.strike {
    t = t.line_through();
  }
  if run.underline || run.link || run.preedit {
    t = t.underline();
  }
  if run.preedit {
    t = t
      .test_id("mica-ime-preedit")
      .rounded(px(2.0))
      .bg(move || palette(dark_mode.get()).accent_soft);
  }
  if run.footnote {
    t = t
      .align_super()
      .text_size(px((font_px * 0.72).max(10.0)))
      .text_color(move || palette(dark_mode.get()).accent);
  }
  if run.code {
    t = t
      .px(px(3.0))
      .rounded(px(3.0))
      .text_size(px((font_px - 1.0).max(12.5)))
      .text_color(move || palette(dark_mode.get()).inline_code_ink)
      .bg(move || palette(dark_mode.get()).inline_code_bg);
    if !run.emoji {
      t = t.font_family(crate::mica_theme::CODE_MONO_FONT_FAMILY);
    }
  } else if run.math {
    t = t
      .text_color(move || palette(dark_mode.get()).accent)
      .bg(move || palette(dark_mode.get()).accent_soft);
  } else {
    if run.link {
      t = t.text_color(move || palette(dark_mode.get()).link);
    }
    if run.highlight {
      t = t
        .px(px(2.0))
        .rounded(px(2.0))
        .bg(move || palette(dark_mode.get()).highlight_bg);
    }
  }
  t
}

pub(crate) fn mini_chip(
  label: &'static str,
  dark_mode: Signal<bool>,
  on_press: impl Fn() + 'static,
) -> impl IntoElement {
  button()
    .px_2()
    .py_1()
    .rounded(px(4.0))
    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
    .on_press(on_press)
    .child(
      text(label)
        .text_size(px(11.5))
        .text_color(move || palette(dark_mode.get()).text_primary),
    )
}

// ── 7. Table Block (Content-Adaptive Columns + Free Multi-Cell Drag Select) ──

// ── 8. Divider Block ─────────────────────────────────────────────────────────

pub(crate) fn render_divider_block_view(env: &BlockRenderEnv, at: Position) -> impl IntoElement {
  let dark_mode = env.dark_mode;
  let br = env.bridge.clone();
  let sel_sig = env.bridge.selection_signal();
  let marquee_selected = env.marquee_selected;
  let focused_code = env.focused_code_block;
  let focused_cell = env.focused_table_cell;
  let table_sel = env.table_selection;
  let table_drag = env.table_drag_anchor;
  let drag_anchor = env.drag_anchor;
  let blank_marquee_ready = env.body_blank_marquee_ready;
  let marquee_origin_page = env.marquee_origin_page;
  let sink_clear_rev = env.sink_clear_rev;
  let editor_focused = env.editor_focused;
  let touch_sel = env.touch_selection_active;

  let is_atom_selected = computed(move || {
    let idx = at.index();
    sel_sig
      .get()
      .is_some_and(|s| s.is_collapsed() && s.focus_node() == idx)
  });

  // Matches legacy Flutter `DividerRenderer.selectsWholeBlockOnClick`:
  // clicking selects the divider atomically without triggering `ScrollMode::Jump`
  // and paints a rounded selection tint + accent border (zero height shift).
  let select_divider: Rc<dyn Fn()> = {
    let br_sel = br.clone();
    Rc::new(move || {
      let idx = live_index(at);
      focused_code.set(None);
      focused_cell.set(None);
      table_sel.set(None);
      table_drag.set(None);
      marquee_selected.set(None);
      touch_sel.set(false);
      blank_marquee_ready.set(false);
      marquee_origin_page.set(None);
      sink_clear_rev.update(|v| *v = v.wrapping_add(1));
      editor_focused.set(true);
      drag_anchor.set(Some(DocPosition::new(idx, 0)));
      br_sel.set_selection(DocSelection::block_atom(idx));
      br_sel.request_focus();
    })
  };
  let last_pointer_is_touch = env.last_pointer_is_touch;
  let select_on_down = select_divider.clone();
  let select_on_press = select_divider;

  view()
    .test_id("node-view-divider")
    .focusable(false)
    .relative()
    .w_full()
    .py(px(7.0))
    .px(px(4.0))
    .rounded(px(6.0))
    .border_1()
    .border_color(move || {
      if is_atom_selected.get() {
        palette(dark_mode.get()).accent
      } else {
        TRANSPARENT_RGBA
      }
    })
    .bg(move || {
      if is_atom_selected.get() {
        palette(dark_mode.get()).selection_bg
      } else {
        TRANSPARENT_RGBA
      }
    })
    .cursor(nsh_core::Cursor::Pointer)
    .justify_center()
    .on_press_down(move |_: &nsh_core::PressEvent| {
      if !last_pointer_is_touch.get_untracked() {
        select_on_down();
      }
    })
    .on_press(move |_: &nsh_core::PressEvent| select_on_press())
    .child(view().w_full().h(px(1.5)).bg(move || {
      let p = palette(dark_mode.get());
      if is_atom_selected.get() {
        p.accent
      } else {
        p.quote_bar
      }
    }))
    .child(when(
      move || is_atom_selected.get(),
      move || {
        view()
          .test_id("divider-selected-indicator")
          .absolute()
          .inset_0()
          .pointer_events(nsh_core::PointerEvents::None)
      },
    ))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn build_inline_runs_inserts_ime_preedit_inline_and_pushes_trailing_text() {
    let pre = (0usize, 2u32, "wangl".to_string());
    let runs = build_inline_runs("网络实施方", &[], Some(&pre));
    let summary: Vec<(&str, bool)> = runs.iter().map(|r| (r.text.as_str(), r.preedit)).collect();
    assert_eq!(
      summary,
      vec![("网络", false), ("wangl", true), ("实施方", false)]
    );

    // At start of line
    let pre_start = (0usize, 0u32, "ce".to_string());
    let runs_start = build_inline_runs("实施方", &[], Some(&pre_start));
    let summary_start: Vec<(&str, bool)> = runs_start
      .iter()
      .map(|r| (r.text.as_str(), r.preedit))
      .collect();
    assert_eq!(summary_start, vec![("ce", true), ("实施方", false)]);

    // At end of line
    let pre_end = (0usize, 3u32, "ce".to_string());
    let runs_end = build_inline_runs("实施方", &[], Some(&pre_end));
    let summary_end: Vec<(&str, bool)> = runs_end
      .iter()
      .map(|r| (r.text.as_str(), r.preedit))
      .collect();
    assert_eq!(summary_end, vec![("实施方", false), ("ce", true)]);

    // Empty paragraph
    let pre_empty = (0usize, 0u32, "wangl".to_string());
    let runs_empty = build_inline_runs("", &[], Some(&pre_empty));
    let summary_empty: Vec<(&str, bool)> = runs_empty
      .iter()
      .map(|r| (r.text.as_str(), r.preedit))
      .collect();
    assert_eq!(summary_empty, vec![("wangl", true)]);
  }
}
