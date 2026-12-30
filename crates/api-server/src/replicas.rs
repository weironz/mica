//! Keeps several api processes on one database in step, through Postgres
//! LISTEN/NOTIFY.
//!
//! - Page updates and AI settings are announced by triggers (migration 0055),
//!   the sidebar tree by the one from 0025. A process serves its own sockets
//!   directly and learns here what the others stored.
//! - Links between pages (migration 0057) are connected here, because every change to
//!   a page tree passes by ([`page_links::connect_workspace`]).
//! - Presence is not stored, so processes tell each other ([`ReplicaNote`]).
//!
//! NOTIFY keeps nothing for a listener that is away. After every gap each open
//! page and sidebar is therefore told to catch up from the database.

use std::{collections::HashSet, sync::Arc, time::Duration};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use mica_app_core::{AppState, PresenceEntry, page_links, replicas::ReplicaNote};
use mica_infra::AiConfig;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgListener};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use uuid::Uuid;

use crate::routes::ws::VIEWS_CHANGED_EVENT;

const VIEWS: &str = "mica_views_changed";
const DOCUMENTS: &str = "mica_document_updated";
const AI: &str = "mica_ai_changed";
const LINKS: &str = "mica_open_links";
const REPLICAS: &str = "mica_replicas";

const HEARTBEAT: Duration = Duration::from_secs(10);
/// Our own heartbeat comes back through the listener, so silence this long
/// means the connection is dead even if TCP has not noticed.
const LISTENER_TIMEOUT: Duration = Duration::from_secs(35);
/// How long presence is collected before it is sent.
const PRESENCE_FLUSH: Duration = Duration::from_millis(50);
/// How long changed workspaces are collected before their links are connected.
const LINKS_DELAY: Duration = Duration::from_millis(100);

#[derive(Serialize, Deserialize)]
struct Envelope {
  from: Uuid,
  note: ReplicaNote,
}

#[derive(Deserialize)]
struct DocumentUpdated {
  /// Empty when the writer was not an api process.
  from: String,
  document_id: Uuid,
  rid: i64,
  e2ee: bool,
}

/// Run both directions for the life of the process.
pub fn spawn(state: AppState) {
  let (changed, workspaces) = unbounded_channel();
  tokio::spawn(connect_links(state.clone(), workspaces));
  tokio::spawn(listen(state.clone(), changed));
  tokio::spawn(send(state));
}

/// Tell the others we are leaving, so our cursors disappear at once.
pub async fn say_bye(state: &AppState) {
  if let Err(error) = notify(state, vec![ReplicaNote::Bye]).await {
    tracing::warn!(%error, "could not tell the other replicas about the shutdown");
  }
}

async fn notify(state: &AppState, notes: Vec<ReplicaNote>) -> Result<(), sqlx::Error> {
  let payloads: Vec<String> = notes
    .into_iter()
    .map(|note| {
      let from = state.replicas.id;
      json!(Envelope { from, note }).to_string()
    })
    .collect();
  sqlx::query("SELECT pg_notify($1, payload) FROM unnest($2::text[]) AS payload")
    .bind(REPLICAS)
    .bind(payloads)
    .execute(&state.db)
    .await?;
  Ok(())
}

async fn send(state: AppState) {
  let mut heartbeat = tokio::time::interval(HEARTBEAT);
  loop {
    let mut notes = tokio::select! {
      _ = heartbeat.tick() => {
        for peer in state.replicas.forget_silent() {
          hide_replica(&state, peer);
        }
        vec![ReplicaNote::Alive]
      }
      () = state.replicas.queued() => {
        tokio::time::sleep(PRESENCE_FLUSH).await;
        Vec::new()
      }
    };
    notes.extend(state.replicas.take_queued());
    if notes.is_empty() {
      continue;
    }
    if let Err(error) = notify(&state, notes.clone()).await {
      tracing::warn!(%error, "could not reach the other replicas; retrying");
      tokio::time::sleep(Duration::from_secs(1)).await;
      state.replicas.requeue(notes);
    }
  }
}

/// Connect the links of every workspace whose pages or open links changed.
async fn connect_links(state: AppState, mut changed: UnboundedReceiver<Uuid>) {
  while let Some(first) = changed.recv().await {
    tokio::time::sleep(LINKS_DELAY).await;
    let mut workspaces = HashSet::from([first]);
    while let Ok(workspace_id) = changed.try_recv() {
      workspaces.insert(workspace_id);
    }
    for workspace_id in workspaces {
      match page_links::connect_workspace(&state.db, workspace_id).await {
        Ok(connected) => connected.into_iter().for_each(|document| {
          let event = json!({
            "type": "sync.update",
            "document_id": document.document_id,
            "rid": document.rid,
            "actor_id": document.actor_id,
            "update": STANDARD.encode(&document.update),
          });
          let event = Arc::from(event.to_string());
          state
            .hub
            .broadcast_if_active(document.document_id, Uuid::nil(), event);
        }),
        Err(error) => tracing::warn!(%workspace_id, %error, "could not connect page links"),
      }
    }
  }
}

async fn listen(state: AppState, changed: UnboundedSender<Uuid>) {
  loop {
    let error = match listen_once(&state, &changed).await {
      Ok(never) => match never {},
      Err(error) => error,
    };
    tracing::warn!(%error, "replica listener: connection lost; reconnecting");
    tokio::time::sleep(Duration::from_secs(1)).await;
  }
}

async fn listen_once(
  state: &AppState,
  changed: &UnboundedSender<Uuid>,
) -> anyhow::Result<std::convert::Infallible> {
  let mut listener = PgListener::connect_with(&state.db).await?;
  listener
    .listen_all([VIEWS, DOCUMENTS, AI, LINKS, REPLICAS])
    .await?;
  catch_up(state).await?;
  for workspace_id in page_links::open_workspaces(&state.db).await? {
    let _ = changed.send(workspace_id);
  }
  loop {
    // `try_recv`, not `recv`: the latter reconnects without saying that
    // notifications were lost in between.
    let Some(notification) = tokio::time::timeout(LISTENER_TIMEOUT, listener.try_recv()).await??
    else {
      anyhow::bail!("the database closed the connection");
    };
    let payload = notification.payload();
    match notification.channel() {
      VIEWS => match payload.parse() {
        Ok(workspace_id) => {
          let event = Arc::from(VIEWS_CHANGED_EVENT);
          state
            .views_hub
            .broadcast_if_active(workspace_id, Uuid::nil(), event);
          let _ = changed.send(workspace_id);
        }
        Err(_) => tracing::warn!(payload, "replica listener: bad views payload"),
      },
      LINKS => match payload.parse() {
        Ok(workspace_id) => {
          let _ = changed.send(workspace_id);
        }
        Err(_) => tracing::warn!(payload, "replica listener: bad links payload"),
      },
      DOCUMENTS => match serde_json::from_str::<DocumentUpdated>(payload) {
        Ok(update) => document_updated(state, update).await,
        Err(error) => tracing::warn!(%error, payload, "replica listener: bad update payload"),
      },
      AI => {
        let _write = state.ai_write_lock.lock().await;
        let stored = AiConfig::try_load(&state.db).await?;
        *state.ai.write().await = stored;
      }
      // A newer version may send kinds this one does not know.
      REPLICAS => {
        if let Ok(Envelope { from, note }) = serde_json::from_str(payload)
          && from != state.replicas.id
        {
          replica_note(state, from, note);
        }
      }
      _ => {}
    }
  }
}

/// Everything that may have been missed while nothing was listening.
async fn catch_up(state: &AppState) -> anyhow::Result<()> {
  for room in state.views_hub.active_rooms() {
    room.broadcast(Uuid::nil(), Arc::from(VIEWS_CHANGED_EVENT));
  }
  for peer in state.replicas.forget_all() {
    hide_replica(state, peer);
  }
  for room in state.hub.active_rooms() {
    room.request_resync();
  }
  // With no stored row, settings from the environment stay in force.
  let _write = state.ai_write_lock.lock().await;
  if let Some(stored) = AiConfig::try_load(&state.db).await? {
    *state.ai.write().await = Some(stored);
  }
  Ok(())
}

/// Show an update stored elsewhere to this process's sockets.
async fn document_updated(state: &AppState, update: DocumentUpdated) {
  if update.from == state.replicas.id.to_string() {
    return;
  }
  let Some(room) = state.hub.active(update.document_id) else {
    return;
  };
  match fetch_frame(&state.db, &update).await {
    Ok(Some(frame)) => {
      room.broadcast(Uuid::nil(), Arc::from(frame.to_string()));
    }
    // Already folded away, or the read failed: the client pulls instead.
    Ok(None) => room.request_resync(),
    Err(error) => {
      tracing::warn!(%error, document_id = %update.document_id, "could not read a replica's update");
      room.request_resync();
    }
  }
}

/// The frame the writing process sent to its own sockets.
async fn fetch_frame(db: &PgPool, update: &DocumentUpdated) -> Result<Option<Value>, sqlx::Error> {
  let DocumentUpdated {
    document_id, rid, ..
  } = update;
  if update.e2ee {
    let row: Option<(Uuid, i32, Uuid, Vec<u8>)> = sqlx::query_as(
      "SELECT actor_id, key_epoch, client_op_id, ciphertext FROM e2ee_document_updates \
       WHERE rid = $1",
    )
    .bind(rid)
    .fetch_optional(db)
    .await?;
    return Ok(row.map(|(actor_id, key_epoch, client_op_id, ciphertext)| {
      json!({
        "type": "e2ee.update",
        "document_id": document_id,
        "rid": rid,
        "actor_id": actor_id,
        "key_epoch": key_epoch,
        "client_op_id": client_op_id,
        "ciphertext": STANDARD.encode(ciphertext),
      })
    }));
  }
  let row: Option<(Uuid, Vec<u8>)> =
    sqlx::query_as("SELECT actor_id, payload FROM workspace_updates WHERE rid = $1")
      .bind(rid)
      .fetch_optional(db)
      .await?;
  Ok(row.map(|(actor_id, payload)| {
    json!({
      "type": "sync.update",
      "document_id": document_id,
      "rid": rid,
      "actor_id": actor_id,
      "update": STANDARD.encode(payload),
    })
  }))
}

fn replica_note(state: &AppState, from: Uuid, note: ReplicaNote) {
  if note == ReplicaNote::Bye {
    state.replicas.forget(from);
    hide_replica(state, from);
    return;
  }
  if state.replicas.heard_from(from) {
    // New to us, so we may be new to it: swap everything both sides hold.
    tracing::info!(replica = %from, "another api replica is serving this database");
    state.replicas.publish(ReplicaNote::Alive);
    for room in state.hub.active_rooms() {
      let document_id = room.document_id();
      state.replicas.publish(ReplicaNote::Who { document_id });
      send_presences(state, document_id);
    }
  }
  match note {
    ReplicaNote::Alive | ReplicaNote::Bye => {}
    ReplicaNote::Who { document_id } => send_presences(state, document_id),
    ReplicaNote::Here {
      document_id,
      connection_id,
      user_id,
      data,
    } => {
      if let Some(room) = state.hub.active(document_id) {
        room.show_presence(PresenceEntry {
          connection_id,
          user_id,
          data,
          replica: Some(from),
        });
      }
    }
    ReplicaNote::Gone {
      document_id,
      connection_id,
    } => {
      if let Some(room) = state.hub.active(document_id) {
        room.hide_presence(connection_id);
      }
    }
  }
}

/// Tell the others about the cursors of this process's own connections.
fn send_presences(state: &AppState, document_id: Uuid) {
  let Some(room) = state.hub.active(document_id) else {
    return;
  };
  for entry in room.presences() {
    if entry.replica.is_none() {
      state.replicas.publish(ReplicaNote::Here {
        document_id,
        connection_id: entry.connection_id,
        user_id: entry.user_id,
        data: entry.data,
      });
    }
  }
}

fn hide_replica(state: &AppState, replica: Uuid) {
  for room in state.hub.active_rooms() {
    room.hide_replica(replica);
  }
}

#[cfg(test)]
#[path = "replicas_pg_tests.rs"]
mod pg_tests;
