//! Placement shared by the menus opened at the pointer (sidebar rows, overview
//! cards, images): the overlay measures the menu and keeps it inside the window,
//! and a menu taller than the window scrolls, so every row stays reachable.

use nsh_core::{
  element::{Align, Placement, overlay, window},
  geometry::{Point, Points, point, px},
  prelude::*,
};

/// Distance a menu keeps from the window edges.
pub(crate) const MENU_EDGE: f32 = 8.0;
/// Room for a menu panel's own padding and border.
const PANEL_CHROME: f32 = 14.0;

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
