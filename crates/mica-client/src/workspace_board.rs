use base64::{Engine as _, engine::general_purpose::STANDARD};
use mica_board::{BoardSnapshot, crdt::BoardDoc};
use serde::{Deserialize, Serialize};

/// The server owns the initial Yrs identity. Offline replicas are always
/// rehydrated from that lineage, including any edits awaiting delivery.
pub struct WorkspaceBoard {
  doc: BoardDoc,
  revision: u64,
  dirty: bool,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct BoardCache {
  pub update: String,
  pub dirty: bool,
  pub editable: bool,
}

impl WorkspaceBoard {
  pub fn open(update: &str, dirty: bool) -> Result<Self, String> {
    let doc = BoardDoc::new(None);
    apply(&doc, update)?;
    Ok(Self {
      doc,
      revision: 0,
      dirty,
    })
  }

  pub fn snapshot(&self) -> BoardSnapshot {
    self.doc.to_snapshot()
  }

  pub fn edit(&mut self, next: &BoardSnapshot) {
    self.doc.replace_from_snapshot(next);
    self.revision = self.revision.wrapping_add(1);
    self.dirty = true;
  }

  pub fn revision(&self) -> u64 {
    self.revision
  }
  pub fn dirty(&self) -> bool {
    self.dirty
  }
  pub fn update(&self) -> String {
    STANDARD.encode(self.doc.encode_state_as_update())
  }

  /// Accept remote changes even when local edits happened during a request.
  /// Only an acknowledgement of the current revision clears the offline queue.
  pub fn received(&mut self, update: &str, acknowledged: Option<u64>) -> Result<(), String> {
    apply(&self.doc, update)?;
    if acknowledged == Some(self.revision) {
      self.dirty = false;
    }
    Ok(())
  }
}

fn apply(doc: &BoardDoc, update: &str) -> Result<(), String> {
  let bytes = STANDARD
    .decode(update)
    .map_err(|e| format!("invalid board encoding: {e}"))?;
  doc
    .apply_update(&bytes)
    .map_err(|e| format!("invalid board update: {e}"))
}

/// Merge an older tab's response with newer edits already durable on this device.
/// Equality compares complete Yrs state, including deletes, not just the state vector.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn merge_checkpoint(
  mut incoming: BoardCache,
  old: BoardCache,
) -> Result<BoardCache, String> {
  if incoming.update != old.update {
    let mut merged = WorkspaceBoard::open(&incoming.update, incoming.dirty)?;
    let before = merged.update();
    merged.received(&old.update, None)?;
    incoming.update = merged.update();
    incoming.dirty |= old.dirty && before != incoming.update;
  }
  Ok(incoming)
}

#[derive(Clone)]
pub struct BoardCacheStore {
  origin: String,
  id: String,
}

impl BoardCacheStore {
  pub fn new(origin: &str, workspace: uuid::Uuid) -> Self {
    Self {
      origin: origin.to_owned(),
      id: format!("board/crdt/{workspace}"),
    }
  }
  pub async fn load(
    &self,
    vault: &crate::storage::VaultStore,
  ) -> Result<Option<BoardCache>, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
      vault
        .load_board_json(&self.origin, &self.id)
        .map(|s| serde_json::from_str(&s).map_err(|e| format!("invalid board cache: {e}")))
        .transpose()
    }
    #[cfg(target_arch = "wasm32")]
    {
      let _ = vault;
      crate::web_idb::workspace_board_checkpoint(&self.origin, &self.id, None).await
    }
  }
  #[cfg(not(target_arch = "wasm32"))]
  pub fn save(&self, vault: &crate::storage::VaultStore, cache: &BoardCache) -> Result<(), String> {
    let raw = serde_json::to_string(cache).map_err(|e| e.to_string())?;
    vault.save_board_json(&self.origin, &self.id, &raw)
  }
  #[cfg(target_arch = "wasm32")]
  pub async fn save(&self, cache: BoardCache) -> Result<(), String> {
    crate::web_idb::workspace_board_checkpoint(&self.origin, &self.id, Some(cache))
      .await
      .map(|_| ())
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn stale_clean_tab_preserves_another_tabs_dirty_checkpoint() {
    let base = BoardSnapshot::template_flowchart();
    let seed = STANDARD.encode(BoardDoc::from_snapshot(&base, None).encode_state_as_update());
    let mut writer = WorkspaceBoard::open(&seed, false).unwrap();
    let mut snap = writer.snapshot();
    snap.title = "pending".into();
    writer.edit(&snap);
    let offline = BoardCache {
      update: writer.update(),
      dirty: true,
      editable: true,
    };
    let delayed_get = BoardCache {
      update: seed,
      dirty: false,
      editable: true,
    };
    let kept = merge_checkpoint(delayed_get, offline).unwrap();
    assert!(kept.dirty);
    assert_eq!(
      WorkspaceBoard::open(&kept.update, true)
        .unwrap()
        .snapshot()
        .title,
      "pending"
    );
    let ack = BoardCache {
      update: writer.update(),
      dirty: false,
      editable: true,
    };
    assert!(!merge_checkpoint(ack, kept).unwrap().dirty);
  }

  #[test]
  fn offline_board_reopens_and_inflight_ack_keeps_newer_edit() {
    let initial = BoardSnapshot::template_flowchart();
    let initial_update =
      STANDARD.encode(BoardDoc::from_snapshot(&initial, None).encode_state_as_update());
    let mut alice = WorkspaceBoard::open(&initial_update, false).unwrap();
    let mut bob = WorkspaceBoard::open(&initial_update, false).unwrap();
    let mut a = alice.snapshot();
    a.title = "Alice".into();
    alice.edit(&a);
    let request_revision = alice.revision();
    let request = alice.update();
    a.nodes[0].text = "edited during request".into();
    alice.edit(&a);
    let mut b = bob.snapshot();
    b.nodes[1].text = "remote edit".into();
    bob.edit(&b);
    bob.received(&request, None).unwrap();
    alice
      .received(&bob.update(), Some(request_revision))
      .unwrap();
    assert!(alice.dirty());
    let mut reopened = WorkspaceBoard::open(&alice.update(), true).unwrap();
    assert!(reopened.dirty());
    let combined = reopened.snapshot();
    assert_eq!(combined.title, "Alice");
    assert!(
      combined
        .nodes
        .iter()
        .any(|n| n.text == "edited during request")
    );
    assert!(combined.nodes.iter().any(|n| n.text == "remote edit"));
    bob.received(&reopened.update(), None).unwrap();
    reopened
      .received(&bob.update(), Some(reopened.revision()))
      .unwrap();
    assert!(!reopened.dirty());
  }
}
