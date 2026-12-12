//! Sans-I/O end-to-end encrypted (`e2ee_v1`) WebSocket sync engine and client
//! compaction state machine (RFC §4 & §5).
//!
//! Zero network or UI dependencies; runs identically on desktop and `wasm32`.
//! Every CRDT update and compacted snapshot is authenticated-encrypted locally
//! with `K_doc = HKDF(WMK, ws_id, doc_id, key_epoch)` before leaving memory.

use std::collections::BTreeSet;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use mica_core::MicaDoc;
use mica_crypto::WorkspaceMasterKey;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::protocol::SyncPhase;

/// Tuning thresholds for client-side encrypted snapshot compaction (RFC §5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct E2eeCompactionConfig {
  pub min_updates: usize,
  pub min_bytes: usize,
  pub cooldown_ms: u64,
  pub jitter_ms: u64,
}

impl Default for E2eeCompactionConfig {
  fn default() -> Self {
    Self {
      min_updates: 128,
      min_bytes: 1024 * 1024,
      cooldown_ms: 60_000,
      jitter_ms: 2_500,
    }
  }
}

/// Client compaction state machine (RFC §5.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum E2eeCompactionState {
  Idle,
  Scheduled {
    run_at_ms: u64,
  },
  InFlight {
    expected_snapshot_gen: i64,
    compacted_up_to_rid: i64,
  },
  Cooldown {
    until_ms: u64,
  },
  /// Safety halt: any decryption error permanently disables compaction for this
  /// session so a partial view can NEVER overwrite the server snapshot.
  Halted {
    reason: String,
  },
}

#[derive(Debug, Clone)]
struct PendingE2eeOp {
  client_op_id: Uuid,
  yrs_update: Vec<u8>,
  added_file_ids: Vec<Uuid>,
  in_flight: bool,
}

/// Outbound effects emitted by [`E2eeSyncEngine`] for the transport/UI host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum E2eeSyncEffect {
  SendFrame(String),
  DocumentChanged,
  /// Encrypted full-state envelope ready to persist in local `store.db`
  /// (ciphertext-only on disk).
  PersistLocalCiphertext {
    doc_id: Uuid,
    envelope: Vec<u8>,
  },
  CompactionHalted {
    reason: String,
  },
  StatusChanged(SyncPhase),
}

/// Build an `e2ee.pull` WS text frame.
pub fn frame_e2ee_pull(id: Option<&str>, after_rid: Option<i64>) -> String {
  json!({
    "id": id,
    "type": "e2ee.pull",
    "payload": {
      "after_rid": after_rid,
    }
  })
  .to_string()
}

/// Build an `e2ee.push` WS text frame.
pub fn frame_e2ee_push(
  id: Option<&str>,
  client_op_id: Uuid,
  key_epoch: u32,
  ciphertext_b64: &str,
  added_file_ids: &[Uuid],
) -> String {
  json!({
    "id": id,
    "type": "e2ee.push",
    "payload": {
      "client_op_id": client_op_id,
      "key_epoch": key_epoch,
      "ciphertext": ciphertext_b64,
      "added_file_ids": added_file_ids,
    }
  })
  .to_string()
}

/// Build an `e2ee.compact` WS text frame.
pub fn frame_e2ee_compact(
  id: Option<&str>,
  key_epoch: u32,
  expected_snapshot_gen: i64,
  compacted_up_to_rid: i64,
  ciphertext_b64: &str,
  referenced_file_ids: &[Uuid],
) -> String {
  json!({
    "id": id,
    "type": "e2ee.compact",
    "payload": {
      "key_epoch": key_epoch,
      "expected_snapshot_gen": expected_snapshot_gen,
      "compacted_up_to_rid": compacted_up_to_rid,
      "ciphertext": ciphertext_b64,
      "referenced_file_ids": referenced_file_ids,
    }
  })
  .to_string()
}

/// Extract every unique `file_id` UUID currently referenced by any block in `doc`.
pub fn extract_doc_file_ids(doc: &MicaDoc) -> Vec<Uuid> {
  let mut set = BTreeSet::new();
  for block in doc.to_blocks() {
    if let Some(raw) = block.data.get("file_id").and_then(|v| v.as_str())
      && let Ok(id) = Uuid::parse_str(raw)
    {
      set.insert(id);
    }
  }
  set.into_iter().collect()
}

/// Sans-I/O E2EE sync engine for a single open document.
pub struct E2eeSyncEngine {
  ws_id: Uuid,
  doc_id: Uuid,
  key_epoch: u32,
  wmk: WorkspaceMasterKey,
  doc: MicaDoc,
  connected: bool,
  bootstrapped: bool,
  last_rid: i64,
  snapshot_gen: i64,
  updates_since_snapshot: usize,
  bytes_since_snapshot: usize,
  pending: Vec<PendingE2eeOp>,
  compaction: E2eeCompactionState,
  config: E2eeCompactionConfig,
  next_frame_seq: u64,
}

impl E2eeSyncEngine {
  pub fn new(
    ws_id: Uuid,
    doc_id: Uuid,
    key_epoch: u32,
    wmk: WorkspaceMasterKey,
    initial_doc: MicaDoc,
    config: E2eeCompactionConfig,
  ) -> Self {
    Self {
      ws_id,
      doc_id,
      key_epoch,
      wmk,
      doc: initial_doc,
      connected: false,
      bootstrapped: false,
      last_rid: 0,
      snapshot_gen: 0,
      updates_since_snapshot: 0,
      bytes_since_snapshot: 0,
      pending: Vec::new(),
      compaction: E2eeCompactionState::Idle,
      config,
      next_frame_seq: 1,
    }
  }

  pub fn doc(&self) -> &MicaDoc {
    &self.doc
  }

  pub fn doc_mut(&mut self) -> &mut MicaDoc {
    &mut self.doc
  }

  pub fn last_rid(&self) -> i64 {
    self.last_rid
  }

  pub fn snapshot_gen(&self) -> i64 {
    self.snapshot_gen
  }

  pub fn compaction_state(&self) -> &E2eeCompactionState {
    &self.compaction
  }

  pub fn pending_count(&self) -> usize {
    self.pending.len()
  }

  fn alloc_frame_id(&mut self, prefix: &str) -> String {
    let seq = self.next_frame_seq;
    self.next_frame_seq += 1;
    format!("{prefix}-{seq}")
  }

  /// Encrypt the current full `MicaDoc` state for ciphertext-only local persistence.
  ///
  /// Uses `(base_rid = 0, snapshot_gen = 0)` AAD to match `E2eeVaultBridge::load_doc_decrypted`.
  pub fn seal_local_ciphertext(&self) -> Result<Vec<u8>, String> {
    let state = self.doc.encode_state();
    self
      .wmk
      .encrypt_doc_snapshot(self.ws_id, self.doc_id, self.key_epoch, 0, 0, &state)
      .map_err(|e| e.to_string())
  }

  /// Notify the engine that the WS transport opened.
  pub fn on_connected(&mut self) -> Vec<E2eeSyncEffect> {
    self.connected = true;
    for op in &mut self.pending {
      op.in_flight = false;
    }
    let after = if self.bootstrapped {
      Some(self.last_rid)
    } else {
      None
    };
    let id = self.alloc_frame_id("pull");
    vec![
      E2eeSyncEffect::StatusChanged(SyncPhase::Syncing),
      E2eeSyncEffect::SendFrame(frame_e2ee_pull(Some(&id), after)),
    ]
  }

  /// Notify the engine that the WS transport disconnected.
  pub fn on_disconnected(&mut self) -> Vec<E2eeSyncEffect> {
    self.connected = false;
    for op in &mut self.pending {
      op.in_flight = false;
    }
    if matches!(self.compaction, E2eeCompactionState::InFlight { .. }) {
      self.compaction = E2eeCompactionState::Idle;
    }
    vec![E2eeSyncEffect::StatusChanged(SyncPhase::Offline)]
  }

  /// Queue a local Yrs delta produced by the editor (already applied to `doc` or
  /// applied here via `apply_locally = true`).
  pub fn push_local_update(
    &mut self,
    yrs_update: Vec<u8>,
    added_file_ids: Vec<Uuid>,
    apply_locally: bool,
  ) -> Result<Vec<E2eeSyncEffect>, String> {
    if apply_locally && !yrs_update.is_empty() {
      self
        .doc
        .apply_update(&yrs_update)
        .map_err(|e| e.to_string())?;
    }
    let op = PendingE2eeOp {
      client_op_id: Uuid::new_v4(),
      yrs_update,
      added_file_ids,
      in_flight: false,
    };
    self.pending.push(op);

    let mut effects = Vec::new();
    if let Ok(env) = self.seal_local_ciphertext() {
      effects.push(E2eeSyncEffect::PersistLocalCiphertext {
        doc_id: self.doc_id,
        envelope: env,
      });
    }
    if self.connected && self.bootstrapped {
      self.flush_pending(&mut effects)?;
    }
    Ok(effects)
  }

  fn flush_pending(&mut self, effects: &mut Vec<E2eeSyncEffect>) -> Result<(), String> {
    for idx in 0..self.pending.len() {
      if self.pending[idx].in_flight {
        continue;
      }
      let op_id = self.pending[idx].client_op_id;
      let env = self
        .wmk
        .encrypt_doc_update(
          self.ws_id,
          self.doc_id,
          self.key_epoch,
          op_id,
          &self.pending[idx].yrs_update,
        )
        .map_err(|e| e.to_string())?;
      let b64 = STANDARD.encode(&env);
      let frame_id = self.alloc_frame_id("push");
      let frame = frame_e2ee_push(
        Some(&frame_id),
        op_id,
        self.key_epoch,
        &b64,
        &self.pending[idx].added_file_ids,
      );
      self.pending[idx].in_flight = true;
      effects.push(E2eeSyncEffect::SendFrame(frame));
    }
    Ok(())
  }

  fn maybe_schedule_compaction(&mut self, now_ms: u64) {
    if !self.connected || !self.bootstrapped {
      return;
    }
    match &self.compaction {
      E2eeCompactionState::Idle => {}
      E2eeCompactionState::Cooldown { until_ms } if now_ms >= *until_ms => {
        self.compaction = E2eeCompactionState::Idle;
      }
      _ => return,
    }
    if self.updates_since_snapshot >= self.config.min_updates
      || self.bytes_since_snapshot >= self.config.min_bytes
    {
      self.compaction = E2eeCompactionState::Scheduled {
        run_at_ms: now_ms.saturating_add(self.config.jitter_ms),
      };
    }
  }

  fn halt_compaction(&mut self, reason: String, effects: &mut Vec<E2eeSyncEffect>) {
    self.compaction = E2eeCompactionState::Halted {
      reason: reason.clone(),
    };
    effects.push(E2eeSyncEffect::CompactionHalted { reason });
  }

  /// Process an inbound JSON text frame from the `e2ee.*` WebSocket channel.
  pub fn on_server_frame(
    &mut self,
    text: &str,
    now_ms: u64,
  ) -> Result<Vec<E2eeSyncEffect>, String> {
    let val: Value = serde_json::from_str(text).map_err(|e| format!("invalid json: {e}"))?;
    let kind = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
    let mut effects = Vec::new();

    match kind {
      "e2ee.hello" => {
        if let Some(ep) = val.get("key_epoch").and_then(|v| v.as_u64()) {
          self.key_epoch = ep as u32;
        }
      }
      "e2ee.snapshot" => {
        let epoch = val
          .get("key_epoch")
          .and_then(|v| v.as_u64())
          .ok_or("missing key_epoch")? as u32;
        let base_rid = val
          .get("base_rid")
          .and_then(|v| v.as_i64())
          .ok_or("missing base_rid")?;
        let snap_gen = val
          .get("snapshot_gen")
          .and_then(|v| v.as_i64())
          .ok_or("missing snapshot_gen")?;
        let ct_b64 = val
          .get("ciphertext")
          .and_then(|v| v.as_str())
          .ok_or("missing ciphertext")?;
        let ct = STANDARD
          .decode(ct_b64)
          .map_err(|e| format!("bad snapshot base64: {e}"))?;
        match self
          .wmk
          .decrypt_doc_snapshot(self.ws_id, self.doc_id, epoch, base_rid, snap_gen, &ct)
        {
          Ok(plain) => {
            if !plain.is_empty() {
              self.doc.apply_update(&plain).map_err(|e| e.to_string())?;
            }
            self.snapshot_gen = snap_gen;
            self.last_rid = self.last_rid.max(base_rid);
            self.updates_since_snapshot = 0;
            self.bytes_since_snapshot = 0;
            effects.push(E2eeSyncEffect::DocumentChanged);
            if let Ok(env) = self.seal_local_ciphertext() {
              effects.push(E2eeSyncEffect::PersistLocalCiphertext {
                doc_id: self.doc_id,
                envelope: env,
              });
            }
          }
          Err(err) => {
            self.halt_compaction(format!("snapshot decryption failed: {err}"), &mut effects);
            return Ok(effects);
          }
        }
      }
      "e2ee.batch" => {
        let updates = val
          .get("updates")
          .and_then(|v| v.as_array())
          .cloned()
          .unwrap_or_default();
        let mut applied_any = false;
        for u in updates {
          let rid = u.get("rid").and_then(|v| v.as_i64()).unwrap_or(0);
          let epoch = u
            .get("key_epoch")
            .and_then(|v| v.as_u64())
            .unwrap_or(self.key_epoch as u64) as u32;
          let op_id = u
            .get("client_op_id")
            .and_then(|v| v.as_str())
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or("missing client_op_id in e2ee.batch")?;
          let ct_b64 = u
            .get("ciphertext")
            .and_then(|v| v.as_str())
            .ok_or("missing ciphertext in e2ee.batch")?;
          let ct = STANDARD
            .decode(ct_b64)
            .map_err(|e| format!("bad update base64: {e}"))?;
          match self
            .wmk
            .decrypt_doc_update(self.ws_id, self.doc_id, epoch, op_id, &ct)
          {
            Ok(plain) => {
              if !plain.is_empty() {
                self.doc.apply_update(&plain).map_err(|e| e.to_string())?;
              }
              self.last_rid = self.last_rid.max(rid);
              self.updates_since_snapshot += 1;
              self.bytes_since_snapshot += ct.len();
              applied_any = true;
            }
            Err(err) => {
              self.halt_compaction(
                format!("update rid={rid} decryption failed: {err}"),
                &mut effects,
              );
              return Ok(effects);
            }
          }
        }
        if let Some(latest) = val.get("latest_rid").and_then(|v| v.as_i64()) {
          self.last_rid = self.last_rid.max(latest);
        }
        if applied_any {
          effects.push(E2eeSyncEffect::DocumentChanged);
          if let Ok(env) = self.seal_local_ciphertext() {
            effects.push(E2eeSyncEffect::PersistLocalCiphertext {
              doc_id: self.doc_id,
              envelope: env,
            });
          }
        }
        let has_more = val
          .get("has_more")
          .and_then(|v| v.as_bool())
          .unwrap_or(false);
        if has_more {
          let id = self.alloc_frame_id("pull");
          effects.push(E2eeSyncEffect::SendFrame(frame_e2ee_pull(
            Some(&id),
            Some(self.last_rid),
          )));
        } else {
          self.bootstrapped = true;
          self.flush_pending(&mut effects)?;
          self.maybe_schedule_compaction(now_ms);
          effects.push(E2eeSyncEffect::StatusChanged(SyncPhase::Synced));
        }
      }
      "e2ee.update" => {
        let rid = val.get("rid").and_then(|v| v.as_i64()).unwrap_or(0);
        let epoch = val
          .get("key_epoch")
          .and_then(|v| v.as_u64())
          .unwrap_or(self.key_epoch as u64) as u32;
        let op_id = val
          .get("client_op_id")
          .and_then(|v| v.as_str())
          .and_then(|s| Uuid::parse_str(s).ok())
          .ok_or("missing client_op_id in e2ee.update")?;
        let ct_b64 = val
          .get("ciphertext")
          .and_then(|v| v.as_str())
          .ok_or("missing ciphertext in e2ee.update")?;
        let ct = STANDARD
          .decode(ct_b64)
          .map_err(|e| format!("bad update base64: {e}"))?;
        match self
          .wmk
          .decrypt_doc_update(self.ws_id, self.doc_id, epoch, op_id, &ct)
        {
          Ok(plain) => {
            if !plain.is_empty() {
              self.doc.apply_update(&plain).map_err(|e| e.to_string())?;
            }
            self.last_rid = self.last_rid.max(rid);
            self.updates_since_snapshot += 1;
            self.bytes_since_snapshot += ct.len();
            effects.push(E2eeSyncEffect::DocumentChanged);
            if let Ok(env) = self.seal_local_ciphertext() {
              effects.push(E2eeSyncEffect::PersistLocalCiphertext {
                doc_id: self.doc_id,
                envelope: env,
              });
            }
            self.maybe_schedule_compaction(now_ms);
          }
          Err(err) => {
            self.halt_compaction(
              format!("live update rid={rid} decryption failed: {err}"),
              &mut effects,
            );
          }
        }
      }
      "e2ee.ack" => {
        if let Some(op_id) = val
          .get("client_op_id")
          .and_then(|v| v.as_str())
          .and_then(|s| Uuid::parse_str(s).ok())
        {
          self.pending.retain(|op| op.client_op_id != op_id);
        }
        if let Some(rid) = val.get("rid").and_then(|v| v.as_i64()) {
          self.last_rid = self.last_rid.max(rid);
          self.updates_since_snapshot += 1;
        }
        self.maybe_schedule_compaction(now_ms);
        if self.pending.is_empty() {
          effects.push(E2eeSyncEffect::StatusChanged(SyncPhase::Synced));
        }
      }
      "e2ee.compact_ack" => {
        if let Some(snap_gen) = val.get("snapshot_gen").and_then(|v| v.as_i64()) {
          self.snapshot_gen = snap_gen;
        }
        if let Some(base_rid) = val.get("base_rid").and_then(|v| v.as_i64()) {
          self.last_rid = self.last_rid.max(base_rid);
        }
        self.updates_since_snapshot = 0;
        self.bytes_since_snapshot = 0;
        self.compaction = E2eeCompactionState::Cooldown {
          until_ms: now_ms.saturating_add(self.config.cooldown_ms),
        };
      }
      "e2ee.compact_conflict" => {
        if let Some(snap_gen) = val.get("current_snapshot_gen").and_then(|v| v.as_i64()) {
          self.snapshot_gen = snap_gen;
        }
        self.compaction = E2eeCompactionState::Cooldown {
          until_ms: now_ms.saturating_add(self.config.cooldown_ms),
        };
        let id = self.alloc_frame_id("pull");
        effects.push(E2eeSyncEffect::SendFrame(frame_e2ee_pull(
          Some(&id),
          Some(self.last_rid),
        )));
      }
      "e2ee.resync_required" => {
        let id = self.alloc_frame_id("pull");
        effects.push(E2eeSyncEffect::SendFrame(frame_e2ee_pull(
          Some(&id),
          Some(self.last_rid),
        )));
      }
      _ => {}
    }

    Ok(effects)
  }

  /// Periodic timer hook to fire a scheduled compaction once its jitter elapses.
  pub fn tick_compaction(&mut self, now_ms: u64) -> Result<Vec<E2eeSyncEffect>, String> {
    let run_at = match self.compaction {
      E2eeCompactionState::Scheduled { run_at_ms } => run_at_ms,
      E2eeCompactionState::Cooldown { until_ms } if now_ms >= until_ms => {
        self.compaction = E2eeCompactionState::Idle;
        return Ok(Vec::new());
      }
      _ => return Ok(Vec::new()),
    };
    if !self.connected || !self.bootstrapped || !self.pending.is_empty() || now_ms < run_at {
      return Ok(Vec::new());
    }

    let expected_gen = self.snapshot_gen;
    let next_gen = expected_gen + 1;
    let compacted_up_to_rid = self.last_rid;
    let state = self.doc.encode_state();
    let referenced_file_ids = extract_doc_file_ids(&self.doc);
    let env = self
      .wmk
      .encrypt_doc_snapshot(
        self.ws_id,
        self.doc_id,
        self.key_epoch,
        compacted_up_to_rid,
        next_gen,
        &state,
      )
      .map_err(|e| e.to_string())?;
    let b64 = STANDARD.encode(&env);
    let frame_id = self.alloc_frame_id("compact");
    let frame = frame_e2ee_compact(
      Some(&frame_id),
      self.key_epoch,
      expected_gen,
      compacted_up_to_rid,
      &b64,
      &referenced_file_ids,
    );
    self.compaction = E2eeCompactionState::InFlight {
      expected_snapshot_gen: expected_gen,
      compacted_up_to_rid,
    };
    Ok(vec![E2eeSyncEffect::SendFrame(frame)])
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::collections::BTreeMap;

  /// In-memory mock E2EE server exercising the exact `e2ee.*` wire protocol
  /// (idempotent `client_op_id`, CAS compaction, trailing updates after compact).
  struct MockE2eeServer {
    snapshot: Option<(i32, i64, i64, String)>, // (epoch, base_rid, gen, ct_b64)
    updates: BTreeMap<i64, (i32, Uuid, String)>, // rid -> (epoch, op_id, ct_b64)
    seen_ops: BTreeMap<Uuid, i64>,
    file_refs: BTreeMap<Uuid, i64>, // file_id -> declared_at_rid
    next_rid: i64,
  }

  impl MockE2eeServer {
    fn new() -> Self {
      Self {
        snapshot: None,
        updates: BTreeMap::new(),
        seen_ops: BTreeMap::new(),
        file_refs: BTreeMap::new(),
        next_rid: 1,
      }
    }

    fn handle(&mut self, frame: &str) -> (Vec<String>, Option<String>) {
      let val: Value = serde_json::from_str(frame).unwrap();
      let kind = val["type"].as_str().unwrap();
      let payload = &val["payload"];
      match kind {
        "e2ee.pull" => {
          let after_rid = payload["after_rid"].as_i64();
          let mut out = Vec::new();
          let mut cursor = after_rid.unwrap_or(0);
          if let Some((ep, base_rid, snap_gen, ref ct)) = self.snapshot
            && (after_rid.is_none() || cursor < base_rid)
          {
            out.push(
              json!({
                "type": "e2ee.snapshot",
                "key_epoch": ep,
                "base_rid": base_rid,
                "snapshot_gen": snap_gen,
                "ciphertext": ct,
              })
              .to_string(),
            );
            cursor = base_rid;
          }
          let items: Vec<Value> = self
            .updates
            .range((cursor + 1)..)
            .map(|(rid, (ep, op_id, ct))| {
              json!({
                "rid": rid,
                "key_epoch": ep,
                "client_op_id": op_id,
                "ciphertext": ct,
              })
            })
            .collect();
          let latest = items
            .last()
            .and_then(|v| v["rid"].as_i64())
            .unwrap_or(cursor);
          out.push(
            json!({
              "type": "e2ee.batch",
              "updates": items,
              "latest_rid": latest,
              "has_more": false,
            })
            .to_string(),
          );
          (out, None)
        }
        "e2ee.push" => {
          let op_id = Uuid::parse_str(payload["client_op_id"].as_str().unwrap()).unwrap();
          let ep = payload["key_epoch"].as_i64().unwrap() as i32;
          let ct = payload["ciphertext"].as_str().unwrap().to_string();
          let (rid, is_new) = if let Some(&existing) = self.seen_ops.get(&op_id) {
            (existing, false)
          } else {
            let r = self.next_rid;
            self.next_rid += 1;
            self.seen_ops.insert(op_id, r);
            self.updates.insert(r, (ep, op_id, ct.clone()));
            if let Some(arr) = payload["added_file_ids"].as_array() {
              for v in arr {
                if let Some(fid) = v.as_str().and_then(|s| Uuid::parse_str(s).ok()) {
                  self.file_refs.insert(fid, r);
                }
              }
            }
            (r, true)
          };
          let ack = json!({
            "type": "e2ee.ack",
            "client_op_id": op_id,
            "rid": rid,
          })
          .to_string();
          let bcast = is_new.then(|| {
            json!({
              "type": "e2ee.update",
              "rid": rid,
              "key_epoch": ep,
              "client_op_id": op_id,
              "ciphertext": ct,
            })
            .to_string()
          });
          (vec![ack], bcast)
        }
        "e2ee.compact" => {
          let expected = payload["expected_snapshot_gen"].as_i64().unwrap();
          let up_to = payload["compacted_up_to_rid"].as_i64().unwrap();
          let cur_gen = self.snapshot.as_ref().map(|s| s.2).unwrap_or(0);
          if cur_gen != expected {
            return (
              vec![
                json!({
                  "type": "e2ee.compact_conflict",
                  "current_snapshot_gen": cur_gen,
                  "current_base_rid": self.snapshot.as_ref().map(|s| s.1).unwrap_or(0),
                })
                .to_string(),
              ],
              None,
            );
          }
          let next_gen = cur_gen + 1;
          let ep = payload["key_epoch"].as_i64().unwrap() as i32;
          let ct = payload["ciphertext"].as_str().unwrap().to_string();
          let refs: BTreeSet<Uuid> = payload["referenced_file_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().and_then(|s| Uuid::parse_str(s).ok()))
            .collect();
          self.snapshot = Some((ep, up_to, next_gen, ct));
          self.updates.retain(|&rid, _| rid > up_to);
          // RFC §6.2: preserve concurrent refs where declared_at_rid > compacted_up_to_rid!
          self
            .file_refs
            .retain(|fid, &mut decl_rid| decl_rid > up_to || refs.contains(fid));
          for fid in refs {
            self.file_refs.entry(fid).or_insert(up_to);
          }
          (
            vec![
              json!({
                "type": "e2ee.compact_ack",
                "snapshot_gen": next_gen,
                "base_rid": up_to,
              })
              .to_string(),
            ],
            None,
          )
        }
        other => panic!("unexpected frame {other}"),
      }
    }
  }

  fn mk_doc_with_para(
    root: &str,
    bid: &str,
    text: &str,
    file_id: Option<Uuid>,
  ) -> (MicaDoc, Vec<u8>) {
    let mut data = serde_json::Map::new();
    if let Some(fid) = file_id {
      data.insert("file_id".into(), Value::String(fid.to_string()));
    }
    let blocks = vec![
      mica_core::Block {
        id: root.into(),
        kind: "page".into(),
        text: String::new(),
        data: Value::Object(serde_json::Map::new()),
        children: vec![bid.into()],
      },
      mica_core::Block {
        id: bid.into(),
        kind: "paragraph".into(),
        text: text.into(),
        data: Value::Object(data),
        children: vec![],
      },
    ];
    let doc = MicaDoc::from_blocks(root, &blocks);
    let u = doc.encode_state();
    (doc, u)
  }

  #[test]
  fn two_clients_converge_across_concurrent_compaction_and_third_client_bootstraps() {
    let ws_id = Uuid::new_v4();
    let doc_id = Uuid::new_v4();
    let wmk = WorkspaceMasterKey::generate();
    let file_a = Uuid::new_v4();
    let file_b = Uuid::new_v4();
    let mut server = MockE2eeServer::new();

    let compact_cfg = E2eeCompactionConfig {
      min_updates: 1,
      min_bytes: 1,
      cooldown_ms: 5_000,
      jitter_ms: 100,
    };

    let mut dev_a = E2eeSyncEngine::new(
      ws_id,
      doc_id,
      1,
      WorkspaceMasterKey::from_bytes(*wmk.as_bytes()),
      MicaDoc::from_update(&[0, 0]).unwrap(),
      compact_cfg,
    );
    let mut dev_b = E2eeSyncEngine::new(
      ws_id,
      doc_id,
      1,
      WorkspaceMasterKey::from_bytes(*wmk.as_bytes()),
      MicaDoc::from_update(&[0, 0]).unwrap(),
      compact_cfg,
    );

    // Connect both A and B (empty bootstrap).
    for dev in [&mut dev_a, &mut dev_b] {
      for eff in dev.on_connected() {
        if let E2eeSyncEffect::SendFrame(f) = eff {
          let (replies, _) = server.handle(&f);
          for r in replies {
            dev.on_server_frame(&r, 1000).unwrap();
          }
        }
      }
    }

    // Device A writes paragraph with file_a -> server assigns rid=1.
    let (_d, u_a) = mk_doc_with_para("root_1", "blk_a", "from device A", Some(file_a));
    let effs_a = dev_a.push_local_update(u_a, vec![file_a], true).unwrap();
    for eff in effs_a {
      if let E2eeSyncEffect::SendFrame(f) = eff {
        let (replies, bcast) = server.handle(&f);
        for r in replies {
          dev_a.on_server_frame(&r, 1000).unwrap();
        }
        if let Some(b) = bcast {
          dev_b.on_server_frame(&b, 1000).unwrap();
        }
      }
    }
    assert_eq!(dev_a.last_rid(), 1);
    assert_eq!(dev_b.last_rid(), 1);

    // Device A schedules compaction at t=1100; BEFORE A's compact lands,
    // Device B pushes a concurrent update with file_b -> rid=2!
    let effs_compact = dev_a.tick_compaction(1200).unwrap();
    let compact_frame = effs_compact
      .iter()
      .find_map(|e| match e {
        E2eeSyncEffect::SendFrame(f) => Some(f.clone()),
        _ => None,
      })
      .expect("A should emit e2ee.compact");

    // B appends block_b with file_b BEFORE server processes A's compact!
    let sv_before = dev_b.doc().state_vector();
    let mut b_data = serde_json::Map::new();
    b_data.insert("file_id".into(), Value::String(file_b.to_string()));
    dev_b.doc_mut().insert_block(
      "root_1",
      1,
      &mica_core::Block {
        id: "blk_b".into(),
        kind: "image".into(),
        text: String::new(),
        data: Value::Object(b_data),
        children: vec![],
      },
    );
    let u_b = dev_b.doc().encode_diff(&sv_before).unwrap();
    let effs_b = dev_b.push_local_update(u_b, vec![file_b], false).unwrap();
    let mut bcast_b = None;
    for eff in effs_b {
      if let E2eeSyncEffect::SendFrame(f) = eff {
        let (replies, bcast) = server.handle(&f);
        for r in replies {
          dev_b.on_server_frame(&r, 1200).unwrap();
        }
        bcast_b = bcast;
      }
    }
    assert_eq!(dev_b.last_rid(), 2);

    // Now server executes A's compact (compacted_up_to_rid = 1):
    // rid=1 is pruned, rid=2 survives, AND file_b (declared_at_rid=2 > 1) MUST survive!
    let (compact_replies, _) = server.handle(&compact_frame);
    for r in compact_replies {
      dev_a.on_server_frame(&r, 1250).unwrap();
    }
    assert!(server.file_refs.contains_key(&file_a));
    assert!(
      server.file_refs.contains_key(&file_b),
      "concurrent file_b pushed at rid=2 must NOT be dropped by A's compact at rid=1"
    );
    assert!(server.updates.contains_key(&2));
    assert!(!server.updates.contains_key(&1));

    // Deliver B's broadcast to A.
    dev_a.on_server_frame(&bcast_b.unwrap(), 1300).unwrap();

    // Fresh Device C connects from scratch: receives snapshot(rid=1, gen=1) + update(rid=2).
    let mut dev_c = E2eeSyncEngine::new(
      ws_id,
      doc_id,
      1,
      WorkspaceMasterKey::from_bytes(*wmk.as_bytes()),
      MicaDoc::from_update(&[0, 0]).unwrap(),
      compact_cfg,
    );
    for eff in dev_c.on_connected() {
      if let E2eeSyncEffect::SendFrame(f) = eff {
        let (replies, _) = server.handle(&f);
        for r in replies {
          dev_c.on_server_frame(&r, 1400).unwrap();
        }
      }
    }

    assert_eq!(dev_a.doc().to_blocks(), dev_b.doc().to_blocks());
    assert_eq!(dev_a.doc().to_blocks(), dev_c.doc().to_blocks());
    assert_eq!(extract_doc_file_ids(dev_c.doc()).len(), 2);
  }

  #[test]
  fn tampered_update_halts_compaction_permanently() {
    let ws_id = Uuid::new_v4();
    let doc_id = Uuid::new_v4();
    let wmk = WorkspaceMasterKey::generate();
    let mut eng = E2eeSyncEngine::new(
      ws_id,
      doc_id,
      1,
      wmk,
      MicaDoc::from_update(&[0, 0]).unwrap(),
      E2eeCompactionConfig {
        min_updates: 1,
        min_bytes: 1,
        ..Default::default()
      },
    );
    let _ = eng.on_connected();
    let bad_frame = json!({
      "type": "e2ee.update",
      "rid": 1,
      "key_epoch": 1,
      "client_op_id": Uuid::new_v4(),
      "ciphertext": STANDARD.encode(b"MCE1\x01\x00\x00\x00\x01corrupted-ciphertext-bytes-000000000000000000000000000000000000"),
    })
    .to_string();
    let effs = eng.on_server_frame(&bad_frame, 1000).unwrap();
    assert!(
      effs
        .iter()
        .any(|e| matches!(e, E2eeSyncEffect::CompactionHalted { .. }))
    );
    assert!(matches!(
      eng.compaction_state(),
      E2eeCompactionState::Halted { .. }
    ));
    // Subsequent tick must NOT emit a compact frame.
    assert!(eng.tick_compaction(999_999).unwrap().is_empty());
  }
}
