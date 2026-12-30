//! Path resolution (`GET /api/paths/resolve`) and bulk / path-based document
//! creation (`POST /api/workspaces/{ws}/documents/batch-create`).
//!
//! All tree mutations enforce the project invariant that `folder` is the sole
//! container and `page` (`document`) is always a leaf, checked under
//! `lock_workspace_tree` and `ensure_parent_accepts_children`.

use axum::{
  Json,
  extract::{Path, Query, State},
  http::HeaderMap,
};
use mica_app_core::{AppState, page_links, store};
use mica_infra::{ApiError, ApiResult};
use mica_md::compat::import_markdown;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::FromRow;
use uuid::Uuid;

use super::crud::{MarkdownUpdateMode, UpdateMarkdownRequest, markdown_update_ops};
use super::export::rewire_blob_hrefs;
use super::{
  InsertPage, ensure_parent_accepts_children, ensure_workspace_editor, ensure_workspace_member,
  insert_page_tx, lock_workspace_tree, new_root_block_id, normalize_view_name,
  reject_mangled_latex,
};
use crate::routes::auth::{auth_from_headers, user_id_from_headers};
use crate::routes::ws;

const MAX_BATCH_CREATE_ITEMS: usize = 100;

#[derive(Debug, Deserialize)]
pub struct ResolvePathQuery {
  /// Slash-separated path, e.g. `workspace/folder/page` (matching the app's
  /// "copy path"). When `workspace_id` is provided, segments start directly
  /// inside that workspace without a leading workspace name.
  pub path: String,
  #[serde(default)]
  pub workspace_id: Option<Uuid>,
}

#[derive(Debug, Clone, FromRow)]
struct WorkspaceRow {
  id: Uuid,
  name: String,
}

#[derive(Debug, Clone, FromRow)]
struct TreeNodeRow {
  id: Uuid,
  parent_view_id: Option<Uuid>,
  object_id: Uuid,
  object_type: String,
  name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AncestorEntry {
  pub view_id: Uuid,
  pub name: String,
  pub object_type: String,
}

pub(crate) fn split_path_segments(raw: &str) -> Vec<String> {
  raw
    .trim()
    .trim_matches('/')
    .split('/')
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_string)
    .collect()
}

/// `GET /api/paths/resolve?path=workspace/folder/page[&workspace_id=...]`
///
/// Resolve a human-readable Mica path into authoritative IDs in ONE round trip,
/// eliminating `list_workspaces` + `list_pages` + client-side tree walking.
pub async fn resolve_path(
  State(state): State<AppState>,
  headers: HeaderMap,
  Query(query): Query<ResolvePathQuery>,
) -> ApiResult<Json<Value>> {
  let auth = auth_from_headers(&state, &headers).await?;
  let user_id = auth.user_id;
  let segments = split_path_segments(&query.path);
  if segments.is_empty() {
    return Err(ApiError::BadRequest(
      "path must contain at least one non-empty segment".to_string(),
    ));
  }

  let (workspace, view_segments): (WorkspaceRow, &[String]) = if let Some(ws_id) =
    query.workspace_id
  {
    if !auth.allows_workspace(ws_id) {
      return Err(ApiError::Forbidden);
    }
    ensure_workspace_member(&state.db, ws_id, user_id).await?;
    let ws_name: String = sqlx::query_scalar("SELECT name FROM workspaces WHERE id = $1")
      .bind(ws_id)
      .fetch_optional(&state.db)
      .await?
      .ok_or(ApiError::NotFound)?;
    (
      WorkspaceRow {
        id: ws_id,
        name: ws_name,
      },
      &segments[..],
    )
  } else {
    let mut workspaces: Vec<WorkspaceRow> = sqlx::query_as(
      r#"
          SELECT w.id, w.name
          FROM workspaces w
          JOIN workspace_members wm ON wm.workspace_id = w.id
          WHERE wm.user_id = $1
          ORDER BY w.created_at ASC
        "#,
    )
    .bind(user_id)
    .fetch_all(&state.db)
    .await?;
    workspaces.retain(|w| auth.allows_workspace(w.id));

    let ws_seg = &segments[0];
    let mut matches: Vec<&WorkspaceRow> = workspaces.iter().filter(|w| w.name == *ws_seg).collect();
    if matches.is_empty() {
      let lower = ws_seg.to_lowercase();
      matches = workspaces
        .iter()
        .filter(|w| w.name.to_lowercase() == lower)
        .collect();
    }
    if matches.is_empty() {
      let available: Vec<Value> = workspaces
        .iter()
        .map(|w| json!({ "id": w.id, "name": w.name }))
        .collect();
      return Ok(Json(json!({
        "found": false,
        "reason": "workspace_not_found",
        "missing_workspace": ws_seg,
        "workspaces": available,
      })));
    }
    if matches.len() > 1 {
      let candidates: Vec<Value> = matches
        .iter()
        .map(|w| json!({ "workspace_id": w.id, "name": w.name }))
        .collect();
      return Ok(Json(json!({
        "found": false,
        "ambiguous": true,
        "reason": "ambiguous_workspace",
        "candidates": candidates,
      })));
    }
    (matches[0].clone(), &segments[1..])
  };

  if view_segments.is_empty() {
    return Ok(Json(json!({
      "found": true,
      "is_workspace": true,
      "workspace_id": workspace.id,
      "workspace_name": workspace.name,
    })));
  }

  let nodes: Vec<TreeNodeRow> = sqlx::query_as(
    r#"
      SELECT id, parent_view_id, object_id, object_type::text AS object_type, name
      FROM views
      WHERE workspace_id = $1 AND NOT is_deleted
      ORDER BY position ASC, created_at ASC
    "#,
  )
  .bind(workspace.id)
  .fetch_all(&state.db)
  .await?;

  Ok(Json(walk_tree_path(&workspace, &nodes, view_segments)))
}

fn walk_tree_path(workspace: &WorkspaceRow, nodes: &[TreeNodeRow], segments: &[String]) -> Value {
  let mut current_parent: Option<Uuid> = None;
  let mut ancestors: Vec<AncestorEntry> = Vec::with_capacity(segments.len());

  for (idx, seg) in segments.iter().enumerate() {
    let is_last = idx + 1 == segments.len();
    let mut hits: Vec<&TreeNodeRow> = nodes
      .iter()
      .filter(|n| n.parent_view_id == current_parent && n.name == *seg)
      .collect();

    if !is_last && hits.len() > 1 {
      let folders: Vec<&TreeNodeRow> = hits
        .iter()
        .copied()
        .filter(|n| n.object_type == "folder")
        .collect();
      if !folders.is_empty() {
        hits = folders;
      }
    }

    if hits.is_empty() {
      return json!({
        "found": false,
        "reason": "not_found",
        "workspace_id": workspace.id,
        "workspace_name": workspace.name,
        "matched_parent_view_id": current_parent,
        "ancestors": ancestors,
        "missing_segments": &segments[idx..],
      });
    }

    if hits.len() > 1 {
      let candidates: Vec<Value> = hits
        .iter()
        .map(|n| {
          json!({
            "view_id": n.id,
            "object_id": n.object_id,
            "object_type": n.object_type,
            "is_folder": n.object_type == "folder",
            "name": n.name,
            "parent_view_id": n.parent_view_id,
          })
        })
        .collect();
      return json!({
        "found": false,
        "ambiguous": true,
        "reason": "ambiguous_segment",
        "segment": seg,
        "workspace_id": workspace.id,
        "workspace_name": workspace.name,
        "matched_parent_view_id": current_parent,
        "ancestors": ancestors,
        "candidates": candidates,
      });
    }

    let hit = hits[0];
    if !is_last && hit.object_type != "folder" {
      return json!({
        "found": false,
        "reason": "parent_is_not_folder",
        "workspace_id": workspace.id,
        "workspace_name": workspace.name,
        "blocking_view_id": hit.id,
        "blocking_object_id": hit.object_id,
        "blocking_name": hit.name,
        "ancestors": ancestors,
        "remaining_segments": &segments[idx + 1..],
      });
    }

    if is_last {
      return json!({
        "found": true,
        "workspace_id": workspace.id,
        "workspace_name": workspace.name,
        "view_id": hit.id,
        "object_id": hit.object_id,
        "object_type": hit.object_type,
        "is_folder": hit.object_type == "folder",
        "name": hit.name,
        "parent_view_id": hit.parent_view_id,
        "ancestors": ancestors,
      });
    }

    ancestors.push(AncestorEntry {
      view_id: hit.id,
      name: hit.name.clone(),
      object_type: hit.object_type.clone(),
    });
    current_parent = Some(hit.id);
  }

  unreachable!("segments is non-empty")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy {
  #[default]
  Error,
  Replace,
  Append,
}

#[derive(Debug, Deserialize)]
pub struct BatchCreateItem {
  pub name: String,
  #[serde(default)]
  pub markdown: Option<String>,
  #[serde(default)]
  pub parent_view_id: Option<Uuid>,
  /// Optional relative folder path below `parent_view_id` / batch `parent_path`.
  #[serde(default)]
  pub sub_path: Option<String>,
  #[serde(default)]
  pub on_conflict: Option<ConflictPolicy>,
}

#[derive(Debug, Deserialize)]
pub struct BatchCreateDocumentsRequest {
  #[serde(default)]
  pub parent_view_id: Option<Uuid>,
  /// Optional folder path inside this workspace (e.g. `infra/gpu/runbooks`).
  #[serde(default)]
  pub parent_path: Option<String>,
  /// Create missing intermediate folders (`mkdir -p`) instead of failing.
  #[serde(default)]
  pub create_parents: bool,
  #[serde(default)]
  pub on_conflict: ConflictPolicy,
  pub items: Vec<BatchCreateItem>,
}

#[derive(Debug, Serialize)]
pub struct CreatedFolderInfo {
  pub view_id: Uuid,
  pub name: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub parent_view_id: Option<Uuid>,
}

#[derive(Debug, Serialize)]
pub struct BatchCreateResultItem {
  pub view_id: Uuid,
  pub document_id: Uuid,
  pub name: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub parent_view_id: Option<Uuid>,
  pub action: &'static str,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub seq: Option<i64>,
  /// Links in the page to files of pages that do not exist.
  #[serde(skip_serializing_if = "Vec::is_empty")]
  pub unresolved_links: Vec<String>,
}

struct PendingExistingUpdate {
  result_idx: usize,
  document_id: Uuid,
  mode: MarkdownUpdateMode,
  markdown: String,
}

/// `GET /api/pages/{view_id}` — where the page with the address `/page/<view_id>` is.
pub async fn locate_page(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(view_id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
  let auth = auth_from_headers(&state, &headers).await?;
  let page: Option<(Uuid, Uuid)> = sqlx::query_as(
    "SELECT v.workspace_id, v.object_id FROM views v
     JOIN workspace_members m ON m.workspace_id = v.workspace_id AND m.user_id = $2
     WHERE v.id = $1 AND NOT v.is_deleted AND v.object_type::text = 'document'",
  )
  .bind(view_id)
  .bind(auth.user_id)
  .fetch_optional(&state.db)
  .await?;
  let (workspace_id, document_id) = page
    .filter(|(workspace_id, _)| auth.allows_workspace(*workspace_id))
    .ok_or(ApiError::NotFound)?;
  Ok(Json(json!({
    "view_id": view_id,
    "workspace_id": workspace_id,
    "document_id": document_id,
  })))
}

/// `POST /api/workspaces/{workspace_id}/documents/batch-create`
///
/// Bulk-create pages (with optional `parent_path` + `create_parents` `mkdir -p`
/// and `on_conflict` upsert) in one round trip while preserving the
/// folder-is-only-container invariant inside `lock_workspace_tree`.
pub async fn batch_create_documents(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(workspace_id): Path<Uuid>,
  Json(payload): Json<BatchCreateDocumentsRequest>,
) -> ApiResult<Json<Value>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_editor(&state.db, workspace_id, user_id).await?;
  crate::routes::workspaces::ensure_plaintext_workspace(&state.db, workspace_id).await?;

  if payload.items.is_empty() {
    return Err(ApiError::BadRequest(
      "items is empty — pass at least one document to create".to_string(),
    ));
  }
  if payload.items.len() > MAX_BATCH_CREATE_ITEMS {
    return Err(ApiError::BadRequest(format!(
      "at most {MAX_BATCH_CREATE_ITEMS} items per batch-create, got {}",
      payload.items.len()
    )));
  }

  // Validate names & LaTeX up front before taking any workspace tree lock.
  let mut normalized_names = Vec::with_capacity(payload.items.len());
  for item in &payload.items {
    normalized_names.push(normalize_view_name(&item.name)?);
    if let Some(md) = item.markdown.as_deref() {
      reject_mangled_latex(md)?;
    }
  }

  let mut tx = state.db.begin().await?;
  lock_workspace_tree(&mut tx, workspace_id).await?;

  let mut base_parent = payload.parent_view_id;
  if let Some(parent_id) = base_parent {
    ensure_parent_accepts_children(&mut *tx, workspace_id, parent_id).await?;
  }

  let mut created_folders: Vec<CreatedFolderInfo> = Vec::new();
  if let Some(parent_path) = payload.parent_path.as_deref() {
    let segs = split_path_segments(parent_path);
    base_parent = ensure_folder_chain_tx(
      &mut tx,
      workspace_id,
      user_id,
      base_parent,
      &segs,
      payload.create_parents,
      &mut created_folders,
    )
    .await?;
  }

  let mut results: Vec<BatchCreateResultItem> = Vec::with_capacity(payload.items.len());
  let mut pending_updates: Vec<PendingExistingUpdate> = Vec::new();
  let mut newly_created_count = 0usize;

  for (idx, item) in payload.items.iter().enumerate() {
    let name = &normalized_names[idx];
    let policy = item.on_conflict.unwrap_or(payload.on_conflict);

    let mut target_parent = if let Some(item_parent) = item.parent_view_id {
      ensure_parent_accepts_children(&mut *tx, workspace_id, item_parent).await?;
      Some(item_parent)
    } else {
      base_parent
    };

    if let Some(sub_path) = item.sub_path.as_deref() {
      let segs = split_path_segments(sub_path);
      target_parent = ensure_folder_chain_tx(
        &mut tx,
        workspace_id,
        user_id,
        target_parent,
        &segs,
        payload.create_parents,
        &mut created_folders,
      )
      .await?;
    }

    let existing: Option<TreeNodeRow> = sqlx::query_as(
      r#"
        SELECT id, parent_view_id, object_id, object_type::text AS object_type, name
        FROM views
        WHERE workspace_id = $1
          AND parent_view_id IS NOT DISTINCT FROM $2
          AND name = $3
          AND NOT is_deleted
        ORDER BY position ASC, created_at ASC
        LIMIT 1
      "#,
    )
    .bind(workspace_id)
    .bind(target_parent)
    .bind(name)
    .fetch_optional(&mut *tx)
    .await?;

    if let Some(hit) = existing {
      if hit.object_type != "document" {
        return Err(ApiError::BadRequest(format!(
          "a folder named {name:?} already exists under this parent (view_id: {})",
          hit.id
        )));
      }
      match policy {
        ConflictPolicy::Error => {
          return Err(ApiError::Conflict(format!(
            "page {name:?} already exists under this parent (view_id: {}, document_id: {}); pass on_conflict=\"replace\" or \"append\" to update it",
            hit.id, hit.object_id
          )));
        }
        ConflictPolicy::Replace | ConflictPolicy::Append => {
          let md = item.markdown.clone().unwrap_or_default();
          let mode = if policy == ConflictPolicy::Replace {
            MarkdownUpdateMode::ReplaceAll
          } else {
            MarkdownUpdateMode::Append
          };
          if policy == ConflictPolicy::Replace && md.trim().is_empty() {
            return Err(ApiError::BadRequest(format!(
              "on_conflict=\"replace\" for {name:?} requires non-empty markdown"
            )));
          }
          let result_idx = results.len();
          results.push(BatchCreateResultItem {
            view_id: hit.id,
            document_id: hit.object_id,
            name: hit.name,
            parent_view_id: target_parent,
            action: if policy == ConflictPolicy::Replace {
              "replaced"
            } else {
              "appended"
            },
            seq: None,
            unresolved_links: Vec::new(),
          });
          if !md.is_empty() {
            pending_updates.push(PendingExistingUpdate {
              result_idx,
              document_id: hit.object_id,
              mode,
              markdown: md,
            });
          }
          continue;
        }
      }
    }

    let root_block_id = new_root_block_id();
    let (seed, source) = if let Some(md) = item.markdown.as_deref() {
      let mut imported = import_markdown(md, &root_block_id);
      rewire_blob_hrefs(&mut imported.blocks, workspace_id);
      (imported, mica_core::ActivitySource::Import)
    } else {
      (
        mica_app_core::sync::empty_payload(&root_block_id),
        mica_core::ActivitySource::Manual,
      )
    };
    let (document, view) = insert_page_tx(
      &mut tx,
      workspace_id,
      user_id,
      InsertPage {
        view_id: None,
        parent_view_id: target_parent,
        name,
        icon: None,
        seed,
        source,
      },
    )
    .await?;
    newly_created_count += 1;
    results.push(BatchCreateResultItem {
      view_id: view.id,
      document_id: document.id,
      name: view.name,
      parent_view_id: view.parent_view_id,
      action: "created",
      seq: Some(document.current_seq),
      unresolved_links: Vec::new(),
    });
  }

  // `on_conflict: replace/append` go through the single authoritative write
  // path, in the same transaction as the new pages: a failing item leaves
  // nothing behind. In id order, so that two calls touching the same pages lock
  // them in the same order.
  pending_updates.sort_by_key(|upd| upd.document_id);
  let mut applied_updates = Vec::with_capacity(pending_updates.len());
  for upd in pending_updates {
    let req = UpdateMarkdownRequest {
      mode: upd.mode,
      markdown: upd.markdown,
      anchor: None,
      find: None,
      replace: None,
      replacement_format: "markdown".to_string(),
      unique: false,
      expected_seq: None,
      keep_heading: None,
      properties: None,
      dry_run: false,
      ack: Some("slim".to_string()),
    };
    let applied = store::apply_derived_operations_tx(
      &mut tx,
      workspace_id,
      upd.document_id,
      user_id,
      None,
      &state.config.sync_tuning,
      |current| markdown_update_ops(current, &req, workspace_id),
    )
    .await?;
    results[upd.result_idx].seq = Some(applied.update.seq);
    applied_updates.push(applied);
  }

  tx.commit().await?;

  for _ in 0..newly_created_count {
    crate::metrics::METRICS.record_page_created(mica_core::ActivitySource::Import);
  }
  for applied in &applied_updates {
    ws::broadcast_applied_update(&state.hub, applied, Uuid::nil(), None);
  }
  for result in &mut results {
    result.unresolved_links =
      page_links::unresolved(&state.db, workspace_id, result.document_id).await?;
  }

  Ok(Json(json!({
    "ok": true,
    "workspace_id": workspace_id,
    "created_folders": created_folders,
    "results": results,
  })))
}

async fn ensure_folder_chain_tx(
  tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
  workspace_id: Uuid,
  user_id: Uuid,
  start_parent: Option<Uuid>,
  segments: &[String],
  create_parents: bool,
  created_folders: &mut Vec<CreatedFolderInfo>,
) -> ApiResult<Option<Uuid>> {
  let mut current_parent = start_parent;
  for seg in segments {
    let name = normalize_view_name(seg)?;
    let existing: Option<TreeNodeRow> = sqlx::query_as(
      r#"
        SELECT id, parent_view_id, object_id, object_type::text AS object_type, name
        FROM views
        WHERE workspace_id = $1
          AND parent_view_id IS NOT DISTINCT FROM $2
          AND name = $3
          AND NOT is_deleted
        ORDER BY position ASC, created_at ASC
        LIMIT 1
      "#,
    )
    .bind(workspace_id)
    .bind(current_parent)
    .bind(&name)
    .fetch_optional(&mut **tx)
    .await?;

    if let Some(hit) = existing {
      if hit.object_type != "folder" {
        return Err(ApiError::BadRequest(format!(
          "path segment {name:?} is a page (view_id: {}), not a folder; only folders can hold children",
          hit.id
        )));
      }
      current_parent = Some(hit.id);
      continue;
    }

    if !create_parents {
      return Err(ApiError::NotFound);
    }

    if let Some(parent_id) = current_parent {
      ensure_parent_accepts_children(&mut **tx, workspace_id, parent_id).await?;
    }

    let folder_id = Uuid::new_v4();
    let object_id = Uuid::new_v4();
    let position = Uuid::now_v7().to_string();
    sqlx::query(
      r#"
        INSERT INTO views (
          id, workspace_id, parent_view_id, object_id, object_type, name, position, created_by
        )
        VALUES ($1, $2, $3, $4, 'folder', $5, $6, $7)
      "#,
    )
    .bind(folder_id)
    .bind(workspace_id)
    .bind(current_parent)
    .bind(object_id)
    .bind(&name)
    .bind(position)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;

    created_folders.push(CreatedFolderInfo {
      view_id: folder_id,
      name,
      parent_view_id: current_parent,
    });
    current_parent = Some(folder_id);
  }
  Ok(current_parent)
}

#[cfg(test)]
mod tests {
  use super::*;

  fn ws() -> WorkspaceRow {
    WorkspaceRow {
      id: Uuid::from_u128(1),
      name: "notes".to_string(),
    }
  }

  fn node(id: u128, parent: Option<u128>, object_type: &str, name: &str) -> TreeNodeRow {
    TreeNodeRow {
      id: Uuid::from_u128(id),
      parent_view_id: parent.map(Uuid::from_u128),
      object_id: Uuid::from_u128(id + 1000),
      object_type: object_type.to_string(),
      name: name.to_string(),
    }
  }

  #[test]
  fn walk_tree_resolves_nested_page_with_ancestors() {
    let nodes = vec![
      node(10, None, "folder", "infra"),
      node(20, Some(10), "folder", "gpu"),
      node(30, Some(20), "document", "checklist"),
    ];
    let res = walk_tree_path(
      &ws(),
      &nodes,
      &["infra".into(), "gpu".into(), "checklist".into()],
    );
    assert_eq!(res["found"], true);
    assert_eq!(res["view_id"], json!(Uuid::from_u128(30)));
    assert_eq!(res["object_id"], json!(Uuid::from_u128(1030)));
    assert_eq!(res["is_folder"], false);
    assert_eq!(res["ancestors"].as_array().unwrap().len(), 2);
  }

  #[test]
  fn walk_tree_reports_missing_suffix_and_matched_parent() {
    let nodes = vec![node(10, None, "folder", "infra")];
    let res = walk_tree_path(
      &ws(),
      &nodes,
      &["infra".into(), "gpu".into(), "checklist".into()],
    );
    assert_eq!(res["found"], false);
    assert_eq!(res["matched_parent_view_id"], json!(Uuid::from_u128(10)));
    assert_eq!(res["missing_segments"], json!(["gpu", "checklist"]));
  }

  #[test]
  fn walk_tree_refuses_descending_into_a_page() {
    let nodes = vec![node(10, None, "document", "not-a-folder")];
    let res = walk_tree_path(&ws(), &nodes, &["not-a-folder".into(), "child".into()]);
    assert_eq!(res["found"], false);
    assert_eq!(res["reason"], "parent_is_not_folder");
  }

  #[test]
  fn walk_tree_reports_ambiguity() {
    let nodes = vec![
      node(10, None, "document", "dup"),
      node(11, None, "document", "dup"),
    ];
    let res = walk_tree_path(&ws(), &nodes, &["dup".into()]);
    assert_eq!(res["found"], false);
    assert_eq!(res["ambiguous"], true);
    assert_eq!(res["candidates"].as_array().unwrap().len(), 2);
  }
}
