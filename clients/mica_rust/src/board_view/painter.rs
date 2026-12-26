//! Infinite Canvas 2D Painter, Dock SVG Icons, and Geometry Helpers.

use super::*;

// ============================================================================
// Infinite Canvas 2D Painter (1:1 Parity with `board_painter.dart`)
// ============================================================================

pub(super) fn visible_content_bounds(session: &BoardSession) -> Option<(f64, f64, f64, f64)> {
  let snap = session.snapshot();
  let hidden = session.collapsed_descendants();
  let mut min_x = f64::INFINITY;
  let mut min_y = f64::INFINITY;
  let mut max_x = f64::NEG_INFINITY;
  let mut max_y = f64::NEG_INFINITY;
  for n in &snap.nodes {
    if hidden.contains(&n.id) {
      continue;
    }
    min_x = min_x.min(n.x);
    min_y = min_y.min(n.y);
    max_x = max_x.max(n.x + n.w);
    max_y = max_y.max(n.y + n.h);
  }
  for s in &snap.strokes {
    for pt in &s.points {
      min_x = min_x.min(pt[0]);
      min_y = min_y.min(pt[1]);
      max_x = max_x.max(pt[0]);
      max_y = max_y.max(pt[1]);
    }
  }
  if min_x.is_finite() && min_y.is_finite() && max_x.is_finite() && max_y.is_finite() {
    Some((min_x, min_y, max_x, max_y))
  } else {
    None
  }
}

/// Parse an embedded board JSON payload (falling back to starter mindmap when empty).
pub fn parse_board_preview_session(json_src: &str) -> BoardSession {
  if json_src.trim().is_empty() {
    BoardSession::from_json(&mica_board::starter_board_json("mindmap"))
  } else {
    BoardSession::from_json(json_src)
  }
}

/// Natural height/width aspect ratio of an already-parsed [`BoardSession`].
pub fn board_natural_aspect_session(session: &BoardSession) -> f32 {
  let Some((min_x, min_y, max_x, max_y)) = visible_content_bounds(session) else {
    return 0.52;
  };
  let cw = (max_x - min_x).max(160.0) + 48.0;
  let ch = (max_y - min_y).max(120.0) + 48.0;
  ((ch / cw) as f32).clamp(0.36, 0.85)
}

/// Natural height/width aspect ratio of an embedded board's content (including snug margins),
/// used to size inline board cards cleanly without clipping or excessive empty whitespace.
pub fn board_natural_aspect(json_src: &str) -> f32 {
  let session = parse_board_preview_session(json_src);
  board_natural_aspect_session(&session)
}

/// Paint a read-only embedded board preview from an already-parsed [`BoardSession`]
/// snugly fitted to `viewport` (`(w, h)`), avoiding JSON re-parsing on every resize frame.
pub fn paint_board_preview_session(
  session: &mut BoardSession,
  dark: bool,
  viewport: (f32, f32),
) -> Painter {
  let (vw, vh) = (viewport.0.max(200.0) as f64, viewport.1.max(140.0) as f64);
  if let Some((min_x, min_y, max_x, max_y)) = visible_content_bounds(session) {
    let content_w = (max_x - min_x).max(120.0);
    let content_h = (max_y - min_y).max(80.0);
    let pad = 20.0_f64;
    let avail_w = (vw - pad * 2.0).max(80.0);
    let avail_h = (vh - pad * 2.0).max(80.0);
    let zoom = (avail_w / content_w)
      .min(avail_h / content_h)
      .clamp(0.15, 1.8);
    let cx = (min_x + max_x) * 0.5;
    let cy = (min_y + max_y) * 0.5;
    let pan = [vw * 0.5 - cx * zoom, vh * 0.5 - cy * zoom];
    session.set_viewport(zoom, pan);
  } else {
    session.set_viewport(1.0, [vw * 0.15, vh * 0.15]);
  }
  paint_board(session, dark, (vw as f32, vh as f32))
}

/// Paint a read-only embedded board preview snugly fitted to `viewport` (`(w, h)`)
/// using the exact same native 2D canvas painter as the full whiteboard editor
/// (tight 20px margins instead of fullscreen-toolbar margins, crisp text, icons, and dot grid).
pub fn paint_board_preview(json_src: &str, dark: bool, viewport: (f32, f32)) -> Painter {
  let mut session = parse_board_preview_session(json_src);
  paint_board_preview_session(&mut session, dark, viewport)
}

pub(super) fn paint_board(s: &BoardSession, dark: bool, viewport: (f32, f32)) -> Painter {
  let snap = s.snapshot();
  let [pan_x, pan_y] = s.pan();
  let zoom = s.zoom().clamp(0.1, 8.0) as f32;
  let inv_z = 1.0 / zoom;
  let (vw, vh) = (viewport.0.max(320.0), viewport.1.max(240.0));

  let mut p =
    Painter::new()
      .fill_color(bc::canvas(dark))
      .fill_rect(px(0.0), px(0.0), px(vw), px(vh));
  p = paint_dot_grid(p, pan_x as f32, pan_y as f32, zoom, vw, vh, dark);
  p = p
    .save()
    .translate(px(pan_x as f32), px(pan_y as f32))
    .scale(zoom, zoom);

  let hidden = s.collapsed_descendants();
  let mut visible_nodes: Vec<&BoardNode> = snap
    .nodes
    .iter()
    .filter(|n| !hidden.contains(&n.id))
    .collect();
  visible_nodes.sort_by_key(|n| (n.kind != "frame", n.z));
  let visible_ids: HashSet<&str> = visible_nodes.iter().map(|n| n.id.as_str()).collect();

  let editing_id = s.editing_node_id();
  for node in visible_nodes.iter().filter(|n| n.kind == "frame") {
    p = paint_node(p, node, dark, editing_id == Some(node.id.as_str()));
  }
  let sel_edge_id = s.selected_edge_id();
  for edge in &snap.edges {
    if !visible_ids.contains(edge.from_id.as_str()) || !visible_ids.contains(edge.to_id.as_str()) {
      continue;
    }
    if let Some(pts) = s.routed_edges().get(&edge.id)
      && pts.len() >= 2
    {
      p = paint_edge(p, edge, pts, sel_edge_id == Some(edge.id.as_str()), dark);
    }
  }
  for node in visible_nodes.iter().filter(|n| n.kind != "frame") {
    p = paint_node(p, node, dark, editing_id == Some(node.id.as_str()));
  }
  p = paint_strokes(p, s);
  p = paint_collapse_badges(p, snap, hidden, dark);
  p = paint_overlays(p, s, &visible_nodes, inv_z);
  p.restore()
}

/// Renders the infinite dot grid in a single batched dashed-stroke path
/// (~30 horizontal dashed segments -> 1 Direct2D geometry + 1 brush per frame)
/// instead of thousands of individual `fill_rect` COM geometries.
pub(super) fn paint_dot_grid(
  mut p: Painter,
  pan_x: f32,
  pan_y: f32,
  zoom: f32,
  vw: f32,
  vh: f32,
  dark: bool,
) -> Painter {
  let mut world_step = 28.0f32;
  while world_step * zoom < 14.0 {
    world_step *= 2.0;
  }
  let mut step = world_step * zoom;
  if !step.is_finite() || step < 8.0 {
    return p;
  }
  while (vh / step) > 120.0 {
    step *= 2.0;
  }
  let (start_x, start_y) = (pan_x.rem_euclid(step), pan_y.rem_euclid(step));
  if !start_x.is_finite() || !start_y.is_finite() {
    return p;
  }
  let dot_size = (1.6 * zoom).clamp(1.2, 2.4);
  let half = dot_size * 0.5;
  let gap = (step - dot_size).max(1.0);
  p = p
    .save()
    .stroke_color(if dark { bc::DOT_DARK } else { bc::DOT_LIGHT })
    .line_width(px(dot_size))
    .line_cap(LineCap::Butt)
    .line_dash(&[px(dot_size), px(gap)])
    .begin_path();
  let x0 = start_x - half;
  let x1 = vw + step;
  let mut y = start_y;
  while y <= vh + step {
    p = p.move_to(px(x0), px(y)).line_to(px(x1), px(y));
    y += step;
  }
  p.stroke().restore()
}

pub(super) fn paint_edge(
  mut p: Painter,
  edge: &BoardEdge,
  pts: &[[f64; 2]],
  selected: bool,
  dark: bool,
) -> Painter {
  let stroke_col = if selected {
    bc::BRAND
  } else {
    parse_hex_rgba(&edge.style.stroke).unwrap_or(bc::MUTED_LIGHT)
  };
  let sw = (edge.style.stroke_width as f32).max(1.2) + if selected { 0.8 } else { 0.0 };
  p = p
    .save()
    .stroke_color(stroke_col)
    .line_width(px(sw))
    .line_cap(LineCap::Round)
    .line_join(LineJoin::Round);
  if edge.style.dashed {
    p = p.line_dash(&[px(6.0), px(4.0)]);
  }

  let (mid, start_dir, end_dir) = if edge.routing == "curved" && pts.len() == 4 {
    p = p
      .begin_path()
      .move_to(px(pts[0][0] as f32), px(pts[0][1] as f32))
      .bezier_curve_to(
        point(px(pts[1][0] as f32), px(pts[1][1] as f32)),
        point(px(pts[2][0] as f32), px(pts[2][1] as f32)),
        point(px(pts[3][0] as f32), px(pts[3][1] as f32)),
      )
      .stroke();
    let mid = [
      0.125 * pts[0][0] + 0.375 * pts[1][0] + 0.375 * pts[2][0] + 0.125 * pts[3][0],
      0.125 * pts[0][1] + 0.375 * pts[1][1] + 0.375 * pts[2][1] + 0.125 * pts[3][1],
    ];
    (
      mid,
      [pts[0][0] - pts[1][0], pts[0][1] - pts[1][1]],
      [pts[3][0] - pts[2][0], pts[3][1] - pts[2][1]],
    )
  } else {
    p = if edge.routing == "orthogonal" && pts.len() >= 3 {
      paint_rounded_orthogonal(p, pts, 10.0)
    } else {
      let mut q = p
        .begin_path()
        .move_to(px(pts[0][0] as f32), px(pts[0][1] as f32));
      for pt in &pts[1..] {
        q = q.line_to(px(pt[0] as f32), px(pt[1] as f32));
      }
      q.stroke()
    };
    let n = pts.len();
    (
      polyline_midpoint(pts),
      [pts[0][0] - pts[1][0], pts[0][1] - pts[1][1]],
      [pts[n - 1][0] - pts[n - 2][0], pts[n - 1][1] - pts[n - 2][1]],
    )
  };

  p = p.line_dash(&[]);
  if let Some(&tip) = pts.last() {
    p = paint_edge_marker(p, &edge.arrow_end, tip, end_dir, stroke_col);
  }
  p = paint_edge_marker(p, &edge.arrow_start, pts[0], start_dir, stroke_col);
  if !edge.label.trim().is_empty() {
    p = paint_edge_label(p, edge.label.trim(), mid, stroke_col, dark);
  }
  p.restore()
}

pub(super) fn paint_rounded_orthogonal(mut p: Painter, pts: &[[f64; 2]], radius: f64) -> Painter {
  p = p
    .begin_path()
    .move_to(px(pts[0][0] as f32), px(pts[0][1] as f32));
  for i in 1..pts.len() - 1 {
    let (prev, curr, next) = (pts[i - 1], pts[i], pts[i + 1]);
    let (v1, v2) = (
      [prev[0] - curr[0], prev[1] - curr[1]],
      [next[0] - curr[0], next[1] - curr[1]],
    );
    let (d1, d2) = (v1[0].hypot(v1[1]), v2[0].hypot(v2[1]));
    if d1 < 1e-3 || d2 < 1e-3 {
      continue;
    }
    let r = radius.min(d1 * 0.5).min(d2 * 0.5);
    let before = [curr[0] + (v1[0] / d1) * r, curr[1] + (v1[1] / d1) * r];
    let after = [curr[0] + (v2[0] / d2) * r, curr[1] + (v2[1] / d2) * r];
    p = p
      .line_to(px(before[0] as f32), px(before[1] as f32))
      .quadratic_curve_to(
        point(px(curr[0] as f32), px(curr[1] as f32)),
        point(px(after[0] as f32), px(after[1] as f32)),
      );
  }
  let last = pts[pts.len() - 1];
  p.line_to(px(last[0] as f32), px(last[1] as f32)).stroke()
}

pub(super) fn paint_edge_marker(
  p: Painter,
  marker: &str,
  tip: [f64; 2],
  dir: [f64; 2],
  color: Rgba,
) -> Painter {
  match marker {
    "arrow" => paint_arrow_head(p, tip, dir, color),
    "dot" => p
      .fill_color(color)
      .begin_path()
      .arc(
        px(tip[0] as f32),
        px(tip[1] as f32),
        px(3.5),
        radians(0.0),
        radians(TAU),
      )
      .fill(),
    "diamond" => {
      let len = dir[0].hypot(dir[1]);
      if len < 1e-3 {
        return p;
      }
      let (ux, uy) = (dir[0] / len, dir[1] / len);
      let (mx, my) = (tip[0] - ux * 5.0, tip[1] - uy * 5.0);
      p.fill_color(color)
        .begin_path()
        .move_to(px(tip[0] as f32), px(tip[1] as f32))
        .line_to(px((mx - uy * 4.0) as f32), px((my + ux * 4.0) as f32))
        .line_to(
          px((tip[0] - ux * 10.0) as f32),
          px((tip[1] - uy * 10.0) as f32),
        )
        .line_to(px((mx + uy * 4.0) as f32), px((my - ux * 4.0) as f32))
        .close_path()
        .fill()
    }
    _ => p,
  }
}

pub(super) fn paint_arrow_head(p: Painter, tip: [f64; 2], dir: [f64; 2], color: Rgba) -> Painter {
  let len = dir[0].hypot(dir[1]);
  if len < 1e-3 {
    return p;
  }
  let (ux, uy) = (dir[0] / len, dir[1] / len);
  let (bx, by) = (tip[0] - ux * 9.0, tip[1] - uy * 9.0);
  p.fill_color(color)
    .begin_path()
    .move_to(px(tip[0] as f32), px(tip[1] as f32))
    .line_to(px((bx - uy * 4.5) as f32), px((by + ux * 4.5) as f32))
    .line_to(px((bx + uy * 4.5) as f32), px((by - ux * 4.5) as f32))
    .close_path()
    .fill()
}

pub(super) fn paint_edge_label(
  p: Painter,
  label: &str,
  mid: [f64; 2],
  border: Rgba,
  dark: bool,
) -> Painter {
  let est_w = (label
    .chars()
    .map(|c| if c.is_ascii() { 7.2 } else { 13.0 })
    .sum::<f32>()
    + 12.0)
    .max(28.0);
  let rect = Bounds::new(
    point(px(mid[0] as f32 - est_w * 0.5), px(mid[1] as f32 - 10.0)),
    size(px(est_w), px(20.0)),
  );
  p.fill_color(if dark {
    bc::SURFACE_DARK
  } else {
    rgb_const(0xFFFFFF)
  })
  .stroke_color(Rgba { a: 0.6, ..border })
  .line_width(px(0.8))
  .begin_path()
  .round_rect(rect, px(4.0))
  .fill()
  .stroke()
  .fill_color(bc::ink(dark))
  .font("12px system-ui")
  .text_align(CanvasTextAlign::Center)
  .text_baseline(CanvasTextBaseline::Middle)
  .fill_text(label, px(mid[0] as f32), px(mid[1] as f32))
}

pub(super) fn paint_node(mut p: Painter, node: &BoardNode, dark: bool, hide_text: bool) -> Painter {
  let (x, y, w, h) = (
    node.x as f32,
    node.y as f32,
    node.w.max(8.0) as f32,
    node.h.max(8.0) as f32,
  );
  let (cx, cy) = (x + w * 0.5, y + h * 0.5);
  let adapted_white = dark && node.style.fill.eq_ignore_ascii_case("#FFFFFF");
  let fill_opt = if node.style.fill == "transparent" || node.style.fill == "none" {
    None
  } else if adapted_white {
    Some(bc::SURFACE_DARK)
  } else {
    parse_hex_rgba(&node.style.fill).or(Some(rgb_const(0xFFFFFF)))
  };
  let stroke_opt = if node.style.stroke == "transparent" || node.style.stroke == "none" {
    None
  } else {
    parse_hex_rgba(&node.style.stroke).or(Some(bc::DEFAULT_STROKE))
  };
  let sw = (node.style.stroke_width as f32).max(0.0);

  p = p.save();
  if node.rot.abs() > 0.1 {
    p = p
      .translate(px(cx), px(cy))
      .rotate(radians((node.rot as f32).to_radians()))
      .translate(px(-cx), px(-cy));
  }

  if node.kind == "icon_card" {
    // Standalone frameless architecture icon (no surrounding box fill/border).
    let has_text = !node.text.trim().is_empty();
    let reserve_label = has_text || hide_text;
    let fs = (node.style.font_size as f32).clamp(9.0, 32.0);
    let label_h = if reserve_label {
      (fs * 1.45).clamp(16.0, h * 0.42)
    } else {
      0.0
    };
    let icon_area_h = if reserve_label {
      (h - label_h - 6.0).max(20.0)
    } else {
      (h - 8.0).max(20.0)
    };
    let icon_size = icon_area_h.min((w - 8.0).max(20.0));
    let icon_x = cx - icon_size * 0.5;
    let icon_y = if reserve_label {
      y + 2.0 + (icon_area_h - icon_size) * 0.5
    } else {
      cy - icon_size * 0.5
    };
    if let Some(icon_id) = node.icon.as_deref()
      && !icon_id.is_empty()
    {
      p = paint_tech_icon_on_canvas(
        p,
        icon_id,
        icon_x,
        icon_y,
        icon_size,
        stroke_opt.unwrap_or(bc::BRAND),
      );
    }
    if !hide_text && has_text {
      let text_col = if dark && node.style.text_color.eq_ignore_ascii_case("#1F2329") {
        bc::INK_DARK
      } else {
        parse_hex_rgba(&node.style.text_color).unwrap_or_else(|| bc::ink(dark))
      };
      p = paint_icon_caption_text(p, node, x, y + h - label_h, w, label_h, text_col);
    }
    return p.restore();
  }

  if node.kind == "cylinder" {
    p = paint_cylinder(p, x, y, w, h, fill_opt, stroke_opt, sw, node.style.dashed);
  } else if node.kind == "frame" {
    let rect = Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
    if let Some(fill) = fill_opt {
      p = p
        .fill_color(Rgba {
          a: if dark { 0.18 } else { 0.70 },
          ..fill
        })
        .begin_path()
        .round_rect(rect, px(10.0))
        .fill();
    }
    if let Some(stroke) = stroke_opt
      && sw > 0.0
    {
      p = p
        .stroke_color(stroke)
        .line_width(px(sw))
        .line_join(LineJoin::Round);
      if node.style.dashed {
        p = p.line_dash(&[px(6.0), px(4.0)]);
      }
      p = p
        .begin_path()
        .round_rect(rect, px(10.0))
        .stroke()
        .line_dash(&[]);
    }
  } else {
    let elevated = matches!(
      node.kind.as_str(),
      "sticky" | "rounded" | "mind_root" | "mind_node"
    );
    if let Some(fill) = fill_opt {
      if elevated {
        // Crisp lightweight offset drop shadow (avoids per-node Direct2D Gaussian
        // blur effect pipelines and nested command lists during 60-120fps drag).
        let is_sticky = node.kind == "sticky";
        let (dy, alpha) = match (is_sticky, dark) {
          (true, true) => (3.5, 0.24),
          (true, false) => (3.0, 0.08),
          (false, true) => (2.0, 0.16),
          (false, false) => (1.8, 0.05),
        };
        p = build_node_shape_path(
          p.fill_color(rgba_const(0x000000, alpha)),
          node,
          x,
          y + dy,
          w,
          h,
        )
        .fill();
      }
      p = build_node_shape_path(p.fill_color(fill), node, x, y, w, h).fill();
    }
    if let Some(stroke) = stroke_opt
      && sw > 0.0
    {
      p = p
        .stroke_color(stroke)
        .line_width(px(sw))
        .line_join(LineJoin::Round);
      if node.style.dashed {
        p = p.line_dash(&[px(6.0), px(4.0)]);
      }
      p = build_node_shape_path(p, node, x, y, w, h)
        .stroke()
        .line_dash(&[]);
      if node.kind == "sticky" {
        let fold = 14.0f32.min(w * 0.25).min(h * 0.35);
        p = p
          .fill_color(rgba_const(0x000000, 0.06))
          .begin_path()
          .move_to(px(x + w - fold), px(y + h))
          .line_to(px(x + w - fold), px(y + h - fold))
          .line_to(px(x + w), px(y + h - fold))
          .close_path()
          .fill()
          .stroke_color(stroke)
          .line_width(px(1.0))
          .begin_path()
          .move_to(px(x + w - fold), px(y + h))
          .line_to(px(x + w - fold), px(y + h - fold))
          .line_to(px(x + w), px(y + h - fold))
          .stroke();
      }
    }
  }

  let mut text_top_shift = 0.0f32;
  if let Some(icon_id) = node.icon.as_deref()
    && !icon_id.is_empty()
  {
    p = paint_tech_icon_on_canvas(
      p,
      icon_id,
      cx - 13.0,
      y + 11.0,
      26.0,
      stroke_opt.unwrap_or(bc::BRAND),
    );
    text_top_shift = 15.0;
  }
  if !hide_text && !node.text.is_empty() {
    let text_col = if dark
      && node.style.text_color.eq_ignore_ascii_case("#1F2329")
      && (adapted_white || fill_opt.is_none())
    {
      bc::INK_DARK
    } else {
      parse_hex_rgba(&node.style.text_color).unwrap_or_else(|| bc::ink(dark))
    };
    p = paint_node_text(p, node, x, y, w, h, text_top_shift, text_col);
  }
  p.restore()
}

pub(super) fn paint_icon_caption_text(
  mut p: Painter,
  node: &BoardNode,
  x: f32,
  y: f32,
  w: f32,
  h: f32,
  text_col: Rgba,
) -> Painter {
  let fs = (node.style.font_size as f32).clamp(9.0, 32.0);
  let font_spec = format!("{fs:.1}px system-ui");
  let max_w = (w - 8.0).max(24.0);
  let lines = wrap_text_lines(&node.text, max_w, fs);
  let line_h = fs * 1.32;
  let total_h = (lines.len() as f32) * line_h;
  let start_y = y + h * 0.5 - total_h * 0.5 + line_h * 0.5;
  p = p
    .fill_color(text_col)
    .font(&font_spec)
    .text_align(CanvasTextAlign::Center)
    .text_baseline(CanvasTextBaseline::Middle);
  for (i, line) in lines.iter().enumerate() {
    p = p.fill_text_max_width(
      line,
      px(x + w * 0.5),
      px(start_y + (i as f32) * line_h),
      px(max_w),
    );
  }
  p
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_cylinder(
  mut p: Painter,
  x: f32,
  y: f32,
  w: f32,
  h: f32,
  fill_opt: Option<Rgba>,
  stroke_opt: Option<Rgba>,
  sw: f32,
  dashed: bool,
) -> Painter {
  let (rx, ry) = (w * 0.5, (h * 0.16).clamp(6.0, 14.0));
  let (cx, top_y, bot_y) = (x + rx, y + ry, y + h - ry);
  let body = |q: Painter| {
    q.begin_path()
      .move_to(px(x), px(top_y))
      .ellipse(
        point(px(cx), px(top_y)),
        size(px(rx), px(ry)),
        radians(0.0),
        radians(PI),
        radians(TAU),
        false,
      )
      .line_to(px(x + w), px(bot_y))
      .ellipse(
        point(px(cx), px(bot_y)),
        size(px(rx), px(ry)),
        radians(0.0),
        radians(0.0),
        radians(PI),
        false,
      )
      .close_path()
  };
  if let Some(fill) = fill_opt {
    p = body(p.fill_color(fill)).fill();
  }
  if let Some(stroke) = stroke_opt
    && sw > 0.0
  {
    p = p
      .stroke_color(stroke)
      .line_width(px(sw))
      .line_join(LineJoin::Round);
    if dashed {
      p = p.line_dash(&[px(6.0), px(4.0)]);
    }
    p = body(p).stroke().line_dash(&[]);
  }
  if let Some(fill) = fill_opt {
    p = p
      .fill_color(fill)
      .begin_path()
      .ellipse(
        point(px(cx), px(top_y)),
        size(px(rx), px(ry)),
        radians(0.0),
        radians(0.0),
        radians(TAU),
        false,
      )
      .fill();
  }
  if let Some(stroke) = stroke_opt
    && sw > 0.0
  {
    p = p
      .stroke_color(stroke)
      .line_width(px(sw))
      .begin_path()
      .ellipse(
        point(px(cx), px(top_y)),
        size(px(rx), px(ry)),
        radians(0.0),
        radians(0.0),
        radians(TAU),
        false,
      )
      .stroke();
  }
  p
}

pub(super) fn build_node_shape_path(
  p: Painter,
  node: &BoardNode,
  x: f32,
  y: f32,
  w: f32,
  h: f32,
) -> Painter {
  let rect = Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
  let (cx, cy) = (x + w * 0.5, y + h * 0.5);
  match node.kind.as_str() {
    "rect" => p.begin_path().rect(rect),
    "pill" => p.begin_path().round_rect(rect, px((h * 0.5).min(w * 0.5))),
    "ellipse" => p.begin_path().ellipse(
      point(px(cx), px(cy)),
      size(px(w * 0.5), px(h * 0.5)),
      radians(0.0),
      radians(0.0),
      radians(TAU),
      false,
    ),
    "diamond" => p
      .begin_path()
      .move_to(px(cx), px(y))
      .line_to(px(x + w), px(cy))
      .line_to(px(cx), px(y + h))
      .line_to(px(x), px(cy))
      .close_path(),
    "parallelogram" => {
      let sk = (w * 0.14).min(24.0);
      p.begin_path()
        .move_to(px(x + sk), px(y))
        .line_to(px(x + w), px(y))
        .line_to(px(x + w - sk), px(y + h))
        .line_to(px(x), px(y + h))
        .close_path()
    }
    "hexagon" => {
      let sk = (w * 0.16).min(24.0);
      p.begin_path()
        .move_to(px(x + sk), px(y))
        .line_to(px(x + w - sk), px(y))
        .line_to(px(x + w), px(cy))
        .line_to(px(x + w - sk), px(y + h))
        .line_to(px(x + sk), px(y + h))
        .line_to(px(x), px(cy))
        .close_path()
    }
    "triangle" => p
      .begin_path()
      .move_to(px(cx), px(y))
      .line_to(px(x + w), px(y + h))
      .line_to(px(x), px(y + h))
      .close_path(),
    "sticky" => {
      let fold = 14.0f32.min(w * 0.25).min(h * 0.35);
      p.begin_path()
        .move_to(px(x), px(y))
        .line_to(px(x + w), px(y))
        .line_to(px(x + w), px(y + h - fold))
        .line_to(px(x + w - fold), px(y + h))
        .line_to(px(x), px(y + h))
        .close_path()
    }
    "document" => {
      let wave = (h * 0.14).clamp(6.0, 14.0);
      let by = y + h - wave;
      p.begin_path()
        .move_to(px(x), px(y))
        .line_to(px(x + w), px(y))
        .line_to(px(x + w), px(by))
        .quadratic_curve_to(
          point(px(x + w * 0.75), px(by - wave)),
          point(px(cx), px(by)),
        )
        .quadratic_curve_to(point(px(x + w * 0.25), px(by + wave)), point(px(x), px(by)))
        .close_path()
    }
    "cloud" => p
      .begin_path()
      .move_to(px(x + w * 0.25), px(y + h * 0.82))
      .bezier_curve_to(
        point(px(x + w * 0.04), px(y + h * 0.82)),
        point(px(x + w * 0.04), px(y + h * 0.45)),
        point(px(x + w * 0.22), px(y + h * 0.42)),
      )
      .bezier_curve_to(
        point(px(x + w * 0.24), px(y + h * 0.12)),
        point(px(x + w * 0.58), px(y + h * 0.10)),
        point(px(x + w * 0.68), px(y + h * 0.30)),
      )
      .bezier_curve_to(
        point(px(x + w * 0.96), px(y + h * 0.30)),
        point(px(x + w * 0.98), px(y + h * 0.82)),
        point(px(x + w * 0.78), px(y + h * 0.82)),
      )
      .close_path(),
    "text" => p.begin_path().round_rect(rect, px(4.0)),
    _ => p
      .begin_path()
      .round_rect(rect, px(if node.kind == "mind_root" { 10.0 } else { 8.0 })),
  }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_node_text(
  mut p: Painter,
  node: &BoardNode,
  x: f32,
  y: f32,
  w: f32,
  h: f32,
  top_shift: f32,
  text_col: Rgba,
) -> Painter {
  if node.kind == "frame" {
    let title = node.text.lines().next().unwrap_or("");
    return p
      .fill_color(text_col)
      .font("600 12.5px system-ui")
      .text_align(CanvasTextAlign::Left)
      .text_baseline(CanvasTextBaseline::Middle)
      .fill_text_max_width(title, px(x + 12.0), px(y + 15.0), px((w - 24.0).max(24.0)));
  }
  let fs = (node.style.font_size as f32).clamp(9.0, 32.0);
  let font_spec = if node.kind == "mind_root" {
    format!("600 {fs:.1}px system-ui")
  } else {
    format!("{fs:.1}px system-ui")
  };
  let pad_x = if node.kind == "diamond" { 22.0 } else { 10.0 };
  let max_w = (w - pad_x * 2.0).max(24.0);
  let lines = wrap_text_lines(&node.text, max_w, fs);
  let line_h = fs * 1.36;
  let start_y = (y + h * 0.5 + top_shift - (lines.len() as f32) * line_h * 0.5)
    .clamp(y + 8.0, (y + h - 8.0).max(y + 8.0))
    + line_h * 0.5;
  let (align, tx) = match node.style.align.as_str() {
    "left" => (CanvasTextAlign::Left, x + pad_x),
    "right" => (CanvasTextAlign::Right, x + w - pad_x),
    _ => (CanvasTextAlign::Center, x + w * 0.5),
  };
  p = p
    .fill_color(text_col)
    .font(&font_spec)
    .text_align(align)
    .text_baseline(CanvasTextBaseline::Middle);
  for (i, line) in lines.iter().enumerate() {
    p = p.fill_text_max_width(line, px(tx), px(start_y + (i as f32) * line_h), px(max_w));
  }
  p
}

/// Smooth quadratic-Bezier-midpoint freehand pen strokes (1:1 with `board_painter.dart`).
pub(super) fn paint_strokes(mut p: Painter, s: &BoardSession) -> Painter {
  p = p.save().line_cap(LineCap::Round).line_join(LineJoin::Round);
  let draw_one = |pts: &[[f64; 2]], color: &str, width: f64, mut q: Painter| -> Painter {
    if pts.len() < 2 {
      return q;
    }
    q = q
      .stroke_color(parse_hex_rgba(color).unwrap_or(bc::BRAND))
      .line_width(px((width as f32).max(1.2)))
      .begin_path()
      .move_to(px(pts[0][0] as f32), px(pts[0][1] as f32));
    for i in 1..pts.len() - 1 {
      let (p0, p1) = (pts[i], pts[i + 1]);
      let mid = [(p0[0] + p1[0]) * 0.5, (p0[1] + p1[1]) * 0.5];
      q = q.quadratic_curve_to(
        point(px(p0[0] as f32), px(p0[1] as f32)),
        point(px(mid[0] as f32), px(mid[1] as f32)),
      );
    }
    let last = pts[pts.len() - 1];
    q.line_to(px(last[0] as f32), px(last[1] as f32)).stroke()
  };
  for stroke in &s.snapshot().strokes {
    p = draw_one(&stroke.points, &stroke.color, stroke.width, p);
  }
  if let GestureState::Stroke(active) = s.gesture() {
    p = draw_one(
      &active.stroke.points,
      &active.stroke.color,
      active.stroke.width,
      p,
    );
  }
  p.restore()
}

/// Mind-map collapse/expand badges (`r=8` circle at `(x + w + 10, y + h / 2)`).
pub(super) fn paint_collapse_badges(
  mut p: Painter,
  snap: &BoardSnapshot,
  hidden: &HashSet<String>,
  dark: bool,
) -> Painter {
  let mut child_count: HashMap<&str, usize> = HashMap::new();
  for n in &snap.nodes {
    if let Some(pid) = n.parent_id.as_deref() {
      *child_count.entry(pid).or_insert(0) += 1;
    }
  }
  for n in &snap.nodes {
    if hidden.contains(&n.id) || (n.kind != "mind_root" && n.kind != "mind_node") {
      continue;
    }
    let Some(&count) = child_count.get(n.id.as_str()) else {
      continue;
    };
    if count == 0 {
      continue;
    }
    let (cx, cy) = ((n.x + n.w + 10.0) as f32, (n.y + n.h * 0.5) as f32);
    let bg = if n.collapsed {
      bc::BRAND
    } else if dark {
      bc::CHIP_DARK
    } else {
      rgb_const(0xFFFFFF)
    };
    let fg = if n.collapsed {
      rgb_const(0xFFFFFF)
    } else {
      bc::BRAND
    };
    let label = if n.collapsed {
      count.to_string()
    } else {
      "-".to_string()
    };
    p = p
      .fill_color(bg)
      .stroke_color(bc::BRAND)
      .line_width(px(1.2))
      .begin_path()
      .arc(px(cx), px(cy), px(8.0), radians(0.0), radians(TAU))
      .fill()
      .stroke()
      .fill_color(fg)
      .font("600 11px system-ui")
      .text_align(CanvasTextAlign::Center)
      .text_baseline(CanvasTextBaseline::Middle)
      .fill_text(&label, px(cx), px(cy));
  }
  p
}

pub(super) fn paint_overlays(
  mut p: Painter,
  s: &BoardSession,
  visible_nodes: &[&BoardNode],
  inv_z: f32,
) -> Painter {
  let (accent, selected_ids, editing_id) = (bc::BRAND, s.selected_node_ids(), s.editing_node_id());

  for node in visible_nodes {
    if !selected_ids.contains(&node.id) {
      continue;
    }
    let is_editing = editing_id == Some(node.id.as_str());
    let pad = if is_editing { 2.5 * inv_z } else { 2.0 * inv_z };
    let halo = Bounds::new(
      point(px(node.x as f32 - pad), px(node.y as f32 - pad)),
      size(px(node.w as f32 + pad * 2.0), px(node.h as f32 + pad * 2.0)),
    );
    p = p
      .stroke_color(accent)
      .line_width(px(1.8 * inv_z))
      .begin_path()
      .rect(halo)
      .stroke();
  }

  // All 8 resize handles ONLY on single selection & not editing
  if selected_ids.len() == 1
    && editing_id.is_none()
    && let Some(node) = visible_nodes.iter().find(|n| n.id == selected_ids[0])
  {
    p = paint_8_resize_handles(p, node, inv_z, accent);
  }

  // 4 anchor ports on single-selected AND hovered non-frame nodes
  let mut port_targets: Vec<&str> = Vec::with_capacity(2);
  if selected_ids.len() == 1 {
    port_targets.push(selected_ids[0].as_str());
  }
  if let Some(hid) = s.hovered_node_id()
    && !port_targets.contains(&hid)
  {
    port_targets.push(hid);
  }
  for tid in port_targets {
    if editing_id != Some(tid)
      && let Some(node) = visible_nodes.iter().find(|n| n.id == tid)
      && node.kind != "frame"
    {
      p = paint_anchor_ports(p, node, inv_z, accent);
    }
  }

  for guide in s.snap_guides() {
    p = paint_snap_guide(p, guide, inv_z, bc::GUIDE);
  }
  if let GestureState::Connector(pc) = s.gesture() {
    p = paint_pending_connector(p, pc, inv_z, accent);
  }
  if let GestureState::Marquee(m) = s.gesture() {
    let rect = Bounds::new(
      point(px(m.rect.x as f32), px(m.rect.y as f32)),
      size(px(m.rect.w as f32), px(m.rect.h as f32)),
    );
    p = p
      .save()
      .fill_color(bc::BRAND_MARQUEE)
      .stroke_color(accent)
      .line_width(px(1.2 * inv_z))
      .begin_path()
      .rect(rect)
      .fill()
      .stroke()
      .restore();
  }
  p
}

pub(super) fn paint_8_resize_handles(
  mut p: Painter,
  node: &BoardNode,
  inv_z: f32,
  accent: Rgba,
) -> Painter {
  let (hs, half) = (6.5 * inv_z, 3.25 * inv_z);
  let (x, y, w, h) = (node.x as f32, node.y as f32, node.w as f32, node.h as f32);
  let (cx, cy) = (x + w * 0.5, y + h * 0.5);
  for (hx, hy) in [
    (x, y),
    (cx, y),
    (x + w, y),
    (x + w, cy),
    (x + w, y + h),
    (cx, y + h),
    (x, y + h),
    (x, cy),
  ] {
    let hr = Bounds::new(point(px(hx - half), px(hy - half)), size(px(hs), px(hs)));
    p = p
      .fill_color(rgb_const(0xFFFFFF))
      .stroke_color(accent)
      .line_width(px(1.4 * inv_z))
      .begin_path()
      .rect(hr)
      .fill()
      .stroke();
  }
  p
}

pub(super) fn paint_anchor_ports(
  mut p: Painter,
  node: &BoardNode,
  inv_z: f32,
  accent: Rgba,
) -> Painter {
  let r = 4.2 * inv_z;
  for (ax, ay) in [
    ((node.x + node.w * 0.5) as f32, node.y as f32),
    ((node.x + node.w) as f32, (node.y + node.h * 0.5) as f32),
    ((node.x + node.w * 0.5) as f32, (node.y + node.h) as f32),
    (node.x as f32, (node.y + node.h * 0.5) as f32),
  ] {
    p = p
      .fill_color(accent)
      .stroke_color(rgb_const(0xFFFFFF))
      .line_width(px(1.5 * inv_z))
      .begin_path()
      .arc(px(ax), px(ay), px(r), radians(0.0), radians(TAU))
      .fill()
      .stroke();
  }
  p
}

pub(super) fn paint_snap_guide(p: Painter, g: &SnapGuide, inv_z: f32, color: Rgba) -> Painter {
  let (x1, y1, x2, y2) = if g.vertical {
    (g.coord as f32, g.start as f32, g.coord as f32, g.end as f32)
  } else {
    (g.start as f32, g.coord as f32, g.end as f32, g.coord as f32)
  };
  p.save()
    .stroke_color(color)
    .line_width(px(1.0 * inv_z))
    .line_dash(&[px(4.5 * inv_z), px(3.5 * inv_z)])
    .begin_path()
    .move_to(px(x1), px(y1))
    .line_to(px(x2), px(y2))
    .stroke()
    .restore()
}

pub(super) fn paint_pending_connector(
  p: Painter,
  pc: &PendingConnector,
  inv_z: f32,
  accent: Rgba,
) -> Painter {
  let (from, to) = (pc.from_world, pc.current_world);
  let p = p
    .save()
    .stroke_color(accent)
    .line_width(px(2.0 * inv_z))
    .begin_path()
    .move_to(px(from[0] as f32), px(from[1] as f32))
    .line_to(px(to[0] as f32), px(to[1] as f32))
    .stroke();
  paint_arrow_head(p, to, [to[0] - from[0], to[1] - from[1]], accent).restore()
}

/// Paint any of the 20 technical architecture vector icons directly onto `Painter` (24×24 space).
pub(super) fn paint_tech_icon_on_canvas(
  mut p: Painter,
  id: &str,
  left: f32,
  top: f32,
  box_size: f32,
  color: Rgba,
) -> Painter {
  let scale = box_size / 24.0;
  let icon_lw = (1.8 / scale.powf(0.45)).clamp(0.95, 1.8);
  p = p
    .save()
    .translate(px(left), px(top))
    .scale(scale, scale)
    .stroke_color(color)
    .fill_color(color)
    .line_width(px(icon_lw))
    .line_cap(LineCap::Round)
    .line_join(LineJoin::Round);
  let rr = |x: f32, y: f32, w: f32, h: f32| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
  p = match id {
    "server" => p
      .begin_path()
      .round_rect(rr(3.0, 4.0, 18.0, 6.0), px(1.5))
      .round_rect(rr(3.0, 14.0, 18.0, 6.0), px(1.5))
      .stroke()
      .begin_path()
      .arc(px(7.0), px(7.0), px(1.1), radians(0.0), radians(TAU))
      .arc(px(7.0), px(17.0), px(1.1), radians(0.0), radians(TAU))
      .fill(),
    "database" => p
      .begin_path()
      .ellipse(
        point(px(12.0), px(5.5)),
        size(px(7.5), px(2.7)),
        radians(0.0),
        radians(0.0),
        radians(TAU),
        false,
      )
      .move_to(px(4.5), px(5.5))
      .line_to(px(4.5), px(18.5))
      .move_to(px(19.5), px(5.5))
      .line_to(px(19.5), px(18.5))
      .stroke()
      .begin_path()
      .ellipse(
        point(px(12.0), px(18.5)),
        size(px(7.5), px(2.7)),
        radians(0.0),
        radians(0.0),
        radians(PI),
        false,
      )
      .stroke()
      .begin_path()
      .ellipse(
        point(px(12.0), px(12.0)),
        size(px(7.5), px(2.7)),
        radians(0.0),
        radians(0.0),
        radians(PI),
        false,
      )
      .stroke(),
    "cache" => p
      .begin_path()
      .move_to(px(13.0), px(2.0))
      .line_to(px(4.0), px(14.0))
      .line_to(px(11.0), px(14.0))
      .line_to(px(10.0), px(22.0))
      .line_to(px(20.0), px(10.0))
      .line_to(px(13.0), px(10.0))
      .close_path()
      .stroke(),
    "queue" => p
      .begin_path()
      .round_rect(rr(3.0, 5.0, 4.0, 14.0), px(1.0))
      .round_rect(rr(10.0, 5.0, 4.0, 14.0), px(1.0))
      .round_rect(rr(17.0, 5.0, 4.0, 14.0), px(1.0))
      .stroke(),
    "gateway" => p
      .begin_path()
      .arc(px(12.0), px(12.0), px(8.0), radians(0.0), radians(TAU))
      .move_to(px(4.0), px(12.0))
      .line_to(px(20.0), px(12.0))
      .stroke()
      .begin_path()
      .ellipse(
        point(px(12.0), px(12.0)),
        size(px(4.0), px(8.0)),
        radians(0.0),
        radians(0.0),
        radians(TAU),
        false,
      )
      .stroke(),
    "cloud" => p
      .begin_path()
      .move_to(px(7.0), px(18.0))
      .line_to(px(17.5), px(18.0))
      .bezier_curve_to(
        point(px(21.0), px(18.0)),
        point(px(21.5), px(11.0)),
        point(px(17.5), px(10.5)),
      )
      .bezier_curve_to(
        point(px(16.5), px(5.5)),
        point(px(9.0), px(5.5)),
        point(px(7.6), px(9.5)),
      )
      .bezier_curve_to(
        point(px(3.5), px(10.0)),
        point(px(3.5), px(18.0)),
        point(px(7.0), px(18.0)),
      )
      .close_path()
      .stroke(),
    "browser" => p
      .begin_path()
      .round_rect(rr(3.0, 4.0, 18.0, 16.0), px(2.0))
      .move_to(px(3.0), px(9.0))
      .line_to(px(21.0), px(9.0))
      .stroke()
      .begin_path()
      .arc(px(6.5), px(6.5), px(0.9), radians(0.0), radians(TAU))
      .arc(px(9.5), px(6.5), px(0.9), radians(0.0), radians(TAU))
      .fill(),
    "mobile" => p
      .begin_path()
      .round_rect(rr(6.5, 2.5, 11.0, 19.0), px(2.0))
      .move_to(px(10.5), px(18.5))
      .line_to(px(13.5), px(18.5))
      .stroke(),
    "user" => p
      .begin_path()
      .arc(px(12.0), px(8.0), px(3.5), radians(0.0), radians(TAU))
      .stroke()
      .begin_path()
      .ellipse(
        point(px(12.0), px(20.0)),
        size(px(7.0), px(6.0)),
        radians(0.0),
        radians(PI),
        radians(TAU),
        false,
      )
      .stroke(),
    "lock" => p
      .begin_path()
      .round_rect(rr(5.0, 11.0, 14.0, 10.0), px(2.0))
      .stroke()
      .begin_path()
      .ellipse(
        point(px(12.0), px(11.0)),
        size(px(4.0), px(6.5)),
        radians(0.0),
        radians(PI),
        radians(TAU),
        false,
      )
      .stroke(),
    "api" => p
      .begin_path()
      .move_to(px(8.0), px(7.0))
      .line_to(px(4.0), px(12.0))
      .line_to(px(8.0), px(17.0))
      .move_to(px(16.0), px(7.0))
      .line_to(px(20.0), px(12.0))
      .line_to(px(16.0), px(17.0))
      .move_to(px(13.5), px(5.0))
      .line_to(px(10.5), px(19.0))
      .stroke(),
    "container" => p
      .begin_path()
      .move_to(px(12.0), px(3.0))
      .line_to(px(20.0), px(7.5))
      .line_to(px(20.0), px(16.5))
      .line_to(px(12.0), px(21.0))
      .line_to(px(4.0), px(16.5))
      .line_to(px(4.0), px(7.5))
      .close_path()
      .move_to(px(12.0), px(12.0))
      .line_to(px(20.0), px(7.5))
      .move_to(px(12.0), px(12.0))
      .line_to(px(4.0), px(7.5))
      .move_to(px(12.0), px(12.0))
      .line_to(px(12.0), px(21.0))
      .stroke(),
    "storage" => p
      .begin_path()
      .round_rect(rr(3.0, 5.0, 18.0, 14.0), px(2.0))
      .move_to(px(3.0), px(10.0))
      .line_to(px(21.0), px(10.0))
      .move_to(px(8.0), px(14.5))
      .line_to(px(11.5), px(14.5))
      .stroke(),
    "ai" => p
      .begin_path()
      .move_to(px(12.0), px(3.0))
      .line_to(px(14.2), px(8.8))
      .line_to(px(20.0), px(11.0))
      .line_to(px(14.2), px(13.2))
      .line_to(px(12.0), px(19.0))
      .line_to(px(9.8), px(13.2))
      .line_to(px(4.0), px(11.0))
      .line_to(px(9.8), px(8.8))
      .close_path()
      .stroke(),
    "monitor" => p
      .begin_path()
      .round_rect(rr(3.0, 4.0, 18.0, 12.0), px(2.0))
      .move_to(px(6.5), px(12.0))
      .line_to(px(9.5), px(9.0))
      .line_to(px(12.0), px(11.0))
      .line_to(px(15.0), px(7.0))
      .line_to(px(17.5), px(9.0))
      .move_to(px(8.0), px(20.0))
      .line_to(px(16.0), px(20.0))
      .move_to(px(12.0), px(16.0))
      .line_to(px(12.0), px(20.0))
      .stroke(),
    "cdn" => {
      let mut q = p
        .begin_path()
        .arc(px(12.0), px(12.0), px(2.8), radians(0.0), radians(TAU))
        .stroke();
      for (cx, cy) in [(5.0f32, 6.0), (19.0, 6.0), (5.0, 18.0), (19.0, 18.0)] {
        q = q
          .begin_path()
          .arc(px(cx), px(cy), px(1.8), radians(0.0), radians(TAU))
          .move_to(px(cx + (12.0 - cx) * 0.25), px(cy + (12.0 - cy) * 0.25))
          .line_to(px(cx + (12.0 - cx) * 0.65), px(cy + (12.0 - cy) * 0.65))
          .stroke();
      }
      q
    }
    "lb" => {
      let mut q = p
        .begin_path()
        .arc(px(5.0), px(12.0), px(2.2), radians(0.0), radians(TAU))
        .stroke();
      for ny in [6.0f32, 12.0, 18.0] {
        q = q
          .begin_path()
          .arc(px(19.0), px(ny), px(2.0), radians(0.0), radians(TAU))
          .move_to(px(7.2), px(12.0))
          .line_to(px(17.0), px(ny))
          .stroke();
      }
      q
    }
    "firewall" => p
      .begin_path()
      .move_to(px(12.0), px(3.0))
      .line_to(px(19.0), px(6.0))
      .line_to(px(19.0), px(11.5))
      .bezier_curve_to(
        point(px(19.0), px(16.0)),
        point(px(16.0), px(19.5)),
        point(px(12.0), px(21.0)),
      )
      .bezier_curve_to(
        point(px(8.0), px(19.5)),
        point(px(5.0), px(16.0)),
        point(px(5.0), px(11.5)),
      )
      .line_to(px(5.0), px(6.0))
      .close_path()
      .stroke(),
    "worker" => p
      .begin_path()
      .arc(px(12.0), px(12.0), px(3.4), radians(0.0), radians(TAU))
      .stroke()
      .line_width(px(1.4))
      .begin_path()
      .arc(px(12.0), px(12.0), px(7.2), radians(0.0), radians(TAU))
      .stroke(),
    "doc" => p
      .begin_path()
      .move_to(px(6.0), px(3.0))
      .line_to(px(14.0), px(3.0))
      .line_to(px(18.0), px(7.0))
      .line_to(px(18.0), px(21.0))
      .line_to(px(6.0), px(21.0))
      .close_path()
      .move_to(px(9.0), px(11.5))
      .line_to(px(15.0), px(11.5))
      .move_to(px(9.0), px(15.5))
      .line_to(px(15.0), px(15.5))
      .stroke(),
    _ => p
      .begin_path()
      .round_rect(rr(4.0, 4.0, 16.0, 16.0), px(3.0))
      .stroke(),
  };
  p.restore()
}

// ============================================================================
// Dock & Flyout Inline SVG Helpers
// ============================================================================

pub(super) const ICON_CURSOR: &str = r##"<path d="M5 3.5L16.5 11L11.2 12.2L8.8 17L5 3.5Z"/>"##;
pub(super) const ICON_HAND: &str = r##"<path d="M7 11V6.5A1 1 0 0 1 9 6.5V10M9 9.5V5A1 1 0 0 1 11 5V10M11 9.5V5.8A1 1 0 0 1 13 5.8V10M13 10V7.5A1 1 0 0 1 15 7.5V12.5A4.5 4.5 0 0 1 10.5 17H9.5A4 4 0 0 1 5.5 13V10.5A1 1 0 0 1 7.5 10.5"/>"##;
pub(super) const ICON_SHAPES: &str = r##"<rect x="3" y="3" width="6.5" height="6.5" rx="1.2"/><circle cx="14.2" cy="6.2" r="3.2"/><path d="M6.2 11.8L9.6 17.5H2.8Z"/><rect x="11.2" y="11.5" width="6" height="6" rx="1"/>"##;
pub(super) const ICON_SERVER: &str = r##"<rect x="3" y="3.8" width="14" height="5" rx="1.2"/><rect x="3" y="11.2" width="14" height="5" rx="1.2"/><circle cx="6.2" cy="6.3" r="0.8"/><circle cx="6.2" cy="13.7" r="0.8"/>"##;
pub(super) const ICON_STICKY: &str =
  r##"<path d="M4 3.5H16V12.5L12.5 16H4Z"/><path d="M12.5 16V12.5H16"/>"##;
pub(super) const ICON_TEXT: &str = r##"<path d="M4.5 5.5H15.5M10 5.5V15.5M7.5 15.5H12.5"/>"##;
pub(super) const ICON_CONNECTOR: &str = r##"<circle cx="4.8" cy="15.2" r="1.8"/><circle cx="15.2" cy="4.8" r="1.8"/><path d="M6.2 13.8L13.8 6.2"/>"##;
pub(super) const ICON_PEN: &str =
  r##"<path d="M3.5 14.5C5.5 9.5 7.5 13.5 10 9.5C12.5 5.5 14.5 11.5 16.5 6.5"/>"##;
pub(super) const ICON_FRAME: &str =
  r##"<path d="M3.5 6.5V3.5H6.5M13.5 3.5H16.5V6.5M16.5 13.5V16.5H13.5M6.5 16.5H3.5V13.5"/>"##;
pub(super) const ICON_MINDMAP: &str = r##"<rect x="2.5" y="7.8" width="4.8" height="4.4" rx="1"/><rect x="12.5" y="3.5" width="5" height="3.8" rx="1"/><rect x="12.5" y="12.7" width="5" height="3.8" rx="1"/><path d="M7.3 10H10V5.4H12.5M10 10V14.6H12.5"/>"##;
pub(super) const ICON_DRAW: &str =
  r##"<path d="M13.8 4.2L15.8 6.2L7.2 14.8L4.2 15.8L5.2 12.8Z"/>"##;
pub(super) const ICON_WAND: &str =
  r##"<path d="M4 16L13 7M12 4V6M16 8H14M14.8 5.2L13.4 6.6M8 4.5V6"/>"##;
pub(super) const ICON_UPLOAD: &str = r##"<path d="M10 13V4.5M6.5 8L10 4.5L13.5 8M4 15.5H16"/>"##;
pub(super) const ICON_DOWNLOAD: &str =
  r##"<path d="M10 4.5V13M6.5 9.5L10 13L13.5 9.5M4 15.5H16"/>"##;

pub(super) fn dock_svg(size_px: f32, color: &str, inner: &str) -> Svg {
  let markup = format!(
    r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20" fill="none" stroke="{color}" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">{inner}</svg>"##
  );
  svg(ImageSrc::svg_markup(&markup))
    .w(px(size_px))
    .h(px(size_px))
}

pub(super) fn mini_shape_svg(kind: &str, fill: &str, stroke: &str) -> Svg {
  let body = match kind {
    "rect" => format!(
      r#"<rect x="2" y="2" width="30" height="18" fill="{fill}" stroke="{stroke}" stroke-width="1.5"/>"#
    ),
    "ellipse" => format!(
      r#"<ellipse cx="17" cy="11" rx="15" ry="9" fill="{fill}" stroke="{stroke}" stroke-width="1.5"/>"#
    ),
    "diamond" => format!(
      r#"<polygon points="17,1.5 32.5,11 17,20.5 1.5,11" fill="{fill}" stroke="{stroke}" stroke-width="1.5"/>"#
    ),
    "pill" => format!(
      r#"<rect x="2" y="2" width="30" height="18" rx="9" fill="{fill}" stroke="{stroke}" stroke-width="1.5"/>"#
    ),
    "triangle" => format!(
      r#"<polygon points="17,2 32,20 2,20" fill="{fill}" stroke="{stroke}" stroke-width="1.5"/>"#
    ),
    "parallelogram" => format!(
      r#"<polygon points="7,2 32,2 27,20 2,20" fill="{fill}" stroke="{stroke}" stroke-width="1.5"/>"#
    ),
    "hexagon" => format!(
      r#"<polygon points="8,2 26,2 32,11 26,20 8,20 2,11" fill="{fill}" stroke="{stroke}" stroke-width="1.5"/>"#
    ),
    "cylinder" => format!(
      r#"<path d="M3,5 A14,3.5 0 0 1 31,5 L31,17 A14,3.5 0 0 1 3,17 Z" fill="{fill}" stroke="{stroke}" stroke-width="1.4"/><ellipse cx="17" cy="5" rx="14" ry="3.5" fill="{fill}" stroke="{stroke}" stroke-width="1.4"/>"#
    ),
    "document" => format!(
      r#"<path d="M2,2 H32 V17 Q24.5,14 17,17 Q9.5,20 2,17 Z" fill="{fill}" stroke="{stroke}" stroke-width="1.4"/>"#
    ),
    "cloud" => format!(
      r#"<path d="M9,18 H26 C31,18 31,11 26,10 C25,5 15,5 13,9 C6,9 5,18 9,18 Z" fill="{fill}" stroke="{stroke}" stroke-width="1.4"/>"#
    ),
    "sticky" => format!(
      r#"<path d="M3,2 H31 V15 L25,20 H3 Z" fill="{fill}" stroke="{stroke}" stroke-width="1.4"/><path d="M25,20 V15 H31" fill="none" stroke="{stroke}" stroke-width="1.2"/>"#
    ),
    _ => format!(
      r#"<rect x="2" y="2" width="30" height="18" rx="4" fill="{fill}" stroke="{stroke}" stroke-width="1.5"/>"#
    ),
  };
  let markup =
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 34 22">{body}</svg>"#);
  svg(ImageSrc::svg_markup(&markup)).w(px(34.0)).h(px(22.0))
}

pub(super) fn mini_tech_icon_svg(id: &str, stroke: &str) -> Svg {
  let inner =
    tech_icon_svg_inner(id).unwrap_or(r#"<rect x="4" y="4" width="16" height="16" rx="3"/>"#);
  let markup = format!(
    r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="{stroke}" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">{inner}</svg>"##
  );
  svg(ImageSrc::svg_markup(&markup)).w(px(24.0)).h(px(24.0))
}

// ============================================================================
// Pure Geometry & Text Wrapping Helpers
// ============================================================================

pub(super) fn polyline_midpoint(pts: &[[f64; 2]]) -> [f64; 2] {
  let total: f64 = pts
    .windows(2)
    .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
    .sum();
  if total < 1e-3 {
    return pts[0];
  }
  let (half, mut acc) = (total * 0.5, 0.0);
  for w in pts.windows(2) {
    let seg = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
    if acc + seg >= half && seg > 1e-3 {
      let r = (half - acc) / seg;
      return [
        w[0][0] + (w[1][0] - w[0][0]) * r,
        w[0][1] + (w[1][1] - w[0][1]) * r,
      ];
    }
    acc += seg;
  }
  pts[pts.len() / 2]
}

pub(super) fn wrap_text_lines(text: &str, max_width: f32, font_size: f32) -> Vec<String> {
  let mut lines = Vec::new();
  for para in text.split('\n') {
    if para.is_empty() {
      lines.push(String::new());
      continue;
    }
    let (mut cur, mut cur_w) = (String::new(), 0.0f32);
    for ch in para.chars() {
      let cw = if ch.is_ascii() {
        font_size * 0.56
      } else {
        font_size * 1.02
      };
      if cur_w + cw > max_width && !cur.is_empty() {
        lines.push(std::mem::take(&mut cur));
        cur_w = 0.0;
      }
      cur.push(ch);
      cur_w += cw;
    }
    if !cur.is_empty() {
      lines.push(cur);
    }
  }
  if lines.is_empty() {
    lines.push(String::new());
  }
  lines
}

pub(super) fn parse_hex_rgba(raw: &str) -> Option<Rgba> {
  let hex = raw.trim().strip_prefix('#')?;
  let (r, g, b, a) = match hex.len() {
    3 => (
      u8::from_str_radix(&hex[0..1], 16).ok()? * 17,
      u8::from_str_radix(&hex[1..2], 16).ok()? * 17,
      u8::from_str_radix(&hex[2..3], 16).ok()? * 17,
      255,
    ),
    6 => (
      u8::from_str_radix(&hex[0..2], 16).ok()?,
      u8::from_str_radix(&hex[2..4], 16).ok()?,
      u8::from_str_radix(&hex[4..6], 16).ok()?,
      255,
    ),
    8 => (
      u8::from_str_radix(&hex[0..2], 16).ok()?,
      u8::from_str_radix(&hex[2..4], 16).ok()?,
      u8::from_str_radix(&hex[4..6], 16).ok()?,
      u8::from_str_radix(&hex[6..8], 16).ok()?,
    ),
    _ => return None,
  };
  Some(Rgba {
    r: f32::from(r) / 255.0,
    g: f32::from(g) / 255.0,
    b: f32::from(b) / 255.0,
    a: f32::from(a) / 255.0,
  })
}
