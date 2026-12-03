//! Device-vault creation and its retry receipt share SQLite's writer transaction.
use crate::{
  MicaDoc,
  store::{LocalStore, LocalView},
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use uuid::Uuid;

pub struct PageCreation<'a> {
  pub workspace: Uuid,
  pub operation: Uuid,
  pub folder: Option<Uuid>,
  pub granted_folder: Option<Uuid>,
  pub title: &'a str,
  pub digest: &'a str,
  pub document: &'a MicaDoc,
}

impl LocalStore {
  pub fn create_page_once(
    &self,
    request: PageCreation<'_>,
    commit: impl FnOnce(Transaction<'_>) -> Result<(), String>,
  ) -> Result<(Uuid, Uuid), String> {
    let ws = request.workspace.to_string();
    let parent = request.folder.map(|f| f.to_string());
    let scope = request.granted_folder.map(|f| f.to_string());
    let op = request.operation.to_string();
    let sql_error = |e: rusqlite::Error| e.to_string();
    let tx =
      Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate).map_err(sql_error)?;
    tx.execute_batch(
      "CREATE TABLE IF NOT EXISTS local_page_creations(
        workspace_id TEXT NOT NULL, operation_id TEXT NOT NULL, request_sha256 TEXT NOT NULL,
        view_id TEXT NOT NULL, document_id TEXT NOT NULL, PRIMARY KEY(workspace_id,operation_id))",
    )
    .map_err(sql_error)?;
    let exists: bool = tx
      .query_row(
        "SELECT EXISTS(SELECT 1 FROM local_workspace WHERE origin='local' AND id=?1)",
        [&ws],
        |r| r.get(0),
      )
      .map_err(sql_error)?;
    if !exists {
      return Err("当前工作区已不存在".into());
    }
    if let Some(folder) = &parent {
      let allowed: bool = tx.query_row(
        "WITH RECURSIVE ancestors(id,parent) AS (
          SELECT id,parent_id FROM local_view
            WHERE id=?1 AND workspace_id=?2 AND origin='local' AND object_type='folder' AND trashed=0
          UNION SELECT v.id,v.parent_id FROM local_view v JOIN ancestors a ON v.id=a.parent
            WHERE v.workspace_id=?2 AND v.origin='local' AND v.object_type='folder' AND v.trashed=0)
        SELECT EXISTS(SELECT 1 FROM ancestors WHERE parent IS NULL)
          AND (?3 IS NULL OR EXISTS(SELECT 1 FROM ancestors WHERE id=?3))",
        params![folder, &ws, &scope],
        |r| r.get(0),
      ).map_err(sql_error)?;
      if !allowed {
        return Err("父目录已移出授权范围或不再可用".into());
      }
    } else if scope.is_some() {
      return Err("根目录超出授权范围".into());
    }
    let prior: Option<(String, String, String)> = tx
      .query_row(
        "SELECT request_sha256,view_id,document_id FROM local_page_creations
        WHERE workspace_id=?1 AND operation_id=?2",
        params![ws, op],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
      )
      .optional()
      .map_err(sql_error)?;
    if let Some((digest, view, doc)) = prior {
      if digest != request.digest {
        return Err("同一次创建的内容发生变化".into());
      }
      let alive: bool = tx
        .query_row(
          "SELECT EXISTS(SELECT 1 FROM local_view WHERE origin='local' AND workspace_id=?1
          AND id=?2 AND object_id=?3 AND parent_id IS ?4 AND trashed=0
          AND object_type IN ('page','document'))",
          params![ws, view, doc, parent],
          |r| r.get(0),
        )
        .map_err(sql_error)?;
      if !alive {
        return Err("此前创建的页面已移走或删除".into());
      }
      let ids = (
        view.parse().map_err(|_| "页面标识损坏")?,
        doc.parse().map_err(|_| "文档标识损坏")?,
      );
      commit(tx)?;
      return Ok(ids);
    }
    let view = Uuid::new_v4();
    let doc = Uuid::new_v4();
    self
      .save_view(&LocalView {
        id: view.to_string(),
        workspace_id: ws.clone(),
        parent_id: parent,
        object_id: doc.to_string(),
        name: request.title.trim().to_owned(),
        position: Uuid::now_v7().to_string(),
        trashed: false,
        origin: "local".into(),
        object_type: "page".into(),
      })
      .map_err(|e| e.to_string())?;
    self
      .save_doc("local", &doc.to_string(), request.document)
      .map_err(|e| e.to_string())?;
    tx.execute(
      "INSERT INTO local_page_creations VALUES(?1,?2,?3,?4,?5)",
      params![ws, op, request.digest, view.to_string(), doc.to_string()],
    )
    .map_err(sql_error)?;
    commit(tx)?;
    Ok((view, doc))
  }
}
