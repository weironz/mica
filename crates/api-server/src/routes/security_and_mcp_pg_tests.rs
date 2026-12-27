//! Postgres + Axum `Router` integration tests covering:
//! 1. `totp`: setup, verify_enable, 409 on second setup when enabled, login MFA
//!    challenge + `login_totp`, single-use recovery code, disable with password+code.
//! 2. `mcp_oauth`: stale `credential_epoch` refusal on `/oauth/authorize`, PKCE
//!    S256 code exchange, missing/wrong `client_id` refusal, single-use replay
//!    refusal, and refresh token rotation.
//! 3. `mcp_transfer`: upload ticket creation + editor demotion refusal +
//!    download ticket redirect + E2EE workspace refusal.
//! 4. `sessions`: list active families, revoke single family, cross-user isolation.
//! 5. `documents/share`: custom slug `/s/{slug}`, Argon2 password + HMAC unlock
//!    cookie, `expires_at` 410 Gone, `/s/{id}.md` raw Markdown.
//! 6. `files`: SQL-level `only_unreferenced` pagination and `total_files` accuracy.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use axum::{
  Extension, Router,
  body::{Body, to_bytes},
  extract::ConnectInfo,
  http::{Method, Request, StatusCode, header},
};
use chrono::Utc;
use mica_app_core::AppState;
use mica_infra::S3Config;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt as _;
use uuid::Uuid;

use super::{auth, layered_api, mcp_oauth, mcp_router, share_router, totp};

const JWT_SECRET: &str = "security-mcp-pg-test-secret-0123456789";
const TEST_PEER: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 41234);

async fn pool() -> Option<PgPool> {
  let url = mica_infra::test_database_url()?;
  let db = PgPool::connect(&url)
    .await
    .expect("DATABASE_URL is set but the connection failed");
  sqlx::migrate!("../../migrations")
    .run(&db)
    .await
    .expect("migrations must apply cleanly");
  Some(db)
}

fn test_state(db: &PgPool, with_storage: bool) -> AppState {
  let mut config = mica_infra::AppConfig::from_env().unwrap();
  config.jwt_secret = JWT_SECRET.into();
  config.environment = mica_infra::Environment::Test;
  config.app_base_url = "https://mica.test".into();
  config.mcp_http_enabled = true;
  let mut state = AppState::new(config, db.clone(), Arc::new(mica_infra::LogMailer));
  if with_storage {
    state.storage = Some(Arc::new(S3Config {
      endpoint: "http://127.0.0.1:9000".into(),
      internal_endpoint: None,
      region: "us-east-1".into(),
      bucket: "mica-test".into(),
      access_key: "test-ak".into(),
      secret_key: "test-sk".into(),
      presign_ttl_seconds: 300,
      max_upload_bytes: 25 * 1024 * 1024,
      public_base_url: None,
      force_path_style: true,
    }));
  }
  state
}

fn test_router(state: AppState) -> Router {
  Router::new()
    .nest("/api", layered_api(&state))
    .merge(mcp_router())
    .merge(share_router())
    .layer(Extension(crate::rate_limit::permissive_test_guard()))
    .layer(Extension(super::mcp::McpLoopbackBase::new()))
    .with_state(state)
}

fn build_request(method: Method, uri: &str, headers: &[(&str, &str)], body: Body) -> Request<Body> {
  let mut builder = Request::builder().method(method).uri(uri);
  for (k, v) in headers {
    builder = builder.header(*k, *v);
  }
  let mut req = builder.body(body).unwrap();
  req.extensions_mut().insert(ConnectInfo(TEST_PEER));
  req
}

async fn send(
  app: &Router,
  method: Method,
  uri: &str,
  headers: &[(&str, &str)],
  body: Body,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
  let resp = app
    .clone()
    .oneshot(build_request(method, uri, headers, body))
    .await
    .unwrap();
  let status = resp.status();
  let resp_headers = resp.headers().clone();
  let bytes = to_bytes(resp.into_body(), usize::MAX)
    .await
    .unwrap()
    .to_vec();
  (status, resp_headers, bytes)
}

async fn send_json(
  app: &Router,
  method: Method,
  uri: &str,
  headers: &[(&str, &str)],
  payload: Value,
) -> (StatusCode, axum::http::HeaderMap, Value) {
  let mut all_headers = vec![("content-type", "application/json")];
  all_headers.extend_from_slice(headers);
  let (status, resp_headers, bytes) = send(
    app,
    method,
    uri,
    &all_headers,
    Body::from(payload.to_string()),
  )
  .await;
  let parsed = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
  (status, resp_headers, parsed)
}

fn mint_jwt(user_id: Uuid, iat: usize) -> String {
  #[derive(serde::Serialize)]
  struct Claims {
    sub: String,
    exp: usize,
    iat: usize,
  }
  let claims = Claims {
    sub: user_id.to_string(),
    exp: (Utc::now() + chrono::Duration::hours(1)).timestamp() as usize,
    iat,
  };
  jsonwebtoken::encode(
    &jsonwebtoken::Header::default(),
    &claims,
    &jsonwebtoken::EncodingKey::from_secret(JWT_SECRET.as_bytes()),
  )
  .unwrap()
}

async fn seed_verified_user(db: &PgPool, prefix: &str, password: &str) -> (Uuid, String) {
  let user_id = Uuid::new_v4();
  let email = format!("{prefix}-{user_id}@sec-mcp.test");
  let hash = auth::hash_password(password).await.unwrap();
  sqlx::query(
    "INSERT INTO users(id, email, display_name, password_hash, email_verified_at) \
     VALUES($1, $2, $3, $4, now())",
  )
  .bind(user_id)
  .bind(&email)
  .bind(prefix)
  .bind(&hash)
  .execute(db)
  .await
  .unwrap();
  (user_id, email)
}

async fn seed_workspace(db: &PgPool, owner: Uuid, e2ee: bool) -> Uuid {
  let ws = Uuid::new_v4();
  if e2ee {
    sqlx::query(
      "INSERT INTO workspaces(id, name, owner_id, encryption_mode, e2ee_key_epoch, e2ee_kcv, e2ee_recovery_wrap, e2ee_recovery_kdf, encrypted_name) \
       VALUES($1, 'E2EEWS', $2, 'e2ee_v1', 1, $3, $4, '{}'::jsonb, $5)",
    )
    .bind(ws)
    .bind(owner)
    .bind(vec![0xAAu8; 16])
    .bind(vec![0xBBu8; 48])
    .bind(vec![0xCCu8; 32])
    .execute(db)
    .await
    .unwrap();
  } else {
    sqlx::query("INSERT INTO workspaces(id, name, owner_id) VALUES($1, 'PlainWS', $2)")
      .bind(ws)
      .bind(owner)
      .execute(db)
      .await
      .unwrap();
  }
  sqlx::query(
    "INSERT INTO workspace_members(workspace_id, user_id, role, position) VALUES($1, $2, 'owner', $3)",
  )
  .bind(ws)
  .bind(owner)
  .bind(super::workspaces::pad_position(1))
  .execute(db)
  .await
  .unwrap();
  ws
}

async fn cleanup_users_and_workspaces(db: &PgPool, workspaces: &[Uuid], users: &[Uuid]) {
  for &ws in workspaces {
    let _ = sqlx::query("DELETE FROM workspaces WHERE id = $1")
      .bind(ws)
      .execute(db)
      .await;
  }
  for &uid in users {
    let _ = sqlx::query("DELETE FROM users WHERE id = $1")
      .bind(uid)
      .execute(db)
      .await;
  }
}

fn extract_input_value(html: &str, name: &str) -> Option<String> {
  let needle = format!("name='{name}' value='");
  let start = html.find(&needle)? + needle.len();
  let end = html[start..].find('\'')?;
  Some(html[start..start + end].to_string())
}

// ── 1. TOTP 2FA lifecycle ────────────────────────────────────────────────────

#[tokio::test]
async fn totp_pg_setup_verify_conflict_mfa_login_recovery_and_disable() {
  let Some(db) = pool().await else { return };
  let password = "Correct-Horse-Battery-42!";
  let (user_id, email) = seed_verified_user(&db, "totp-user", password).await;
  let state = test_state(&db, false);
  let app = test_router(state);

  let jwt = mint_jwt(user_id, Utc::now().timestamp() as usize);
  let auth_header = format!("Bearer {jwt}");

  // 1) Setup TOTP
  let (status, _, setup_body) = send_json(
    &app,
    Method::POST,
    "/api/auth/totp/setup",
    &[("authorization", &auth_header)],
    json!({}),
  )
  .await;
  assert_eq!(status, StatusCode::OK, "setup failed: {setup_body}");
  let secret = setup_body["secret"].as_str().unwrap().to_string();
  let recovery_codes: Vec<String> = setup_body["recovery_codes"]
    .as_array()
    .unwrap()
    .iter()
    .map(|v| v.as_str().unwrap().to_string())
    .collect();
  assert_eq!(recovery_codes.len(), 8);

  // 2) Verify & enable with a live RFC 6238 code
  let code = totp::generate_totp_code_for_test(&secret, Utc::now().timestamp());
  let (status, _, verify_body) = send_json(
    &app,
    Method::POST,
    "/api/auth/totp/verify",
    &[("authorization", &auth_header)],
    json!({ "code": code }),
  )
  .await;
  assert_eq!(status, StatusCode::OK, "verify failed: {verify_body}");
  assert_eq!(verify_body["enabled"], json!(true));
  assert_eq!(verify_body["recovery_codes_remaining"], json!(8));

  // 3) Second setup while enabled must return 409 Conflict
  let (status, _, conflict_body) = send_json(
    &app,
    Method::POST,
    "/api/auth/totp/setup",
    &[("authorization", &auth_header)],
    json!({}),
  )
  .await;
  assert_eq!(
    status,
    StatusCode::CONFLICT,
    "second setup while enabled must be 409: {conflict_body}"
  );

  // 4) Password login returns MFA challenge (`totp_required` + `mfa_token`)
  let (status, _, challenge) = send_json(
    &app,
    Method::POST,
    "/api/auth/login",
    &[],
    json!({ "email": email, "password": password }),
  )
  .await;
  assert_eq!(status, StatusCode::UNAUTHORIZED);
  assert_eq!(challenge["code"], json!("totp_required"));
  let mfa_token = challenge["mfa_token"].as_str().unwrap().to_string();

  // 5) Complete login via `/api/auth/login/totp` with TOTP code
  let code2 = totp::generate_totp_code_for_test(&secret, Utc::now().timestamp());
  let (status, _, login_ok) = send_json(
    &app,
    Method::POST,
    "/api/auth/login/totp",
    &[],
    json!({ "mfa_token": mfa_token, "code": code2 }),
  )
  .await;
  assert_eq!(status, StatusCode::OK, "login_totp failed: {login_ok}");
  assert!(login_ok["access_token"].as_str().is_some());

  // 6) Recovery code works ONCE, then replay is refused
  let (status, _, challenge2) = send_json(
    &app,
    Method::POST,
    "/api/auth/login",
    &[],
    json!({ "email": email, "password": password }),
  )
  .await;
  assert_eq!(status, StatusCode::UNAUTHORIZED);
  let mfa_token2 = challenge2["mfa_token"].as_str().unwrap().to_string();
  let (status, _, rec_ok) = send_json(
    &app,
    Method::POST,
    "/api/auth/login/totp",
    &[],
    json!({ "mfa_token": mfa_token2, "code": recovery_codes[0] }),
  )
  .await;
  assert_eq!(status, StatusCode::OK, "recovery login failed: {rec_ok}");

  // Replaying the same recovery code must fail with 401
  let (status, _, _) = send_json(
    &app,
    Method::POST,
    "/api/auth/login/totp",
    &[],
    json!({ "mfa_token": mfa_token2, "code": recovery_codes[0] }),
  )
  .await;
  assert_eq!(status, StatusCode::UNAUTHORIZED);

  // Status now shows 7 remaining recovery codes
  let (status, _, st_body) = send(
    &app,
    Method::GET,
    "/api/auth/totp",
    &[("authorization", &auth_header)],
    Body::empty(),
  )
  .await;
  assert_eq!(status, StatusCode::OK);
  let st_json: Value = serde_json::from_slice(&st_body).unwrap();
  assert_eq!(st_json["recovery_codes_remaining"], json!(7));

  // 7) Disable requires correct password + valid code
  let (status, _, _) = send_json(
    &app,
    Method::DELETE,
    "/api/auth/totp",
    &[("authorization", &auth_header)],
    json!({ "password": "wrong-password", "code": recovery_codes[1] }),
  )
  .await;
  assert_eq!(status, StatusCode::UNAUTHORIZED);

  let (status, _, _) = send_json(
    &app,
    Method::DELETE,
    "/api/auth/totp",
    &[("authorization", &auth_header)],
    json!({ "password": password, "code": recovery_codes[1] }),
  )
  .await;
  assert_eq!(status, StatusCode::NO_CONTENT);

  let (status, _, after_disable) = send(
    &app,
    Method::GET,
    "/api/auth/totp",
    &[("authorization", &auth_header)],
    Body::empty(),
  )
  .await;
  assert_eq!(status, StatusCode::OK);
  let after_json: Value = serde_json::from_slice(&after_disable).unwrap();
  assert_eq!(after_json["enabled"], json!(false));

  cleanup_users_and_workspaces(&db, &[], &[user_id]).await;
}

// ── 2. MCP OAuth 2.1 PKCE + credential_epoch + rotation ──────────────────────

#[tokio::test]
async fn mcp_oauth_pg_epoch_guard_pkce_client_id_replay_and_refresh_rotation() {
  let Some(db) = pool().await else { return };
  let (user_id, _) = seed_verified_user(&db, "oauth-user", "OAuth-Pass-123!").await;
  let ws_id = seed_workspace(&db, user_id, false).await;
  let state = test_state(&db, false);
  let app = test_router(state);

  let verifier = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_";
  let challenge = mcp_oauth::pkce_s256_challenge(verifier);
  let redirect_uri = "http://127.0.0.1:43210/callback";
  let client_id = "test-mcp-client";

  // Helper to obtain an authorization code via GET (extract CSRF) + POST approve
  let mint_code = |cookie_header: String, state_param: String| {
    let app = app.clone();
    let challenge = challenge.clone();
    async move {
      let get_uri = format!(
        "/oauth/authorize?response_type=code&client_id={client_id}&redirect_uri={}&code_challenge={challenge}&code_challenge_method=S256&scope=read+write&state={state_param}",
        url_encode_simple(redirect_uri),
      );
      let (status, _, html_bytes) = send(
        &app,
        Method::GET,
        &get_uri,
        &[("cookie", &cookie_header)],
        Body::empty(),
      )
      .await;
      assert_eq!(status, StatusCode::OK);
      let html = String::from_utf8(html_bytes).unwrap();
      let csrf = extract_input_value(&html, "csrf").expect("consent page contains csrf");
      let form = format!(
        "csrf={}&client_id={}&client_name={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&scope=read+write&state={}&decision=approve",
        url_encode_simple(&csrf),
        url_encode_simple(client_id),
        url_encode_simple(client_id),
        url_encode_simple(redirect_uri),
        url_encode_simple(&challenge),
        url_encode_simple(&state_param),
      );
      send(
        &app,
        Method::POST,
        "/oauth/authorize",
        &[
          ("cookie", &cookie_header),
          ("content-type", "application/x-www-form-urlencoded"),
        ],
        Body::from(form),
      )
      .await
    }
  };

  let now_ts = Utc::now().timestamp();
  let fresh_jwt = mint_jwt(user_id, now_ts as usize);
  let fresh_cookie = format!("mica_session={fresh_jwt}");

  // 1) Stale credential_epoch JWT must be refused on POST /oauth/authorize
  let stale_jwt = mint_jwt(user_id, (now_ts - 600) as usize);
  let stale_cookie = format!("mica_session={stale_jwt}");
  // First fetch CSRF with valid cookie, then bump credential_epoch and submit with stale JWT
  let get_uri = format!(
    "/oauth/authorize?response_type=code&client_id={client_id}&redirect_uri={}&code_challenge={challenge}&code_challenge_method=S256",
    url_encode_simple(redirect_uri),
  );
  let (_, _, html_bytes) = send(
    &app,
    Method::GET,
    &get_uri,
    &[("cookie", &fresh_cookie)],
    Body::empty(),
  )
  .await;
  let csrf = extract_input_value(&String::from_utf8(html_bytes).unwrap(), "csrf").unwrap();

  sqlx::query("UPDATE users SET credential_epoch = $2 WHERE id = $1")
    .bind(user_id)
    .bind(now_ts - 10)
    .execute(&db)
    .await
    .unwrap();

  let stale_form = format!(
    "csrf={}&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&decision=approve",
    url_encode_simple(&csrf),
    url_encode_simple(client_id),
    url_encode_simple(redirect_uri),
    url_encode_simple(&challenge),
  );
  let (status, _, _) = send(
    &app,
    Method::POST,
    "/oauth/authorize",
    &[
      ("cookie", &stale_cookie),
      ("content-type", "application/x-www-form-urlencoded"),
    ],
    Body::from(stale_form),
  )
  .await;
  assert_eq!(
    status,
    StatusCode::UNAUTHORIZED,
    "stale credential_epoch JWT must be refused on POST /oauth/authorize"
  );

  // 2) Missing / wrong client_id refused during code exchange
  let (status, headers_a, _) = mint_code(fresh_cookie.clone(), "st-a".into()).await;
  assert_eq!(status, StatusCode::SEE_OTHER);
  let code_a = extract_query_param(
    headers_a.get(header::LOCATION).unwrap().to_str().unwrap(),
    "code",
  )
  .unwrap();
  let (status, _, err_missing) = send_json(
    &app,
    Method::POST,
    "/oauth/token",
    &[],
    json!({
      "grant_type": "authorization_code",
      "code": code_a,
      "redirect_uri": redirect_uri,
      "code_verifier": verifier,
    }),
  )
  .await;
  assert_eq!(
    status,
    StatusCode::BAD_REQUEST,
    "missing client_id must fail: {err_missing}"
  );

  let (status, headers_b, _) = mint_code(fresh_cookie.clone(), "st-b".into()).await;
  assert_eq!(status, StatusCode::SEE_OTHER);
  let code_b = extract_query_param(
    headers_b.get(header::LOCATION).unwrap().to_str().unwrap(),
    "code",
  )
  .unwrap();
  let (status, _, err_wrong) = send_json(
    &app,
    Method::POST,
    "/oauth/token",
    &[],
    json!({
      "grant_type": "authorization_code",
      "code": code_b,
      "client_id": "wrong-client",
      "redirect_uri": redirect_uri,
      "code_verifier": verifier,
    }),
  )
  .await;
  assert_eq!(
    status,
    StatusCode::BAD_REQUEST,
    "wrong client_id must fail: {err_wrong}"
  );

  // 3) Valid PKCE S256 code exchange succeeds
  let (status, headers_c, _) = mint_code(fresh_cookie.clone(), "st-c".into()).await;
  assert_eq!(status, StatusCode::SEE_OTHER);
  let code_c = extract_query_param(
    headers_c.get(header::LOCATION).unwrap().to_str().unwrap(),
    "code",
  )
  .unwrap();
  let (status, _, token_resp) = send_json(
    &app,
    Method::POST,
    "/oauth/token",
    &[],
    json!({
      "grant_type": "authorization_code",
      "code": code_c,
      "client_id": client_id,
      "redirect_uri": redirect_uri,
      "code_verifier": verifier,
    }),
  )
  .await;
  assert_eq!(status, StatusCode::OK, "PKCE exchange failed: {token_resp}");
  let access1 = token_resp["access_token"].as_str().unwrap().to_string();
  let refresh1 = token_resp["refresh_token"].as_str().unwrap().to_string();
  assert!(access1.starts_with(auth::OAT_PREFIX));
  assert!(refresh1.starts_with(auth::ORT_PREFIX));

  // 4) Single-use replay of authorization code is refused
  let (status, _, replay_err) = send_json(
    &app,
    Method::POST,
    "/oauth/token",
    &[],
    json!({
      "grant_type": "authorization_code",
      "code": code_c,
      "client_id": client_id,
      "redirect_uri": redirect_uri,
      "code_verifier": verifier,
    }),
  )
  .await;
  assert_eq!(
    status,
    StatusCode::BAD_REQUEST,
    "code replay must fail: {replay_err}"
  );

  // 5) Refresh token rotates both access and refresh tokens, invalidating the old refresh token
  let (status, _, rotated) = send_json(
    &app,
    Method::POST,
    "/oauth/token",
    &[],
    json!({
      "grant_type": "refresh_token",
      "refresh_token": refresh1,
    }),
  )
  .await;
  assert_eq!(status, StatusCode::OK, "refresh rotation failed: {rotated}");
  let access2 = rotated["access_token"].as_str().unwrap().to_string();
  let refresh2 = rotated["refresh_token"].as_str().unwrap().to_string();
  assert_ne!(access1, access2);
  assert_ne!(refresh1, refresh2);

  let (status, _, _) = send_json(
    &app,
    Method::POST,
    "/oauth/token",
    &[],
    json!({
      "grant_type": "refresh_token",
      "refresh_token": refresh1,
    }),
  )
  .await;
  assert_eq!(
    status,
    StatusCode::BAD_REQUEST,
    "reused refresh token must fail"
  );

  cleanup_users_and_workspaces(&db, &[ws_id], &[user_id]).await;
}

#[tokio::test]
async fn mcp_oauth_pg_dcr_inline_login_and_basic_auth_token_exchange() {
  use base64::Engine as _;

  let Some(db) = pool().await else { return };
  let password = "Dcr-Login-Pass-123!";
  let (user_id, email) = seed_verified_user(&db, "oauth-dcr", password).await;
  let ws_id = seed_workspace(&db, user_id, false).await;
  let state = test_state(&db, false);
  let app = test_router(state);

  // 1) Discovery endpoints advertise RFC 9728 path alias + RFC 7591 registration_endpoint
  let (status, _, prm_bytes) = send(
    &app,
    Method::GET,
    "/.well-known/oauth-protected-resource/mcp",
    &[],
    Body::empty(),
  )
  .await;
  assert_eq!(status, StatusCode::OK);
  let prm: Value = serde_json::from_slice(&prm_bytes).unwrap();
  assert_eq!(prm["resource"], json!("https://mica.test/mcp"));

  let (status, _, asm_bytes) = send(
    &app,
    Method::GET,
    "/.well-known/oauth-authorization-server",
    &[],
    Body::empty(),
  )
  .await;
  assert_eq!(status, StatusCode::OK);
  let asm: Value = serde_json::from_slice(&asm_bytes).unwrap();
  assert_eq!(
    asm["registration_endpoint"],
    json!("https://mica.test/oauth/register")
  );

  // 2) RFC 7591 Dynamic Client Registration rejects non-https redirect_uri and accepts https
  let (status, _, _) = send_json(
    &app,
    Method::POST,
    "/oauth/register",
    &[],
    json!({
      "client_name": "Bad Client",
      "redirect_uris": ["http://evil.example.com/callback"]
    }),
  )
  .await;
  assert_eq!(status, StatusCode::BAD_REQUEST);

  let redirect_uri = "https://gemini.google.com/oauth/callback";
  let (status, _, reg_json) = send_json(
    &app,
    Method::POST,
    "/oauth/register",
    &[],
    json!({
      "client_name": "Gemini Connected App",
      "redirect_uris": [redirect_uri],
      "token_endpoint_auth_method": "none"
    }),
  )
  .await;
  assert_eq!(status, StatusCode::CREATED, "DCR failed: {reg_json}");
  let client_id = reg_json["client_id"].as_str().unwrap().to_string();
  assert!(client_id.starts_with("mica_cid_"));

  // 3) Unauthenticated GET /oauth/authorize renders inline /oauth/login form (never redirects to SPA `/`)
  let verifier = "dcr-verifier-0123456789abcdefghijklmnopqrstuvwxyzABCDEFGH";
  let challenge = mcp_oauth::pkce_s256_challenge(verifier);
  let authz_uri = format!(
    "/oauth/authorize?response_type=code&client_id={}&client_name=Gemini&redirect_uri={}&code_challenge={}&code_challenge_method=S256&scope=read+write&state=st-dcr",
    url_encode_simple(&client_id),
    url_encode_simple(redirect_uri),
    url_encode_simple(&challenge),
  );
  let (status, _, unauth_html_bytes) =
    send(&app, Method::GET, &authz_uri, &[], Body::empty()).await;
  assert_eq!(status, StatusCode::OK);
  let unauth_html = String::from_utf8(unauth_html_bytes).unwrap();
  assert!(unauth_html.contains("action='/oauth/login'"));
  assert!(!unauth_html.contains("href='/'"));

  // 4) POST /oauth/login rejects bad password, then accepts valid credentials and 303s back to /oauth/authorize
  let bad_login = format!(
    "client_id={}&client_name=Gemini&redirect_uri={}&code_challenge={}&code_challenge_method=S256&scope=read+write&state=st-dcr&email={}&password=wrong",
    url_encode_simple(&client_id),
    url_encode_simple(redirect_uri),
    url_encode_simple(&challenge),
    url_encode_simple(&email),
  );
  let (status, _, _) = send(
    &app,
    Method::POST,
    "/oauth/login",
    &[("content-type", "application/x-www-form-urlencoded")],
    Body::from(bad_login),
  )
  .await;
  assert_eq!(status, StatusCode::UNAUTHORIZED);

  let ok_login = format!(
    "client_id={}&client_name=Gemini&redirect_uri={}&code_challenge={}&code_challenge_method=S256&scope=read+write&state=st-dcr&email={}&password={}",
    url_encode_simple(&client_id),
    url_encode_simple(redirect_uri),
    url_encode_simple(&challenge),
    url_encode_simple(&email),
    url_encode_simple(password),
  );
  let (status, login_headers, _) = send(
    &app,
    Method::POST,
    "/oauth/login",
    &[("content-type", "application/x-www-form-urlencoded")],
    Body::from(ok_login),
  )
  .await;
  assert_eq!(status, StatusCode::SEE_OTHER);
  let return_loc = login_headers
    .get("location")
    .unwrap()
    .to_str()
    .unwrap()
    .to_string();
  assert!(return_loc.starts_with("/oauth/authorize?"));
  let session_cookie = login_headers
    .get_all("set-cookie")
    .iter()
    .filter_map(|v| v.to_str().ok())
    .find_map(|s| {
      s.split(';')
        .next()
        .filter(|p| p.starts_with("mica_session="))
    })
    .expect("mica_session cookie must be set")
    .to_string();

  // 5) Follow redirect back to /oauth/authorize -> approve -> exchange via Authorization: Basic (no client_id in body)
  let (status, _, consent_bytes) = send(
    &app,
    Method::GET,
    &return_loc,
    &[("cookie", &session_cookie)],
    Body::empty(),
  )
  .await;
  assert_eq!(status, StatusCode::OK);
  let consent_html = String::from_utf8(consent_bytes).unwrap();
  let csrf = extract_input_value(&consent_html, "csrf").expect("consent csrf");

  let approve_form = format!(
    "csrf={}&client_id={}&client_name=Gemini&redirect_uri={}&code_challenge={}&code_challenge_method=S256&scope=read+write&state=st-dcr&decision=approve",
    url_encode_simple(&csrf),
    url_encode_simple(&client_id),
    url_encode_simple(redirect_uri),
    url_encode_simple(&challenge),
  );
  let (status, approve_headers, _) = send(
    &app,
    Method::POST,
    "/oauth/authorize",
    &[
      ("cookie", &session_cookie),
      ("content-type", "application/x-www-form-urlencoded"),
    ],
    Body::from(approve_form),
  )
  .await;
  assert_eq!(status, StatusCode::SEE_OTHER);
  let cb_loc = approve_headers.get("location").unwrap().to_str().unwrap();
  let code = extract_query_param(cb_loc, "code").expect("authorization code");

  let basic_header = format!(
    "Basic {}",
    base64::engine::general_purpose::STANDARD.encode(format!("{client_id}:placeholder-secret"))
  );
  let token_form = format!(
    "grant_type=authorization_code&code={}&redirect_uri={}&code_verifier={}",
    url_encode_simple(&code),
    url_encode_simple(redirect_uri),
    url_encode_simple(verifier),
  );
  let (status, _, token_bytes) = send(
    &app,
    Method::POST,
    "/oauth/token",
    &[
      ("authorization", &basic_header),
      ("content-type", "application/x-www-form-urlencoded"),
    ],
    Body::from(token_form),
  )
  .await;
  assert_eq!(status, StatusCode::OK);
  let token_json: Value = serde_json::from_slice(&token_bytes).unwrap();
  assert!(
    token_json["access_token"]
      .as_str()
      .is_some_and(|t| t.starts_with(auth::OAT_PREFIX))
  );

  cleanup_users_and_workspaces(&db, &[ws_id], &[user_id]).await;
}

// ── 3. MCP transfer tickets ──────────────────────────────────────────────────

#[tokio::test]
async fn mcp_transfer_pg_upload_demotion_download_and_e2ee_refusal() {
  let Some(db) = pool().await else { return };
  let (owner_id, _) = seed_verified_user(&db, "xfer-owner", "Xfer-Pass-1!").await;
  let (editor_id, _) = seed_verified_user(&db, "xfer-editor", "Xfer-Pass-2!").await;
  let plain_ws = seed_workspace(&db, owner_id, false).await;
  let e2ee_ws = seed_workspace(&db, owner_id, true).await;

  sqlx::query(
    "INSERT INTO workspace_members(workspace_id, user_id, role, position) VALUES($1, $2, 'editor'::workspace_role, $3)",
  )
  .bind(plain_ws)
  .bind(editor_id)
  .bind(super::workspaces::pad_position(2))
  .execute(&db)
  .await
  .unwrap();

  let file_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO files(id, workspace_id, uploaded_by, object_key, original_name, mime_type, byte_size, is_encrypted) \
     VALUES($1, $2, $3, $4, 'diagram.png', 'image/png', 128, false)",
  )
  .bind(file_id)
  .bind(plain_ws)
  .bind(owner_id)
  .bind(format!("workspaces/{plain_ws}/{file_id}-diagram.png"))
  .execute(&db)
  .await
  .unwrap();

  let state = test_state(&db, true);
  let app = test_router(state);

  let now = Utc::now().timestamp() as usize;
  let owner_auth = format!("Bearer {}", mint_jwt(owner_id, now));
  let editor_auth = format!("Bearer {}", mint_jwt(editor_id, now));

  // 1) Editor creates an upload ticket
  let (status, _, up_ticket) = send_json(
    &app,
    Method::POST,
    &format!("/api/workspaces/{plain_ws}/files/mcp-upload-ticket"),
    &[("authorization", &editor_auth)],
    json!({
      "file_name": "note.png",
      "mime_type": "image/png",
      "byte_size": 4,
    }),
  )
  .await;
  assert_eq!(
    status,
    StatusCode::OK,
    "upload ticket creation failed: {up_ticket}"
  );
  let upload_url = up_ticket["upload_url"].as_str().unwrap();
  let upload_token = upload_url.rsplit('/').next().unwrap();

  // 2) Demote editor -> viewer; completing upload ticket must be refused (403)
  sqlx::query(
    "UPDATE workspace_members SET role = 'viewer'::workspace_role WHERE workspace_id = $1 AND user_id = $2",
  )
  .bind(plain_ws)
  .bind(editor_id)
  .execute(&db)
  .await
  .unwrap();

  let (status, _, _) = send(
    &app,
    Method::PUT,
    &format!("/api/public/mcp-uploads/{upload_token}"),
    &[("content-type", "image/png")],
    Body::from(vec![1u8, 2, 3, 4]),
  )
  .await;
  assert_eq!(
    status,
    StatusCode::FORBIDDEN,
    "demoted viewer must be refused when completing upload ticket"
  );

  // 3) Owner creates a download ticket and redeems it -> 307 redirect + no-store
  let (status, _, dl_ticket) = send_json(
    &app,
    Method::POST,
    &format!("/api/workspaces/{plain_ws}/files/{file_id}/mcp-download-ticket"),
    &[("authorization", &owner_auth)],
    json!({}),
  )
  .await;
  assert_eq!(
    status,
    StatusCode::OK,
    "download ticket creation failed: {dl_ticket}"
  );
  let download_url = dl_ticket["download_url"].as_str().unwrap();
  let download_token = download_url.rsplit('/').next().unwrap();

  let (status, dl_headers, _) = send(
    &app,
    Method::GET,
    &format!("/api/public/mcp-downloads/{download_token}"),
    &[],
    Body::empty(),
  )
  .await;
  assert_eq!(status, StatusCode::TEMPORARY_REDIRECT);
  assert!(
    dl_headers
      .get(header::LOCATION)
      .and_then(|v| v.to_str().ok())
      .is_some_and(|loc| loc.contains("diagram.png")),
    "redirect location should target the presigned blob URL"
  );
  assert_eq!(
    dl_headers
      .get(header::CACHE_CONTROL)
      .and_then(|v| v.to_str().ok()),
    Some("no-store")
  );

  // 4) E2EE workspace refuses both upload and download ticket creation
  let (status, _, _) = send_json(
    &app,
    Method::POST,
    &format!("/api/workspaces/{e2ee_ws}/files/mcp-upload-ticket"),
    &[("authorization", &owner_auth)],
    json!({
      "file_name": "secret.png",
      "mime_type": "image/png",
      "byte_size": 16,
    }),
  )
  .await;
  assert!(
    matches!(status, StatusCode::BAD_REQUEST | StatusCode::FORBIDDEN),
    "E2EE upload ticket must be refused, got {status}"
  );

  let (status, _, _) = send_json(
    &app,
    Method::POST,
    &format!("/api/workspaces/{e2ee_ws}/files/{file_id}/mcp-download-ticket"),
    &[("authorization", &owner_auth)],
    json!({}),
  )
  .await;
  assert!(
    matches!(status, StatusCode::BAD_REQUEST | StatusCode::FORBIDDEN),
    "E2EE download ticket must be refused, got {status}"
  );

  cleanup_users_and_workspaces(&db, &[plain_ws, e2ee_ws], &[owner_id, editor_id]).await;
}

// ── 4. Sessions list, single-family revoke & cross-user isolation ────────────

#[tokio::test]
async fn sessions_pg_list_revoke_single_family_and_cross_user_isolation() {
  let Some(db) = pool().await else { return };
  let pw_a = "Sessions-UserA-123!";
  let pw_b = "Sessions-UserB-123!";
  let (user_a, email_a) = seed_verified_user(&db, "sess-a", pw_a).await;
  let (user_b, email_b) = seed_verified_user(&db, "sess-b", pw_b).await;
  let state = test_state(&db, false);
  let app = test_router(state);

  // Login User A twice (two distinct refresh families)
  let (s1, _, login_a1) = send_json(
    &app,
    Method::POST,
    "/api/auth/login",
    &[("user-agent", "mica-desktop/0.15.16 (Macintosh; macOS)")],
    json!({ "email": email_a, "password": pw_a }),
  )
  .await;
  assert_eq!(s1, StatusCode::OK);
  let jwt_a1 = login_a1["access_token"].as_str().unwrap().to_string();
  let rt_a1 = login_a1["refresh_token"].as_str().unwrap().to_string();

  let (s2, _, login_a2) = send_json(
    &app,
    Method::POST,
    "/api/auth/login",
    &[("user-agent", "mica-cli/0.15.16 (Linux)")],
    json!({ "email": email_a, "password": pw_a }),
  )
  .await;
  assert_eq!(s2, StatusCode::OK);
  let rt_a2 = login_a2["refresh_token"].as_str().unwrap().to_string();

  // Login User B once
  let (sb, _, login_b) = send_json(
    &app,
    Method::POST,
    "/api/auth/login",
    &[],
    json!({ "email": email_b, "password": pw_b }),
  )
  .await;
  assert_eq!(sb, StatusCode::OK);
  let jwt_b = login_b["access_token"].as_str().unwrap().to_string();

  let auth_a = format!("Bearer {jwt_a1}");
  let auth_b = format!("Bearer {jwt_b}");

  // 1) User A lists 2 active sessions and marks family 1 as current
  let (status, _, list_bytes) = send(
    &app,
    Method::GET,
    "/api/auth/sessions",
    &[("authorization", &auth_a), ("x-mica-refresh-token", &rt_a1)],
    Body::empty(),
  )
  .await;
  assert_eq!(status, StatusCode::OK);
  let list_json: Value = serde_json::from_slice(&list_bytes).unwrap();
  let sessions = list_json["sessions"].as_array().unwrap();
  assert_eq!(sessions.len(), 2);
  let current = sessions
    .iter()
    .find(|s| s["is_current"] == json!(true))
    .expect("session 1 must be marked current");
  let other = sessions
    .iter()
    .find(|s| s["is_current"] == json!(false))
    .expect("session 2 must be non-current");
  let other_family = other["family_id"].as_str().unwrap().to_string();
  let current_family = current["family_id"].as_str().unwrap().to_string();
  assert_ne!(current_family, other_family);

  // 2) Cross-user isolation: User B cannot revoke User A's session (404)
  let (status, _, _) = send(
    &app,
    Method::DELETE,
    &format!("/api/auth/sessions/{other_family}"),
    &[("authorization", &auth_b)],
    Body::empty(),
  )
  .await;
  assert_eq!(status, StatusCode::NOT_FOUND);

  // 3) User A revokes single family (`other_family`) -> 204
  let (status, _, _) = send(
    &app,
    Method::DELETE,
    &format!("/api/auth/sessions/{other_family}"),
    &[("authorization", &auth_a)],
    Body::empty(),
  )
  .await;
  assert_eq!(status, StatusCode::NO_CONTENT);

  // Revoked family's refresh token no longer refreshes
  let (status, _, _) = send_json(
    &app,
    Method::POST,
    "/api/auth/refresh",
    &[],
    json!({ "refresh_token": rt_a2 }),
  )
  .await;
  assert_eq!(status, StatusCode::UNAUTHORIZED);

  // Remaining list shows only the current family
  let (status, _, after_bytes) = send(
    &app,
    Method::GET,
    "/api/auth/sessions",
    &[("authorization", &auth_a), ("x-mica-refresh-token", &rt_a1)],
    Body::empty(),
  )
  .await;
  assert_eq!(status, StatusCode::OK);
  let after_json: Value = serde_json::from_slice(&after_bytes).unwrap();
  let remaining = after_json["sessions"].as_array().unwrap();
  assert_eq!(remaining.len(), 1);
  assert_eq!(remaining[0]["family_id"], json!(current_family));

  cleanup_users_and_workspaces(&db, &[], &[user_a, user_b]).await;
}

// ── 5. Document share: custom slug, password+HMAC cookie, expiry 410, .md ────

#[tokio::test]
async fn share_pg_custom_slug_password_unlock_cookie_expiry_and_raw_markdown() {
  let Some(db) = pool().await else { return };
  let (user_id, _) = seed_verified_user(&db, "share-user", "Share-Pass-123!").await;
  let ws_id = seed_workspace(&db, user_id, false).await;

  let doc_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO documents(id, workspace_id, root_block_id, created_by) VALUES($1, $2, 'root', $3)",
  )
  .bind(doc_id)
  .bind(ws_id)
  .bind(user_id)
  .execute(&db)
  .await
  .unwrap();
  let parsed = mica_md::parse(
    "Secret share paragraph with **bold** text.",
    &mica_md::ParseOptions::default(),
  );
  let payload = mica_md::DocumentSnapshotPayload {
    schema_version: 1,
    root_block_id: parsed.root_block_id,
    blocks: parsed.blocks,
  };
  let mut tx = db.begin().await.unwrap();
  mica_app_core::sync::seed_base_tx(&mut tx, doc_id, payload)
    .await
    .unwrap();
  tx.commit().await.unwrap();
  let view_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO views(id, workspace_id, parent_view_id, object_id, object_type, name, position, created_by) \
     VALUES($1, $2, NULL, $3, 'document'::object_type, 'Shared Page', '0', $4)",
  )
  .bind(view_id)
  .bind(ws_id)
  .bind(doc_id)
  .bind(user_id)
  .execute(&db)
  .await
  .unwrap();

  let state = test_state(&db, false);
  let app = test_router(state);
  let auth_header = format!(
    "Bearer {}",
    mint_jwt(user_id, Utc::now().timestamp() as usize)
  );
  let slug = format!("doc-{}", &Uuid::new_v4().simple().to_string()[..10]);
  let share_pw = "share-secret-pw-99";

  // 1) Create share & configure slug + password + expiry
  let (status, _, _) = send_json(
    &app,
    Method::POST,
    &format!("/api/workspaces/{ws_id}/documents/{doc_id}/share"),
    &[("authorization", &auth_header)],
    json!({}),
  )
  .await;
  assert_eq!(status, StatusCode::OK);

  let (status, _, opts) = send_json(
    &app,
    Method::PATCH,
    &format!("/api/workspaces/{ws_id}/documents/{doc_id}/share"),
    &[("authorization", &auth_header)],
    json!({
      "slug": slug,
      "password": share_pw,
      "expires_in_days": 7,
    }),
  )
  .await;
  assert_eq!(status, StatusCode::OK, "update share failed: {opts}");
  assert_eq!(opts["slug"], json!(slug));
  assert_eq!(opts["has_password"], json!(true));
  assert!(opts["expires_at"].as_str().is_some());

  // 2) Locked without cookie (both HTML and `.md`)
  let (status, _, _) = send(&app, Method::GET, &format!("/s/{slug}"), &[], Body::empty()).await;
  assert_eq!(status, StatusCode::UNAUTHORIZED);
  let (status, _, _) = send(
    &app,
    Method::GET,
    &format!("/s/{slug}.md"),
    &[],
    Body::empty(),
  )
  .await;
  assert_eq!(status, StatusCode::UNAUTHORIZED);

  // 3) Wrong password stays 401 without cookie
  let (status, wrong_headers, _) = send(
    &app,
    Method::POST,
    &format!("/s/{slug}"),
    &[("content-type", "application/x-www-form-urlencoded")],
    Body::from("password=wrong-guess"),
  )
  .await;
  assert_eq!(status, StatusCode::UNAUTHORIZED);
  assert!(wrong_headers.get(header::SET_COOKIE).is_none());

  // 4) Correct password returns 303 + HMAC HttpOnly unlock cookie
  let (status, unlock_headers, _) = send(
    &app,
    Method::POST,
    &format!("/s/{slug}"),
    &[("content-type", "application/x-www-form-urlencoded")],
    Body::from(format!("password={share_pw}")),
  )
  .await;
  assert_eq!(status, StatusCode::SEE_OTHER);
  let set_cookie = unlock_headers
    .get(header::SET_COOKIE)
    .expect("unlock must set HttpOnly cookie")
    .to_str()
    .unwrap();
  let cookie_pair = set_cookie.split(';').next().unwrap().to_string();
  assert!(cookie_pair.starts_with("mica_su_"));

  // 5) With unlock cookie: `/s/{slug}` renders HTML and `/s/{slug}.md` renders raw Markdown
  let (status, _, html_bytes) = send(
    &app,
    Method::GET,
    &format!("/s/{slug}"),
    &[("cookie", &cookie_pair)],
    Body::empty(),
  )
  .await;
  assert_eq!(status, StatusCode::OK);
  let html = String::from_utf8(html_bytes).unwrap();
  assert!(html.contains("Secret share paragraph"));

  let (status, md_headers, md_bytes) = send(
    &app,
    Method::GET,
    &format!("/s/{slug}.md"),
    &[("cookie", &cookie_pair)],
    Body::empty(),
  )
  .await;
  assert_eq!(status, StatusCode::OK);
  assert!(
    md_headers
      .get(header::CONTENT_TYPE)
      .and_then(|v| v.to_str().ok())
      .is_some_and(|ct| ct.starts_with("text/markdown")),
    "raw .md share must serve text/markdown"
  );
  let md = String::from_utf8(md_bytes).unwrap();
  assert!(md.contains("Secret share paragraph with **bold** text."));

  // 6) Expired share returns 410 Gone for both HTML and `.md`
  sqlx::query(
    "UPDATE document_shares SET expires_at = now() - interval '1 hour' WHERE document_id = $1",
  )
  .bind(doc_id)
  .execute(&db)
  .await
  .unwrap();

  let (status, _, _) = send(
    &app,
    Method::GET,
    &format!("/s/{slug}"),
    &[("cookie", &cookie_pair)],
    Body::empty(),
  )
  .await;
  assert_eq!(status, StatusCode::GONE);

  let (status, _, _) = send(
    &app,
    Method::GET,
    &format!("/s/{slug}.md"),
    &[("cookie", &cookie_pair)],
    Body::empty(),
  )
  .await;
  assert_eq!(status, StatusCode::GONE);

  cleanup_users_and_workspaces(&db, &[ws_id], &[user_id]).await;
}

// ── 6. Files list SQL `only_unreferenced` pagination ─────────────────────────

#[tokio::test]
async fn files_pg_only_unreferenced_sql_pagination_is_accurate() {
  let Some(db) = pool().await else { return };
  let (user_id, _) = seed_verified_user(&db, "files-page", "Files-Pass-123!").await;
  let ws_id = seed_workspace(&db, user_id, false).await;

  // Seed 3 files (newest = f3, middle = f2, oldest = f1), with f3 referenced by a doc
  // so that in-memory filtering after LIMIT 1 would have returned 0 items for page 1!
  let f1 = Uuid::new_v4();
  let f2 = Uuid::new_v4();
  let f3 = Uuid::new_v4();
  let base_time = Utc::now();
  for (idx, (fid, name, bytes)) in [
    (f1, "old-unref.png", 100i64),
    (f2, "mid-unref.png", 200i64),
    (f3, "newest-ref.png", 300i64),
  ]
  .into_iter()
  .enumerate()
  {
    sqlx::query(
      "INSERT INTO files(id, workspace_id, uploaded_by, object_key, original_name, mime_type, byte_size, is_encrypted, created_at) \
       VALUES($1, $2, $3, $4, $5, 'image/png', $6, false, $7)",
    )
    .bind(fid)
    .bind(ws_id)
    .bind(user_id)
    .bind(format!("workspaces/{ws_id}/{fid}-{name}"))
    .bind(name)
    .bind(bytes)
    .bind(base_time + chrono::Duration::seconds(idx as i64))
    .execute(&db)
    .await
    .unwrap();
  }

  let doc_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO documents(id, workspace_id, root_block_id, created_by) VALUES($1, $2, 'root', $3)",
  )
  .bind(doc_id)
  .bind(ws_id)
  .bind(user_id)
  .execute(&db)
  .await
  .unwrap();
  sqlx::query(
    "INSERT INTO views(id, workspace_id, parent_view_id, object_id, object_type, name, position, created_by) \
     VALUES($1, $2, NULL, $3, 'document'::object_type, 'Ref Doc', '0', $4)",
  )
  .bind(Uuid::new_v4())
  .bind(ws_id)
  .bind(doc_id)
  .bind(user_id)
  .execute(&db)
  .await
  .unwrap();
  sqlx::query(
    "INSERT INTO document_yrs_base(document_id, state, state_vector, base_rid, file_ids) \
     VALUES($1, $2, $3, 0, $4)",
  )
  .bind(doc_id)
  .bind(Vec::<u8>::new())
  .bind(Vec::<u8>::new())
  .bind(vec![f3.to_string()])
  .execute(&db)
  .await
  .unwrap();

  let state = test_state(&db, false);
  let app = test_router(state);
  let auth_header = format!(
    "Bearer {}",
    mint_jwt(user_id, Utc::now().timestamp() as usize)
  );

  // Page 1 (limit=1, offset=0) with only_unreferenced=true MUST return f2 and total_files=2, total_bytes=300
  let (status, _, bytes1) = send(
    &app,
    Method::GET,
    &format!("/api/workspaces/{ws_id}/files?only_unreferenced=true&limit=1&offset=0"),
    &[("authorization", &auth_header)],
    Body::empty(),
  )
  .await;
  assert_eq!(status, StatusCode::OK);
  let page1: Value = serde_json::from_slice(&bytes1).unwrap();
  assert_eq!(page1["total_files"], json!(2));
  assert_eq!(page1["total_bytes"], json!(300));
  assert_eq!(page1["files"].as_array().unwrap().len(), 1);
  assert_eq!(page1["files"][0]["id"], json!(f2));

  // Page 2 (limit=1, offset=1) returns f1
  let (status, _, bytes2) = send(
    &app,
    Method::GET,
    &format!("/api/workspaces/{ws_id}/files?only_unreferenced=true&limit=1&offset=1"),
    &[("authorization", &auth_header)],
    Body::empty(),
  )
  .await;
  assert_eq!(status, StatusCode::OK);
  let page2: Value = serde_json::from_slice(&bytes2).unwrap();
  assert_eq!(page2["files"].as_array().unwrap().len(), 1);
  assert_eq!(page2["files"][0]["id"], json!(f1));

  cleanup_users_and_workspaces(&db, &[ws_id], &[user_id]).await;
}

fn url_encode_simple(s: &str) -> String {
  let mut out = String::with_capacity(s.len());
  for b in s.bytes() {
    if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
      out.push(b as char);
    } else {
      out.push_str(&format!("%{b:02X}"));
    }
  }
  out
}

fn extract_query_param(url: &str, key: &str) -> Option<String> {
  let parsed = reqwest::Url::parse(url).ok()?;
  parsed
    .query_pairs()
    .find(|(k, _)| k == key)
    .map(|(_, v)| v.into_owned())
}
