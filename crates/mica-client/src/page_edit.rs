//! Merge an edit made on a Markdown copy of a page into the page itself.
//!
//! Split panes and popout windows edit a Markdown copy that can be older than
//! the page, or start out empty when this device never loaded it. Writing the
//! copy back whole would erase everything it does not know about, so only the
//! difference between the copy before and after the edit is carried over.

use std::collections::{BTreeMap, HashMap, HashSet};

use mica_core::{Block, MicaDoc};
use mica_md::{BlockIds, ParseMode, ParseOptions, SerializeOptions, parse_body, serialize_body};
use serde::Serialize;
use serde_json::{Map, Value};
use uuid::Uuid;

/// One edit: the Markdown copy before and after it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageEdit {
  pub before: String,
  pub after: String,
  /// Block data of the copy's uploaded images, by the address Markdown shows for
  /// them. Markdown has no place for the file id, nor an encrypted file's key.
  pub images: BTreeMap<String, Value>,
}

/// A change to one block, in the shape `POST …/documents/{id}/updates` takes.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BlockOp {
  InsertBlock {
    block: Block,
    parent_id: String,
    index: usize,
  },
  UpdateBlock {
    block_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    data: Value,
  },
  DeleteBlock {
    block_id: String,
  },
}

/// Above this many comparisons two block runs count as unrelated, which keeps
/// memory bounded; the merge then adds blocks rather than guessing.
const MAX_LCS_CELLS: usize = 4_000_000;

/// The changes that carry `edit` into a page whose blocks are now `current`.
///
/// Blocks the edit did not touch are left alone. Where the page and the edit
/// both changed the same text, both versions are kept. Applying an edit that is
/// already in the page changes nothing, so an unacknowledged send can be retried.
pub fn merge_page_edit(root_id: &str, current: &[Block], edit: &PageEdit) -> Vec<BlockOp> {
  let Some(root) = current.iter().find(|b| b.id == root_id) else {
    return Vec::new();
  };
  let mut ops = Vec::new();
  let (old_front, before) = split(&edit.before, &edit.images);
  let (new_front, after) = split(&edit.after, &edit.images);
  if old_front != new_front {
    let mut data = object(&root.data);
    set_or_remove(&mut data, "front_matter", new_front.as_ref());
    if data != object(&root.data) {
      ops.push(BlockOp::UpdateBlock {
        block_id: root.id.clone(),
        kind: None,
        text: None,
        data: Value::Object(data),
      });
    }
  }
  let by_id: HashMap<&str, &Block> = current.iter().map(|b| (b.id.as_str(), b)).collect();
  let page: Vec<&Block> = root
    .children
    .iter()
    .filter_map(|id| by_id.get(id.as_str()).copied())
    .collect();
  let in_page = locate(&before, &page);

  // Which block of `before` each block of `after` came from.
  let mut origin: Vec<Option<usize>> = vec![None; after.len()];
  let same = pairs(before.len(), after.len(), |i, j| {
    same_block(&before[i], &after[j])
  });
  for (i, j) in &same {
    origin[*j] = Some(*i);
  }
  for (left, right) in gaps(&same, before.len(), after.len()) {
    for (i, j) in left.zip(right) {
      origin[j] = Some(i);
    }
  }
  let kept: HashSet<usize> = origin.iter().flatten().copied().collect();
  let removed: Vec<usize> = (0..before.len()).filter(|i| !kept.contains(i)).collect();
  let claimed: HashSet<&str> = in_page.iter().flatten().map(|b| b.id.as_str()).collect();

  // Where the next inserted block goes: right after the last one placed. Counts
  // the page's own blocks only.
  let mut slot = 0;
  let mut inserted = 0;
  for (j, new) in after.iter().enumerate() {
    let old = origin[j].map(|i| &before[i]);
    let target = origin[j].and_then(|i| in_page[i]);
    if let Some(target) = target
      && let Some(at) = page.iter().position(|b| b.id == target.id)
    {
      slot = at + 1;
    }
    let add = match (old, target) {
      (Some(old), _) if same_block(old, new) => false,
      (Some(old), Some(target)) => {
        let merged = merge_block(target, old, new);
        if let Some(op) = merged.op {
          ops.push(op);
        }
        merged.conflict
      }
      // The page dropped the block meanwhile. Rewritten text is worth keeping;
      // a tick on a to-do that is gone is not.
      (Some(old), None) => !same_content(old, new),
      (None, _) => true,
    };
    if !add {
      continue;
    }
    // Already there from an earlier, unacknowledged send.
    let unknown = page[slot..]
      .iter()
      .take_while(|b| !claimed.contains(b.id.as_str()));
    if let Some(at) = unknown.into_iter().position(|b| looks_like(b, new)) {
      slot += at + 1;
      continue;
    }
    let mut block = new.clone();
    // A block that only moved keeps what Markdown cannot carry (file ids).
    if let Some(moved) = removed
      .iter()
      .find(|i| same_block(&before[**i], new))
      .and_then(|i| in_page[*i])
    {
      block.data = moved.data.clone();
      block.text = moved.text.clone();
    }
    block.id = format!("block_{}", Uuid::new_v4().simple());
    ops.push(BlockOp::InsertBlock {
      block,
      parent_id: root_id.to_string(),
      index: slot + inserted,
    });
    inserted += 1;
  }
  for i in removed {
    // Text someone else changed in the meantime is not ours to delete.
    if let Some(target) = in_page[i]
      && content_unchanged(target, &before[i])
    {
      ops.push(BlockOp::DeleteBlock {
        block_id: target.id.clone(),
      });
    }
  }
  ops
}

/// Apply `edits` in order to `doc`. Returns the CRDT update to send, or `None`
/// when they change nothing.
pub fn apply_page_edits(doc: &mut MicaDoc, edits: &[PageEdit]) -> Option<Vec<u8>> {
  let before = doc.state_vector();
  let ops = apply_page_edit_ops(doc, edits);
  (!ops.is_empty())
    .then(|| doc.encode_diff(&before).ok())
    .flatten()
}

/// Apply `edits` in order to `doc`. Returns the operations that did it.
pub fn apply_page_edit_ops(doc: &mut MicaDoc, edits: &[PageEdit]) -> Vec<BlockOp> {
  let mut applied = Vec::new();
  for edit in edits {
    let ops = merge_page_edit(&doc.root_block_id(), &doc.to_blocks(), edit);
    applied.extend(ops.iter().cloned());
    for op in ops {
      match op {
        BlockOp::InsertBlock {
          block,
          parent_id,
          index,
        } => doc.insert_block(&parent_id, index, &block),
        BlockOp::UpdateBlock {
          block_id,
          kind,
          text,
          data,
        } => doc.update_block_fields(&block_id, kind.as_deref(), text.as_deref(), Some(&data)),
        BlockOp::DeleteBlock { block_id } => doc.delete_block(&block_id, true),
      }
    }
  }
  applied
}

/// A Markdown copy as its properties and its body blocks.
fn split(markdown: &str, images: &BTreeMap<String, Value>) -> (Option<Value>, Vec<Block>) {
  let mut blocks = mica_md::parse(
    markdown,
    &ParseOptions {
      mode: ParseMode::Document,
      root_id: "root".to_string(),
      ids: BlockIds::Sequential {
        prefix: "b".to_string(),
      },
    },
  )
  .blocks;
  let root = blocks
    .iter()
    .position(|b| b.id == "root")
    .map(|at| blocks.remove(at));
  let front_matter = root
    .and_then(|r| r.data.get("front_matter").cloned())
    .filter(|v| v.as_str().is_some_and(|s| !s.is_empty()));
  for block in blocks.iter_mut().filter(|b| b.kind == "image") {
    let known = block.data["url"].as_str().and_then(|url| images.get(url));
    if let Some(data) = known {
      block.data = data.clone();
    }
  }
  (front_matter, blocks)
}

struct Merged {
  op: Option<BlockOp>,
  /// Both sides rewrote the text; the edit's version goes in beside the page's.
  conflict: bool,
}

/// Carry the fields that differ between `old` and `new` over to `target`.
fn merge_block(target: &Block, old: &Block, new: &Block) -> Merged {
  let edited = !same_content(old, new);
  if edited && !content_unchanged(target, old) && !looks_like(target, new) {
    return Merged {
      op: None,
      conflict: true,
    };
  }
  let mut next = target.clone();
  let mut data = object(&target.data);
  if edited {
    next.text = new.text.clone();
    set_or_remove(&mut data, "marks", marks(new));
  }
  if old.kind != new.kind {
    next.kind = new.kind.clone();
  }
  let (old_data, new_data) = (object(&old.data), object(&new.data));
  for key in old_data.keys().chain(new_data.keys()) {
    if key != "marks" && old_data.get(key) != new_data.get(key) {
      set_or_remove(&mut data, key, new_data.get(key));
    }
  }
  next.data = Value::Object(data);
  let changed = next.kind != target.kind
    || next.text != target.text
    || !mica_editor::block_data_eq(&next.data, &target.data);
  Merged {
    op: changed.then_some(BlockOp::UpdateBlock {
      block_id: next.id,
      kind: (next.kind != target.kind).then_some(next.kind),
      text: (next.text != target.text).then_some(next.text),
      data: next.data,
    }),
    conflict: false,
  }
}

/// Find each block of the older copy in the page as it is now.
fn locate<'a>(copy: &[Block], page: &[&'a Block]) -> Vec<Option<&'a Block>> {
  let mut found = vec![None; copy.len()];
  let canon: Vec<Option<Block>> = page.iter().map(|b| canonical(b)).collect();
  let same = pairs(copy.len(), page.len(), |i, j| {
    let is = |b: &Block| b.kind == copy[i].kind && b.text == copy[i].text;
    is(page[j]) || canon[j].as_ref().is_some_and(is)
  });
  for (i, j) in &same {
    found[*i] = Some(page[*j]);
  }
  // Between two known neighbours, runs of the same shape are the same blocks
  // with text someone rewrote.
  for (left, right) in gaps(&same, copy.len(), page.len()) {
    if left.len() == right.len()
      && left
        .clone()
        .zip(right.clone())
        .all(|(i, j)| copy[i].kind == page[j].kind)
    {
      for (i, j) in left.zip(right) {
        found[i] = Some(page[j]);
      }
    }
  }
  found
}

/// The block as a Markdown copy shows it: exporting trims and normalizes text.
fn canonical(block: &Block) -> Option<Block> {
  let md = serialize_body(std::slice::from_ref(block), &SerializeOptions::default());
  let mut parsed = parse_body(&md, ParseMode::Document);
  (parsed.len() == 1).then(|| parsed.remove(0))
}

fn content_unchanged(target: &Block, old: &Block) -> bool {
  target.text == old.text || canonical(target).is_some_and(|b| b.text == old.text)
}

fn looks_like(target: &Block, new: &Block) -> bool {
  target.kind == new.kind && content_unchanged(target, new)
}

fn same_block(a: &Block, b: &Block) -> bool {
  a.kind == b.kind && a.text == b.text && mica_editor::block_data_eq(&a.data, &b.data)
}

fn same_content(a: &Block, b: &Block) -> bool {
  a.text == b.text && marks(a) == marks(b)
}

fn marks(block: &Block) -> Option<&Value> {
  block
    .data
    .get("marks")
    .filter(|m| m.as_array().is_none_or(|list| !list.is_empty()))
}

fn object(data: &Value) -> Map<String, Value> {
  data.as_object().cloned().unwrap_or_default()
}

fn set_or_remove(data: &mut Map<String, Value>, key: &str, value: Option<&Value>) {
  match value {
    Some(value) => data.insert(key.to_string(), value.clone()),
    None => data.remove(key),
  };
}

/// Longest common subsequence of `0..n` and `0..m` under `eq`, as index pairs.
fn pairs(n: usize, m: usize, eq: impl Fn(usize, usize) -> bool) -> Vec<(usize, usize)> {
  let mut head = 0;
  while head < n && head < m && eq(head, head) {
    head += 1;
  }
  let mut tail = 0;
  while tail < n - head && tail < m - head && eq(n - 1 - tail, m - 1 - tail) {
    tail += 1;
  }
  let mut out: Vec<(usize, usize)> = (0..head).map(|i| (i, i)).collect();
  let (rows, cols) = (n - head - tail, m - head - tail);
  if rows.saturating_mul(cols) <= MAX_LCS_CELLS {
    let width = cols + 1;
    let mut best = vec![0u32; (rows + 1) * width];
    for i in (0..rows).rev() {
      for j in (0..cols).rev() {
        best[i * width + j] = if eq(head + i, head + j) {
          best[(i + 1) * width + j + 1] + 1
        } else {
          best[(i + 1) * width + j].max(best[i * width + j + 1])
        };
      }
    }
    let (mut i, mut j) = (0, 0);
    while i < rows && j < cols {
      if eq(head + i, head + j) {
        out.push((head + i, head + j));
        (i, j) = (i + 1, j + 1);
      } else if best[(i + 1) * width + j] >= best[i * width + j + 1] {
        i += 1;
      } else {
        j += 1;
      }
    }
  }
  out.extend((0..tail).rev().map(|k| (n - 1 - k, m - 1 - k)));
  out
}

type Run = std::ops::Range<usize>;

/// The unmatched runs between consecutive `pairs`.
fn gaps(pairs: &[(usize, usize)], n: usize, m: usize) -> Vec<(Run, Run)> {
  let mut out = Vec::new();
  let (mut i, mut j) = (0, 0);
  for &(a, b) in pairs.iter().chain(std::iter::once(&(n, m))) {
    if a > i || b > j {
      out.push((i..a, j..b));
    }
    (i, j) = (a + 1, b + 1);
  }
  out
}

#[cfg(test)]
#[path = "page_edit_tests.rs"]
mod tests;
