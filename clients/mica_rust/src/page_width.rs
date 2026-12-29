//! Editor page-width geometry & preset/custom rules.
//!
//! Supports 4 semantic presets — Compact (`680px`), Standard (`800px`), Wide (`1040px`),
//! and Full (`100%`, stored as sentinel `1880.0`) — plus arbitrary custom pixel widths
//! (`560..=1800 px`). The editor body no longer mounts canvas drag grips; users can
//! switch presets/custom width in Settings or toggle Full Width directly from the page `⋯` menu.

/// Minimum selectable custom editor column width in logical px.
use crate::i18n::{t, tf};
pub const PAGE_WIDTH_MIN: f32 = 560.0;
/// Compact preset width in logical px.
pub const PAGE_WIDTH_COMPACT: u32 = 680;
/// Standard (default) preset width in logical px.
pub const PAGE_WIDTH_STANDARD: u32 = 800;
/// Wide preset width in logical px.
pub const PAGE_WIDTH_WIDE: u32 = 1040;
/// Maximum custom fixed pixel width in logical px (values >= `PAGE_WIDTH_MAX` mean Full Width).
pub const PAGE_WIDTH_CUSTOM_MAX: u32 = 1800;
/// Maximum stored value — sentinel for "full width" (`全宽`).
pub const PAGE_WIDTH_MAX: f32 = 1880.0;

/// Semantic page-width classification derived from the persisted pixel value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageWidthPreset {
  Compact,
  Standard,
  Wide,
  Full,
  Custom(u32),
}

impl PageWidthPreset {
  /// Classify a stored logical pixel width into one of the 4 presets or `Custom(px)`.
  pub fn from_px(px: u32) -> Self {
    if is_full_width(px as f32) {
      Self::Full
    } else {
      match px {
        PAGE_WIDTH_COMPACT => Self::Compact,
        PAGE_WIDTH_STANDARD => Self::Standard,
        PAGE_WIDTH_WIDE => Self::Wide,
        other => Self::Custom(other.clamp(PAGE_WIDTH_MIN as u32, PAGE_WIDTH_CUSTOM_MAX)),
      }
    }
  }
}

/// Returns `true` when `w` represents the "full width" (`全宽`) stop.
pub fn is_full_width(w: f32) -> bool {
  w >= PAGE_WIDTH_MAX
}

/// Returns the layout cap for a stored page width (`INFINITY` for full width).
pub fn page_column_cap(w: f32) -> f32 {
  if is_full_width(w) { f32::INFINITY } else { w }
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

/// Parse a user-typed custom width string (accepting optional `"px"` suffix) and
/// clamp into `560..=1800`. Returns `None` if no valid positive integer is present.
pub fn parse_custom_page_width(raw: &str) -> Option<u32> {
  let cleaned = raw
    .trim()
    .trim_end_matches(|c: char| c.eq_ignore_ascii_case(&'x') || c.eq_ignore_ascii_case(&'p'))
    .trim();
  let parsed: u32 = cleaned.parse().ok()?;
  Some(parsed.clamp(PAGE_WIDTH_MIN as u32, PAGE_WIDTH_CUSTOM_MAX))
}

/// Format a concise semantic + numeric label for Settings and the live preview card.
pub fn format_page_width_label(width_px: u32) -> String {
  match PageWidthPreset::from_px(width_px) {
    PageWidthPreset::Compact => tf!(
      "紧凑 · {PAGE_WIDTH_COMPACT} px",
      "Compact · {PAGE_WIDTH_COMPACT} px"
    ),
    PageWidthPreset::Standard => tf!(
      "标准 · {PAGE_WIDTH_STANDARD} px",
      "Standard · {PAGE_WIDTH_STANDARD} px"
    ),
    PageWidthPreset::Wide => tf!("宽 · {PAGE_WIDTH_WIDE} px", "Wide · {PAGE_WIDTH_WIDE} px"),
    PageWidthPreset::Full => t!("全宽").to_string(),
    PageWidthPreset::Custom(px) => tf!("自定义 · {px} px", "Custom · {px} px"),
  }
}

/// Map a stored page width across the full `560..=1880` range to a live preview card
/// width fraction (`0.50..=1.0`) so every preset and custom stop visually responds.
pub fn preview_width_fraction(width_px: u32) -> f32 {
  if is_full_width(width_px as f32) {
    return 1.0;
  }
  let min_w = PAGE_WIDTH_MIN;
  let max_w = PAGE_WIDTH_CUSTOM_MAX as f32;
  let t = ((width_px as f32 - min_w) / (max_w - min_w)).clamp(0.0, 1.0);
  0.50 + t * 0.44
}

/// When the chosen fixed pixel width exceeds the current editor pane's available room
/// (e.g. both sidebars open), return a clear explanatory hint so users never mistake
/// viewport clamping for a broken control.
pub fn page_width_clamp_hint(stored_px: u32, avail_px: u32) -> Option<String> {
  if avail_px == 0 || is_full_width(stored_px as f32) {
    return None;
  }
  if stored_px > avail_px {
    Some(tf!(
      "当前编辑区可用约 {avail_px} px（现按 {avail_px} px 显示），收起侧栏或拉宽窗口后将按 {stored_px} px 展开",
      "About {avail_px} px is available now, so the page is {avail_px} px wide. Collapse the sidebar or widen the window for {stored_px} px"
    ))
  } else {
    None
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn full_width_sentinel_and_preset_classification() {
    assert!(!is_full_width(560.0));
    assert!(!is_full_width(1800.0));
    assert!(is_full_width(1880.0));
    assert!(is_full_width(2400.0));

    assert_eq!(PageWidthPreset::from_px(680), PageWidthPreset::Compact);
    assert_eq!(PageWidthPreset::from_px(800), PageWidthPreset::Standard);
    assert_eq!(PageWidthPreset::from_px(1040), PageWidthPreset::Wide);
    assert_eq!(PageWidthPreset::from_px(1880), PageWidthPreset::Full);
    assert_eq!(PageWidthPreset::from_px(960), PageWidthPreset::Custom(960));
    assert_eq!(
      PageWidthPreset::from_px(1400),
      PageWidthPreset::Custom(1400)
    );
  }

  #[test]
  fn parse_custom_width_clamps_and_handles_suffix() {
    assert_eq!(parse_custom_page_width("960"), Some(960));
    assert_eq!(parse_custom_page_width(" 1280 px "), Some(1280));
    assert_eq!(parse_custom_page_width("300"), Some(560));
    assert_eq!(parse_custom_page_width("2400"), Some(1800));
    assert_eq!(parse_custom_page_width(""), None);
    assert_eq!(parse_custom_page_width("abc"), None);
  }

  #[test]
  fn clamp_hint_warns_only_when_fixed_width_exceeds_available_room() {
    assert!(page_width_clamp_hint(800, 860).is_none());
    assert!(page_width_clamp_hint(1880, 860).is_none());
    assert!(page_width_clamp_hint(1040, 0).is_none());
    let hint = page_width_clamp_hint(1040, 860).expect("must warn when clamped");
    assert!(hint.contains("860 px") && hint.contains("1040 px"));
  }

  #[test]
  fn preview_fraction_increases_monotonically_across_full_range() {
    let stops = [560, 680, 800, 1040, 1280, 1520, 1800, 1880];
    for w in stops.windows(2) {
      assert!(
        preview_width_fraction(w[1]) > preview_width_fraction(w[0]),
        "preview fraction must grow from {} to {}",
        w[0],
        w[1]
      );
    }
    assert_eq!(preview_width_fraction(1880), 1.0);
  }
}
