//! Ephemeral per-turn `127.0.0.1:0` loopback MCP HTTP proxy for local Desktop
//! ACP (Agent Client Protocol) agents.
//!
//! Security guarantees:
//! - Desktop-only (`#[cfg(not(target_arch = "wasm32"))]`); binds strictly to
//!   `127.0.0.1:0` (ephemeral OS-assigned port).
//! - Hard E2EE zero-knowledge boundary: refuses to start when the active
//!   workspace is `e2ee_v1`.
//! - Mints a single-turn random bearer token (`mica_acp_<256-bit>`) that the
//!   spawned ACP agent receives in `mcpServers`; the user's real Mica PAT /
//!   session token is never written to agent config files.
//! - Locally enforces workspace scoping: if an incoming `tools/call` names a
//!   different `workspace_id` than the authorized active workspace, the proxy
//!   rejects it locally with JSON-RPC `-32001` before forwarding.
//! - RAII `Drop` immediately stops the listener thread when the turn ends,
//!   cancels, or the user switches workspace/account.

use crate::i18n::{t, tf};
use serde_json::{Value, json};
use uuid::Uuid;

/// Configuration for launching a per-turn ephemeral loopback MCP proxy.
#[derive(Debug, Clone)]
pub struct EphemeralProxyConfig {
  /// Upstream Mica server origin (e.g. `https://mica.example.com`).
  pub upstream_origin: String,
  /// Upstream Bearer credential (PAT `mica_pat_…` or OAuth token `mica_oat_…`).
  pub upstream_bearer: String,
  /// Active workspace UUID this turn is scoped to.
  pub workspace_id: Uuid,
  /// True when the active workspace is `e2ee_v1` (strictly refused).
  pub is_e2ee_workspace: bool,
}

/// Inspect a JSON-RPC MCP payload and verify any explicit `workspace_id`
/// argument matches `allowed_workspace_id`. Returns `Ok(())` if allowed or
/// `Err(message)` if the call tries to escape into another workspace.
pub fn check_workspace_scope(message: &Value, allowed_workspace_id: Uuid) -> Result<(), String> {
  if message.get("method").and_then(Value::as_str) != Some("tools/call") {
    return Ok(());
  }
  let Some(args) = message
    .pointer("/params/arguments")
    .and_then(Value::as_object)
  else {
    return Ok(());
  };
  if let Some(ws_str) = args.get("workspace_id").and_then(Value::as_str) {
    let parsed =
      Uuid::parse_str(ws_str.trim()).map_err(|_| format!("invalid workspace_id '{ws_str}'"))?;
    if parsed != allowed_workspace_id {
      return Err(format!(
        "ACP proxy scope violation: workspace {parsed} is outside authorized workspace {allowed_workspace_id}"
      ));
    }
  }
  Ok(())
}

/// Build the ACP `session/new` `mcpServers` JSON entry for this proxy.
pub fn acp_mcp_server_entry(endpoint_url: &str, ephemeral_token: &str) -> Value {
  json!({
    "name": "mica-workspace",
    "type": "http",
    "url": endpoint_url,
    "headers": [
      {
        "name": "Authorization",
        "value": format!("Bearer {ephemeral_token}")
      }
    ]
  })
}

#[cfg(not(target_arch = "wasm32"))]
mod desktop {
  use std::io::{BufRead, BufReader, Read, Write};
  use std::net::{SocketAddr, TcpListener, TcpStream};
  use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
  };
  use std::thread::{self, JoinHandle};
  use std::time::Duration;

  use super::*;

  /// Live per-turn loopback HTTP proxy handle. Dropping it stops the listener
  /// immediately.
  pub struct EphemeralMcpProxy {
    addr: SocketAddr,
    ephemeral_token: String,
    shutdown: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
  }

  impl EphemeralMcpProxy {
    /// Start a new ephemeral loopback MCP proxy bound to `127.0.0.1:0`.
    pub fn start(cfg: EphemeralProxyConfig) -> Result<Self, String> {
      if cfg.is_e2ee_workspace {
        return Err(t!("端到端加密工作区（E2EE）禁止启动本地 ACP MCP 代理").to_string());
      }
      let origin = cfg.upstream_origin.trim().trim_end_matches('/').to_string();
      if origin.is_empty() || (!origin.starts_with("http://") && !origin.starts_with("https://")) {
        return Err(t!("请先连接有效的云端 Mica 服务器后再启用工作区 MCP 代理").to_string());
      }
      let bearer = cfg.upstream_bearer.trim().to_string();
      if bearer.is_empty() {
        return Err(
          t!("需要有效的个人 API 令牌（PAT，在「设置 → API 令牌」创建）才能通过代理访问 /mcp")
            .to_string(),
        );
      }

      let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| {
        tf!(
          "无法绑定本地回环端口: {e}",
          "Could not bind a loopback port: {e}"
        )
      })?;
      listener.set_nonblocking(true).map_err(|e| {
        tf!(
          "配置回环监听失败: {e}",
          "Could not set up the loopback listener: {e}"
        )
      })?;
      let addr = listener.local_addr().map_err(|e| {
        tf!(
          "获取回环端口失败: {e}",
          "Could not get the loopback port: {e}"
        )
      })?;

      let ephemeral_token = format!(
        "mica_acp_{}{}",
        Uuid::new_v4().simple(),
        Uuid::new_v4().simple()
      );
      let shutdown = Arc::new(AtomicBool::new(false));
      let shutdown_bg = shutdown.clone();
      let token_bg = ephemeral_token.clone();
      let upstream_url = format!("{origin}/mcp");
      let allowed_ws = cfg.workspace_id;

      let worker = thread::Builder::new()
        .name("mica-acp-mcp-proxy".to_string())
        .spawn(move || {
          while !shutdown_bg.load(Ordering::Relaxed) {
            match listener.accept() {
              Ok((stream, _peer)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
                handle_connection(stream, &token_bg, &upstream_url, &bearer, allowed_ws);
              }
              Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(15));
              }
              Err(_) => break,
            }
          }
        })
        .map_err(|e| {
          tf!(
            "启动代理线程失败: {e}",
            "Could not start the proxy thread: {e}"
          )
        })?;

      Ok(Self {
        addr,
        ephemeral_token,
        shutdown,
        worker: Some(worker),
      })
    }

    pub fn endpoint_url(&self) -> String {
      format!("http://{}/mcp", self.addr)
    }

    pub fn token(&self) -> &str {
      &self.ephemeral_token
    }

    pub fn mcp_server_config(&self) -> Value {
      acp_mcp_server_entry(&self.endpoint_url(), &self.ephemeral_token)
    }
  }

  impl Drop for EphemeralMcpProxy {
    fn drop(&mut self) {
      self.shutdown.store(true, Ordering::SeqCst);
      // Wake listener if needed and join cleanly.
      let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(50));
      if let Some(handle) = self.worker.take() {
        let _ = handle.join();
      }
    }
  }

  fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len()
      && a
        .iter()
        .zip(b.iter())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
  }

  fn write_http_response(stream: &mut TcpStream, status: &str, body: &str) {
    let resp = format!(
      "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
      body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
  }

  fn handle_connection(
    mut stream: TcpStream,
    expected_token: &str,
    upstream_url: &str,
    upstream_bearer: &str,
    allowed_ws: Uuid,
  ) {
    let mut reader = BufReader::new(match stream.try_clone() {
      Ok(s) => s,
      Err(_) => return,
    });
    let mut req_line = String::new();
    if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
      return;
    }
    let parts: Vec<&str> = req_line.split_whitespace().collect();
    if parts.len() < 2 {
      write_http_response(&mut stream, "400 Bad Request", r#"{"error":"bad request"}"#);
      return;
    }
    let (method, path) = (parts[0], parts[1]);
    if path != "/mcp" {
      write_http_response(&mut stream, "404 Not Found", r#"{"error":"not found"}"#);
      return;
    }
    if method != "POST" {
      write_http_response(
        &mut stream,
        "405 Method Not Allowed",
        r#"{"error":"use POST /mcp"}"#,
      );
      return;
    }

    let mut content_length: usize = 0;
    let mut auth_header = String::new();
    loop {
      let mut line = String::new();
      if reader.read_line(&mut line).unwrap_or(0) == 0 {
        break;
      }
      let trimmed = line.trim();
      if trimmed.is_empty() {
        break;
      }
      if let Some((k, v)) = trimmed.split_once(':') {
        if k.eq_ignore_ascii_case("content-length") {
          content_length = v.trim().parse().unwrap_or(0);
        } else if k.eq_ignore_ascii_case("authorization") {
          auth_header = v.trim().to_string();
        }
      }
    }

    let presented = auth_header.strip_prefix("Bearer ").unwrap_or("");
    if !constant_time_eq(presented.as_bytes(), expected_token.as_bytes()) {
      write_http_response(
        &mut stream,
        "401 Unauthorized",
        r#"{"error":"invalid ephemeral proxy token"}"#,
      );
      return;
    }
    if content_length > 2 * 1024 * 1024 {
      write_http_response(
        &mut stream,
        "413 Payload Too Large",
        r#"{"error":"body too large"}"#,
      );
      return;
    }

    let mut body = vec![0u8; content_length];
    if content_length > 0 && reader.read_exact(&mut body).is_err() {
      write_http_response(
        &mut stream,
        "400 Bad Request",
        r#"{"error":"incomplete body"}"#,
      );
      return;
    }

    let Ok(msg) = serde_json::from_slice::<Value>(&body) else {
      write_http_response(
        &mut stream,
        "400 Bad Request",
        r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"parse error"}}"#,
      );
      return;
    };

    if let Err(reason) = check_workspace_scope(&msg, allowed_ws) {
      let id = msg.get("id").cloned().unwrap_or(Value::Null);
      let err_json = json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": -32001, "message": reason }
      });
      write_http_response(&mut stream, "403 Forbidden", &err_json.to_string());
      return;
    }

    match crate::net::CloudConnector::forward_mcp_jsonrpc_blocking(
      upstream_url,
      upstream_bearer,
      &msg,
    ) {
      Ok(reply) => {
        write_http_response(&mut stream, "200 OK", &reply);
      }
      Err(err) => {
        let err_json = json!({
          "jsonrpc": "2.0",
          "id": msg.get("id").cloned().unwrap_or(Value::Null),
          "error": { "code": -32603, "message": format!("upstream /mcp failed: {err}") }
        });
        write_http_response(&mut stream, "502 Bad Gateway", &err_json.to_string());
      }
    }
  }
}

#[cfg(not(target_arch = "wasm32"))]
pub use desktop::EphemeralMcpProxy;

#[cfg(target_arch = "wasm32")]
pub struct EphemeralMcpProxy;

#[cfg(target_arch = "wasm32")]
impl EphemeralMcpProxy {
  pub fn start(_cfg: EphemeralProxyConfig) -> Result<Self, String> {
    Err(t!("Web 端不支持本地 ACP 回环代理，请使用桌面端 Mica").to_string())
  }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
  use super::*;
  use std::io::{Read, Write};
  use std::net::TcpStream;

  #[test]
  fn e2ee_workspace_is_strictly_refused_by_ephemeral_proxy() {
    let err = EphemeralMcpProxy::start(EphemeralProxyConfig {
      upstream_origin: "https://mica.example.com".into(),
      upstream_bearer: "mica_pat_test".into(),
      workspace_id: Uuid::new_v4(),
      is_e2ee_workspace: true,
    })
    .err()
    .expect("E2EE must be refused");
    assert!(err.contains("E2EE"));
  }

  #[test]
  fn ephemeral_proxy_enforces_token_and_workspace_scope_and_stops_on_drop() {
    let allowed_ws = Uuid::new_v4();
    let foreign_ws = Uuid::new_v4();
    let proxy = EphemeralMcpProxy::start(EphemeralProxyConfig {
      upstream_origin: "http://127.0.0.1:1".into(),
      upstream_bearer: "mica_pat_test".into(),
      workspace_id: allowed_ws,
      is_e2ee_workspace: false,
    })
    .expect("proxy starts");
    let url = proxy.endpoint_url();
    let addr = url
      .strip_prefix("http://")
      .unwrap()
      .strip_suffix("/mcp")
      .unwrap()
      .to_string();

    // 1. Missing/wrong bearer token -> 401
    let mut s1 = TcpStream::connect(&addr).unwrap();
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    write!(
      s1,
      "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer wrong\r\nContent-Length: {}\r\n\r\n{body}",
      body.len()
    )
    .unwrap();
    let mut resp1 = String::new();
    let _ = s1.read_to_string(&mut resp1);
    assert!(resp1.starts_with("HTTP/1.1 401"), "got {resp1}");

    // 2. Valid token, foreign workspace_id -> 403 locally blocked
    let mut s2 = TcpStream::connect(&addr).unwrap();
    let bad_ws_body = json!({
      "jsonrpc": "2.0",
      "id": 2,
      "method": "tools/call",
      "params": {
        "name": "mica_list_pages",
        "arguments": { "workspace_id": foreign_ws.to_string() }
      }
    })
    .to_string();
    write!(
      s2,
      "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {}\r\nContent-Length: {}\r\n\r\n{bad_ws_body}",
      proxy.token(),
      bad_ws_body.len()
    )
    .unwrap();
    let mut resp2 = String::new();
    let _ = s2.read_to_string(&mut resp2);
    assert!(resp2.starts_with("HTTP/1.1 403"), "got {resp2}");

    // 3. Dropping shuts down listener cleanly
    drop(proxy);
    assert!(TcpStream::connect(&addr).is_err());
  }
}
