use std::{
  collections::HashMap,
  sync::{Arc, Mutex, Weak},
  time::Instant,
};

use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::broadcast;
use uuid::Uuid;

/// Capacity of each room's reliable CRDT broadcast channel. Slow receivers that
/// fall behind this many CRDT updates observe a lag error and rebootstrap.
const ROOM_CHANNEL_CAPACITY: usize = 256;

/// Capacity of each room's lossy ephemeral presence channel (cursors, selection,
/// live whiteboard drag previews). Separate from CRDT updates so high-frequency
/// cursor/drag bursts can never evict durable CRDT frames or trigger resync storms.
const PRESENCE_CHANNEL_CAPACITY: usize = 128;

/// Presence broadcasts one connection may burst / sustain per second.
const PRESENCE_BURST: f64 = 30.0;
const PRESENCE_PER_SEC: f64 = 30.0;

/// A message fanned out to every live connection in a document room.
#[derive(Clone, Debug)]
pub struct RoomMessage {
  /// Connection that produced the message, so a socket can skip its own echoes.
  pub origin: Uuid,
  /// Pre-serialized server message JSON.
  pub text: Arc<str>,
  /// Updates were missed: tell the client to catch up, as for a lagged
  /// receiver. `text` is empty.
  pub resync: bool,
}

/// Ephemeral presence for one connection (cursor, selection, display metadata).
#[derive(Clone, Debug, Serialize)]
pub struct PresenceEntry {
  pub connection_id: Uuid,
  pub user_id: Uuid,
  pub data: Value,
  /// The api process holding the connection; `None` for this one.
  #[serde(skip)]
  pub replica: Option<Uuid>,
}

/// A live editing room for a single document.
///
/// Held by an `Arc` for as long as at least one connection is joined; the hub
/// keeps only a `Weak` reference, so an empty room drops automatically.
pub struct Room {
  document_id: Uuid,
  sender: broadcast::Sender<RoomMessage>,
  presence_sender: broadcast::Sender<RoomMessage>,
  presence: Mutex<HashMap<Uuid, PresenceEntry>>,
  /// Per-connection presence token bucket: (tokens, last refill).
  presence_budget: Mutex<HashMap<Uuid, (f64, Instant)>>,
}

impl Room {
  /// Spend one presence broadcast for `connection_id`; false = over budget,
  /// drop it.
  pub fn allow_presence(&self, connection_id: Uuid) -> bool {
    self.allow_presence_at(connection_id, Instant::now())
  }

  fn allow_presence_at(&self, connection_id: Uuid, now: Instant) -> bool {
    let mut budget = self
      .presence_budget
      .lock()
      .expect("room presence mutex poisoned");
    let (tokens, last) = budget.entry(connection_id).or_insert((PRESENCE_BURST, now));
    *tokens = (*tokens + now.saturating_duration_since(*last).as_secs_f64() * PRESENCE_PER_SEC)
      .min(PRESENCE_BURST);
    *last = now;
    if *tokens >= 1.0 {
      *tokens -= 1.0;
      true
    } else {
      false
    }
  }

  pub fn document_id(&self) -> Uuid {
    self.document_id
  }

  pub fn subscribe(&self) -> broadcast::Receiver<RoomMessage> {
    self.sender.subscribe()
  }

  /// Subscribe to ephemeral presence/cursor/drag-preview frames. Lagged frames
  /// on this channel are safe to drop without resyncing the document.
  pub fn subscribe_presence(&self) -> broadcast::Receiver<RoomMessage> {
    self.presence_sender.subscribe()
  }

  /// Fan a reliable CRDT/sync message out to every joined connection.
  pub fn broadcast(&self, origin: Uuid, text: Arc<str>) -> usize {
    self
      .sender
      .send(RoomMessage {
        origin,
        text,
        resync: false,
      })
      .unwrap_or(0)
  }

  /// Have every joined client catch up from the database.
  pub fn request_resync(&self) {
    let _ = self.sender.send(RoomMessage {
      origin: Uuid::nil(),
      text: Arc::from(""),
      resync: true,
    });
  }

  /// Fan an ephemeral presence message out on the dedicated lossy channel.
  pub fn broadcast_presence(&self, origin: Uuid, text: Arc<str>) -> usize {
    self
      .presence_sender
      .send(RoomMessage {
        origin,
        text,
        resync: false,
      })
      .unwrap_or(0)
  }

  /// Record a connection's presence and show it to everyone else here.
  pub fn show_presence(&self, entry: PresenceEntry) {
    let event = json!({
      "type": "presence.update",
      "document_id": self.document_id,
      "connection_id": entry.connection_id,
      "user_id": entry.user_id,
      "data": entry.data,
    });
    let origin = entry.connection_id;
    self.set_presence(entry);
    self.broadcast_presence(origin, Arc::from(event.to_string()));
  }

  /// Forget a connection's presence and tell everyone else; false when it had
  /// none.
  pub fn hide_presence(&self, connection_id: Uuid) -> bool {
    let Some(entry) = self.remove_presence(connection_id) else {
      return false;
    };
    let event = json!({
      "type": "presence.leave",
      "document_id": self.document_id,
      "connection_id": connection_id,
      "user_id": entry.user_id,
    });
    self.broadcast_presence(connection_id, Arc::from(event.to_string()));
    true
  }

  /// Hide everyone connected through `replica`.
  pub fn hide_replica(&self, replica: Uuid) {
    for entry in self.presences() {
      if entry.replica == Some(replica) {
        self.hide_presence(entry.connection_id);
      }
    }
  }

  pub fn set_presence(&self, entry: PresenceEntry) {
    self
      .presence
      .lock()
      .expect("room presence mutex poisoned")
      .insert(entry.connection_id, entry);
  }

  pub fn remove_presence(&self, connection_id: Uuid) -> Option<PresenceEntry> {
    self
      .presence_budget
      .lock()
      .expect("room presence mutex poisoned")
      .remove(&connection_id);
    self
      .presence
      .lock()
      .expect("room presence mutex poisoned")
      .remove(&connection_id)
  }

  pub fn presences(&self) -> Vec<PresenceEntry> {
    self
      .presence
      .lock()
      .expect("room presence mutex poisoned")
      .values()
      .cloned()
      .collect()
  }
}

/// Registry of active document rooms, shared across all connections.
#[derive(Clone, Default)]
pub struct DocumentHub {
  rooms: Arc<Mutex<HashMap<Uuid, Weak<Room>>>>,
}

impl DocumentHub {
  pub fn new() -> Self {
    Self::default()
  }

  /// Join (or create) the room for a document. The returned `Arc<Room>` keeps
  /// the room alive; drop it on disconnect to release the room.
  pub fn join(&self, document_id: Uuid) -> Arc<Room> {
    let mut rooms = self.rooms.lock().expect("document hub mutex poisoned");

    if let Some(room) = rooms.get(&document_id).and_then(Weak::upgrade) {
      return room;
    }

    // Drop the entries of rooms that emptied. Nothing else ever removed them,
    // so the map grew by one per distinct document ever opened, for the life
    // of the process (and `active_rooms` scanned them all). Only on the
    // create path, which is when the map would grow anyway.
    rooms.retain(|_, room| room.strong_count() > 0);

    let (sender, _receiver) = broadcast::channel(ROOM_CHANNEL_CAPACITY);
    let (presence_sender, _presence_receiver) = broadcast::channel(PRESENCE_CHANNEL_CAPACITY);
    let room = Arc::new(Room {
      document_id,
      sender,
      presence_sender,
      presence: Mutex::new(HashMap::new()),
      presence_budget: Mutex::new(HashMap::new()),
    });
    rooms.insert(document_id, Arc::downgrade(&room));
    room
  }

  /// The room for a document, if anyone is in it.
  pub fn active(&self, document_id: Uuid) -> Option<Arc<Room>> {
    self
      .rooms
      .lock()
      .expect("document hub mutex poisoned")
      .get(&document_id)
      .and_then(Weak::upgrade)
  }

  /// Every room with live connections: whom to tell after notifications were
  /// missed.
  pub fn active_rooms(&self) -> Vec<Arc<Room>> {
    self
      .rooms
      .lock()
      .expect("document hub mutex poisoned")
      .values()
      .filter_map(Weak::upgrade)
      .collect()
  }

  /// Broadcast to a room only if it currently has live connections. Used by
  /// REST writes so changes reach anyone editing over WebSocket, without
  /// spinning up a room that nobody is watching.
  pub fn broadcast_if_active(&self, document_id: Uuid, origin: Uuid, text: Arc<str>) -> usize {
    match self.active(document_id) {
      Some(room) => room.broadcast(origin, text),
      None => 0,
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// A presence flood is cut off after the burst and recovers with time; one
  /// connection's flood does not spend another's budget.
  #[test]
  fn presence_is_rate_limited_per_connection() {
    let room = DocumentHub::new().join(Uuid::nil());
    let (spammer, other) = (Uuid::from_u128(1), Uuid::from_u128(2));
    let t0 = Instant::now();
    let allowed = (0..100)
      .filter(|_| room.allow_presence_at(spammer, t0))
      .count();
    assert_eq!(allowed, PRESENCE_BURST as usize);
    assert!(
      room.allow_presence_at(other, t0),
      "budgets are per connection"
    );
    assert!(room.allow_presence_at(spammer, t0 + std::time::Duration::from_millis(100)));
  }

  /// Rooms that emptied are dropped from the registry when a new one opens,
  /// instead of accumulating for the life of the process.
  #[test]
  fn dead_rooms_are_pruned_from_the_registry() {
    let hub = DocumentHub::new();
    for i in 0..10 {
      drop(hub.join(Uuid::from_u128(i)));
    }
    let _live = hub.join(Uuid::from_u128(99));
    assert_eq!(hub.rooms.lock().unwrap().len(), 1);
  }

  #[test]
  fn join_reuses_live_room() {
    let hub = DocumentHub::new();
    let document_id = Uuid::nil();

    let first = hub.join(document_id);
    let second = hub.join(document_id);

    assert!(Arc::ptr_eq(&first, &second));
  }

  #[test]
  fn room_drops_when_all_handles_released() {
    let hub = DocumentHub::new();
    let document_id = Uuid::nil();

    let room = hub.join(document_id);
    let _subscriber = room.subscribe();
    drop(room);

    // No live handle remains, so an inactive broadcast reaches nobody and the
    // next join allocates a fresh room.
    let reached = hub.broadcast_if_active(document_id, Uuid::nil(), Arc::from("{}"));
    assert_eq!(reached, 0);
  }

  /// The replica listener's reconnect path pings whatever this returns —
  /// listing a dead room is a harmless extra 304, but MISSING a live one means
  /// a sidebar that stays stale after a listener outage.
  #[test]
  fn active_rooms_sees_live_rooms_and_not_released_ones() {
    let hub = DocumentHub::new();
    let live = Uuid::from_u128(1);
    let released = Uuid::from_u128(2);

    let _held = hub.join(live);
    drop(hub.join(released));

    let active: Vec<Uuid> = hub
      .active_rooms()
      .iter()
      .map(|room| room.document_id())
      .collect();
    assert_eq!(active, vec![live]);
  }

  #[test]
  fn presence_round_trips() {
    let hub = DocumentHub::new();
    let room = hub.join(Uuid::nil());
    let connection_id = Uuid::from_u128(1);

    room.set_presence(PresenceEntry {
      connection_id,
      user_id: Uuid::from_u128(2),
      data: json!({ "name": "Alice" }),
      replica: None,
    });

    assert_eq!(room.presences().len(), 1);
    let removed = room
      .remove_presence(connection_id)
      .expect("presence exists");
    assert_eq!(removed.user_id, Uuid::from_u128(2));
    assert!(room.presences().is_empty());
  }

  #[tokio::test]
  async fn broadcast_reaches_other_subscribers() {
    let hub = DocumentHub::new();
    let room = hub.join(Uuid::nil());
    let mut receiver = room.subscribe();

    let origin = Uuid::from_u128(9);
    room.broadcast(origin, Arc::from("{\"type\":\"pong\"}"));

    let message = receiver.recv().await.expect("message delivered");
    assert_eq!(message.origin, origin);
    assert_eq!(&*message.text, "{\"type\":\"pong\"}");
  }

  #[tokio::test]
  async fn presence_flood_never_lags_crdt_channel() {
    let hub = DocumentHub::new();
    let room = hub.join(Uuid::nil());
    let mut crdt_rx = room.subscribe();
    let mut presence_rx = room.subscribe_presence();

    let origin = Uuid::from_u128(7);
    room.broadcast(origin, Arc::from("{\"type\":\"sync.update\"}"));
    // Overflow presence ring buffer well past PRESENCE_CHANNEL_CAPACITY.
    for i in 0..(PRESENCE_CHANNEL_CAPACITY * 3) {
      room.broadcast_presence(origin, Arc::from(format!("{{\"seq\":{i}}}")));
    }

    // CRDT receiver MUST still receive its frame cleanly with zero lag.
    let crdt_msg = crdt_rx.recv().await.expect("crdt frame intact");
    assert_eq!(&*crdt_msg.text, "{\"type\":\"sync.update\"}");

    // Presence receiver reports Lagged (which WS loop silently skips).
    assert!(matches!(
      presence_rx.recv().await,
      Err(broadcast::error::RecvError::Lagged(_))
    ));
  }
}
