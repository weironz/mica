//! Client render & storage budget regression tests.
//!
//! Guards against:
//! 1. Text edits inside a block unnecessarily bumping `structure_rev` (which
//!    would remount `virtual_list` rows on every keystroke).
//! 2. Reading-position LRU storage exceeding its bounded entry cap on repeated
//!    page switches.

use crate::editor_bridge::MicaDocumentBridge;
use crate::reading_position::{MAX_READING_POSITIONS, ReadingPositionMap, reading_position_key};
use mica_editor::{DocSelection, EditorCommand};
use uuid::Uuid;

fn with_runtime(f: impl FnOnce()) {
  let rt = nsh_core::element::Runtime::default();
  let _g = rt.enter();
  f();
}

#[test]
fn per_block_typing_does_not_bump_structure_rev_budget() {
  with_runtime(|| {
    let bridge =
      MicaDocumentBridge::from_markdown("第一段\n\n```rust\nfn main() {}\n```\n\n第三段");
    let rev_before = bridge.structure_rev_signal().get_untracked();
    let block_id = bridge.with_blocks(|bs| bs[0].id.clone());
    let block_rev_before = bridge.block_rev_signal(&block_id).get_untracked();

    bridge.set_selection(DocSelection::caret(0, 3));
    for ch in "abcdefghijklmnopqrst".chars() {
      bridge.dispatch(EditorCommand::InsertText {
        text: ch.to_string(),
      });
    }

    let rev_after = bridge.structure_rev_signal().get_untracked();
    let block_rev_after = bridge.block_rev_signal(&block_id).get_untracked();
    assert_eq!(
      rev_before, rev_after,
      "in-block typing must NEVER bump structure_rev (virtual_list O(1) budget)"
    );
    assert!(
      block_rev_after > block_rev_before,
      "in-block typing must bump only the target per-block signal"
    );
  });
}

#[test]
fn reading_position_map_enforces_strict_lru_budget_across_many_switches() {
  let mut map = ReadingPositionMap::default();
  for i in 0..400i64 {
    let doc = Uuid::new_v4();
    let key = reading_position_key("https://mica.example.com", "user@test", doc);
    map.record(key, 120.0 + (i as f32), 2000.0, 800.0, 1000 + i);
  }
  let parsed: serde_json::Value = serde_json::from_str(&map.to_json()).unwrap();
  let count = parsed.as_object().map_or(0, |o| o.len());
  assert!(
    count <= MAX_READING_POSITIONS,
    "reading position cache exceeded LRU budget: {count} > {MAX_READING_POSITIONS}"
  );
}
