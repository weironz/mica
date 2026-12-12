//! Device-local date provenance for the page tree. Older SQLite rows have no
//! evidence of a creation date. Keep their date NULL until authoritative cloud
//! metadata arrives; a later local rename can only establish modification time.
use crate::store::{LocalStore, LocalView, StoreError};
use rusqlite::{Connection, params};

pub(crate) fn init(conn: &Connection) -> rusqlite::Result<()> {
  conn.execute_batch("CREATE TABLE IF NOT EXISTS local_view_dates(
    origin TEXT NOT NULL, id TEXT NOT NULL, created_us INTEGER, updated_us INTEGER, PRIMARY KEY(origin,id));
    CREATE INDEX IF NOT EXISTS local_view_by_object ON local_view(origin,object_id);
    CREATE TRIGGER IF NOT EXISTS local_view_dates_insert AFTER INSERT ON local_view WHEN NEW.origin='local'
    BEGIN
      INSERT OR REPLACE INTO local_view_dates VALUES(NEW.origin,NEW.id,CAST(unixepoch('subsec')*1000000 AS INTEGER),CAST(unixepoch('subsec')*1000000 AS INTEGER));
    END;
    CREATE TRIGGER IF NOT EXISTS local_view_dates_update AFTER UPDATE ON local_view WHEN NEW.origin='local' AND
      (OLD.name IS NOT NEW.name OR OLD.position IS NOT NEW.position OR OLD.parent_id IS NOT NEW.parent_id OR OLD.trashed IS NOT NEW.trashed OR OLD.workspace_id IS NOT NEW.workspace_id)
    BEGIN
      INSERT INTO local_view_dates(origin,id,updated_us) VALUES(NEW.origin,NEW.id,CAST(unixepoch('subsec')*1000000 AS INTEGER))
      ON CONFLICT(origin,id) DO UPDATE SET updated_us=excluded.updated_us;
    END;
    CREATE TRIGGER IF NOT EXISTS local_document_update_date AFTER INSERT ON doc_update WHEN NEW.origin='local'
    BEGIN
      INSERT INTO local_view_dates(origin,id,updated_us)
        SELECT origin,id,CAST(unixepoch('subsec')*1000000 AS INTEGER) FROM local_view
        WHERE origin=NEW.origin AND object_id=NEW.doc_id AND object_type='document'
        ON CONFLICT(origin,id) DO UPDATE SET updated_us=excluded.updated_us;
    END;
    CREATE TRIGGER IF NOT EXISTS local_view_dates_delete AFTER DELETE ON local_view
    BEGIN DELETE FROM local_view_dates WHERE origin=OLD.origin AND id=OLD.id; END;")
}

pub struct DatedView {
  pub view: LocalView,
  pub created_us: Option<i64>,
  pub updated_us: Option<i64>,
}
impl LocalStore {
  pub fn save_mirrored_view(
    &self,
    view: &LocalView,
    created_us: Option<i64>,
    updated_us: Option<i64>,
  ) -> Result<(), StoreError> {
    let tx = self.conn.unchecked_transaction()?;
    self.save_view(view)?;
    tx.execute(
      "INSERT INTO local_view_dates(origin,id,created_us,updated_us) VALUES(?1,?2,?3,?4)
       ON CONFLICT(origin,id) DO UPDATE SET
         created_us=coalesce(excluded.created_us,local_view_dates.created_us),
         updated_us=coalesce(excluded.updated_us,local_view_dates.updated_us)",
      params![view.origin, view.id, created_us, updated_us],
    )?;
    tx.commit()?;
    Ok(())
  }

  pub fn workspace_dated_views(
    &self,
    origin: &str,
    workspace: &str,
  ) -> Result<Vec<DatedView>, StoreError> {
    let mut stmt = self.conn.prepare(
      "SELECT v.id,v.workspace_id,v.parent_id,v.object_id,v.name,v.position,v.trashed,v.origin,v.object_type,d.created_us,
        CASE WHEN s.updated_at IS NULL THEN d.updated_us
             WHEN d.updated_us IS NULL THEN s.updated_at*1000
             ELSE max(d.updated_us,s.updated_at*1000) END
       FROM local_view v LEFT JOIN local_view_dates d ON d.id=v.id AND d.origin=v.origin
       LEFT JOIN doc_snapshot s ON v.origin='local' AND s.origin=v.origin AND s.doc_id=v.object_id
       WHERE v.origin=?1 AND v.workspace_id=?2 AND v.trashed=0"
    )?;
    Ok(
      stmt
        .query_map(params![origin, workspace], |r| {
          Ok(DatedView {
            view: crate::view_ops::view_from_row(r)?,
            created_us: r.get(9)?,
            updated_us: r.get(10)?,
          })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?,
    )
  }

  /// List all views (live and trashed) for `origin` joined with device-local
  /// or cloud-mirrored timestamps, ordered by `position, name`.
  pub fn list_dated_views(&self, origin: &str) -> Result<Vec<DatedView>, StoreError> {
    let mut stmt = self.conn.prepare(
      "SELECT v.id,v.workspace_id,v.parent_id,v.object_id,v.name,v.position,v.trashed,v.origin,v.object_type,d.created_us,
        CASE WHEN s.updated_at IS NULL THEN d.updated_us
             WHEN d.updated_us IS NULL THEN s.updated_at*1000
             ELSE max(d.updated_us,s.updated_at*1000) END
       FROM local_view v LEFT JOIN local_view_dates d ON d.id=v.id AND d.origin=v.origin
       LEFT JOIN doc_snapshot s ON v.origin='local' AND s.origin=v.origin AND s.doc_id=v.object_id
       WHERE v.origin=?1
       ORDER BY v.position, v.name",
    )?;
    Ok(
      stmt
        .query_map(params![origin], |r| {
          Ok(DatedView {
            view: crate::view_ops::view_from_row(r)?,
            created_us: r.get(9)?,
            updated_us: r.get(10)?,
          })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?,
    )
  }
}
