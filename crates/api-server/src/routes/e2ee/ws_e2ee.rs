//! WebSocket `e2ee.*` ciphertext sync channel for `e2ee_v1` workspaces.
//!
//! Structurally isolated from the plaintext `sync.*` loop in `ws.rs`:
//! - Never parses Yrs updates or mutates `document_yrs_base` / `workspace_updates`.
//! - Stores only authenticated `MCE1` envelopes in `e2ee_document_updates` /
//!   `e2ee_document_snapshots`.
//! - Maintains `e2ee_document_file_refs` and `e2ee_document_ref_watermarks`
//!   atomically on every `e2ee.push` and `e2ee.compact` so Blob GC stays safe.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use mica_api_types::{WS_CLOSE_TOKEN_EXPIRED, e2ee::E2eeCompactRequest};
use mica_app_core::AppState;
use mica_infra::ApiError;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{FromRow, PgPool};
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

use super::{
  AppendedUpdate, CompactOutcome, MAX_E2EE_UPDATE_BYTES, append_e2ee_update, decode_mce1_b64,
  ensure_e2ee_workspace_writer, execute_e2ee_compaction,
};
use crate::routes::documents::workspace_role;
use crate::routes::ws::{WS_CLOSE_NOT_A_MEMBER, error_code};

const E2EE_WS_PROTOCOL_VERSION: u32 = 1;
const E2EE_PULL_BATCH_LIMIT: i64 = 256;
const MEMBERSHIP_RECHECK: Duration = Duration::from_secs(30);

#[derive(Debug, Deserialize)]
struct ClientFrame {
  #[serde(default)]
  id: Option<String>,
  #[serde(rename = "type")]
  kind: String,
  #[serde(default)]
  payload: Value,
}

#[derive(Debug, Deserialize)]
struct E2eePullPayload {
  #[serde(default)]
  after_rid: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct E2eePushPayload {
  client_op_id: Uuid,
  key_epoch: i32,
  ciphertext: String,
  #[serde(default)]
  added_file_ids: Vec<Uuid>,
}

#[derive(Debug, Deserialize)]
struct E2eeCompactWsPayload {
  key_epoch: i32,
  expected_snapshot_gen: i64,
  compacted_up_to_rid: i64,
  ciphertext: String,
  #[serde(default)]
  referenced_file_ids: Vec<Uuid>,
}

#[derive(FromRow)]
struct SnapshotRow {
  key_epoch: i32,
  base_rid: i64,
  stream_pruned_rid: i64,
  snapshot_gen: i64,
  ciphertext: Vec<u8>,
}

#[derive(FromRow)]
struct UpdateRow {
  rid: i64,
  actor_id: Uuid,
  key_epoch: i32,
  client_op_id: Uuid,
  ciphertext: Vec<u8>,
}

fn now_ms() -> u64 {
  SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map(|d| d.as_millis() as u64)
    .unwrap_or(0)
}

fn time_left(exp_unix: u64) -> Option<Duration> {
  let now_unix = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
  exp_unix
    .checked_sub(now_unix)
    .filter(|secs| *secs > 0)
    .map(Duration::from_secs)
}

async fn send_json(socket: &mut WebSocket, value: Value) -> bool {
  socket
    .send(Message::Text(value.to_string().into()))
    .await
    .is_ok()
}

/// Refuse one frame without dropping the socket. Never followed by an ack: a
/// client keeps an unacknowledged update and offers it again.
async fn send_api_error(
  socket: &mut WebSocket,
  state: &AppState,
  workspace_id: Uuid,
  reply_id: Option<String>,
  document_id: Uuid,
  op: &str,
  error: &ApiError,
) -> bool {
  if matches!(error, ApiError::Database(_) | ApiError::Internal(_)) {
    tracing::error!(%document_id, %error, op, "e2ee: write failed");
  }
  let mut frame = json!({
    "type": "error",
    "id": reply_id,
    "code": error_code(error),
    "message": error.public_message(),
  });
  // Say which epoch to use, so the client can reseal without reconnecting.
  if error_code(error) == "key_epoch_mismatch"
    && let Ok(Some(epoch)) =
      sqlx::query_scalar::<_, i32>("SELECT e2ee_key_epoch FROM workspaces WHERE id = $1")
        .bind(workspace_id)
        .fetch_optional(&state.db)
        .await
  {
    frame["key_epoch"] = json!(epoch);
  }
  send_json(socket, frame).await
}

/// Main loop for an upgraded `e2ee_v1` document WebSocket connection.
pub(crate) async fn run_e2ee_connection(
  mut socket: WebSocket,
  state: AppState,
  workspace_id: Uuid,
  document_id: Uuid,
  user_id: Uuid,
  key_epoch: i32,
  token_exp: u64,
) {
  let _ws_metric = crate::metrics::METRICS.ws_connected();
  let connection_id = Uuid::new_v4();
  let room = state.hub.join(document_id);
  let mut events = room.subscribe();

  let hello = json!({
    "type": "e2ee.hello",
    "workspace_id": workspace_id,
    "document_id": document_id,
    "key_epoch": key_epoch,
    "protocol": E2EE_WS_PROTOCOL_VERSION,
    "server_time_ms": now_ms(),
  });
  if !send_json(&mut socket, hello).await {
    return;
  }

  let expiry = tokio::time::sleep(time_left(token_exp).unwrap_or(Duration::ZERO));
  tokio::pin!(expiry);
  let mut membership = tokio::time::interval_at(
    tokio::time::Instant::now() + MEMBERSHIP_RECHECK,
    MEMBERSHIP_RECHECK,
  );

  loop {
    tokio::select! {
      _ = membership.tick() => {
        if !matches!(workspace_role(&state.db, workspace_id, user_id).await, Ok(Some(_))) {
          let _ = socket
            .send(Message::Close(Some(CloseFrame {
              code: WS_CLOSE_NOT_A_MEMBER,
              reason: "no longer authorized for this workspace".into(),
            })))
            .await;
          break;
        }
      }
      () = &mut expiry => {
        let _ = socket
          .send(Message::Close(Some(CloseFrame {
            code: WS_CLOSE_TOKEN_EXPIRED,
            reason: "token expired".into(),
          })))
          .await;
        break;
      }
      broadcast = events.recv() => {
        match broadcast {
          Ok(msg) if !msg.resync => {
            if msg.origin != connection_id
              && socket.send(Message::Text(msg.text.to_string().into())).await.is_err()
            {
              break;
            }
          }
          Ok(_) | Err(RecvError::Lagged(_)) => {
            let notice = json!({
              "type": "e2ee.resync_required",
              "document_id": document_id,
            });
            if !send_json(&mut socket, notice).await {
              break;
            }
          }
          Err(RecvError::Closed) => break,
        }
      }
      incoming = socket.recv() => {
        match incoming {
          Some(Ok(Message::Text(text))) => {
            if !handle_client_text(
              &mut socket,
              &state,
              workspace_id,
              document_id,
              user_id,
              connection_id,
              &text,
            ).await {
              break;
            }
          }
          Some(Ok(Message::Ping(data))) => {
            if socket.send(Message::Pong(data)).await.is_err() {
              break;
            }
          }
          Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
          Some(Ok(_)) => {}
        }
      }
    }
  }
}

#[allow(clippy::too_many_arguments)]
async fn handle_client_text(
  socket: &mut WebSocket,
  state: &AppState,
  workspace_id: Uuid,
  document_id: Uuid,
  user_id: Uuid,
  connection_id: Uuid,
  text: &str,
) -> bool {
  let frame: ClientFrame = match serde_json::from_str(text) {
    Ok(f) => f,
    Err(_) => {
      return send_json(
        socket,
        json!({ "type": "error", "code": "invalid_frame", "message": "malformed json frame" }),
      )
      .await;
    }
  };

  match frame.kind.as_str() {
    "ping" => {
      send_json(
        socket,
        json!({ "type": "pong", "id": frame.id, "server_time_ms": now_ms() }),
      )
      .await
    }
    "e2ee.pull" => {
      let req: E2eePullPayload =
        serde_json::from_value(frame.payload).unwrap_or(E2eePullPayload { after_rid: None });
      handle_pull(
        socket,
        state,
        workspace_id,
        document_id,
        user_id,
        frame.id,
        req.after_rid,
      )
      .await
    }
    "e2ee.push" => {
      let req: E2eePushPayload = match serde_json::from_value(frame.payload) {
        Ok(p) => p,
        Err(e) => {
          return send_json(
            socket,
            json!({
              "type": "error",
              "id": frame.id,
              "code": "invalid_payload",
              "message": format!("invalid e2ee.push payload: {e}"),
            }),
          )
          .await;
        }
      };
      handle_push(
        socket,
        state,
        workspace_id,
        document_id,
        user_id,
        connection_id,
        frame.id,
        req,
      )
      .await
    }
    "e2ee.compact" => {
      let req: E2eeCompactWsPayload = match serde_json::from_value(frame.payload) {
        Ok(p) => p,
        Err(e) => {
          return send_json(
            socket,
            json!({
              "type": "error",
              "id": frame.id,
              "code": "invalid_payload",
              "message": format!("invalid e2ee.compact payload: {e}"),
            }),
          )
          .await;
        }
      };
      handle_compact(
        socket,
        state,
        workspace_id,
        document_id,
        user_id,
        frame.id,
        req,
      )
      .await
    }
    other => {
      send_json(
        socket,
        json!({
          "type": "error",
          "id": frame.id,
          "code": "unsupported_e2ee_frame",
          "message": format!("unsupported frame type on e2ee channel: {other}"),
        }),
      )
      .await
    }
  }
}

/// Read the snapshot and the tail behind it as ONE point in time.
///
/// Two separate reads let a compaction commit in between: the client got the
/// old snapshot (up to rid 100) and then only what survived the prune (from
/// 231), so 101..230 were missing for good — its cursor had moved past them.
async fn read_pull_page(
  db: &PgPool,
  document_id: Uuid,
  after_rid: Option<i64>,
) -> Result<(Option<SnapshotRow>, i64, Vec<UpdateRow>), sqlx::Error> {
  let mut tx = db.begin().await?;
  sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
    .execute(&mut *tx)
    .await?;
  let snapshot = sqlx::query_as::<_, SnapshotRow>(
    r#"
      SELECT key_epoch, base_rid, stream_pruned_rid, snapshot_gen, ciphertext
      FROM e2ee_document_snapshots
      WHERE document_id = $1
    "#,
  )
  .bind(document_id)
  .fetch_optional(&mut *tx)
  .await?
  .filter(|snap| after_rid.is_none_or(|rid| rid < snap.stream_pruned_rid));
  let cursor_rid = match &snapshot {
    Some(snap) => snap.base_rid,
    None => after_rid.unwrap_or(0),
  };
  let updates = sqlx::query_as::<_, UpdateRow>(
    r#"
      SELECT rid, actor_id, key_epoch, client_op_id, ciphertext
      FROM e2ee_document_updates
      WHERE document_id = $1 AND rid > $2
      ORDER BY rid ASC
      LIMIT $3
    "#,
  )
  .bind(document_id)
  .bind(cursor_rid)
  .bind(E2EE_PULL_BATCH_LIMIT + 1)
  .fetch_all(&mut *tx)
  .await?;
  tx.commit().await?;
  Ok((snapshot, cursor_rid, updates))
}

/// Whether blob GC still lacks file references of this page, and `user_id` may
/// supply them. A page in that state keeps GC out of the whole workspace.
async fn refs_incomplete(
  db: &PgPool,
  workspace_id: Uuid,
  document_id: Uuid,
  user_id: Uuid,
) -> bool {
  let undeclared: Result<bool, _> = sqlx::query_scalar(
    r#"
      SELECT EXISTS (
        SELECT 1 FROM e2ee_document_updates
        WHERE document_id = $1 AND rid > COALESCE(
          (SELECT declared_up_to_rid FROM e2ee_document_ref_watermarks WHERE document_id = $1), 0
        )
      )
    "#,
  )
  .bind(document_id)
  .fetch_one(db)
  .await;
  matches!(undeclared, Ok(true))
    && ensure_e2ee_workspace_writer(db, workspace_id, user_id)
      .await
      .is_ok()
}

async fn handle_pull(
  socket: &mut WebSocket,
  state: &AppState,
  workspace_id: Uuid,
  document_id: Uuid,
  user_id: Uuid,
  reply_id: Option<String>,
  after_rid: Option<i64>,
) -> bool {
  let (snapshot, cursor_rid, updates) =
    match read_pull_page(&state.db, document_id, after_rid).await {
      Ok(page) => page,
      Err(e) => {
        tracing::error!(%document_id, %e, "e2ee.pull failed");
        return send_json(
          socket,
          json!({ "type": "error", "id": reply_id, "code": "internal", "message": "pull failed" }),
        )
        .await;
      }
    };

  if let Some(snap) = snapshot {
    let snap_msg = json!({
      "type": "e2ee.snapshot",
      "id": reply_id,
      "document_id": document_id,
      "key_epoch": snap.key_epoch,
      "base_rid": snap.base_rid,
      "snapshot_gen": snap.snapshot_gen,
      "ciphertext": STANDARD.encode(&snap.ciphertext),
    });
    if !send_json(socket, snap_msg).await {
      return false;
    }
  }

  let has_more = (updates.len() as i64) > E2EE_PULL_BATCH_LIMIT;
  let page: Vec<UpdateRow> = updates
    .into_iter()
    .take(E2EE_PULL_BATCH_LIMIT as usize)
    .collect();
  let latest_rid = page.last().map(|u| u.rid).unwrap_or(cursor_rid);
  let items: Vec<Value> = page
    .into_iter()
    .map(|u| {
      json!({
        "rid": u.rid,
        "actor_id": u.actor_id,
        "key_epoch": u.key_epoch,
        "client_op_id": u.client_op_id,
        "ciphertext": STANDARD.encode(&u.ciphertext),
      })
    })
    .collect();

  let refs_incomplete =
    !has_more && refs_incomplete(&state.db, workspace_id, document_id, user_id).await;
  send_json(
    socket,
    json!({
      "type": "e2ee.batch",
      "id": reply_id,
      "document_id": document_id,
      "updates": items,
      "latest_rid": latest_rid,
      "has_more": has_more,
      "refs_incomplete": refs_incomplete,
    }),
  )
  .await
}

#[allow(clippy::too_many_arguments)]
async fn handle_push(
  socket: &mut WebSocket,
  state: &AppState,
  workspace_id: Uuid,
  document_id: Uuid,
  user_id: Uuid,
  connection_id: Uuid,
  reply_id: Option<String>,
  req: E2eePushPayload,
) -> bool {
  let ciphertext = match decode_mce1_b64("ciphertext", &req.ciphertext, MAX_E2EE_UPDATE_BYTES) {
    Ok(b) => b,
    Err(e) => {
      return send_json(
        socket,
        json!({ "type": "error", "id": reply_id, "code": "bad_ciphertext", "message": e.public_message() }),
      )
      .await;
    }
  };
  let appended = match ensure_e2ee_workspace_writer(&state.db, workspace_id, user_id).await {
    Ok(_) => {
      append_e2ee_update(
        &state.db,
        workspace_id,
        document_id,
        user_id,
        req.key_epoch,
        req.client_op_id,
        &ciphertext,
        Some(&req.added_file_ids),
      )
      .await
    }
    Err(e) => Err(e),
  };
  let AppendedUpdate { rid, is_new } = match appended {
    Ok(a) => a,
    Err(e) => {
      return send_api_error(
        socket,
        state,
        workspace_id,
        reply_id,
        document_id,
        "push",
        &e,
      )
      .await;
    }
  };

  if is_new {
    let broadcast = json!({
      "type": "e2ee.update",
      "document_id": document_id,
      "rid": rid,
      "actor_id": user_id,
      "key_epoch": req.key_epoch,
      "client_op_id": req.client_op_id,
      "ciphertext": req.ciphertext,
    });
    state
      .hub
      .broadcast_if_active(document_id, connection_id, Arc::from(broadcast.to_string()));
  }

  send_json(
    socket,
    json!({
      "type": "e2ee.ack",
      "id": reply_id,
      "document_id": document_id,
      "client_op_id": req.client_op_id,
      "rid": rid,
    }),
  )
  .await
}

async fn handle_compact(
  socket: &mut WebSocket,
  state: &AppState,
  workspace_id: Uuid,
  document_id: Uuid,
  user_id: Uuid,
  reply_id: Option<String>,
  req: E2eeCompactWsPayload,
) -> bool {
  let compact_req = E2eeCompactRequest {
    key_epoch: req.key_epoch,
    expected_snapshot_gen: req.expected_snapshot_gen,
    compacted_up_to_rid: req.compacted_up_to_rid,
    ciphertext_b64: req.ciphertext,
    referenced_file_ids: req.referenced_file_ids,
  };

  let outcome = match ensure_e2ee_workspace_writer(&state.db, workspace_id, user_id).await {
    Ok(_) => execute_e2ee_compaction(&state.db, workspace_id, document_id, &compact_req).await,
    Err(e) => Err(e),
  };
  match outcome {
    Ok(CompactOutcome::Ok {
      snapshot_gen,
      base_rid,
      pruned_rows,
    }) => {
      send_json(
        socket,
        json!({
          "type": "e2ee.compact_ack",
          "id": reply_id,
          "document_id": document_id,
          "snapshot_gen": snapshot_gen,
          "base_rid": base_rid,
          "pruned_rows": pruned_rows,
        }),
      )
      .await
    }
    Ok(CompactOutcome::Conflict {
      current_snapshot_gen,
      current_base_rid,
    }) => {
      send_json(
        socket,
        json!({
          "type": "e2ee.compact_conflict",
          "id": reply_id,
          "document_id": document_id,
          "current_snapshot_gen": current_snapshot_gen,
          "current_base_rid": current_base_rid,
        }),
      )
      .await
    }
    Err(e) => {
      send_api_error(
        socket,
        state,
        workspace_id,
        reply_id,
        document_id,
        "compact",
        &e,
      )
      .await
    }
  }
}
