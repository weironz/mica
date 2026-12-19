//! Inline LaTeX math (`$...$`) rendering inside prose blocks.
//!
//! Renders each inline `"math"` mark directly as a crisp vector RaTeX SVG
//! inline attachment (`view` wrapping `svg`) inside `text("")`, aligned to the
//! surrounding prose baseline via `.align_middle()` + asymmetric top padding,
//! and maps between model UTF-16 offsets (`block.text`) and visual UTF-16
//! offsets (where each rendered inline formula occupies 1 `U+FFFC` attachment
//! unit in `nsh_core::TextGeometry`).

use mica_md::render::MathSvg;
use nsh_core::{
  Affinity, Point, PointerEvents, Points, TextGeometry, TextPosition,
  element::{ImageSrc, svg},
  geometry::px,
  prelude::*,
};

/// Scaling factor from prose `font_px` to RaTeX `1em` (`MathSvg` dimensions are
/// reported in `em`). Slightly above `1.0` matches KaTeX's default `1.21em` vs
/// body scale while keeping inline CJK + Latin prose balanced.
const INLINE_MATH_EM_SCALE: f32 = 1.08;
/// Assumed lowercase x-height ratio for `.align_middle()` baseline placement.
const INLINE_X_HEIGHT_RATIO: f32 = 0.50;
/// Horizontal breathing room (each side, in px) around an inline formula.
const INLINE_MATH_PAD_X: f32 = 2.5;
/// Maximum display width of a single inline formula before proportional shrink.
const INLINE_MATH_MAX_W: f32 = 560.0;
/// Hit-test padding (in px) around a rendered inline math attachment so narrow
/// formulas (`$N$`, `$x$`) remain comfortable to click and tap.
const INLINE_MATH_HIT_PAD: f32 = 2.0;

/// Pixel dimensions of an inline RaTeX SVG attachment box aligned to the prose
/// baseline via NSH's `VerticalAlign::Middle`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InlineMathBox {
  /// Inner SVG display width (px).
  pub svg_w: f32,
  /// Inner SVG display height (px).
  pub svg_h: f32,
  /// Outer attachment box width (px), including horizontal padding.
  pub box_w: f32,
  /// Outer attachment box height (px), sized so `.align_middle()` puts the
  /// SVG's math baseline directly onto the prose text baseline.
  pub box_h: f32,
  /// Horizontal padding on left and right sides (px).
  pub pad_x: f32,
  /// Top padding inside the attachment box (px) shifting the SVG onto the
  /// exact math baseline.
  pub pad_top: f32,
}

/// Computes exact inline attachment box metrics from RaTeX `MathSvg` (`em`
/// units) and surrounding prose `font_px`.
///
/// NSH places a `VerticalAlign::Middle` attachment with its top
/// `(box_h + x_height) / 2` above the text baseline (i.e. the text baseline
/// sits at `box_h / 2 + x_height / 2` below the attachment box top). Sizing
/// `box_h` symmetrically around `x_height / 2` and offsetting the SVG by
/// `pad_top = box_h / 2 + x_height / 2 - ascent_px` places the formula's math
/// baseline (`m.baseline`) right onto the surrounding text baseline for simple
/// expressions, subscripts, superscripts, and fractions alike.
pub fn compute_inline_math_box(m: &MathSvg, font_px: f32) -> InlineMathBox {
  let font_px = font_px.max(10.0);
  let scale_px = font_px * INLINE_MATH_EM_SCALE;

  let mut svg_w = ((m.width as f32) * scale_px).max(4.0);
  let mut svg_h = ((m.height as f32) * scale_px).max(4.0);
  let mut ascent_px = ((m.baseline as f32) * scale_px).clamp(0.0, svg_h);

  if svg_w > INLINE_MATH_MAX_W {
    let shrink = INLINE_MATH_MAX_W / svg_w;
    svg_w *= shrink;
    svg_h *= shrink;
    ascent_px *= shrink;
  }
  let descent_px = (svg_h - ascent_px).max(0.0);

  let x_height = font_px * INLINE_X_HEIGHT_RATIO;
  let above = (ascent_px - x_height * 0.5).max(0.0);
  let below = (descent_px + x_height * 0.5).max(0.0);
  let half = above.max(below);
  let box_h = (2.0 * half).max(svg_h);
  let pad_top = (box_h * 0.5 + x_height * 0.5 - ascent_px).clamp(0.0, (box_h - svg_h).max(0.0));
  let pad_x = INLINE_MATH_PAD_X;
  let box_w = svg_w + 2.0 * pad_x;

  InlineMathBox {
    svg_w,
    svg_h,
    box_w,
    box_h,
    pad_x,
    pad_top,
  }
}

/// One inline math mark that was rendered as a single `U+FFFC` inline
/// attachment in the visual `Text` element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InlineMathReplacement {
  /// Inclusive start UTF-16 offset in `block.text`.
  pub model_start: u32,
  /// Exclusive end UTF-16 offset in `block.text` (strictly `> model_start`).
  pub model_end: u32,
  /// UTF-16 offset of the single `U+FFFC` attachment in the laid-out `Text`.
  pub visual_pos: u32,
}

/// Sorted, non-overlapping map between `block.text` model UTF-16 offsets and
/// laid-out `TextGeometry` visual UTF-16 offsets for a prose block containing
/// one or more rendered inline math SVGs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InlineMathLayoutMap {
  entries: Vec<InlineMathReplacement>,
}

impl InlineMathLayoutMap {
  pub fn new(entries: Vec<InlineMathReplacement>) -> Self {
    Self { entries }
  }

  pub fn is_empty(&self) -> bool {
    self.entries.is_empty()
  }

  pub fn entries(&self) -> &[InlineMathReplacement] {
    &self.entries
  }

  pub fn has_rendered_range(&self, start: u32, end: u32) -> bool {
    self
      .entries
      .iter()
      .any(|e| e.model_start == start && e.model_end == end)
  }

  /// Converts a model UTF-16 offset into a visual UTF-16 offset in the
  /// laid-out `TextGeometry`.
  ///
  /// - `model_off == entry.model_start` maps to `entry.visual_pos` (left edge).
  /// - `entry.model_start < model_off <= entry.model_end` maps to
  ///   `entry.visual_pos + 1` (right edge).
  pub fn model_to_visual(&self, model_off: u32) -> u32 {
    let mut delta = 0u32;
    for e in &self.entries {
      if model_off <= e.model_start {
        return model_off.saturating_sub(delta);
      }
      if model_off < e.model_end {
        return e.visual_pos.saturating_add(1);
      }
      delta = delta.saturating_add((e.model_end - e.model_start).saturating_sub(1));
    }
    model_off.saturating_sub(delta)
  }

  /// Converts a non-empty model UTF-16 range `[start, end)` into a visual
  /// UTF-16 range `[v_start, v_end)` so any range touching the interior of an
  /// inline math formula visually covers its entire `U+FFFC` attachment box.
  pub fn model_to_visual_range(&self, start: u32, end: u32) -> (u32, u32) {
    let (lo, hi) = if start <= end {
      (start, end)
    } else {
      (end, start)
    };
    if lo == hi {
      let v = self.model_to_visual(lo);
      return (v, v);
    }

    let v_start = self
      .entries
      .iter()
      .find(|e| lo > e.model_start && lo < e.model_end)
      .map(|e| e.visual_pos)
      .unwrap_or_else(|| self.model_to_visual(lo));

    let v_end = self
      .entries
      .iter()
      .find(|e| hi > e.model_start && hi < e.model_end)
      .map(|e| e.visual_pos.saturating_add(1))
      .unwrap_or_else(|| self.model_to_visual(hi));

    (v_start, v_end.max(v_start))
  }

  /// Converts a visual UTF-16 offset returned by `TextGeometry::hit_test` back
  /// into a model UTF-16 offset in `block.text`.
  ///
  /// - `visual_off == entry.visual_pos` maps to `entry.model_start`.
  /// - `visual_off == entry.visual_pos + 1` maps to `entry.model_end`.
  pub fn visual_to_model(&self, visual_off: u32) -> u32 {
    let mut delta = 0u32;
    for e in &self.entries {
      if visual_off <= e.visual_pos {
        return visual_off.saturating_add(delta);
      }
      delta = delta.saturating_add((e.model_end - e.model_start).saturating_sub(1));
    }
    visual_off.saturating_add(delta)
  }

  /// Hit-tests local `(lx, ly)` against the `TextGeometry` and returns the
  /// corresponding model UTF-16 offset.
  pub fn hit_offset(&self, geom: &TextGeometry, lx: f32, ly: f32) -> u32 {
    let pos = geom.hit_test(Point::new(Points(lx), Points(ly)));
    self.visual_to_model(pos.offset)
  }

  /// Returns the rendered inline math entry whose bounding box contains `(lx, ly)`.
  pub fn hit_entry_at_point(
    &self,
    geom: &TextGeometry,
    lx: f32,
    ly: f32,
  ) -> Option<InlineMathReplacement> {
    for &entry in &self.entries {
      let rects = geom.range_rects(entry.visual_pos..entry.visual_pos.saturating_add(1));
      for b in rects {
        let x0 = b.origin.x.0 - INLINE_MATH_HIT_PAD;
        let y0 = b.origin.y.0 - INLINE_MATH_HIT_PAD;
        let x1 = b.origin.x.0 + b.size.width.0 + INLINE_MATH_HIT_PAD;
        let y1 = b.origin.y.0 + b.size.height.0 + INLINE_MATH_HIT_PAD;
        if lx >= x0 && lx <= x1 && ly >= y0 && ly <= y1 {
          return Some(entry);
        }
      }
    }
    None
  }

  /// Computes local caret `(x, y, height)` for a model UTF-16 offset.
  pub fn caret_rect(
    &self,
    geom: &TextGeometry,
    model_off: u32,
    fallback_line_h: f32,
  ) -> Option<(f32, f32, f32)> {
    let v_off = self.model_to_visual(model_off);
    let b = geom
      .caret_rect(TextPosition::new(v_off, Affinity::Downstream))
      .or_else(|| geom.caret_rect(TextPosition::new(v_off, Affinity::Upstream)))?;
    Some((
      b.origin.x.0,
      b.origin.y.0,
      b.size.height.0.max(fallback_line_h),
    ))
  }

  /// Computes local selection/highlight rectangles `(x, y, w, h)` for a model
  /// UTF-16 range `[start, end)`.
  pub fn selection_rects(
    &self,
    geom: &TextGeometry,
    start: u32,
    end: u32,
  ) -> Vec<(f32, f32, f32, f32)> {
    let (v_start, v_end) = self.model_to_visual_range(start, end);
    if v_start >= v_end {
      return Vec::new();
    }
    geom
      .range_rects(v_start..v_end)
      .into_iter()
      .map(|b| {
        (
          b.origin.x.0,
          b.origin.y.0,
          b.size.width.0.max(4.0),
          b.size.height.0.max(14.0),
        )
      })
      .collect()
  }
}

/// Resolves the ink hex color for an inline RaTeX SVG matching surrounding
/// prose (respecting custom extension theme roles and muted quote/H6 text).
pub fn resolve_inline_math_ink_hex(dark_mode: bool, is_muted: bool) -> String {
  let role = if is_muted { "text_muted" } else { "text" };
  if let Some(custom) = crate::extension_themes::role(dark_mode, role) {
    return custom;
  }
  let p = crate::mica_theme::palette(dark_mode);
  if is_muted {
    p.text_muted_hex.to_owned()
  } else {
    p.text_primary_hex.to_owned()
  }
}

/// Renders an inline LaTeX expression into a baseline-aligned inline attachment
/// element (`view` wrapping vector `svg`), or `None` when the expression is
/// invalid LaTeX or still awaiting Web lazy `math.wasm` download (in which case
/// the caller falls back to the editable inline text pill).
pub fn render_inline_math_attachment(
  latex: &str,
  font_px: f32,
  dark_mode: bool,
  is_muted: bool,
) -> Option<AnyElement> {
  let fg = resolve_inline_math_ink_hex(dark_mode, is_muted);
  let m = crate::preview_render::render_math_cached(latex, false, &fg)?;
  let metrics = compute_inline_math_box(&m, font_px);

  Some(
    view()
      .test_id("inline-math-svg")
      .label(latex.to_owned())
      .w(px(metrics.box_w))
      .h(px(metrics.box_h))
      .pl(px(metrics.pad_x))
      .pr(px(metrics.pad_x))
      .pt(px(metrics.pad_top))
      .align_middle()
      .pointer_events(PointerEvents::None)
      .child(
        svg(ImageSrc::svg_markup(&m.svg))
          .w(px(metrics.svg_w))
          .h(px(metrics.svg_h)),
      )
      .into_element(),
  )
}

#[cfg(test)]
mod tests {
  use super::*;

  fn fake_math(width: f64, height: f64, baseline: f64) -> MathSvg {
    MathSvg {
      svg: "<svg viewBox=\"0 0 10 10\"></svg>".to_owned(),
      width,
      height,
      baseline,
    }
  }

  fn check_baseline_aligned(m: &MathSvg, font_px: f32) {
    let b = compute_inline_math_box(m, font_px);
    let x_height = font_px * INLINE_X_HEIGHT_RATIO;
    let attachment_ascent = (b.box_h + x_height) * 0.5;
    let expected_ascent = (m.baseline as f32) * font_px * INLINE_MATH_EM_SCALE;
    let svg_top_above_baseline = attachment_ascent - b.pad_top;
    assert!(
      (svg_top_above_baseline - expected_ascent).abs() < 1e-3,
      "svg baseline drifted: got {svg_top_above_baseline}, expected {expected_ascent} (box={b:?})"
    );
    assert!(b.pad_top >= 0.0);
    assert!(b.pad_top + b.svg_h <= b.box_h + 1e-3);
    assert!((b.box_w - (b.svg_w + 2.0 * b.pad_x)).abs() < 1e-3);
  }

  #[test]
  fn inline_math_box_aligns_baseline_for_simple_subscript_and_fraction() {
    // Simple equation (`N = 10`, zero descent)
    check_baseline_aligned(&fake_math(3.4, 0.70, 0.70), 16.0);
    // Subscript (`x_i`, mild descent)
    check_baseline_aligned(&fake_math(1.2, 0.90, 0.65), 16.0);
    // Tall fraction (`\frac{N(N-1)}{2}`, deep descent)
    check_baseline_aligned(&fake_math(4.8, 1.75, 0.95), 16.0);
    // Heading scale (`### 2.3 $N(N-1)/2$`)
    check_baseline_aligned(&fake_math(4.2, 1.0, 0.75), 20.0);
  }

  #[test]
  fn inline_math_box_clamps_very_wide_formulas_proportionally() {
    let wide = fake_math(80.0, 2.0, 1.2);
    let b = compute_inline_math_box(&wide, 16.0);
    assert!((b.svg_w - INLINE_MATH_MAX_W).abs() < 1e-3);
    assert!(b.svg_h < 20.0);
    assert!(b.box_w > INLINE_MATH_MAX_W);
  }

  #[test]
  fn layout_map_round_trips_multiple_formulas_and_cjk_text() {
    // Model: "当 N = 10 台时，需维护 45 条会话"
    // "当 " = 0..2, "N = 10" = 2..8 (visual 2), " 台时，需维护 " = 8..16 (visual 3..11),
    // "45" = 16..18 (visual 11), " 条会话" = 18..22 (visual 12..16).
    let map = InlineMathLayoutMap::new(vec![
      InlineMathReplacement {
        model_start: 2,
        model_end: 8,
        visual_pos: 2,
      },
      InlineMathReplacement {
        model_start: 16,
        model_end: 18,
        visual_pos: 11,
      },
    ]);

    // Before first formula
    assert_eq!(map.model_to_visual(0), 0);
    assert_eq!(map.model_to_visual(1), 1);
    assert_eq!(map.model_to_visual(2), 2);
    assert_eq!(map.visual_to_model(0), 0);
    assert_eq!(map.visual_to_model(1), 1);
    assert_eq!(map.visual_to_model(2), 2);

    // Inside & right edge of first formula
    assert_eq!(map.model_to_visual(5), 3);
    assert_eq!(map.model_to_visual(8), 3);
    assert_eq!(map.visual_to_model(3), 8);

    // Between formulas
    assert_eq!(map.model_to_visual(12), 7);
    assert_eq!(map.visual_to_model(7), 12);
    assert_eq!(map.model_to_visual(16), 11);
    assert_eq!(map.visual_to_model(11), 16);

    // Second formula & tail
    assert_eq!(map.model_to_visual(17), 12);
    assert_eq!(map.model_to_visual(18), 12);
    assert_eq!(map.visual_to_model(12), 18);
    assert_eq!(map.model_to_visual(22), 16);
    assert_eq!(map.visual_to_model(16), 22);

    // Range covering interior of first formula snaps outward to cover the whole SVG
    assert_eq!(map.model_to_visual_range(4, 6), (2, 3));
    assert_eq!(map.model_to_visual_range(2, 8), (2, 3));
    assert_eq!(map.model_to_visual_range(0, 22), (0, 16));
    assert_eq!(map.model_to_visual_range(8, 16), (3, 11));
  }

  #[test]
  fn layout_map_handles_adjacent_and_single_char_formulas() {
    // "$N$$ab$" -> model 0..1 (visual 0), model 1..3 (visual 1)
    let map = InlineMathLayoutMap::new(vec![
      InlineMathReplacement {
        model_start: 0,
        model_end: 1,
        visual_pos: 0,
      },
      InlineMathReplacement {
        model_start: 1,
        model_end: 3,
        visual_pos: 1,
      },
    ]);
    assert_eq!(map.model_to_visual(0), 0);
    assert_eq!(map.model_to_visual(1), 1);
    assert_eq!(map.model_to_visual(2), 2);
    assert_eq!(map.model_to_visual(3), 2);
    assert_eq!(map.visual_to_model(0), 0);
    assert_eq!(map.visual_to_model(1), 1);
    assert_eq!(map.visual_to_model(2), 3);
    assert_eq!(map.model_to_visual_range(0, 1), (0, 1));
    assert_eq!(map.model_to_visual_range(1, 3), (1, 2));
  }

  #[test]
  fn ratex_renders_table_cell_operator_and_text_macros() {
    let svg =
      crate::preview_render::render_math_cached(r"\min \sum \text{Metric}", false, "#37352F")
        .expect("RaTeX must render \\min \\sum \\text{Metric}");
    assert!(svg.svg.contains("<svg"));
    assert!(svg.width > 1.0 && svg.height > 0.5);
  }
}
