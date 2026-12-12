//! Editable single-page Word export. Callers resolve image resources locally before packaging.
mod inline;
mod layout;

use docx_rs::*;
use mica_md::{Block, InlineText};
use serde_json::Value;
use std::{
  collections::{HashMap, HashSet},
  io::Cursor,
};
use thiserror::Error;

/// Body type size shared with the formula renderer (half points, 1 pt = 1/72 inch).
pub const BODY_FONT_HALF_POINTS: usize = 22;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GraphicKind {
  Image,
  Mermaid,
  Board,
  InlineMath,
  DisplayMath,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct GraphicKey {
  pub kind: GraphicKind,
  pub source: String,
}

#[derive(Debug, Clone)]
pub struct WordGraphic {
  pub png: Vec<u8>,
  /// Logical size at 96 dpi, independent of the raster resolution.
  pub width_px: f64,
  pub height_px: f64,
  /// Distance from the top of an inline formula to its baseline, in logical pixels.
  pub baseline_px: Option<f64>,
}

#[derive(Debug, Error)]
pub enum ExportError {
  #[error("缺少 {0:?} 的导出图像")]
  MissingGraphic(GraphicKind),
  #[error("{0:?} 的 PNG 数据或尺寸无效")]
  InvalidGraphic(GraphicKind),
  #[error("无法写入 Word 文档：{0}")]
  Package(String),
}

pub(crate) fn attr<'a>(block: &'a Block, key: &str) -> &'a str {
  block.data.get(key).and_then(Value::as_str).unwrap_or("")
}

fn block_graphic(b: &Block) -> Option<GraphicKey> {
  let (kind, source) = match b.kind.as_str() {
    "image" => (
      GraphicKind::Image,
      ["file_id", "url", "src"]
        .iter()
        .map(|key| attr(b, key))
        .find(|s| !s.trim().is_empty())
        .unwrap_or(""),
    ),
    "math" | "math_block" => (GraphicKind::DisplayMath, b.text.trim()),
    "mermaid" => (GraphicKind::Mermaid, b.text.as_str()),
    "board" | "mica-board" => (GraphicKind::Board, b.text.as_str()),
    "code" | "code_block" => match attr(b, "language").trim() {
      "mermaid" => (GraphicKind::Mermaid, b.text.as_str()),
      "mica-board" => (GraphicKind::Board, b.text.as_str()),
      _ => return None,
    },
    _ => return None,
  };
  Some(GraphicKey {
    kind,
    source: source.to_owned(),
  })
}

fn table_rows(b: &Block) -> impl Iterator<Item = &[Value]> {
  b.data
    .get("rows")
    .and_then(Value::as_array)
    .into_iter()
    .flatten()
    .filter_map(Value::as_array)
    .map(Vec::as_slice)
}

/// Ordered, unique resources needed by the document, including inline graphics in table cells.
pub fn graphic_keys(blocks: &[Block]) -> Vec<GraphicKey> {
  let mut seen = HashSet::new();
  let mut keys = Vec::new();
  let mut add = |key: GraphicKey| {
    if seen.insert(key.clone()) {
      keys.push(key);
    }
  };
  for b in blocks {
    if let Some(key) = block_graphic(b) {
      add(key);
    } else if b.kind == "table" {
      for cell in table_rows(b).flatten() {
        inline::for_graphics(&mica_md::decode_cell(cell), &mut add);
      }
    } else if b.kind != "code_block" && b.kind != "code" {
      inline::for_graphics(&inline::block_text(b), &mut add);
    }
  }
  keys
}

pub(crate) type Graphics = HashMap<GraphicKey, WordGraphic>;

fn graphic_run(
  key: &GraphicKey,
  graphics: &Graphics,
  available_px: f64,
) -> Result<Run, ExportError> {
  let g = graphics
    .get(key)
    .ok_or(ExportError::MissingGraphic(key.kind))?;
  if !g.png.starts_with(b"\x89PNG\r\n\x1a\n")
    || ![g.width_px, g.height_px]
      .into_iter()
      .all(|v| v.is_finite() && v > 0.0)
  {
    return Err(ExportError::InvalidGraphic(key.kind));
  }
  let scale = (available_px / g.width_px)
    .min(layout::BODY_HEIGHT_PX / g.height_px)
    .min(1.0);
  let emu = |px: f64| (px * scale * 9525.0).round().max(1.0) as u32;
  let pic = Pic::new_with_dimensions(g.png.clone(), 1, 1).size(emu(g.width_px), emu(g.height_px));
  let mut run = Run::new().add_image(pic);
  if key.kind == GraphicKind::InlineMath
    && let Some(baseline) = g.baseline_px
  {
    let drop_half_points =
      ((g.height_px - baseline.clamp(0.0, g.height_px)) * scale * 1.5).round() as i32;
    if drop_half_points > 0 {
      run = run.style(&format!("MicaInlineMathDrop{drop_half_points}"));
    }
  }
  Ok(run)
}

/// Customizable Word (`.docx`) typography and palette derived from the active
/// Mica document theme preset (or defaults when none is active).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocxThemeStyle {
  pub body_font_ascii: String,
  pub body_font_east_asia: String,
  pub code_font: String,
  /// 6-digit uppercase hex RGB without leading `#` (e.g. `"1F344A"`).
  pub title_color: String,
  pub heading_color: String,
  pub text_color: String,
  pub quote_color: String,
  pub code_bg: String,
  pub table_header_bg: String,
  pub border_color: String,
}

impl Default for DocxThemeStyle {
  fn default() -> Self {
    Self {
      body_font_ascii: "Calibri".into(),
      body_font_east_asia: "Microsoft YaHei".into(),
      code_font: "Consolas".into(),
      title_color: "1F344A".into(),
      heading_color: "243C54".into(),
      text_color: "37352F".into(),
      quote_color: "425466".into(),
      code_bg: "F7F6F3".into(),
      table_header_bg: "F3F4F6".into(),
      border_color: "D9D9D7".into(),
    }
  }
}

/// Write the ordered body blocks of one page using default Word styling.
pub fn write_docx(
  title: &str,
  blocks: &[Block],
  graphics: &HashMap<GraphicKey, WordGraphic>,
) -> Result<Vec<u8>, ExportError> {
  write_docx_with_style(title, blocks, graphics, &DocxThemeStyle::default())
}

/// Write the ordered body blocks of one page using an explicit [`DocxThemeStyle`].
pub fn write_docx_with_style(
  title: &str,
  blocks: &[Block],
  graphics: &HashMap<GraphicKey, WordGraphic>,
  style: &DocxThemeStyle,
) -> Result<Vec<u8>, ExportError> {
  let mut doc = layout::document_with_style(style);
  if !title.is_empty() {
    doc = doc.add_paragraph(
      Paragraph::new()
        .style("Title")
        .keep_next(true)
        .add_run(Run::new().add_text(title)),
    );
  }
  let mut lists = layout::Lists::default();
  for b in blocks {
    if let Some(kind) = layout::list_kind(b) {
      let (num, level) = lists.item(kind, b);
      let p = Paragraph::new().numbering(NumberingId::new(num), IndentLevel::new(level));
      doc = doc.add_paragraph(inline::paragraph(
        p,
        &inline::block_text(b),
        graphics,
        layout::BODY_WIDTH_PX - 24.0 * (level + 1) as f64,
        false,
      )?);
      continue;
    }
    lists.break_sequence();
    if let Some(key) = block_graphic(b) {
      let width = b
        .data
        .get("width")
        .and_then(Value::as_f64)
        .filter(|w| w.is_finite() && *w > 0.0)
        .unwrap_or(layout::BODY_WIDTH_PX)
        .min(layout::BODY_WIDTH_PX);
      let align = match attr(b, "align") {
        "left" => AlignmentType::Left,
        "right" => AlignmentType::Right,
        _ => AlignmentType::Center,
      };
      doc = doc.add_paragraph(
        Paragraph::new()
          .align(align)
          .add_run(graphic_run(&key, graphics, width)?),
      );
      if key.kind == GraphicKind::Image
        && let Some(caption) = b
          .data
          .get("caption")
          .and_then(Value::as_str)
          .filter(|s| !s.is_empty())
      {
        doc = doc.add_paragraph(
          Paragraph::new()
            .style("Caption")
            .add_run(Run::new().add_text(caption)),
        );
      }
      continue;
    }
    match b.kind.as_str() {
      "table" => {
        if let Some(table) = layout::table_with_style(b, graphics, style)? {
          doc = doc.add_table(table);
        }
      }
      "divider" => {
        doc = doc.add_paragraph(
          Paragraph::new()
            .align(AlignmentType::Center)
            .add_run(Run::new().color("87909B").add_text("────────────")),
        )
      }
      "code_block" | "code" => {
        doc = doc.add_paragraph(
          Paragraph::new()
            .style("MicaCode")
            .add_run(inline::text_run(Run::new(), &b.text)),
        );
      }
      _ => {
        let mut p = Paragraph::new();
        if b.kind == "heading" {
          let level = b
            .data
            .get("level")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .clamp(1, 6);
          p = p.style(&format!("Heading{level}")).keep_next(true);
        } else if b.kind == "quote" || b.data.get("quote").and_then(Value::as_u64).unwrap_or(0) > 0
        {
          p = p.style("Quote").indent(Some(540), None, None, None);
          if !attr(b, "alert").is_empty() {
            p = p.add_run(
              Run::new()
                .bold()
                .add_text(format!("[{}] ", attr(b, "alert"))),
            );
          }
        } else if b.kind == "footnote_def" {
          p = p.add_run(
            Run::new()
              .bold()
              .add_text(format!("[{}] ", attr(b, "label"))),
          );
        }
        doc = doc.add_paragraph(inline::paragraph(
          p,
          &inline::block_text(b),
          graphics,
          layout::BODY_WIDTH_PX,
          false,
        )?);
      }
    }
  }
  for num in lists.instances {
    doc = doc.add_numbering(num);
  }
  let mut package = doc.build();
  // docx-rs exposes the uncompressed OPC parts, but not w:position on a run.
  // Replace only our own emitted style marker with the native baseline shift.
  let xml = String::from_utf8(package.document).map_err(|e| ExportError::Package(e.to_string()))?;
  package.document = inline::formula_positions(xml).into_bytes();
  let mut bytes = Cursor::new(Vec::new());
  package
    .pack(&mut bytes)
    .map_err(|e| ExportError::Package(e.to_string()))?;
  Ok(bytes.into_inner())
}
