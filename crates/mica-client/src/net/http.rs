//! HTTP transport, retry/keepalive handling, OpenAI helpers, and file upload parsing.

use super::*;
use crate::{t, tf};

/// Normalize a local Ollama / OpenAI-compatible base URL into its `/v1/<suffix>`
/// endpoint without duplicating `/v1`.
pub fn normalize_openai_v1_url(base_url: &str, suffix: &str) -> Result<String, String> {
  let trimmed = base_url.trim().trim_end_matches('/');
  if trimmed.is_empty() {
    return Err(t!("本地模型服务地址不能为空").to_string());
  }
  if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
    return Err(t!("本地模型服务地址必须以 http:// 或 https:// 开头").to_string());
  }
  let root = trimmed
    .strip_suffix("/v1/chat/completions")
    .or_else(|| trimmed.strip_suffix("/v1/models"))
    .or_else(|| trimmed.strip_suffix("/v1"))
    .unwrap_or(trimmed)
    .trim_end_matches('/');
  let clean_suffix = suffix.trim_start_matches('/');
  Ok(format!("{root}/v1/{clean_suffix}"))
}

/// Extract assistant text from an OpenAI `/v1/chat/completions` or Ollama `/api/chat` JSON body.
pub fn parse_openai_chat_content(raw_json: &str) -> Result<String, String> {
  let val: Value = serde_json::from_str(raw_json).map_err(|e| {
    tf!(
      "本地模型返回 JSON 无效: {e}",
      "The local model returned invalid JSON: {e}"
    )
  })?;
  if let Some(content) = val
    .get("choices")
    .and_then(Value::as_array)
    .and_then(|arr| arr.first())
    .and_then(|c| c.get("message"))
    .and_then(|m| m.get("content"))
    .and_then(Value::as_str)
    && !content.trim().is_empty()
  {
    return Ok(content.to_string());
  }
  if let Some(content) = val
    .get("message")
    .and_then(|m| m.get("content"))
    .and_then(Value::as_str)
    && !content.trim().is_empty()
  {
    return Ok(content.to_string());
  }
  Err(t!("本地模型响应中缺少有效内容").to_string())
}

/// Extract model IDs from an OpenAI `/v1/models` or Ollama `/api/tags` JSON body.
pub fn parse_openai_models_list(raw_json: &str) -> Vec<String> {
  let Ok(val) = serde_json::from_str::<Value>(raw_json) else {
    return Vec::new();
  };
  if let Some(arr) = val.get("data").and_then(Value::as_array) {
    let mut ids: Vec<String> = arr
      .iter()
      .filter_map(|m| m.get("id").and_then(Value::as_str).map(str::to_string))
      .collect();
    ids.sort();
    ids.dedup();
    if !ids.is_empty() {
      return ids;
    }
  }
  if let Some(arr) = val.get("models").and_then(Value::as_array) {
    let mut ids: Vec<String> = arr
      .iter()
      .filter_map(|m| m.get("name").and_then(Value::as_str).map(str::to_string))
      .collect();
    ids.sort();
    ids.dedup();
    return ids;
  }
  Vec::new()
}

/// Call a local Ollama or OpenAI-compatible chat completions endpoint directly
/// (`POST {base_url}/v1/chat/completions`), usable offline on desktop without a
/// cloud account.
pub async fn local_openai_chat_completion(
  base_url: &str,
  model: &str,
  api_key: Option<&str>,
  system: &str,
  prompt: &str,
) -> Result<String, String> {
  let model_t = model.trim();
  if model_t.is_empty() {
    return Err(t!("请先填写本地模型名称（例如 qwen2.5:7b）").to_string());
  }
  let url = normalize_openai_v1_url(base_url, "chat/completions")?;
  let mut messages = Vec::new();
  if !system.trim().is_empty() {
    messages.push(json!({ "role": "system", "content": system.trim() }));
  }
  messages.push(json!({ "role": "user", "content": prompt.trim() }));
  let payload = json!({
    "model": model_t,
    "messages": messages,
    "stream": false,
  });
  let token = api_key.map(str::trim).filter(|k| !k.is_empty());
  let body = send_http("POST", &url, token, Some(&payload), AI_TIMEOUT_SECS).await?;
  parse_openai_chat_content(&body)
}

/// Probe a local Ollama / OpenAI-compatible server for installed model IDs.
pub async fn probe_local_openai_models(
  base_url: &str,
  api_key: Option<&str>,
) -> Result<Vec<String>, String> {
  let url = normalize_openai_v1_url(base_url, "models")?;
  let token = api_key.map(str::trim).filter(|k| !k.is_empty());
  let body = send_http("GET", &url, token, None, HEALTH_TIMEOUT_SECS).await?;
  Ok(parse_openai_models_list(&body))
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) const HTTP_CONNECT_TIMEOUT_SECS: u64 = 5;
#[cfg(not(target_arch = "wasm32"))]
pub(super) const HTTP_MAX_IDLE_AGE_SECS: u64 = 25;

#[cfg(not(target_arch = "wasm32"))]
static SHARED_HTTP_AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn shared_http_agent() -> &'static ureq::Agent {
  SHARED_HTTP_AGENT.get_or_init(|| {
    ureq::Agent::config_builder()
      .max_idle_connections(16)
      .max_idle_connections_per_host(8)
      .max_idle_age(Duration::from_secs(HTTP_MAX_IDLE_AGE_SECS))
      .timeout_connect(Some(Duration::from_secs(HTTP_CONNECT_TIMEOUT_SECS)))
      .build()
      .into()
  })
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) async fn send_http(
  method: &str,
  url: &str,
  bearer_token: Option<&str>,
  json_body: Option<&Value>,
  timeout_secs: u64,
) -> Result<String, String> {
  let method_owned = method.to_string();
  let url_owned = url.to_string();
  let token_owned = bearer_token.map(str::to_string);
  let body_owned = json_body.cloned();
  run_blocking(move || {
    send_http_blocking(
      &method_owned,
      &url_owned,
      token_owned.as_deref(),
      body_owned.as_ref(),
      timeout_secs,
    )
  })
  .await
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) const GET_RETRY_DELAYS_MS: [u64; 2] = [250, 600];

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn is_stale_keepalive_error(err: &ureq::Error) -> bool {
  match err {
    ureq::Error::ConnectionFailed => true,
    ureq::Error::Io(io_err) => matches!(
      io_err.kind(),
      std::io::ErrorKind::ConnectionReset
        | std::io::ErrorKind::ConnectionAborted
        | std::io::ErrorKind::BrokenPipe
        | std::io::ErrorKind::UnexpectedEof
    ),
    _ => false,
  }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn is_retryable_get_error(err: &ureq::Error) -> bool {
  if is_stale_keepalive_error(err) {
    return true;
  }
  match err {
    ureq::Error::HostNotFound | ureq::Error::Timeout(_) => true,
    ureq::Error::Io(io_err) => {
      // Windows Winsock WSATRY_AGAIN (11002): temporary DNS lookup failure
      // frequently hit after laptop wake or Wi-Fi/VPN handover.
      if io_err.raw_os_error() == Some(11002) {
        return true;
      }
      matches!(
        io_err.kind(),
        std::io::ErrorKind::Interrupted | std::io::ErrorKind::TimedOut
      )
    }
    _ => false,
  }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn get_retry_delay(err: &ureq::Error, attempt: usize) -> Duration {
  if attempt == 0 && (is_stale_keepalive_error(err) || matches!(err, ureq::Error::Timeout(_))) {
    return Duration::ZERO;
  }
  Duration::from_millis(GET_RETRY_DELAYS_MS[attempt])
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn http_error(err: ureq::Error) -> String {
  match err {
    ureq::Error::StatusCode(code) => format!("HTTP {code}"),
    other => other.to_string(),
  }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn send_http_blocking(
  method: &str,
  url: &str,
  bearer_token: Option<&str>,
  json_body: Option<&Value>,
  timeout_secs: u64,
) -> Result<String, String> {
  let agent = shared_http_agent();
  let timeout = Duration::from_secs(timeout_secs);
  let auth_header = bearer_token
    .map(str::trim)
    .filter(|t| !t.is_empty())
    .map(|t| format!("Bearer {t}"));

  if method == "GET" {
    let deadline = Instant::now() + timeout;
    let mut attempt = 0usize;
    loop {
      let remaining = deadline.saturating_duration_since(Instant::now());
      if remaining.is_zero() {
        return Err("timeout".to_string());
      }
      let mut cfg = agent
        .get(url)
        .config()
        .timeout_global(Some(remaining))
        .timeout_connect(Some(
          remaining.min(Duration::from_secs(HTTP_CONNECT_TIMEOUT_SECS)),
        ));
      // On the first attempt of normal API GETs, cap response-header wait so a
      // zombie half-open keep-alive socket fails fast and retries on a fresh
      // connection instead of stalling for the full 15s deadline.
      if attempt == 0 && timeout_secs <= 20 && remaining > Duration::from_secs(7) {
        cfg = cfg.timeout_recv_response(Some(Duration::from_secs(6)));
      }
      let mut req = cfg.build();
      if let Some(h) = &auth_header {
        req = req.header("Authorization", h);
      }
      match req.call() {
        Ok(mut resp) => return Ok(resp.body_mut().read_to_string().unwrap_or_default()),
        Err(err) => {
          if attempt < GET_RETRY_DELAYS_MS.len() && is_retryable_get_error(&err) {
            let delay = get_retry_delay(&err, attempt);
            attempt += 1;
            let left = deadline.saturating_duration_since(Instant::now());
            if left > delay + Duration::from_millis(500) {
              if !delay.is_zero() {
                std::thread::sleep(delay);
              }
              continue;
            }
          }
          return Err(http_error(err));
        }
      }
    }
  }

  let mut resp = match method {
    "DELETE" => {
      let mut req = agent
        .delete(url)
        .config()
        .timeout_global(Some(timeout))
        .build();
      if let Some(h) = &auth_header {
        req = req.header("Authorization", h);
      }
      match json_body {
        Some(payload) => req
          .force_send_body()
          .send_json(payload)
          .map_err(http_error)?,
        None => req.call().map_err(http_error)?,
      }
    }
    "POST" => {
      let mut req = agent
        .post(url)
        .config()
        .timeout_global(Some(timeout))
        .build();
      if let Some(h) = &auth_header {
        req = req.header("Authorization", h);
      }
      match json_body {
        Some(payload) => req.send_json(payload).map_err(http_error)?,
        None => req.send_empty().map_err(http_error)?,
      }
    }
    "PATCH" => {
      let mut req = agent
        .patch(url)
        .config()
        .timeout_global(Some(timeout))
        .build();
      if let Some(h) = &auth_header {
        req = req.header("Authorization", h);
      }
      req = req.header("X-Mica-Client", "desktop");
      match json_body {
        Some(payload) => req.send_json(payload).map_err(http_error)?,
        None => req.send_empty().map_err(http_error)?,
      }
    }
    "PUT" => {
      let mut req = agent
        .put(url)
        .config()
        .timeout_global(Some(timeout))
        .build();
      if let Some(h) = &auth_header {
        req = req.header("Authorization", h);
      }
      req = req.header("X-Mica-Client", "desktop");
      match json_body {
        Some(payload) => req.send_json(payload).map_err(http_error)?,
        None => req.send_empty().map_err(http_error)?,
      }
    }
    other => return Err(format!("unsupported HTTP method {other}")),
  };
  Ok(resp.body_mut().read_to_string().unwrap_or_default())
}

#[cfg(target_arch = "wasm32")]
pub(super) async fn send_http(
  method: &str,
  url: &str,
  bearer_token: Option<&str>,
  json_body: Option<&Value>,
  timeout_secs: u64,
) -> Result<String, String> {
  let serialized = match json_body {
    Some(payload) => Some(
      serde_json::to_string(payload)
        .map_err(|e| format!("failed to serialize request body: {e}"))?,
    ),
    None => None,
  };
  crate::web_runtime::fetch_request(
    method,
    url,
    bearer_token,
    serialized.as_deref(),
    timeout_secs,
  )
  .await
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) async fn send_put_bytes(
  url: &str,
  bearer_token: Option<&str>,
  content_type: &str,
  body: &[u8],
  timeout_secs: u64,
) -> Result<String, String> {
  let url_owned = url.to_string();
  let token_owned = bearer_token.map(str::to_string);
  let ct_owned = content_type.to_string();
  let body_owned = body.to_vec();
  run_blocking(move || {
    let agent = shared_http_agent();
    let timeout = Some(Duration::from_secs(timeout_secs));
    let mut req = agent
      .put(&url_owned)
      .config()
      .timeout_global(timeout)
      .build();
    if let Some(tok) = token_owned
      .as_deref()
      .map(str::trim)
      .filter(|t| !t.is_empty())
    {
      req = req.header("Authorization", &format!("Bearer {tok}"));
    }
    req = req.header("Content-Type", &ct_owned);
    let mut resp = req.send(body_owned.as_slice()).map_err(http_error)?;
    Ok(resp.body_mut().read_to_string().unwrap_or_default())
  })
  .await
}

#[cfg(target_arch = "wasm32")]
pub(super) async fn send_put_bytes(
  url: &str,
  bearer_token: Option<&str>,
  content_type: &str,
  body: &[u8],
  timeout_secs: u64,
) -> Result<String, String> {
  crate::web_runtime::fetch_put_bytes(url, bearer_token, content_type, body, timeout_secs).await
}

pub(crate) fn parse_uploaded_file_value(
  val: &Value,
  fallback_name: &str,
) -> Result<UploadedFile, String> {
  let file_obj = val.get("file").unwrap_or(val);
  let file_id = file_obj
    .get("id")
    .and_then(Value::as_str)
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .ok_or_else(|| "file response missing file.id".to_string())?
    .to_string();
  let name = file_obj
    .get("original_name")
    .or_else(|| file_obj.get("name"))
    .and_then(Value::as_str)
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .unwrap_or(fallback_name)
    .to_string();
  let download_url = val
    .get("download_url")
    .and_then(Value::as_str)
    .unwrap_or_default()
    .to_string();
  Ok(UploadedFile {
    file_id,
    name,
    download_url,
  })
}

/// Download raw binary bytes from `url` (supports redirects; returns `(bytes, content_type)`).
#[cfg(not(target_arch = "wasm32"))]
pub async fn download_url_bytes(url: &str, timeout_secs: u64) -> Result<(Vec<u8>, String), String> {
  let url_owned = url.to_string();
  run_blocking(move || {
    let agent = shared_http_agent();
    let timeout = Some(Duration::from_secs(timeout_secs));
    let mut resp = agent
      .get(&url_owned)
      .config()
      .timeout_global(timeout)
      .build()
      .call()
      .map_err(|e| e.to_string())?;
    let content_type = resp
      .headers()
      .get("content-type")
      .and_then(|v| v.to_str().ok())
      .unwrap_or("")
      .to_string();
    let bytes = resp
      .body_mut()
      .with_config()
      .limit(50 * 1024 * 1024)
      .read_to_vec()
      .map_err(|e| e.to_string())?;
    Ok((bytes, content_type))
  })
  .await
}

/// Download raw binary bytes from `url` on WebAssembly via `window.fetch`.
#[cfg(target_arch = "wasm32")]
pub async fn download_url_bytes(url: &str, timeout_secs: u64) -> Result<(Vec<u8>, String), String> {
  crate::web_runtime::fetch_bytes(url, timeout_secs).await
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn put_presigned_bytes(
  url: &str,
  headers_kv: &[(&str, &str)],
  body: &[u8],
  timeout_secs: u64,
) -> Result<u16, String> {
  let url_owned = url.to_string();
  let headers_owned: Vec<(String, String)> = headers_kv
    .iter()
    .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
    .collect();
  let body_owned = body.to_vec();
  run_blocking(move || {
    let agent = shared_http_agent();
    let timeout = Some(Duration::from_secs(timeout_secs));
    let mut req = agent
      .put(&url_owned)
      .config()
      .timeout_global(timeout)
      .http_status_as_error(false)
      .build();
    for (k, v) in &headers_owned {
      req = req.header(k.as_str(), v.as_str());
    }
    let resp = req.send(body_owned.as_slice()).map_err(|e| e.to_string())?;
    Ok(resp.status().as_u16())
  })
  .await
}

#[cfg(target_arch = "wasm32")]
pub(crate) async fn put_presigned_bytes(
  url: &str,
  headers_kv: &[(&str, &str)],
  body: &[u8],
  timeout_secs: u64,
) -> Result<u16, String> {
  crate::web_runtime::put_presigned_bytes(url, headers_kv, body, timeout_secs).await
}

/// Run a blocking HTTP / I/O closure on a dedicated OS thread without stalling
/// the UI event loop, waking the awaiting `nsh` task immediately on completion.
#[cfg(not(target_arch = "wasm32"))]
pub async fn run_blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
  use std::future::Future;
  use std::pin::Pin;
  use std::sync::{Arc, Mutex};
  use std::task::{Context, Poll, Waker};

  struct Slot<T> {
    result: Option<T>,
    waker: Option<Waker>,
  }

  struct BlockingFuture<T> {
    slot: Arc<Mutex<Slot<T>>>,
  }

  impl<T> Future for BlockingFuture<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
      let mut guard = self.slot.lock().unwrap_or_else(|e| e.into_inner());
      if let Some(value) = guard.result.take() {
        Poll::Ready(value)
      } else {
        guard.waker = Some(cx.waker().clone());
        Poll::Pending
      }
    }
  }

  let slot = Arc::new(Mutex::new(Slot {
    result: None,
    waker: None,
  }));
  let worker_slot = Arc::clone(&slot);
  let _ = std::thread::Builder::new()
    .name("mica-net".into())
    .spawn(move || {
      let value = f();
      let waker = {
        let mut guard = worker_slot.lock().unwrap_or_else(|e| e.into_inner());
        guard.result = Some(value);
        guard.waker.take()
      };
      if let Some(w) = waker {
        w.wake();
      }
    });

  BlockingFuture { slot }.await
}

/// WebAssembly fallback: cloud blocking calls already return immediate errors
/// on `wasm32`, so run inline without spawning a thread.
#[cfg(target_arch = "wasm32")]
pub async fn run_blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
  f()
}
