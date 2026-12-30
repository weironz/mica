//! Whole-page Markdown ⇄ `MicaDoc` for the local caches (plaintext and
//! `e2ee_v1`), plus the property edit a page accepts while it is not open.
//! Edited Markdown goes back into an existing page through [`crate::page_edit`].
//!
//! Page properties live on the root block (`data.front_matter`), beside the body
//! rather than in it, so body-only `parse_body` / `serialize_body` drop them.

use mica_core::{Block, MicaDoc, page_link_targets};
use mica_md::properties::{PropertyValue, upsert_property};
use mica_md::{BlockIds, ParseMode, ParseOptions, SerializeOptions, serialize_body};
use serde_json::Value;

const ROOT_BLOCK_ID: &str = "root";

/// Parse a page, properties included, into a fresh document.
///
/// Its block ids are new. Merging it into a document that already exists
/// duplicates every block, so it may only seed a page, never update one.
pub fn doc_from_markdown(markdown: &str, client_id: Option<u64>) -> MicaDoc {
  let parsed = mica_md::parse(
    markdown,
    &ParseOptions {
      mode: ParseMode::Document,
      root_id: ROOT_BLOCK_ID.to_string(),
      ids: BlockIds::Sequential {
        prefix: "b".to_string(),
      },
    },
  );
  let mut blocks = parsed.blocks;
  for block in &mut blocks {
    if block.id == ROOT_BLOCK_ID {
      block.kind = "page".to_string();
    } else {
      // Bodies are flat: nesting is `data.indent` / `data.quote`.
      block.children.clear();
    }
  }
  MicaDoc::from_blocks_with_client_id(ROOT_BLOCK_ID, &blocks, client_id)
}

/// Serialize a page, properties included.
pub fn markdown_from_doc(doc: &MicaDoc) -> String {
  markdown_from_blocks(&doc.root_block_id(), doc.to_blocks())
}

/// [`markdown_from_doc`] for a page the server already decoded to blocks.
pub fn markdown_from_blocks(root_id: &str, blocks: Vec<Block>) -> String {
  let mut front_matter = String::new();
  let mut body: Vec<Block> = Vec::new();
  for block in blocks {
    if block.id == root_id {
      front_matter = front_matter_of(&block).to_string();
      if block.kind == "page" || block.text.is_empty() {
        continue;
      }
    }
    body.push(block);
  }
  let body = if body.is_empty() {
    String::new()
  } else {
    serialize_body(&body, &SerializeOptions::default())
  };
  mica_editor::join_front_matter(&front_matter, body)
}

/// The ids of the pages that `markdown` links to, each once.
pub fn linked_pages(markdown: &str) -> Vec<String> {
  if !markdown.contains("/page/") {
    return Vec::new();
  }
  let blocks = doc_from_markdown(markdown, None).to_blocks();
  let mut ids: Vec<String> = Vec::new();
  for id in blocks.iter().flat_map(|b| page_link_targets(&b.data)) {
    if !ids.contains(&id) {
      ids.push(id);
    }
  }
  ids
}

/// `markdown` with the links replaced for which `f` returns another one.
pub fn rewrite_links(markdown: &str, f: impl Fn(&str) -> Option<String>) -> String {
  let mut doc = doc_from_markdown(markdown, None);
  if doc.rewrite_links(f) {
    markdown_from_doc(&doc)
  } else {
    markdown.to_string()
  }
}

fn front_matter_of(root: &Block) -> &str {
  root
    .data
    .get("front_matter")
    .and_then(Value::as_str)
    .unwrap_or_default()
}

/// Set one page property. Returns the CRDT update to send, or `None` when `doc`
/// has no root block to carry it.
pub fn set_doc_property(doc: &mut MicaDoc, key: &str, value: &PropertyValue) -> Option<Vec<u8>> {
  let root = doc.get_block(&doc.root_block_id())?;
  let next = upsert_property(front_matter_of(&root), key, value);
  let before = doc.state_vector();
  doc.set_block_prop(&root.id, "front_matter", &Value::String(next));
  doc.encode_diff(&before).ok()
}

#[cfg(test)]
mod tests {
  use super::*;

  const PAGE: &str = "---\nstatus: todo\ntags:\n  - a\n---\n# T\n\nbody\n\n- [ ] one\n- [ ] two";

  #[test]
  fn a_page_keeps_its_properties_through_the_cache() {
    let doc = doc_from_markdown(PAGE, Some(7));
    assert_eq!(markdown_from_doc(&doc), PAGE);
    let empty_body = "---\nstatus: todo\n---";
    assert_eq!(
      markdown_from_doc(&doc_from_markdown(empty_body, None)),
      empty_body
    );
    assert_eq!(markdown_from_doc(&doc_from_markdown("", None)), "");
  }

  #[test]
  fn a_property_edit_on_a_closed_page_merges_without_duplicating_the_body() {
    // The editor's own documents use random ids and a `paragraph` root.
    let server = mica_editor::EditorSession::from_markdown(PAGE);
    let state = server.doc().encode_state();
    let mut cached = MicaDoc::from_update(&state).unwrap();
    let update =
      set_doc_property(&mut cached, "status", &PropertyValue::Text("done".into())).unwrap();
    let mut merged = MicaDoc::from_update(&state).unwrap();
    merged.apply_update(&update).unwrap();
    assert_eq!(
      markdown_from_doc(&merged),
      PAGE.replace("status: todo", "status: done")
    );
    // No root, nothing to edit: an uncached page must not be invented here.
    let mut empty = MicaDoc::from_blocks("", &[]);
    assert!(set_doc_property(&mut empty, "k", &PropertyValue::Text("v".into())).is_none());
  }
}
