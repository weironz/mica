//! Interface language in the views. The words live in [`mica_client::i18n`];
//! this module applies them where text reaches the screen.
//!
//! [`text`] and [`ui`] translate every `&'static str` they are given (those
//! are always ours) and leave `String`s alone (those may be the user's), and
//! follow the language setting live. Everything else uses `t!` / `tf!`.

use std::{rc::Rc, sync::Arc};

pub use mica_client::i18n::{is_message, is_zh, stored_label};
pub use mica_client::{t, tf};
use nsh_core::{
  element::{Reactive, SharedString, Text},
  prelude::*,
};

/// Follows the language setting on this thread, and in workers when `process`.
pub fn install(locale_zh: Signal<bool>, process: bool) {
  mica_client::i18n::follow(move || {
    // A browser callback runs on this thread with no runtime entered, where
    // touching a signal panics.
    nsh_core::element::engine_id()?;
    locale_zh.try_get()
  });
  if process {
    effect(move || mica_client::i18n::set_process_zh(locale_zh.get()));
  }
}

/// Text on its way to the screen.
pub enum UiText {
  Ours(&'static str),
  Theirs(SharedString),
}

macro_rules! ui_text {
  ($($from:ty => |$v:ident| $to:expr),* $(,)?) => {$(
    impl From<$from> for UiText {
      fn from($v: $from) -> Self { $to }
    }
    impl UiSource for $from {
      fn into_source(self) -> Source { Source::Fixed(self.into()) }
    }
  )*};
}
ui_text! {
  &'static str => |v| UiText::Ours(v),
  String => |v| UiText::Theirs(v.into()),
  SharedString => |v| UiText::Theirs(v),
  Arc<str> => |v| UiText::Theirs(v.into()),
}

/// What a string from [`UiText`] can become: what the setters take.
pub trait UiTarget: 'static {
  fn from_static(s: &'static str) -> Self;
  fn from_shared(s: SharedString) -> Self;
}
impl UiTarget for SharedString {
  fn from_static(s: &'static str) -> Self {
    s.into()
  }
  fn from_shared(s: SharedString) -> Self {
    s
  }
}
impl UiTarget for String {
  fn from_static(s: &'static str) -> Self {
    s.into()
  }
  fn from_shared(s: SharedString) -> Self {
    s.to_string()
  }
}

impl<T: UiTarget> UiTarget for Option<T> {
  fn from_static(s: &'static str) -> Self {
    Some(T::from_static(s))
  }
  fn from_shared(s: SharedString) -> Self {
    Some(T::from_shared(s))
  }
}

impl UiText {
  fn show<T: UiTarget>(self) -> T {
    match self {
      UiText::Ours(s) => T::from_static(t!(s)),
      UiText::Theirs(s) => T::from_shared(s),
    }
  }
}

pub enum Source {
  Fixed(UiText),
  Live(Rc<dyn Fn() -> UiText>),
}

/// A string, a signal of one, or a closure returning one.
pub trait UiSource {
  fn into_source(self) -> Source;
}
impl<F: Fn() -> U + 'static, U: Into<UiText>> UiSource for F {
  fn into_source(self) -> Source {
    Source::Live(Rc::new(move || self().into()))
  }
}
impl<U: Clone + Into<UiText> + 'static> UiSource for Signal<U> {
  fn into_source(self) -> Source {
    Source::Live(Rc::new(move || self.get().into()))
  }
}
impl<U: Clone + Into<UiText> + 'static> UiSource for Memo<U> {
  fn into_source(self) -> Source {
    Source::Live(Rc::new(move || self.get().into()))
  }
}

/// For setters that show or speak text: `.accessibility_label(ui("保存"))`.
pub fn ui<T: UiTarget>(source: impl UiSource) -> Reactive<T> {
  match source.into_source() {
    Source::Fixed(UiText::Ours(s)) if mica_client::i18n::english(s).is_some() => {
      Reactive::Bound(Rc::new(move || T::from_static(t!(s))))
    }
    Source::Fixed(v) => Reactive::Static(v.show()),
    Source::Live(f) => Reactive::Bound(Rc::new(move || f().show())),
  }
}

/// `nsh_core`'s `text`, in the interface language.
pub fn text(content: impl UiSource) -> Text {
  nsh_core::prelude::text(ui::<SharedString>(content))
}

/// A workspace's name for display: the names Mica gives a new local workspace
/// follow the interface language, a name the user chose stays as written.
pub fn workspace_label(name: &str) -> String {
  if matches!(name, "Mica 本地工作区" | "本地工作区") {
    stored_label(name)
  } else {
    name.to_string()
  }
}

/// A starter board with its sample text in the interface language.
pub fn starter_board_json(template: &str) -> String {
  let json = mica_board::starter_board_json(template);
  if is_zh() {
    return json;
  }
  let Ok(mut board) = mica_board::BoardSnapshot::parse_json(&json) else {
    return json;
  };
  board.title = stored_label(&board.title);
  for node in &mut board.nodes {
    node.text = stored_label(&node.text);
  }
  for edge in &mut board.edges {
    edge.label = stored_label(&edge.label);
  }
  board.to_compact_json()
}

#[cfg(test)]
mod tests {
  use super::*;

  /// Browser callbacks (IndexedDB, locks) run on the UI thread with no
  /// reactive runtime entered, and report errors as text too.
  #[test]
  fn text_can_be_looked_up_outside_the_reactive_runtime() {
    let rt = nsh_core::element::Runtime::default();
    let entered = rt.enter();
    install(signal(false), false);
    assert_eq!(t!("保存"), "Save");
    drop(entered);
    // The setting is out of reach here: the process's language is used.
    assert_eq!(t!("保存"), "保存");
  }
}
