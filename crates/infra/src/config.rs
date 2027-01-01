use std::{env, net::SocketAddr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Environment {
  Development,
  Test,
  Production,
}

impl Environment {
  /// Fail-CLOSED (#36): only an exact `development` or `test` opts out of
  /// production. A typo (`prodution`), a guess (`Production` used to pass,
  /// mixed-case did not), or trailing whitespace must never widen into the
  /// permissive development posture — Development skips the JWT strength
  /// check, widens CORS, disables the CSRF Origin check, and drops the
  /// `Secure` cookie flag, every one of which is the WRONG failure mode for a
  /// misconfigured self-hosted node. Unknown values therefore resolve to
  /// Production, the strict environment — the same polarity
  /// [`registration_open`] uses, where a typo leaves the door shut.
  fn from_env_value(value: &str) -> Self {
    match value {
      "development" => Self::Development,
      "test" => Self::Test,
      _ => Self::Production,
    }
  }
}

#[derive(Debug, Clone)]
pub struct AppConfig {
  pub environment: Environment,
  pub http_addr: SocketAddr,
  pub database_url: String,
  pub database_max_connections: u32,
  pub jwt_secret: String,
  /// Lowest WS sync-protocol version this server still accepts.
  ///
  /// Defaults to 1 after op-model retirement. Older clients receive
  /// `client_too_old` and must upgrade. `MICA_WS_MIN_PROTOCOL` can override it.
  pub ws_min_protocol: u32,
  /// Lifetime of the stateless access JWT. It cannot be revoked before it
  /// expires, so this also bounds the revocation window.
  pub access_token_ttl_seconds: i64,
  /// How long a sign-in survives without touching the password again. The
  /// access token above stays short — it is an unrevocable JWT — and the
  /// refresh token carries the session across its expiry.
  pub refresh_token_ttl_seconds: i64,
  /// Browser origins allowed to read the API cross-origin (CORS). Empty in
  /// production = deny all cross-origin (the bundled web app is same-origin with
  /// /api and needs no grant); set `CORS_ALLOWED_ORIGINS` (comma-separated) to
  /// opt origins in. In development an empty list stays permissive so the
  /// web app on a different localhost port than the API still works.
  pub cors_allowed_origins: Vec<String>,
  /// Test-environment convenience: `MICA_SEED_TEST_USER=email:password`
  /// upserts this account at startup (creating it or resetting its password)
  /// so E2E runs always have known credentials. Hard-ignored in production.
  pub seed_test_user: Option<SeedTestUser>,
  /// Whether public self-registration (`POST /auth/register`) is open.
  /// **Default false.** Set `MICA_REGISTRATION_ENABLED=true` (or `1`/`yes`/`on`)
  /// to open it; anything else — including a typo — keeps it closed, which is the
  /// safe direction for a switch whose failure mode is "strangers can mint
  /// accounts on my node". Refuses with 403; login and refresh for existing users
  /// are untouched, and `auth::register` still lets a brand-new instance create
  /// its very first account.
  pub registration_enabled: bool,
  /// Ceiling on the total bytes of stored files per WORKSPACE. `0` = unlimited.
  /// Set `MICA_WORKSPACE_QUOTA_BYTES`; defaults to 5 GiB.
  ///
  /// Per workspace rather than per instance because that is the unit a person
  /// owns and can clean up — an instance-wide cap gives whoever fills it first
  /// the power to stop everyone else. It bounds the damage one workspace can do;
  /// bounding the NUMBER of workspaces is [`registration_enabled`]'s job, and
  /// neither limit means much without the other.
  ///
  /// 5 GiB is chosen against measured reality and against what comparable
  /// products give away, not taste. The largest workspace on the production node
  /// holds 57 MB, so this is ~94× headroom for real use while still capping a
  /// single workspace well below a disk. It matches the free tier of AppFlowy
  /// Cloud (5 GB) — the nearest analogue that publishes a number at all;
  /// Notion caps per FILE and not per workspace, and AFFiNE's equivalent exists
  /// to price tiers rather than to protect a disk.
  ///
  /// It was 1 GiB until 2026-08-06. Nothing was wrong with it — the ceiling
  /// simply sat closer to a real workspace than it needed to, and the cost of
  /// being wrong is asymmetric: too high wastes disk that is cheap, too low
  /// refuses a paste from someone who is mid-sentence.
  pub workspace_quota_bytes: i64,
  /// Ceiling on the total bytes of stored files across every workspace one
  /// account OWNS. **Off by default** (`0` = unlimited); set
  /// `MICA_OWNER_QUOTA_BYTES` to turn it on (B7).
  ///
  /// Off because a total quota was decided against on 2026-08-06 (`07a1ef01`:
  /// totals are a billing mechanism elsewhere, a single-user self-host has no
  /// driver for one, and the per-file + per-workspace pair is the ceiling).
  /// This shipped first with a 20 GiB default, made without that history in
  /// view; it stays as an opt-in for the one case that decision did not cover —
  /// an instance that opens registration, where workspace count is unbounded.
  ///
  /// [`workspace_quota_bytes`] bounds one workspace, but creating workspaces is
  /// free, so with registration open one account could multiply it without
  /// limit. Charged to the OWNER, whoever uploads — the model AFFiNE uses (the
  /// owner's plan is the workspace's quota); a member uploading into someone
  /// else's workspace spends that owner's room, not their own. Not a cap on the
  /// workspace COUNT: an empty workspace costs nothing, and Outline (the other
  /// comparable that limits at all) only forbids multiple teams on self-hosted
  /// outright.
  pub owner_quota_bytes: i64,
  /// Pin the search index's bodies in RAM (`mlock`) so the kernel cannot page
  /// them out — `MICA_SEARCH_INDEX_MLOCK`, ON unless set to off/0/false/no.
  /// Needs CAP_IPC_LOCK in the container; without it the index logs a warning
  /// and stays swappable, it does not fail to start. See app-core
  /// `body_arena` for the production numbers behind it.
  pub search_index_mlock: bool,
  /// Window + cadence knobs for the yrs update stream. See [`SyncTuning`].
  pub sync_tuning: SyncTuning,
  /// Public origin the app is reached at, e.g. `https://mica.example.com` — used
  /// to build the password-reset link that goes in the email (`{base}/reset-
  /// password?token=…`). Set `MICA_APP_BASE_URL`; defaults to
  /// `http://localhost:8080` for local dev. No trailing slash (one is stripped).
  pub app_base_url: String,
  /// Whether the built-in Streamable HTTP MCP endpoint (`POST /mcp`) is
  /// enabled. ON unless explicitly disabled via `MICA_MCP_HTTP_ENABLED=false`
  /// (`0`/`no`/`off`). Requires a valid PAT (`Authorization: Bearer mica_pat_…`)
  /// on every request and never accepts browser cookies or unauthenticated calls.
  pub mcp_http_enabled: bool,
}

#[derive(Debug, Clone)]
pub struct SeedTestUser {
  pub email: String,
  pub password: String,
}

/// Window + cadence of the yrs update stream (`workspace_updates`).
///
/// These were hardcoded constants in `app_core::sync`. They are here because
/// they are the two numbers that decide how much stream a node keeps and how
/// often it pays to trim it — the sort of thing that wants moving on a node with
/// unusually large or unusually chatty documents, and the sort of thing nobody
/// wants to rebuild a binary for. Defaults are exactly the old constants, so an
/// unconfigured node behaves as before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncTuning {
  /// Most updates one catch-up pull may return (`MICA_CATCH_UP_LIMIT`). A client
  /// further behind than this pulls again from its advanced cursor.
  pub catch_up_limit: i64,
  /// How many GLOBAL rid intervals of already-folded updates stay on the stream
  /// so a briefly offline client can catch up incrementally
  /// (`MICA_STREAM_KEEP_MARGIN`). The prune deletes this document's rows at or
  /// below `current_rid - keep_margin`, so the kept window is a span of global
  /// rids — not "this document's last N updates". A client whose cursor falls
  /// below it re-bootstraps from the base instead — correct either way, just
  /// more bytes.
  pub keep_margin: i64,
  /// Run the prune once a document's OWN stream has grown this many rows past
  /// the keep margin (`MICA_STREAM_PRUNE_EVERY`), which keeps the DELETE off
  /// the hot path. Counts that document's retained rows, so the cadence is per
  /// document and unaffected by other documents' rid draws — see the shared
  /// prune site in `app_core::sync::prune_stream_and_versions_tx`.
  pub prune_every: i64,
}

impl Default for SyncTuning {
  fn default() -> Self {
    Self {
      catch_up_limit: 1000,
      keep_margin: 64,
      prune_every: 32,
    }
  }
}

impl SyncTuning {
  fn from_env() -> Self {
    let d = Self::default();
    Self {
      catch_up_limit: positive_or(
        env::var("MICA_CATCH_UP_LIMIT").ok().as_deref(),
        d.catch_up_limit,
      ),
      keep_margin: positive_or(
        env::var("MICA_STREAM_KEEP_MARGIN").ok().as_deref(),
        d.keep_margin,
      ),
      prune_every: positive_or(
        env::var("MICA_STREAM_PRUNE_EVERY").ok().as_deref(),
        d.prune_every,
      ),
    }
  }
}

/// A strictly positive integer from `raw`, or `default` for anything else.
///
/// "Anything else" deliberately includes `0` and negatives, for two different
/// reasons that happen to point the same way: `prune_every = 0` would evaluate
/// `rid % 0` and panic on the push path, and `keep_margin = 0` would delete the
/// very update just inserted. Neither is a state an operator can want, so there
/// is no spelling for them — same principle as [`workspace_quota`], where an
/// unparseable value must not resolve to "no limit".
pub fn positive_or(raw: Option<&str>, default: i64) -> i64 {
  match raw.map(str::trim) {
    None | Some("") => default,
    Some(v) => match v.parse::<i64>() {
      Ok(n) if n > 0 => n,
      _ => default,
    },
  }
}

impl AppConfig {
  pub fn from_env() -> Result<Self, ConfigError> {
    let _ = dotenvy::dotenv();

    // Unset is the local fast path (bare `cargo run`, no .env); a SET value is
    // parsed fail-closed — see `Environment::from_env_value`.
    let environment = env::var("APP_ENV")
      .map(|value| Environment::from_env_value(&value))
      .unwrap_or(Environment::Development);

    let http_addr = env::var("HTTP_ADDR")
      .unwrap_or_else(|_| "127.0.0.1:8080".to_string())
      .parse::<SocketAddr>()
      .map_err(|source| ConfigError::InvalidSocketAddr { source })?;

    let database_url = env::var("DATABASE_URL").map_err(|_| ConfigError::MissingDatabaseUrl)?;

    let database_max_connections = env::var("DATABASE_MAX_CONNECTIONS")
      .ok()
      .and_then(|value| value.parse::<u32>().ok())
      .unwrap_or(10);

    // EMPTY means "not configured" — the server mints its own on first boot and
    // keeps it in the database (see `ensure_jwt_secret`). It is NOT a usable
    // secret at this point, and `AppState::new` refuses to be built with one.
    //
    // Missing used to be a hard error, which closed the `change-me` hole but
    // charged every self-hoster a chore with no decision in it. Self-minting
    // closes the hole differently and better: there is no default to leak,
    // because every instance's value is its own.
    let jwt_secret = resolve_jwt_secret(env::var("JWT_SECRET").ok(), environment)?;

    // The op-model fallback has retired; unversioned clients need an upgrade.
    let ws_min_protocol = ws_protocol_floor(env::var("MICA_WS_MIN_PROTOCOL").ok().as_deref());

    // 1h default (was 24h). Because the client refreshes transparently, a
    // shorter access token shrinks the window in which a token that SHOULD be
    // dead (password changed, session revoked) still works, at no user-visible
    // cost. Override with ACCESS_TOKEN_TTL_SECONDS.
    let access_token_ttl_seconds = parse_positive_ttl(
      env::var("ACCESS_TOKEN_TTL_SECONDS").ok().as_deref(),
      DEFAULT_ACCESS_TOKEN_TTL_SECONDS,
    );

    // 365d sliding default (within browser 400d Cookie Max-Age ceiling): active
    // sessions stay signed in indefinitely across both desktop and Web, while
    // refresh tokens remain revocable on logout / password change / reuse.
    // Override with REFRESH_TOKEN_TTL_SECONDS.
    let refresh_token_ttl_seconds = parse_positive_ttl(
      env::var("REFRESH_TOKEN_TTL_SECONDS").ok().as_deref(),
      DEFAULT_REFRESH_TOKEN_TTL_SECONDS,
    );

    // Comma-separated browser origins allowed cross-origin. Empty => deny all
    // cross-origin in production (see the `cors_allowed_origins` field doc).
    let cors_allowed_origins = env::var("CORS_ALLOWED_ORIGINS")
      .ok()
      .map(|value| {
        value
          .split(',')
          .map(|origin| origin.trim().to_string())
          .filter(|origin| !origin.is_empty())
          .collect()
      })
      .unwrap_or_default();

    // `email:password` — the password may itself contain `:`, so split once.
    // Never honored in production, no matter what the variable says.
    let seed_test_user = if environment == Environment::Production {
      None
    } else {
      env::var("MICA_SEED_TEST_USER").ok().and_then(|raw| {
        let (email, password) = raw.split_once(':')?;
        let (email, password) = (email.trim(), password.trim());
        if email.is_empty() || !email.contains('@') || password.len() < 8 {
          return None;
        }
        Some(SeedTestUser {
          email: email.to_ascii_lowercase(),
          password: password.to_string(),
        })
      })
    };

    // CLOSED by default, and the polarity of the parse flips with it: only an
    // explicit on-value opens registration, so a typo leaves the node private
    // rather than open. That is the safe direction for this switch specifically —
    // what it guards is "anyone on the internet can mint accounts here", and an
    // unbounded account count is the multiplier that makes every other limit
    // (upload size, per-workspace quota) meaningless.
    //
    // It used to default OPEN and production never set the variable, so
    // registering on the public instance needed nothing but a well-formed email.
    // See `auth::register` for the first-run exception that keeps a fresh
    // self-hosted install usable.
    let registration_enabled = registration_open(env::var("MICA_REGISTRATION_ENABLED").ok());

    let workspace_quota_bytes =
      workspace_quota(env::var("MICA_WORKSPACE_QUOTA_BYTES").ok().as_deref());
    let owner_quota_bytes = owner_quota(env::var("MICA_OWNER_QUOTA_BYTES").ok().as_deref());
    let search_index_mlock =
      search_index_mlock(env::var("MICA_SEARCH_INDEX_MLOCK").ok().as_deref());

    let sync_tuning = SyncTuning::from_env();

    // Where the emailed reset link points. Trailing slash trimmed so
    // `{base}/reset-password` never doubles up.
    let app_base_url = env::var("MICA_APP_BASE_URL")
      .ok()
      .map(|v| v.trim().trim_end_matches('/').to_string())
      .filter(|v| !v.is_empty())
      .unwrap_or_else(|| "http://localhost:8080".to_string());
    let mcp_http_enabled = mcp_http_enabled(env::var("MICA_MCP_HTTP_ENABLED").ok().as_deref());

    Ok(Self {
      environment,
      http_addr,
      database_url,
      database_max_connections,
      jwt_secret,
      ws_min_protocol,
      access_token_ttl_seconds,
      refresh_token_ttl_seconds,
      cors_allowed_origins,
      seed_test_user,
      registration_enabled,
      workspace_quota_bytes,
      owner_quota_bytes,
      search_index_mlock,
      sync_tuning,
      app_base_url,
      mcp_http_enabled,
    })
  }
}

/// Resolve the WS floor without depending on process-wide environment state.
pub fn ws_protocol_floor(raw: Option<&str>) -> u32 {
  raw.and_then(|value| value.parse().ok()).unwrap_or(1)
}

#[cfg(test)]
mod ws_protocol_tests {
  use super::ws_protocol_floor;

  #[test]
  fn retired_op_clients_are_rejected_by_default() {
    for raw in [None, Some(""), Some("invalid"), Some("-1")] {
      assert_eq!(ws_protocol_floor(raw), 1);
    }
    assert_eq!(ws_protocol_floor(Some("0")), 0);
    assert_eq!(ws_protocol_floor(Some("1")), 1);
    assert_eq!(ws_protocol_floor(Some("2")), 2);
  }
}

/// Is public self-registration open, given the raw `MICA_REGISTRATION_ENABLED`?
///
/// A free function so the polarity is testable without constructing a whole
/// [`Config`] (which needs a DATABASE_URL and a JWT secret to exist at all). The
/// polarity is the entire point of this code, so it gets to be asserted directly.
pub fn registration_open(raw: Option<String>) -> bool {
  raw.is_some_and(|v| {
    matches!(
      v.trim().to_ascii_lowercase().as_str(),
      "true" | "1" | "yes" | "on"
    )
  })
}

/// `MICA_SEARCH_INDEX_MLOCK`: on unless explicitly off. The opposite polarity
/// from [`registration_open`] on purpose — this one protects latency and costs
/// nothing to leave on, so a typo or a blank (compose's `${VAR:-}` passes "")
/// keeps it ON rather than silently dropping it.
pub fn search_index_mlock(raw: Option<&str>) -> bool {
  !matches!(
    raw.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
    Some("off" | "0" | "false" | "no")
  )
}

/// `MICA_MCP_HTTP_ENABLED`: on unless explicitly off (`off`/`0`/`false`/`no`).
pub fn mcp_http_enabled(raw: Option<&str>) -> bool {
  !matches!(
    raw.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
    Some("off" | "0" | "false" | "no")
  )
}

#[cfg(test)]
mod mcp_http_enabled_tests {
  use super::mcp_http_enabled;

  #[test]
  fn mcp_http_defaults_on_and_respects_explicit_off() {
    for raw in [None, Some(""), Some("true"), Some("1"), Some("invalid")] {
      assert!(mcp_http_enabled(raw), "expected ON for {raw:?}");
    }
    for raw in [
      Some("false"),
      Some("0"),
      Some("no"),
      Some("off"),
      Some(" OFF "),
    ] {
      assert!(!mcp_http_enabled(raw), "expected OFF for {raw:?}");
    }
  }
}

/// Per-workspace byte ceiling from the raw `MICA_WORKSPACE_QUOTA_BYTES`.
///
/// Default 5 GiB. `0` means unlimited — spelled out so an operator who genuinely
/// wants no cap says so, instead of discovering that a typo removed it.
///
/// **Garbage keeps the default rather than removing the limit.** That is the
/// opposite of how most parsing here works (`unwrap_or` on a bad value usually
/// means "behave as if unset"), and deliberately so: for a quota, "unparseable"
/// must never resolve to "unlimited", or a stray character in a deploy env is a
/// silently disabled safety limit. Negative is treated the same way.
pub fn workspace_quota(raw: Option<&str>) -> i64 {
  quota_or(raw, 5 * 1024 * 1024 * 1024)
}

/// Per-owner byte ceiling from the raw `MICA_OWNER_QUOTA_BYTES`. Unset or
/// blank = `0`, off (see the field doc).
///
/// Garbage cannot "keep the default" the way [`workspace_quota`] does: the
/// default here IS unlimited, so an operator who set the variable to turn the
/// limit on and mistyped it would silently get none. It is logged instead.
pub fn owner_quota(raw: Option<&str>) -> i64 {
  match raw.map(str::trim) {
    None | Some("") => 0,
    Some(v) => match v.parse::<i64>() {
      Ok(n) if n >= 0 => n,
      _ => {
        tracing::warn!(
          value = v,
          "MICA_OWNER_QUOTA_BYTES is not a byte count; the per-owner quota is OFF"
        );
        0
      }
    },
  }
}

fn quota_or(raw: Option<&str>, default: i64) -> i64 {
  match raw.map(str::trim) {
    None | Some("") => default,
    Some(v) => match v.parse::<i64>() {
      Ok(n) if n >= 0 => n,
      _ => default,
    },
  }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
  #[error("DATABASE_URL is required")]
  MissingDatabaseUrl,

  /// Set, but to something that must never sign a token in production.
  ///
  /// There is no `MissingJwtSecret` any more: an ABSENT `JWT_SECRET` is now
  /// normal — the server mints one on first boot and stores it. Only a value the
  /// operator explicitly supplied can be weak, and that is still fatal.
  #[error("JWT_SECRET {reason}")]
  WeakJwtSecret { reason: &'static str },

  #[error("HTTP_ADDR is invalid")]
  InvalidSocketAddr { source: std::net::AddrParseError },
}

/// Turn the raw `JWT_SECRET` environment reading into the value to sign with,
/// where an empty string means "the server will mint one".
///
/// Split out from [`AppConfig::from_env`] so the BLANK case is testable without
/// a process-wide environment, because blank is the case that matters and the
/// one that shipped broken: `from_env` used to send `Ok("")` straight to
/// [`validate_jwt_secret`], which refuses empty in every environment, so the api
/// exited at startup with `JWT_SECRET is empty` instead of minting a key.
///
/// Blank is not an edge case — it is what the documented install PRODUCES.
/// `deploy/docker/.env.prod.example` ships the key with an empty value, and compose
/// resolves `${JWT_SECRET:-}` to an empty string rather than leaving the
/// variable unset, so the container always sees `JWT_SECRET=""`. Only a hand-run
/// binary with the variable genuinely absent took the mint path; every real
/// deployment took the refuse path. Absent and blank therefore have to mean the
/// same thing.
fn resolve_jwt_secret(
  raw: Option<String>,
  environment: Environment,
) -> Result<String, ConfigError> {
  match raw {
    // Explicitly set to something: hold it to the same bar as before. An
    // operator who says what the key is has to say something defensible.
    Some(value) if !value.trim().is_empty() => {
      validate_jwt_secret(&value, environment)?;
      Ok(value)
    }
    // Unset, empty, or whitespace — nothing was supplied. `ensure_jwt_secret`
    // fills it in from the database.
    _ => Ok(String::new()),
  }
}

/// Is this `JWT_SECRET` fit to sign tokens?
///
/// A free function so the policy is testable without building a whole
/// [`AppConfig`] — same shape as [`registration_open`], and for the same reason:
/// the polarity IS the feature.
///
/// The hole this closes: `deploy/docker/.env.prod.example` shipped `JWT_SECRET=change-me`
/// and nothing checked it, so an operator who copied the template and missed one
/// line got a working instance whose token signing key is a constant published in
/// a public repository — anyone could mint a token for any user, and no revocation
/// reaches a forged one because access tokens are verified without a database.
///
/// Strict only in production. Development keeps its throwaway value: making
/// `just dev` demand a real secret would buy nothing and cost the fast path.
/// EMPTY fails everywhere, because `FOO=` reads as set (`env::var` returns
/// `Ok("")`) and an empty signing key is indefensible in any environment.
pub fn validate_jwt_secret(raw: &str, environment: Environment) -> Result<(), ConfigError> {
  if raw.trim().is_empty() {
    return Err(ConfigError::WeakJwtSecret {
      reason: "is empty — an empty signing key signs anything",
    });
  }
  if environment != Environment::Production {
    return Ok(());
  }
  // Substring, not equality: the shipped placeholders are `change-me` and
  // `change-me-in-development`, and someone who "edits" one by appending is not
  // meaningfully better off.
  let lowered = raw.to_ascii_lowercase();
  const PLACEHERS: [&str; 4] = ["change-me", "changeme", "your-secret", "secret-key"];
  if PLACEHERS.iter().any(|p| lowered.contains(p)) {
    return Err(ConfigError::WeakJwtSecret {
      reason: "is still the template placeholder — generate one with `openssl rand -hex 32`",
    });
  }
  if raw.trim().len() < 32 {
    return Err(ConfigError::WeakJwtSecret {
      reason: "is shorter than 32 characters — generate one with `openssl rand -hex 32`",
    });
  }
  Ok(())
}

#[cfg(test)]
mod environment_parse {
  use super::Environment;

  #[test]
  fn the_two_opt_out_values_are_recognized() {
    assert_eq!(
      Environment::from_env_value("development"),
      Environment::Development
    );
    assert_eq!(Environment::from_env_value("test"), Environment::Test);
  }

  /// #36: the whole point of the rewrite — a mistyped or misguessed value
  /// must land on the STRICT environment, not the permissive one.
  #[test]
  fn typos_and_guesses_fall_closed_to_production() {
    for bad in [
      "prodution",
      "develop",
      "dev",
      "Development ", // trailing whitespace
      "PRODUCTION",
      "production",
      "prod",
      "staging",
      "",
      "  ",
    ] {
      assert_eq!(
        Environment::from_env_value(bad),
        Environment::Production,
        "{bad:?} must resolve to Production, never Development"
      );
    }
  }
}

#[cfg(test)]
mod jwt_secret_strength {
  use super::*;

  const GOOD: &str = "9f2c1e7a4b8d6053f1a9c2e8b7d40615aa39c7e21d8b46f0";

  #[test]
  fn production_refuses_the_shipped_placeholder() {
    // The exact string deploy/docker/.env.prod.example used to carry.
    let err = validate_jwt_secret("change-me", Environment::Production).unwrap_err();
    assert!(err.to_string().contains("placeholder"), "{err}");
  }

  #[test]
  fn production_refuses_a_decorated_placeholder() {
    // "I edited it" — by appending. Substring matching is why this is caught.
    assert!(validate_jwt_secret("change-me-in-development", Environment::Production).is_err());
  }

  #[test]
  fn production_refuses_something_too_short_to_matter() {
    assert!(validate_jwt_secret("hunter2", Environment::Production).is_err());
  }

  #[test]
  fn production_accepts_a_real_one() {
    assert!(validate_jwt_secret(GOOD, Environment::Production).is_ok());
  }

  // `just dev` must keep working with the committed throwaway value; a check
  // that breaks the fast local path gets disabled, and then it protects nothing.
  #[test]
  fn development_keeps_its_throwaway_value() {
    assert!(validate_jwt_secret("change-me-in-development", Environment::Development).is_ok());
  }

  // The validator itself still refuses empty in every environment — nothing may
  // sign with an empty key. What changed is that `resolve_jwt_secret` no longer
  // ASKS it about a blank value; see the tests below.
  #[test]
  fn empty_is_refused_in_every_environment() {
    assert!(validate_jwt_secret("", Environment::Development).is_err());
    assert!(validate_jwt_secret("   ", Environment::Production).is_err());
  }
}

/// The blank case, which is the one the deployment actually produces.
///
/// These exist because the feature shipped broken in exactly the shape nothing
/// covered: the end-to-end check that "proved" self-minting ran a binary with
/// `JWT_SECRET` genuinely UNSET, while compose always sets it to an empty
/// string. Every container therefore hit `JWT_SECRET is empty` and crash-looped.
/// A test over the real input shape catches that; one over the happy path does
/// not.
#[cfg(test)]
mod jwt_secret_resolution {
  use super::{Environment, resolve_jwt_secret};

  const GOOD: &str = "0123456789abcdef0123456789abcdef";

  /// What `docker compose` hands the container for an unset `JWT_SECRET`, and
  /// what `deploy/docker/.env.prod.example` ships. Must mean "mint one", not "refuse".
  #[test]
  fn blank_means_mint_it_in_production() {
    let resolved = resolve_jwt_secret(Some(String::new()), Environment::Production)
      .expect("a blank JWT_SECRET must reach the self-minting path, not fail startup");
    assert!(
      resolved.is_empty(),
      "blank must resolve to the mint sentinel"
    );
  }

  /// A value that is only whitespace is not a key either.
  #[test]
  fn whitespace_means_mint_it_too() {
    let resolved = resolve_jwt_secret(Some("   ".into()), Environment::Production).unwrap();
    assert!(resolved.is_empty());
  }

  #[test]
  fn absent_means_mint_it() {
    let resolved = resolve_jwt_secret(None, Environment::Production).unwrap();
    assert!(resolved.is_empty());
  }

  /// The operator-supplies-it path is untouched: a real value passes through.
  #[test]
  fn a_supplied_value_is_used_as_is() {
    let resolved = resolve_jwt_secret(Some(GOOD.into()), Environment::Production).unwrap();
    assert_eq!(resolved, GOOD);
  }

  /// And a weak one still refuses to boot — treating blank as absent must not
  /// have widened the door for a value that WAS supplied.
  #[test]
  fn a_supplied_weak_value_still_fails_production() {
    assert!(resolve_jwt_secret(Some("short".into()), Environment::Production).is_err());
    assert!(resolve_jwt_secret(Some("change-me".into()), Environment::Production).is_err());
  }
}

#[cfg(test)]
mod registration_switch {
  use super::registration_open;

  /// The default, and the reason this function exists. It used to default OPEN
  /// with production never setting the variable, so anyone could mint an account
  /// on the public instance. An unbounded account count is what makes every other
  /// limit — upload size, per-workspace quota — multipliable.
  #[test]
  fn unset_means_closed() {
    assert!(!registration_open(None));
  }

  #[test]
  fn only_an_explicit_on_value_opens_it() {
    for on in ["true", "1", "yes", "on", "TRUE", " On "] {
      assert!(registration_open(Some(on.to_string())), "{on:?} must open");
    }
  }

  /// Fail-safe polarity: a typo leaves the node private rather than open. The old
  /// parse was the other way round ("anything but false/0/no/off stays open"),
  /// which is the right default for a convenience flag and the wrong one for a
  /// switch guarding who may create accounts.
  #[test]
  fn anything_else_including_a_typo_stays_closed() {
    for off in [
      "", " ", "false", "0", "no", "off", "ture", "enabled", "maybe",
    ] {
      assert!(
        !registration_open(Some(off.to_string())),
        "{off:?} must NOT open registration"
      );
    }
  }
}

#[cfg(test)]
mod sync_tuning_parse {
  use super::{SyncTuning, positive_or};

  /// An unconfigured node must behave exactly as it did when these were
  /// constants in `app_core::sync` — that is the whole contract of moving them.
  #[test]
  fn the_defaults_are_the_old_constants() {
    let d = SyncTuning::default();
    assert_eq!(d.catch_up_limit, 1000);
    assert_eq!(d.keep_margin, 64);
    assert_eq!(d.prune_every, 32);
  }

  #[test]
  fn a_positive_number_is_taken_literally() {
    assert_eq!(positive_or(Some("7"), 32), 7);
    assert_eq!(positive_or(Some(" 7 "), 32), 7);
  }

  /// The one that matters: `0` has no spelling here. `prune_every = 0` would
  /// make the per-document row-count threshold meaningless (and used to
  /// evaluate `rid % 0`); `keep_margin = 0` would delete the update just
  /// inserted. A typo must not reach either.
  #[test]
  fn zero_negatives_and_garbage_keep_the_default() {
    for bad in ["0", "-1", "-64", "abc", "1_000", "1.5", "64x", ""] {
      assert_eq!(
        positive_or(Some(bad), 32),
        32,
        "{bad:?} must fall back to the default"
      );
    }
    assert_eq!(positive_or(None, 32), 32);
  }
}

#[cfg(test)]
mod quota_parse {
  use super::{owner_quota, workspace_quota};

  const GIB: i64 = 1024 * 1024 * 1024;

  #[test]
  fn unset_or_blank_is_five_gib() {
    assert_eq!(workspace_quota(None), 5 * GIB);
    assert_eq!(workspace_quota(Some("")), 5 * GIB);
    assert_eq!(workspace_quota(Some("   ")), 5 * GIB);
  }

  #[test]
  fn a_number_is_taken_literally_and_zero_means_unlimited() {
    assert_eq!(workspace_quota(Some("0")), 0, "0 = no limit, spelled out");
    assert_eq!(workspace_quota(Some("5000")), 5000);
    assert_eq!(workspace_quota(Some(" 5000 ")), 5000);
  }

  /// The important one, and the opposite of how most parsing here behaves:
  /// garbage keeps the DEFAULT, it does not fall through to "unlimited". For a
  /// safety limit, an unparseable value must never resolve to "no limit" — a
  /// stray character in a deploy environment would silently disable it.
  #[test]
  fn garbage_and_negatives_keep_the_default_rather_than_removing_the_limit() {
    for bad in ["abc", "1GiB", "1_000", "-1", "-99999", "1.5", "∞"] {
      let parsed = workspace_quota(Some(bad));
      assert_eq!(
        parsed,
        workspace_quota(None),
        "{bad:?} must fall back to the default, never to unlimited"
      );
      // Said separately, because the line above would also hold if the default
      // itself became 0 — and 0 is exactly the value that means "no limit".
      assert_ne!(parsed, 0, "{bad:?} must never resolve to unlimited");
    }
  }

  /// B7: the owner ceiling is opt-in — off unless set (the 2026-08-06
  /// decision against total quotas), a number when set.
  #[test]
  fn search_index_mlock_is_on_unless_turned_off() {
    use super::search_index_mlock;
    for on in [
      None,
      Some(""),
      Some("  "),
      Some("on"),
      Some("1"),
      Some("yes"),
      Some("ture"),
    ] {
      assert!(search_index_mlock(on), "{on:?} must leave it on");
    }
    for off in ["off", "OFF", " 0 ", "false", "No"] {
      assert!(!search_index_mlock(Some(off)), "{off:?} must turn it off");
    }
  }

  #[test]
  fn owner_quota_is_off_unless_set() {
    assert_eq!(owner_quota(None), 0);
    assert_eq!(owner_quota(Some(" ")), 0);
    assert_eq!(owner_quota(Some("7")), 7);
    assert_eq!(owner_quota(Some(&(20 * GIB).to_string())), 20 * GIB);
    assert_eq!(
      owner_quota(Some("-1")),
      0,
      "garbage is logged, not guessed at"
    );
  }

  #[test]
  fn token_ttl_defaults_and_rejects_empty_zero_or_garbage() {
    use super::{
      DEFAULT_ACCESS_TOKEN_TTL_SECONDS, DEFAULT_REFRESH_TOKEN_TTL_SECONDS, parse_positive_ttl,
    };
    assert_eq!(
      parse_positive_ttl(None, DEFAULT_REFRESH_TOKEN_TTL_SECONDS),
      60 * 60 * 24 * 365
    );
    assert_eq!(
      parse_positive_ttl(None, DEFAULT_ACCESS_TOKEN_TTL_SECONDS),
      60 * 60
    );
    for bad in ["", "   ", "0", "-60", "abc", "365d"] {
      assert_eq!(
        parse_positive_ttl(Some(bad), DEFAULT_REFRESH_TOKEN_TTL_SECONDS),
        DEFAULT_REFRESH_TOKEN_TTL_SECONDS,
        "invalid TTL {bad:?} must fall back to default"
      );
    }
    assert_eq!(
      parse_positive_ttl(Some(" 86400 "), DEFAULT_REFRESH_TOKEN_TTL_SECONDS),
      86400
    );
  }
}

const DEFAULT_ACCESS_TOKEN_TTL_SECONDS: i64 = 60 * 60;
const DEFAULT_REFRESH_TOKEN_TTL_SECONDS: i64 = 60 * 60 * 24 * 365;

fn parse_positive_ttl(raw: Option<&str>, default_secs: i64) -> i64 {
  match raw.map(str::trim) {
    None | Some("") => default_secs,
    Some(value) => match value.parse::<i64>() {
      Ok(secs) if secs > 0 => secs,
      _ => default_secs,
    },
  }
}
