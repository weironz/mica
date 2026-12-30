//! The yrs document model.
//!
//! A document is one yrs [`Doc`] holding:
//! - `blocks: Map<block_id, Block(Map)>` — every block, flat (not nested).
//!   Each block map has `ty` (kind), `text` (a `Text` whose formatting = inline
//!   marks), `props` (block attrs, see note below) and `children` (`Array` of
//!   ids). Tree order is the `children` arrays from a root.
//! - `meta: Map` — `root` = the root block id.
//!
//! The Doc uses `OffsetKind::Utf16` for UTF-16 mark offsets (JS/IME/editor parity).
//!
//! NOTE: since P2-M4.7 `props` is a nested `MapRef` — concurrent edits to
//! DIFFERENT props keys converge (field-level CRDT; see [`set_props`]). The
//! read side ([`read_props`]) still accepts the pre-M4.7 legacy form (a JSON
//! string, last-write-wins per block) so old docs load; writes migrate them.
//! Marks + text get character-level CRDT via `Text`. The web `MicaYDoc`
//! mirrors both forms byte-compatibly (`web_interop.rs` is the cross-engine
//! gate).

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value;
use yrs::types::{Attrs, GetString};
use yrs::updates::decoder::Decode;
use yrs::updates::encoder::Encode;
use yrs::{
  Any, Array, ArrayPrelim, ArrayRef, Assoc, ClientID, Doc, IndexedSequence, Map, MapPrelim, MapRef,
  Number, OffsetKind, Options, Out, ReadTxn, StateVector, StickyIndex, Text, TextPrelim, TextRef,
  Transact, TransactionMut, Update,
};

use crate::block::Block;
use crate::marks::{self, Mark};

mod changes;
mod history;
use history::EditorHistory;

const BLOCKS: &str = "blocks";
const META: &str = "meta";
const ROOT_KEY: &str = "root";

#[derive(thiserror::Error, Debug)]
pub enum DocError {
  #[error("failed to decode yrs update: {0}")]
  Decode(String),
  #[error("transaction failed: {0}")]
  Apply(String),
}

/// A Mica document backed by a yrs CRDT doc.
pub struct MicaDoc {
  doc: Doc,
  history: Option<EditorHistory>,
  /// Opt-in change log for replicas that re-read after updates (`changes.rs`).
  changes: Option<Arc<std::sync::Mutex<changes::ChangeLog>>>,
}

impl MicaDoc {
  /// Create the backing yrs doc. UTF-16 offsets (the editor's unit);
  /// a fixed `client_id` (the persisted on-device identity) keeps CRDT
  /// authorship stable across restarts — never random per launch (§6).
  fn new_doc_with(client_id: Option<u64>) -> Doc {
    let mut options = Options {
      offset_kind: OffsetKind::Utf16,
      ..Default::default()
    };
    if let Some(cid) = client_id {
      // ClientID is a 53-bit value (Yjs-compatible); callers pass a masked
      // u64 (see the store's identity minting).
      options.client_id = ClientID::new(cid & ((1 << 53) - 1));
    }
    Doc::with_options(options)
  }

  /// The yrs client id (53-bit u64) of this doc's local actor.
  pub fn client_id(&self) -> u64 {
    self.doc.client_id().get()
  }

  /// Build a document from a flat block list rooted at `root_id`.
  pub fn from_blocks(root_id: &str, blocks: &[Block]) -> Self {
    Self::from_blocks_with_client_id(root_id, blocks, None)
  }

  /// Like [`Self::from_blocks`] but with a fixed yrs client id (the persisted
  /// device identity) so all this device's edits share one stable actor.
  pub fn from_blocks_with_client_id(
    root_id: &str,
    blocks: &[Block],
    client_id: Option<u64>,
  ) -> Self {
    let doc = Self::new_doc_with(client_id);
    {
      let blocks_map = doc.get_or_insert_map(BLOCKS);
      let meta = doc.get_or_insert_map(META);
      let mut txn = doc.transact_mut();
      meta.insert(&mut txn, ROOT_KEY, root_id.to_string());

      for b in blocks {
        write_block(&mut txn, &blocks_map, b);
      }
    }
    MicaDoc {
      doc,
      history: None,
      changes: None,
    }
  }

  /// The root block id (empty string if unset).
  pub fn root_block_id(&self) -> String {
    // Resolve the root type handle BEFORE opening the transaction — calling
    // `get_or_insert_map` while a txn is held re-locks the store and
    // deadlocks (yrs transactions are not reentrant).
    let meta = self.doc.get_or_insert_map(META);
    let txn = self.doc.transact();
    read_root(&meta, &txn)
  }

  /// Whether a block with `id` currently exists in the `blocks` map (O(1) lookup).
  pub fn has_block(&self, id: &str) -> bool {
    let blocks_map = self.doc.get_or_insert_map(BLOCKS);
    let txn = self.doc.transact();
    blocks_map.contains_key(&txn, id)
  }

  /// Read a single block by `id` in O(1) without traversing the entire document.
  pub fn get_block(&self, id: &str) -> Option<Block> {
    let blocks_map = self.doc.get_or_insert_map(BLOCKS);
    let txn = self.doc.transact();
    self.read_block(&txn, &blocks_map, id)
  }

  /// Read the document back into a flat block list, in tree order (DFS from the
  /// root following `children`). Blocks unreachable from the root are appended
  /// afterwards so nothing is silently dropped.
  pub fn to_blocks(&self) -> Vec<Block> {
    // Resolve root type handles BEFORE the txn (see [`root_block_id`]).
    let blocks_map = self.doc.get_or_insert_map(BLOCKS);
    let meta = self.doc.get_or_insert_map(META);
    let txn = self.doc.transact();

    let root = read_root(&meta, &txn);

    // Collect every block id present.
    let mut all_ids: Vec<String> = blocks_map.keys(&txn).map(|k| k.to_string()).collect();
    all_ids.sort();
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();

    // DFS from root for stable tree order.
    let mut stack = if root.is_empty() {
      Vec::new()
    } else {
      vec![root]
    };
    while let Some(id) = stack.pop() {
      if !seen.insert(id.clone()) {
        continue;
      }
      if let Some(block) = self.read_block(&txn, &blocks_map, &id) {
        // push children in reverse so DFS visits them left-to-right
        for child in block.children.iter().rev() {
          stack.push(child.clone());
        }
        out.push(block);
      }
    }
    // Append any orphans (not reachable from root), id-sorted for determinism.
    for id in all_ids {
      if !seen.contains(&id)
        && let Some(block) = self.read_block(&txn, &blocks_map, &id)
      {
        out.push(block);
      }
    }
    out
  }

  /// Collect every unique file id referenced by any block in this document
  /// (`props.file_id`, or a `/api/workspaces/.../files/{id}/blob` `props.url` /
  /// `props.src`) in a single read transaction, skipping `TextRef`, inline
  /// marks, children, and DFS traversal.
  pub fn referenced_file_ids(&self) -> Vec<String> {
    let blocks_map = self.doc.get_or_insert_map(BLOCKS);
    let txn = self.doc.transact();
    let mut ids = std::collections::BTreeSet::new();
    for (_key, val) in blocks_map.iter(&txn) {
      let Ok(bm) = val.cast::<MapRef>() else {
        continue;
      };
      let found = match bm.get(&txn, "props") {
        Some(Out::YMap(props)) => {
          let prop_str = |k: &str| match props.get(&txn, k) {
            Some(Out::Any(Any::String(s))) => Some(s),
            _ => None,
          };
          prop_str("file_id")
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .or_else(|| {
              prop_str("url").and_then(|u| crate::block::blob_url_file_id(&u).map(str::to_string))
            })
            .or_else(|| {
              prop_str("src").and_then(|u| crate::block::blob_url_file_id(&u).map(str::to_string))
            })
        }
        Some(Out::Any(Any::String(s))) => serde_json::from_str::<Value>(&s)
          .ok()
          .and_then(|v| crate::block::block_file_id(&v).map(str::to_string)),
        _ => None,
      };
      if let Some(id) = found {
        ids.insert(id);
      }
    }
    ids.into_iter().collect()
  }

  fn read_block<T: ReadTxn>(&self, txn: &T, blocks_map: &MapRef, id: &str) -> Option<Block> {
    let bm: MapRef = blocks_map.get(txn, id)?.cast().ok()?;

    let kind = match bm.get(txn, "ty") {
      Some(Out::Any(Any::String(s))) => s.to_string(),
      _ => String::new(),
    };

    let (text, block_marks) = match bm.get(txn, "text") {
      Some(out) => match out.cast::<TextRef>() {
        Ok(t) => read_text_and_marks(txn, &t),
        Err(_) => (String::new(), Vec::new()),
      },
      None => (String::new(), Vec::new()),
    };

    let data = merge_marks(read_props(txn, &bm), &block_marks);

    let children = match bm.get(txn, "children") {
      Some(out) => match out.cast::<ArrayRef>() {
        Ok(arr) => arr
          .iter(txn)
          .filter_map(|v| match v {
            Out::Any(Any::String(s)) => Some(s.to_string()),
            _ => None,
          })
          .collect(),
        Err(_) => Vec::new(),
      },
      None => Vec::new(),
    };

    Some(Block {
      id: id.to_string(),
      kind,
      text,
      data,
      children,
    })
  }

  /// Whether applied updates are parked waiting for history this doc lacks
  /// (yrs integrates them only once their dependencies arrive).
  pub fn has_pending_updates(&self) -> bool {
    self.doc.transact().has_missing_updates()
  }

  /// Encode the whole document state as a yrs v1 update (the base snapshot).
  pub fn encode_state(&self) -> Vec<u8> {
    self
      .doc
      .transact()
      .encode_state_as_update_v1(&StateVector::default())
  }

  // ── sync primitives (P2-M4) ──────────────────────────────────────────────

  /// This replica's state vector (what it has observed), v1-encoded. A peer
  /// sends its own to ask us for the minimal update it is missing.
  pub fn state_vector(&self) -> Vec<u8> {
    self.doc.transact().state_vector().encode_v1()
  }

  /// Whether a peer at `peer_sv` has observed something a replica at `own_sv`
  /// has not — i.e. `own` would gain from asking the peer for its diff. Both
  /// v1-encoded. Insertions only: a state vector carries no deletions, so a
  /// peer holding nothing but extra deletes reads as `false`. Undecodable →
  /// `false` (the caller then simply doesn't ask).
  pub fn sv_has_unseen(peer_sv: &[u8], own_sv: &[u8]) -> bool {
    let (Ok(peer), Ok(own)) = (
      StateVector::decode_v1(peer_sv),
      StateVector::decode_v1(own_sv),
    ) else {
      return false;
    };
    peer.iter().any(|(client, clock)| *clock > own.get(client))
  }

  /// Encode the update carrying everything THIS doc has that a peer with
  /// `remote_sv` (their v1-encoded [`Self::state_vector`]) lacks — the minimal
  /// diff to send them. Passing an empty/`StateVector::default` SV yields the
  /// full state (same as [`Self::encode_state`]).
  pub fn encode_diff(&self, remote_sv: &[u8]) -> Result<Vec<u8>, DocError> {
    let sv = StateVector::decode_v1(remote_sv).map_err(|e| DocError::Decode(e.to_string()))?;
    Ok(self.doc.transact().encode_state_as_update_v1(&sv))
  }

  /// Raw unguarded update merge (used by `proptest_yrs` to probe upstream
  /// `y-crdt#415` without masking panics). Production code must use
  /// [`Self::apply_update`].
  #[doc(hidden)]
  pub fn apply_update_unguarded(&mut self, bytes: &[u8]) -> Result<(), DocError> {
    let update = Update::decode_v1(bytes).map_err(|e| DocError::Decode(e.to_string()))?;
    let mut txn = self.doc.transact_mut();
    txn
      .apply_update(update)
      .map_err(|e| DocError::Apply(e.to_string()))?;
    Ok(())
  }

  /// Merge a peer's v1-encoded update into this doc (CRDT merge — commutative,
  /// idempotent, order-independent). No-op-safe on already-seen updates.
  ///
  /// On native targets, unwinding panics from upstream `yrs` on malformed bytes
  /// (`y-crdt#415`) are contained and converted into [`DocError::Apply`] so
  /// callers (E2EE sync, editor remote apply, local cache restore, server sync)
  /// cannot unwind and crash the process.
  pub fn apply_update(&mut self, bytes: &[u8]) -> Result<(), DocError> {
    guard_yrs_op(|| self.apply_update_unguarded(bytes))
  }

  /// Rebuild a document from an encoded v1 update.
  pub fn from_update(bytes: &[u8]) -> Result<Self, DocError> {
    Self::from_update_with_client_id(bytes, None)
  }

  /// Raw unguarded decode/rebuild (used by `proptest_yrs` to probe upstream
  /// `y-crdt#415`). Production code must use [`Self::from_update`].
  #[doc(hidden)]
  pub fn from_update_unguarded(bytes: &[u8]) -> Result<Self, DocError> {
    Self::from_update_with_client_id_unguarded(bytes, None)
  }

  fn from_update_with_client_id_unguarded(
    bytes: &[u8],
    client_id: Option<u64>,
  ) -> Result<Self, DocError> {
    let doc = Self::new_doc_with(client_id);
    let update = Update::decode_v1(bytes).map_err(|e| DocError::Decode(e.to_string()))?;
    {
      let mut txn = doc.transact_mut();
      txn
        .apply_update(update)
        .map_err(|e| DocError::Apply(e.to_string()))?;
    }
    Ok(MicaDoc {
      doc,
      history: None,
      changes: None,
    })
  }

  /// Like [`Self::from_update`] but with a fixed yrs client id (see
  /// [`Self::from_blocks_with_client_id`]). Contains upstream `yrs` panics on
  /// native targets into [`DocError::Apply`].
  pub fn from_update_with_client_id(
    bytes: &[u8],
    client_id: Option<u64>,
  ) -> Result<Self, DocError> {
    guard_yrs_op(|| Self::from_update_with_client_id_unguarded(bytes, client_id))
  }
}

fn guard_yrs_op<T>(f: impl FnOnce() -> Result<T, DocError>) -> Result<T, DocError> {
  #[cfg(not(target_arch = "wasm32"))]
  {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|payload| {
      let msg = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("yrs internal panic");
      Err(DocError::Apply(format!(
        "yrs panicked while applying update: {msg}"
      )))
    })
  }
  #[cfg(target_arch = "wasm32")]
  {
    f()
  }
}

fn read_root<T: ReadTxn>(meta: &MapRef, txn: &T) -> String {
  match meta.get(txn, ROOT_KEY) {
    Some(Out::Any(Any::String(s))) => s.to_string(),
    _ => String::new(),
  }
}

/// Read a `TextRef`'s plain text and inline marks in a single `diff` pass.
/// Skips UTF-16 run measurement and [`marks::marks_from_runs`] when no chunk
/// carries formatting attributes (the common case for plain paragraphs/code).
fn read_text_and_marks<T: ReadTxn>(txn: &T, text: &TextRef) -> (String, Vec<Mark>) {
  let diffs = text.diff(txn, |_| ());
  if diffs.is_empty() {
    return (String::new(), Vec::new());
  }
  let has_attrs = diffs
    .iter()
    .any(|d| d.attributes.as_ref().is_some_and(|a| !a.is_empty()));
  if !has_attrs {
    let mut out = String::new();
    for d in diffs {
      match &d.insert {
        Out::Any(Any::String(s)) => out.push_str(s),
        other => out.push_str(&other.to_string()),
      }
    }
    return (out, Vec::new());
  }
  let mut out = String::new();
  let mut runs = Vec::with_capacity(diffs.len());
  for d in diffs {
    let len = match &d.insert {
      Out::Any(Any::String(s)) => {
        out.push_str(s);
        s.encode_utf16().count() as u32
      }
      other => {
        let s = other.to_string();
        out.push_str(&s);
        s.encode_utf16().count() as u32
      }
    };
    runs.push((len, d.attributes.map(|b| *b)));
  }
  let block_marks = marks::marks_from_runs(&runs);
  (out, block_marks)
}

/// Read a `Text` as `(utf16_len, attrs)` runs in order, for [`marks::marks_from_runs`].
fn text_runs<T: ReadTxn>(txn: &T, text: &TextRef) -> Vec<(u32, Option<Attrs>)> {
  text
    .diff(txn, |_| ())
    .into_iter()
    .map(|d| {
      let len = match &d.insert {
        Out::Any(Any::String(s)) => s.encode_utf16().count() as u32,
        other => other.to_string().encode_utf16().count() as u32,
      };
      (len, d.attributes.map(|b| *b))
    })
    .collect()
}

/// `data` with the inline `marks` key dropped (marks live on the text, not in
/// props). Returns the remaining object, or `Null` if there's nothing else.
fn data_without_marks(data: &Value) -> Value {
  match data {
    Value::Object(o) => {
      let mut m = o.clone();
      m.remove("marks");
      if m.is_empty() {
        Value::Null
      } else {
        Value::Object(m)
      }
    }
    _ => Value::Null,
  }
}

/// serde_json::Value → yrs `Any` (the embeddable JSON-like value type). Integers
/// use `Number::Int`, so block props like `indent: 1` round-trip exactly.
fn json_to_any(v: &Value) -> Any {
  match v {
    Value::Null => Any::Null,
    Value::Bool(b) => Any::Bool(*b),
    Value::Number(n) => match n.as_i64() {
      Some(i) => Any::Number(Number::Int(i)),
      None => Any::Number(Number::Float(n.as_f64().unwrap_or(0.0))),
    },
    Value::String(s) => Any::String(s.as_str().into()),
    Value::Array(a) => Any::Array(a.iter().map(json_to_any).collect::<Vec<_>>().into()),
    Value::Object(o) => Any::Map(Arc::new(
      o.iter().map(|(k, v)| (k.clone(), json_to_any(v))).collect(),
    )),
  }
}

/// yrs `Any` → serde_json::Value (inverse of [`json_to_any`]).
fn any_to_json(a: &Any) -> Value {
  match a {
    Any::Null | Any::Undefined => Value::Null,
    Any::Bool(b) => Value::Bool(*b),
    // JS (yjs) has no int/float split, so an integer-valued prop like
    // `level: 2` can arrive as a float. Normalise it back to an int so it
    // matches what the desktop writes (and what the editor expects).
    Any::Number(Number::Float(f))
      if f.is_finite() && f.fract() == 0.0 && f.abs() <= Number::F64_MAX_SAFE_INTEGER =>
    {
      Value::Number((*f as i64).into())
    }
    Any::Number(Number::Float(f)) => serde_json::Number::from_f64(*f)
      .map(Value::Number)
      .unwrap_or(Value::Null),
    // Includes legacy BigInt wire values written by yrs 0.27.x.
    Any::Number(Number::Int(i)) => Value::Number((*i).into()),
    Any::String(s) => Value::String(s.to_string()),
    Any::Buffer(_) => Value::Null,
    Any::Array(arr) => Value::Array(arr.iter().map(any_to_json).collect()),
    Any::Map(m) => Value::Object(m.iter().map(|(k, v)| (k.clone(), any_to_json(v))).collect()),
  }
}

#[cfg(test)]
#[test]
fn legacy_bigint_wire_values_read_as_exact_json_integers() {
  use yrs::encoding::read::Cursor;
  // Wire tag 122 + big-endian i64 is what yrs 0.27 wrote for integer props.
  // Use those bytes directly, not the new Number encoder under test.
  for n in [i64::MIN, -1, 0, 1, 9_007_199_254_740_993, i64::MAX] {
    let mut bytes = vec![122];
    bytes.extend_from_slice(&n.to_be_bytes());
    let decoded = Any::decode(&mut Cursor::new(&bytes)).expect("legacy BigInt decodes");
    assert_eq!(any_to_json(&decoded), serde_json::json!(n));
  }
}

/// Read a block's `props` into a data object, handling BOTH the field-level
/// `MapRef` form (P2-M4.7) and the legacy JSON-string form (pre-M4.7 data, read
/// for migration). Inline marks are NOT here — they're reconstructed from text.
fn read_props<T: ReadTxn>(txn: &T, bm: &MapRef) -> Value {
  match bm.get(txn, "props") {
    // Legacy: props stored as a JSON string.
    Some(Out::Any(Any::String(s))) => serde_json::from_str(&s).unwrap_or(Value::Null),
    // Field-level: props stored as a nested map (one entry per top-level key).
    Some(Out::YMap(m)) => {
      let mut obj = serde_json::Map::new();
      let keys: Vec<String> = m.keys(txn).map(|k| k.to_string()).collect();
      for k in keys {
        if let Some(Out::Any(a)) = m.get(txn, &k) {
          obj.insert(k, any_to_json(&a));
        }
      }
      if obj.is_empty() {
        Value::Null
      } else {
        Value::Object(obj)
      }
    }
    _ => Value::Null,
  }
}

/// Write a block's `data` (minus inline `marks`) into a nested `props` MapRef so
/// concurrent edits to DIFFERENT props keys converge (field-level CRDT) instead
/// of last-write-wins on the whole blob. Reconciles in place — sets desired
/// keys, drops absent ones — migrating a legacy string `props` to a map on the
/// first write.
fn set_props(txn: &mut TransactionMut, bm: &MapRef, data: &Value) {
  let props: MapRef = match bm.get(txn, "props") {
    Some(Out::YMap(m)) => m,
    _ => bm.insert(txn, "props", MapPrelim::default()),
  };
  let desired: HashMap<&str, &Value> = match data {
    Value::Object(o) => o
      .iter()
      .filter(|(k, _)| k.as_str() != "marks")
      .map(|(k, v)| (k.as_str(), v))
      .collect(),
    _ => HashMap::new(),
  };
  let existing: Vec<String> = props.keys(txn).map(|k| k.to_string()).collect();
  for k in existing {
    if !desired.contains_key(k.as_str()) {
      props.remove(txn, &k);
    }
  }
  for (k, v) in desired {
    // Unchanged keys are not rewritten: a rewrite is a last-writer-wins
    // map insert, and it would clobber a concurrent edit of the same key.
    let value = json_to_any(v);
    if !matches!(props.get(txn, k), Some(Out::Any(ref current)) if *current == value) {
      props.insert(txn, k.to_string(), value);
    }
  }
}

fn merge_marks(mut data: Value, block_marks: &[Mark]) -> Value {
  if !block_marks.is_empty() {
    let marks_json = marks::marks_to_json(block_marks);
    match &mut data {
      Value::Object(m) => {
        m.insert("marks".into(), marks_json);
      }
      _ => {
        let mut m = serde_json::Map::new();
        m.insert("marks".into(), marks_json);
        data = Value::Object(m);
      }
    }
  }
  data
}

// ── shared write/read helpers ────────────────────────────────────────────────

/// Create (or overwrite) a block's map entry: `ty`, `text` (+marks as
/// formatting), `props` (data minus marks, as JSON), `children`.
fn write_block(txn: &mut TransactionMut, blocks_map: &MapRef, b: &Block) -> MapRef {
  let bm: MapRef = blocks_map.insert(txn, b.id.clone(), MapPrelim::default());
  bm.insert(txn, "ty", b.kind.clone());
  let text: TextRef = bm.insert(txn, "text", TextPrelim::new(b.text.clone()));
  for (start, len, attrs) in marks::marks_to_format_ops(&marks::marks_from_data(&b.data)) {
    text.format(txn, start, len, attrs);
  }
  set_props(txn, &bm, &b.data);
  bm.insert(txn, "children", ArrayPrelim::from(b.children.clone()));
  bm
}

/// Bring an EXISTING block's map to `b`, writing only what differs — the
/// per-block half of [MicaDoc::set_blocks].
fn update_block(txn: &mut TransactionMut, bm: &MapRef, b: &Block) {
  if bm.get(txn, "ty").and_then(out_string).as_deref() != Some(b.kind.as_str()) {
    bm.insert(txn, "ty", b.kind.clone());
  }
  let block_marks = marks::marks_from_data(&b.data);
  if get_text(txn, bm).is_some() {
    set_text_and_marks(txn, bm, &b.text, &block_marks);
  } else {
    let text: TextRef = bm.insert(txn, "text", TextPrelim::new(b.text.clone()));
    for (start, len, attrs) in marks::marks_to_format_ops(&block_marks) {
      text.format(txn, start, len, attrs);
    }
  }
  set_props(txn, bm, &b.data);
  match get_children(txn, bm) {
    Some(arr) => {
      let current: Vec<String> = arr.iter(txn).filter_map(out_string).collect();
      if current.len() as u32 != arr.len(txn) {
        // Non-string entries: not ours to splice around; rewrite.
        bm.insert(txn, "children", ArrayPrelim::from(b.children.clone()));
      } else {
        splice_ids(txn, &arr, &current, &b.children);
      }
    }
    None => {
      bm.insert(txn, "children", ArrayPrelim::from(b.children.clone()));
    }
  }
}

/// Turn `arr` (holding `current`) into `wanted` by replacing only the middle
/// that differs — the common prefix and suffix stay the same yrs items, so a
/// concurrent insert elsewhere in the list survives.
fn splice_ids(txn: &mut TransactionMut, arr: &ArrayRef, current: &[String], wanted: &[String]) {
  let prefix = current
    .iter()
    .zip(wanted)
    .take_while(|(a, b)| a == b)
    .count();
  let max_suffix = current.len().min(wanted.len()) - prefix;
  let suffix = current
    .iter()
    .rev()
    .zip(wanted.iter().rev())
    .take(max_suffix)
    .take_while(|(a, b)| a == b)
    .count();
  let remove = current.len() - prefix - suffix;
  if remove > 0 {
    arr.remove_range(txn, prefix as u32, remove as u32);
  }
  let insert = &wanted[prefix..wanted.len() - suffix];
  if !insert.is_empty() {
    arr.insert_range(txn, prefix as u32, insert.iter().cloned());
  }
}

fn get_block_map<T: ReadTxn>(txn: &T, blocks_map: &MapRef, id: &str) -> Option<MapRef> {
  blocks_map.get(txn, id)?.cast().ok()
}

fn get_children<T: ReadTxn>(txn: &T, bm: &MapRef) -> Option<ArrayRef> {
  bm.get(txn, "children")?.cast().ok()
}

fn get_text<T: ReadTxn>(txn: &T, bm: &MapRef) -> Option<TextRef> {
  bm.get(txn, "text")?.cast().ok()
}

/// A comment's anchor as stored: a (block id, `StickyIndex` bytes) pair per end.
///
/// Sticky indexes, NOT offsets. An offset is only correct against the version it
/// was taken from — any concurrent insert before it slides the highlight onto the
/// wrong words, silently. These bytes are `StickyIndex::encode_v1`, the exact
/// representation Yjs documents for "comments and cursors" and the one
/// BlockSuite/AFFiNE anchors comments with. Stored in Postgres, never in the
/// document, so the Markdown round-trip is untouched (docs/features/comments-plan.md).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentAnchor {
  pub start_block: String,
  pub start_sticky: Vec<u8>,
  pub end_block: String,
  pub end_sticky: Vec<u8>,
}

/// An anchor resolved against the document as it is NOW: UTF-16 offsets the
/// editor highlights directly (the doc runs `OffsetKind::Utf16`, the editor's
/// own unit).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentRange {
  pub start_block: String,
  pub start_offset: u32,
  pub end_block: String,
  pub end_offset: u32,
}

impl CommentRange {
  /// True when the anchored text no longer exists — the two ends met because
  /// its characters were deleted.
  ///
  /// Needed because a deleted range does not necessarily fail to resolve: yrs
  /// keeps tombstones, so both sticky indexes can still map to a position and
  /// the range simply collapses to zero length. Either way the thread is an
  /// orphan (show it against its quote, draw no highlight), so callers must
  /// treat "unresolvable" and "empty" the same.
  pub fn is_empty(&self) -> bool {
    self.start_block == self.end_block && self.start_offset >= self.end_offset
  }
}

impl MicaDoc {
  /// Build the sticky anchor for a range the user just selected.
  ///
  /// `Assoc::After` on the start and `Assoc::Before` on the end make the
  /// highlight HUG the selection: text typed immediately outside the range is
  /// not swallowed into the comment, while text typed inside it stays covered.
  ///
  /// None when a block id is unknown or an offset is past the end of its block
  /// — better no anchor than one that resolves somewhere the user never chose.
  pub fn sticky_for_range(
    &self,
    start_block: &str,
    start_offset: u32,
    end_block: &str,
    end_offset: u32,
  ) -> Option<CommentAnchor> {
    let blocks_map = self.doc.get_or_insert_map(BLOCKS);
    let txn = self.doc.transact();
    let start_bm = get_block_map(&txn, &blocks_map, start_block)?;
    let end_bm = get_block_map(&txn, &blocks_map, end_block)?;
    let start_text = get_text(&txn, &start_bm)?;
    let end_text = get_text(&txn, &end_bm)?;
    if start_offset > start_text.len(&txn) || end_offset > end_text.len(&txn) {
      return None;
    }
    let start = start_text.sticky_index(&txn, start_offset, Assoc::After)?;
    let end = end_text.sticky_index(&txn, end_offset, Assoc::Before)?;
    Some(CommentAnchor {
      start_block: start_block.to_string(),
      start_sticky: start.encode_v1(),
      end_block: end_block.to_string(),
      end_sticky: end.encode_v1(),
    })
  }

  /// Resolve a stored anchor against the current document.
  ///
  /// None means the anchored text is gone (deleted block, deleted range, or
  /// bytes that no longer decode): the caller marks the thread `orphaned` and
  /// shows it against its saved quote. Never guess a position — a wrong
  /// highlight is worse than none.
  pub fn resolve_range(&self, anchor: &CommentAnchor) -> Option<CommentRange> {
    let txn = self.doc.transact();
    let start = StickyIndex::decode_v1(&anchor.start_sticky).ok()?;
    let end = StickyIndex::decode_v1(&anchor.end_sticky).ok()?;
    Some(CommentRange {
      start_block: anchor.start_block.clone(),
      start_offset: start.get_offset(&txn)?.index,
      end_block: anchor.end_block.clone(),
      end_offset: end.get_offset(&txn)?.index,
    })
  }
}

fn out_string(out: Out) -> Option<String> {
  match out {
    Out::Any(Any::String(s)) => Some(s.to_string()),
    _ => None,
  }
}

/// The id at `index` of a children array, if it's a string.
fn array_get_string<T: ReadTxn>(txn: &T, arr: &ArrayRef, index: u32) -> Option<String> {
  out_string(arr.get(txn, index)?)
}

/// Find the parent block of `child_id` and the child's index within it.
/// Probes `preferred_parent` (typically the document root) first so flat-block
/// documents avoid scanning thousands of leaf blocks on delete/move/split/join.
fn find_parent<T: ReadTxn>(
  txn: &T,
  blocks_map: &MapRef,
  preferred_parent: Option<&str>,
  child_id: &str,
) -> Option<(MapRef, u32)> {
  if let Some(root_id) = preferred_parent
    && !root_id.is_empty()
    && let Some(bm) = get_block_map(txn, blocks_map, root_id)
    && let Some(children) = get_children(txn, &bm)
  {
    for (i, v) in children.iter(txn).enumerate() {
      if out_string(v).as_deref() == Some(child_id) {
        return Some((bm, i as u32));
      }
    }
  }
  let keys: Vec<String> = blocks_map.keys(txn).map(|k| k.to_string()).collect();
  for key in keys {
    if preferred_parent == Some(key.as_str()) {
      continue;
    }
    let bm = match get_block_map(txn, blocks_map, &key) {
      Some(m) => m,
      None => continue,
    };
    if let Some(children) = get_children(txn, &bm) {
      for (i, v) in children.iter(txn).enumerate() {
        if out_string(v).as_deref() == Some(child_id) {
          return Some((bm, i as u32));
        }
      }
    }
  }
  None
}

/// Split a UTF-8 string at UTF-16 offset `at` into `(left, right)`. If `at` lands
/// inside a surrogate-pair character it snaps to after that char.
fn utf16_split(s: &str, at: u32) -> (String, String) {
  let mut count = 0u32;
  for (byte_idx, ch) in s.char_indices() {
    if count == at {
      return (s[..byte_idx].to_string(), s[byte_idx..].to_string());
    }
    count += ch.len_utf16() as u32;
    if count > at {
      let end = byte_idx + ch.len_utf8();
      return (s[..end].to_string(), s[end..].to_string());
    }
  }
  (s.to_string(), String::new())
}

/// Split marks at offset `at`: those fully before go left, those fully after go
/// right (shifted by `-at`), straddling ones are cut at `at`.
fn split_marks(all: &[Mark], at: u32) -> (Vec<Mark>, Vec<Mark>) {
  let mut a = Vec::new();
  let mut b = Vec::new();
  for m in all {
    if m.end <= at {
      a.push(m.clone());
    } else if m.start >= at {
      b.push(Mark {
        start: m.start - at,
        end: m.end - at,
        ..m.clone()
      });
    } else {
      a.push(Mark {
        start: m.start,
        end: at,
        ..m.clone()
      });
      b.push(Mark {
        start: 0,
        end: m.end - at,
        ..m.clone()
      });
    }
  }
  (a, b)
}

fn set_text_and_marks(txn: &mut TransactionMut, bm: &MapRef, text: &str, block_marks: &[Mark]) {
  if let Some(t) = get_text(txn, bm) {
    // Write only what changed. This used to be "remove the whole range,
    // insert the whole string", which is correct for one writer and wrong
    // for two: a whole-range replacement is not something the CRDT can
    // interleave, so two people typing into one paragraph converged on a
    // DUPLICATE — "Hello" + A at the front + B at the end became
    // "AHelloHelloB" (measured; tests/sync.rs). A minimal splice puts the
    // two writers on disjoint ranges, which is the whole trick.
    if let Some(d) = crate::text_diff::utf16_text_diff(&t.get_string(txn), text) {
      if d.del > 0 {
        t.remove_range(txn, d.at, d.del);
      }
      if !d.ins.is_empty() {
        // Explicitly UNformatted: an insert inherits the attributes of
        // the character it lands after, so appending to bold text made
        // the new text bold. The old whole-range replace never hit this
        // because deleting everything took the formatting with it.
        t.insert_with_attributes(txn, d.at, &d.ins, marks::clear_all_attrs());
      }
    }
    // Marks get the same treatment as the text: write only the ranges that
    // actually differ. This used to be "clear the whole text, then replay
    // every mark", which clobbered concurrent formatting for exactly the
    // reason the whole-range text replace clobbered concurrent typing —
    // `format(0, len, …)` is an operation over the ENTIRE block, so B's
    // bold on words 6-10 died to A's re-format of word 1.
    //
    // No separate "did anything change?" guard is needed any more: an
    // unchanged block yields an empty diff, so ordinary typing still emits
    // only the text splice.
    if t.len(txn) > 0 {
      for (start, l, attrs) in marks::marks_diff_format_ops(&text_runs(txn, &t), block_marks) {
        t.format(txn, start, l, attrs);
      }
    }
  }
}

// ── editor-intent operations (each one yrs transaction) ──────────────────────

impl MicaDoc {
  /// Make the document's block set equal `blocks` (rooted at `root_id`), as
  /// forward operations on THIS doc. Used by version restore (re-applying an
  /// old *state* can't revert a CRDT — merge is a union — so a restore
  /// re-derives the target content as new ops) and by every REST/MCP write.
  /// The diff since a state vector captured before this call IS the update.
  /// Blocks absent from `blocks` truly disappear.
  ///
  /// Written as a DIFF, block by block. It used to remove every block entry
  /// and re-insert all of them as fresh maps/texts. That made each REST/MCP
  /// write replace the yrs objects of blocks it never touched, and an edit
  /// made concurrently — offline, or inside the client's push debounce — to
  /// ANY block landed on an object that no longer existed and integrated as
  /// deleted content: an MCP `append` at the end of a page silently erased a
  /// paragraph someone was typing at the top. Comment anchors on every block
  /// died the same way. Now a surviving block keeps its map, its text gets a
  /// minimal splice ([set_text_and_marks]), props and children only change
  /// where they differ, and only genuinely added/removed ids are
  /// inserted/removed — so concurrent edits to other blocks, and to other
  /// parts of the same block, merge.
  pub fn set_blocks(&mut self, root_id: &str, blocks: &[Block]) {
    let blocks_map = self.doc.get_or_insert_map(BLOCKS);
    let meta = self.doc.get_or_insert_map(META);
    let mut txn = self.doc.transact_mut();
    let wanted: std::collections::HashSet<&str> = blocks.iter().map(|b| b.id.as_str()).collect();
    let existing: Vec<String> = blocks_map.keys(&txn).map(|k| k.to_string()).collect();
    for k in existing {
      if !wanted.contains(k.as_str()) {
        blocks_map.remove(&mut txn, &k);
      }
    }
    // An empty `root_id` means "the caller does not know the root", NOT
    // "clear it". Writing it through is a last-writer-wins map insert that
    // erases the root for EVERY replica: a client that seeded from a
    // rootless local copy pushes `meta.root = ""`, and from then on the
    // whole document fails to render with `block not found: ` (note the
    // empty id). It self-perpetuates, because every later write reads the
    // root back from here and writes the same empty value out again.
    // Keeping the existing root is always the safer merge.
    if !root_id.is_empty()
      && meta.get(&txn, ROOT_KEY).and_then(out_string).as_deref() != Some(root_id)
    {
      meta.insert(&mut txn, ROOT_KEY, root_id.to_string());
    }
    for b in blocks {
      match get_block_map(&txn, &blocks_map, &b.id) {
        Some(bm) => update_block(&mut txn, &bm, b),
        None => {
          write_block(&mut txn, &blocks_map, b);
        }
      }
    }
  }

  /// Replace each link for which `f` returns another one. True when any changed.
  pub fn rewrite_links(&mut self, f: impl Fn(&str) -> Option<String>) -> bool {
    let mut blocks = self.to_blocks();
    blocks.retain_mut(|block| mica_md::page_link::rewrite_hrefs(&mut block.data, &f));
    let blocks_map = self.doc.get_or_insert_map(BLOCKS);
    let mut txn = self.doc.transact_mut();
    for block in &blocks {
      if let Some(bm) = get_block_map(&txn, &blocks_map, &block.id) {
        update_block(&mut txn, &bm, block);
      }
    }
    !blocks.is_empty()
  }

  /// Ensure `root_id` exists in `blocks` as a `"page"` block without removing
  /// any existing blocks, and initialize `meta.root` ONLY when it is currently
  /// unset/empty. Safe counterpart to `set_blocks` for lazy root creation.
  pub fn ensure_root_block(&mut self, root_id: &str) {
    if root_id.is_empty() {
      return;
    }
    let blocks_map = self.doc.get_or_insert_map(BLOCKS);
    let meta = self.doc.get_or_insert_map(META);
    let mut txn = self.doc.transact_mut();
    if read_root(&meta, &txn).is_empty() {
      meta.insert(&mut txn, ROOT_KEY, root_id.to_string());
    }
    if !blocks_map.contains_key(&txn, root_id) {
      let root = Block::new(root_id, "page");
      write_block(&mut txn, &blocks_map, &root);
    }
  }

  /// Set ONE key on ONE block's `props`, touching nothing else.
  ///
  /// The narrow counterpart to [`Self::set_blocks`], for an edit that is a
  /// single property — the page rename (`set_document_title`) is the driving
  /// case. `set_blocks` is written as a diff, so it would converge to the same
  /// content, but it needs the whole block set flattened back out first: a
  /// full-document read and a per-block comparison for a one-key change. This
  /// one resolves the EXISTING block map and writes a single entry into its
  /// `props` map. `text` is never read or written, so `StickyIndex` comment
  /// anchors keep pointing at the same objects. `props` is a field-level map
  /// (one yrs entry per top-level data key), so a concurrent edit to a
  /// DIFFERENT key converges rather than clobbering — see [`set_props`].
  ///
  /// Returns false when the block does not exist; the caller decides whether
  /// that is an error or a no-op.
  ///
  /// What this does NOT give you: two replicas setting the SAME key still
  /// resolve last-writer-wins on that key's value. It is a map entry, not a
  /// collaboratively edited text.
  pub fn set_block_prop(&mut self, block_id: &str, key: &str, value: &Value) -> bool {
    let blocks_map = self.doc.get_or_insert_map(BLOCKS);
    let mut txn = self.doc.transact_mut();
    let Some(bm) = get_block_map(&txn, &blocks_map, block_id) else {
      return false;
    };
    let props: MapRef = match bm.get(&txn, "props") {
      Some(Out::YMap(m)) => m,
      // Pre-M4.7 shape: the whole props object is ONE JSON string. Read-side
      // compatibility (`read_props`) is a promise that this row is still a
      // real page, so the first narrow write must MIGRATE its fields into the
      // map instead of replacing the blob with an empty one — a page rename
      // through here used to drop the front matter and every other root prop
      // (issue #103).
      Some(Out::Any(Any::String(s))) => {
        let legacy: Value = serde_json::from_str(&s).unwrap_or(Value::Null);
        let migrated: MapRef = bm.insert(&mut txn, "props", MapPrelim::default());
        if let Value::Object(obj) = legacy {
          for (k, v) in obj {
            migrated.insert(&mut txn, k, json_to_any(&v));
          }
        }
        migrated
      }
      _ => bm.insert(&mut txn, "props", MapPrelim::default()),
    };
    if value.is_null() {
      props.remove(&mut txn, key);
    } else {
      props.insert(&mut txn, key.to_string(), json_to_any(value));
    }
    true
  }

  /// Insert `block` as a child of `parent_id` at `index` (clamped to the end).
  pub fn insert_block(&mut self, parent_id: &str, index: usize, block: &Block) {
    let blocks_map = self.doc.get_or_insert_map(BLOCKS);
    let mut txn = self.editor_transaction();
    write_block(&mut txn, &blocks_map, block);
    if let Some(parent) = get_block_map(&txn, &blocks_map, parent_id)
      && let Some(children) = get_children(&txn, &parent)
    {
      let i = (index as u32).min(children.len(&txn));
      children.insert(&mut txn, i, block.id.clone());
    }
  }

  /// Change a block's kind/flavour.
  pub fn update_block_kind(&mut self, id: &str, kind: &str) {
    let blocks_map = self.doc.get_or_insert_map(BLOCKS);
    let mut txn = self.editor_transaction();
    if let Some(bm) = get_block_map(&txn, &blocks_map, id)
      && bm.get(&txn, "ty").and_then(out_string).as_deref() != Some(kind)
    {
      bm.insert(&mut txn, "ty", kind.to_string());
    }
  }

  /// Replace a block's whole text + marks (coarse; for fine edits use
  /// [`Self::text_insert`]/[`Self::text_delete`]/[`Self::text_format`]).
  pub fn set_block_text(&mut self, id: &str, text: &str, block_marks: &[Mark]) {
    let blocks_map = self.doc.get_or_insert_map(BLOCKS);
    let mut txn = self.editor_transaction();
    if let Some(bm) = get_block_map(&txn, &blocks_map, id) {
      set_text_and_marks(&mut txn, &bm, text, block_marks);
    }
  }

  /// Replace a block's inline marks while keeping its text, writing only
  /// changed ranges. An identical data-only retry must not add history. Use
  /// this when the editor's authoritative marks (in `data`) change without a
  /// text edit — e.g. a turn-into that resets `data` and so should drop marks.
  pub fn set_block_marks(&mut self, id: &str, block_marks: &[Mark]) {
    let blocks_map = self.doc.get_or_insert_map(BLOCKS);
    let mut txn = self.editor_transaction();
    if let Some(bm) = get_block_map(&txn, &blocks_map, id)
      && let Some(t) = get_text(&txn, &bm)
      && t.len(&txn) > 0
    {
      for (start, l, attrs) in marks::marks_diff_format_ops(&text_runs(&txn, &t), block_marks) {
        t.format(&mut txn, start, l, attrs);
      }
    }
  }

  /// Set a block's attrs (`props`). Inline marks live on the text, so a
  /// `marks` key in `data` is ignored here.
  pub fn set_block_data(&mut self, id: &str, data: &Value) {
    let blocks_map = self.doc.get_or_insert_map(BLOCKS);
    let mut txn = self.editor_transaction();
    if let Some(bm) = get_block_map(&txn, &blocks_map, id) {
      set_props(&mut txn, &bm, data);
    }
  }

  /// The editor's `update_block` op: any of kind, text and data, applied the
  /// way the editor means them. Text and its marks are set together (marks
  /// come from `data.marks`); a data-only update reconciles the marks to what
  /// `data` now says, clearing them when it has none (a turn-into resets
  /// data). Shared by the desktop FFI and the web wasm binding, so the two
  /// interpret the op identically.
  pub fn update_block_fields(
    &mut self,
    id: &str,
    kind: Option<&str>,
    text: Option<&str>,
    data: Option<&Value>,
  ) {
    if kind.is_none() && text.is_none() && data.is_none() {
      return;
    }
    let blocks_map = self.doc.get_or_insert_map(BLOCKS);
    let mut txn = self.editor_transaction();
    let Some(bm) = get_block_map(&txn, &blocks_map, id) else {
      return;
    };
    if let Some(k) = kind
      && bm.get(&txn, "ty").and_then(out_string).as_deref() != Some(k)
    {
      bm.insert(&mut txn, "ty", k.to_string());
    }
    if let Some(t) = text {
      let block_marks = data.map(marks::marks_from_data).unwrap_or_default();
      set_text_and_marks(&mut txn, &bm, t, &block_marks);
    } else if let Some(d) = data
      && let Some(t) = get_text(&txn, &bm)
      && t.len(&txn) > 0
    {
      let block_marks = marks::marks_from_data(d);
      for (start, l, attrs) in marks::marks_diff_format_ops(&text_runs(&txn, &t), &block_marks) {
        t.format(&mut txn, start, l, attrs);
      }
    }
    if let Some(d) = data {
      set_props(&mut txn, &bm, d);
    }
  }

  /// Insert `s` into a block's text at UTF-16 offset `at` (character-level CRDT).
  pub fn text_insert(&mut self, id: &str, at: u32, s: &str) {
    let blocks_map = self.doc.get_or_insert_map(BLOCKS);
    let mut txn = self.editor_transaction();
    if let Some(bm) = get_block_map(&txn, &blocks_map, id)
      && let Some(t) = get_text(&txn, &bm)
    {
      let at = at.min(t.len(&txn));
      t.insert(&mut txn, at, s);
    }
  }

  /// Delete `len` UTF-16 units from a block's text starting at `at`.
  pub fn text_delete(&mut self, id: &str, at: u32, len: u32) {
    let blocks_map = self.doc.get_or_insert_map(BLOCKS);
    let mut txn = self.editor_transaction();
    if let Some(bm) = get_block_map(&txn, &blocks_map, id)
      && let Some(t) = get_text(&txn, &bm)
    {
      let total = t.len(&txn);
      let at = at.min(total);
      let len = len.min(total - at);
      if len > 0 {
        t.remove_range(&mut txn, at, len);
      }
    }
  }

  /// Apply an inline mark over `[mark.start, mark.end)` of a block's text.
  pub fn text_format(&mut self, id: &str, mark: &Mark) {
    if mark.end <= mark.start {
      return;
    }
    let blocks_map = self.doc.get_or_insert_map(BLOCKS);
    let mut txn = self.editor_transaction();
    if let Some(bm) = get_block_map(&txn, &blocks_map, id)
      && let Some(t) = get_text(&txn, &bm)
    {
      for (start, l, attrs) in marks::marks_to_format_ops(std::slice::from_ref(mark)) {
        t.format(&mut txn, start, l, attrs);
      }
    }
  }

  /// Delete a block. With `bring_children_to_parent`, its children are spliced
  /// into the parent at the block's old position; otherwise they become
  /// unreachable (M1: their map entries stay as orphans). The block's own map
  /// entry is removed either way.
  pub fn delete_block(&mut self, id: &str, bring_children_to_parent: bool) {
    let blocks_map = self.doc.get_or_insert_map(BLOCKS);
    let meta = self.doc.get_or_insert_map(META);
    let mut txn = self.editor_transaction();
    let root_id = read_root(&meta, &txn);
    let child_ids: Vec<String> = get_block_map(&txn, &blocks_map, id)
      .and_then(|bm| get_children(&txn, &bm))
      .map(|c| c.iter(&txn).filter_map(out_string).collect())
      .unwrap_or_default();

    if let Some((parent, idx)) = find_parent(&txn, &blocks_map, Some(root_id.as_str()), id)
      && let Some(pchildren) = get_children(&txn, &parent)
    {
      pchildren.remove(&mut txn, idx);
      if bring_children_to_parent {
        for (k, cid) in child_ids.iter().enumerate() {
          pchildren.insert(&mut txn, idx + k as u32, cid.clone());
        }
      }
    }
    blocks_map.remove(&mut txn, id);
  }

  /// Move a block to be a child of `new_parent` at `index`.
  pub fn move_block(&mut self, id: &str, new_parent: &str, index: usize) {
    let blocks_map = self.doc.get_or_insert_map(BLOCKS);
    let meta = self.doc.get_or_insert_map(META);
    let mut txn = self.editor_transaction();
    let root_id = read_root(&meta, &txn);
    if let Some((old, oidx)) = find_parent(&txn, &blocks_map, Some(root_id.as_str()), id)
      && let Some(oc) = get_children(&txn, &old)
    {
      oc.remove(&mut txn, oidx);
    }
    if let Some(np) = get_block_map(&txn, &blocks_map, new_parent)
      && let Some(nc) = get_children(&txn, &np)
    {
      let i = (index as u32).min(nc.len(&txn));
      nc.insert(&mut txn, i, id.to_string());
    }
  }

  /// Split block `id` at UTF-16 offset `at` into two: the original keeps
  /// `[..at]`, a new block `new_id` (kind `new_kind`) takes `[at..]` plus the
  /// original's children, inserted as the next sibling.
  ///
  /// Read-modify-write: the tail is re-inserted as new text, so it does NOT
  /// keep the moved characters' CRDT item identity — a *simultaneous* edit by
  /// another writer to the exact tail being split off can be lost (it still
  /// CONVERGES; no divergence/corruption). This is an ACCEPTED limitation, not
  /// a TODO: yrs/Yjs cannot transplant text items across `Text` instances (an
  /// item's parent is fixed at integration), so identity-preserving split is
  /// impossible in a block-owns-its-own-`Text` model without a doc-wide
  /// single-sequence redesign. The closest analogs deliberately accept the same
  /// trade — AppFlowy (`appflowy-editor` `insertNewLine`/`mergeText`, same
  /// yrs+Flutter+per-block-`TextRef` stack) and BlockSuite/AFFiNE
  /// (`Text.split`/`join`) both do read-modify-write. (P2: researched, decided.)
  pub fn split_block(&mut self, id: &str, at: u32, new_id: &str, new_kind: &str) {
    let blocks_map = self.doc.get_or_insert_map(BLOCKS);
    let meta = self.doc.get_or_insert_map(META);
    let mut txn = self.editor_transaction();
    let root_id = read_root(&meta, &txn);
    let orig = match self.read_block(&txn, &blocks_map, id) {
      Some(b) => b,
      None => return,
    };
    let (text_a, text_b) = utf16_split(&orig.text, at);
    let (marks_a, marks_b) = split_marks(&marks::marks_from_data(&orig.data), at);
    let tail_props = data_without_marks(&orig.data);

    // Original keeps the head and loses its children (they go to the tail).
    if let Some(bm) = get_block_map(&txn, &blocks_map, id) {
      set_text_and_marks(&mut txn, &bm, &text_a, &marks_a);
      if let Some(c) = get_children(&txn, &bm) {
        let cl = c.len(&txn);
        if cl > 0 {
          c.remove_range(&mut txn, 0, cl);
        }
      }
    }

    // New tail block.
    let tail = Block {
      id: new_id.to_string(),
      kind: new_kind.to_string(),
      text: text_b,
      data: merge_marks(tail_props, &marks_b),
      children: orig.children.clone(),
    };
    write_block(&mut txn, &blocks_map, &tail);

    if let Some((parent, idx)) = find_parent(&txn, &blocks_map, Some(root_id.as_str()), id)
      && let Some(pc) = get_children(&txn, &parent)
    {
      pc.insert(&mut txn, idx + 1, new_id.to_string());
    }
  }

  /// Join block `id` into its previous sibling: append `id`'s text (marks
  /// shifted) to the previous sibling, move `id`'s children after, and delete
  /// `id`. No-op if `id` has no previous sibling.
  pub fn join_into_prev(&mut self, id: &str) {
    let blocks_map = self.doc.get_or_insert_map(BLOCKS);
    let meta = self.doc.get_or_insert_map(META);
    let mut txn = self.editor_transaction();
    let root_id = read_root(&meta, &txn);
    let (parent, idx) = match find_parent(&txn, &blocks_map, Some(root_id.as_str()), id) {
      Some(x) => x,
      None => return,
    };
    if idx == 0 {
      return;
    }
    let prev_id =
      match get_children(&txn, &parent).and_then(|c| array_get_string(&txn, &c, idx - 1)) {
        Some(s) => s,
        None => return,
      };
    let cur = match self.read_block(&txn, &blocks_map, id) {
      Some(b) => b,
      None => return,
    };
    let prev = match self.read_block(&txn, &blocks_map, &prev_id) {
      Some(b) => b,
      None => return,
    };

    let prev_len = prev.text.encode_utf16().count() as u32;
    let merged_text = format!("{}{}", prev.text, cur.text);
    let mut merged_marks = marks::marks_from_data(&prev.data);
    for m in marks::marks_from_data(&cur.data) {
      merged_marks.push(Mark {
        start: m.start + prev_len,
        end: m.end + prev_len,
        ..m
      });
    }

    if let Some(pbm) = get_block_map(&txn, &blocks_map, &prev_id) {
      set_text_and_marks(&mut txn, &pbm, &merged_text, &merged_marks);
      if let Some(pc) = get_children(&txn, &pbm) {
        let base = pc.len(&txn);
        for (k, cid) in cur.children.iter().enumerate() {
          pc.insert(&mut txn, base + k as u32, cid.clone());
        }
      }
    }
    if let Some(pc) = get_children(&txn, &parent) {
      pc.remove(&mut txn, idx);
    }
    blocks_map.remove(&mut txn, id);
  }
}

#[cfg(test)]
#[test]
fn sv_has_unseen_compares_insertions_per_client() {
  let mut a = MicaDoc::from_blocks("r", &[]);
  let before = a.state_vector();
  assert!(!MicaDoc::sv_has_unseen(&before, &before));
  a.insert_block("r", 0, &Block::new("x", "paragraph").with_text("hi"));
  let after = a.state_vector();
  assert!(
    MicaDoc::sv_has_unseen(&after, &before),
    "the edited replica is ahead"
  );
  assert!(
    !MicaDoc::sv_has_unseen(&before, &after),
    "and not the other way round"
  );
  assert!(
    !MicaDoc::sv_has_unseen(b"\xff\xff", &before),
    "garbage never asks"
  );
}

/// Issue #103: `set_block_prop` is the NARROW write the page rename goes
/// through (and the cloud rename shares that path). On a pre-M4.7 document
/// whose `props` is still one JSON string it must migrate the legacy fields
/// into the map before writing the target key — it used to insert an empty
/// map, so renaming a legacy page silently dropped its front matter and every
/// other root property.
#[cfg(test)]
#[test]
fn narrow_prop_write_migrates_legacy_json_props() {
  let legacy = serde_json::json!({
    "front_matter": "tags: [keep]",
    "custom": "keep",
    "title": "Old",
  });
  let doc = MicaDoc::from_blocks("r", &[Block::new("r", "page")]);
  {
    let blocks_map = doc.doc.get_or_insert_map(BLOCKS);
    let mut txn = doc.doc.transact_mut();
    let bm = get_block_map(&txn, &blocks_map, "r").expect("root block");
    // The pre-M4.7 shape: props as a single JSON string.
    bm.insert(&mut txn, "props", legacy.to_string());
  }
  let bytes = doc.encode_state();

  let mut loaded = MicaDoc::from_update(&bytes).expect("legacy doc decodes");
  assert_eq!(
    loaded.to_blocks()[0].data["front_matter"],
    serde_json::json!("tags: [keep]"),
    "the legacy form is readable before the write"
  );
  assert!(loaded.set_block_prop("r", "title", &serde_json::json!("New")));

  let data = loaded.to_blocks()[0].data.clone();
  assert_eq!(
    data["title"],
    serde_json::json!("New"),
    "target key updated"
  );
  assert_eq!(
    data["front_matter"],
    serde_json::json!("tags: [keep]"),
    "front matter survives the narrow write"
  );
  assert_eq!(
    data["custom"],
    serde_json::json!("keep"),
    "other props survive"
  );

  // And it stays true for every other replica / later load.
  let reloaded = MicaDoc::from_update(&loaded.encode_state()).expect("reloads");
  let data = reloaded.to_blocks()[0].data.clone();
  assert_eq!(data["title"], serde_json::json!("New"));
  assert_eq!(
    data["front_matter"],
    serde_json::json!("tags: [keep]"),
    "and survive encode/reload"
  );
  assert_eq!(data["custom"], serde_json::json!("keep"));
}

#[cfg(test)]
#[test]
fn referenced_file_ids_matches_to_blocks_for_direct_and_url_refs() {
  let ws = "0f9d3c1e-6a52-4b7e-9f10-2d3c4b5a6978";
  let f_direct = "11111111-1111-4111-8111-111111111111";
  let f_url = "22222222-2222-4222-8222-222222222222";
  let f_src = "33333333-3333-4333-8333-333333333333";
  let f_legacy = "44444444-4444-4444-8444-444444444444";

  let doc = MicaDoc::from_blocks(
    "r",
    &[
      Block::new("r", "page").with_children(vec![
        "img1".into(),
        "img2".into(),
        "img3".into(),
        "img_dup".into(),
        "ext".into(),
        "leg".into(),
      ]),
      Block::new("img1", "image").with_data(serde_json::json!({ "file_id": f_direct })),
      Block::new("img2", "image").with_data(serde_json::json!({
        "url": format!("https://mica.test/api/workspaces/{ws}/files/{f_url}/blob/pic.png?v=1")
      })),
      Block::new("img3", "image").with_data(serde_json::json!({
        "src": format!("/api/workspaces/{ws}/files/{f_src}/blob")
      })),
      Block::new("img_dup", "image").with_data(serde_json::json!({ "file_id": f_direct })),
      Block::new("ext", "image").with_data(serde_json::json!({ "url": "https://x.test/a.png" })),
      Block::new("leg", "image"),
    ],
  );
  // Simulate pre-M4.7 legacy JSON-string `props` on `leg`.
  {
    let blocks_map = doc.doc.get_or_insert_map(BLOCKS);
    let mut txn = doc.doc.transact_mut();
    let bm = get_block_map(&txn, &blocks_map, "leg").unwrap();
    bm.insert(
      &mut txn,
      "props",
      serde_json::json!({ "file_id": f_legacy }).to_string(),
    );
  }

  let via_fast = doc.referenced_file_ids();
  let mut via_blocks: Vec<String> = doc
    .to_blocks()
    .iter()
    .filter_map(|b| crate::block::block_file_id(&b.data).map(str::to_string))
    .collect::<std::collections::BTreeSet<_>>()
    .into_iter()
    .collect();
  via_blocks.sort();

  assert_eq!(via_fast, via_blocks);
  assert_eq!(via_fast, vec![f_direct, f_url, f_src, f_legacy]);
}
