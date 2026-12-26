use anyhow::Context;
use axum::Router;
use mica_app_core::AppState;
use mica_infra::{
  AppConfig, Environment, connect_pg_pool, run_migrations, telemetry::init_tracing,
};
use tokio::net::TcpListener;
use tower_http::{cors::CorsLayer, trace::TraceLayer};
use tracing::info;

mod blob_gc;
mod bucket;
#[cfg(test)]
mod budget_tests;
mod http_client;
mod mail;
mod metrics;
mod origin;
mod password_strength;
mod rate_limit;
mod routes;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
  init_tracing();

  // No subcommands: `audit-legacy-orphans` was a one-time tool, retired once
  // its production backfill had run (v0.13.47; removed 2026-10-21).
  if std::env::args().len() > 1 {
    anyhow::bail!("usage: mica-api-server (takes no arguments)");
  }

  let config = AppConfig::from_env().context("failed to load configuration")?;
  let db = connect_pg_pool(&config)
    .await
    .context("failed to connect to PostgreSQL")?;
  run_migrations(&db)
    .await
    .context("failed to run database migrations")?;

  // The signing key, resolved AFTER migrations because an unconfigured instance
  // mints its own into a table they create. `JWT_SECRET` still wins when set —
  // and is still held to the strict bar in `AppConfig::from_env`.
  let mut config = config;
  config.jwt_secret = mica_infra::ensure_jwt_secret(&db, &config.jwt_secret)
    .await
    .context("failed to resolve the JWT signing key")?;

  // One-time backfill of the derived columns on `document_yrs_base` —
  // `content_text` (search, migration 0012) and `link_targets` (backlinks, 0019)
  // — for rows that predate them, since deriving either needs the yrs decode,
  // which is Rust, not SQL. Idempotent: only touches rows still carrying a
  // sentinel, so it is cheap on every subsequent boot. Best effort: a decode
  // failure warn-logs and skips that document (it misses search / backlinks
  // until it's next edited) but never blocks startup.
  //
  // In the BACKGROUND, not before `bind`. A migration that adds a derived
  // column (0030 `file_ids`) makes every row a sentinel, so the first boot
  // after it decodes the whole table — and while that ran inline the port was
  // closed: 0.13.58's first deploy went unhealthy on the 100 s healthcheck,
  // was rolled back, and the previous version could not start on the migrated
  // schema. Nothing here needs it done before traffic: search, backlinks and
  // blob GC all treat a sentinel row as "not derived yet", and the write is
  // conditional on the state it was derived from (see the function).
  {
    let db = db.clone();
    tokio::spawn(async move {
      match mica_app_core::sync::backfill_derived_columns(&db).await {
        Ok(filled) if filled > 0 => info!("derived-column backfill: indexed {filled} document(s)"),
        Ok(_) => {}
        Err(error) => {
          tracing::warn!(%error, "derived-column backfill failed; search/backlinks may miss some documents until next edit")
        }
      }
    });
  }

  // Test-environment convenience: keep the seeded test account's credentials
  // valid across restarts and DB resets. AppConfig never populates this in
  // production.
  if let Some(seed) = &config.seed_test_user {
    routes::auth::seed_test_user(&db, &seed.email, &seed.password)
      .await
      .context("failed to seed the test user")?;
    tracing::warn!(email = %seed.email, "seeded test user (MICA_SEED_TEST_USER) — test environments only");
  }

  // Who administers this instance. Instance-wide settings (the AI provider and
  // its key) are admin-only, so an instance with no admin cannot be configured
  // at all — and migration 0021 could only GUESS at the answer when it added
  // the flag to an instance that already had accounts.
  //
  // That guess was "the oldest account stood the instance up", and it was wrong
  // the first time it ran for real: the oldest account was `demo@mica.dev`, a
  // dev seed, while the operator had signed up three days later. Every other
  // heuristic fails somewhere too (both accounts owned workspaces, so "owns
  // workspaces" would not have separated them either), and being wrong locks
  // the operator out or hands the flag to someone else on a shared instance.
  //
  // So: no more guessing. New instances are unambiguous — the first signup gets
  // it inside the same INSERT — and an existing instance gets an explicit lever
  // here. Idempotent, additive (it never revokes), and safe to leave set.
  if let Ok(email) = std::env::var("MICA_ADMIN_EMAIL") {
    let email = email.trim().to_lowercase();
    if !email.is_empty() {
      match sqlx::query("UPDATE users SET is_admin = true WHERE lower(email) = $1")
        .bind(&email)
        .execute(&db)
        .await
      {
        Ok(result) if result.rows_affected() > 0 => {
          info!(%email, "granted admin (MICA_ADMIN_EMAIL)")
        }
        Ok(_) => tracing::warn!(%email, "MICA_ADMIN_EMAIL names no account on this instance"),
        Err(error) => tracing::warn!(%error, "could not apply MICA_ADMIN_EMAIL"),
      }
    }
  }

  // An instance with accounts but no admin has no way to reach its own AI
  // settings. Say so at boot rather than letting it surface as a greyed-out
  // dialog with no explanation — which is exactly how it surfaced the first
  // time, and the screen gives the reader no way to know the fix is a database
  // row.
  if let Ok(Some((users, admins))) = sqlx::query_as::<_, (i64, i64)>(
    "SELECT count(*), count(*) FILTER (WHERE is_admin) FROM users WHERE deleted_at IS NULL",
  )
  .fetch_optional(&db)
  .await
    && users > 0
    && admins == 0
  {
    tracing::warn!(
      users,
      "no account on this instance is an admin, so nobody can change the AI \
         provider settings. Set MICA_ADMIN_EMAIL to the operator's address and \
         restart."
    );
  }

  // Any import still marked `running` belonged to a process that no longer
  // exists — this one just started. Left alone they are a progress bar that can
  // never advance, which is worse than no record at all: the user sees "importing"
  // forever while the pages that DID land sit there unexplained. See
  // migration 0023.
  match mica_app_core::import_store::mark_interrupted(&db).await {
    0 => {}
    n => tracing::warn!(
      jobs = n,
      "marked import job(s) as interrupted — they were running when the server \
       last stopped, and whatever they had already imported is still in the workspace"
    ),
  }

  let addr = config.http_addr;
  // Log by default; Aliyun DirectMail when MICA_MAIL_BACKEND=directmail is set.
  let mailer = mail::build_mailer();
  let state = AppState::new(config, db, mailer);
  // Warm the in-process body-text index so the first search does not pay the
  // full load (it would still work — `search_views` refreshes on every call,
  // and the refresh lock makes an early search wait for this load instead of
  // starting a second one). Failure is a warn, not a crash: the first search
  // will retry the same load and surface the error to an actual caller.
  //
  // In the BACKGROUND, not before `bind` — the same rule as the backfill above
  // (docs/dev/lessons.md §13: nothing proportional to the data on the startup
  // path). 0.13.62 kept it inline and made it heavier — the whole corpus copied
  // into one buffer and locked in RAM — and on the swapping production node
  // the api stayed closed past the healthcheck: the deploy rolled back.
  {
    let index = state.body_index.clone();
    let db = state.db.clone();
    tokio::spawn(async move {
      match index.refresh(&db).await {
        Ok(()) => {
          let (live, reserved, lock) = index.footprint().await;
          let documents = index.indexed_documents().await;
          info!(
            documents,
            body_mb = live >> 20,
            reserved_mb = reserved >> 20,
            memory = %lock,
            "body-text search index warmed"
          );
        }
        Err(error) => {
          tracing::warn!(%error, "body-text index warm-up failed; first search will retry")
        }
      }
    });
  }
  // The environment seeded `state.ai` above; a row saved by an admin replaces
  // it. Settings used to live ONLY in that lock, so every restart — i.e. every
  // deploy — quietly un-configured AI and the settings dialog could not say
  // whether a key was set. See `AiConfig::load` for why the stored row wins.
  if let Some(stored) = mica_infra::AiConfig::load(&state.db).await {
    info!(provider = %stored.provider.as_str(), model = %stored.model, "loaded saved AI settings");
    *state.ai.write().await = Some(stored);
  }
  // Live sidebar trees: bridge Postgres `views` change NOTIFYs (migration 0025)
  // to the per-workspace WS rooms. Backgrounded for the life of the process; it
  // reconnects on its own and re-pings active rooms after a gap.
  tokio::spawn(routes::ws::views_change_listener(state.clone()));
  // Reclaim blobs no page points at any more. Backgrounded and best-effort: a
  // GC that stops is a disk-space problem, never a reason to fail a request.
  // No-op when object storage is not configured — nothing to reclaim.
  if let Some(storage) = state.storage.clone() {
    // Before anything can be uploaded there has to be a bucket, and nothing
    // else creates one. Awaited rather than backgrounded: it is one HEAD on a
    // store the api is about to depend on, and a bucket that appears after the
    // first upload attempt is not much better than no bucket. It never fails
    // startup — see `bucket::ensure_bucket`.
    bucket::ensure_bucket(&storage).await;

    // A blob is served by a 302 to the STORAGE origin, which is what keeps an
    // uploaded SVG's scripts away from the app's tokens: they run wherever the
    // bytes live, and that is a different origin. Configuring
    // `S3_PUBLIC_BASE_URL` to the app's own origin quietly removes that
    // boundary and turns "we allow SVG uploads" into stored XSS against the
    // session. Nothing else would notice — the upload succeeds, the image
    // renders, and only the origin changed.
    //
    // A warning rather than a refusal: the app cannot know that a shared origin
    // is wrong (a reverse proxy could be routing /blobs elsewhere entirely),
    // and refusing to start over a config the operator may have meant is worse
    // than saying so. Same shape as the plaintext-HTTP warning below.
    if let Some(public) = storage.public_base_url.as_deref() {
      let app = state.config.app_base_url.trim_end_matches('/');
      if !app.is_empty() && public.trim_end_matches('/').starts_with(app) {
        tracing::warn!(
          "S3_PUBLIC_BASE_URL ({public}) shares an origin with MICA_APP_BASE_URL \
           ({app}). Blob reads redirect there, so an uploaded SVG would execute \
           SAME-ORIGIN with the app and could read its session. Serve blobs from \
           a separate host (or leave S3_PUBLIC_BASE_URL unset to use presigned \
           GETs, which already are)."
        );
      }
    }
    blob_gc::spawn(state.db.clone(), storage);
  }
  // Samples how long it takes to get a pooled connection. The idle/in_use
  // gauges show saturation; this shows the WAIT, which is what 2026-08-03
  // actually looked like (acquire 3.3s) and what a 15s-sampled gauge can miss
  // entirely between two scrapes.
  metrics::spawn_pool_probe(state.db.clone());
  // The yrs-base backfill that used to run here is gone with S5: it built bases
  // out of `document_snapshots`, and migration 0016 dropped that table. It had
  // already finished its job — 1428 bases built on 0.13.3, leaving 3735 bases for
  // 3735 documents — which is exactly the precondition that made the drop safe.
  let mcp_loopback = routes::mcp::McpLoopbackBase::new();
  let app = app_router(state, mcp_loopback.clone());

  let listener = TcpListener::bind(addr)
    .await
    .with_context(|| format!("failed to bind HTTP listener on {addr}"))?;
  if let Ok(local_addr) = listener.local_addr() {
    mcp_loopback.set(routes::mcp::loopback_url_for(local_addr));
  }

  info!("HTTP server listening on {addr}");
  // Bound to something other than loopback means this port faces a network, and
  // this server only ever speaks plaintext HTTP — TLS is the reverse proxy's
  // job. Say so once at boot: the default (127.0.0.1) is safe and silent, so
  // the warning only fires for the deployment that actually took the risk,
  // which is the one where nobody wrote the proxy down anywhere.
  if !addr.ip().is_loopback() {
    tracing::warn!(
      "listening on {addr}, which is not loopback — this server speaks \
       plaintext HTTP only. Terminate TLS in front of it; without a proxy the \
       auth tokens (including the one in the WebSocket URL) cross the network \
       in the clear."
    );
  }

  // `into_make_service_with_connect_info` so the rate-limit middleware can read
  // the socket peer (ConnectInfo) as the fallback when there's no usable XFF.
  axum::serve(
    listener,
    app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
  )
  .with_graceful_shutdown(shutdown_signal())
  .await
  .context("HTTP server failed")?;

  Ok(())
}

fn app_router(state: AppState, mcp_loopback: routes::mcp::McpLoopbackBase) -> Router {
  // `layered_api` assembles /api: the guarded half under the scope guard
  // (authenticate + enforce token scopes), the signed-in Argon2 pair under
  // guard + throttle, and the public half bare. WebSocket routes keep their
  // own query-token auth.
  Router::new()
    .nest("/api", routes::layered_api(&state))
    .merge(routes::ws_router())
    .merge(routes::mcp_router())
    .merge(routes::share_router())
    .merge(routes::legal_router())
    .merge(routes::reset_router())
    // NOT under `/api`, and that placement IS the access control: nginx only
    // proxies /api, /ws, /mcp, /s and the two mail links, so this is reachable
    // from the compose network and not from the internet. See metrics.rs.
    .route("/metrics", axum::routing::get(metrics::metrics_handler))
    // Outermost of our own layers, so a request that never reaches a handler —
    // the route-level throttles answer 429 inside it — is still counted. Those
    // are exactly the requests you want to see during an incident, and a
    // middleware that only observes the happy path reports calm while the
    // front door is on fire.
    .layer(axum::middleware::from_fn(metrics::track))
    .layer(TraceLayer::new_for_http().make_span_with(http_trace_span))
    // The shared per-IP limiter + Argon2 semaphore the route-level throttles
    // (rate_limit.rs) extract.
    .layer(axum::Extension(rate_limit::AuthGuard::from_env()))
    .layer(axum::Extension(mcp_loopback))
    // Outermost: a CORS preflight is answered before any inner layer sees it.
    .layer(cors_layer(&state.config))
    .with_state(state)
}

/// Trace span for the HTTP layer (#37). `tower_http`'s default span records
/// the raw URI, and the WS/auth compatibility tail still carries the bearer
/// token in `?token=` (`auth::token_from_request`) — so any configuration
/// that turns request tracing up writes live tokens to the logs. The URI is
/// recorded through [`redacted_uri`]: path and every other query parameter
/// survive, the token value does not.
fn http_trace_span(request: &axum::http::Request<axum::body::Body>) -> tracing::Span {
  tracing::info_span!(
    "request",
    method = %request.method(),
    uri = %redacted_uri(request.uri()),
  )
}

/// The URI with sensitive query values replaced: `?token=abc` logs as
/// `?token=[redacted]` while the path and other parameters stay legible in
/// the log line, which is what makes a trace useful at all.
fn redacted_uri(uri: &axum::http::Uri) -> String {
  const SECRET_PARAMS: [&str; 1] = ["token"];
  let path = uri.path();
  let Some(query) = uri.query() else {
    return path.to_string();
  };
  let redacted = query
    .split('&')
    .map(|pair| {
      let key = pair.split('=').next().unwrap_or(pair);
      if SECRET_PARAMS.contains(&key) {
        format!("{key}=[redacted]")
      } else {
        pair.to_string()
      }
    })
    .collect::<Vec<_>>()
    .join("&");
  format!("{path}?{redacted}")
}

/// CORS policy. The bundled web app is served same-origin with `/api`, so it
/// never triggers CORS; this only governs third-party browser reads. In
/// production an empty allowlist denies all cross-origin (was
/// `CorsLayer::permissive()`, which let any site read the API); in development
/// the web app runs on a different localhost port than the API, so an empty
/// allowlist stays permissive there for convenience. Set `CORS_ALLOWED_ORIGINS`
/// (comma-separated) to grant specific origins in production.
fn cors_layer(config: &AppConfig) -> CorsLayer {
  use axum::http::{HeaderValue, Method, header};
  if !config.cors_allowed_origins.is_empty() {
    let origins: Vec<HeaderValue> = config
      .cors_allowed_origins
      .iter()
      .filter_map(|origin| origin.parse::<HeaderValue>().ok())
      .collect();
    return CorsLayer::new()
      .allow_origin(origins)
      .allow_methods([
        Method::GET,
        Method::POST,
        Method::PATCH,
        Method::DELETE,
        Method::OPTIONS,
      ])
      .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE]);
  }
  match config.environment {
    Environment::Production => CorsLayer::new(),
    _ => CorsLayer::permissive(),
  }
}

async fn shutdown_signal() {
  let ctrl_c = async {
    tokio::signal::ctrl_c()
      .await
      .expect("failed to install Ctrl+C handler");
  };

  #[cfg(unix)]
  let terminate = async {
    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
      .expect("failed to install SIGTERM handler")
      .recv()
      .await;
  };

  #[cfg(not(unix))]
  let terminate = std::future::pending::<()>();

  tokio::select! {
    _ = ctrl_c => {},
    _ = terminate => {},
  }
}

#[cfg(test)]
mod trace_log_tests {
  use super::redacted_uri;

  fn redacted(uri: &str) -> String {
    redacted_uri(&uri.parse().expect("a valid URI in a test"))
  }

  /// #37: the WS compatibility tail still puts the bearer token in the query
  /// string; a trace line must never carry it.
  #[test]
  fn the_token_value_is_redacted_wherever_it_sits() {
    assert_eq!(redacted("/ws?token=secret-token"), "/ws?token=[redacted]");
    assert_eq!(
      redacted("/ai/ws?workspace=abc&token=secret-token&version=3"),
      "/ai/ws?workspace=abc&token=[redacted]&version=3"
    );
  }

  /// A URI that carries no secret must survive UNTOUCHED — the trace is only
  /// useful if the rest of the request line stays legible.
  #[test]
  fn everything_else_is_left_alone() {
    assert_eq!(redacted("/api/health"), "/api/health");
    assert_eq!(
      redacted("/api/documents?workspace_id=abc&limit=10"),
      "/api/documents?workspace_id=abc&limit=10"
    );
    // Only the exact parameter name counts; lookalikes are not credentials.
    assert_eq!(redacted("/x?tokens=1&mytoken=2"), "/x?tokens=1&mytoken=2");
  }
}

#[cfg(test)]
mod not_found_body_tests {
  use axum::response::IntoResponse;
  use mica_infra::ApiError;

  /// The payload `app_router`'s `/api` fallback answers with. Pinned because an
  /// unmatched path used to come back as a bare status with NO body, which is
  /// precisely the response someone gets while guessing at an undocumented API
  /// — the one place a machine-readable reason is worth most. Covers the shape,
  /// not the wiring: that the fallback sits AFTER the scope guard (so a missing
  /// path reads as 404, never 401) is asserted by the comment there and by the
  /// deploy smoke check, since building the real router needs an AppState.
  #[tokio::test]
  async fn unmatched_api_path_answers_with_a_json_reason() {
    let response = ApiError::NotFound.into_response();
    assert_eq!(response.status(), axum::http::StatusCode::NOT_FOUND);

    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
      .await
      .expect("error body should be readable");
    let body: serde_json::Value =
      serde_json::from_slice(&bytes).expect("error body should be JSON, not empty");

    assert_eq!(body["code"], "not_found");
    assert!(
      body["message"].as_str().is_some_and(|m| !m.is_empty()),
      "a reason with no message is the empty body again, wearing JSON: {body}"
    );
  }
}

#[cfg(test)]
mod cors_layer_extension_origin_tests {
  use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode, header},
    routing::{get, post},
  };
  use mica_infra::{AppConfig, Environment};
  use tower::ServiceExt;

  use super::cors_layer;

  fn prod_config_no_allowlist() -> AppConfig {
    AppConfig {
      environment: Environment::Production,
      http_addr: "127.0.0.1:8080".parse().unwrap(),
      database_url: "postgres://127.0.0.1:1/mica".to_string(),
      database_max_connections: 1,
      jwt_secret: "cors-test-secret".to_string(),
      ws_min_protocol: 1,
      access_token_ttl_seconds: 60,
      refresh_token_ttl_seconds: 60,
      cors_allowed_origins: Vec::new(),
      seed_test_user: None,
      registration_enabled: false,
      workspace_quota_bytes: 0,
      owner_quota_bytes: 0,
      search_index_mlock: false,
      sync_tuning: Default::default(),
      app_base_url: "https://mica.example.com".to_string(),
      mcp_http_enabled: true,
    }
  }

  /// Browser extensions (Chrome / Edge / Firefox) holding host permission for a
  /// Mica server send `Origin: chrome-extension://...` or `moz-extension://...`
  /// alongside `Authorization: Bearer <PAT>`. Production `CorsLayer::new()` must
  /// not reject these requests (it simply omits ACAO headers, which host-granted
  /// extension background fetches do not require).
  #[tokio::test]
  async fn production_cors_layer_allows_extension_origin_requests() {
    let app = Router::new()
      .route("/api/health", get(|| async { StatusCode::OK }))
      .route(
        "/api/workspaces/demo/documents/import/markdown",
        post(|| async { StatusCode::OK }),
      )
      .layer(cors_layer(&prod_config_no_allowlist()));

    for origin in [
      "chrome-extension://abcdefghijklmnopabcdefghijklmnop",
      "moz-extension://12345678-1234-1234-1234-123456789abc",
    ] {
      let get_req = Request::builder()
        .method(Method::GET)
        .uri("/api/health")
        .header(header::ORIGIN, origin)
        .body(Body::empty())
        .unwrap();
      let get_res = app.clone().oneshot(get_req).await.unwrap();
      assert_eq!(get_res.status(), StatusCode::OK, "GET from {origin}");

      let post_req = Request::builder()
        .method(Method::POST)
        .uri("/api/workspaces/demo/documents/import/markdown")
        .header(header::ORIGIN, origin)
        .header(header::AUTHORIZATION, "Bearer mica_pat_test")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{}"))
        .unwrap();
      let post_res = app.clone().oneshot(post_req).await.unwrap();
      assert_eq!(post_res.status(), StatusCode::OK, "POST from {origin}");
    }
  }
}
