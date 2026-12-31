//! `Home` / `End` inside a focused table cell (`CAP-05-09`).
//!
//! The cell's input proxy is one pixel wide so the IME candidate window stays at the
//! caret, which puts every character on a visual line of its own: the platform's own
//! `Home` / `End` would move by one character. The cell moves by logical line instead.
//!
//! `set_selection` cannot say which end of a selection moves, so after `Shift+Home` the
//! platform would extend the wrong end. While such a backward selection stands, the
//! cell also handles `Shift+Left` / `Shift+Right` (and by word with `Ctrl`).

use mica_editor::utf16::{utf16_len, utf16_next_boundary, utf16_prev_boundary, utf16_slice};
use nsh_core::{element::ElementRef, keymap::When, prelude::*};

use crate::editor_keys::{next_word_boundary, prev_word_boundary};

/// Text selection state of one table cell.
#[derive(Clone, Copy)]
pub(crate) struct CellSelection {
  pub text: Signal<String>,
  pub preedit: Signal<Option<(u32, String)>>,
  pub desired: Signal<(u32, u32)>,
  pub visual: Signal<(u32, u32)>,
  pub push_rev: Signal<u64>,
  pub blink_reset_rev: Signal<u64>,
  /// The end of `visual` that stays put when the selection is extended.
  pub anchor: Signal<u32>,
  /// `visual` was pushed to the input by [`Self::extend_to`] with its moving end first.
  pub backward: Signal<bool>,
  pub input: ElementRef,
}

#[derive(Clone, Copy)]
enum Move {
  LineStart,
  LineEnd,
  Left { word: bool },
  Right { word: bool },
}

impl CellSelection {
  /// The input reported `reported`: anything but the echo of our own push means the
  /// platform moved the selection and knows its direction again.
  pub fn platform_reported(&self, reported: (u32, u32)) {
    if reported != self.visual.get_untracked() && self.backward.get_untracked() {
      self.backward.set(false);
    }
  }

  fn extend_to(&self, anchor: u32, focus: u32) {
    let range = (anchor.min(focus), anchor.max(focus));
    self.anchor.set(anchor);
    self.desired.set(range);
    self.visual.set(range);
    self.backward.set(focus < anchor);
    self.push_rev.update(|v| *v = v.wrapping_add(1));
    self.blink_reset_rev.update(|v| *v = v.wrapping_add(1));
    self.input.set_selection(range.0, range.1);
  }

  fn apply(&self, to: Move, shift: bool) {
    // The keys belong to the input method while it composes.
    if self.preedit.get_untracked().is_some() {
      return;
    }
    let text = self.text.get_untracked();
    let len = utf16_len(&text);
    let (start, end) = self.visual.get_untracked();
    let (start, end) = (start.min(len), end.min(len));
    let anchor = kept_anchor(self.anchor.get_untracked(), (start, end));
    let focus = if anchor == start { end } else { start };
    let next = match to {
      Move::LineStart => line_start(&text, focus),
      Move::LineEnd => line_end(&text, focus),
      Move::Left { .. } if focus == 0 => 0,
      Move::Left { word: true } => prev_word_boundary(&text, focus),
      Move::Left { word: false } => utf16_prev_boundary(&text, focus),
      Move::Right { .. } if focus >= len => len,
      Move::Right { word: true } => next_word_boundary(&text, focus),
      Move::Right { word: false } => utf16_next_boundary(&text, focus),
    };
    self.extend_to(if shift { anchor } else { next }, next);
  }
}

/// The anchor after the selection became `sel`: the end that did not move, else its start.
fn kept_anchor(anchor: u32, sel: (u32, u32)) -> u32 {
  if anchor == sel.1 { sel.1 } else { sel.0 }
}

/// The caret after an edit at `sel` turned `prev` into `next`. The platform reports the
/// text first and the caret after it; a cell that is drawn anew in between starts from here.
pub(crate) fn caret_after_edit(prev: &str, sel: (u32, u32), next: &str) -> u32 {
  let (prev_len, len) = (utf16_len(prev), utf16_len(next));
  let end = sel.1.min(prev_len);
  let kept_tail = utf16_slice(prev, end, prev_len);
  let caret = len.saturating_sub(prev_len - end);
  if utf16_slice(next, caret, len) == kept_tail {
    caret
  } else {
    sel.0.min(len) // Deleted forwards.
  }
}

fn line_start(text: &str, offset: u32) -> u32 {
  let before = utf16_slice(text, 0, offset);
  before.rfind('\n').map_or(0, |i| utf16_len(&before[..=i]))
}

fn line_end(text: &str, offset: u32) -> u32 {
  let after = utf16_slice(text, offset, utf16_len(text));
  offset + utf16_len(after.split('\n').next().unwrap_or_default())
}

/// Binds the keys for as long as the calling scope (the active cell) lives.
pub(crate) fn bind_cell_selection_keys(cell: CellSelection) {
  effect(move || {
    let sel = cell.visual.get();
    let anchor = cell.anchor.get_untracked();
    let kept = kept_anchor(anchor, sel);
    if kept != anchor {
      cell.anchor.set(kept);
    }
  });
  for (stroke, to, shift) in [
    ("home", Move::LineStart, false),
    ("shift+home", Move::LineStart, true),
    ("end", Move::LineEnd, false),
    ("shift+end", Move::LineEnd, true),
  ] {
    bind(cell, stroke, to, shift);
  }
  effect(move || {
    if !cell.backward.get() {
      return;
    }
    for (stroke, to) in [
      ("shift+left", Move::Left { word: false }),
      ("shift+right", Move::Right { word: false }),
      ("ctrl+shift+left", Move::Left { word: true }),
      ("ctrl+shift+right", Move::Right { word: true }),
    ] {
      bind(cell, stroke, to, true);
    }
  });
}

fn bind(cell: CellSelection, stroke: &'static str, to: Move, shift: bool) {
  on_key_with(
    stroke,
    KeyOptions {
      when: When::Always,
      repeat: true,
      for_focus: true,
      ..KeyOptions::default()
    },
    move |_| cell.apply(to, shift),
  );
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn line_edges_stop_at_hard_breaks_and_count_utf16() {
    let text = "ab😀\n中文\n";
    assert_eq!((line_start(text, 2), line_end(text, 2)), (0, 4));
    assert_eq!((line_start(text, 4), line_end(text, 4)), (0, 4));
    assert_eq!((line_start(text, 5), line_end(text, 5)), (5, 7));
    assert_eq!((line_start(text, 7), line_end(text, 7)), (5, 7));
    assert_eq!((line_start(text, 8), line_end(text, 8)), (8, 8));
    assert_eq!((line_start("", 0), line_end("", 0)), (0, 0));
  }

  #[test]
  fn regression_the_caret_follows_the_text_before_the_platform_reports_it() {
    assert_eq!(caret_after_edit("one", (3, 3), "oneX"), 4);
    assert_eq!(caret_after_edit("a中😀b", (4, 4), "a中😀文字b"), 6);
    assert_eq!(caret_after_edit("abcd", (1, 3), "aXd"), 2, "replaced");
    assert_eq!(caret_after_edit("abc", (3, 3), "ab"), 2, "backspace");
    assert_eq!(caret_after_edit("abc", (1, 1), "ac"), 1, "delete");
    assert_eq!(caret_after_edit("abc", (0, 3), ""), 0);
  }

  #[test]
  fn anchor_is_the_end_that_did_not_move() {
    assert_eq!(kept_anchor(4, (4, 6)), 4);
    assert_eq!(kept_anchor(4, (2, 4)), 4);
    assert_eq!(kept_anchor(4, (7, 7)), 7);
    assert_eq!(kept_anchor(4, (0, 9)), 0);
  }
}
