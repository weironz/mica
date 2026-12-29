//! What one api process knows about the others serving the same database, and
//! the presence it still has to tell them. The api-server moves both over
//! Postgres NOTIFY; page updates travel separately, announced by the database.

use std::{
  collections::HashMap,
  sync::Mutex,
  time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Notify;
use uuid::Uuid;

/// A replica not heard from for this long is gone, and its cursors with it.
/// Three missed beats of the api-server's 10-second heartbeat.
pub const PEER_TIMEOUT: Duration = Duration::from_secs(30);

/// One message between replicas.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReplicaNote {
  /// The sender is running.
  Alive,
  /// The sender is shutting down.
  Bye,
  /// Someone opened this page on the sender: send the cursors you have for it.
  Who { document_id: Uuid },
  /// A connection's cursor, selection and display data.
  Here {
    document_id: Uuid,
    connection_id: Uuid,
    user_id: Uuid,
    data: Value,
  },
  /// The connection closed.
  Gone {
    document_id: Uuid,
    connection_id: Uuid,
  },
}

impl ReplicaNote {
  /// A later note with the same key replaces an unsent earlier one, so a fast
  /// cursor costs one message per flush and the last position always goes out.
  fn key(&self) -> (Uuid, Uuid) {
    match self {
      Self::Alive | Self::Bye => (Uuid::nil(), Uuid::nil()),
      Self::Who { document_id } => (*document_id, Uuid::nil()),
      Self::Here {
        document_id,
        connection_id,
        ..
      }
      | Self::Gone {
        document_id,
        connection_id,
      } => (*document_id, *connection_id),
    }
  }
}

pub struct Replicas {
  /// This process.
  pub id: Uuid,
  peers: Mutex<HashMap<Uuid, Instant>>,
  outbox: Mutex<HashMap<(Uuid, Uuid), ReplicaNote>>,
  wake: Notify,
}

impl Replicas {
  pub fn new(id: Uuid) -> Self {
    Self {
      id,
      peers: Mutex::default(),
      outbox: Mutex::default(),
      wake: Notify::new(),
    }
  }

  /// Queue a note. Dropped while no other replica is known: whoever appears
  /// later is told everything then.
  pub fn publish(&self, note: ReplicaNote) {
    if self
      .peers
      .lock()
      .expect("replica peers poisoned")
      .is_empty()
    {
      return;
    }
    let mut outbox = self.outbox.lock().expect("replica outbox poisoned");
    outbox.insert(note.key(), note);
    self.wake.notify_one();
  }

  /// Resolves once something is queued.
  pub async fn queued(&self) {
    self.wake.notified().await;
  }

  pub fn take_queued(&self) -> Vec<ReplicaNote> {
    let mut outbox = self.outbox.lock().expect("replica outbox poisoned");
    outbox.drain().map(|(_, note)| note).collect()
  }

  /// Put unsent notes back, unless something newer has replaced them.
  pub fn requeue(&self, notes: Vec<ReplicaNote>) {
    let mut outbox = self.outbox.lock().expect("replica outbox poisoned");
    for note in notes {
      outbox.entry(note.key()).or_insert(note);
    }
    self.wake.notify_one();
  }

  /// Record that `peer` is running; true when it was not known before.
  pub fn heard_from(&self, peer: Uuid) -> bool {
    self.heard_from_at(peer, Instant::now())
  }

  fn heard_from_at(&self, peer: Uuid, now: Instant) -> bool {
    let mut peers = self.peers.lock().expect("replica peers poisoned");
    peers.insert(peer, now).is_none()
  }

  pub fn forget(&self, peer: Uuid) {
    let mut peers = self.peers.lock().expect("replica peers poisoned");
    peers.remove(&peer);
  }

  /// Forget every replica, returning which ones were known.
  pub fn forget_all(&self) -> Vec<Uuid> {
    let mut peers = self.peers.lock().expect("replica peers poisoned");
    peers.drain().map(|(peer, _)| peer).collect()
  }

  /// Forget the replicas that went silent, returning them.
  pub fn forget_silent(&self) -> Vec<Uuid> {
    self.forget_silent_at(Instant::now())
  }

  fn forget_silent_at(&self, now: Instant) -> Vec<Uuid> {
    let mut peers = self.peers.lock().expect("replica peers poisoned");
    peers
      .extract_if(|_, seen| now.saturating_duration_since(*seen) > PEER_TIMEOUT)
      .map(|(peer, _)| peer)
      .collect()
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  fn here(connection: u128, x: i32) -> ReplicaNote {
    ReplicaNote::Here {
      document_id: Uuid::from_u128(1),
      connection_id: Uuid::from_u128(connection),
      user_id: Uuid::nil(),
      data: json!({ "x": x }),
    }
  }

  #[test]
  fn nothing_is_queued_while_this_is_the_only_replica() {
    let replicas = Replicas::new(Uuid::from_u128(1));
    replicas.publish(here(1, 1));
    assert!(replicas.take_queued().is_empty());
  }

  #[test]
  fn only_the_latest_note_per_connection_goes_out() {
    let replicas = Replicas::new(Uuid::from_u128(1));
    assert!(replicas.heard_from(Uuid::from_u128(2)));
    assert!(!replicas.heard_from(Uuid::from_u128(2)));
    for x in 0..50 {
      replicas.publish(here(1, x));
    }
    let unsent = replicas.take_queued();
    assert_eq!(unsent, vec![here(1, 49)]);

    // A failed send goes back, but never over a newer position.
    replicas.publish(here(1, 50));
    replicas.requeue(unsent);
    assert_eq!(replicas.take_queued(), vec![here(1, 50)]);
  }

  #[test]
  fn a_silent_replica_is_forgotten_and_a_beating_one_is_not() {
    let replicas = Replicas::new(Uuid::from_u128(1));
    let (silent, beating) = (Uuid::from_u128(2), Uuid::from_u128(3));
    let start = Instant::now();
    let later = start + PEER_TIMEOUT + Duration::from_secs(1);
    replicas.heard_from_at(silent, start);
    replicas.heard_from_at(beating, later);
    assert_eq!(replicas.forget_silent_at(later), vec![silent]);
    assert_eq!(replicas.forget_all(), vec![beating]);
  }
}
