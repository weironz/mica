//! Stateless Streamable HTTP JSON-RPC 2.0 dispatcher for `MicaMcp`.
//!
//! Runs the exact same `rmcp` `MicaMcp` server handler over an in-memory
//! `tokio::io::duplex` pipe for a single HTTP request, without compiling any
//! `rmcp` HTTP transport crate/feature. Notifications return `Ok(None)` (caller
//! answers `202 Accepted`); requests return `Ok(Some(jsonrpc_response))`.

use rmcp::ServiceExt;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::MicaMcp;

/// Protocol version advertised for synthetic per-request local handshakes.
const DEFAULT_PROTOCOL_VERSION: &str = "2025-03-26";
/// Per-request in-memory duplex buffer size (64 KiB). `BufReader` / `write_all`
/// stream larger JSON-RPC payloads smoothly across chunks without allocating
/// multi-megabyte buffers per request.
const DUPLEX_BUFFER_BYTES: usize = 64 * 1024;

/// RAII guard that aborts the spawned `rmcp` server task if the HTTP handler
/// future is cancelled (e.g. client disconnect) before normal shutdown.
struct AbortOnDrop(Option<tokio::task::JoinHandle<()>>);

impl AbortOnDrop {
  fn new(handle: tokio::task::JoinHandle<()>) -> Self {
    Self(Some(handle))
  }

  fn abort(&mut self) {
    if let Some(handle) = self.0.take() {
      handle.abort();
    }
  }

  async fn join(mut self) {
    if let Some(handle) = self.0.take() {
      let _ = handle.await;
    }
  }
}

impl Drop for AbortOnDrop {
  fn drop(&mut self) {
    if let Some(handle) = self.0.take() {
      handle.abort();
    }
  }
}

/// Dispatch one JSON-RPC 2.0 message against a fresh `MicaMcp` configured for
/// remote HTTP execution (`allow_local_files = false`).
///
/// - Returns `Ok(None)` when the message is a JSON-RPC notification (no `id`).
/// - Returns `Ok(Some(reply))` for a normal request (`initialize`, `ping`,
///   `tools/list`, `tools/call`, etc.).
/// - Returns `Err(jsonrpc_error_response)` if the message itself is malformed.
pub async fn handle_http_jsonrpc(
  internal_base: String,
  public_base: String,
  pat: String,
  read_only: bool,
  message: Value,
) -> Result<Option<Value>, Value> {
  let Some(obj) = message.as_object() else {
    return Err(jsonrpc_error(
      Value::Null,
      -32600,
      "Invalid Request: expected a JSON object",
    ));
  };
  if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
    let id = obj.get("id").cloned().unwrap_or(Value::Null);
    return Err(jsonrpc_error(
      id,
      -32600,
      "Invalid Request: jsonrpc must be \"2.0\"",
    ));
  }
  let Some(method) = obj.get("method").and_then(Value::as_str) else {
    let id = obj.get("id").cloned().unwrap_or(Value::Null);
    return Err(jsonrpc_error(id, -32600, "Invalid Request: missing method"));
  };

  let id = obj.get("id").cloned();
  // JSON-RPC notification (no id): e.g. `notifications/initialized`.
  let Some(req_id) = id else {
    return Ok(None);
  };

  let server = MicaMcp::new_http(internal_base, public_base.clone(), pat, read_only);
  let (client_io, server_io) = tokio::io::duplex(DUPLEX_BUFFER_BYTES);
  let mut task = AbortOnDrop::new(tokio::spawn(async move {
    let (r, w) = tokio::io::split(server_io);
    if let Ok(running) = server.serve((r, w)).await {
      let _ = running.waiting().await;
    }
  }));

  let (r, mut w) = tokio::io::split(client_io);
  let mut reader = BufReader::new(r);

  if method == "initialize" {
    if write_json_line(&mut w, &message).await.is_err() {
      task.abort();
      return Err(jsonrpc_error(
        req_id,
        -32603,
        "MCP server pipe closed during initialize",
      ));
    }
    let mut reply = read_response_for_id(&mut reader, &req_id).await;
    drop(w);
    drop(reader);
    task.join().await;
    if let Some(ref mut resp) = reply {
      enrich_initialize_server_info(resp, &public_base);
    }
    return reply
      .map(Some)
      .ok_or_else(|| jsonrpc_error(req_id, -32603, "MCP server closed before initialize reply"));
  }

  // Stateless per-request handshake so rmcp accepts `tools/list`, `tools/call`,
  // `ping`, etc. without requiring server-side session state.
  let init_id = json!("__mica_http_init__");
  let init_msg = json!({
    "jsonrpc": "2.0",
    "id": init_id,
    "method": "initialize",
    "params": {
      "protocolVersion": DEFAULT_PROTOCOL_VERSION,
      "capabilities": {},
      "clientInfo": { "name": "mica-http-mcp", "version": env!("CARGO_PKG_VERSION") }
    }
  });
  let initialized_notif = json!({
    "jsonrpc": "2.0",
    "method": "notifications/initialized"
  });

  if write_json_line(&mut w, &init_msg).await.is_err()
    || read_response_for_id(&mut reader, &init_id).await.is_none()
    || write_json_line(&mut w, &initialized_notif).await.is_err()
    || write_json_line(&mut w, &message).await.is_err()
  {
    task.abort();
    return Err(jsonrpc_error(req_id, -32603, "MCP server handshake failed"));
  }

  let reply = read_response_for_id(&mut reader, &req_id).await;
  drop(w);
  drop(reader);
  task.join().await;
  reply
    .map(Some)
    .ok_or_else(|| jsonrpc_error(req_id, -32603, "MCP server closed before sending reply"))
}

/// Attach display `title` and MCP 2025-11-25 / SEP-973 `icons` metadata to
/// `result.serverInfo` on HTTP `initialize` responses using the public origin.
fn enrich_initialize_server_info(reply: &mut Value, public_base: &str) {
  let base = public_base.trim_end_matches('/');
  if !(base.starts_with("https://") || base.starts_with("http://")) {
    return;
  }
  let Some(server_info) = reply
    .get_mut("result")
    .and_then(|r| r.get_mut("serverInfo"))
    .and_then(Value::as_object_mut)
  else {
    return;
  };
  server_info
    .entry("title".to_string())
    .or_insert_with(|| json!("Mica"));
  server_info.entry("icons".to_string()).or_insert_with(|| {
    json!([
      {
        "src": format!("{base}/favicon.svg"),
        "mimeType": "image/svg+xml",
        "sizes": ["any"]
      },
      {
        "src": format!("{base}/favicon.ico"),
        "mimeType": "image/x-icon",
        "sizes": ["48x48", "32x32", "16x16"]
      }
    ])
  });
}

async fn write_json_line(
  w: &mut tokio::io::WriteHalf<tokio::io::DuplexStream>,
  msg: &Value,
) -> std::io::Result<()> {
  let mut line = msg.to_string();
  line.push('\n');
  w.write_all(line.as_bytes()).await?;
  w.flush().await
}

async fn read_response_for_id(
  reader: &mut BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>,
  want_id: &Value,
) -> Option<Value> {
  let mut line = String::new();
  loop {
    line.clear();
    let n = reader.read_line(&mut line).await.ok()?;
    if n == 0 {
      return None;
    }
    let Ok(msg) = serde_json::from_str::<Value>(&line) else {
      continue;
    };
    if msg.get("id") == Some(want_id) {
      return Some(msg);
    }
  }
}

pub fn jsonrpc_error(id: Value, code: i64, message: &str) -> Value {
  json!({
    "jsonrpc": "2.0",
    "id": id,
    "error": {
      "code": code,
      "message": message,
    }
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[tokio::test]
  async fn http_jsonrpc_handles_initialize_notification_tools_list_and_blocks_local_files() {
    let init = handle_http_jsonrpc(
      "http://127.0.0.1:1".into(),
      "https://mica.example.com".into(),
      "mica_pat_test".into(),
      false,
      json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
          "protocolVersion": "2025-03-26",
          "capabilities": {},
          "clientInfo": { "name": "test", "version": "1.0" }
        }
      }),
    )
    .await
    .expect("initialize ok")
    .expect("initialize returns response");
    assert_eq!(init["id"], json!(1));
    assert_eq!(init["result"]["serverInfo"]["name"], json!("mica-mcp"));
    assert_eq!(init["result"]["serverInfo"]["title"], json!("Mica"));
    let icons = init["result"]["serverInfo"]["icons"]
      .as_array()
      .expect("serverInfo.icons must be present");
    assert_eq!(
      icons[0]["src"],
      json!("https://mica.example.com/favicon.svg")
    );
    assert_eq!(icons[0]["mimeType"], json!("image/svg+xml"));
    assert_eq!(
      icons[1]["src"],
      json!("https://mica.example.com/favicon.ico")
    );
    assert_eq!(icons[1]["mimeType"], json!("image/x-icon"));

    let notif = handle_http_jsonrpc(
      "http://127.0.0.1:1".into(),
      "https://mica.example.com".into(),
      "mica_pat_test".into(),
      false,
      json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await
    .expect("notification ok");
    assert!(notif.is_none());

    let listed = handle_http_jsonrpc(
      "http://127.0.0.1:1".into(),
      "https://mica.example.com".into(),
      "mica_pat_test".into(),
      true,
      json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
    )
    .await
    .expect("tools/list ok")
    .expect("tools/list returns response");
    let tools = listed["result"]["tools"].as_array().expect("tools array");
    assert!(
      tools.len() >= 40,
      "expected >=40 tools, got {}",
      tools.len()
    );

    // Remote HTTP MCP must refuse server-local file_path uploads.
    let local_err = handle_http_jsonrpc(
      "http://127.0.0.1:1".into(),
      "https://mica.example.com".into(),
      "mica_pat_test".into(),
      false,
      json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
          "name": "mica_add_image",
          "arguments": {
            "workspace_id": "11111111-1111-4111-8111-111111111111",
            "file_path": "/etc/passwd"
          }
        }
      }),
    )
    .await
    .expect("call returned jsonrpc response")
    .expect("call has reply");
    let text = local_err.to_string();
    assert!(
      text.contains("disabled on remote HTTP MCP"),
      "local file_path must be rejected on HTTP MCP: {text}"
    );
  }

  #[tokio::test]
  async fn abort_on_drop_cancels_spawned_task_on_disconnect() {
    use std::sync::{
      Arc,
      atomic::{AtomicBool, Ordering},
    };
    struct FlagOnDrop(Arc<AtomicBool>);
    impl Drop for FlagOnDrop {
      fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
      }
    }

    let cancelled = Arc::new(AtomicBool::new(false));
    let flag = cancelled.clone();
    let guard = AbortOnDrop::new(tokio::spawn(async move {
      let _marker = FlagOnDrop(flag);
      std::future::pending::<()>().await;
    }));
    tokio::task::yield_now().await;
    drop(guard);
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
      while !cancelled.load(Ordering::SeqCst) {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
      }
    })
    .await
    .expect("AbortOnDrop must cancel pending background task");
  }
}
