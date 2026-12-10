//! Unified client-side search & backlink graph helpers built over `mica-core`
//! and `mica-board` (zero duplication of snippet folding or board text extraction).

use std::collections::{HashMap, HashSet};

use mica_board::extract_board_text_json;
use mica_core::{
  Block, page_link_targets,
  search_text::{searchable_metadata, snippet, table_block_text},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHit {
  pub document_id: Uuid,
  pub title: String,
  pub snippet: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BacklinkEdge {
  pub from_document_id: Uuid,
  pub to_document_id: Uuid,
}

/// Extract full searchable plain text from a block list, including `mica-board`
/// JSON code blocks via `mica_board::extract_board_text_json`.
pub fn extract_document_search_text(blocks: &[Block]) -> String {
  let mut parts = Vec::with_capacity(blocks.len());
  for b in blocks {
    let is_board_code = matches!(b.kind.as_str(), "code" | "code_block")
      && b
        .data
        .get("language")
        .and_then(|v| v.as_str())
        .is_some_and(|l| l.eq_ignore_ascii_case("mica-board"));
    if b.kind == "board" || is_board_code {
      let board_text = extract_board_text_json(&b.text);
      if !board_text.is_empty() {
        parts.push(board_text);
      }
      continue;
    }
    if b.kind == "table" {
      let table_text = table_block_text(&b.data);
      if !table_text.is_empty() {
        parts.push(table_text);
      }
      continue;
    }
    let trimmed = b.text.trim_end_matches('\n');
    if !trimmed.is_empty() {
      parts.push(trimmed.to_string());
    }
  }
  if let Some(fm) = blocks
    .iter()
    .find_map(|b| b.data.get("front_matter").and_then(|v| v.as_str()))
  {
    let meta = searchable_metadata(fm);
    if !meta.is_empty() {
      parts.push(meta);
    }
  }
  parts.join("\n")
}

/// Search an in-memory map of `(document_id, title, blocks)` using the exact
/// same `mica_core::search_text::snippet` algorithm as the server and local SQLite store.
pub fn search_cached_documents(
  docs: &[(Uuid, String, Vec<Block>)],
  query: &str,
  limit: usize,
) -> Vec<SearchHit> {
  let needle = query.trim();
  if needle.is_empty() || limit == 0 {
    return Vec::new();
  }
  let mut hits = Vec::new();
  for (doc_id, title, blocks) in docs {
    let body = extract_document_search_text(blocks);
    let matched = snippet(&body, needle).or_else(|| snippet(title, needle));
    if let Some(snip) = matched {
      hits.push(SearchHit {
        document_id: *doc_id,
        title: title.clone(),
        snippet: snip,
      });
      if hits.len() >= limit {
        break;
      }
    }
  }
  hits
}

/// Compute deduplicated page-link graph edges from cached documents.
pub fn build_backlink_graph(docs: &[(Uuid, Vec<Block>)]) -> Vec<BacklinkEdge> {
  let mut seen: HashMap<Uuid, HashSet<Uuid>> = HashMap::new();
  let mut edges = Vec::new();
  for (from_id, blocks) in docs {
    for block in blocks {
      for target in page_link_targets(&block.data) {
        if let Ok(to_id) = Uuid::parse_str(&target)
          && to_id != *from_id
          && seen.entry(*from_id).or_default().insert(to_id)
        {
          edges.push(BacklinkEdge {
            from_document_id: *from_id,
            to_document_id: to_id,
          });
        }
      }
    }
  }
  edges
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  #[test]
  fn searches_plain_text_and_embedded_mica_board() {
    let board_json = mica_board::starter_board_json("mindmap");
    let doc_id = Uuid::new_v4();
    let blocks = vec![
      Block {
        id: "b1".into(),
        kind: "paragraph".into(),
        text: "Hello Rust architecture".into(),
        data: json!({}),
        children: vec![],
      },
      Block {
        id: "b2".into(),
        kind: "code".into(),
        text: board_json,
        data: json!({ "language": "mica-board" }),
        children: vec![],
      },
    ];
    let text = extract_document_search_text(&blocks);
    assert!(text.contains("Hello Rust architecture"));
    let hits = search_cached_documents(&[(doc_id, "Doc".into(), blocks)], "rust", 10);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].document_id, doc_id);
  }

  #[test]
  fn searches_table_cells_code_block_boards_and_front_matter() {
    let board_json = mica_board::starter_board_json("mindmap");
    let doc_id = Uuid::new_v4();
    let blocks = vec![
      Block {
        id: "root".into(),
        kind: "page".into(),
        text: String::new(),
        data: json!({ "front_matter": "tags:\n  - kea" }),
        children: vec![],
      },
      Block {
        id: "t1".into(),
        kind: "table".into(),
        text: String::new(),
        data: json!({
          "rows": [
            ["组件", "说明"],
            [{"text": "Kea-DHCP", "marks": []}, "高可用租约"]
          ]
        }),
        children: vec![],
      },
      Block {
        id: "b2".into(),
        kind: "code_block".into(),
        text: board_json,
        data: json!({ "language": "mica-board" }),
        children: vec![],
      },
    ];
    let hits_table = search_cached_documents(
      &[(doc_id, "网络配置".into(), blocks.clone())],
      "kea-dhcp",
      10,
    );
    assert_eq!(hits_table.len(), 1);
    assert!(hits_table[0].snippet.contains("Kea-DHCP"));
    let hits_tag = search_cached_documents(&[(doc_id, "网络配置".into(), blocks)], "#kea", 10);
    assert_eq!(hits_tag.len(), 1);
    assert!(hits_tag[0].snippet.contains("#kea"));
  }
}
