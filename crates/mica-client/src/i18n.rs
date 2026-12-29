//! Interface language: which one is active, and the English for each fixed
//! Chinese string (`en.tsv`: `Chinese<TAB>English`, with `\n`, `\t` and `\\` escaped).
//!
//! - [`t!`](crate::t) looks up a fixed string.
//! - [`tf!`](crate::tf) formats a sentence with values, written in both
//!   languages where it is used so the compiler checks both.
//!
//! Chinese is the source language: a string with no English is shown as is.

use std::{
  cell::RefCell,
  collections::HashMap,
  rc::Rc,
  sync::{
    OnceLock,
    atomic::{AtomicBool, Ordering},
  },
};

type Follow = Rc<dyn Fn() -> Option<bool>>;

thread_local! {
  /// The UI thread's language setting (a signal read, so views follow it).
  static FOLLOW: RefCell<Option<Follow>> = const { RefCell::new(None) };
}

/// For threads without a UI (workers that report an error as text).
static PROCESS_ZH: AtomicBool = AtomicBool::new(true);

/// Makes this thread's language follow `is_zh` until it returns `None`.
pub fn follow(is_zh: impl Fn() -> Option<bool> + 'static) {
  FOLLOW.with(|f| *f.borrow_mut() = Some(Rc::new(is_zh)));
}

/// The language of the threads that follow no setting.
pub fn set_process_zh(zh: bool) {
  PROCESS_ZH.store(zh, Ordering::Relaxed);
}

/// Whether the interface is in Chinese (otherwise English).
pub fn is_zh() -> bool {
  let follow = FOLLOW.with(|f| f.borrow().clone());
  follow
    .and_then(|f| f())
    .unwrap_or_else(|| PROCESS_ZH.load(Ordering::Relaxed))
}

/// The English for a fixed string, whichever language is active.
pub fn english(zh: &str) -> Option<&'static str> {
  static EN: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
  EN.get_or_init(|| {
    include_str!("i18n/en.tsv")
      .lines()
      .filter_map(|line| line.split_once('\t'))
      .map(|(zh, en)| (unescape(zh), unescape(en)))
      .collect()
  })
  .get(zh)
  .copied()
}

fn unescape(s: &'static str) -> &'static str {
  if !s.contains('\\') {
    return s;
  }
  let mut out = String::with_capacity(s.len());
  let mut chars = s.chars();
  while let Some(c) = chars.next() {
    out.push(match c {
      '\\' => match chars.next() {
        Some('n') => '\n',
        Some('t') => '\t',
        other => other.unwrap_or(c),
      },
      _ => c,
    });
  }
  Box::leak(out.into_boxed_str())
}

/// A fixed string in the active language; use [`t!`](crate::t).
pub fn translate(zh: &'static str) -> &'static str {
  if is_zh() {
    zh
  } else {
    english(zh).unwrap_or(zh)
  }
}

/// For display only: a stored value that may be one of our own Chinese
/// defaults (a board status, a snapshot label). The stored value stays as is.
pub fn stored_label(value: &str) -> String {
  match english(value) {
    Some(en) if !is_zh() => en.to_string(),
    _ => value.to_string(),
  }
}

/// Whether `value` is the fixed string `zh`, in either language. For our own
/// messages that code recognizes after they became text.
pub fn is_message(value: &str, zh: &str) -> bool {
  value == zh || english(zh) == Some(value)
}

/// A fixed interface string in the active language: `t!("保存")`.
#[macro_export]
macro_rules! t {
  ($zh:expr) => {
    $crate::i18n::translate($zh)
  };
}

/// `format!` in the active language: `tf!("共 {n} 项", "{n} items")`.
#[macro_export]
macro_rules! tf {
  ($zh:literal, $en:literal $(, $($arg:tt)*)?) => {
    if $crate::i18n::is_zh() {
      format!($zh $(, $($arg)*)?)
    } else {
      format!($en $(, $($arg)*)?)
    }
  };
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_language_follows_the_setting_and_falls_back_to_chinese() {
    assert_eq!(t!("保存"), "保存");
    let zh = Rc::new(std::cell::Cell::new(false));
    let seen = zh.clone();
    follow(move || Some(seen.get()));
    let n = 3;
    assert_eq!(t!("保存"), "Save");
    assert_eq!(t!("没有译文的句子"), "没有译文的句子");
    assert_eq!(tf!("共 {n} 项", "{n} items"), "3 items");
    assert_eq!(stored_label("待办"), "To do");
    assert_eq!(stored_label("my own status"), "my own status");
    zh.set(true);
    assert_eq!(t!("保存"), "保存");
    assert_eq!(tf!("共 {n} 项", "{n} items"), "共 3 项");
    assert_eq!(stored_label("待办"), "待办");
  }

  #[test]
  fn every_catalog_line_is_one_pair_and_no_key_repeats() {
    let mut seen = std::collections::HashSet::new();
    for (i, line) in include_str!("i18n/en.tsv").lines().enumerate() {
      let parts: Vec<&str> = line.split('\t').collect();
      assert!(
        parts.len() == 2 && !parts[0].is_empty() && !parts[1].is_empty(),
        "en.tsv:{} is not `Chinese<TAB>English`: {line}",
        i + 1
      );
      assert!(
        seen.insert(parts[0]),
        "en.tsv:{} repeats {}",
        i + 1,
        parts[0]
      );
    }
  }
}
