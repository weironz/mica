use mica_docx::{ExportError, GraphicKind, WordGraphic, graphic_keys, write_docx};
use mica_interchange::read_zip;
use mica_md::{Block, ParseMode, parse_body};
use serde_json::json;
use std::collections::HashMap;

const PNG: &[u8] = &[
  137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0,
  0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 8, 215, 99, 248, 207, 192, 240, 31, 0, 5, 0, 1,
  255, 114, 156, 82, 103, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];
fn unpack(bytes: &[u8]) -> HashMap<String, Vec<u8>> {
  read_zip(bytes)
    .unwrap()
    .into_iter()
    .map(|e| (e.name, e.bytes))
    .collect()
}
fn xml<'a>(parts: &'a HashMap<String, Vec<u8>>, name: &str) -> &'a str {
  std::str::from_utf8(&parts[name]).unwrap()
}
#[test]
fn word_package_keeps_editable_content_and_embeds_each_graphic_in_document_order() {
  let markdown = "# 标题\n\n😀 **加粗** [站点](https://mica.example) 与 $x^2$。\n\n3. 第一\n4. 第二\n\n| 标题 | 数学 |\n| --- | ---: |\n| 中文 | $x^2$ |\n\n![原图](https://mica.example/p.png)\n\n```mermaid\ngraph LR; A-->B;\n```\n\n$$\na/b\n$$";
  let mut blocks = parse_body(markdown, ParseMode::Document);
  blocks.push(
    Block::new("board", "code_block")
      .with_text("{}")
      .with_data(json!({"language":"mica-board"})),
  );
  let keys = graphic_keys(&blocks);
  assert_eq!(
    keys.iter().map(|k| k.kind).collect::<Vec<_>>(),
    [
      GraphicKind::InlineMath,
      GraphicKind::Image,
      GraphicKind::Mermaid,
      GraphicKind::DisplayMath,
      GraphicKind::Board
    ]
  );
  assert_eq!(keys[0].source, "x^2");
  assert!(matches!(
    write_docx("页面", &blocks, &HashMap::new()),
    Err(ExportError::MissingGraphic(GraphicKind::InlineMath))
  ));
  let graphics = keys
    .into_iter()
    .map(|k| {
      let inline = k.kind == GraphicKind::InlineMath;
      (
        k,
        WordGraphic {
          png: PNG.to_vec(),
          width_px: if inline { 30.0 } else { 4000.0 },
          height_px: if inline { 16.0 } else { 1000.0 },
          baseline_px: inline.then_some(12.0),
        },
      )
    })
    .collect();
  let zip = unpack(&write_docx("页面", &blocks, &graphics).unwrap());
  let body = xml(&zip, "word/document.xml");
  let document = roxmltree::Document::parse(body).unwrap();
  let n = |name| {
    document
      .descendants()
      .filter(move |e| e.tag_name().name() == name)
      .count()
  };
  assert_eq!(n("tbl"), 1);
  assert_eq!(n("tr"), 2);
  assert_eq!(n("tc"), 4);
  assert_eq!(n("numPr"), 2);
  assert_eq!(n("hyperlink"), 1);
  assert_eq!(n("drawing"), 6);
  assert!(body.contains("Heading1") && body.contains("Title") && body.contains("😀 "));
  let bold = document
    .descendants()
    .find(|n| n.tag_name().name() == "t" && n.text() == Some("加粗"))
    .unwrap()
    .parent()
    .unwrap();
  assert!(bold.descendants().any(|n| n.tag_name().name() == "b"));
  assert_eq!(n("position"), 2);
  assert!(body.contains("w:position w:val=\"-6\""));
  let wide = document
    .descendants()
    .filter(|e| e.tag_name().name() == "extent")
    .map(|e| {
      (
        e.attribute("cx").unwrap().parse::<u32>().unwrap(),
        e.attribute("cy").unwrap().parse::<u32>().unwrap(),
      )
    })
    .find(|(cx, _)| *cx > 1000000)
    .unwrap();
  assert!(wide.0 <= 6190000 && wide.0.abs_diff(4 * wide.1) < 4);
  assert!(xml(&zip, "word/_rels/document.xml.rels").contains("https://mica.example"));
  assert!(xml(&zip, "word/numbering.xml").contains("w:startOverride w:val=\"3\""));
  let media = zip
    .iter()
    .filter(|(s, _)| s.starts_with("word/media/") && s.ends_with(".png"))
    .collect::<Vec<_>>();
  assert!(!media.is_empty());
  for (_, data) in media {
    assert_eq!(data, PNG);
  }
}
#[test]
fn zero_width_inline_image_and_marks_after_emoji_use_canonical_utf16_offsets() {
  let b = Block::new("p", "paragraph")
    .with_text("😀xy")
    .with_data(json!({"marks":[
      {"type":"image","start":2,"end":2,"href":"cid:file"},
      {"type":"italic","start":2,"end":4},
      {"type":"math","start":3,"end":4}
    ]}));
  assert_eq!(
    graphic_keys(&[b])
      .into_iter()
      .map(|k| (k.kind, k.source))
      .collect::<Vec<_>>(),
    [
      (GraphicKind::Image, String::from("cid:file")),
      (GraphicKind::InlineMath, String::from("y"))
    ]
  );
}
#[test]
fn prose_and_table_hard_breaks_drop_the_escape_but_code_keeps_the_backslash() {
  let body = Block::new("p", "paragraph")
    .with_text("A\\\nB")
    .with_data(json!({"marks":[{"type":"bold","start":0,"end":2}]}));
  let cell = json!({"text":"C\\\nD","marks":[{"type":"italic","start":0,"end":2}]});
  let table = Block::new("t", "table").with_data(json!({"rows":[[cell]]}));
  let code = Block::new("c", "code_block").with_text("E\\\nF");
  let bytes = write_docx("", &[body, table, code], &HashMap::new()).unwrap();
  let zip = unpack(&bytes);
  let source = xml(&zip, "word/document.xml");
  let xml = roxmltree::Document::parse(source).unwrap();
  let blocks = xml
    .descendants()
    .filter(|n| n.tag_name().name() == "p")
    .map(|p| {
      p.descendants()
        .filter_map(|n| match n.tag_name().name() {
          "t" => n.text(),
          "br" => Some("\n"),
          _ => None,
        })
        .collect::<String>()
    })
    .collect::<Vec<_>>();
  assert_eq!(blocks, ["A\nB", "C\nD", "E\\\nF"]);
}

#[test]
fn stored_attachment_is_preferred_over_its_expired_original_url() {
  let b = Block::new("image", "image")
    .with_data(json!({"file_id":"saved-file","url":"https://example.org/expired.png"}));
  assert_eq!(graphic_keys(&[b])[0].source, "saved-file");
}

#[test]
fn themed_word_export_applies_custom_fonts_colors_code_shading_and_table_header() {
  let theme = mica_docx::DocxThemeStyle {
    body_font_ascii: "Georgia".into(),
    body_font_east_asia: "SimSun".into(),
    code_font: "JetBrains Mono".into(),
    title_color: "8C4F16".into(),
    heading_color: "8C4F16".into(),
    text_color: "2B241D".into(),
    quote_color: "665B4F".into(),
    code_bg: "F2EAD9".into(),
    table_header_bg: "F1E9D8".into(),
    border_color: "D7CBB6".into(),
  };
  let blocks = vec![
    Block::new("h1", "heading")
      .with_text("纸质衬线标题")
      .with_data(json!({"level": 1})),
    Block::new("c1", "code_block").with_text("let x = 42;"),
    Block::new("t1", "table").with_data(json!({
      "rows": [[{"text": "列A"}, {"text": "列B"}], [{"text": "值1"}, {"text": "值2"}]]
    })),
  ];
  let bytes =
    mica_docx::write_docx_with_style("纸质主题文档", &blocks, &HashMap::new(), &theme).unwrap();
  let zip = unpack(&bytes);
  let styles_xml = xml(&zip, "word/styles.xml");
  let doc_xml = xml(&zip, "word/document.xml");
  assert!(styles_xml.contains("Georgia"));
  assert!(styles_xml.contains("SimSun"));
  assert!(styles_xml.contains("8C4F16"));
  assert!(styles_xml.contains("F2EAD9"));
  assert!(doc_xml.contains("F1E9D8"));
}
