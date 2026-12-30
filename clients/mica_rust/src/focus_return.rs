//! Gives the keyboard focus back to the field the user was writing in (CAP-01-14).
//!
//! Every platform takes the focus off a text field when something else is pressed or a
//! dialog opens, and none gives it back. The page then ignores typing, and on Windows the
//! input method is switched off with it, since it is only on while a field has the focus.

use std::{cell::Cell, rc::Rc};

use mica_editor::DocSelection;
use nsh_core::{element::ElementRef, prelude::*};
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq)]
struct Writer {
  field: ElementRef,
  /// The text's own caret, when the field only stands in for it.
  caret: Option<Signal<Option<DocSelection>>>,
  page: Option<Uuid>,
}

/// Shared by the app shell and the editors it shows (as a context).
#[derive(Clone, Copy)]
pub(crate) struct FocusReturn {
  page: Signal<Option<Uuid>>,
  reading_mode: Signal<bool>,
  /// The field that last took the focus to write in the page; `None` when it was reached by
  /// touch, where focusing it again would raise the on-screen keyboard.
  writer: Signal<Option<Writer>>,
  /// Overlays showing right now.
  open: Signal<usize>,
}

impl FocusReturn {
  pub(crate) fn new(page: Signal<Option<Uuid>>, reading_mode: Signal<bool>) -> Self {
    Self {
      page,
      reading_mode,
      writer: signal(None),
      open: signal(0),
    }
  }

  /// `field` took the focus; `caret` is the text's selection when the field only stands in for
  /// it. Once that is cleared (a click in the margin), there is nothing to come back to.
  pub(crate) fn writing_in(
    self,
    field: ElementRef,
    caret: Option<Signal<Option<DocSelection>>>,
    by_touch: bool,
  ) {
    let by_touch = by_touch || cfg!(any(target_os = "android", target_os = "ios"));
    self.writer.set((!by_touch).then(|| Writer {
      field,
      caret,
      page: self.page.get_untracked(),
    }));
  }

  /// Focuses that field again, unless an overlay shows or the page changed by then. A field
  /// that opens in the meantime focuses itself after its layout, so it wins.
  pub(crate) fn give_back(self) {
    let Some(asked) = self.writer.get_untracked() else {
      return;
    };
    spawn(async move {
      // Not a timer: one that is due runs inside the key's own dispatch, and Escape unfocuses
      // the field it was pressed in only after the shortcuts have closed the dialog.
      next_frame().await;
      if self.open.try_get() == Some(0)
        && self.writer.try_get() == Some(Some(asked))
        && self.reading_mode.try_get() == Some(false)
        && self.page.try_get() == Some(asked.page)
        && asked
          .caret
          .is_none_or(|caret| caret.try_get().is_some_and(|sel| sel.is_some()))
      {
        asked.field.focus();
      }
    });
  }

  /// Gives the focus back whenever `open` turns false.
  pub(crate) fn after(self, open: impl Fn() -> bool + 'static) {
    let counted = Rc::new(Cell::new(false));
    let left = counted.clone();
    effect(move || {
      let now = open();
      if now == counted.get() {
        return;
      }
      counted.set(now);
      if now {
        self.open.update(|n| *n += 1);
      } else {
        self.open.update(|n| *n = n.saturating_sub(1));
        self.give_back();
      }
    });
    cleanup(move || {
      if left.get()
        && let Some(n) = self.open.try_get()
      {
        let _ = self.open.try_set(n.saturating_sub(1));
        self.give_back();
      }
    });
  }

  /// Gives the focus back whenever `shown` changes: a pane's toggle leaves the writer writing.
  pub(crate) fn after_toggle(self, shown: Signal<bool>) {
    let last = signal(shown.get_untracked());
    effect(move || {
      let now = shown.get();
      if last.get_untracked() != now {
        last.set(now);
        self.give_back();
      }
    });
  }
}

/// [`FocusReturn::after`] from inside the page's own menus; nothing outside the app shell.
pub(crate) fn return_focus_after(open: impl Fn() -> bool + 'static) {
  if let Some(focus) = use_context::<FocusReturn>() {
    focus.after(open);
  }
}
