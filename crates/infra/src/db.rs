use std::sync::OnceLock;

use sqlx::{PgPool, postgres::PgPoolOptions};
use uuid::Uuid;

use crate::config::AppConfig;

// `sqlx::migrate!` embeds SQL at compile time. build.rs watches the directory,
// including newly added files, so incremental builds refresh this inventory.
static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("../../migrations");

pub async fn connect_pg_pool(config: &AppConfig) -> Result<PgPool, sqlx::Error> {
  pool_options(replica_id())
    .max_connections(config.database_max_connections)
    .connect(&config.database_url)
    .await
}

/// This process's id among the api processes sharing the database.
pub fn replica_id() -> Uuid {
  static ID: OnceLock<Uuid> = OnceLock::new();
  *ID.get_or_init(Uuid::new_v4)
}

/// Connections that sign the update notifications they cause with `replica`
/// (migration 0055), so that process can skip its own.
pub fn pool_options(replica: Uuid) -> PgPoolOptions {
  PgPoolOptions::new().after_connect(move |connection, _| {
    Box::pin(async move {
      sqlx::query("SELECT set_config('mica.replica', $1, false)")
        .bind(replica.to_string())
        .execute(connection)
        .await?;
      Ok(())
    })
  })
}

pub async fn run_migrations(pool: &PgPool) -> Result<(), sqlx::migrate::MigrateError> {
  MIGRATOR.run(pool).await
}

pub async fn ping_pg_pool(pool: &PgPool) -> Result<(), sqlx::Error> {
  sqlx::query_scalar::<_, i32>("SELECT 1")
    .fetch_one(pool)
    .await?;
  Ok(())
}

/// The token-signing key: whatever the operator configured, or one this server
/// minted for itself and kept.
///
/// Called once at startup, AFTER `run_migrations` (it reads a table those
/// create) and BEFORE `AppState` exists. `configured` is
/// `AppConfig::jwt_secret`, which is EMPTY when `JWT_SECRET` was not set —
/// already validated when it was.
///
/// **Why the database and not a file.** The api container has no volume
/// (`deploy/docker/docker-compose.single.yml`), so a file would vanish on every
/// container recreate and quietly sign everyone out on each upgrade; and two api
/// replicas would each mint their own and reject the other's tokens. One row is
/// shared by construction.
///
/// **Why this does not reopen the `change-me` hole.** Nothing is shipped. The
/// value is 32 bytes from the OS CSPRNG, minted on the instance, different on
/// every install — there is no default anyone could look up. The strict check on
/// an explicitly-configured value is untouched.
///
/// Concurrency: two api processes booting together both try to insert. The
/// `ON CONFLICT DO NOTHING` + re-select means the loser adopts the winner's
/// value rather than overwriting it — which would have invalidated the tokens
/// the winner had already signed.
pub async fn ensure_jwt_secret(db: &PgPool, configured: &str) -> Result<String, sqlx::Error> {
  if !configured.trim().is_empty() {
    return Ok(configured.to_string());
  }
  if let Some(found) = read_secret(db, JWT_SECRET_NAME).await? {
    return Ok(found);
  }
  let minted = random_hex_32();
  sqlx::query(
    "INSERT INTO server_secrets(name, value) VALUES ($1, $2) ON CONFLICT (name) DO NOTHING",
  )
  .bind(JWT_SECRET_NAME)
  .bind(&minted)
  .execute(db)
  .await?;
  // Re-read rather than returning `minted`: if a concurrent boot won the
  // insert, the row holds THEIR value and ours was discarded.
  let stored = read_secret(db, JWT_SECRET_NAME)
    .await?
    .unwrap_or_else(|| minted.clone());
  if stored == minted {
    tracing::info!(
      "no JWT_SECRET configured — minted one for this instance and stored it \
             (the `jwt_secret` row of `server_secrets`). Sessions survive restarts; \
             set JWT_SECRET only if you want to supply your own."
    );
  }
  Ok(stored)
}

const JWT_SECRET_NAME: &str = "jwt_secret";

async fn read_secret(db: &PgPool, name: &str) -> Result<Option<String>, sqlx::Error> {
  sqlx::query_scalar::<_, String>("SELECT value FROM server_secrets WHERE name = $1")
    .bind(name)
    .fetch_optional(db)
    .await
}

/// 32 bytes of OS randomness as lowercase hex — the same shape (and strength)
/// the docs used to ask operators to produce with `openssl rand -hex 32`.
fn random_hex_32() -> String {
  use rand_core::RngCore as _;
  let mut bytes = [0u8; 32];
  rand_core::OsRng.fill_bytes(&mut bytes);
  bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod migration_inventory_tests {
  use super::MIGRATOR;
  use sha2::{Digest, Sha384};

  #[test]
  fn embedded_migrations_match_schema_files() {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../migrations");
    let mut expected = Vec::new();
    for entry in std::fs::read_dir(directory).unwrap() {
      let file = entry.unwrap().path();
      if file.extension().and_then(|extension| extension.to_str()) != Some("sql") {
        continue;
      }
      let name = file.file_name().unwrap().to_str().unwrap();
      let version = name.split_once('_').unwrap().0.parse::<i64>().unwrap();
      let checksum = Sha384::digest(std::fs::read(file).unwrap()).to_vec();
      expected.push((version, checksum));
    }
    expected.sort_by_key(|(version, _)| *version);
    let embedded: Vec<_> = MIGRATOR
      .iter()
      .map(|migration| (migration.version, migration.checksum.to_vec()))
      .collect();
    assert_eq!(
      embedded, expected,
      "embedded SQL must not lag the schema directory"
    );
  }
}
