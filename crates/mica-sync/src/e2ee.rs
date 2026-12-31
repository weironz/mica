//! Sans-I/O end-to-end encrypted (`e2ee_v1`) WebSocket sync engine and client
//! compaction state machine (RFC §4 & §5).
//!
//! Zero network or UI dependencies; runs identically on desktop and `wasm32`.
//! Every CRDT update and compacted snapshot is authenticated-encrypted locally
//! with `K_doc = HKDF(WMK, ws_id, doc_id, key_epoch)` before leaving memory.

use std::collections::{BTreeMap, BTreeSet};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use mica_core::MicaDoc;
use mica_crypto::WorkspaceMasterKey;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::protocol::{MAX_FRAME_PAYLOAD_BYTES, SyncPhase};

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
  /// Pulling once more before compacting. A snapshot promises to cover every rid
  /// up to its cursor, and only a pull (never a broadcast, which can be dropped)
  /// proves nothing below that cursor is missing.
  CatchingUp,
  InFlight {
    expected_snapshot_gen: i64,
    compacted_up_to_rid: i64,
  },
  Cooldown {
    until_ms: u64,
  },
  /// Safety halt: any decryption error permanently disables compaction for this
  /// session so a partial view can NEVER overwrite the server snapshot. Also set
  /// when the page is too large for one frame; it syncs on without a snapshot.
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
  /// Id of the last `e2ee.push` frame that carried this op, to match an `error`.
  frame_id: Option<String>,
  /// Epoch that frame was sealed under.
  sealed_epoch: u32,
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
  /// The key for `epoch` is not held. Sync resumes after
  /// [`E2eeSyncEngine::install_keys`]; edits stay queued meanwhile.
  KeyRequired {
    epoch: u32,
  },
  /// The server refused a frame. Refused edits stay queued.
  ServerRefused {
    code: String,
    message: String,
  },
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
  doc
    .referenced_file_ids()
    .into_iter()
    .filter_map(|raw| Uuid::parse_str(&raw).ok())
    .collect::<BTreeSet<_>>()
    .into_iter()
    .collect()
}

fn empty_doc() -> MicaDoc {
  MicaDoc::from_blocks("", &[])
}

/// Sans-I/O E2EE sync engine for a single open document.
pub struct E2eeSyncEngine {
  ws_id: Uuid,
  doc_id: Uuid,
  /// The workspace's current epoch: every write is sealed under it.
  key_epoch: u32,
  /// One key per epoch. Rotation does not re-encrypt what is already stored, so
  /// a document written across a rotation needs several keys to read.
  keys: BTreeMap<u32, WorkspaceMasterKey>,
  /// Epochs already reported through [`E2eeSyncEffect::KeyRequired`].
  awaiting_keys: BTreeSet<u32>,
  doc: MicaDoc,
  /// What the server is known to hold, tracked only until the first pull ends:
  /// a cached `doc` may contain edits made offline that were never uploaded.
  server_doc: Option<MicaDoc>,
  connected: bool,
  bootstrapped: bool,
  /// Highest rid seen from any source, acks and broadcasts included.
  last_rid: i64,
  /// Everything at or below this rid has been applied. Only pulls advance it.
  pulled_rid: i64,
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
    keys: impl IntoIterator<Item = (u32, WorkspaceMasterKey)>,
    initial_doc: MicaDoc,
    config: E2eeCompactionConfig,
  ) -> Self {
    let server_doc = (!initial_doc.to_blocks().is_empty()).then(empty_doc);
    Self {
      ws_id,
      doc_id,
      key_epoch,
      keys: keys.into_iter().collect(),
      awaiting_keys: BTreeSet::new(),
      doc: initial_doc,
      server_doc,
      connected: false,
      bootstrapped: false,
      last_rid: 0,
      pulled_rid: 0,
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

  /// Whether the server's state is known. Before that, the cached copy may hold edits
  /// the server lacks and [`Self::pending_count`] does not count.
  pub fn is_bootstrapped(&self) -> bool {
    self.bootstrapped
  }

  pub fn pending_count(&self) -> usize {
    self.pending.len()
  }

  fn alloc_frame_id(&mut self, prefix: &str) -> String {
    let seq = self.next_frame_seq;
    self.next_frame_seq += 1;
    format!("{prefix}-{seq}")
  }

  /// Add keys fetched or unlocked after the engine started, then resume whatever
  /// was waiting for them.
  pub fn install_keys(
    &mut self,
    keys: impl IntoIterator<Item = (u32, WorkspaceMasterKey)>,
  ) -> Vec<E2eeSyncEffect> {
    self.keys.extend(keys);
    let had = self.awaiting_keys.len();
    let keys = &self.keys;
    self.awaiting_keys.retain(|epoch| !keys.contains_key(epoch));
    if self.awaiting_keys.len() == had || !self.connected {
      return Vec::new();
    }
    // The pull covers all three waiters: a stopped pull, a skipped broadcast,
    // and queued pushes (flushed when it completes).
    vec![self.pull_effect()]
  }

  fn require_key(&mut self, epoch: u32, effects: &mut Vec<E2eeSyncEffect>) {
    if self.awaiting_keys.insert(epoch) {
      effects.push(E2eeSyncEffect::KeyRequired { epoch });
    }
  }

  fn pull_effect(&mut self) -> E2eeSyncEffect {
    let id = self.alloc_frame_id("pull");
    let after = (self.pulled_rid > 0).then_some(self.pulled_rid);
    E2eeSyncEffect::SendFrame(frame_e2ee_pull(Some(&id), after))
  }

  fn apply_server_bytes(&mut self, plain: &[u8]) -> Result<(), String> {
    if plain.is_empty() {
      return Ok(());
    }
    if let Some(server) = self.server_doc.as_mut() {
      server.apply_update(plain).map_err(|e| e.to_string())?;
    }
    self.doc.apply_update(plain).map_err(|e| e.to_string())
  }

  /// Count an update once, however many times it is delivered.
  fn note_update(&mut self, rid: i64, bytes: usize) {
    if rid > self.last_rid {
      self.last_rid = rid;
      self.updates_since_snapshot += 1;
      self.bytes_since_snapshot += bytes;
    }
  }

  fn persist_effect(&self) -> Option<E2eeSyncEffect> {
    self
      .seal_local_ciphertext()
      .ok()
      .map(|envelope| E2eeSyncEffect::PersistLocalCiphertext {
        doc_id: self.doc_id,
        envelope,
      })
  }

  /// Encrypt the current full `MicaDoc` state for ciphertext-only local persistence.
  ///
  /// Uses `(base_rid = 0, snapshot_gen = 0)` AAD to match `E2eeVaultBridge::load_doc_decrypted`.
  pub fn seal_local_ciphertext(&self) -> Result<Vec<u8>, String> {
    // Readers pick the key by the envelope's own epoch, so while the current
    // epoch's key is still on its way the newest one held does for the cache.
    let (epoch, wmk) = self
      .keys
      .get_key_value(&self.key_epoch)
      .or_else(|| self.keys.last_key_value())
      .ok_or("no workspace key")?;
    let state = self.doc.encode_state();
    wmk
      .encrypt_doc_snapshot(self.ws_id, self.doc_id, *epoch, 0, 0, &state)
      .map_err(|e| e.to_string())
  }

  /// Notify the engine that the WS transport opened.
  pub fn on_connected(&mut self) -> Vec<E2eeSyncEffect> {
    self.connected = true;
    for op in &mut self.pending {
      op.in_flight = false;
    }
    // Ask again: a key that was missing last time may have been granted since.
    self.awaiting_keys.clear();
    vec![
      E2eeSyncEffect::StatusChanged(SyncPhase::Syncing),
      self.pull_effect(),
    ]
  }

  /// Notify the engine that the WS transport disconnected.
  pub fn on_disconnected(&mut self) -> Vec<E2eeSyncEffect> {
    self.connected = false;
    for op in &mut self.pending {
      op.in_flight = false;
    }
    if matches!(
      self.compaction,
      E2eeCompactionState::InFlight { .. } | E2eeCompactionState::CatchingUp
    ) {
      self.compaction = E2eeCompactionState::Idle;
    }
    vec![E2eeSyncEffect::StatusChanged(SyncPhase::Offline)]
  }

  /// Queue a local Yrs delta produced by the editor (already applied to `doc` or
  /// applied here via `apply_locally = true`).
  ///
  /// Declares every file the page references with the update applied, not only
  /// the ones it adds: that also covers what another device left undeclared.
  pub fn push_local_update(
    &mut self,
    yrs_update: Vec<u8>,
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
      added_file_ids: extract_doc_file_ids(&self.doc),
      in_flight: false,
      frame_id: None,
      sealed_epoch: 0,
    };
    self.pending.push(op);

    let mut effects: Vec<E2eeSyncEffect> = self.persist_effect().into_iter().collect();
    if self.connected && self.bootstrapped {
      self.flush_pending(&mut effects)?;
    }
    Ok(effects)
  }

  /// Queue what the cached copy holds and the server does not: edits made
  /// offline in an earlier session, whose outbox died with that session.
  fn queue_unsent_local_edits(&mut self) -> Result<(), String> {
    let Some(mut server) = self.server_doc.take() else {
      return Ok(());
    };
    let before = server.encode_state();
    let diff = self
      .doc
      .encode_diff(&server.state_vector())
      .map_err(|e| e.to_string())?;
    server.apply_update(&diff).map_err(|e| e.to_string())?;
    if server.encode_state() == before {
      return Ok(());
    }
    // `diff` already covers edits queued since this session opened; nothing in
    // the queue has been sent yet, because pushes wait for the first pull.
    self.pending.clear();
    self.pending.push(PendingE2eeOp {
      client_op_id: Uuid::new_v4(),
      yrs_update: diff,
      added_file_ids: extract_doc_file_ids(&self.doc),
      in_flight: false,
      frame_id: None,
      sealed_epoch: 0,
    });
    Ok(())
  }

  fn flush_pending(&mut self, effects: &mut Vec<E2eeSyncEffect>) -> Result<(), String> {
    if self.pending.iter().all(|op| op.in_flight) {
      return Ok(());
    }
    // Never fall back to an older key: it would seal the edit where removed
    // members can still read it, under an epoch number that is not its own.
    if !self.keys.contains_key(&self.key_epoch) {
      self.require_key(self.key_epoch, effects);
      return Ok(());
    }
    for idx in 0..self.pending.len() {
      if self.pending[idx].in_flight {
        continue;
      }
      if self.pending[idx].yrs_update.len() > MAX_FRAME_PAYLOAD_BYTES {
        effects.push(E2eeSyncEffect::ServerRefused {
          code: "too_large".into(),
          message: "一次编辑的内容太大".into(),
        });
        continue;
      }
      let op_id = self.pending[idx].client_op_id;
      let env = self.keys[&self.key_epoch]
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
      self.pending[idx].frame_id = Some(frame_id);
      self.pending[idx].sealed_epoch = self.key_epoch;
      effects.push(E2eeSyncEffect::SendFrame(frame));
    }
    Ok(())
  }

  /// `refs_incomplete`: the server lacks file references of this page. Compacting
  /// declares all of them, so do it however little there is to compact.
  fn maybe_schedule_compaction(&mut self, now_ms: u64, refs_incomplete: bool) {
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
    if refs_incomplete
      || self.updates_since_snapshot >= self.config.min_updates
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
          self.key_epoch = self.key_epoch.max(ep as u32);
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
        let Some(wmk) = self.keys.get(&epoch) else {
          self.require_key(epoch, &mut effects);
          return Ok(effects);
        };
        match wmk.decrypt_doc_snapshot(self.ws_id, self.doc_id, epoch, base_rid, snap_gen, &ct) {
          Ok(plain) => {
            self.apply_server_bytes(&plain)?;
            self.snapshot_gen = snap_gen;
            self.last_rid = self.last_rid.max(base_rid);
            self.pulled_rid = self.pulled_rid.max(base_rid);
            self.updates_since_snapshot = 0;
            self.bytes_since_snapshot = 0;
            effects.push(E2eeSyncEffect::DocumentChanged);
            effects.extend(self.persist_effect());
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
        let mut stopped = false;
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
          let Some(wmk) = self.keys.get(&epoch) else {
            self.require_key(epoch, &mut effects);
            stopped = true;
            break;
          };
          match wmk.decrypt_doc_update(self.ws_id, self.doc_id, epoch, op_id, &ct) {
            Ok(plain) => {
              self.apply_server_bytes(&plain)?;
              self.note_update(rid, ct.len());
              self.pulled_rid = self.pulled_rid.max(rid);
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
        if applied_any {
          effects.push(E2eeSyncEffect::DocumentChanged);
          effects.extend(self.persist_effect());
        }
        if stopped {
          return Ok(effects);
        }
        if let Some(latest) = val.get("latest_rid").and_then(|v| v.as_i64()) {
          self.last_rid = self.last_rid.max(latest);
          self.pulled_rid = self.pulled_rid.max(latest);
        }
        let has_more = val
          .get("has_more")
          .and_then(|v| v.as_bool())
          .unwrap_or(false);
        if has_more {
          effects.push(self.pull_effect());
        } else {
          self.queue_unsent_local_edits()?;
          self.bootstrapped = true;
          // First, so that an edit refused below is not reported as synced.
          effects.push(E2eeSyncEffect::StatusChanged(SyncPhase::Synced));
          self.flush_pending(&mut effects)?;
          if self.compaction == E2eeCompactionState::CatchingUp {
            self.compact_now(now_ms, &mut effects)?;
          }
          let refs_incomplete = val.get("refs_incomplete").and_then(|v| v.as_bool());
          self.maybe_schedule_compaction(now_ms, refs_incomplete.unwrap_or(false));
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
        let Some(wmk) = self.keys.get(&epoch) else {
          self.require_key(epoch, &mut effects);
          return Ok(effects);
        };
        match wmk.decrypt_doc_update(self.ws_id, self.doc_id, epoch, op_id, &ct) {
          Ok(plain) => {
            self.apply_server_bytes(&plain)?;
            self.note_update(rid, ct.len());
            effects.push(E2eeSyncEffect::DocumentChanged);
            effects.extend(self.persist_effect());
            self.maybe_schedule_compaction(now_ms, false);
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
          self.note_update(rid, 0);
        }
        self.maybe_schedule_compaction(now_ms, false);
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
        effects.push(self.pull_effect());
      }
      "e2ee.resync_required" => {
        effects.push(self.pull_effect());
      }
      "error" => self.on_server_error(&val, now_ms, &mut effects)?,
      _ => {}
    }

    Ok(effects)
  }

  fn on_server_error(
    &mut self,
    val: &Value,
    now_ms: u64,
    effects: &mut Vec<E2eeSyncEffect>,
  ) -> Result<(), String> {
    let text = |key: &str| {
      val
        .get(key)
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string()
    };
    let (frame_id, code) = (text("id"), text("code"));
    // The workspace was rotated while this socket was open.
    let mut epoch_moved = false;
    if let Some(current) = val.get("key_epoch").and_then(|v| v.as_u64()) {
      epoch_moved = current as u32 > self.key_epoch;
      self.key_epoch = self.key_epoch.max(current as u32);
    }
    let mut outdated = false;
    for op in &mut self.pending {
      if op.frame_id.as_deref() == Some(frame_id.as_str()) {
        op.in_flight = false;
        outdated = op.sealed_epoch < self.key_epoch;
      }
    }
    if matches!(
      self.compaction,
      E2eeCompactionState::InFlight { .. } | E2eeCompactionState::CatchingUp
    ) && !frame_id.starts_with("push-")
    {
      self.compaction = E2eeCompactionState::Cooldown {
        until_ms: now_ms.saturating_add(self.config.cooldown_ms),
      };
    }
    // Reseal under the new epoch. Only what was sealed under an older one: a
    // refusal of the current epoch would otherwise be retried forever.
    if code == "key_epoch_mismatch" && (epoch_moved || outdated) {
      return self.flush_pending(effects);
    }
    effects.push(E2eeSyncEffect::ServerRefused {
      code,
      message: text("message"),
    });
    Ok(())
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

    self.compaction = E2eeCompactionState::CatchingUp;
    Ok(vec![self.pull_effect()])
  }

  /// Seal and offer the snapshot, right after a pull reached the end.
  fn compact_now(&mut self, now_ms: u64, effects: &mut Vec<E2eeSyncEffect>) -> Result<(), String> {
    if !self.pending.is_empty() {
      self.compaction = E2eeCompactionState::Scheduled {
        run_at_ms: now_ms.saturating_add(self.config.jitter_ms),
      };
      return Ok(());
    }
    let Some(wmk) = self.keys.get(&self.key_epoch) else {
      self.compaction = E2eeCompactionState::Idle;
      return Ok(());
    };
    let expected_gen = self.snapshot_gen;
    let next_gen = expected_gen + 1;
    let compacted_up_to_rid = self.pulled_rid;
    let state = self.doc.encode_state();
    if state.len() > MAX_FRAME_PAYLOAD_BYTES {
      self.compaction = E2eeCompactionState::Halted {
        reason: "page too large to compact".into(),
      };
      return Ok(());
    }
    let referenced_file_ids = extract_doc_file_ids(&self.doc);
    let env = wmk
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
    effects.push(E2eeSyncEffect::SendFrame(frame));
    Ok(())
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

  fn same_key(wmk: &WorkspaceMasterKey) -> WorkspaceMasterKey {
    WorkspaceMasterKey::from_bytes(*wmk.as_bytes())
  }

  fn frames(effects: &[E2eeSyncEffect]) -> Vec<String> {
    effects
      .iter()
      .filter_map(|e| match e {
        E2eeSyncEffect::SendFrame(f) => Some(f.clone()),
        _ => None,
      })
      .collect()
  }

  /// Hand every outbound frame to the server and its replies back to the
  /// engine, once. Returns what the engine did with the replies.
  fn deliver(
    dev: &mut E2eeSyncEngine,
    server: &mut MockE2eeServer,
    effects: &[E2eeSyncEffect],
    now_ms: u64,
  ) -> Vec<E2eeSyncEffect> {
    let mut out = Vec::new();
    for frame in frames(effects) {
      for reply in server.handle(&frame).0 {
        out.extend(dev.on_server_frame(&reply, now_ms).unwrap());
      }
    }
    out
  }

  /// [`deliver`] until the engine has nothing more to send.
  fn settle(
    dev: &mut E2eeSyncEngine,
    server: &mut MockE2eeServer,
    mut effects: Vec<E2eeSyncEffect>,
  ) -> Vec<E2eeSyncEffect> {
    let mut all = effects.clone();
    while !frames(&effects).is_empty() {
      effects = deliver(dev, server, &effects, 1000);
      all.extend(effects.clone());
    }
    all
  }

  fn engine(
    ids: (Uuid, Uuid),
    epoch: u32,
    keys: Vec<(u32, WorkspaceMasterKey)>,
    doc: MicaDoc,
    config: E2eeCompactionConfig,
  ) -> E2eeSyncEngine {
    E2eeSyncEngine::new(ids.0, ids.1, epoch, keys, doc, config)
  }

  fn add_para(dev: &mut E2eeSyncEngine, id: &str, text: &str) -> Vec<E2eeSyncEffect> {
    let before = dev.doc().state_vector();
    let index = dev.doc().to_blocks().len();
    let mut block = mica_core::Block::new(id, "paragraph");
    block.text = text.into();
    dev.doc_mut().insert_block("root_1", index, &block);
    let diff = dev.doc().encode_diff(&before).unwrap();
    dev.push_local_update(diff, false).unwrap()
  }

  fn has_text(doc: &MicaDoc, text: &str) -> bool {
    doc.to_blocks().iter().any(|b| b.text == text)
  }

  fn hello(epoch: u32) -> String {
    json!({ "type": "e2ee.hello", "key_epoch": epoch }).to_string()
  }

  /// Rotation leaves old ciphertext under the old key. A client that already
  /// holds the new key must still read it, and must seal new edits with the
  /// new key only.
  #[test]
  fn a_document_written_across_a_rotation_reads_with_one_key_per_epoch() {
    let ids = (Uuid::new_v4(), Uuid::new_v4());
    let (k1, k2) = (
      WorkspaceMasterKey::generate(),
      WorkspaceMasterKey::generate(),
    );
    let cfg = E2eeCompactionConfig::default();
    let mut server = MockE2eeServer::new();
    let (doc, state) = mk_doc_with_para("root_1", "old", "before rotation", None);
    drop(doc);
    let mut a = engine(ids, 1, vec![(1, same_key(&k1))], empty_doc(), cfg);
    let open = a.on_connected();
    settle(&mut a, &mut server, open);
    let push = a.push_local_update(state, true).unwrap();
    settle(&mut a, &mut server, push);

    // Holds only the new key: asks for epoch 1 instead of giving up.
    let mut b = engine(ids, 2, vec![(2, same_key(&k2))], empty_doc(), cfg);
    let open = b.on_connected();
    let effects = settle(&mut b, &mut server, open);
    assert!(effects.contains(&E2eeSyncEffect::KeyRequired { epoch: 1 }));
    assert!(!matches!(
      b.compaction_state(),
      E2eeCompactionState::Halted { .. }
    ));
    let resume = b.install_keys([(1, same_key(&k1))]);
    settle(&mut b, &mut server, resume);
    assert!(has_text(b.doc(), "before rotation"));

    let push = add_para(&mut b, "new", "after rotation");
    settle(&mut b, &mut server, push);
    let (epoch, op, ct) = server.updates.last_key_value().unwrap().1.clone();
    assert_eq!(epoch, 2);
    let ct = STANDARD.decode(ct).unwrap();
    k2.decrypt_doc_update(ids.0, ids.1, 2, op, &ct)
      .expect("sealed with the new key");
  }

  /// `e2ee.hello` announcing a newer epoch used to relabel edits with the new
  /// number while still sealing them with the old key: nobody could read them.
  #[test]
  fn an_edit_waits_for_the_new_key_rather_than_using_the_old_one() {
    let ids = (Uuid::new_v4(), Uuid::new_v4());
    let (k1, k2) = (
      WorkspaceMasterKey::generate(),
      WorkspaceMasterKey::generate(),
    );
    let cfg = E2eeCompactionConfig::default();
    let mut server = MockE2eeServer::new();
    let (doc, _) = mk_doc_with_para("root_1", "p", "text", None);
    let mut a = engine(ids, 1, vec![(1, k1)], doc, cfg);
    a.on_server_frame(&hello(2), 1000).unwrap();
    let open = a.on_connected();
    let effects = settle(&mut a, &mut server, open);
    assert!(effects.contains(&E2eeSyncEffect::KeyRequired { epoch: 2 }));
    assert!(server.updates.is_empty());
    assert_eq!(a.pending_count(), 1);

    let resume = a.install_keys([(2, same_key(&k2))]);
    settle(&mut a, &mut server, resume);
    assert_eq!(a.pending_count(), 0);
    let (epoch, op, ct) = server.updates[&1].clone();
    assert_eq!(epoch, 2);
    let ct = STANDARD.decode(ct).unwrap();
    assert!(k2.decrypt_doc_update(ids.0, ids.1, 2, op, &ct).is_ok());
  }

  #[test]
  fn an_edit_refused_for_its_epoch_is_resealed_and_other_refusals_are_reported() {
    let ids = (Uuid::new_v4(), Uuid::new_v4());
    let (k1, k2) = (
      WorkspaceMasterKey::generate(),
      WorkspaceMasterKey::generate(),
    );
    let cfg = E2eeCompactionConfig::default();
    let mut server = MockE2eeServer::new();
    let mut a = engine(ids, 1, vec![(1, k1), (2, k2)], empty_doc(), cfg);
    let open = a.on_connected();
    settle(&mut a, &mut server, open);
    let (_, state) = mk_doc_with_para("root_1", "p", "text", None);
    let refuse = |frame: &str, code: &str| {
      let id = serde_json::from_str::<Value>(frame).unwrap()["id"].clone();
      json!({ "type": "error", "id": id, "code": code, "message": "no", "key_epoch": 2 })
        .to_string()
    };
    let sent = frames(&a.push_local_update(state, true).unwrap());
    let retry = a
      .on_server_frame(&refuse(&sent[0], "key_epoch_mismatch"), 1000)
      .unwrap();
    let resent = frames(&retry);
    assert_eq!(resent.len(), 1);
    let resent_epoch =
      serde_json::from_str::<Value>(&resent[0]).unwrap()["payload"]["key_epoch"].as_u64();
    assert_eq!(resent_epoch, Some(2));

    // Refused again at the current epoch: reported, kept, and not retried.
    for code in ["key_epoch_mismatch", "permission_denied"] {
      let effects = a.on_server_frame(&refuse(&resent[0], code), 1000).unwrap();
      assert!(frames(&effects).is_empty());
      assert!(matches!(&effects[..], [E2eeSyncEffect::ServerRefused { code: c, .. }] if c == code));
      assert_eq!(a.pending_count(), 1);
    }
  }

  /// Acks and broadcasts carry high rids while something below them can still
  /// be missing (a dropped broadcast). Resuming or compacting from those rids
  /// would lose the missing update for this client, or for everyone.
  #[test]
  fn a_dropped_broadcast_is_fetched_before_compacting_over_it() {
    let ids = (Uuid::new_v4(), Uuid::new_v4());
    let key = WorkspaceMasterKey::generate();
    let cfg = E2eeCompactionConfig {
      min_updates: 1,
      min_bytes: 1,
      cooldown_ms: 5_000,
      jitter_ms: 100,
    };
    let mut server = MockE2eeServer::new();
    let mut a = engine(ids, 1, vec![(1, same_key(&key))], empty_doc(), cfg);
    let open = a.on_connected();
    settle(&mut a, &mut server, open);
    let (_, state) = mk_doc_with_para("root_1", "p", "first", None);
    let push = a.push_local_update(state, true).unwrap();
    settle(&mut a, &mut server, push);
    let mut b = engine(ids, 1, vec![(1, same_key(&key))], empty_doc(), cfg);
    let open = b.on_connected();
    settle(&mut b, &mut server, open);

    // B's edit (rid 2) never reaches A; A's own edit is then acked as rid 3.
    let push = add_para(&mut b, "b", "from B");
    settle(&mut b, &mut server, push);
    let push = add_para(&mut a, "a", "from A");
    settle(&mut a, &mut server, push);
    assert_eq!(a.last_rid(), 3);
    assert!(!has_text(a.doc(), "from B"));

    let compact = a.tick_compaction(10_000).unwrap();
    settle(&mut a, &mut server, compact);
    assert_eq!(server.snapshot.as_ref().unwrap().1, 3);
    let mut c = engine(ids, 1, vec![(1, key)], empty_doc(), cfg);
    let open = c.on_connected();
    settle(&mut c, &mut server, open);
    for text in ["first", "from A", "from B"] {
      assert!(has_text(c.doc(), text), "{text} survived the compaction");
    }
  }

  /// Edits made offline live in the encrypted cache; the outbox does not
  /// survive a restart, so the first pull has to notice them.
  #[test]
  fn offline_edits_from_an_earlier_session_are_uploaded_once() {
    let ids = (Uuid::new_v4(), Uuid::new_v4());
    let key = WorkspaceMasterKey::generate();
    let cfg = E2eeCompactionConfig::default();
    let mut server = MockE2eeServer::new();
    let mut a = engine(ids, 1, vec![(1, same_key(&key))], empty_doc(), cfg);
    let open = a.on_connected();
    settle(&mut a, &mut server, open);
    let (_, state) = mk_doc_with_para("root_1", "p", "online", None);
    let push = a.push_local_update(state, true).unwrap();
    settle(&mut a, &mut server, push);
    a.on_disconnected();
    add_para(&mut a, "off", "offline");
    let cached = a.doc().encode_state();
    drop(a);

    for expected_updates in [2, 2] {
      let doc = MicaDoc::from_update(&cached).unwrap();
      let mut again = engine(ids, 1, vec![(1, same_key(&key))], doc, cfg);
      assert!(!again.is_bootstrapped(), "unsent edits are not known yet");
      let open = again.on_connected();
      settle(&mut again, &mut server, open);
      assert!(again.is_bootstrapped());
      assert_eq!(server.updates.len(), expected_updates);
      assert_eq!(again.pending_count(), 0);
    }
    let mut b = engine(ids, 1, vec![(1, key)], empty_doc(), cfg);
    let open = b.on_connected();
    settle(&mut b, &mut server, open);
    assert!(has_text(b.doc(), "offline"));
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
      [(1, same_key(&wmk))],
      MicaDoc::from_update(&[0, 0]).unwrap(),
      compact_cfg,
    );
    let mut dev_b = E2eeSyncEngine::new(
      ws_id,
      doc_id,
      1,
      [(1, same_key(&wmk))],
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
    let effs_a = dev_a.push_local_update(u_a, true).unwrap();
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
    // (It pulls first: the snapshot must cover only what a pull has proven.)
    let pull = dev_a.tick_compaction(1200).unwrap();
    let compact_frame = frames(&deliver(&mut dev_a, &mut server, &pull, 1200))
      .pop()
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
    let effs_b = dev_b.push_local_update(u_b, false).unwrap();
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
      [(1, same_key(&wmk))],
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
      [(1, wmk)],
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

  #[test]
  fn a_page_with_undeclared_files_is_declared_in_full() {
    let ids = (Uuid::new_v4(), Uuid::new_v4());
    let (key, file) = (WorkspaceMasterKey::generate(), Uuid::new_v4());
    let mut server = MockE2eeServer::new();
    let cfg = E2eeCompactionConfig::default();
    let mut a = engine(ids, 1, vec![(1, same_key(&key))], empty_doc(), cfg);
    let open = a.on_connected();
    settle(&mut a, &mut server, open);
    let (_doc, state) = mk_doc_with_para("root_1", "img", "", Some(file));
    let push = a.push_local_update(state, true).unwrap();
    settle(&mut a, &mut server, push);
    // As if the image had arrived from a client that declares nothing.
    server.file_refs.clear();

    // Any later edit names every file of the page.
    let push = add_para(&mut a, "p2", "more");
    settle(&mut a, &mut server, push);
    assert!(server.file_refs.contains_key(&file));
    server.file_refs.clear();

    // Opening the page is enough when the server says that something is missing.
    let mut b = engine(ids, 1, vec![(1, key)], empty_doc(), cfg);
    let open = frames(&b.on_connected());
    for reply in server.handle(&open[0]).0 {
      let mut reply: Value = serde_json::from_str(&reply).unwrap();
      reply["refs_incomplete"] = json!(true);
      b.on_server_frame(&reply.to_string(), 1000).unwrap();
    }
    let run_at = 1000 + cfg.jitter_ms;
    let pull = b.tick_compaction(run_at).unwrap();
    let compact = deliver(&mut b, &mut server, &pull, run_at);
    deliver(&mut b, &mut server, &compact, run_at);
    assert!(server.file_refs.contains_key(&file));
    assert!(server.snapshot.is_some());
  }

  /// A page with `chunks` paragraphs of 1.1 MB, each pushed on its own.
  fn large_page(server: &mut MockE2eeServer, chunks: usize) -> E2eeSyncEngine {
    let ids = (Uuid::new_v4(), Uuid::new_v4());
    let key = WorkspaceMasterKey::generate();
    let cfg = E2eeCompactionConfig {
      min_updates: 2,
      ..Default::default()
    };
    let mut dev = engine(ids, 1, vec![(1, key)], empty_doc(), cfg);
    let open = dev.on_connected();
    settle(&mut dev, server, open);
    let (_doc, state) = mk_doc_with_para("root_1", "p", "", None);
    let push = dev.push_local_update(state, true).unwrap();
    settle(&mut dev, server, push);
    for i in 0..chunks {
      let push = add_para(&mut dev, &format!("p{i}"), &"x".repeat(1_100_000));
      settle(&mut dev, server, push);
    }
    dev
  }

  #[test]
  fn a_page_too_large_for_one_frame_is_never_offered_as_a_snapshot() {
    // The control: a page that fits is compacted, within the server's cap.
    let mut server = MockE2eeServer::new();
    let mut dev = large_page(&mut server, 2);
    let pull = dev.tick_compaction(1_000_000).unwrap();
    let compact = frames(&deliver(&mut dev, &mut server, &pull, 1_000_000));
    assert_eq!(compact.len(), 1);
    assert!(compact[0].len() < 4 * 1024 * 1024);

    let mut server = MockE2eeServer::new();
    let mut dev = large_page(&mut server, 3);
    for round in 1..4 {
      let now = round * 1_000_000;
      let pull = dev.tick_compaction(now).unwrap();
      assert!(frames(&deliver(&mut dev, &mut server, &pull, now)).is_empty());
      dev.on_disconnected();
      let open = dev.on_connected();
      settle(&mut dev, &mut server, open);
    }
    // It still syncs.
    let before = dev.last_rid();
    let push = add_para(&mut dev, "after", "still synced");
    settle(&mut dev, &mut server, push);
    assert_eq!(dev.last_rid(), before + 1);
  }

  #[test]
  fn an_edit_too_large_for_one_frame_is_reported_and_kept() {
    let mut server = MockE2eeServer::new();
    let mut dev = large_page(&mut server, 0);
    let before = dev.last_rid();
    let effects = add_para(&mut dev, "huge", &"x".repeat(3_300_000));
    assert!(frames(&effects).is_empty());
    let refused = |e: &E2eeSyncEffect| matches!(e, E2eeSyncEffect::ServerRefused { code, .. } if code == "too_large");
    assert!(effects.iter().any(refused));
    assert_eq!(dev.pending_count(), 1);
    assert_eq!(dev.last_rid(), before);
  }

  #[test]
  fn extract_doc_file_ids_matches_referenced_file_ids_for_direct_and_blob_urls() {
    let ws = Uuid::new_v4();
    let f_direct = Uuid::new_v4();
    let f_url = Uuid::new_v4();
    let f_src = Uuid::new_v4();
    let doc = MicaDoc::from_blocks(
      "r",
      &[
        mica_core::Block::new("r", "page").with_children(vec![
          "i1".into(),
          "i2".into(),
          "i3".into(),
          "i4".into(),
          "non_uuid".into(),
        ]),
        mica_core::Block::new("i1", "image").with_data(json!({ "file_id": f_direct.to_string() })),
        mica_core::Block::new("i2", "image").with_data(json!({
          "url": format!("https://mica.test/api/workspaces/{ws}/files/{f_url}/blob/a.png?v=1")
        })),
        mica_core::Block::new("i3", "image").with_data(json!({
          "src": format!("/api/workspaces/{ws}/files/{f_src}/blob")
        })),
        mica_core::Block::new("i4", "image").with_data(json!({ "file_id": f_direct.to_string() })),
        mica_core::Block::new("non_uuid", "image").with_data(json!({ "file_id": "not-a-uuid" })),
      ],
    );

    let extracted = extract_doc_file_ids(&doc);
    let expected: Vec<Uuid> = {
      let s = BTreeSet::from([f_direct, f_url, f_src]);
      let from_ref: BTreeSet<Uuid> = doc
        .referenced_file_ids()
        .into_iter()
        .filter_map(|r| Uuid::parse_str(&r).ok())
        .collect();
      assert_eq!(from_ref, s);
      s.into_iter().collect()
    };
    assert_eq!(extracted, expected);
  }
}
