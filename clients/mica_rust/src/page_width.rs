//! Editor page-width geometry.
//!
//! The width itself is chosen in Settings (11 discrete stops, see
//! `settings_view::PAGE_WIDTH_STOPS`); the editor body no longer mounts drag
//! grips. `1880.0` is the stored sentinel for full width (`全宽`).

/// Minimum selectable editor column width in logical px.
pub const PAGE_WIDTH_MIN: f32 = 680.0;
/// Maximum stored value — sentinel for "full width" (`全宽`).
pub const PAGE_WIDTH_MAX: f32 = 1880.0;

/// Returns `true` when `w` represents the "full width" (`全宽`) stop.
pub fn is_full_width(w: f32) -> bool {
  w >= PAGE_WIDTH_MAX
}

/// Returns the layout cap for a stored page width (`INFINITY` for full width).
pub fn page_column_cap(w: f32) -> f32 {
  if is_full_width(w) {
    f32::INFINITY
  } else {
    w
  }
}

/// Computes the actual rendered column width given the stored width and
/// available pane `room`.
pub fn rendered_column_width(stored: f32, room: f32) -> f32 {
  if !room.is_finite() || room <= 0.0 {
    return if is_full_width(stored) {
      PAGE_WIDTH_MAX
    } else {
      stored.clamp(PAGE_WIDTH_MIN, PAGE_WIDTH_MAX)
    };
  }
  page_column_cap(stored).min(room).max(0.0)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn full_width_sentinel() {
    assert!(!is_full_width(680.0));
    assert!(!is_full_width(1760.0));
    assert!(is_full_width(1880.0));
    assert!(is_full_width(2400.0));
  }
}
