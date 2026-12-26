//! Built-in Streamable HTTP MCP endpoint (`POST /mcp`).
//!
//! Exposes the exact same 44 Mica MCP tools (`mica-mcp-server`) on the main
//! server port without launching a sidecar or enabling `rmcp`'s HTTP transport
//! crates. Every request is stateless and authenticates strictly with the
//! caller's own Personal Access Token (`Authorization: Bearer mica_pat_…`);
//! browser session cookies and unauthenticated calls are refused.

use std::sync::{Arc, OnceLock};

use axum::{
  Extension, Json, Router,
  body::Bytes,
  extract::{DefaultBodyLimit, State},
  http::{HeaderMap, StatusCode, header},
  response::{IntoResponse, Response},
  routing::post,
};
use mica_app_core::AppState;
use mica_infra::ApiError;
use serde_json::Value;

use crate::routes::auth::{
  OAT_PREFIX, PAT_PREFIX, Scope, bearer_token, resolve_oauth_token, resolve_pat,
};

/// Maximum JSON-RPC request body accepted on `POST /mcp` (2 MiB).
pub const MAX_MCP_BODY_BYTES: usize = 2 * 1024 * 1024;

/// Loopback URL (`http://127.0.0.1:<port>`) populated right after the HTTP
/// listener binds in `main.rs` (or set explicitly in integration tests).
#[derive(Clone, Default)]
pub struct McpLoopbackBase(pub Arc<OnceLock<String>>);

impl McpLoopbackBase {
  pub fn new() -> Self {
    Self(Arc::new(OnceLock::new()))
  }

  pub fn set(&self, base_url: String) {
    let _ = self.0.set(base_url);
  }

  pub fn get(&self) -> Option<&str> {
    self.0.get().map(String::as_str)
  }
}

/// Top-level router mounted at `/mcp` (outside `/api` so it keeps its own
/// PAT-only auth and stateless Streamable HTTP method semantics).
pub fn router() -> Router<AppState> {
  Router::new().route(
    "/mcp",
    crate::rate_limit::mcp_throttled(post(handle_mcp_post))
      .fallback(method_not_allowed)
      .layer(DefaultBodyLimit::max(MAX_MCP_BODY_BYTES)),
  )
}

/// Non-POST methods (`GET /mcp`, `DELETE /mcp`, etc.) return 405 Method Not
/// Allowed per stateless Streamable HTTP MCP spec (no long-lived SSE stream or
/// server-side session state).
async fn method_not_allowed() -> Response {
  (
    StatusCode::METHOD_NOT_ALLOWED,
    [(header::ALLOW, "POST")],
    Json(mica_mcp_server::jsonrpc_error(
      Value::Null,
      -32600,
      "Method Not Allowed: use POST /mcp with a JSON-RPC 2.0 body",
    )),
  )
    .into_response()
}

/// `POST /mcp` — stateless Streamable HTTP JSON-RPC 2.0 endpoint.
async fn handle_mcp_post(
  State(state): State<AppState>,
  Extension(loopback): Extension<McpLoopbackBase>,
  headers: HeaderMap,
  body: Bytes,
) -> Result<Response, ApiError> {
  if !state.config.mcp_http_enabled {
    return Err(ApiError::NotFound);
  }

  // Defense against browser-based DNS rebinding / cross-origin calls. Non-browser
  // MCP clients omit `Origin` and pass; browsers carrying `Origin` must match
  // the instance's own origin or `CORS_ALLOWED_ORIGINS`.
  if !crate::origin::origin_allowed(&state.config, &headers) {
    return Err(ApiError::Forbidden);
  }

  // Strictly Bearer PAT (`mica_pat_…`) or MCP OAuth access token (`mica_oat_…`)
  // — never session cookies or JWTs. On 401, advertise RFC 9728 protected
  // resource metadata so OAuth 2.1 MCP clients auto-discover `/oauth/authorize`.
  let unauthorized_with_challenge = || {
    let base = state.config.app_base_url.trim_end_matches('/');
    let www_auth =
      format!("Bearer resource_metadata=\"{base}/.well-known/oauth-protected-resource\"");
    let mut resp = ApiError::Unauthorized.into_response();
    if let Ok(val) = axum::http::HeaderValue::from_str(&www_auth) {
      resp.headers_mut().insert(header::WWW_AUTHENTICATE, val);
    }
    resp
  };

  let Some(token) =
    bearer_token(&headers).filter(|t| t.starts_with(PAT_PREFIX) || t.starts_with(OAT_PREFIX))
  else {
    return Ok(unauthorized_with_challenge());
  };
  let auth = if token.starts_with(PAT_PREFIX) {
    match resolve_pat(&state.db, &token).await {
      Ok(a) => a,
      Err(ApiError::Unauthorized) => return Ok(unauthorized_with_challenge()),
      Err(e) => return Err(e),
    }
  } else {
    match resolve_oauth_token(&state.db, &token).await {
      Ok(a) => a,
      Err(ApiError::Unauthorized) => return Ok(unauthorized_with_challenge()),
      Err(e) => return Err(e),
    }
  };
  if !auth.grants(Scope::Read) {
    return Err(ApiError::Forbidden);
  }
  let read_only = !auth.grants(Scope::Write);

  let message: Value = match serde_json::from_slice(&body) {
    Ok(v) => v,
    Err(err) => {
      return Ok(
        (
          StatusCode::BAD_REQUEST,
          Json(mica_mcp_server::jsonrpc_error(
            Value::Null,
            -32700,
            &format!("Parse error: {err}"),
          )),
        )
          .into_response(),
      );
    }
  };

  let internal_base = loopback
    .get()
    .map(str::to_string)
    .unwrap_or_else(|| loopback_url_for(state.config.http_addr));

  match mica_mcp_server::handle_http_jsonrpc(
    internal_base,
    state.config.app_base_url.clone(),
    token,
    read_only,
    message,
  )
  .await
  {
    Ok(None) => Ok(StatusCode::ACCEPTED.into_response()),
    Ok(Some(reply)) => Ok((StatusCode::OK, Json(reply)).into_response()),
    Err(err_payload) => Ok((StatusCode::BAD_REQUEST, Json(err_payload)).into_response()),
  }
}

/// Convert a listener `SocketAddr` (such as `0.0.0.0:8080`) into a loopback URL
/// reachable from inside the same process (`http://127.0.0.1:8080`).
pub fn loopback_url_for(addr: std::net::SocketAddr) -> String {
  match addr {
    std::net::SocketAddr::V4(v4) => {
      let ip = if v4.ip().is_unspecified() {
        std::net::Ipv4Addr::LOCALHOST
      } else {
        *v4.ip()
      };
      format!("http://{ip}:{}", v4.port())
    }
    std::net::SocketAddr::V6(v6) => {
      let ip = if v6.ip().is_unspecified() {
        std::net::Ipv6Addr::LOCALHOST
      } else {
        *v6.ip()
      };
      format!("http://[{ip}]:{}", v6.port())
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::routes::auth::{Auth, Scope, workspace_scoped_request_allowed};
  use axum::http::Method;
  use uuid::Uuid;

  #[test]
  fn loopback_url_rewrites_unspecified_bind_addresses() {
    assert_eq!(
      loopback_url_for("0.0.0.0:8080".parse().unwrap()),
      "http://127.0.0.1:8080"
    );
    assert_eq!(
      loopback_url_for("[::]:9090".parse().unwrap()),
      "http://[::1]:9090"
    );
    assert_eq!(
      loopback_url_for("127.0.0.1:3000".parse().unwrap()),
      "http://127.0.0.1:3000"
    );
  }

  #[test]
  fn workspace_scoped_pat_allows_only_listed_workspaces_and_filtered_discovery() {
    let ws_a = Uuid::new_v4();
    let ws_b = Uuid::new_v4();
    let restricted = Auth {
      user_id: Uuid::new_v4(),
      scopes: vec![Scope::Read, Scope::Write],
      workspace_ids: Some(vec![ws_a]),
      token_id: None,
      oauth_token_id: None,
    };

    assert!(workspace_scoped_request_allowed(
      &restricted,
      &Method::GET,
      &format!("/workspaces/{ws_a}/views")
    ));
    assert!(workspace_scoped_request_allowed(
      &restricted,
      &Method::POST,
      &format!("/api/workspaces/{ws_a}/documents")
    ));
    assert!(!workspace_scoped_request_allowed(
      &restricted,
      &Method::GET,
      &format!("/workspaces/{ws_b}/views")
    ));
    assert!(workspace_scoped_request_allowed(
      &restricted,
      &Method::GET,
      "/workspaces"
    ));
    assert!(!workspace_scoped_request_allowed(
      &restricted,
      &Method::POST,
      "/workspaces"
    ));
    assert!(workspace_scoped_request_allowed(
      &restricted,
      &Method::GET,
      "/search"
    ));
    assert!(workspace_scoped_request_allowed(
      &restricted,
      &Method::GET,
      "/paths/resolve"
    ));
    assert!(!workspace_scoped_request_allowed(
      &restricted,
      &Method::POST,
      "/workspaces/reorder"
    ));
    assert!(!workspace_scoped_request_allowed(
      &restricted,
      &Method::GET,
      "/export/markdown"
    ));
    assert!(!workspace_scoped_request_allowed(
      &restricted,
      &Method::DELETE,
      "/auth/me"
    ));

    let unrestricted = Auth {
      user_id: Uuid::new_v4(),
      scopes: vec![Scope::Read, Scope::Write],
      workspace_ids: None,
      token_id: None,
      oauth_token_id: None,
    };
    assert!(workspace_scoped_request_allowed(
      &unrestricted,
      &Method::POST,
      "/workspaces"
    ));
    assert!(workspace_scoped_request_allowed(
      &unrestricted,
      &Method::GET,
      &format!("/workspaces/{ws_b}/views")
    ));
  }
}
