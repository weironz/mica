//! Joins the native, single-line page title to a mouse selection in the block editor.

use mica_editor::{DocPosition, DocSelection, utf16::utf16_len};
use nsh_core::{
  element::{ElementRef, text_measurer},
  geometry::px,
  prelude::*,
};

use crate::{
  editor_bridge::MicaDocumentBridge,
  mica_theme::palette,
  text_geometry::{offset_at_point, selection_rects_for_range, synthesize_wrapped_lines},
};

// Mirrors the auto-wrapping native page title's 30px semibold system font.
pub(super) const TITLE_SIZE: f32 = 30.0;
pub(super) const TITLE_LINE_HEIGHT: f32 = 40.0;

fn title_font() -> String {
  format!(
    "600 {}px system-ui",
    TITLE_SIZE * nsh_core::element::font_scale()
  )
}

/// Geometry of the centered title field inside the virtual list header.
#[derive(Clone, Copy)]
pub(super) struct TitleFieldDrag {
  title: Signal<String>,
  input: ElementRef,
  pub anchor: Signal<Option<u32>>,
  returning: Signal<bool>,
  pub size: Signal<(f32, f32)>,
  pub header_width: Signal<f32>,
}

impl TitleFieldDrag {
  pub fn new(title: Signal<String>, input: ElementRef) -> Self {
    Self {
      title,
      input,
      anchor: signal(None),
      returning: signal(false),
      size: signal((0.0, 0.0)),
      header_width: signal(0.0),
    }
  }

  pub fn press(self, x: f32, y: f32, body_anchor: Signal<Option<DocPosition>>) {
    let title = crate::editor_view::page_title_input_value(&self.title.get_untracked());
    self.returning.set(false);
    if !title.is_empty() {
      let width = self.size.get_untracked().0;
      self
        .anchor
        .set(Some(offset_in_wrapped_title(&title, x, y, width)));
      body_anchor.set(Some(DocPosition::new(0, 0)));
    }
  }

  pub fn move_in_header(
    self,
    bridge: &MicaDocumentBridge,
    body_anchor: DocPosition,
    x: f32,
    y: f32,
    visible: bool,
  ) {
    let (width, height) = self.size.get_untracked();
    let over_title = visible && height > 0.0 && y <= height;
    let title_range = bridge.title_selection_start();
    let start = self.anchor.get_untracked();
    if let Some(start) = start
      && over_title
    {
      // A title-only selection belongs to the native field. Take over its range
      // only after a drag returned from the body and focus was transferred back.
      if title_range.get_untracked().is_some() {
        bridge.clear_selection();
        self.returning.set(true);
        self.input.focus();
      }
      if self.returning.get_untracked() {
        let end = self.offset(x, y, width);
        self.input.set_selection(start.min(end), start.max(end));
      }
      return;
    }
    let next = DocSelection::from_positions(body_anchor, DocPosition::new(0, 0));
    if start.is_some() {
      drag_into_body(bridge, self.anchor, next);
    } else {
      if bridge.selection().as_ref() != Some(&next) {
        bridge.set_selection(next);
      }
      let offset = (over_title
        && !crate::editor_view::is_default_untitled_title(&self.title.get_untracked()))
      .then(|| self.offset(x, y, width));
      if title_range.get_untracked() != offset {
        title_range.set(offset);
      }
    }
  }

  fn offset(self, x: f32, y: f32, width: f32) -> u32 {
    if y < 0.0 {
      return 0;
    }
    let left = (self.header_width.get_untracked() - width) / 2.0;
    offset_in_wrapped_title(&self.title.get_untracked(), x - left, y, width)
  }
}

fn offset_in_wrapped_title(title: &str, x: f32, y: f32, width: f32) -> u32 {
  let measure = text_measurer();
  let font = title_font();
  let max_w = if width > 1.0 { width } else { f32::MAX };
  let lines = synthesize_wrapped_lines(title, max_w, &font, TITLE_LINE_HEIGHT, &measure);
  offset_at_point(&lines, x, y.max(0.0), &font, &measure)
}

pub(super) fn drag_into_body(
  bridge: &MicaDocumentBridge,
  title_anchor: Signal<Option<u32>>,
  next: DocSelection,
) {
  let start = title_anchor.get_untracked();
  let title_range = bridge.title_selection_start();
  let leaving_title_field = start.is_some() && title_range.get_untracked().is_none();
  if bridge.selection().as_ref() != Some(&next) {
    bridge.set_selection(next);
  }
  if title_range.get_untracked() != start {
    title_range.set(start);
  }
  if leaving_title_field {
    bridge.request_focus();
  }
}

pub(super) fn highlight(
  title: Signal<String>,
  selected: Signal<Option<u32>>,
  title_size: Signal<(f32, f32)>,
  dark: Signal<bool>,
) -> impl IntoElement {
  let measure = text_measurer();
  dynamic(move || {
    let Some(start) = selected.get() else {
      return view().into_element();
    };
    let title = title.get();
    let font = title_font();
    let width = title_size.get().0;
    let max_w = if width > 1.0 { width } else { f32::MAX };
    let lines = synthesize_wrapped_lines(&title, max_w, &font, TITLE_LINE_HEIGHT, &measure);
    let rects = selection_rects_for_range(
      &lines,
      start,
      utf16_len(&title),
      &font,
      TITLE_LINE_HEIGHT,
      &measure,
    );
    if rects.len() == 1 {
      let (x, y, w, h) = rects[0];
      return view()
        .test_id("page-title-selection")
        .absolute()
        .pointer_events(nsh_core::PointerEvents::None)
        .top(px(y))
        .left(px(x))
        .w(px(w.max(0.0)))
        .h(px((h - 4.0).max(0.0)))
        .bg(move || palette(dark.get()).selection_bg)
        .into_element();
    }
    let mut overlay = view()
      .test_id("page-title-selection")
      .absolute()
      .inset_0()
      .pointer_events(nsh_core::PointerEvents::None);
    for (x, y, w, h) in rects {
      overlay = overlay.child(
        view()
          .absolute()
          .top(px(y))
          .left(px(x))
          .w(px(w.max(0.0)))
          .h(px((h - 4.0).max(0.0)))
          .bg(move || palette(dark.get()).selection_bg),
      );
    }
    overlay.into_element()
  })
}
