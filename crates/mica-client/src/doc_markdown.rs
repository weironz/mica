//! Whole-page Markdown ⇄ `MicaDoc` for the local caches (plaintext and
//! `e2ee_v1`), plus the narrow edits a page accepts while it is not open.
//!
//! Page properties live on the root block (`data.front_matter`), beside the body
//! rather than in it, so body-only `parse_body` / `serialize_body` drop them.

use mica_core::{Block, MicaDoc};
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
  let root_id = doc.root_block_id();
  let mut front_matter = String::new();
  let mut body: Vec<Block> = Vec::new();
  for block in doc.to_blocks() {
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

/// Copy the to-do check marks of `edited_md` — `doc` exported, then edited —
/// back onto the blocks they came from. Returns the CRDT update to send, or
/// `None` when the to-dos no longer line up or none changed.
pub fn apply_todo_marks(doc: &mut MicaDoc, edited_md: &str) -> Option<Vec<u8>> {
  let is_todo = |b: &Block| b.kind == "todo";
  let checked = |b: &Block| b.data.get("checked").and_then(Value::as_bool) == Some(true);
  let current: Vec<Block> = doc.to_blocks().into_iter().filter(is_todo).collect();
  let edited: Vec<Block> = mica_md::parse_body(edited_md, ParseMode::Document)
    .into_iter()
    .filter(is_todo)
    .collect();
  let lines_up =
    current.len() == edited.len() && current.iter().zip(&edited).all(|(a, b)| a.text == b.text);
  if !lines_up {
    return None;
  }
  let before = doc.state_vector();
  let mut changed = false;
  for (old, new) in current.iter().zip(&edited) {
    if checked(old) != checked(new) {
      changed |= doc.set_block_prop(&old.id, "checked", &Value::Bool(checked(new)));
    }
  }
  changed.then(|| doc.encode_diff(&before).ok()).flatten()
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

  #[test]
  fn todo_marks_land_on_their_own_blocks_or_not_at_all() {
    let mut doc = doc_from_markdown(PAGE, None);
    let state = doc.encode_state();
    let edited = PAGE.replace("[ ] two", "[x] two");
    let update = apply_todo_marks(&mut doc, &edited).unwrap();
    let mut merged = MicaDoc::from_update(&state).unwrap();
    merged.apply_update(&update).unwrap();
    assert_eq!(markdown_from_doc(&merged), edited);
    assert!(apply_todo_marks(&mut doc, &edited).is_none(), "no change");
    assert!(apply_todo_marks(&mut doc, "- [x] other").is_none());
  }
}
