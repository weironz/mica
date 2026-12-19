//! Bounded LRU cache for warm document Markdown reads.
//!
//! Replaces the previous unbounded `HashMap<Uuid, String>` so a long-running
//! stdio MCP process working across thousands of pages cannot grow memory
//! without limit. Caps both entry count and total cached UTF-8 bytes.

use std::collections::{HashMap, VecDeque};
use uuid::Uuid;

pub(crate) const DEFAULT_MAX_ENTRIES: usize = 128;
pub(crate) const DEFAULT_MAX_BYTES: usize = 16 * 1024 * 1024;

pub(crate) struct BoundedMarkdownCache {
  max_entries: usize,
  max_bytes: usize,
  total_bytes: usize,
  entries: HashMap<Uuid, String>,
  /// Recency order: front = least recently used, back = most recently used.
  order: VecDeque<Uuid>,
}

impl BoundedMarkdownCache {
  pub(crate) fn new(max_entries: usize, max_bytes: usize) -> Self {
    Self {
      max_entries: max_entries.max(1),
      max_bytes: max_bytes.max(1024),
      total_bytes: 0,
      entries: HashMap::new(),
      order: VecDeque::new(),
    }
  }

  pub(crate) fn get(&mut self, id: Uuid) -> Option<String> {
    let value = self.entries.get(&id)?.clone();
    self.touch(id);
    Some(value)
  }

  pub(crate) fn put(&mut self, id: Uuid, markdown: &str) {
    let incoming_bytes = markdown.len();
    // A single gigantic page exceeding the whole byte budget is simply not cached
    // (don't evict the entire working set for one huge dump).
    if incoming_bytes > self.max_bytes {
      self.remove(id);
      return;
    }

    if let Some(prev) = self.entries.insert(id, markdown.to_string()) {
      self.total_bytes = self.total_bytes.saturating_sub(prev.len());
      self.total_bytes += incoming_bytes;
      self.touch(id);
    } else {
      self.total_bytes += incoming_bytes;
      self.order.push_back(id);
    }

    while self.entries.len() > self.max_entries || self.total_bytes > self.max_bytes {
      let Some(evict_id) = self.order.pop_front() else {
        break;
      };
      if let Some(removed) = self.entries.remove(&evict_id) {
        self.total_bytes = self.total_bytes.saturating_sub(removed.len());
      }
    }
  }

  pub(crate) fn remove(&mut self, id: Uuid) {
    if let Some(removed) = self.entries.remove(&id) {
      self.total_bytes = self.total_bytes.saturating_sub(removed.len());
      if let Some(pos) = self.order.iter().position(|k| *k == id) {
        self.order.remove(pos);
      }
    }
  }

  pub(crate) fn clear(&mut self) {
    self.entries.clear();
    self.order.clear();
    self.total_bytes = 0;
  }

  fn touch(&mut self, id: Uuid) {
    if let Some(pos) = self.order.iter().position(|k| *k == id) {
      self.order.remove(pos);
    }
    self.order.push_back(id);
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn evicts_least_recently_used_when_entry_cap_exceeded() {
    let mut cache = BoundedMarkdownCache::new(2, 1024 * 1024);
    let a = Uuid::from_u128(1);
    let b = Uuid::from_u128(2);
    let c = Uuid::from_u128(3);

    cache.put(a, "doc a");
    cache.put(b, "doc b");
    // Touch `a` so `b` becomes LRU.
    assert_eq!(cache.get(a).as_deref(), Some("doc a"));
    cache.put(c, "doc c");

    assert_eq!(cache.get(a).as_deref(), Some("doc a"));
    assert_eq!(cache.get(c).as_deref(), Some("doc c"));
    assert!(cache.get(b).is_none(), "b was LRU and should be evicted");
  }

  #[test]
  fn evicts_when_byte_cap_exceeded_and_skips_oversized_single_doc() {
    let mut cache = BoundedMarkdownCache::new(10, 1024);
    let a = Uuid::from_u128(1);
    let b = Uuid::from_u128(2);
    let huge = Uuid::from_u128(3);

    cache.put(a, &"a".repeat(600));
    cache.put(b, &"b".repeat(600));
    assert!(cache.get(a).is_none(), "a evicted for byte budget");
    assert_eq!(cache.get(b).as_deref(), Some("b".repeat(600).as_str()));

    // Single entry > max_bytes is skipped rather than flushing existing cache.
    cache.put(huge, &"x".repeat(2048));
    assert!(cache.get(huge).is_none());
    assert!(cache.get(b).is_some());
  }
}
