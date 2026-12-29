use super::Registry;
use crate::{t, tf};
use rusqlite::{Connection, TransactionBehavior};
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub(super) struct Backend(PathBuf);

impl Backend {
  pub(super) async fn open() -> Result<Self, String> {
    let dir = match std::env::var_os("MICA_DATA_DIR").filter(|value| !value.is_empty()) {
      Some(path) => PathBuf::from(path),
      None => dirs_next::data_local_dir()
        .ok_or(t!("无法定位应用数据目录"))?
        .join("mica"),
    };
    crate::net::run_blocking(move || Self::open_at(&dir)).await
  }

  pub(super) fn open_at(root: &Path) -> Result<Self, String> {
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let backend = Self(root.join("extensions.sqlite3"));
    backend.connection()?.execute_batch(
      "CREATE TABLE IF NOT EXISTS registry (id INTEGER PRIMARY KEY CHECK(id = 1), state TEXT NOT NULL)",
    ).map_err(|e| e.to_string())?;
    Ok(backend)
  }

  fn connection(&self) -> Result<Connection, String> {
    Connection::open(&self.0).map_err(|e| e.to_string())
  }

  pub(super) async fn transact<
    T: Send + 'static,
    F: FnOnce(&mut Registry) -> Result<T, String> + Send + 'static,
  >(
    &self,
    write: bool,
    f: F,
  ) -> Result<T, String> {
    let backend = self.clone();
    crate::net::run_blocking(move || backend.update(write, f)).await
  }

  fn update<T>(
    &self,
    write: bool,
    f: impl FnOnce(&mut Registry) -> Result<T, String>,
  ) -> Result<T, String> {
    let mut conn = self.connection()?;
    let behavior = if write {
      TransactionBehavior::Immediate
    } else {
      TransactionBehavior::Deferred
    };
    let tx = conn
      .transaction_with_behavior(behavior)
      .map_err(|e| e.to_string())?;
    let mut reg = read_registry(&tx)?;
    let output = f(&mut reg)?;
    if write {
      let updated = reg.encode()?;
      tx.execute(
        "INSERT INTO registry(id, state) VALUES(1, ?1)
         ON CONFLICT(id) DO UPDATE SET state = excluded.state",
        [updated],
      )
      .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(output)
  }

  /// Keep other processes from committing a revocation while the caller
  /// verifies its grant and commits the separate device-vault transaction.
  /// This database is only locked and read. Releasing it never has to commit
  /// secondary state after the effect has become durable.
  pub(super) fn with_locked_snapshot<T>(
    &self,
    f: impl FnOnce(&Registry) -> Result<T, String>,
  ) -> Result<T, String> {
    let mut conn = self.connection()?;
    let lock = conn
      .transaction_with_behavior(TransactionBehavior::Immediate)
      .map_err(|e| e.to_string())?;
    let snapshot = read_registry(&lock)?;
    f(&snapshot)
  }
}

fn read_registry(tx: &rusqlite::Transaction<'_>) -> Result<Registry, String> {
  use rusqlite::OptionalExtension;
  let raw: Option<String> = tx
    .query_row("SELECT state FROM registry WHERE id=1", [], |r| r.get(0))
    .optional()
    .map_err(|e| e.to_string())?;
  Ok(
    raw
      .as_deref()
      .map(serde_json::from_str)
      .transpose()
      .map_err(|e| tf!("扩展库损坏：{e}", "The extension library is damaged: {e}"))?
      .unwrap_or_default(),
  )
}
