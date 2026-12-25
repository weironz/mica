//! Local, per-(origin, account, doc_id) reading scroll-position memory.
//!
//! Purely local viewport state stored in `VaultStore` prefs (SQLite on desktop,
//! `localStorage` on Web). Never enters CRDT, never triggers cloud sync, and
//! never overrides explicit navigation jumps (outline headings, search matches,
//! or comment anchors).

use std::{
  cell::{Cell, RefCell},
  collections::HashMap,
  rc::Rc,
};

use chrono::Utc;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::storage::VaultStore;

pub const READING_POSITIONS_PREF_KEY: &str = "readingPositionsV1";
pub const MAX_READING_POSITIONS: usize = 160;
/// Positions closer than 2 px to the very top are treated as "at top" and do
/// not need a persisted entry or restore jump.
pub const MIN_SAVED_SCROLL_PX: f32 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ReadingPosition {
  pub top: f32,
  pub ratio: f32,
  pub saved_at_ms: i64,
}

/// Canonical per-(origin, account, doc) storage key.
pub fn reading_position_key(origin: &str, account: &str, doc_id: Uuid) -> String {
  serde_json::json!([origin.trim(), account.trim().to_ascii_lowercase(), doc_id.to_string()])
    .to_string()
}

/// Resolve the target scroll offset for a previously saved reading position.
///
/// Prefers the exact pixel offset (most faithful after minor edits above the
/// viewport) and clamps to `[0, content_h - viewport_h]` whenever valid layout
/// bounds are known.
pub fn resolve_scroll_top(pos: ReadingPosition, content_h: f32, viewport_h: f32) -> f32 {
  if !pos.top.is_finite() || pos.top < 0.0 {
    return 0.0;
  }
  if content_h.is_finite() && viewport_h.is_finite() && content_h > viewport_h && viewport_h > 1.0 {
    pos.top.clamp(0.0, (content_h - viewport_h).max(0.0))
  } else {
    pos.top.max(0.0)
  }
}

/// Bounded LRU map of saved reading positions, serializable to JSON.
#[derive(Debug, Default, Clone)]
pub struct ReadingPositionMap {
  entries: HashMap<String, ReadingPosition>,
}

impl ReadingPositionMap {
  pub fn from_json(raw: &str) -> Self {
    let parsed: HashMap<String, ReadingPosition> =
      serde_json::from_str(raw).unwrap_or_default();
    let mut entries = HashMap::new();
    for (k, v) in parsed {
      if v.top.is_finite()
        && v.top >= 0.0
        && v.ratio.is_finite()
        && (0.0..=1.0).contains(&v.ratio)
      {
        entries.insert(k, v);
      }
    }
    let mut map = Self { entries };
    map.prune_lru();
    map
  }

  pub fn to_json(&self) -> String {
    serde_json::to_string(&self.entries).unwrap_or_else(|_| "{}".to_string())
  }

  pub fn get(&self, key: &str) -> Option<ReadingPosition> {
    self.entries.get(key).copied()
  }

  /// Record `top` for `key`. Returns `true` if the map actually changed.
  pub fn record(
    &mut self,
    key: String,
    top: f32,
    content_h: f32,
    viewport_h: f32,
    now_ms: i64,
  ) -> bool {
    if !top.is_finite() {
      return false;
    }
    if top < MIN_SAVED_SCROLL_PX {
      return self.entries.remove(&key).is_some();
    }
    let max_scroll = if content_h.is_finite() && viewport_h.is_finite() && content_h > viewport_h {
      (content_h - viewport_h).max(0.0)
    } else {
      0.0
    };
    let clamped_top = if max_scroll > 0.0 {
      top.clamp(0.0, max_scroll).round()
    } else {
      top.max(0.0).round()
    };
    let ratio = if max_scroll > 0.0 {
      (clamped_top / max_scroll).clamp(0.0, 1.0)
    } else {
      0.0
    };
    if let Some(prev) = self.entries.get(&key)
      && (prev.top - clamped_top).abs() < 1.0
    {
      return false;
    }
    self.entries.insert(
      key,
      ReadingPosition {
        top: clamped_top,
        ratio,
        saved_at_ms: now_ms,
      },
    );
    self.prune_lru();
    true
  }

  fn prune_lru(&mut self) {
    if self.entries.len() <= MAX_READING_POSITIONS {
      return;
    }
    let mut keys: Vec<(String, i64)> = self
      .entries
      .iter()
      .map(|(k, v)| (k.clone(), v.saved_at_ms))
      .collect();
    keys.sort_by_key(|a| std::cmp::Reverse(a.1));
    for (drop_key, _) in keys.into_iter().skip(MAX_READING_POSITIONS) {
      self.entries.remove(&drop_key);
    }
  }
}

/// Ambient context provided once in `lib.rs` and consumed by `editor_view`.
#[derive(Clone)]
pub struct ReadingPositionContext {
  vault: Rc<VaultStore>,
  active_origin: Signal<String>,
  account_email: Signal<String>,
  pub active_doc: Signal<Option<Uuid>>,
  map: Rc<RefCell<ReadingPositionMap>>,
  dirty: Rc<Cell<bool>>,
}

impl ReadingPositionContext {
  pub fn new(
    vault: Rc<VaultStore>,
    active_origin: Signal<String>,
    account_email: Signal<String>,
    active_doc: Signal<Option<Uuid>>,
  ) -> Self {
    let map = vault
      .get_pref(READING_POSITIONS_PREF_KEY)
      .map(|raw| ReadingPositionMap::from_json(&raw))
      .unwrap_or_default();
    Self {
      vault,
      active_origin,
      account_email,
      active_doc,
      map: Rc::new(RefCell::new(map)),
      dirty: Rc::new(Cell::new(false)),
    }
  }

  fn key_for(&self, doc_id: Uuid) -> String {
    reading_position_key(
      &self.active_origin.get_untracked(),
      &self.account_email.get_untracked(),
      doc_id,
    )
  }

  pub fn read(&self, doc_id: Uuid) -> Option<ReadingPosition> {
    if doc_id.is_nil() {
      return None;
    }
    let key = self.key_for(doc_id);
    self.map.borrow().get(&key)
  }

  pub fn record_in_memory(&self, doc_id: Uuid, top: f32, content_h: f32, viewport_h: f32) {
    if doc_id.is_nil() {
      return;
    }
    let key = self.key_for(doc_id);
    if self
      .map
      .borrow_mut()
      .record(key, top, content_h, viewport_h, Utc::now().timestamp_millis())
    {
      self.dirty.set(true);
    }
  }

  pub fn flush(&self) {
    if !self.dirty.replace(false) {
      return;
    }
    let raw = self.map.borrow().to_json();
    let _ = self.vault.set_pref(READING_POSITIONS_PREF_KEY, &raw);
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn reading_position_map_persists_clamps_and_prunes_lru() {
    let mut map = ReadingPositionMap::default();
    let d1 = Uuid::new_v4();
    let k1 = reading_position_key("local", "", d1);
    assert!(map.record(k1.clone(), 420.4, 2000.0, 800.0, 1000));
    let saved = map.get(&k1).expect("saved");
    assert_eq!(saved.top, 420.0);
    assert!((saved.ratio - (420.0 / 1200.0)).abs() < 1e-4);

    // Round-trip through JSON
    let restored = ReadingPositionMap::from_json(&map.to_json());
    assert_eq!(restored.get(&k1), Some(saved));

    // Clamps when content shrinks
    assert_eq!(resolve_scroll_top(saved, 1000.0, 800.0), 200.0);
    // Uses exact offset when content is tall enough
    assert_eq!(resolve_scroll_top(saved, 2500.0, 800.0), 420.0);
    // Scrolling back to top removes entry
    assert!(map.record(k1.clone(), 0.5, 2000.0, 800.0, 2000));
    assert!(map.get(&k1).is_none());

    // LRU cap keeps newest MAX_READING_POSITIONS entries
    for i in 0..(MAX_READING_POSITIONS + 25) {
      let k = reading_position_key("https://a.test", "u@a.test", Uuid::new_v4());
      map.record(k, 100.0 + i as f32, 4000.0, 800.0, i as i64);
    }
    assert_eq!(map.entries.len(), MAX_READING_POSITIONS);
    assert!(map.entries.values().all(|v| v.saved_at_ms >= 25));
  }

  #[test]
  fn reading_position_key_isolates_origin_and_account() {
    let doc = Uuid::new_v4();
    let k_local = reading_position_key("local", "", doc);
    let k_cloud_a = reading_position_key("https://a.test", "Alice@Example.com", doc);
    let k_cloud_a2 = reading_position_key("https://a.test", "alice@example.com", doc);
    let k_cloud_b = reading_position_key("https://b.test", "alice@example.com", doc);
    assert_ne!(k_local, k_cloud_a);
    assert_eq!(k_cloud_a, k_cloud_a2);
    assert_ne!(k_cloud_a, k_cloud_b);
  }
}
