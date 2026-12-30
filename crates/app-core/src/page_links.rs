//! Links between pages, on the server (the rules are [`mica_md::page_link`]).
//!
//! Writers store links as they get them; `document_yrs_base.open_links` lists those that
//! do not name a page by its id yet. [`connect_workspace`] rewrites them. It runs after
//! every change to a workspace's pages or to that list, so a link may be written before
//! the page it names.

use std::collections::HashMap;

use mica_infra::ApiResult;
use mica_md::DocumentSnapshotPayload;
use mica_md::page_link::{PageNode, PageTree, fragment, is_file_link, page_id, rewrite_hrefs};
use sqlx::PgPool;
use uuid::Uuid;

use crate::sync;

/// The pages of a workspace, and the folder each document is in.
#[derive(Debug)]
pub struct WorkspacePages {
  tree: PageTree<Uuid>,
  folders: HashMap<Uuid, Option<Uuid>>,
}

impl WorkspacePages {
  pub async fn load(db: &PgPool, workspace_id: Uuid) -> ApiResult<Self> {
    let rows: Vec<(Uuid, Option<Uuid>, Uuid, String, bool, bool)> = sqlx::query_as(
      "SELECT id, parent_view_id, object_id, name, object_type::text = 'folder', is_deleted
       FROM views WHERE workspace_id = $1",
    )
    .bind(workspace_id)
    .fetch_all(db)
    .await?;
    let folders = rows
      .iter()
      .filter(|row| !row.4 && !row.5)
      .map(|row| (row.2, row.1))
      .collect();
    let nodes = rows
      .into_iter()
      .map(|(id, parent, _, name, is_folder, is_deleted)| PageNode {
        id,
        parent,
        name,
        is_folder,
        is_deleted,
      });
    Ok(Self {
      tree: PageTree::new(nodes),
      folders,
    })
  }

  /// Rewrite the links of a document for a reader outside Mica: to a page's file where a
  /// path leads to it, to its address on this server otherwise.
  pub fn write_out(&self, site: &str, document_id: Uuid, payload: &mut DocumentSnapshotPayload) {
    let folder = self.folders.get(&document_id).copied();
    for block in &mut payload.blocks {
      rewrite_hrefs(&mut block.data, |href| {
        let id = page_id(href)?;
        let file = folder
          .zip(id.parse().ok())
          .and_then(|(folder, id)| self.tree.file_link(folder, id));
        Some(match file {
          Some(file) => file + fragment(href),
          None => address(site, href)?,
        })
      });
    }
  }
}

/// The full address of the page a stored link names.
fn address(site: &str, href: &str) -> Option<String> {
  let id = page_id(href)?;
  let site = site.trim_end_matches('/');
  Some(format!("{site}/page/{id}{}", fragment(href)))
}

fn links_to_pages(payload: &DocumentSnapshotPayload) -> bool {
  let mut hrefs = payload
    .blocks
    .iter()
    .flat_map(|block| mica_md::page_link::link_hrefs(&block.data));
  hrefs.any(|href| page_id(href).is_some())
}

/// [`WorkspacePages::write_out`] for documents about to be sent as Markdown.
pub async fn write_out(
  db: &PgPool,
  site: &str,
  workspace_id: Uuid,
  mut documents: Vec<(Uuid, &mut DocumentSnapshotPayload)>,
) -> ApiResult<()> {
  documents.retain(|(_, payload)| links_to_pages(payload));
  if documents.is_empty() {
    return Ok(());
  }
  let pages = WorkspacePages::load(db, workspace_id).await?;
  for (document_id, payload) in documents {
    pages.write_out(site, document_id, payload);
  }
  Ok(())
}

/// Give every page link its full address, for a file that leaves the server alone.
pub fn write_out_addresses(site: &str, payload: &mut DocumentSnapshotPayload) {
  for block in &mut payload.blocks {
    rewrite_hrefs(&mut block.data, |href| address(site, href));
  }
}

/// The links in a document to files of pages that do not exist (yet).
pub async fn unresolved(
  db: &PgPool,
  workspace_id: Uuid,
  document_id: Uuid,
) -> ApiResult<Vec<String>> {
  let open: Option<Option<Vec<String>>> =
    sqlx::query_scalar("SELECT open_links FROM document_yrs_base WHERE document_id = $1")
      .bind(document_id)
      .fetch_optional(db)
      .await?;
  let mut open = open.flatten().unwrap_or_default();
  open.retain(|href| is_file_link(href));
  if open.is_empty() {
    return Ok(open);
  }
  let pages = WorkspacePages::load(db, workspace_id).await?;
  let folder = pages.folders.get(&document_id).copied().flatten();
  open.retain(|href| pages.tree.page_at(folder, href).is_none());
  Ok(open)
}

/// The workspaces in which some link does not name its page by id.
pub async fn open_workspaces(db: &PgPool) -> ApiResult<Vec<Uuid>> {
  Ok(
    sqlx::query_scalar(
      "SELECT DISTINCT d.workspace_id FROM document_yrs_base b
       JOIN documents d ON d.id = b.document_id WHERE b.open_links <> '{}'",
    )
    .fetch_all(db)
    .await?,
  )
}

/// A document whose links [`connect_workspace`] rewrote, for its open editors.
#[derive(Debug)]
pub struct Connected {
  pub document_id: Uuid,
  pub actor_id: Uuid,
  pub rid: i64,
  pub update: Vec<u8>,
}

/// Rewrite every link in the workspace that names a page here in another way than by id.
///
/// The document reads the same afterwards, so neither its sequence number, its "last
/// edited" time, its history nor anyone's writing statistics change.
pub async fn connect_workspace(db: &PgPool, workspace_id: Uuid) -> ApiResult<Vec<Connected>> {
  let open: Vec<(Uuid, Vec<String>)> = sqlx::query_as(
    "SELECT b.document_id, b.open_links FROM document_yrs_base b
     JOIN documents d ON d.id = b.document_id
     WHERE d.workspace_id = $1 AND b.open_links <> '{}'
     ORDER BY b.document_id",
  )
  .bind(workspace_id)
  .fetch_all(db)
  .await?;
  if open.is_empty() {
    return Ok(Vec::new());
  }
  let pages = WorkspacePages::load(db, workspace_id).await?;
  let mut connected = Vec::new();
  for (document_id, links) in open {
    let Some(&folder) = pages.folders.get(&document_id) else {
      continue; // In the recycle bin.
    };
    let stored = |href: &str| pages.tree.stored_form(folder, href);
    if links.iter().any(|href| stored(href).is_some()) {
      connected.extend(rewrite_links(db, workspace_id, document_id, stored).await?);
    }
  }
  Ok(connected)
}

/// Rewrite links in one document. None when there was nothing to rewrite after all.
async fn rewrite_links(
  db: &PgPool,
  workspace_id: Uuid,
  document_id: Uuid,
  f: impl Fn(&str) -> Option<String>,
) -> ApiResult<Option<Connected>> {
  let mut tx = db.begin().await?;
  // Its row may be gone since the caller looked.
  if crate::store::lock_document_tx(&mut tx, workspace_id, document_id)
    .await?
    .is_none()
  {
    return Ok(None);
  }
  let base = sync::ensure_base_tx(&mut tx, document_id).await?;
  let mut doc = match sync::guarded_from_update(&base.state) {
    Ok(doc) => doc,
    Err(error) => {
      tracing::warn!(%document_id, %error, "page links: skipping an undecodable document");
      return Ok(None);
    }
  };
  let before = doc.state_vector();
  if !doc.rewrite_links(f) {
    return Ok(None);
  }
  let update = doc
    .encode_diff(&before)
    .map_err(|error| mica_infra::ApiError::Internal(format!("page links diff: {error}")))?;
  let (rid, actor_id) = sqlx::query_as(
    "INSERT INTO workspace_updates(workspace_id, document_id, actor_id, payload)
     SELECT workspace_id, id, created_by, $2 FROM documents WHERE id = $1
     RETURNING rid, actor_id",
  )
  .bind(document_id)
  .bind(&update)
  .fetch_one(&mut *tx)
  .await?;
  sync::write_base_tx(&mut tx, document_id, rid, &sync::FlatBase::from_doc(&doc)).await?;
  tx.commit().await?;
  Ok(Some(Connected {
    document_id,
    actor_id,
    rid,
    update,
  }))
}
