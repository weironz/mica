//! Optional localhost-only (`127.0.0.1`) HTTP bridge for Mica Web Clipper
//! to save web pages & images directly into the desktop app's offline SQLite
//! [`VaultStore`] without requiring a cloud server.
//!
//! Security model:
//! - Strictly native desktop only (`#[cfg(not(target_arch = "wasm32"))]`).
//! - Strictly binds `127.0.0.1` (never `0.0.0.0`).
//! - Disabled by default (opt-in via desktop Settings).
//! - Every route except `GET /api/health` requires a constant-time verified
//!   `Authorization: Bearer <local_token>` header, defending against cross-site
//!   requests and DNS rebinding from untrusted web pages.
//! - Mirrors the exact REST contract of `crates/api-server` so the browser
//!   extension needs zero special-case branching to talk to desktop offline mode.

use crate::tf;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use chrono::Utc;
use mica_api_types::View;
use mica_md::{ParseMode, SerializeOptions, parse_body, serialize_body};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::storage::{DEFAULT_ORIGIN, VaultStore};

/// Default loopback port for the desktop offline clipper bridge.
pub const DEFAULT_LOCAL_CLIPPER_PORT: u16 = 27124;

pub const PREF_LOCAL_CLIPPER_ENABLED: &str = "localClipperEnabled";
pub const PREF_LOCAL_CLIPPER_TOKEN: &str = "localClipperToken";
pub const PREF_LOCAL_CLIPPER_PORT: &str = "localClipperPort";

const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;
const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;
const TOKEN_PREFIX: &str = "mica_local_";

pub fn is_local_clipper_enabled(vault: &VaultStore) -> bool {
  vault
    .get_pref(PREF_LOCAL_CLIPPER_ENABLED)
    .is_some_and(|v| v.trim().eq_ignore_ascii_case("true") || v.trim() == "1")
}

pub fn set_local_clipper_enabled(vault: &VaultStore, enabled: bool) -> Result<(), String> {
  vault.set_pref(
    PREF_LOCAL_CLIPPER_ENABLED,
    if enabled { "true" } else { "false" },
  )
}

pub fn local_clipper_port(vault: &VaultStore) -> u16 {
  vault
    .get_pref(PREF_LOCAL_CLIPPER_PORT)
    .and_then(|v| v.trim().parse::<u16>().ok())
    .filter(|&p| p >= 1024)
    .unwrap_or(DEFAULT_LOCAL_CLIPPER_PORT)
}

pub fn generate_local_clipper_token() -> String {
  format!(
    "{TOKEN_PREFIX}{}{}",
    Uuid::new_v4().simple(),
    Uuid::new_v4().simple()
  )
}

pub fn ensure_local_clipper_token(vault: &VaultStore) -> String {
  if let Some(existing) = vault
    .get_pref(PREF_LOCAL_CLIPPER_TOKEN)
    .map(|s| s.trim().to_string())
    .filter(|s| s.len() >= 24)
  {
    return existing;
  }
  let fresh = generate_local_clipper_token();
  let _ = vault.set_pref(PREF_LOCAL_CLIPPER_TOKEN, &fresh);
  fresh
}

pub fn rotate_local_clipper_token(vault: &VaultStore) -> Result<String, String> {
  let fresh = generate_local_clipper_token();
  vault.set_pref(PREF_LOCAL_CLIPPER_TOKEN, &fresh)?;
  Ok(fresh)
}

pub type OnLocalClipCallback = Arc<dyn Fn(Uuid, Uuid) + Send + Sync>;

/// RAII handle owning the loopback HTTP listener thread. Dropping shuts down
/// the listener cleanly and joins the worker thread.
pub struct LocalClipperBridge {
  addr: SocketAddr,
  stop: Arc<AtomicBool>,
  handle: Option<JoinHandle<()>>,
}

impl LocalClipperBridge {
  pub fn start(
    vault: VaultStore,
    token: String,
    port: u16,
    assets_dir: Option<PathBuf>,
    on_clip: Option<OnLocalClipCallback>,
  ) -> Result<Self, String> {
    if token.trim().is_empty() {
      return Err("local clipper token must not be empty".to_string());
    }
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| {
      tf!(
        "无法监听 127.0.0.1:{port}: {e}",
        "Could not listen on 127.0.0.1:{port}: {e}"
      )
    })?;
    let addr = listener
      .local_addr()
      .map_err(|e| format!("failed to read local_addr: {e}"))?;
    listener
      .set_nonblocking(true)
      .map_err(|e| format!("failed to configure listener: {e}"))?;

    let stop = Arc::new(AtomicBool::new(false));
    let stop_worker = Arc::clone(&stop);
    let assets_dir = assets_dir.unwrap_or_else(default_assets_dir);
    let ctx = Arc::new(BridgeContext {
      vault,
      token: token.trim().to_string(),
      assets_dir,
      on_clip,
    });

    let handle = thread::Builder::new()
      .name("mica-local-clipper".to_string())
      .spawn(move || {
        while !stop_worker.load(Ordering::Relaxed) {
          match listener.accept() {
            Ok((stream, _peer)) => {
              let ctx = Arc::clone(&ctx);
              let _ = thread::Builder::new()
                .name("mica-clipper-req".to_string())
                .spawn(move || handle_connection(stream, &ctx));
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
              thread::sleep(Duration::from_millis(25));
            }
            Err(_) => break,
          }
        }
      })
      .map_err(|e| format!("failed to spawn local clipper thread: {e}"))?;

    Ok(Self {
      addr,
      stop,
      handle: Some(handle),
    })
  }

  pub fn addr(&self) -> SocketAddr {
    self.addr
  }

  pub fn base_url(&self) -> String {
    format!("http://127.0.0.1:{}", self.addr.port())
  }
}

impl Drop for LocalClipperBridge {
  fn drop(&mut self) {
    self.stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(100));
    if let Some(handle) = self.handle.take() {
      let _ = handle.join();
    }
  }
}

struct BridgeContext {
  vault: VaultStore,
  token: String,
  assets_dir: PathBuf,
  on_clip: Option<OnLocalClipCallback>,
}

fn default_assets_dir() -> PathBuf {
  dirs_next::data_local_dir()
    .or_else(dirs_next::data_dir)
    .unwrap_or_else(std::env::temp_dir)
    .join("mica")
    .join("local")
    .join("clipper_assets")
}

struct HttpRequest {
  method: String,
  path: String,
  query: HashMap<String, String>,
  headers: HashMap<String, String>,
  body: Vec<u8>,
}

struct HttpResponse {
  status: u16,
  reason: &'static str,
  body: Vec<u8>,
}

impl HttpResponse {
  fn json(status: u16, reason: &'static str, value: &Value) -> Self {
    Self {
      status,
      reason,
      body: serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec()),
    }
  }

  fn err(status: u16, reason: &'static str, code: &str, message: impl Into<String>) -> Self {
    Self::json(
      status,
      reason,
      &json!({ "code": code, "message": message.into() }),
    )
  }
}

fn handle_connection(mut stream: TcpStream, ctx: &BridgeContext) {
  let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
  let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

  let response = match read_request(&mut stream) {
    Ok(req) => route_request(req, ctx),
    Err(resp) => resp,
  };
  let _ = write_response(&mut stream, &response);
}

fn read_request(stream: &mut TcpStream) -> Result<HttpRequest, HttpResponse> {
  let mut reader = BufReader::new(stream);
  let mut request_line = String::new();
  let n = reader
    .read_line(&mut request_line)
    .map_err(|_| HttpResponse::err(400, "Bad Request", "bad_request", "invalid request"))?;
  if n == 0 {
    return Err(HttpResponse::err(
      400,
      "Bad Request",
      "bad_request",
      "empty request",
    ));
  }
  let parts: Vec<&str> = request_line.split_whitespace().collect();
  if parts.len() < 2 {
    return Err(HttpResponse::err(
      400,
      "Bad Request",
      "bad_request",
      "malformed request line",
    ));
  }
  let method = parts[0].to_uppercase();
  let raw_target = parts[1];
  let (path, query) = split_path_and_query(raw_target);

  let mut headers = HashMap::new();
  for _ in 0..64 {
    let mut line = String::new();
    let len = reader
      .read_line(&mut line)
      .map_err(|_| HttpResponse::err(400, "Bad Request", "bad_request", "header read error"))?;
    if len == 0 || line == "\r\n" || line == "\n" {
      break;
    }
    if let Some((k, v)) = line.split_once(':') {
      headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
    }
  }

  let content_len: usize = headers
    .get("content-length")
    .and_then(|v| v.parse::<usize>().ok())
    .unwrap_or(0);
  if content_len > MAX_BODY_BYTES {
    return Err(HttpResponse::err(
      413,
      "Payload Too Large",
      "payload_too_large",
      "request body exceeds 16 MiB",
    ));
  }

  let mut body = vec![0u8; content_len];
  if content_len > 0 {
    reader
      .read_exact(&mut body)
      .map_err(|_| HttpResponse::err(400, "Bad Request", "bad_request", "incomplete body"))?;
  }

  Ok(HttpRequest {
    method,
    path,
    query,
    headers,
    body,
  })
}

fn split_path_and_query(raw: &str) -> (String, HashMap<String, String>) {
  let (path, qs) = match raw.split_once('?') {
    Some((p, q)) => (p, Some(q)),
    None => (raw, None),
  };
  let mut query = HashMap::new();
  if let Some(qs) = qs {
    for pair in qs.split('&') {
      if pair.is_empty() {
        continue;
      }
      let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
      query.insert(percent_decode(k), percent_decode(v));
    }
  }
  (path.to_string(), query)
}

fn percent_decode(input: &str) -> String {
  let bytes = input.as_bytes();
  let mut out = Vec::with_capacity(bytes.len());
  let mut i = 0;
  while i < bytes.len() {
    match bytes[i] {
      b'+' => {
        out.push(b' ');
        i += 1;
      }
      b'%' if i + 2 < bytes.len() => {
        if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
          && let Ok(val) = u8::from_str_radix(hex, 16)
        {
          out.push(val);
          i += 3;
          continue;
        }
        out.push(b'%');
        i += 1;
      }
      b => {
        out.push(b);
        i += 1;
      }
    }
  }
  String::from_utf8_lossy(&out).into_owned()
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
  if a.len() != b.len() {
    return false;
  }
  let mut diff = 0u8;
  for (&x, &y) in a.iter().zip(b.iter()) {
    diff |= x ^ y;
  }
  diff == 0
}

fn is_authorized(req: &HttpRequest, expected: &str) -> bool {
  let Some(auth) = req.headers.get("authorization") else {
    return false;
  };
  let Some(token) = auth.strip_prefix("Bearer ").map(str::trim) else {
    return false;
  };
  constant_time_eq(token.as_bytes(), expected.as_bytes())
}

fn write_response(stream: &mut TcpStream, resp: &HttpResponse) -> std::io::Result<()> {
  let header = format!(
    "HTTP/1.1 {} {}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
    resp.status,
    resp.reason,
    resp.body.len()
  );
  stream.write_all(header.as_bytes())?;
  stream.write_all(&resp.body)?;
  stream.flush()
}

#[derive(Deserialize)]
struct LocalImportMarkdownReq {
  name: String,
  #[serde(default)]
  parent_view_id: Option<Uuid>,
  markdown: String,
  #[serde(default)]
  icon: Option<String>,
}

fn route_request(req: HttpRequest, ctx: &BridgeContext) -> HttpResponse {
  if req.method == "GET" && req.path == "/api/health" {
    return HttpResponse::json(
      200,
      "OK",
      &json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
        "mode": "local_desktop"
      }),
    );
  }

  if !is_authorized(&req, &ctx.token) {
    return HttpResponse::err(
      401,
      "Unauthorized",
      "unauthorized",
      "invalid or missing local clipper token",
    );
  }

  if req.method == "GET" && req.path == "/api/auth/me" {
    return HttpResponse::json(
      200,
      "OK",
      &json!({ "email": "local@desktop", "mode": "local_desktop" }),
    );
  }

  if req.method == "GET" && req.path == "/api/workspaces" {
    let workspaces: Vec<Value> = ctx
      .vault
      .list_workspaces(DEFAULT_ORIGIN)
      .into_iter()
      .map(|(id, name)| {
        json!({
          "id": id,
          "name": name,
          "role": "owner",
          "encryption_mode": "none"
        })
      })
      .collect();
    return HttpResponse::json(200, "OK", &json!({ "workspaces": workspaces }));
  }

  let segs: Vec<&str> = req
    .path
    .trim_matches('/')
    .split('/')
    .filter(|s| !s.is_empty())
    .collect();

  // GET /api/workspaces/{ws}/views
  if req.method == "GET"
    && segs.len() == 4
    && segs[0] == "api"
    && segs[1] == "workspaces"
    && segs[3] == "views"
  {
    let Ok(ws_id) = Uuid::parse_str(segs[2]) else {
      return HttpResponse::err(400, "Bad Request", "bad_request", "invalid workspace_id");
    };
    let views = ctx.vault.list_workspace_views(DEFAULT_ORIGIN, ws_id);
    return HttpResponse::json(200, "OK", &json!({ "views": views }));
  }

  // POST /api/workspaces/{ws}/documents/import/markdown
  if req.method == "POST"
    && segs.len() == 6
    && segs[0] == "api"
    && segs[1] == "workspaces"
    && segs[3] == "documents"
    && segs[4] == "import"
    && segs[5] == "markdown"
  {
    let Ok(ws_id) = Uuid::parse_str(segs[2]) else {
      return HttpResponse::err(400, "Bad Request", "bad_request", "invalid workspace_id");
    };
    return handle_import_markdown(ctx, ws_id, &req.body);
  }

  // POST /api/workspaces/{ws}/documents/{doc}/rehost-image
  if req.method == "POST"
    && segs.len() == 6
    && segs[0] == "api"
    && segs[1] == "workspaces"
    && segs[3] == "documents"
    && segs[5] == "rehost-image"
  {
    let Ok(ws_id) = Uuid::parse_str(segs[2]) else {
      return HttpResponse::err(400, "Bad Request", "bad_request", "invalid workspace_id");
    };
    let Ok(doc_id) = Uuid::parse_str(segs[4]) else {
      return HttpResponse::err(400, "Bad Request", "bad_request", "invalid document_id");
    };
    return handle_rehost_image(ctx, ws_id, doc_id, &req.query, &req.body);
  }

  HttpResponse::err(404, "Not Found", "not_found", "route not found")
}

fn handle_import_markdown(ctx: &BridgeContext, ws_id: Uuid, body: &[u8]) -> HttpResponse {
  let payload: LocalImportMarkdownReq = match serde_json::from_slice(body) {
    Ok(p) => p,
    Err(e) => {
      return HttpResponse::err(
        400,
        "Bad Request",
        "bad_request",
        format!("invalid JSON body: {e}"),
      );
    }
  };

  let name = payload.name.trim();
  if name.is_empty() {
    return HttpResponse::err(400, "Bad Request", "bad_request", "name must not be empty");
  }
  let icon = payload
    .icon
    .as_deref()
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_string);
  if let Some(ref ic) = icon
    && ic.chars().count() > 8
  {
    return HttpResponse::err(400, "Bad Request", "bad_request", "icon is too long");
  }

  // Enforce Mica invariant: `folder` is the ONLY valid parent container.
  if let Some(parent_id) = payload.parent_view_id {
    let views = ctx.vault.list_workspace_views(DEFAULT_ORIGIN, ws_id);
    let parent = views.into_iter().find(|v| v.id == parent_id);
    match parent {
      Some(p) if p.object_type == "folder" => {}
      Some(_) => {
        return HttpResponse::err(
          400,
          "Bad Request",
          "invalid_parent",
          "only a folder may hold children",
        );
      }
      None => {
        return HttpResponse::err(
          404,
          "Not Found",
          "not_found",
          "parent_view_id not found in workspace",
        );
      }
    }
  }

  let view_id = Uuid::new_v4();
  let doc_id = Uuid::new_v4();
  let now = Utc::now();
  let view = View {
    id: view_id,
    workspace_id: ws_id,
    parent_view_id: payload.parent_view_id,
    object_id: doc_id,
    object_type: "document".to_string(),
    name: name.to_string(),
    icon,
    position: format!("z{}", now.timestamp_millis()),
    is_deleted: false,
    created_by: Uuid::nil(),
    created_at: now,
    updated_at: now,
    state_bytes: None,
    encrypted_meta: None,
  };

  if let Err(err) = ctx.vault.save_view(DEFAULT_ORIGIN, &view) {
    return HttpResponse::err(400, "Bad Request", "save_view_failed", err);
  }
  if let Err(err) = ctx
    .vault
    .save_markdown(DEFAULT_ORIGIN, doc_id, &payload.markdown)
  {
    return HttpResponse::err(500, "Internal Server Error", "save_markdown_failed", err);
  }

  // Build snapshot image block references compatible with cloud `import/markdown`
  // so Web Clipper's stage-2 rehost queue works identically against desktop offline mode.
  let parsed = parse_body(&payload.markdown, ParseMode::Document);
  let blocks: Vec<Value> = parsed
    .iter()
    .enumerate()
    .map(|(idx, b)| {
      let mut data = b.data.clone();
      if b.kind == "image"
        && let Some(obj) = data.as_object_mut()
        && !obj.contains_key("url")
        && let Some(src) = obj.get("src").cloned()
      {
        obj.insert("url".to_string(), src);
      }
      json!({
        "id": format!("img-{idx}"),
        "kind": b.kind,
        "data": data,
      })
    })
    .collect();

  if let Some(cb) = &ctx.on_clip {
    cb(ws_id, doc_id);
  }

  HttpResponse::json(
    200,
    "OK",
    &json!({
      "document": { "id": doc_id },
      "view": view,
      "snapshot": {
        "version_seq": 0,
        "schema_version": 1,
        "payload": { "blocks": blocks }
      }
    }),
  )
}

fn handle_rehost_image(
  ctx: &BridgeContext,
  _ws_id: Uuid,
  doc_id: Uuid,
  query: &HashMap<String, String>,
  body: &[u8],
) -> HttpResponse {
  let Some(block_id) = query.get("block_id").map(String::as_str) else {
    return HttpResponse::err(400, "Bad Request", "bad_request", "missing block_id");
  };
  let Some(target_idx) = block_id
    .strip_prefix("img-")
    .and_then(|s| s.parse::<usize>().ok())
  else {
    return HttpResponse::err(400, "Bad Request", "bad_request", "invalid block_id");
  };

  let (bytes, ext) = if !body.is_empty() {
    let fname = query
      .get("file_name")
      .map(String::as_str)
      .unwrap_or("image.png");
    let ext = ext_from_name_or_url(fname).unwrap_or("png");
    (body.to_vec(), ext.to_string())
  } else if let Some(source_url) = query
    .get("source_url")
    .map(|s| s.trim())
    .filter(|s| !s.is_empty())
  {
    match fetch_image_localhost(source_url) {
      Ok(pair) => pair,
      Err(msg) => return HttpResponse::err(400, "Bad Request", "fetch_failed", msg),
    }
  } else {
    return HttpResponse::err(
      400,
      "Bad Request",
      "bad_request",
      "rehost-image requires image bytes or source_url",
    );
  };

  let file_uri = match store_local_asset(&ctx.assets_dir, &bytes, &ext) {
    Ok(u) => u,
    Err(msg) => {
      return HttpResponse::err(500, "Internal Server Error", "asset_store_failed", msg);
    }
  };

  let Some(existing_md) = ctx.vault.load_markdown(DEFAULT_ORIGIN, doc_id) else {
    return HttpResponse::err(404, "Not Found", "not_found", "document not found");
  };
  let mut blocks = parse_body(&existing_md, ParseMode::Document);
  let Some(block) = blocks.get_mut(target_idx) else {
    return HttpResponse::err(404, "Not Found", "not_found", "block not found");
  };
  if block.kind != "image" {
    return HttpResponse::err(400, "Bad Request", "bad_request", "block is not an image");
  }
  if let Some(obj) = block.data.as_object_mut() {
    obj.insert("url".to_string(), json!(file_uri));
    obj.remove("src");
  }
  let front_matter = mica_md::parse(&existing_md, &mica_md::ParseOptions::default())
    .blocks
    .iter()
    .find_map(|b| b.data.get("front_matter")?.as_str().map(str::to_owned))
    .unwrap_or_default();
  let updated_md = mica_editor::join_front_matter(
    &front_matter,
    serialize_body(&blocks, &SerializeOptions::default()),
  );
  if let Err(err) = ctx.vault.save_markdown(DEFAULT_ORIGIN, doc_id, &updated_md) {
    return HttpResponse::err(500, "Internal Server Error", "save_markdown_failed", err);
  }

  HttpResponse::json(200, "OK", &json!({ "ok": true, "url": file_uri }))
}

fn fetch_image_localhost(source_url: &str) -> Result<(Vec<u8>, String), String> {
  if !source_url.starts_with("http://") && !source_url.starts_with("https://") {
    return Err("source_url must be http(s)".to_string());
  }
  let agent = ureq::Agent::config_builder()
    .timeout_global(Some(Duration::from_secs(10)))
    .build()
    .new_agent();
  let resp = agent
    .get(source_url)
    .call()
    .map_err(|e| format!("failed to fetch image: {e}"))?;
  let ct = resp
    .headers()
    .get("content-type")
    .and_then(|v| v.to_str().ok())
    .unwrap_or("")
    .to_ascii_lowercase();
  let mut bytes = Vec::new();
  resp
    .into_body()
    .into_reader()
    .take((MAX_IMAGE_BYTES + 1) as u64)
    .read_to_end(&mut bytes)
    .map_err(|e| format!("failed to read image bytes: {e}"))?;
  if bytes.is_empty() {
    return Err("empty image body".to_string());
  }
  if bytes.len() > MAX_IMAGE_BYTES {
    return Err("image exceeds 20 MiB limit".to_string());
  }
  let ext = if ct.contains("png") {
    "png"
  } else if ct.contains("jpeg") || ct.contains("jpg") {
    "jpg"
  } else if ct.contains("webp") {
    "webp"
  } else if ct.contains("gif") {
    "gif"
  } else if ct.contains("svg") {
    "svg"
  } else {
    ext_from_name_or_url(source_url).unwrap_or("png")
  };
  Ok((bytes, ext.to_string()))
}

fn ext_from_name_or_url(raw: &str) -> Option<&'static str> {
  let lower = raw.to_ascii_lowercase();
  if lower.contains("png") {
    Some("png")
  } else if lower.contains("jpeg") || lower.contains("jpg") {
    Some("jpg")
  } else if lower.contains("webp") {
    Some("webp")
  } else if lower.contains("gif") {
    Some("gif")
  } else if lower.contains("svg") {
    Some("svg")
  } else {
    None
  }
}

fn store_local_asset(dir: &PathBuf, bytes: &[u8], ext: &str) -> Result<String, String> {
  std::fs::create_dir_all(dir)
    .map_err(|e| format!("failed to create assets dir {}: {e}", dir.display()))?;
  let mut hasher = Sha256::new();
  hasher.update(bytes);
  let hash: String = hasher
    .finalize()
    .iter()
    .map(|b| format!("{b:02x}"))
    .collect();
  let path = dir.join(format!("{hash}.{ext}"));
  if !path.exists() {
    std::fs::write(&path, bytes)
      .map_err(|e| format!("failed to write asset {}: {e}", path.display()))?;
  }
  let normalized = path.to_string_lossy().replace('\\', "/");
  if normalized.starts_with('/') {
    Ok(format!("file://{normalized}"))
  } else {
    Ok(format!("file:///{normalized}"))
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::sync::atomic::AtomicUsize;

  fn send_raw(addr: SocketAddr, req: &str) -> (u16, Value) {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream.write_all(req.as_bytes()).unwrap();
    stream.flush().unwrap();
    let mut buf = String::new();
    stream.read_to_string(&mut buf).unwrap();
    let (head, body) = buf.split_once("\r\n\r\n").unwrap();
    let status: u16 = head
      .lines()
      .next()
      .unwrap()
      .split_whitespace()
      .nth(1)
      .unwrap()
      .parse()
      .unwrap();
    (status, serde_json::from_str(body).unwrap())
  }

  #[test]
  fn loopback_bridge_enforces_token_folder_invariant_and_persists_markdown_and_images() {
    let vault = VaultStore::in_memory();
    let ws_id = Uuid::new_v4();
    vault
      .save_workspace_name(DEFAULT_ORIGIN, ws_id, "本地知识库")
      .unwrap();

    let folder_id = Uuid::new_v4();
    let page_id = Uuid::new_v4();
    let now = Utc::now();
    vault
      .save_view(
        DEFAULT_ORIGIN,
        &View {
          id: folder_id,
          workspace_id: ws_id,
          parent_view_id: None,
          object_id: Uuid::new_v4(),
          object_type: "folder".to_string(),
          name: "剪藏箱".to_string(),
          icon: None,
          position: "a".to_string(),
          is_deleted: false,
          created_by: Uuid::nil(),
          created_at: now,
          updated_at: now,
          state_bytes: None,
          encrypted_meta: None,
        },
      )
      .unwrap();
    vault
      .save_view(
        DEFAULT_ORIGIN,
        &View {
          id: page_id,
          workspace_id: ws_id,
          parent_view_id: Some(folder_id),
          object_id: Uuid::new_v4(),
          object_type: "document".to_string(),
          name: "普通页面".to_string(),
          icon: None,
          position: "b".to_string(),
          is_deleted: false,
          created_by: Uuid::nil(),
          created_at: now,
          updated_at: now,
          state_bytes: None,
          encrypted_meta: None,
        },
      )
      .unwrap();

    let tmp_assets = std::env::temp_dir().join(format!("mica-clipper-test-{}", Uuid::new_v4()));
    let token = "mica_local_test_secret_token_12345678".to_string();
    let clip_hits = Arc::new(AtomicUsize::new(0));
    let clip_hits_cb = Arc::clone(&clip_hits);

    let bridge = LocalClipperBridge::start(
      vault.clone(),
      token.clone(),
      0,
      Some(tmp_assets.clone()),
      Some(Arc::new(move |_ws, _doc| {
        clip_hits_cb.fetch_add(1, Ordering::SeqCst);
      })),
    )
    .unwrap();
    let addr = bridge.addr();

    // 1. Health is public
    let (st, health) = send_raw(addr, "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
    assert_eq!(st, 200);
    assert_eq!(health["mode"], "local_desktop");

    // 2. Workspaces rejects missing/wrong token
    let (st, _) = send_raw(
      addr,
      "GET /api/workspaces HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    );
    assert_eq!(st, 401);

    // 3. Workspaces & Views succeed with token
    let (st, ws_json) = send_raw(
      addr,
      &format!(
        "GET /api/workspaces HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\n\r\n"
      ),
    );
    assert_eq!(st, 200);
    assert_eq!(ws_json["workspaces"][0]["name"], "本地知识库");

    // 4. Rejects a page as parent_view_id
    let bad_body =
      json!({ "name": "Bad", "parent_view_id": page_id, "markdown": "hi" }).to_string();
    let (st, _) = send_raw(
      addr,
      &format!(
        "POST /api/workspaces/{ws_id}/documents/import/markdown HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{bad_body}",
        bad_body.len()
      ),
    );
    assert_eq!(st, 400);

    // 5. Imports markdown under folder and returns image block_id
    let ok_body = json!({
      "name": "剪藏测试",
      "parent_view_id": folder_id,
      "icon": "🔖",
      "markdown": "第一段\n\n![cover](https://example.com/a.png)\n"
    })
    .to_string();
    let (st, created) = send_raw(
      addr,
      &format!(
        "POST /api/workspaces/{ws_id}/documents/import/markdown HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{ok_body}",
        ok_body.len()
      ),
    );
    assert_eq!(st, 200);
    assert_eq!(clip_hits.load(Ordering::SeqCst), 1);
    let doc_id = Uuid::parse_str(created["document"]["id"].as_str().unwrap()).unwrap();
    let img_block = created["snapshot"]["payload"]["blocks"]
      .as_array()
      .unwrap()
      .iter()
      .find(|b| b["kind"] == "image")
      .unwrap();
    let block_id = img_block["id"].as_str().unwrap();

    // 6. Rehosts raw image bytes into local CAS and rewrites document markdown to `file:///`
    let png_bytes = b"\x89PNG\r\n\x1a\nfake-png-payload";
    let mut stream = TcpStream::connect(addr).unwrap();
    let req_head = format!(
      "POST /api/workspaces/{ws_id}/documents/{doc_id}/rehost-image?block_id={block_id}&file_name=cover.png HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n",
      png_bytes.len()
    );
    stream.write_all(req_head.as_bytes()).unwrap();
    stream.write_all(png_bytes).unwrap();
    stream.flush().unwrap();
    let mut resp_text = String::new();
    stream.read_to_string(&mut resp_text).unwrap();
    assert!(resp_text.starts_with("HTTP/1.1 200 OK"), "{resp_text}");

    let updated_md = vault.load_markdown(DEFAULT_ORIGIN, doc_id).unwrap();
    assert!(updated_md.contains("file:///"), "{updated_md}");
    assert!(
      !updated_md.contains("https://example.com/a.png"),
      "{updated_md}"
    );

    drop(bridge);
    let _ = std::fs::remove_dir_all(&tmp_assets);
  }
}
