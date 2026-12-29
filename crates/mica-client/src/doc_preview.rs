//! Bounded document thumbnail preview extraction and cache (L2 pure Rust, zero UI deps).
//!
//! Used by the workspace/folder overview card grid (Phase 3) to render crisp,
//! legible miniature previews of real document content inside both document cards
//! and the upright front paper peeking out of skeuomorphic folder cards—without
//! loading or laying out entire multi-thousand-block documents.

use crate::t;
use std::collections::HashMap;

use mica_md::{Block, decode_cell, schema};
use uuid::Uuid;

/// Hard upper bound on visual blocks kept per document thumbnail.
pub const MAX_THUMB_BLOCKS: usize = 12;

/// Hard upper bound on total extracted characters per document thumbnail.
pub const MAX_THUMB_CHARS: usize = 600;

/// Maximum lines retained from a code block in a thumbnail.
const MAX_CODE_LINES: usize = 4;

/// Maximum columns / body rows retained from a GFM table in a thumbnail.
const MAX_TABLE_COLS: usize = 3;
const MAX_TABLE_BODY_ROWS: usize = 3;

/// Maximum cached document thumbnails kept in memory.
const MAX_CACHE_ENTRIES: usize = 256;

/// Bounded, read-only visual summary of a document's opening content.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct DocThumbPreview {
  pub blocks: Vec<ThumbBlock>,
}

impl DocThumbPreview {
  pub fn is_empty(&self) -> bool {
    self.blocks.is_empty()
  }
}

/// One lightweight visual block inside a [`DocThumbPreview`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThumbBlock {
  Heading {
    level: u8,
    text: String,
  },
  Paragraph {
    text: String,
  },
  Bullet {
    text: String,
    indent: u8,
  },
  Ordered {
    index: u32,
    text: String,
    indent: u8,
  },
  Todo {
    checked: bool,
    text: String,
    indent: u8,
  },
  Quote {
    text: String,
    alert: Option<String>,
  },
  Code {
    lang: String,
    lines: Vec<String>,
  },
  Table {
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
  },
  Image {
    url: String,
    caption: String,
  },
  Math {
    expr: String,
  },
  Mermaid {
    label: String,
  },
  Board {
    title: String,
  },
  Divider,
}

/// Truncate `s` cleanly at a UTF-8 character boundary to at most `max_chars` chars.
fn truncate_chars(s: &str, max_chars: usize) -> String {
  let trimmed = s.trim();
  let mut chars = trimmed.chars();
  let taken: String = chars.by_ref().take(max_chars).collect();
  if chars.next().is_some() {
    format!("{taken}…")
  } else {
    taken
  }
}

/// Normalize inline whitespace for compact miniature preview paragraphs.
fn compact_line(s: &str, max_chars: usize) -> String {
  let mut out = String::new();
  let mut prev_ws = false;
  let mut count = 0usize;
  for ch in s.trim().chars() {
    let is_ws = ch.is_whitespace();
    if is_ws {
      if !prev_ws && !out.is_empty() {
        if count >= max_chars {
          out.push('…');
          return out;
        }
        out.push(' ');
        count += 1;
      }
      prev_ws = true;
    } else {
      if count >= max_chars {
        out.push('…');
        return out;
      }
      out.push(ch);
      count += 1;
      prev_ws = false;
    }
  }
  out
}

/// Extracts a bounded [`DocThumbPreview`] directly from `MicaDoc::to_blocks()`.
///
/// Stops as soon as [`MAX_THUMB_BLOCKS`] or [`MAX_THUMB_CHARS`] is reached so
/// even huge documents cost microseconds.
pub fn extract_doc_thumb_preview(blocks: &[Block]) -> DocThumbPreview {
  let mut out = Vec::new();
  let mut char_budget = MAX_THUMB_CHARS;
  let mut ordered_counter: u32 = 0;

  for block in blocks {
    if out.len() >= MAX_THUMB_BLOCKS || char_budget == 0 {
      break;
    }
    let kind = block.kind.as_str();
    if kind == schema::kinds::PAGE || block.id == "root" {
      continue;
    }

    if kind != schema::kinds::NUMBERED_LIST && kind != "number_list" {
      ordered_counter = 0;
    }

    let indent = block
      .data
      .get(schema::data_keys::INDENT)
      .and_then(|v| v.as_u64())
      .unwrap_or(0)
      .min(3) as u8;

    let produced = match kind {
      schema::kinds::HEADING => {
        let text = compact_line(&block.text, 72);
        if text.is_empty() {
          None
        } else {
          let level = block
            .data
            .get(schema::data_keys::LEVEL)
            .and_then(|v| v.as_u64())
            .unwrap_or(2)
            .clamp(1, 6) as u8;
          let cost = text.chars().count().min(char_budget);
          char_budget = char_budget.saturating_sub(cost);
          Some(ThumbBlock::Heading { level, text })
        }
      }
      schema::kinds::PARAGRAPH => {
        let text = compact_line(&block.text, 160);
        if text.is_empty() {
          None
        } else {
          let cost = text.chars().count().min(char_budget);
          char_budget = char_budget.saturating_sub(cost);
          Some(ThumbBlock::Paragraph { text })
        }
      }
      schema::kinds::BULLETED_LIST | "bullet_list" => {
        let text = compact_line(&block.text, 96);
        if text.is_empty() {
          None
        } else {
          let cost = text.chars().count().min(char_budget);
          char_budget = char_budget.saturating_sub(cost);
          Some(ThumbBlock::Bullet { text, indent })
        }
      }
      schema::kinds::NUMBERED_LIST | "number_list" => {
        let text = compact_line(&block.text, 96);
        if text.is_empty() {
          None
        } else {
          let start = block
            .data
            .get(schema::data_keys::START)
            .and_then(|v| v.as_u64())
            .map(|n| n as u32);
          ordered_counter = if ordered_counter == 0 {
            start.unwrap_or(1)
          } else {
            ordered_counter.saturating_add(1)
          };
          let cost = text.chars().count().min(char_budget);
          char_budget = char_budget.saturating_sub(cost);
          Some(ThumbBlock::Ordered {
            index: ordered_counter,
            text,
            indent,
          })
        }
      }
      schema::kinds::TODO => {
        let text = compact_line(&block.text, 96);
        if text.is_empty() {
          None
        } else {
          let checked = block
            .data
            .get(schema::data_keys::CHECKED)
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
          let cost = text.chars().count().min(char_budget);
          char_budget = char_budget.saturating_sub(cost);
          Some(ThumbBlock::Todo {
            checked,
            text,
            indent,
          })
        }
      }
      schema::kinds::QUOTE => {
        let text = compact_line(&block.text, 120);
        let alert = block
          .data
          .get(schema::data_keys::ALERT)
          .and_then(|v| v.as_str())
          .map(|s| s.trim().to_uppercase())
          .filter(|s| !s.is_empty());
        if text.is_empty() && alert.is_none() {
          None
        } else {
          let cost = text.chars().count().min(char_budget);
          char_budget = char_budget.saturating_sub(cost);
          Some(ThumbBlock::Quote { text, alert })
        }
      }
      schema::kinds::CODE_BLOCK | "code" => {
        let lang = block
          .data
          .get(schema::data_keys::LANGUAGE)
          .or_else(|| block.data.get("lang"))
          .and_then(|v| v.as_str())
          .map(|s| s.trim().to_string())
          .unwrap_or_default();
        let lines: Vec<String> = block
          .text
          .lines()
          .take(MAX_CODE_LINES)
          .map(|l| truncate_chars(l, 48))
          .collect();
        if lines.is_empty() && lang.is_empty() {
          None
        } else {
          let line_chars: usize = lines.iter().map(|l| l.chars().count()).sum();
          char_budget = char_budget.saturating_sub(line_chars.max(24));
          Some(ThumbBlock::Code { lang, lines })
        }
      }
      schema::kinds::TABLE => extract_thumb_table(block, &mut char_budget),
      schema::kinds::IMAGE => {
        let url = block
          .data
          .get(schema::data_keys::URL)
          .and_then(|v| v.as_str())
          .unwrap_or_default()
          .trim()
          .to_string();
        let caption = block
          .data
          .get(schema::data_keys::NAME)
          .or_else(|| block.data.get(schema::data_keys::IMAGE_TITLE))
          .or_else(|| block.data.get("alt"))
          .and_then(|v| v.as_str())
          .map(|s| compact_line(s, 40))
          .filter(|s| !s.is_empty())
          .unwrap_or_else(|| compact_line(&block.text, 40));
        char_budget = char_budget.saturating_sub(48);
        Some(ThumbBlock::Image { url, caption })
      }
      schema::kinds::MATH_BLOCK | "math" => {
        let expr = compact_line(&block.text, 64);
        if expr.is_empty() {
          None
        } else {
          char_budget = char_budget.saturating_sub(expr.chars().count().max(24));
          Some(ThumbBlock::Math { expr })
        }
      }
      "mermaid" => {
        let first_word = block
          .text
          .lines()
          .find(|l| !l.trim().is_empty())
          .map(|l| compact_line(l, 28))
          .unwrap_or_else(|| "Mermaid".to_string());
        char_budget = char_budget.saturating_sub(36);
        Some(ThumbBlock::Mermaid { label: first_word })
      }
      "board" => {
        let title = block
          .data
          .get(schema::data_keys::TITLE)
          .or_else(|| block.data.get(schema::data_keys::NAME))
          .and_then(|v| v.as_str())
          .map(|s| compact_line(s, 32))
          .filter(|s| !s.is_empty())
          .unwrap_or_else(|| t!("内嵌白板").to_string());
        char_budget = char_budget.saturating_sub(36);
        Some(ThumbBlock::Board { title })
      }
      schema::kinds::DIVIDER => {
        char_budget = char_budget.saturating_sub(12);
        Some(ThumbBlock::Divider)
      }
      _ => {
        let text = compact_line(&block.text, 120);
        if text.is_empty() {
          None
        } else {
          let cost = text.chars().count().min(char_budget);
          char_budget = char_budget.saturating_sub(cost);
          Some(ThumbBlock::Paragraph { text })
        }
      }
    };

    if let Some(tb) = produced {
      out.push(tb);
    }
  }

  DocThumbPreview { blocks: out }
}

fn extract_thumb_table(block: &Block, char_budget: &mut usize) -> Option<ThumbBlock> {
  let raw_rows = block.data.get(schema::data_keys::ROWS)?.as_array()?;
  if raw_rows.is_empty() {
    return None;
  }
  let has_header = block
    .data
    .get(schema::data_keys::HEADER)
    .and_then(|v| v.as_bool())
    .unwrap_or(true);

  let decode_row = |row_val: &serde_json::Value| -> Vec<String> {
    row_val
      .as_array()
      .map(|cells| {
        cells
          .iter()
          .take(MAX_TABLE_COLS)
          .map(|c| compact_line(&decode_cell(c).text, 22))
          .collect()
      })
      .unwrap_or_default()
  };

  let (headers, body_slice) = if has_header {
    (decode_row(&raw_rows[0]), &raw_rows[1..])
  } else {
    (Vec::new(), raw_rows.as_slice())
  };
  let rows: Vec<Vec<String>> = body_slice
    .iter()
    .take(MAX_TABLE_BODY_ROWS)
    .map(decode_row)
    .collect();

  if headers.is_empty() && rows.is_empty() {
    return None;
  }
  *char_budget = char_budget.saturating_sub(96);
  Some(ThumbBlock::Table { headers, rows })
}

/// In-memory bounded cache of [`DocThumbPreview`] entries keyed by
/// `(origin, doc_id)` and validated against `updated_at_ms`.
#[derive(Default)]
pub struct DocPreviewCache {
  entries: HashMap<(String, Uuid), (i64, Option<DocThumbPreview>)>,
}

impl DocPreviewCache {
  pub fn new() -> Self {
    Self::default()
  }

  /// Return the cached preview if `(origin, doc_id)` matches `updated_at_ms`,
  /// otherwise invoke `load` once, store the result, and return it.
  pub fn get_or_load<F>(
    &mut self,
    origin: &str,
    doc_id: Uuid,
    updated_at_ms: i64,
    load: F,
  ) -> Option<DocThumbPreview>
  where
    F: FnOnce() -> Option<DocThumbPreview>,
  {
    let key = (origin.to_string(), doc_id);
    if let Some((stamp, cached)) = self.entries.get(&key)
      && *stamp == updated_at_ms
    {
      return cached.clone();
    }
    if self.entries.len() >= MAX_CACHE_ENTRIES {
      self.entries.clear();
    }
    let loaded = load().filter(|p| !p.is_empty());
    self.entries.insert(key, (updated_at_ms, loaded.clone()));
    loaded
  }

  /// Invalidate a single document entry (e.g. right after saving edits).
  pub fn invalidate(&mut self, origin: &str, doc_id: Uuid) {
    self.entries.remove(&(origin.to_string(), doc_id));
  }

  pub fn len(&self) -> usize {
    self.entries.len()
  }

  pub fn is_empty(&self) -> bool {
    self.entries.is_empty()
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  #[test]
  fn extracts_headings_paragraphs_lists_todos_quotes_code_and_tables() {
    let md = concat!(
      "# Project Roadmap\n\n",
      "A concise overview of upcoming milestones.\n\n",
      "- [x] Ship phase 1 sidebar springs\n",
      "- [ ] Ship phase 3 live thumbnails\n\n",
      "1. First ordered item\n",
      "2. Second ordered item\n\n",
      "> [!TIP]\n> Press Ctrl+K for quick search.\n\n",
      "```rust\nfn main() {\n    println!(\"hi\");\n}\n```\n\n",
      "| Book | Author | Status | Extra |\n",
      "| --- | --- | --- | --- |\n",
      "| Designing Data | Martin | Reading | Ignored |\n",
      "| Rust Atomics | Mara | Done | Ignored |\n",
    );
    let blocks = mica_md::parse_body(md, mica_md::ParseMode::Fragment);
    let preview = extract_doc_thumb_preview(&blocks);

    assert!(matches!(
      &preview.blocks[0],
      ThumbBlock::Heading { level: 1, text } if text == "Project Roadmap"
    ));
    assert!(matches!(
      &preview.blocks[1],
      ThumbBlock::Paragraph { text } if text.contains("upcoming milestones")
    ));
    assert!(matches!(
      &preview.blocks[2],
      ThumbBlock::Todo { checked: true, .. }
    ));
    assert!(matches!(
      &preview.blocks[3],
      ThumbBlock::Todo { checked: false, .. }
    ));
    assert!(matches!(
      &preview.blocks[4],
      ThumbBlock::Ordered { index: 1, .. }
    ));
    assert!(matches!(
      &preview.blocks[5],
      ThumbBlock::Ordered { index: 2, .. }
    ));
    assert!(preview.blocks.iter().any(|b| matches!(
      b,
      ThumbBlock::Quote { alert: Some(a), .. } if a == "TIP"
    )));
    assert!(preview.blocks.iter().any(|b| matches!(
      b,
      ThumbBlock::Code { lang, lines } if lang == "rust" && !lines.is_empty()
    )));
    let table = preview
      .blocks
      .iter()
      .find_map(|b| match b {
        ThumbBlock::Table { headers, rows } => Some((headers, rows)),
        _ => None,
      })
      .expect("table block extracted");
    assert_eq!(table.0.len(), MAX_TABLE_COLS);
    assert_eq!(table.0[0], "Book");
    assert_eq!(table.1.len(), 2);
    assert_eq!(table.1[0][1], "Martin");
  }

  #[test]
  fn enforces_hard_block_and_char_budgets_on_huge_docs_and_multibyte_utf8() {
    let mut blocks = Vec::new();
    for i in 0..500 {
      blocks.push(
        Block::new(format!("b{i}"), schema::kinds::PARAGRAPH)
          .with_text("中文内容测试段落包含多字节字符与🚀表情符号用来验证安全截断不会产生越界"),
      );
    }
    let preview = extract_doc_thumb_preview(&blocks);
    assert!(preview.blocks.len() <= MAX_THUMB_BLOCKS);
    assert!(!preview.blocks.is_empty());
  }

  #[test]
  fn handles_atomic_blocks_image_math_mermaid_board_divider() {
    let blocks = vec![
      Block::new("1", schema::kinds::IMAGE).with_data(json!({
        "url": "https://example.com/a.png",
        "name": "Architecture"
      })),
      Block::new("2", schema::kinds::MATH_BLOCK).with_text("E = mc^2"),
      Block::new("3", "mermaid").with_text("flowchart TD\nA --> B"),
      Block::new("4", "board").with_data(json!({ "title": "系统草图" })),
      Block::new("5", schema::kinds::DIVIDER),
    ];
    let preview = extract_doc_thumb_preview(&blocks);
    assert_eq!(preview.blocks.len(), 5);
    assert!(matches!(
      &preview.blocks[0],
      ThumbBlock::Image { caption, .. } if caption == "Architecture"
    ));
    assert!(matches!(
      &preview.blocks[1],
      ThumbBlock::Math { expr } if expr == "E = mc^2"
    ));
    assert!(matches!(
      &preview.blocks[2],
      ThumbBlock::Mermaid { label } if label.contains("flowchart")
    ));
    assert!(matches!(
      &preview.blocks[3],
      ThumbBlock::Board { title } if title == "系统草图"
    ));
    assert!(matches!(&preview.blocks[4], ThumbBlock::Divider));
  }

  #[test]
  fn preview_cache_reuses_same_timestamp_and_refreshes_on_update() {
    let mut cache = DocPreviewCache::new();
    let doc = Uuid::from_u128(42);
    let mut loads = 0usize;

    let p1 = cache.get_or_load("local", doc, 1000, || {
      loads += 1;
      Some(DocThumbPreview {
        blocks: vec![ThumbBlock::Paragraph { text: "v1".into() }],
      })
    });
    assert_eq!(loads, 1);
    assert!(p1.is_some());

    // Same timestamp -> cache hit, loader not invoked.
    let p2 = cache.get_or_load("local", doc, 1000, || {
      loads += 1;
      None
    });
    assert_eq!(loads, 1);
    assert_eq!(p1, p2);

    // Newer timestamp -> reloads cleanly.
    let p3 = cache.get_or_load("local", doc, 2000, || {
      loads += 1;
      Some(DocThumbPreview {
        blocks: vec![ThumbBlock::Paragraph { text: "v2".into() }],
      })
    });
    assert_eq!(loads, 2);
    assert_eq!(
      p3.unwrap().blocks[0],
      ThumbBlock::Paragraph { text: "v2".into() }
    );
  }
}
