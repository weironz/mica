use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::{
  extract::{
    Path, Query, State,
    ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
  },
  http::HeaderMap,
  response::Response,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use mica_api_types::WS_CLOSE_TOKEN_EXPIRED;
use mica_app_core::{
  AppState, PresenceEntry, Room,
  store::{self, AppliedUpdate},
  sync,
};
use mica_infra::{ApiError, ApiResult};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

use crate::routes::auth::{session_from_token, token_from_request};
use crate::routes::documents::{
  DocumentPermissions, ensure_workspace_member, permissions_for_role, workspace_role,
};

/// This connection's CURRENT permissions, re-read from the database.
///
/// The `permissions` a connection carries were computed once, when the socket
/// upgraded, and a socket outlives that decision by design: it is meant to stay
/// open for the length of a token. So a member who is removed from the
/// workspace, or demoted to read-only, keeps whatever they had at upgrade until
/// something re-asks — and their token's lifetime is exactly the window
/// `docs/dev/lessons.md` warns about, because a JWT does not re-check anything.
///
/// Re-reading before each WRITE makes a revocation take effect on the next
/// keystroke instead. `Ok(None)` means the user is no longer a member at all.
///
/// The query is one indexed lookup on `(workspace_id, user_id)`, and writes are
/// debounced at the client (400 ms) rather than sent per character, so this does
/// not sit on a per-keystroke path.
async fn current_write_permissions(
  db: &sqlx::PgPool,
  workspace_id: Uuid,
  user_id: Uuid,
) -> ApiResult<Option<DocumentPermissions>> {
  Ok(
    workspace_role(db, workspace_id, user_id)
      .await?
      .map(|role| permissions_for_role(&role)),
  )
}

/// The WS sync protocol this server speaks.
///
/// `1` = `sync.bootstrap` / `sync.pull` / `sync.push` with the optional state
/// vector. A client that sends nothing is `0`: it predates the parameter, which
/// in practice means it predates this gate.
///
/// Bump this only for a change an old client cannot survive. Everything the
/// protocol has grown so far has been additive by discipline (old clients never
/// send the new field, old servers ignore it), and additive changes must NOT
/// bump it — the number exists to mark the breaks, and a version that moves for
/// compatible changes would force upgrades nobody needed.
pub const WS_PROTOCOL_VERSION: u32 = 1;

/// Cap on one INCOMING WS message, on every mica socket (#43). Axum's default
/// here is 64 MiB — sized for "no legitimate message is that big", not for what
/// mica actually carries: the REST routes taking the same class of write stop
/// at axum's 2 MB body limit, so a `sync.push` whose base64 alone exceeded
/// ~4 MiB could not have come through REST either. Each accepted frame is also
/// decoded into several transient copies (tungstenite buffer → text → JSON →
/// base64), so at the default ONE editor socket could pin >200 MB. Outgoing
/// frames are deliberately NOT capped: `max_message_size` governs reads only,
/// and bootstrap/fan-out must carry whatever the document actually is.
/// Clients stay under it with `mica_sync::protocol::MAX_FRAME_PAYLOAD_BYTES`.
pub(crate) const MAX_INCOMING_MESSAGE: usize = 4 * 1024 * 1024;

/// Every socket's upgrade, capped — one function so the message-size test
/// drives the exact configuration the real sockets use rather than a copy.
pub(crate) fn capped_socket(upgrade: WebSocketUpgrade) -> WebSocketUpgrade {
  upgrade.max_message_size(MAX_INCOMING_MESSAGE)
}

#[derive(Debug, Deserialize)]
pub struct ConnectQuery {
  token: Option<String>,
  /// Client's protocol version (`v` in the query string). Absent = 0.
  v: Option<u32>,
  /// Set to `1` by clients speaking the `e2ee.*` ciphertext sync channel.
  #[serde(default)]
  e2ee: Option<u8>,
  /// Optional client kind (`web` | `desktop` | `mobile`) for E2EE policy checks.
  #[serde(default)]
  client: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ClientEnvelope {
  #[serde(default)]
  id: Option<String>,
  #[serde(rename = "type")]
  kind: String,
  #[serde(default)]
  payload: Value,
}

/// `GET /ws/workspaces/{workspace_id}/documents/{document_id}`
///
/// Authenticates the upgrade request (see [`token_from_request`] for the three
/// places the token may come from), verifies workspace membership, then hands
/// the socket to the per-connection loop.
pub async fn document_socket(
  State(state): State<AppState>,
  Path((workspace_id, document_id)): Path<(Uuid, Uuid)>,
  Query(query): Query<ConnectQuery>,
  headers: HeaderMap,
  upgrade: WebSocketUpgrade,
) -> ApiResult<Response> {
  // Version gate first — before auth, and before the upgrade.
  //
  // Before the upgrade so a client too old to be handled gets a clean HTTP error
  // carrying a machine code, instead of a socket that opens and then misbehaves
  // in ways neither side can explain. Before AUTH because an old client whose
  // token also happens to have lapsed would otherwise be told `unauthorized` and
  // sent off to sign in again — it would sign in, reconnect, and be refused
  // exactly the same way, forever. The version is a public parameter and the
  // check reveals nothing, so there is no reason to make it wait behind a secret.
  let client_protocol = check_protocol(query.v, state.config.ws_min_protocol)?;
  // CORS does not apply to WebSockets: without this, a same-site page (an
  // uploaded HTML file on the storage origin) could open this socket with the
  // victim's cookie and read every edit. See `crate::origin`.
  if !crate::origin::origin_allowed(&state.config, &headers) {
    return Err(ApiError::Forbidden);
  }

  let token = token_from_request(&headers, query.token.as_deref()).ok_or(ApiError::Unauthorized)?;
  let (user_id, token_exp) = session_from_token(&state, &token)?;
  if client_protocol < WS_PROTOCOL_VERSION {
    // The signal that decides when the floor can be raised. Logged only for
    // below-current clients, so ordinary traffic stays quiet and this line
    // appearing at all means "someone out there still needs the old behaviour".
    tracing::info!(
      client_protocol,
      server_protocol = WS_PROTOCOL_VERSION,
      "ws: client below current sync protocol"
    );
  }

  // One membership query, not two: `ensure_workspace_member` is this same
  // SELECT with the role discarded, and "not a member" is NotFound either way.
  let role = workspace_role(&state.db, workspace_id, user_id)
    .await?
    .ok_or(ApiError::NotFound)?;
  let permissions = permissions_for_role(&role);

  // Confirm the document exists in this workspace before upgrading, so an
  // invalid id fails as a clean HTTP error rather than a dropped socket.
  store::fetch_document(&state.db, workspace_id, document_id)
    .await?
    .ok_or(ApiError::NotFound)?;

  // Route `e2ee_v1` workspaces onto the isolated `e2ee.*` ciphertext loop and
  // refuse legacy clients that did not opt into `e2ee=1` with 426 Upgrade Required.
  let ws_e2ee: (String, i32, bool) = sqlx::query_as(
    "SELECT encryption_mode, e2ee_key_epoch, e2ee_allow_web_unlock FROM workspaces WHERE id = $1",
  )
  .bind(workspace_id)
  .fetch_one(&state.db)
  .await?;
  if ws_e2ee.0 == mica_api_types::e2ee::ENCRYPTION_MODE_E2EE_V1 {
    if query.e2ee != Some(1) {
      return Err(ApiError::UpgradeRequired(
        "E2EE_CLIENT_REQUIRED",
        "this workspace is end-to-end encrypted; upgrade your client to open it".into(),
      ));
    }
    let is_web = query
      .client
      .as_deref()
      .is_some_and(|c| c.eq_ignore_ascii_case("web"))
      || crate::routes::e2ee::is_web_client_request(&headers);
    if is_web && !ws_e2ee.2 {
      return Err(ApiError::ForbiddenCode(
        "E2EE_WEB_UNLOCK_DISABLED",
        "browser unlocking is disabled for this encrypted workspace".into(),
      ));
    }
    let key_epoch = ws_e2ee.1;
    return Ok(capped_socket(upgrade).on_upgrade(move |socket| {
      crate::routes::e2ee::ws_e2ee::run_e2ee_connection(
        socket,
        state,
        workspace_id,
        document_id,
        user_id,
        key_epoch,
        token_exp,
      )
    }));
  }

  Ok(capped_socket(upgrade).on_upgrade(move |socket| {
    run_connection(
      socket,
      state,
      workspace_id,
      document_id,
      user_id,
      permissions,
      token_exp,
    )
  }))
}

/// `GET /ws/workspaces/{workspace_id}/views` — "the sidebar tree changed" pings.
///
/// One socket per open sidebar. The only thing it ever carries downstream is
/// `{"type":"views_changed"}`, emitted whenever any writer touches this
/// workspace's `views` rows (a Postgres trigger, migration 0025, forwarded by
/// [`views_change_listener`]) — including writers that are not this client:
/// MCP, the CLI, another device. The client answers with its existing
/// ETag-guarded tree refetch, so a ping that changed nothing it can see costs
/// one 304.
///
/// Same auth as [`document_socket`], minus the protocol-version gate: that gate
/// exists for the SYNC protocol's envelope negotiation, and this socket has no
/// envelopes to negotiate — its one message kind is its whole contract.
pub async fn views_socket(
  State(state): State<AppState>,
  Path(workspace_id): Path<Uuid>,
  Query(query): Query<ConnectQuery>,
  headers: HeaderMap,
  upgrade: WebSocketUpgrade,
) -> ApiResult<Response> {
  if !crate::origin::origin_allowed(&state.config, &headers) {
    return Err(ApiError::Forbidden);
  }
  let token = token_from_request(&headers, query.token.as_deref()).ok_or(ApiError::Unauthorized)?;
  let (user_id, token_exp) = session_from_token(&state, &token)?;
  ensure_workspace_member(&state.db, workspace_id, user_id).await?;

  Ok(capped_socket(upgrade).on_upgrade(move |socket| {
    run_views_connection(socket, state, workspace_id, user_id, token_exp)
  }))
}

/// Whether this connection's user is still a member of the workspace — the
/// question the views socket's periodic re-check asks. The document socket's
/// equivalent is [`current_write_permissions`], which needs the role too.
///
/// A database error reads as "still a member" on purpose (fail open, matching
/// the document socket's re-check): a blip must not close every live sidebar,
/// and the next tick retries.
async fn still_a_member(db: &sqlx::PgPool, workspace_id: Uuid, user_id: Uuid) -> bool {
  matches!(workspace_role(db, workspace_id, user_id).await, Ok(Some(_)))
}

async fn run_views_connection(
  mut socket: WebSocket,
  state: AppState,
  workspace_id: Uuid,
  user_id: Uuid,
  token_exp: u64,
) {
  let connection_id = Uuid::new_v4();
  let room = state.views_hub.join(workspace_id);
  let mut events = room.subscribe();

  // Same two rules as the document socket, because this socket has the same
  // property it does: it outlives the checks that let it in. The token's own
  // expiry bounds the socket, and membership is re-checked on a timer —
  // without that second half, a member removed from the workspace kept
  // learning that a workspace they no longer had access to was changing,
  // until their token expired (issue #40).
  let expiry =
    tokio::time::sleep(time_left(token_exp, SystemTime::now()).unwrap_or(Duration::ZERO));
  tokio::pin!(expiry);
  let mut membership = tokio::time::interval_at(
    tokio::time::Instant::now() + MEMBERSHIP_RECHECK,
    MEMBERSHIP_RECHECK,
  );

  loop {
    tokio::select! {
      _ = membership.tick() => {
        // Fan-out never consults the database, so without this arm the ping
        // kept reaching a removed member for the life of their token — the
        // same hole the document socket closed for live edits in
        // `run_connection`.
        if !still_a_member(&state.db, workspace_id, user_id).await {
          let _ = socket
            .send(Message::Close(Some(CloseFrame {
              code: WS_CLOSE_NOT_A_MEMBER,
              reason: "no longer a member of this workspace".into(),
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
      incoming = socket.recv() => {
        match incoming {
          Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
          // Downstream-only: nothing a client says here means anything.
          Some(Ok(_)) => {}
        }
      }
      broadcast = events.recv() => {
        match broadcast {
          Ok(message) => {
            // The origin filter is moot in practice — the listener broadcasts
            // as nil, never as a connection id — and that is deliberate: even
            // the connection whose OWN action caused the ping wants its tree
            // refreshed (its REST reply carried the page, not the tree).
            if message.origin != connection_id
              && socket.send(Message::Text(message.text.to_string().into())).await.is_err()
            {
              break;
            }
          }
          // Lagged is fine HERE, unlike on the sync socket: this message is a
          // bell, not state — one bell after N missed bells rings just as
          // well, and the refetch it triggers reads the current tree anyway.
          Err(RecvError::Lagged(_)) => {
            if socket
              .send(Message::Text(VIEWS_CHANGED_EVENT.to_string().into()))
              .await
              .is_err()
            {
              break;
            }
          }
          Err(RecvError::Closed) => break,
        }
      }
    }
  }
}

/// The one message [`views_socket`] ever sends.
pub const VIEWS_CHANGED_EVENT: &str = r#"{"type":"views_changed"}"#;

/// Forward Postgres `views` change notifications (migration 0025) to the
/// per-workspace rooms. Spawned once at startup; runs for the life of the
/// process.
///
/// LISTEN/NOTIFY rather than a broadcast call in every mutating route: the
/// mutation surface is a dozen routes and growing, and one forgotten site is a
/// silently stale tree — the N-places problem `docs/dev/lessons.md` #2 exists to
/// warn about. The trigger sees every writer of the table, this task is the
/// single bridge, and the rooms only fan out.
///
/// Notifications carry no queue: whatever fired while the listener's connection
/// was down is gone. So after every (re)connect it pings all ACTIVE rooms once
/// — each client's ETag refetch turns a false alarm into a 304, which is what
/// makes over-notifying safe and under-notifying the only real failure here.
pub async fn views_change_listener(state: AppState) {
  loop {
    let mut listener = match sqlx::postgres::PgListener::connect_with(&state.db).await {
      Ok(listener) => listener,
      Err(error) => {
        tracing::warn!(%error, "views-change listener: connect failed; retrying");
        tokio::time::sleep(Duration::from_secs(5)).await;
        continue;
      }
    };
    if let Err(error) = listener.listen("mica_views_changed").await {
      tracing::warn!(%error, "views-change listener: LISTEN failed; retrying");
      tokio::time::sleep(Duration::from_secs(5)).await;
      continue;
    }

    for workspace_id in state.views_hub.active_ids() {
      state.views_hub.broadcast_if_active(
        workspace_id,
        Uuid::nil(),
        Arc::from(VIEWS_CHANGED_EVENT),
      );
    }

    loop {
      match listener.recv().await {
        Ok(notification) => {
          let Ok(workspace_id) = notification.payload().parse::<Uuid>() else {
            tracing::warn!(
              payload = notification.payload(),
              "views-change listener: non-uuid payload"
            );
            continue;
          };
          state.views_hub.broadcast_if_active(
            workspace_id,
            Uuid::nil(),
            Arc::from(VIEWS_CHANGED_EVENT),
          );
        }
        Err(error) => {
          tracing::warn!(%error, "views-change listener: connection lost; reconnecting");
          break;
        }
      }
    }
  }
}

/// Close code when the user was removed from the workspace mid-session.
pub(crate) const WS_CLOSE_NOT_A_MEMBER: u16 = 4403;

/// How often an open socket — document or views — re-checks its user's
/// membership. Bounds how long a removed member keeps receiving broadcasts.
const MEMBERSHIP_RECHECK: Duration = Duration::from_secs(30);

/// How long this socket may live, from `exp`.
///
/// Returns `None` when the deadline has already passed — the caller closes at
/// once rather than arming a timer for the past. Clock skew is not corrected
/// for: `exp` was already validated at the upgrade by the same clock, so a
/// socket can only be here if this machine thought the token was live.
fn time_left(exp_unix: u64, now: SystemTime) -> Option<Duration> {
  let now_unix = now.duration_since(UNIX_EPOCH).ok()?.as_secs();
  exp_unix
    .checked_sub(now_unix)
    .filter(|secs| *secs > 0)
    .map(Duration::from_secs)
}

/// Resolve the client's announced protocol version against the server's floor.
///
/// Absent means 0 — a client older than the parameter itself. `client_too_old`
/// is a stable machine code, deliberately distinct from an auth failure, so the
/// client can tell the user to update instead of to sign in again.
fn check_protocol(announced: Option<u32>, floor: u32) -> ApiResult<u32> {
  let client_protocol = announced.unwrap_or(0);
  if client_protocol < floor {
    return Err(ApiError::BadRequestCode(
      "client_too_old",
      format!(
        "client speaks sync protocol {client_protocol}; this server requires at least {floor}"
      ),
    ));
  }
  Ok(client_protocol)
}

async fn run_connection(
  mut socket: WebSocket,
  state: AppState,
  workspace_id: Uuid,
  document_id: Uuid,
  user_id: Uuid,
  permissions: DocumentPermissions,
  token_exp: u64,
) {
  // Held for the life of the connection; the gauge comes back down on drop, so
  // it stays right whichever way this function leaves — normal close, error
  // return, or panic.
  let _ws_metric = crate::metrics::METRICS.ws_connected();
  let connection_id = Uuid::new_v4();
  let room = state.hub.join(document_id);
  let mut events = room.subscribe();
  let mut presence_events = room.subscribe_presence();

  if send_bootstrap(
    &mut socket,
    &state,
    &room,
    workspace_id,
    document_id,
    connection_id,
    permissions,
  )
  .await
  .is_err()
  {
    return;
  }

  // The socket outlives the token check that let it in, so it carries its own
  // deadline. Armed once: `sleep` is not reset by traffic, which is the point —
  // a busy socket must not be able to hold an expired session open forever.
  let expiry =
    tokio::time::sleep(time_left(token_exp, SystemTime::now()).unwrap_or(Duration::ZERO));
  tokio::pin!(expiry);
  // Broadcast fan-out never consults the database, so without this a member
  // removed from the workspace kept RECEIVING every live edit on an open
  // socket until the token expired (writes and pulls re-check on their own).
  let mut membership = tokio::time::interval_at(
    tokio::time::Instant::now() + MEMBERSHIP_RECHECK,
    MEMBERSHIP_RECHECK,
  );

  loop {
    tokio::select! {
      _ = membership.tick() => {
        if matches!(
          current_write_permissions(&state.db, workspace_id, user_id).await,
          Ok(None)
        ) {
          let _ = socket
            .send(Message::Close(Some(CloseFrame {
              code: WS_CLOSE_NOT_A_MEMBER,
              reason: "no longer a member of this workspace".into(),
            })))
            .await;
          break;
        }
      }
      () = &mut expiry => {
        // Best-effort: the client may already be gone, and there is nothing to
        // do about it if the frame does not land.
        let _ = socket
          .send(Message::Close(Some(CloseFrame {
            code: WS_CLOSE_TOKEN_EXPIRED,
            reason: "token expired".into(),
          })))
          .await;
        break;
      }
      incoming = socket.recv() => {
        match incoming {
          Some(Ok(Message::Text(text))) => {
            let replies = handle_client_message(
              text.as_str(),
              &state,
              &room,
              connection_id,
              user_id,
              workspace_id,
              document_id,
            )
            .await;
            if send_all(&mut socket, replies).await.is_err() {
              break;
            }
          }
          Some(Ok(Message::Close(_))) | None => break,
          Some(Ok(_)) => {} // Ping/Pong handled by axum; Binary is unused.
          Some(Err(_)) => break,
        }
      }
      broadcast = events.recv() => {
        match broadcast {
          Ok(message) => {
            // Skip our own echoes; the originator gets a direct ack instead.
            if message.origin != connection_id
              && socket
                .send(Message::Text(message.text.to_string().into()))
                .await
                .is_err()
            {
              break;
            }
          }
          Err(RecvError::Lagged(_)) => {
            crate::metrics::METRICS.lag_notice();
            let notice = json!({
              "type": "error",
              "code": "client_out_of_date",
              "message": "missed updates; reload the document to resync",
            });
            if socket
              .send(Message::Text(notice.to_string().into()))
              .await
              .is_err()
            {
              break;
            }
          }
          Err(RecvError::Closed) => break,
        }
      }
      presence = presence_events.recv() => {
        match presence {
          Ok(message) => {
            if message.origin != connection_id
              && socket
                .send(Message::Text(message.text.to_string().into()))
                .await
                .is_err()
            {
              break;
            }
          }
          // Presence is ephemeral (cursors / live board drag previews): skip
          // missed frames silently without kicking or resyncing the client.
          Err(RecvError::Lagged(_)) => {}
          Err(RecvError::Closed) => break,
        }
      }
    }
  }

  if room.remove_presence(connection_id).is_some() {
    let leave = json!({
      "type": "presence.leave",
      "document_id": document_id,
      "connection_id": connection_id,
      "user_id": user_id,
    });
    room.broadcast_presence(connection_id, Arc::from(leave.to_string()));
  }
}

async fn send_bootstrap(
  socket: &mut WebSocket,
  state: &AppState,
  room: &Room,
  workspace_id: Uuid,
  document_id: Uuid,
  connection_id: Uuid,
  permissions: DocumentPermissions,
) -> Result<(), ()> {
  let document = store::fetch_document(&state.db, workspace_id, document_id)
    .await
    .map_err(|_| ())?
    .ok_or(())?;
  // `snapshot` is vestigial: this socket carries yrs updates, and the client
  // reads only `connection_id` out of this frame. Since S4 stopped
  // writing `document_snapshots` there is usually nothing to put here, and
  // failing the whole bootstrap over its absence — as this did — would close the
  // socket on every document created from then on. Send null and move on;
  // dropping the field outright is a wire change that buys nothing.
  let bootstrap = json!({
    "type": "document.bootstrap",
    "document_id": document_id,
    "connection_id": connection_id,
    "server_seq": document.current_seq,
    "snapshot": serde_json::Value::Null,
    "permissions": permissions,
  });
  socket
    .send(Message::Text(bootstrap.to_string().into()))
    .await
    .map_err(|_| ())?;

  let presence_state = json!({
    "type": "presence.state",
    "document_id": document_id,
    "presences": room.presences(),
  });
  socket
    .send(Message::Text(presence_state.to_string().into()))
    .await
    .map_err(|_| ())
}

/// Per-message context shared by every handler arm: who is talking, on which
/// socket, in which room/document.
struct ClientCtx<'a> {
  state: &'a AppState,
  room: &'a Room,
  connection_id: Uuid,
  user_id: Uuid,
  workspace_id: Uuid,
  document_id: Uuid,
}

/// Handle one client frame.
///
/// Deliberately does NOT receive the connection's cached `DocumentPermissions`.
/// It used to, and both write branches checked `permissions.can_write` — a value
/// computed when the socket opened, so a member removed or demoted mid-session
/// kept writing until their token expired. Passing it in again would invite the
/// same mistake back; every write re-reads the role instead (see
/// [`current_write_permissions`]).
#[allow(clippy::too_many_arguments)]
async fn handle_client_message(
  raw: &str,
  state: &AppState,
  room: &Room,
  connection_id: Uuid,
  user_id: Uuid,
  workspace_id: Uuid,
  document_id: Uuid,
) -> Vec<String> {
  let envelope = match serde_json::from_str::<ClientEnvelope>(raw) {
    Ok(envelope) => envelope,
    Err(_) => {
      return vec![error_message(
        None,
        "invalid_message",
        "message is not valid JSON",
      )];
    }
  };
  let ack_id = envelope.id.as_deref();
  let ctx = ClientCtx {
    state,
    room,
    connection_id,
    user_id,
    workspace_id,
    document_id,
  };

  match envelope.kind.as_str() {
    "ping" => vec![json!({ "type": "pong" }).to_string()],
    "presence.update" => handle_presence_update(&ctx, envelope.payload),
    "sync.bootstrap" => handle_sync_bootstrap(&ctx, ack_id, &envelope.payload).await,
    "sync.pull" => handle_sync_pull(&ctx, ack_id, &envelope.payload).await,
    "sync.push" => handle_sync_push(&ctx, ack_id, envelope.payload).await,
    other => vec![error_message(
      ack_id,
      "unknown_type",
      &format!("unsupported message type: {other}"),
    )],
  }
}

/// Largest presence payload a connection may publish. A cursor, selection and
/// display name are well under 1 KiB; without a cap any member could fan
/// megabytes to every peer per message.
const MAX_PRESENCE_BYTES: usize = 4096;

fn handle_presence_update(ctx: &ClientCtx<'_>, payload: Value) -> Vec<String> {
  if payload.to_string().len() > MAX_PRESENCE_BYTES {
    return vec![error_message(
      None,
      "invalid_payload",
      "presence payload too large",
    )];
  }
  // Over budget: dropped silently. It shares the channel with CRDT updates,
  // so a flood would push those out of every peer's receiver.
  if !ctx.room.allow_presence(ctx.connection_id) {
    return Vec::new();
  }
  ctx.room.set_presence(PresenceEntry {
    connection_id: ctx.connection_id,
    user_id: ctx.user_id,
    data: payload.clone(),
  });
  let event = json!({
    "type": "presence.update",
    "document_id": ctx.document_id,
    "connection_id": ctx.connection_id,
    "user_id": ctx.user_id,
    "data": payload,
  });
  ctx
    .room
    .broadcast_presence(ctx.connection_id, Arc::from(event.to_string()));
  Vec::new()
}

/// Re-read the role rather than trusting the connection's copy: a socket
/// outlives the membership it was opened under, so a member removed (or
/// demoted) mid-session would otherwise keep writing until the token expired.
/// `None` = no longer a member at all. Shared by every sync handler — the
/// collaborative keystroke path deserves the same re-check.
async fn require_write_access(
  ctx: &ClientCtx<'_>,
  ack_id: Option<&str>,
) -> Result<DocumentPermissions, Vec<String>> {
  match current_write_permissions(&ctx.state.db, ctx.workspace_id, ctx.user_id).await {
    Ok(Some(permissions)) => Ok(permissions),
    Ok(None) => Err(vec![error_message(
      ack_id,
      "permission_denied",
      "you are no longer a member of this workspace",
    )]),
    Err(error) => Err(vec![error_message(
      ack_id,
      error_code(&error),
      &error.public_message(),
    )]),
  }
}

/// Fast-forward base for a client opening the doc: full yrs state + the rid it
/// is current to. The base is built lazily from the op snapshot on first
/// access, so existing documents work without a migration pass. P4-3: a client
/// that already holds a replica may send its state vector (`sv`, base64) — it
/// then gets the minimal diff instead of the full state (same `sync.base`
/// shape; applying either is the same yrs operation).
async fn handle_sync_bootstrap(
  ctx: &ClientCtx<'_>,
  ack_id: Option<&str>,
  payload: &Value,
) -> Vec<String> {
  // Reads re-check membership too: the socket outlives the membership it was
  // opened under, and a removed member could otherwise pull the whole base.
  if let Err(reply) = require_write_access(ctx, ack_id).await {
    return reply;
  }
  let client_sv = client_sv(payload);
  match sync::bootstrap_base(&ctx.state.db, ctx.document_id).await {
    Ok(base) => vec![base_message(
      &base,
      client_sv.as_deref(),
      ack_id,
      ctx.document_id,
    )],
    Err(error) => vec![error_message(
      ack_id,
      error_code(&error),
      &error.public_message(),
    )],
  }
}

/// Incremental catch-up: every update for this doc after the client's cursor
/// (cold start / offline reconnect). Rooms are per-document, so the cursor is
/// per-document too.
async fn handle_sync_pull(
  ctx: &ClientCtx<'_>,
  ack_id: Option<&str>,
  payload: &Value,
) -> Vec<String> {
  if let Err(reply) = require_write_access(ctx, ack_id).await {
    return reply;
  }
  let since_rid = payload
    .get("since_rid")
    .and_then(Value::as_i64)
    .unwrap_or(0);
  // P4-3: the optional client state vector turns a prune-forced re-bootstrap
  // into a minimal diff instead of a full-doc download.
  let client_sv = client_sv(payload);
  let limit = ctx.state.config.sync_tuning.catch_up_limit;
  match sync::catch_up_document(&ctx.state.db, ctx.document_id, since_rid, limit).await {
    // Cursor fell behind the pruned window → re-bootstrap from the base.
    Ok(sync::CatchUp::Rebootstrap(base)) => {
      vec![base_message(
        &base,
        client_sv.as_deref(),
        ack_id,
        ctx.document_id,
      )]
    }
    Ok(sync::CatchUp::Updates(updates)) => {
      let head = updates.last().map(|u| u.rid).unwrap_or(since_rid);
      let encoded: Vec<Value> = updates
        .iter()
        .map(|u| {
          json!({
            "rid": u.rid,
            "actor_id": u.actor_id,
            "update": STANDARD.encode(&u.payload),
          })
        })
        .collect();
      vec![
        json!({
          "type": "sync.updates",
          "ack_id": ack_id,
          "document_id": ctx.document_id,
          "updates": encoded,
          "head": head,
        })
        .to_string(),
      ]
    }
    Err(error) => vec![error_message(
      ack_id,
      error_code(&error),
      &error.public_message(),
    )],
  }
}

async fn handle_sync_push(
  ctx: &ClientCtx<'_>,
  ack_id: Option<&str>,
  payload: Value,
) -> Vec<String> {
  let live = match require_write_access(ctx, ack_id).await {
    Ok(permissions) => permissions,
    Err(reply) => return reply,
  };
  if !live.can_write {
    return vec![error_message(
      ack_id,
      "permission_denied",
      "you do not have permission to edit this document",
    )];
  }
  let update_b64 = match payload.get("update").and_then(Value::as_str) {
    Some(s) => s.to_string(),
    None => {
      return vec![error_message(
        ack_id,
        "invalid_payload",
        "missing `update` (base64 yrs update)",
      )];
    }
  };
  let update = match STANDARD.decode(update_b64.as_bytes()) {
    Ok(bytes) => bytes,
    Err(_) => {
      return vec![error_message(
        ack_id,
        "invalid_payload",
        "update is not valid base64",
      )];
    }
  };
  // Timed as a whole: the round trip decodes and re-encodes the entire
  // document (the write-amplification entry in docs/plans/roadmap.md), so this
  // histogram is the number that argument has been missing.
  let push_started = std::time::Instant::now();
  let push_result = sync::push_update_checked(
    &ctx.state.db,
    ctx.workspace_id,
    ctx.document_id,
    ctx.user_id,
    &update,
    &ctx.state.config.sync_tuning,
  )
  .await;
  crate::metrics::METRICS.record_push(
    push_started.elapsed().as_secs_f64(),
    update.len(),
    push_result.is_ok(),
  );
  if push_result.is_err() {
    // Red line #1 is "never diverge silently". A refused update used to be
    // a log line only, so there was no curve to alert on before a user
    // noticed their document was wrong.
    crate::metrics::METRICS.integrity_failure("push");
  }
  match push_result {
    Ok(sync::Pushed {
      rid,
      missing_sv,
      words_added,
      words_deleted,
    }) => {
      crate::metrics::METRICS.record_page_edit(words_added, words_deleted);
      // Fan the update out to the rest of the room (already-have-it sender
      // gets only the rid in its ack, below).
      let event = json!({
        "type": "sync.update",
        "document_id": ctx.document_id,
        "rid": rid,
        "actor_id": ctx.user_id,
        "update": update_b64,
      });
      ctx
        .room
        .broadcast(ctx.connection_id, Arc::from(event.to_string()));
      vec![ack_message(
        ack_id,
        ctx.document_id,
        rid,
        missing_sv.as_deref(),
      )]
    }
    Err(error) => vec![error_message(
      ack_id,
      error_code(&error),
      &error.public_message(),
    )],
  }
}

/// Notify connected WebSocket clients of an update accepted through any path.
/// REST writes call this with the nil connection id so every live socket
/// receives the change.
pub fn broadcast_applied_update(
  hub: &mica_app_core::DocumentHub,
  applied: &AppliedUpdate,
  origin: Uuid,
  ack_id: Option<&str>,
) {
  crate::metrics::METRICS.record_page_edit(applied.words_added, applied.words_deleted);
  let text: Arc<str> = Arc::from(accepted_event(applied, ack_id).to_string());
  hub.broadcast_if_active(applied.document.id, origin, text);
  // The same change on the yrs channel: an editor open on this document speaks
  // yrs, not the op-model event above, so without this a REST/MCP write stayed
  // invisible in an open window until it rebootstrapped. Identical shape to a
  // peer's `sync.push` fan-out, so clients need no new handling.
  if let Some(yrs) = &applied.yrs {
    let event = json!({
      "type": "sync.update",
      "document_id": applied.document.id,
      "rid": yrs.rid,
      "actor_id": applied.update.actor_id,
      "update": STANDARD.encode(&yrs.update),
    });
    hub.broadcast_if_active(applied.document.id, origin, Arc::from(event.to_string()));
  }
}

fn accepted_event(applied: &AppliedUpdate, ack_id: Option<&str>) -> Value {
  json!({
    "type": "document.update.accepted",
    "document_id": applied.document.id,
    "server_seq": applied.update.seq,
    "actor_id": applied.update.actor_id,
    "ack_id": ack_id,
    // `block_operations` for every edit this server still writes. Historical
    // rows may also carry `restore_snapshot`: the op-model restore that wrote it
    // was deleted with the rest of the dead op-model history writers, so no new
    // ones appear — real restores go through the yrs-native history routes.
    // Clients that cannot apply a non-`block_operations` kind should rebootstrap.
    "kind": applied.update.update_kind,
    "payload": applied.update.payload,
  })
}

/// P4-3: the client's optional state vector (`sv`, base64) from a
/// sync.bootstrap / sync.pull payload. Undecodable → None (full base fallback).
fn client_sv(payload: &Value) -> Option<Vec<u8>> {
  payload
    .get("sv")
    .and_then(Value::as_str)
    .and_then(|s| STANDARD.decode(s.as_bytes()).ok())
}

/// A `sync.ack`. B11: when the push left the base with pending updates (it
/// depends on history the server lacks), `missing` + `sv` ask the pusher for
/// its diff against the server's state vector — it built the update on that
/// history, so it holds it. Additive: an old client ignores both fields.
fn ack_message(
  ack_id: Option<&str>,
  document_id: Uuid,
  rid: i64,
  missing_sv: Option<&[u8]>,
) -> String {
  let mut ack = json!({
    "type": "sync.ack",
    "ack_id": ack_id,
    "document_id": document_id,
    "rid": rid,
  });
  if let Some(sv) = missing_sv {
    ack["missing"] = json!(true);
    ack["sv"] = json!(STANDARD.encode(sv));
  }
  ack.to_string()
}

/// A `sync.base` frame carrying either the minimal diff for `client_sv` (P4-3,
/// when present and computable) or the full base state. Both are yrs updates —
/// the client applies them identically; `delta` is observability only.
///
/// B11: the frame also carries the server's state vector, and `ahead` when the
/// client's vector shows insertions the server never received — the other half
/// of the y-protocols exchange (each side sends what the other's vector lacks).
/// A client whose acked edits the server later lost (restore from a backup)
/// otherwise keeps them forever and nobody else ever sees them. Additive.
fn base_message(
  base: &sync::YrsBase,
  client_sv: Option<&[u8]>,
  ack_id: Option<&str>,
  document_id: Uuid,
) -> String {
  let diff = client_sv.and_then(|sv| sync::diff_from_base(base, sv));
  let delta = diff.is_some();
  let ahead = client_sv.is_some_and(|sv| sync::client_is_ahead(base, sv));
  json!({
    "type": "sync.base",
    "ack_id": ack_id,
    "document_id": document_id,
    "base": STANDARD.encode(diff.as_deref().unwrap_or(&base.state)),
    "base_rid": base.base_rid,
    "delta": delta,
    "sv": STANDARD.encode(&base.state_vector),
    "ahead": ahead,
  })
  .to_string()
}

fn error_message(ack_id: Option<&str>, code: &str, message: &str) -> String {
  json!({
    "type": "error",
    "ack_id": ack_id,
    "code": code,
    "message": message,
  })
  .to_string()
}

pub(crate) fn error_code(error: &ApiError) -> &'static str {
  match error {
    ApiError::BadRequest(_) => "invalid_operation",
    // Already carries a specific code; hand it through rather than flattening it
    // back to the generic one.
    ApiError::BadRequestCode(code, _) => code,
    ApiError::Unauthorized => "unauthorized",
    ApiError::Forbidden => "permission_denied",
    ApiError::ForbiddenCode(code, _) => code,
    ApiError::UpgradeRequired(code, _) => code,
    ApiError::NotFound => "not_found",
    ApiError::Conflict(_) => "conflict",
    ApiError::ConflictCode(code, _) => code,
    ApiError::Unavailable(_) => "service_unavailable",
    ApiError::Database(_) | ApiError::Migration(_) | ApiError::Internal(_) => "internal",
  }
}

async fn send_all(socket: &mut WebSocket, messages: Vec<String>) -> Result<(), ()> {
  for message in messages {
    socket
      .send(Message::Text(message.into()))
      .await
      .map_err(|_| ())?;
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::routes::auth::SESSION_COOKIE;
  use axum::http::header::{AUTHORIZATION, COOKIE};
  use chrono::Utc;
  use mica_app_core::store::{self, DocumentRecord};
  use serde_json::json;

  /// Operators may explicitly set the floor to 0 for legacy compatibility.
  #[test]
  fn an_explicit_zero_floor_rejects_nobody() {
    assert_eq!(
      check_protocol(None, 0).unwrap(),
      0,
      "a pre-parameter client"
    );
    assert_eq!(check_protocol(Some(1), 0).unwrap(), 1);
    assert_eq!(
      check_protocol(Some(99), 0).unwrap(),
      99,
      "a client newer than us"
    );
  }

  /// Once the floor is raised (op-model retirement S4 removes the REST fallback
  /// that quietly caught old clients), a client below it must be turned away
  /// with a code it can act on — not left to fail later in ways neither side
  /// can explain.
  #[test]
  fn a_raised_floor_turns_old_clients_away_by_code() {
    let error = check_protocol(None, 1).unwrap_err();
    match error {
      ApiError::BadRequestCode(code, _) => assert_eq!(code, "client_too_old"),
      other => panic!("expected a machine code the client can branch on, got {other:?}"),
    }
    assert!(
      check_protocol(Some(1), 1).is_ok(),
      "exactly at the floor is fine"
    );
  }

  /// A socket authenticates ONCE, at the upgrade, and then lives as long as it
  /// stays connected — so without this it outlives the token that opened it. The
  /// interesting values are all at the edges: a token that expires in the next
  /// second, and one that expired while the request was in flight.
  #[test]
  fn a_socket_lives_exactly_as_long_as_its_token() {
    let now = UNIX_EPOCH + Duration::from_secs(1_000_000);

    assert_eq!(
      time_left(1_000_060, now),
      Some(Duration::from_secs(60)),
      "a minute of token left is a minute of socket"
    );
    assert_eq!(
      time_left(1_000_001, now),
      Some(Duration::from_secs(1)),
      "one second still counts — rounding it away would let a socket in for free"
    );
  }

  /// Already expired must be `None`, not a huge duration. `u64` subtraction the
  /// other way wraps, and a wrapped deadline is a socket that never closes —
  /// precisely the bug this exists to fix, reintroduced by an arithmetic slip.
  #[test]
  fn an_already_expired_token_gets_no_time_at_all() {
    let now = UNIX_EPOCH + Duration::from_secs(1_000_000);

    assert_eq!(time_left(1_000_000, now), None, "expiring exactly now");
    assert_eq!(time_left(999_999, now), None, "expired a second ago");
    assert_eq!(time_left(0, now), None, "an absent/zero exp is not forever");
  }

  /// The client branches on this number to tell "get a fresh token" apart from
  /// "the server is unreachable" — the two call for opposite reactions, and
  /// backing off harder does not bring an expired token back.
  #[test]
  fn the_expiry_close_code_is_in_the_application_range() {
    assert_eq!(WS_CLOSE_TOKEN_EXPIRED, 4401);
    assert!(
      (4000..5000).contains(&WS_CLOSE_TOKEN_EXPIRED),
      "4000-4999 is the application's own range; below it is reserved and \
       clients may not see the code at all"
    );
  }

  /// The client announces the same number the server calls current. They live in
  /// two crates and drift silently; this is the cheapest place to notice.
  #[test]
  fn the_current_version_is_one() {
    assert_eq!(
      WS_PROTOCOL_VERSION, 1,
      "bump WS_PROTOCOL_VERSION in crates/mica-client in the same commit"
    );
  }

  #[test]
  fn default_floor_rejects_unversioned_clients_and_accepts_current_protocol() {
    let floor = mica_infra::config::ws_protocol_floor(None);
    for announced in [None, Some(0)] {
      assert!(matches!(
        check_protocol(announced, floor),
        Err(ApiError::BadRequestCode("client_too_old", _))
      ));
    }
    assert_eq!(
      check_protocol(Some(WS_PROTOCOL_VERSION), floor).unwrap(),
      WS_PROTOCOL_VERSION
    );
  }

  fn sample_applied() -> AppliedUpdate {
    let now = Utc::now();
    let document_id = Uuid::from_u128(1);
    AppliedUpdate {
      document: DocumentRecord {
        id: document_id,
        workspace_id: Uuid::from_u128(2),
        root_block_id: "root".to_string(),
        current_seq: 5,
        created_by: Uuid::from_u128(3),
        created_at: now,
        updated_at: now,
      },
      snapshot: store::AppliedContent {
        version_seq: 5,
        schema_version: 1,
        payload: json!({ "schema_version": 1 }),
      },
      update: store::AppliedOperations {
        seq: 5,
        actor_id: Uuid::from_u128(3),
        update_kind: "block_operations",
        payload: json!({ "operations": [] }),
      },
      // These tests cover the op-model `accepted_event` shape only; the yrs
      // half is exercised against a real database in app-core's sync_pg.
      yrs: None,
      words_added: 0,
      words_deleted: 0,
    }
  }

  #[test]
  fn accepted_event_carries_seq_and_ack() {
    let event = accepted_event(&sample_applied(), Some("client-1"));
    assert_eq!(event["type"], "document.update.accepted");
    assert_eq!(event["server_seq"], 5);
    assert_eq!(event["ack_id"], "client-1");
    assert_eq!(event["kind"], "block_operations");
    assert_eq!(event["payload"]["operations"], json!([]));
  }

  // P4-3: the sv glue between the WS layer and sync::diff_from_base. The
  // reconciliation math itself is covered in app-core; here we pin the frame
  // shape + fallback decisions the client contract depends on.
  #[test]
  fn client_sv_decodes_base64_and_rejects_garbage() {
    use base64::Engine;
    let sv = STANDARD.encode([1u8, 2, 3]);
    assert_eq!(client_sv(&json!({ "sv": sv })), Some(vec![1u8, 2, 3]));
    // Absent / non-string / non-base64 → None (full-base path).
    assert_eq!(client_sv(&json!({})), None);
    assert_eq!(client_sv(&json!({ "sv": 5 })), None);
    assert_eq!(client_sv(&json!({ "sv": "!!!not base64!!!" })), None);
  }

  #[test]
  fn base_message_sends_delta_only_when_sv_yields_one() {
    use mica_core::{Block, MicaDoc};
    let doc = MicaDoc::from_blocks(
      "r",
      &[
        Block::new("r", "page").with_children(vec!["a".into()]),
        Block::new("a", "paragraph").with_text("hello world"),
      ],
    );
    let base = sync::YrsBase {
      state: doc.encode_state(),
      state_vector: doc.state_vector(),
      base_rid: 7,
      word_count: None,
    };
    let doc_id = Uuid::from_u128(1);

    // No sv → full base, delta=false, base bytes are the full state.
    let full: Value = serde_json::from_str(&base_message(&base, None, Some("c1"), doc_id)).unwrap();
    assert_eq!(full["type"], "sync.base");
    assert_eq!(full["delta"], false);
    assert_eq!(full["base_rid"], 7);
    assert_eq!(full["ack_id"], "c1");
    let full_bytes = STANDARD.decode(full["base"].as_str().unwrap()).unwrap();
    assert_eq!(full_bytes, base.state);

    // A brand-new client's empty sv → the diff equals the full state (nothing to
    // trim), delta=true. A warm client that already holds the state → a strictly
    // smaller diff. Either way the client applies it as an ordinary yrs update.
    let empty_sv = MicaDoc::from_blocks("r", &[]).state_vector();
    let delta: Value =
      serde_json::from_str(&base_message(&base, Some(&empty_sv), None, doc_id)).unwrap();
    assert_eq!(delta["delta"], true);
    let delta_bytes = STANDARD.decode(delta["base"].as_str().unwrap()).unwrap();
    let mut applied =
      MicaDoc::from_update(&empty_sv).unwrap_or_else(|_| MicaDoc::from_blocks("r", &[]));
    applied.apply_update(&delta_bytes).unwrap();
    assert_eq!(applied.to_blocks(), doc.to_blocks());

    // A warm client that already has everything → the diff is smaller than the
    // full base (the P4-3 win).
    let warm_sv = base.state_vector.clone();
    let warm: Value =
      serde_json::from_str(&base_message(&base, Some(&warm_sv), None, doc_id)).unwrap();
    let warm_bytes = STANDARD.decode(warm["base"].as_str().unwrap()).unwrap();
    assert!(warm_bytes.len() < base.state.len());

    // Garbage sv → diff_from_base returns None → full-base fallback (delta=false).
    let bad: Value = serde_json::from_str(&base_message(
      &base,
      Some(b"not a state vector"),
      None,
      doc_id,
    ))
    .unwrap();
    assert_eq!(bad["delta"], false);

    // B11: the server's vector always rides along; `ahead` only when the client
    // holds insertions the base never received.
    assert_eq!(
      STANDARD.decode(full["sv"].as_str().unwrap()).unwrap(),
      base.state_vector
    );
    assert_eq!(full["ahead"], false);
    assert_eq!(warm["ahead"], false);
    let mut edited = MicaDoc::from_update(&base.state).unwrap();
    edited.text_insert("a", 0, "oh ");
    let ahead: Value = serde_json::from_str(&base_message(
      &base,
      Some(&edited.state_vector()),
      None,
      doc_id,
    ))
    .unwrap();
    assert_eq!(ahead["ahead"], true);
  }

  /// B11: an ack only asks for history when the push left something pending;
  /// otherwise it is byte-for-byte the frame old clients already parse.
  #[test]
  fn ack_asks_for_history_only_when_missing() {
    let doc_id = Uuid::from_u128(1);
    let plain: Value = serde_json::from_str(&ack_message(Some("3"), doc_id, 9, None)).unwrap();
    assert_eq!(
      plain,
      json!({"type":"sync.ack","ack_id":"3","document_id":doc_id,"rid":9})
    );
    let asking: Value =
      serde_json::from_str(&ack_message(Some("3"), doc_id, 9, Some(&[1, 2]))).unwrap();
    assert_eq!(asking["missing"], true);
    assert_eq!(asking["sv"], STANDARD.encode([1u8, 2]));
  }

  /// What lets the web client stop putting a JWT in the URL: the browser
  /// attaches the session cookie to the upgrade request by itself, because the
  /// handshake is an ordinary HTTP request.
  #[test]
  fn token_comes_from_the_cookie_when_there_is_no_header() {
    let mut headers = HeaderMap::new();
    headers.insert(
      COOKIE,
      format!("theme=dark; {SESSION_COOKIE}=cookie-token; other=1")
        .parse()
        .unwrap(),
    );
    let query = ConnectQuery {
      token: None,
      v: None,
      e2ee: None,
      client: None,
    };
    assert_eq!(
      token_from_request(&headers, query.token.as_deref()),
      Some("cookie-token".to_string())
    );
  }

  /// A header is a deliberate act; a cookie is ambient. When both are present
  /// the deliberate one wins — otherwise a stale cookie left in a browser could
  /// silently outrank the credential a caller actually chose to send.
  #[test]
  fn an_explicit_header_outranks_the_cookie() {
    let mut headers = HeaderMap::new();
    headers.insert(AUTHORIZATION, "Bearer header-token".parse().unwrap());
    headers.insert(
      COOKIE,
      format!("{SESSION_COOKIE}=cookie-token").parse().unwrap(),
    );
    let query = ConnectQuery {
      token: None,
      v: None,
      e2ee: None,
      client: None,
    };
    assert_eq!(
      token_from_request(&headers, query.token.as_deref()),
      Some("header-token".to_string())
    );
  }

  /// ...and the cookie outranks the query tail, which only still exists so an
  /// older web build keeps working. Ours no longer writes it.
  #[test]
  fn the_cookie_outranks_the_query_string() {
    let mut headers = HeaderMap::new();
    headers.insert(
      COOKIE,
      format!("{SESSION_COOKIE}=cookie-token").parse().unwrap(),
    );
    let query = ConnectQuery {
      token: Some("query-token".to_string()),
      v: None,
      e2ee: None,
      client: None,
    };
    assert_eq!(
      token_from_request(&headers, query.token.as_deref()),
      Some("cookie-token".to_string())
    );
  }

  /// A `Cookie` header without ours must not be read as "there is a token".
  /// Returning `Some("")` here would turn a missing credential into a malformed
  /// one, which fails later and further away.
  #[test]
  fn an_unrelated_cookie_jar_yields_nothing() {
    let mut headers = HeaderMap::new();
    headers.insert(COOKIE, "theme=dark; locale=zh".parse().unwrap());
    let query = ConnectQuery {
      token: None,
      v: None,
      e2ee: None,
      client: None,
    };
    assert_eq!(token_from_request(&headers, query.token.as_deref()), None);
  }

  #[test]
  fn token_prefers_authorization_header() {
    let mut headers = HeaderMap::new();
    headers.insert(AUTHORIZATION, "Bearer header-token".parse().unwrap());
    let query = ConnectQuery {
      token: Some("query-token".to_string()),
      v: None,
      e2ee: None,
      client: None,
    };
    assert_eq!(
      token_from_request(&headers, query.token.as_deref()),
      Some("header-token".to_string())
    );
  }

  #[test]
  fn token_falls_back_to_query() {
    let headers = HeaderMap::new();
    let query = ConnectQuery {
      token: Some("query-token".to_string()),
      v: None,
      e2ee: None,
      client: None,
    };
    assert_eq!(
      token_from_request(&headers, query.token.as_deref()),
      Some("query-token".to_string())
    );
  }

  #[test]
  fn token_missing_is_none() {
    let headers = HeaderMap::new();
    let query = ConnectQuery {
      token: None,
      v: None,
      e2ee: None,
      client: None,
    };
    assert_eq!(token_from_request(&headers, query.token.as_deref()), None);
  }

  #[test]
  fn invalid_client_message_is_rejected() {
    let envelope = serde_json::from_str::<ClientEnvelope>("not json");
    assert!(envelope.is_err());
  }

  /// P1-05: a write must re-read the caller's role, not trust the connection.
  ///
  /// The socket caches `DocumentPermissions` computed at upgrade, and it is meant
  /// to outlive that decision — it stays open for the length of a token. So a
  /// member removed from the workspace, or demoted to read-only, kept whatever
  /// they had when the socket opened, and a JWT does not re-check anything. The
  /// window was the whole token lifetime.
  ///
  /// This drives `current_write_permissions`, which is the function both write
  /// branches now call before writing. Testing it rather than the frame handler
  /// is a deliberate trade: the handler needs an `AppState` (config, hub, S3,
  /// mailer), and building one here would test the scaffolding more than the
  /// rule. What this covers is the rule — "the role is read NOW" — and the
  /// call sites are covered by the type system, since `handle_client_message` no
  /// longer receives a permissions snapshot at all.
  mod revoked_pg {
    use super::*;
    use sqlx::PgPool;

    /// Skipping with no database is a local convenience; skipping WITH one is a
    /// lie. A set-but-unusable `DATABASE_URL` panics, and in CI a missing one
    /// panics too.
    async fn pool() -> Option<PgPool> {
      let url = mica_infra::test_database_url()?;
      Some(
        PgPool::connect(&url)
          .await
          .expect("DATABASE_URL is set but the connection failed"),
      )
    }

    /// A workspace owned by `owner`, with `member` joined at `role`.
    async fn seed(db: &PgPool, role: &str) -> (Uuid, Uuid, Uuid) {
      let owner = Uuid::new_v4();
      let member = Uuid::new_v4();
      let ws = Uuid::new_v4();
      for u in [owner, member] {
        sqlx::query("INSERT INTO users(id,email,display_name,password_hash) VALUES($1,$2,'T','x')")
          .bind(u)
          .bind(format!("{u}@revoked.test"))
          .execute(db)
          .await
          .unwrap();
      }
      sqlx::query("INSERT INTO workspaces(id,name,owner_id) VALUES($1,'R',$2)")
        .bind(ws)
        .bind(owner)
        .execute(db)
        .await
        .unwrap();
      sqlx::query(
        "INSERT INTO workspace_members(workspace_id,user_id,role) VALUES($1,$2,$3::workspace_role)",
      )
      .bind(ws)
      .bind(member)
      .bind(role)
      .execute(db)
      .await
      .unwrap();
      (ws, owner, member)
    }

    async fn cleanup(db: &PgPool, ws: Uuid, owner: Uuid, member: Uuid) {
      sqlx::query("DELETE FROM workspaces WHERE id=$1")
        .bind(ws)
        .execute(db)
        .await
        .ok();
      for u in [owner, member] {
        sqlx::query("DELETE FROM users WHERE id=$1")
          .bind(u)
          .execute(db)
          .await
          .ok();
      }
    }

    /// THE BUG: the role changes under an open connection, and the next write
    /// must see the new one.
    #[tokio::test]
    async fn a_demoted_member_loses_write_on_the_next_check() {
      let Some(db) = pool().await else { return };
      let (ws, owner, member) = seed(&db, "editor").await;

      // At upgrade: an editor, so the connection would cache can_write = true.
      let before = current_write_permissions(&db, ws, member).await.unwrap();
      assert!(
        before.expect("still a member").can_write,
        "an editor may write, which is what the socket would have cached"
      );

      // Demoted while the socket is open. Nothing tells the socket.
      sqlx::query(
        "UPDATE workspace_members SET role = 'viewer' WHERE workspace_id=$1 AND user_id=$2",
      )
      .bind(ws)
      .bind(member)
      .execute(&db)
      .await
      .unwrap();

      let after = current_write_permissions(&db, ws, member).await.unwrap();
      assert!(
        !after.expect("still a member").can_write,
        "the re-check must see the demotion; a cached value would still allow the write"
      );

      // Removed entirely: no longer even a member, which the callers report as a
      // distinct message from "member but read-only".
      sqlx::query("DELETE FROM workspace_members WHERE workspace_id=$1 AND user_id=$2")
        .bind(ws)
        .bind(member)
        .execute(&db)
        .await
        .unwrap();
      assert!(
        current_write_permissions(&db, ws, member)
          .await
          .unwrap()
          .is_none(),
        "a removed member reads as None, not as a stale role"
      );

      cleanup(&db, ws, owner, member).await;
    }

    /// The promotion direction, so the test above cannot pass by the query being
    /// broken in a way that always denies.
    #[tokio::test]
    async fn a_promoted_member_gains_write_on_the_next_check() {
      let Some(db) = pool().await else { return };
      let (ws, owner, member) = seed(&db, "viewer").await;

      assert!(
        !current_write_permissions(&db, ws, member)
          .await
          .unwrap()
          .expect("member")
          .can_write,
        "a viewer starts read-only"
      );

      sqlx::query(
        "UPDATE workspace_members SET role = 'editor' WHERE workspace_id=$1 AND user_id=$2",
      )
      .bind(ws)
      .bind(member)
      .execute(&db)
      .await
      .unwrap();

      assert!(
        current_write_permissions(&db, ws, member)
          .await
          .unwrap()
          .expect("member")
          .can_write,
        "and gains write on the next check, without reconnecting"
      );

      cleanup(&db, ws, owner, member).await;
    }

    /// #40: the views socket re-checks membership on the same 30s timer the
    /// document socket uses; `still_a_member` is the predicate that arm runs.
    /// A member removed mid-session must fail it on the NEXT tick, not at
    /// token expiry — which is what the views ping used to wait out.
    #[tokio::test]
    async fn the_views_recheck_drops_a_removed_member_on_the_next_tick() {
      let Some(db) = pool().await else { return };
      let (ws, owner, member) = seed(&db, "editor").await;

      assert!(
        still_a_member(&db, ws, member).await,
        "a live member passes the re-check"
      );

      sqlx::query("DELETE FROM workspace_members WHERE workspace_id=$1 AND user_id=$2")
        .bind(ws)
        .bind(member)
        .execute(&db)
        .await
        .unwrap();

      assert!(
        !still_a_member(&db, ws, member).await,
        "a removed member must fail the views re-check; waiting out the token was the bug"
      );

      cleanup(&db, ws, owner, member).await;
    }
  }
}

/// #43: every mica socket caps one incoming message at
/// [`MAX_INCOMING_MESSAGE`] (axum's default was 64 MiB). This drives the REAL
/// wiring — [`capped_socket`], the exact function the document/views/AI
/// upgrades call — over a live socket: a normal frame survives, one over the
/// cap ends the connection. No database: the handshake is served by a bare
/// echo route, because what is under test is the cap, not the auth in front
/// of it.
///
/// This is why [`capped_socket`] exists as a function at all rather than an
/// inline `.max_message_size(...)` at each upgrade site: an inline test would
/// retype the configuration (a copy that passes whether or not the real
/// sockets carry it), the same trap `insert_registered_user`'s doc records.
#[cfg(test)]
mod message_cap_tests {
  use super::*;
  use axum::Router;
  use axum::routing::get;
  use futures_util::{SinkExt, StreamExt};
  use tokio_tungstenite::tungstenite::Message as ClientMessage;

  async fn echo(upgrade: WebSocketUpgrade) -> Response {
    capped_socket(upgrade).on_upgrade(|mut socket| async move {
      while let Some(Ok(message)) = socket.recv().await {
        if socket.send(message).await.is_err() {
          break;
        }
      }
      // Dropping the socket closes the connection: an oversized frame made
      // `recv` error, the loop leaves, and the peer observes the end.
    })
  }

  /// Bind the echo route on an ephemeral port; returns the client URL and the
  /// server's abort handle.
  async fn serve() -> (String, tokio::task::AbortHandle) {
    let app = Router::new().route("/ws", get(echo));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
      axum::serve(listener, app).await.unwrap();
    });
    (format!("ws://{addr}/ws"), server.abort_handle())
  }

  #[tokio::test]
  async fn an_ordinary_frame_round_trips_through_the_cap() {
    let (url, server) = serve().await;
    let (mut socket, _response) = tokio_tungstenite::connect_async(url).await.unwrap();
    socket
      .send(ClientMessage::text(r#"{"type":"sync.push","payload":{}}"#))
      .await
      .unwrap();
    let echoed = socket.next().await.unwrap().unwrap();
    assert_eq!(
      echoed.into_text().unwrap(),
      r#"{"type":"sync.push","payload":{}}"#
    );
    socket.close(None).await.unwrap();
    server.abort();
  }

  /// The cap itself: one frame past [`MAX_INCOMING_MESSAGE`] ends the
  /// connection instead of being buffered, decoded and re-encoded — the
  /// >200 MB-per-editor amplification #43 records. The boundary itself
  /// (exactly at the cap) is accepted: tungstenite's check is strictly `>`.
  #[tokio::test]
  async fn an_oversized_frame_ends_the_connection() {
    let (url, server) = serve().await;
    let (mut socket, _response) = tokio_tungstenite::connect_async(url).await.unwrap();

    // Just past the cap — not megabytes past, so the test measures the
    // boundary, not how fast it can shovel bytes. The send itself may or may
    // not complete: the server refuses the frame WHILE it is still arriving,
    // so a broken flush is the cap working, not a flake.
    let huge = "x".repeat(MAX_INCOMING_MESSAGE + 1);
    let _ = socket.send(ClientMessage::text(huge)).await;
    match socket.next().await {
      // Every one of these is "the connection ended". The failure #43
      // describes is the opposite: the frame being accepted, processed and
      // echoed — any surviving data message is that.
      None | Some(Err(_)) | Some(Ok(ClientMessage::Close(_))) => {}
      Some(Ok(other)) => panic!("an oversized frame must end the connection, got {other:?}"),
    }
    server.abort();
  }
}
