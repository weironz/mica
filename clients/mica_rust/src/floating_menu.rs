//! Placement shared by the menus opened at the pointer (sidebar rows, overview
//! cards, images): the overlay measures the menu and keeps it inside the window,
//! and a menu taller than the window scrolls, so every row stays reachable.

use crate::i18n::{text, ui};
use nsh_base::button;
use nsh_core::{
  element::{Align, Placement, overlay, window},
  geometry::{Point, Points, point, px},
  prelude::*,
};

use crate::mica_theme::palette;

/// Distance a menu keeps from the window edges.
pub(crate) const MENU_EDGE: f32 = 8.0;
/// Room for a menu panel's own padding and border.
const PANEL_CHROME: f32 = 14.0;

/// Shared clickable row inside floating / pointer-anchored menus.
pub(crate) fn menu_item(
  tid: &str,
  label: impl Into<String>,
  danger: bool,
  dark_mode: Signal<bool>,
  on_press: impl Fn() + 'static,
) -> impl IntoElement {
  let label_str = label.into();
  button()
    .test_id(tid)
    .accessibility_label(ui(label_str.clone()))
    .w_full()
    .min_h(px(28.0))
    .px(px(10.0))
    .py(px(4.0))
    .rounded(px(5.0))
    .flex_row()
    .items_center()
    .hover(move |s| {
      let pal = palette(dark_mode.get_untracked());
      s.bg(if danger {
        pal.danger_wash
      } else {
        pal.surface_hover
      })
    })
    .on_press(on_press)
    .child(
      text(label_str)
        .text_size(px(12.5))
        .text_color(move || {
          let p = palette(dark_mode.get());
          if danger { p.danger } else { p.text_primary }
        })
        .truncate(),
    )
}

/// Shared 1px hairline separator between sections inside floating menus.
pub(crate) fn menu_divider(dark_mode: Signal<bool>) -> impl IntoElement {
  view()
    .w_full()
    .h(px(1.0))
    .my_1()
    .bg(move || palette(dark_mode.get()).border_subtle)
}

/// The rows of a menu panel, scrolling once they are taller than the window.
pub(crate) fn menu_rows(rows: impl IntoElement) -> impl IntoElement {
  scroll()
    .w_full()
    .max_h(move || px((window().height.0 - 2.0 * MENU_EDGE - PANEL_CHROME).max(60.0)))
    .child(rows)
}

/// Shows `panel` at a point of the window, above it when only that side has room.
pub(crate) fn menu_at_pointer(
  x: f32,
  y: f32,
  panel: impl IntoElement,
  close: impl Fn() + Clone + 'static,
) -> impl IntoElement {
  let close_outside = close.clone();
  overlay()
    .anchor_point(move || point(px(x), px(y)))
    .placement(Placement::Bottom)
    .align(Align::Start)
    .offset(px(2.0))
    .margin(px(MENU_EDGE))
    .on_press_outside(move |_: &Point<Points>| close_outside())
    .on_cancel(close)
    .child(panel)
}
