//! Bounded LRU cache for warm document Markdown reads.
//!
//! Replaces the previous unbounded `HashMap<Uuid, String>` so a long-running
//! stdio MCP process working across thousands of pages cannot grow memory
//! without limit. Caps both entry count and total cached UTF-8 bytes.

use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use uuid::Uuid;

pub(crate) const DEFAULT_MAX_ENTRIES: usize = 128;
pub(crate) const DEFAULT_MAX_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const DEFAULT_MAX_ETAG_ENTRIES: usize = 64;

#[derive(Debug, Clone)]
pub(crate) struct CachedDoc {
  pub(crate) markdown: String,
  pub(crate) seq: Option<i64>,
}

pub(crate) struct BoundedMarkdownCache {
  max_entries: usize,
  max_bytes: usize,
  total_bytes: usize,
  entries: HashMap<Uuid, CachedDoc>,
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

  pub(crate) fn get(&mut self, id: Uuid) -> Option<CachedDoc> {
    let value = self.entries.get(&id)?.clone();
    self.touch(id);
    Some(value)
  }

  pub(crate) fn put(&mut self, id: Uuid, markdown: &str, seq: Option<i64>) {
    let incoming_bytes = markdown.len();
    // A single gigantic page exceeding the whole byte budget is simply not cached
    // (don't evict the entire working set for one huge dump).
    if incoming_bytes > self.max_bytes {
      self.remove(id);
      return;
    }

    let entry = CachedDoc {
      markdown: markdown.to_string(),
      seq,
    };
    if let Some(prev) = self.entries.insert(id, entry) {
      self.total_bytes = self.total_bytes.saturating_sub(prev.markdown.len());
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
        self.total_bytes = self.total_bytes.saturating_sub(removed.markdown.len());
      }
    }
  }

  pub(crate) fn remove(&mut self, id: Uuid) {
    if let Some(removed) = self.entries.remove(&id) {
      self.total_bytes = self.total_bytes.saturating_sub(removed.markdown.len());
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

/// Bounded LRU cache for conditional-GET (`If-None-Match` / `304 Not Modified`)
/// responses such as `GET /api/workspaces/{ws}/views`.
pub(crate) struct BoundedEtagCache {
  max_entries: usize,
  entries: HashMap<String, (String, Value)>,
  order: VecDeque<String>,
}

impl BoundedEtagCache {
  pub(crate) fn new(max_entries: usize) -> Self {
    Self {
      max_entries: max_entries.max(1),
      entries: HashMap::new(),
      order: VecDeque::new(),
    }
  }

  pub(crate) fn get(&mut self, key: &str) -> Option<(String, Value)> {
    let val = self.entries.get(key)?.clone();
    if let Some(pos) = self.order.iter().position(|k| k == key) {
      self.order.remove(pos);
    }
    self.order.push_back(key.to_string());
    Some(val)
  }

  pub(crate) fn put(&mut self, key: String, etag: String, value: Value) {
    if self.entries.insert(key.clone(), (etag, value)).is_some() {
      if let Some(pos) = self.order.iter().position(|k| k == &key) {
        self.order.remove(pos);
      }
      self.order.push_back(key);
    } else {
      self.order.push_back(key);
    }
    while self.entries.len() > self.max_entries {
      let Some(evict) = self.order.pop_front() else {
        break;
      };
      self.entries.remove(&evict);
    }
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

    cache.put(a, "doc a", Some(1));
    cache.put(b, "doc b", Some(2));
    // Touch `a` so `b` becomes LRU.
    assert_eq!(cache.get(a).map(|d| d.markdown).as_deref(), Some("doc a"));
    cache.put(c, "doc c", Some(3));

    assert_eq!(
      cache.get(a).map(|d| (d.markdown, d.seq)),
      Some(("doc a".into(), Some(1)))
    );
    assert_eq!(cache.get(c).map(|d| d.markdown).as_deref(), Some("doc c"));
    assert!(cache.get(b).is_none(), "b was LRU and should be evicted");
  }

  #[test]
  fn evicts_when_byte_cap_exceeded_and_skips_oversized_single_doc() {
    let mut cache = BoundedMarkdownCache::new(10, 1024);
    let a = Uuid::from_u128(1);
    let b = Uuid::from_u128(2);
    let huge = Uuid::from_u128(3);

    cache.put(a, &"a".repeat(600), None);
    cache.put(b, &"b".repeat(600), None);
    assert!(cache.get(a).is_none(), "a evicted for byte budget");
    assert_eq!(
      cache.get(b).map(|d| d.markdown).as_deref(),
      Some("b".repeat(600).as_str())
    );

    // Single entry > max_bytes is skipped rather than flushing existing cache.
    cache.put(huge, &"x".repeat(2048), None);
    assert!(cache.get(huge).is_none());
    assert!(cache.get(b).is_some());
  }
}
