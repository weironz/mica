use super::*;

const WIDTH_TWIPS: usize = 11906;
const HEIGHT_TWIPS: usize = 16838;
const MARGIN: usize = 1080;
const BODY_TWIPS: usize = WIDTH_TWIPS - MARGIN * 2;
pub(super) const BODY_WIDTH_PX: f64 = BODY_TWIPS as f64 / 15.0;
// Reserve a paragraph line for the inline picture's line box.
pub(super) const BODY_HEIGHT_PX: f64 = (HEIGHT_TWIPS - MARGIN * 2 - 360) as f64 / 15.0;

fn sanitize_hex(raw: &str, fallback: &str) -> String {
  let trimmed = raw.trim().trim_start_matches('#');
  if trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
    trimmed.to_ascii_uppercase()
  } else {
    fallback.to_string()
  }
}

pub(super) fn document_with_style(theme: &DocxThemeStyle) -> Docx {
  let font = RunFonts::new()
    .ascii(&theme.body_font_ascii)
    .hi_ansi(&theme.body_font_ascii)
    .east_asia(&theme.body_font_east_asia);
  let title_hex = sanitize_hex(&theme.title_color, "1F344A");
  let heading_hex = sanitize_hex(&theme.heading_color, "243C54");
  let text_hex = sanitize_hex(&theme.text_color, "37352F");
  let quote_hex = sanitize_hex(&theme.quote_color, "425466");
  let code_bg_hex = sanitize_hex(&theme.code_bg, "F7F6F3");
  let style = |id: &str, name: &str| Style::new(id, StyleType::Paragraph).name(name);
  let mut doc = Docx::new()
    .page_size(WIDTH_TWIPS as u32, HEIGHT_TWIPS as u32)
    .page_margin(PageMargin {
      top: MARGIN as i32,
      bottom: MARGIN as i32,
      left: MARGIN as i32,
      right: MARGIN as i32,
      header: 540,
      footer: 540,
      gutter: 0,
    })
    .default_size(BODY_FONT_HALF_POINTS)
    .default_fonts(font)
    .default_line_spacing(
      LineSpacing::new()
        .line(312)
        .line_rule(LineSpacingType::Auto)
        .after(120),
    )
    .add_style(
      style("Normal", "Normal")
        .color(&text_hex)
        .size(BODY_FONT_HALF_POINTS),
    )
    .add_style(
      style("Title", "Title")
        .size(44)
        .bold()
        .color(&title_hex)
        .line_spacing(LineSpacing::new().before(0).after(220)),
    )
    .add_style(style("Quote", "Quote").italic().color(&quote_hex).indent(
      Some(420),
      None,
      None,
      None,
    ))
    .add_style(style("Caption", "Caption").size(19).color("51606E"))
    .add_style(
      style("MicaCode", "Code")
        .fonts(
          RunFonts::new()
            .ascii(&theme.code_font)
            .hi_ansi(&theme.code_font)
            .east_asia(&theme.body_font_east_asia),
        )
        .size(20)
        .shading(Shading::new().shd_type(ShdType::Clear).fill(&code_bg_hex)),
    );
  for (i, size) in [36, 32, 28, 26, 24, 22].into_iter().enumerate() {
    doc = doc.add_style(
      style(&format!("Heading{}", i + 1), &format!("heading {}", i + 1))
        .size(size)
        .bold()
        .outline_lvl(i)
        .color(&heading_hex)
        .line_spacing(LineSpacing::new().before(240).after(100)),
    );
  }
  for (id, format, marker) in [
    (1, "decimal", ""),
    (2, "bullet", "•"),
    (3, "bullet", "☐"),
    (4, "bullet", "☑"),
  ] {
    let mut definition = AbstractNumbering::new(id);
    for level in 0..9 {
      let text = if id == 1 {
        format!("%{}.", level + 1)
      } else {
        marker.into()
      };
      definition = definition.add_level(
        Level::new(
          level,
          Start::new(1),
          NumberFormat::new(format),
          LevelText::new(text),
          LevelJc::new("left"),
        )
        .indent(
          Some(360 * (level as i32 + 1)),
          Some(SpecialIndentType::Hanging(240)),
          None,
          None,
        ),
      );
    }
    doc = doc.add_abstract_numbering(definition);
  }
  doc
}

pub(super) fn list_kind(b: &Block) -> Option<usize> {
  match b.kind.as_str() {
    "numbered_list" | "number_list" => Some(1),
    "bulleted_list" | "bullet_list" => Some(2),
    "todo" => Some(
      if b.data.get("checked").and_then(Value::as_bool) == Some(true) {
        4
      } else {
        3
      },
    ),
    _ => None,
  }
}

#[derive(Default)]
pub(super) struct Lists {
  at_level: Vec<Option<(usize, usize)>>,
  pub(super) instances: Vec<Numbering>,
}
impl Lists {
  pub(super) fn break_sequence(&mut self) {
    self.at_level.clear();
  }
  pub(super) fn item(&mut self, kind: usize, b: &Block) -> (usize, usize) {
    let level = b
      .data
      .get("indent")
      .and_then(Value::as_u64)
      .unwrap_or(0)
      .min(8) as usize;
    self.at_level.resize(level + 1, None);
    if let Some((prev, num)) = self.at_level[level]
      && prev == kind
    {
      return (num, level);
    }
    let id = self.instances.len() + 1;
    let start = b.data.get("start").and_then(Value::as_u64).unwrap_or(1) as usize;
    let instance = Numbering::new(id, kind).add_override(LevelOverride::new(level).start(start));
    self.instances.push(instance);
    self.at_level[level] = Some((kind, id));
    (id, level)
  }
}

pub(super) fn table_with_style(
  b: &Block,
  graphics: &Graphics,
  theme: &DocxThemeStyle,
) -> Result<Option<Table>, ExportError> {
  let header_bg = sanitize_hex(&theme.table_header_bg, "F3F4F6");
  let border_hex = sanitize_hex(&theme.border_color, "D9D9D7");
  let cols = table_rows(b).map(<[Value]>::len).max().unwrap_or(0);
  if cols == 0 {
    return Ok(None);
  }
  let raw = b.data.get("widths").and_then(Value::as_array);
  let widths: Vec<_> = (0..cols)
    .map(|i| {
      raw
        .and_then(|v| v.get(i))
        .and_then(Value::as_f64)
        .filter(|w| w.is_finite() && *w > 0.0)
        .unwrap_or(120.0)
    })
    .collect();
  let total: f64 = widths.iter().sum();
  let grid: Vec<_> = widths
    .into_iter()
    .map(|w| (w / total * BODY_TWIPS as f64).round().max(1.0) as usize)
    .collect();
  let aligns = b
    .data
    .get("aligns")
    .or_else(|| b.data.get("align"))
    .and_then(Value::as_array);
  let mut rows = Vec::new();
  for (r, row) in table_rows(b).enumerate() {
    let mut cells = Vec::new();
    for (c, &width) in grid.iter().enumerate() {
      let alignment = match aligns.and_then(|a| a.get(c)).and_then(Value::as_str) {
        Some("right") => AlignmentType::Right,
        Some("center") => AlignmentType::Center,
        _ => AlignmentType::Left,
      };
      let v = row.get(c).map(mica_md::decode_cell).unwrap_or_default();
      let p = inline::paragraph(
        Paragraph::new().align(alignment),
        &v,
        graphics,
        (width as f64 / 15.0 - 12.0).max(1.0),
        r == 0,
      )?;
      let mut cell = TableCell::new()
        .width(width, WidthType::Dxa)
        .add_paragraph(p);
      if r == 0 {
        cell = cell.shading(Shading::new().shd_type(ShdType::Clear).fill(&header_bg));
      }
      cells.push(cell);
    }
    let row = TableRow::new(cells);
    rows.push(row);
  }
  let border = |pos| TableBorder::new(pos).size(4).color(&border_hex);
  Ok(Some(
    Table::new(rows)
      .set_grid(grid)
      .width(BODY_TWIPS, WidthType::Dxa)
      .layout(TableLayoutType::Fixed)
      .set_borders(
        TableBorders::new()
          .set(border(TableBorderPosition::Top))
          .set(border(TableBorderPosition::Bottom))
          .set(border(TableBorderPosition::Left))
          .set(border(TableBorderPosition::Right))
          .set(border(TableBorderPosition::InsideH))
          .set(border(TableBorderPosition::InsideV)),
      ),
  ))
}
