//! Field-level CRDT representation of a board on `yrs::Doc` (behind `crdt` feature).
//! Uses dedicated root keys (`board_meta`, `board_nodes`, `board_edges`, `board_strokes`)
//! completely disjoint from `MicaDoc`'s `blocks` + `meta` keys.

use yrs::updates::decoder::Decode;
use yrs::{
  Any, ClientID, Doc, Map, MapPrelim, MapRef, Number, OffsetKind, Options, Out, ReadTxn,
  StateVector, Transact, Update,
};

use crate::model::{
  BOARD_SCHEMA_VERSION, BoardEdge, BoardNode, BoardSnapshot, BoardStroke, EdgeStyle, NodeStyle,
};
use std::collections::HashSet;

const BOARD_META: &str = "board_meta";
const BOARD_NODES: &str = "board_nodes";
const BOARD_EDGES: &str = "board_edges";
const BOARD_STROKES: &str = "board_strokes";

#[derive(Debug, thiserror::Error)]
pub enum BoardCrdtError {
  #[error("failed to decode yrs update: {0}")]
  Decode(String),
  #[error("failed to apply yrs update: {0}")]
  Apply(String),
}

pub struct BoardDoc {
  doc: Doc,
}

impl Default for BoardDoc {
  fn default() -> Self {
    Self::new(None)
  }
}

impl BoardDoc {
  pub fn new(client_id: Option<u64>) -> Self {
    let mut options = Options {
      offset_kind: OffsetKind::Utf16,
      ..Default::default()
    };
    if let Some(cid) = client_id {
      options.client_id = ClientID::new(cid & ((1u64 << 53) - 1));
    }
    Self {
      doc: Doc::with_options(options),
    }
  }

  pub fn from_snapshot(snap: &BoardSnapshot, client_id: Option<u64>) -> Self {
    let board = Self::new(client_id);
    board.replace_from_snapshot(snap);
    board
  }

  /// Write only changed fields, preserving the shared identity of existing node maps.
  pub fn replace_from_snapshot(&self, snap: &BoardSnapshot) {
    let meta = self.doc.get_or_insert_map(BOARD_META);
    let nodes = self.doc.get_or_insert_map(BOARD_NODES);
    let edges = self.doc.get_or_insert_map(BOARD_EDGES);
    let strokes = self.doc.get_or_insert_map(BOARD_STROKES);

    let mut txn = self.doc.transact_mut();
    meta.try_update(&mut txn, "version", snap.version as i64);
    meta.try_update(&mut txn, "title", snap.title.as_str());
    meta.try_update(&mut txn, "mode", snap.mode.as_str());

    retain_keys(&nodes, &mut txn, snap.nodes.iter().map(|n| n.id.as_str()));
    for n in &snap.nodes {
      let nm = match nodes.get(&txn, &n.id) {
        Some(Out::YMap(map)) => map,
        _ => nodes.insert(&mut txn, n.id.as_str(), MapPrelim::default()),
      };
      nm.try_update(&mut txn, "kind", n.kind.as_str());
      nm.try_update(&mut txn, "x", n.x);
      nm.try_update(&mut txn, "y", n.y);
      nm.try_update(&mut txn, "w", n.w);
      nm.try_update(&mut txn, "h", n.h);
      nm.try_update(&mut txn, "rot", n.rot);
      nm.try_update(&mut txn, "z", n.z as i64);
      nm.try_update(&mut txn, "rank", n.rank as i64);
      nm.try_update(&mut txn, "collapsed", n.collapsed);
      nm.try_update(&mut txn, "text", n.text.as_str());
      if let Some(pid) = &n.parent_id {
        nm.try_update(&mut txn, "parentId", pid.as_str());
      } else {
        nm.remove(&mut txn, "parentId");
      }
      if let Some(icon) = &n.icon {
        nm.try_update(&mut txn, "icon", icon.as_str());
      } else {
        nm.remove(&mut txn, "icon");
      }
      if let Ok(style_json) = serde_json::to_string(&n.style) {
        nm.try_update(&mut txn, "style", style_json);
      }
    }

    retain_keys(&edges, &mut txn, snap.edges.iter().map(|e| e.id.as_str()));
    for e in &snap.edges {
      if let Ok(json) = serde_json::to_string(e) {
        edges.try_update(&mut txn, e.id.as_str(), json);
      }
    }

    retain_keys(
      &strokes,
      &mut txn,
      snap.strokes.iter().map(|s| s.id.as_str()),
    );
    for s in &snap.strokes {
      if let Ok(json) = serde_json::to_string(s) {
        strokes.try_update(&mut txn, s.id.as_str(), json);
      }
    }
  }

  /// Field-level update of a node's position (does not overwrite concurrent text/style edits).
  pub fn move_node(&self, node_id: &str, x: f64, y: f64) {
    let nodes = self.doc.get_or_insert_map(BOARD_NODES);
    let mut txn = self.doc.transact_mut();
    if let Some(Out::YMap(map)) = nodes.get(&txn, node_id) {
      map.insert(&mut txn, "x", x);
      map.insert(&mut txn, "y", y);
    }
  }

  /// Field-level update of a node's text (does not overwrite concurrent position edits).
  pub fn set_node_text(&self, node_id: &str, text: &str) {
    let nodes = self.doc.get_or_insert_map(BOARD_NODES);
    let mut txn = self.doc.transact_mut();
    if let Some(Out::YMap(map)) = nodes.get(&txn, node_id) {
      map.insert(&mut txn, "text", text);
    }
  }

  pub fn encode_state_as_update(&self) -> Vec<u8> {
    let txn = self.doc.transact();
    txn.encode_state_as_update_v1(&StateVector::default())
  }

  pub fn apply_update(&self, bytes: &[u8]) -> Result<(), BoardCrdtError> {
    let run = || {
      let update = Update::decode_v1(bytes).map_err(|e| BoardCrdtError::Decode(e.to_string()))?;
      let mut txn = self.doc.transact_mut();
      txn
        .apply_update(update)
        .map_err(|e| BoardCrdtError::Apply(e.to_string()))
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
      std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).unwrap_or_else(|payload| {
        let msg = payload
          .downcast_ref::<&str>()
          .copied()
          .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
          .unwrap_or("yrs internal panic");
        Err(BoardCrdtError::Apply(format!(
          "yrs panicked while applying board update: {msg}"
        )))
      })
    }
    #[cfg(target_arch = "wasm32")]
    {
      run()
    }
  }

  pub fn to_snapshot(&self) -> BoardSnapshot {
    let txn = self.doc.transact();
    let meta = txn.get_map(BOARD_META);
    let title = meta
      .as_ref()
      .and_then(|m| read_str(&txn, m, "title"))
      .unwrap_or_else(|| "未命名画板".into());
    let mode = meta
      .as_ref()
      .and_then(|m| read_str(&txn, m, "mode"))
      .unwrap_or_else(|| "whiteboard".into());

    let mut nodes = Vec::new();
    if let Some(nmap) = txn.get_map(BOARD_NODES) {
      for (id, val) in nmap.iter(&txn) {
        if let Out::YMap(m) = val {
          let style = read_str(&txn, &m, "style")
            .and_then(|s| serde_json::from_str::<NodeStyle>(&s).ok())
            .unwrap_or_default();
          nodes.push(BoardNode {
            id: id.to_string(),
            kind: read_str(&txn, &m, "kind").unwrap_or_else(|| "rounded".into()),
            x: read_f64(&txn, &m, "x").unwrap_or(0.0),
            y: read_f64(&txn, &m, "y").unwrap_or(0.0),
            w: read_f64(&txn, &m, "w").unwrap_or(140.0),
            h: read_f64(&txn, &m, "h").unwrap_or(52.0),
            rot: read_f64(&txn, &m, "rot").unwrap_or(0.0),
            z: read_i64(&txn, &m, "z").unwrap_or(1) as i32,
            parent_id: read_str(&txn, &m, "parentId"),
            rank: read_i64(&txn, &m, "rank").unwrap_or(0) as i32,
            collapsed: read_bool(&txn, &m, "collapsed").unwrap_or(false),
            text: read_str(&txn, &m, "text").unwrap_or_default(),
            icon: read_str(&txn, &m, "icon"),
            style,
          });
        }
      }
    }
    nodes.sort_by(|a, b| a.z.cmp(&b.z).then_with(|| a.id.cmp(&b.id)));

    let mut edges = Vec::new();
    if let Some(emap) = txn.get_map(BOARD_EDGES) {
      for (_, val) in emap.iter(&txn) {
        if let Out::Any(Any::String(s)) = val
          && let Ok(mut e) = serde_json::from_str::<BoardEdge>(&s)
        {
          if e.style.stroke.is_empty() {
            e.style = EdgeStyle::default();
          }
          edges.push(e);
        }
      }
    }
    edges.sort_by(|a, b| a.id.cmp(&b.id));

    let mut strokes = Vec::new();
    if let Some(smap) = txn.get_map(BOARD_STROKES) {
      for (_, val) in smap.iter(&txn) {
        if let Out::Any(Any::String(s)) = val
          && let Ok(st) = serde_json::from_str::<BoardStroke>(&s)
        {
          strokes.push(st);
        }
      }
    }
    strokes.sort_by(|a, b| a.id.cmp(&b.id));

    BoardSnapshot {
      version: BOARD_SCHEMA_VERSION,
      title,
      mode,
      nodes,
      edges,
      strokes,
    }
  }

  /// The workspace endpoint exchanges complete, initialized boards. A partial
  /// update with unresolved dependencies cannot serve as its durable base.
  pub fn validate_shared_state(&self) -> Result<(), BoardCrdtError> {
    let txn = self.doc.transact();
    if txn.store().pending_update().is_some() || txn.store().pending_ds().is_some() {
      return Err(BoardCrdtError::Apply("incomplete board state".into()));
    }
    if txn
      .root_refs()
      .any(|(key, _)| !matches!(key, BOARD_META | BOARD_NODES | BOARD_EDGES | BOARD_STROKES))
    {
      return Err(BoardCrdtError::Apply("unknown board root".into()));
    }
    let metadata = txn.get_map(BOARD_META);
    if !metadata.is_some_and(|m| {
      read_i64(&txn, &m, "version") == Some(i64::from(BOARD_SCHEMA_VERSION))
        && read_str(&txn, &m, "title").is_some()
        && read_str(&txn, &m, "mode").is_some()
    }) {
      return Err(BoardCrdtError::Apply("invalid board metadata".into()));
    }
    Ok(())
  }
}

fn retain_keys<'a>(
  map: &MapRef,
  txn: &mut yrs::TransactionMut<'_>,
  keys: impl Iterator<Item = &'a str>,
) {
  let keep: HashSet<_> = keys.collect();
  let removed: Vec<_> = map
    .keys(txn)
    .filter(|k| !keep.contains(*k))
    .map(str::to_owned)
    .collect();
  for key in removed {
    map.remove(txn, &key);
  }
}

fn read_str<T: ReadTxn>(txn: &T, m: &MapRef, key: &str) -> Option<String> {
  match m.get(txn, key)? {
    Out::Any(Any::String(s)) => Some(s.to_string()),
    _ => None,
  }
}

fn read_f64<T: ReadTxn>(txn: &T, m: &MapRef, key: &str) -> Option<f64> {
  match m.get(txn, key)? {
    Out::Any(Any::Number(Number::Float(f))) => Some(f),
    Out::Any(Any::Number(Number::Int(i))) => Some(i as f64),
    _ => None,
  }
}

fn read_i64<T: ReadTxn>(txn: &T, m: &MapRef, key: &str) -> Option<i64> {
  match m.get(txn, key)? {
    Out::Any(Any::Number(Number::Int(i))) => Some(i),
    Out::Any(Any::Number(Number::Float(f))) => Some(f as i64),
    _ => None,
  }
}

fn read_bool<T: ReadTxn>(txn: &T, m: &MapRef, key: &str) -> Option<bool> {
  match m.get(txn, key)? {
    Out::Any(Any::Bool(b)) => Some(b),
    _ => None,
  }
}
