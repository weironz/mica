use axum::{
  Json,
  extract::{Path, State},
  http::HeaderMap,
};
use mica_app_core::{AppState, documents::DocumentOperation, page_links, store};
use mica_infra::{ApiError, ApiResult};
use mica_md::compat::{export_markdown_with_assets, import_markdown, import_markdown_fragment};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use super::export::{blob_asset_map, rewire_blob_hrefs};
use super::*;
use crate::routes::auth::user_id_from_headers;
use crate::routes::ws;

pub async fn create_document(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(workspace_id): Path<Uuid>,
  Json(payload): Json<CreateDocumentRequest>,
) -> ApiResult<Json<DocumentCreateResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_editor(&state.db, workspace_id, user_id).await?;

  if let Some(parent_view_id) = payload.parent_view_id {
    ensure_parent_accepts_children(&state.db, workspace_id, parent_view_id).await?;
  }

  let is_e2ee = crate::routes::workspaces::workspace_encryption_mode(&state.db, workspace_id)
    .await?
    .as_deref()
    == Some(mica_api_types::e2ee::ENCRYPTION_MODE_E2EE_V1);

  if is_e2ee {
    let raw_meta = payload.encrypted_meta.as_deref().ok_or_else(|| {
      ApiError::BadRequest("e2ee workspace document requires encrypted_meta".to_string())
    })?;
    let meta_bytes = crate::routes::e2ee::decode_mce1_b64("encrypted_meta", raw_meta, 16 * 1024)?;
    let root_block_id = new_root_block_id();
    let mut tx = state.db.begin().await?;
    let document = sqlx::query_as::<_, DocumentRecord>(
      r#"
        INSERT INTO documents (workspace_id, root_block_id, created_by)
        VALUES ($1, $2, $3)
        RETURNING id, workspace_id, root_block_id, current_seq, created_by, created_at, updated_at
      "#,
    )
    .bind(workspace_id)
    .bind(&root_block_id)
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query(
      r#"
        INSERT INTO e2ee_document_ref_watermarks (document_id, workspace_id, declared_up_to_rid, full_reconciled_rid)
        VALUES ($1, $2, 0, 0)
      "#,
    )
    .bind(document.id)
    .bind(workspace_id)
    .execute(&mut *tx)
    .await?;

    let view = sqlx::query_as::<_, View>(concat!(
      r#"
        INSERT INTO views (
          id, workspace_id, parent_view_id, object_id, object_type, name, position, created_by, encrypted_meta
        )
        VALUES ($1, $2, $3, $4, 'document', '', $5, $6, $7)
        RETURNING
          "#,
      view_columns!(),
      "\n    ",
    ))
    .bind(payload.view_id.unwrap_or_else(Uuid::new_v4))
    .bind(workspace_id)
    .bind(payload.parent_view_id)
    .bind(document.id)
    .bind(Uuid::now_v7().to_string())
    .bind(user_id)
    .bind(&meta_bytes)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    return Ok(Json(DocumentCreateResponse { document, view }));
  }

  if payload.encrypted_meta.is_some() {
    return Err(ApiError::BadRequest(
      "encrypted_meta is only valid in an e2ee_v1 workspace".to_string(),
    ));
  }

  let name = normalize_view_name(&payload.name)?;
  let root_block_id = new_root_block_id();
  let (document, view) = insert_page(
    &state.db,
    workspace_id,
    user_id,
    InsertPage {
      view_id: payload.view_id,
      parent_view_id: payload.parent_view_id,
      name: &name,
      icon: None,
      seed: mica_app_core::sync::empty_payload(&root_block_id),
      source: mica_core::ActivitySource::Manual,
    },
  )
  .await?;

  crate::routes::notifications::record_workspace_activity(
    &state.db,
    workspace_id,
    user_id,
    "create_page",
    "page",
    Some(document.id),
    &view.name,
    "",
  )
  .await;

  Ok(Json(DocumentCreateResponse { document, view }))
}

/// `POST /api/workspaces/{workspace_id}/folders`
///
/// Create a folder view — a pure container in the page tree (AFFiNE-style
/// "entity used solely for organizing content"). Unlike [`create_document`] it
/// inserts ONLY a `views` row with `object_type='folder'`: no `documents` row,
/// no snapshot, no CRDT sync. `object_id` gets a fresh (unreferenced) uuid to
/// satisfy the NOT NULL column. Export renders it as a directory, never a `.md`.
pub async fn create_folder(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(workspace_id): Path<Uuid>,
  Json(payload): Json<CreateFolderRequest>,
) -> ApiResult<Json<ViewResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_editor(&state.db, workspace_id, user_id).await?;

  if let Some(parent_view_id) = payload.parent_view_id {
    ensure_parent_accepts_children(&state.db, workspace_id, parent_view_id).await?;
  }

  let is_e2ee = crate::routes::workspaces::workspace_encryption_mode(&state.db, workspace_id)
    .await?
    .as_deref()
    == Some(mica_api_types::e2ee::ENCRYPTION_MODE_E2EE_V1);

  let (name, meta_bytes) = if is_e2ee {
    let raw_meta = payload.encrypted_meta.as_deref().ok_or_else(|| {
      ApiError::BadRequest("e2ee workspace folder requires encrypted_meta".to_string())
    })?;
    let bytes = crate::routes::e2ee::decode_mce1_b64("encrypted_meta", raw_meta, 16 * 1024)?;
    (String::new(), Some(bytes))
  } else {
    if payload.encrypted_meta.is_some() {
      return Err(ApiError::BadRequest(
        "encrypted_meta is only valid in an e2ee_v1 workspace".to_string(),
      ));
    }
    (normalize_view_name(&payload.name)?, None)
  };

  // No document / snapshot — a folder has no content. `object_id` is a fresh
  // uuid purely to satisfy the NOT NULL column; nothing references it.
  let view_id = payload.view_id.unwrap_or_else(Uuid::new_v4);
  let object_id = Uuid::new_v4();
  let position = Uuid::now_v7().to_string();
  let view = sqlx::query_as::<_, View>(concat!(
    r#"
      INSERT INTO views (
        id,
        workspace_id,
        parent_view_id,
        object_id,
        object_type,
        name,
        position,
        created_by,
        encrypted_meta
      )
      VALUES ($1, $2, $3, $4, 'folder', $5, $6, $7, $8)
      RETURNING
        "#,
    view_columns!(),
    "\n    ",
  ))
  .bind(view_id)
  .bind(workspace_id)
  .bind(payload.parent_view_id)
  .bind(object_id)
  .bind(name)
  .bind(position)
  .bind(user_id)
  .bind(meta_bytes)
  .fetch_one(&state.db)
  .await?;

  crate::routes::notifications::record_workspace_activity(
    &state.db,
    workspace_id,
    user_id,
    "create_folder",
    "folder",
    Some(view.id),
    &view.name,
    "",
  )
  .await;

  Ok(Json(ViewResponse { view }))
}

/// `POST /api/workspaces/{workspace_id}/documents/import/markdown`
///
/// Create a new document whose initial snapshot is parsed from Markdown, and a
/// matching view in the page tree.
pub async fn import_document_markdown(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(workspace_id): Path<Uuid>,
  Json(payload): Json<ImportMarkdownRequest>,
) -> ApiResult<Json<DocumentBootstrapResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_editor(&state.db, workspace_id, user_id).await?;
  crate::routes::workspaces::ensure_plaintext_workspace(&state.db, workspace_id).await?;

  let name = normalize_view_name(&payload.name)?;
  let icon = payload
    .icon
    .as_deref()
    .map(str::trim)
    .filter(|s| !s.is_empty());
  if let Some(ic) = icon
    && ic.chars().count() > 8
  {
    return Err(ApiError::BadRequest("icon is too long".into()));
  }
  reject_mangled_latex(&payload.markdown)?;

  if let Some(parent_view_id) = payload.parent_view_id {
    ensure_parent_accepts_children(&state.db, workspace_id, parent_view_id).await?;
  }

  let root_block_id = new_root_block_id();
  let mut imported = import_markdown(&payload.markdown, &root_block_id);
  rewire_blob_hrefs(&mut imported.blocks, workspace_id);
  let snapshot = store::AppliedContent {
    version_seq: 0,
    schema_version: imported.schema_version,
    payload: serde_json::to_value(&imported)
      .map_err(|error| ApiError::Internal(error.to_string()))?,
  };
  let (document, view) = insert_page(
    &state.db,
    workspace_id,
    user_id,
    InsertPage {
      view_id: None,
      parent_view_id: payload.parent_view_id,
      name: &name,
      icon,
      seed: imported,
      source: mica_core::ActivitySource::Import,
    },
  )
  .await?;

  let unresolved_links = page_links::unresolved(&state.db, workspace_id, document.id).await?;
  Ok(Json(DocumentBootstrapResponse {
    document,
    view,
    snapshot,
    unresolved_links,
  }))
}

pub async fn update_view(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path((workspace_id, view_id)): Path<(Uuid, Uuid)>,
  Json(payload): Json<UpdateViewRequest>,
) -> ApiResult<Json<ViewResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_editor(&state.db, workspace_id, user_id).await?;

  let is_e2ee = crate::routes::workspaces::workspace_encryption_mode(&state.db, workspace_id)
    .await?
    .as_deref()
    == Some(mica_api_types::e2ee::ENCRYPTION_MODE_E2EE_V1);

  if is_e2ee {
    let raw_meta = payload.encrypted_meta.as_deref().ok_or_else(|| {
      ApiError::BadRequest("e2ee workspace view update requires encrypted_meta".to_string())
    })?;
    let meta_bytes = crate::routes::e2ee::decode_mce1_b64("encrypted_meta", raw_meta, 16 * 1024)?;
    let view = sqlx::query_as::<_, View>(concat!(
      r#"
        UPDATE views
        SET encrypted_meta = $1,
            name = '',
            icon = NULL,
            updated_at = now()
        WHERE id = $2 AND workspace_id = $3 AND is_deleted = false
        RETURNING
          "#,
      view_columns!(),
      "\n    ",
    ))
    .bind(&meta_bytes)
    .bind(view_id)
    .bind(workspace_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;

    return Ok(Json(ViewResponse { view }));
  }

  if payload.encrypted_meta.is_some() {
    return Err(ApiError::BadRequest(
      "encrypted_meta is only valid in an e2ee_v1 workspace".to_string(),
    ));
  }

  let name = normalize_view_name(&payload.name)?;
  // An emoji is one grapheme; anything longer is either a mistake or someone
  // trying to stuff a label in here. Bound it rather than letting the tree render
  // arbitrary text where an icon goes.
  if let Some(icon) = payload.icon.as_deref()
    && icon.chars().count() > 8
  {
    return Err(ApiError::BadRequest("icon is too long".into()));
  }
  let view = sqlx::query_as::<_, View>(concat!(
    r#"
      UPDATE views
      SET name = $1,
          -- NULL = leave alone, '' = clear, otherwise set (see UpdateViewRequest)
          icon = CASE
                   WHEN $4::text IS NULL THEN icon
                   WHEN $4 = '' THEN NULL
                   ELSE $4
                 END,
          updated_at = now()
      WHERE id = $2 AND workspace_id = $3 AND is_deleted = false
      RETURNING
        "#,
    view_columns!(),
    "\n    ",
  ))
  .bind(name)
  .bind(view_id)
  .bind(workspace_id)
  .bind(payload.icon.as_deref())
  .fetch_optional(&state.db)
  .await?
  .ok_or(ApiError::NotFound)?;

  // A page's name now lives IN its document (root block `title`), with
  // `views.name` as the projection — so a rename has to reach the document, or
  // the next push would re-derive the OLD title over the column and silently
  // undo the rename. See `docs/features/page-title-plan.md`.
  //
  // The column is still written above and first: this endpoint must keep working
  // for folders (no document at all) and for the many pages that have no title
  // yet (there is no backfill). The document write is what makes the rename
  // stick for pages that DO carry one, and what makes open editors converge.
  //
  // Failure here is logged, not returned: the user asked to rename a page and
  // the rename happened. Turning a title-sync hiccup into a 500 would report a
  // rename that actually succeeded as a failure.
  if view.object_type == "document" {
    match mica_app_core::sync::set_document_title(
      &state.db,
      workspace_id,
      view.object_id,
      user_id,
      &view.name,
      &state.config.sync_tuning,
    )
    .await
    {
      // Fan it out to open editors on the same yrs channel a live edit uses —
      // nil origin so every socket receives it. Same shape as a version restore
      // (`history.rs`), because it is the same kind of event: a server-side
      // change to a document somebody may have open.
      Ok((rid, update)) if !update.is_empty() => {
        use base64::Engine as _;
        let encoded = base64::engine::general_purpose::STANDARD.encode(&update);
        let event = serde_json::json!({
          "type": "sync.update",
          "document_id": view.object_id,
          "rid": rid,
          "actor_id": user_id,
          "update": encoded,
        });
        state.hub.broadcast_if_active(
          view.object_id,
          Uuid::nil(),
          std::sync::Arc::from(event.to_string()),
        );
      }
      Ok(_) => {}
      Err(error) => tracing::warn!(
        view_id = %view.id, document_id = %view.object_id, %error,
        "rename: could not write the title into the document"
      ),
    }
  }

  Ok(Json(ViewResponse { view }))
}

pub async fn delete_view(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path((workspace_id, view_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<ViewListResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_editor(&state.db, workspace_id, user_id).await?;

  super::trash::trash_one(&state.db, workspace_id, view_id).await?;

  let views = fetch_workspace_views(&state.db, workspace_id).await?;

  Ok(Json(ViewListResponse { views }))
}

pub async fn bootstrap_document(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path((workspace_id, document_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<DocumentBootstrapResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_member(&state.db, workspace_id, user_id).await?;
  crate::routes::workspaces::ensure_plaintext_workspace(&state.db, workspace_id).await?;

  let document = store::fetch_document(&state.db, workspace_id, document_id)
    .await?
    .ok_or(ApiError::NotFound)?;

  let view = fetch_document_view(&state.db, workspace_id, document_id)
    .await?
    .ok_or(ApiError::NotFound)?;

  // Live content, materialized from the yrs base. `version_seq` reports the
  // document's own seq rather than a `document_snapshots` row id: since S4 that
  // table has no current row to report, and the client only ever used this
  // number to tell one read apart from a later one — which `current_seq` does
  // exactly, and honestly.
  let payload = store::current_payload(&state.db, document_id)
    .await?
    .ok_or(ApiError::NotFound)?;
  let snapshot = store::AppliedContent {
    version_seq: document.current_seq,
    schema_version: payload.schema_version,
    payload: serde_json::to_value(&payload)
      .map_err(|error| ApiError::Internal(error.to_string()))?,
  };

  Ok(Json(DocumentBootstrapResponse {
    document,
    view,
    snapshot,
    unresolved_links: Vec::new(),
  }))
}

pub async fn apply_document_update(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path((workspace_id, document_id)): Path<(Uuid, Uuid)>,
  Json(mut payload): Json<ApplyDocumentUpdateRequest>,
) -> ApiResult<Json<DocumentUpdateResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_editor(&state.db, workspace_id, user_id).await?;
  crate::routes::workspaces::ensure_plaintext_workspace(&state.db, workspace_id).await?;

  if payload.operations.is_empty() {
    return Err(ApiError::BadRequest(
      "at least one document operation is required".to_string(),
    ));
  }

  // An image added from Markdown must stay a file reference, or blob GC would
  // stop counting it and delete the bytes.
  for operation in &mut payload.operations {
    if let DocumentOperation::InsertBlock { block, .. } = operation {
      rewire_blob_hrefs(std::slice::from_mut(block), workspace_id);
    }
  }

  let applied = store::apply_derived_operations(
    &state.db,
    workspace_id,
    document_id,
    user_id,
    payload.expected_seq,
    &state.config.sync_tuning,
    |_| Ok(payload.operations),
  )
  .await?;

  // Reach any clients editing this document over WebSocket. A REST write has no
  // originating connection, so it is attributed to the nil connection id.
  ws::broadcast_applied_update(&state.hub, &applied, Uuid::nil(), None);

  Ok(Json(DocumentUpdateResponse {
    document: applied.document,
    snapshot: applied.snapshot,
    update: applied.update,
  }))
}

#[derive(Debug, Deserialize)]
pub struct BatchReadRequest {
  document_ids: Vec<Uuid>,
  /// `"full"` (default — rendered Markdown) or `"outline"` (headings + block
  /// summary + seq in ONE server round trip instead of N concurrent outline GETs).
  #[serde(default)]
  mode: Option<String>,
  /// As in `GET …/markdown`: keep links to pages as they are stored.
  #[serde(default)]
  stored_links: bool,
}

/// One document's result. Exactly one of `markdown`, `outline`, or `error` is
/// present.
#[derive(Debug, Serialize)]
pub struct BatchReadItem {
  document_id: Uuid,
  #[serde(skip_serializing_if = "Option::is_none")]
  markdown: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  outline: Option<DocumentOutlineResponse>,
  /// Why this ONE document could not be read. Inlined rather than failing the
  /// request: a survey of a few hundred pages should not be lost because one of
  /// them was deleted between listing and reading.
  #[serde(skip_serializing_if = "Option::is_none")]
  error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct BatchReadResponse {
  documents: Vec<BatchReadItem>,
}

/// `POST /api/workspaces/{workspace_id}/documents/batch-read`
///
/// Read many pages' Markdown (default) or outlines (`mode: "outline"`) in ONE
/// request. Scanning a workspace — "which of these are empty?" or surveying
/// headings across hundreds of docs — takes one HTTP round trip and one
/// workspace membership check.
pub async fn batch_read_documents(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(workspace_id): Path<Uuid>,
  Json(payload): Json<BatchReadRequest>,
) -> ApiResult<Json<BatchReadResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_member(&state.db, workspace_id, user_id).await?;
  check_batch_ids(&payload.document_ids)?;

  let outline_mode = match payload.mode.as_deref() {
    None | Some("full") => false,
    Some("outline") => true,
    Some(other) => {
      return Err(ApiError::BadRequest(format!(
        "unsupported batch-read mode {other:?}; expected \"full\" or \"outline\""
      )));
    }
  };

  // ONE SQL statement for the entire batch (eliminates 2N per-doc DB round
  // trips). Documents missing or belonging to another workspace stay absent
  // from `loaded` and are reported inline as NotFound.
  let mut loaded =
    store::current_payloads_with_seq_in_workspace(&state.db, workspace_id, &payload.document_ids)
      .await?;
  if !outline_mode && !payload.stored_links {
    let mut read = Vec::new();
    for (document_id, document) in &mut loaded {
      if let Ok((payload, _)) = document {
        read.push((*document_id, payload));
      }
    }
    let site = &state.config.app_base_url;
    page_links::write_out(&state.db, site, workspace_id, read).await?;
  }

  let mut documents = Vec::with_capacity(payload.document_ids.len());
  for document_id in payload.document_ids {
    let item = match loaded.get(&document_id) {
      Some(Ok((doc_payload, seq))) => {
        if outline_mode {
          BatchReadItem {
            document_id,
            markdown: None,
            outline: Some(outline_from_payload(doc_payload, *seq)),
            error: None,
          }
        } else {
          let assets = blob_asset_map(&doc_payload.blocks, workspace_id);
          match export_markdown_with_assets(doc_payload, &assets) {
            Ok(markdown) => BatchReadItem {
              document_id,
              markdown: Some(markdown),
              outline: None,
              error: None,
            },
            Err(error) => BatchReadItem {
              document_id,
              markdown: None,
              outline: None,
              error: Some(ApiError::BadRequest(error.to_string()).to_string()),
            },
          }
        }
      }
      Some(Err(err)) => BatchReadItem {
        document_id,
        markdown: None,
        outline: None,
        error: Some(err.clone()),
      },
      None => BatchReadItem {
        document_id,
        markdown: None,
        outline: None,
        error: Some(ApiError::NotFound.to_string()),
      },
    };
    documents.push(item);
  }

  Ok(Json(BatchReadResponse { documents }))
}

#[derive(Debug, Serialize)]
pub struct OutlineHeading {
  pub(crate) block_id: String,
  pub(crate) level: i64,
  pub(crate) text: String,
  /// Total top-level blocks in this heading's section (heading + body/sub-headings).
  pub(crate) block_count: usize,
  /// Approximate character count of text in this heading's section.
  pub(crate) char_count: usize,
}

#[derive(Debug, Serialize)]
pub struct DocumentOutlineResponse {
  /// Headings in document order — the anchors an AI names to write in place
  /// (`insert_at`/`find_replace`) instead of rewriting the whole doc.
  pub(crate) headings: Vec<OutlineHeading>,
  /// Every top-level block id in document order (finer anchors than headings).
  pub(crate) block_ids: Vec<String>,
  /// The same top-level anchors with their type and a short visible-text label.
  pub(crate) blocks: Vec<OutlineBlock>,
  /// The document's current sequence number. Pass it back as `expected_seq` on a
  /// write to make the write conflict-checked (409 if the doc changed meanwhile).
  pub(crate) seq: i64,
}

#[derive(Debug, Serialize)]
pub struct OutlineBlock {
  pub(crate) block_id: String,
  #[serde(rename = "type")]
  pub(crate) kind: String,
  pub(crate) preview: String,
}

/// `GET /api/workspaces/{workspace_id}/documents/{document_id}/outline`
///
/// The document's structure map (headings + block ids) so an AI can anchor a
/// local write rather than replace the whole page — the "get outline first,
/// then patch" loop the note-app MCP servers (Obsidian, Notion) converge on.
pub async fn document_outline(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path((workspace_id, document_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<DocumentOutlineResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_member(&state.db, workspace_id, user_id).await?;
  ensure_document_in_workspace(&state.db, workspace_id, document_id).await?;

  // ONE statement, one snapshot: the seq must describe the exact content read
  // here. A second statement could straddle a committed edit and return "old
  // blocks + new seq" (#138) — a caller that pins the write with that seq would
  // then pass the expected_seq CAS and delete content it never saw.
  let (payload, seq) = store::current_payload_with_seq(&state.db, document_id)
    .await?
    .ok_or(ApiError::NotFound)?;
  Ok(Json(outline_from_payload(&payload, seq)))
}

/// Pure: walk the block tree from the root in document order, collecting every
/// top-level block id and (for `heading` blocks) a heading entry. Testable
/// without a DB.
pub(super) fn outline_from_payload(
  payload: &mica_md::DocumentSnapshotPayload,
  seq: i64,
) -> DocumentOutlineResponse {
  let by_id: std::collections::HashMap<&str, &mica_md::Block> =
    payload.blocks.iter().map(|b| (b.id.as_str(), b)).collect();
  let mut headings = Vec::new();
  let mut block_ids = Vec::new();
  outline_walk(
    &payload.root_block_id,
    &by_id,
    &mut headings,
    &mut block_ids,
  );
  DocumentOutlineResponse {
    headings,
    blocks: block_ids
      .iter()
      .filter_map(|id| by_id.get(id.as_str()))
      .map(|block| OutlineBlock {
        block_id: block.id.clone(),
        kind: block.kind.clone(),
        preview: mica_markdown::block_text_preview(block, 40),
      })
      .collect(),
    block_ids,
    seq,
  }
}

fn outline_walk(
  id: &str,
  by_id: &std::collections::HashMap<&str, &mica_md::Block>,
  headings: &mut Vec<OutlineHeading>,
  block_ids: &mut Vec<String>,
) {
  let Some(block) = by_id.get(id) else {
    return;
  };
  // Only the root's DIRECT children — these are exactly the anchors `insert_at`
  // accepts (it resolves against root.children). Mica stores a flat block list
  // under the root, so this is also the whole body; don't recurse and advertise
  // deeper ids that insert_at would reject.
  for (idx, child_id) in block.children.iter().enumerate() {
    if let Some(child) = by_id.get(child_id.as_str()) {
      block_ids.push(child.id.clone());
      if child.kind == "heading" {
        let level = super::section_ops::heading_level(child);
        let mut end = block.children.len();
        for (next_idx, next_id) in block.children.iter().enumerate().skip(idx + 1) {
          if let Some(next_block) = by_id.get(next_id.as_str())
            && next_block.kind == "heading"
            && super::section_ops::heading_level(next_block) <= level
          {
            end = next_idx;
            break;
          }
        }
        let (block_count, char_count) =
          super::section_ops::section_stats(by_id, &block.children, idx, end);
        headings.push(OutlineHeading {
          block_id: child.id.clone(),
          level,
          text: child.text.clone(),
          block_count,
          char_count,
        });
      }
    }
  }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkdownUpdateMode {
  /// Wipe the document body and write the markdown fresh.
  ReplaceAll,
  /// Add the markdown after the existing content (least conflict-prone).
  Append,
  /// Insert the markdown right after `anchor` (a top-level block id from the
  /// outline) — a local write that leaves the rest of the page untouched.
  InsertAt,
  /// Replace every occurrence of `find` with `replace` across the doc's block
  /// text (no `markdown`). Errors if nothing matches.
  FindReplace,
  /// Remove the block named by `anchor`, and its subtree (no `markdown`).
  ///
  /// The only way to take anything OUT of a page short of rewriting the whole
  /// body. Without it the four other modes could add and overwrite but never
  /// remove, so "drop this paragraph" meant `replace_all` — re-sending the
  /// entire document to delete one block, which is how a caller that cannot
  /// reproduce the original bytes exactly (an agent retyping a page with
  /// non-breaking spaces or control characters in it) silently damages the
  /// rest of the page.
  Delete,
  /// Replace a heading's section (all blocks up to the next heading of same or
  /// higher level) atomically. Keeps the heading block by default
  /// (`keep_heading: true`).
  ReplaceSection,
  /// Remove a heading AND all blocks in its section up to the next heading of
  /// same or higher level.
  DeleteSection,
  /// Replace a single top-level block (table, code block, math block, etc.) in
  /// place at its exact index.
  ReplaceBlock,
  /// Surgically merge or remove YAML front-matter keys on `root.data.front_matter`
  /// without touching body blocks.
  SetProperties,
}

#[derive(Debug, Deserialize)]
pub struct UpdateMarkdownRequest {
  pub mode: MarkdownUpdateMode,
  #[serde(default)]
  pub markdown: String,
  /// `insert_at`, `delete`, `replace_section`, `delete_section`, `replace_block`:
  /// top-level block id (or heading text for `insert_at`, `delete`,
  /// `replace_section`, `delete_section`).
  #[serde(default)]
  pub anchor: Option<String>,
  /// `find_replace`: the text to find / its replacement.
  #[serde(default)]
  pub find: Option<String>,
  #[serde(default)]
  pub replace: Option<String>,
  /// Replacement inline syntax; code/math blocks always keep literal text.
  #[serde(default = "default_replacement_format")]
  pub replacement_format: String,
  /// Checked against actual editable text inside the document write lock.
  #[serde(default)]
  pub unique: bool,
  /// Optimistic concurrency: the `seq` the caller last saw (from the outline or a
  /// prior write ack). When set and the document has moved on, the write is
  /// refused with 409 instead of clobbering the intervening edit. Absent = the
  /// existing last-writer-wins behaviour.
  #[serde(default)]
  pub expected_seq: Option<i64>,
  /// `replace_section`: keep the heading block intact and replace only its body
  /// (default `true`). Set `false` to replace the heading block itself too.
  #[serde(default)]
  pub keep_heading: Option<bool>,
  /// `set_properties`: front-matter keys to upsert (`null` removes a key).
  #[serde(default)]
  pub properties: Option<serde_json::Map<String, serde_json::Value>>,
  /// Validate and derive ops without committing to Postgres or broadcasting WS.
  #[serde(default)]
  pub dry_run: bool,
  /// Response shape: `"slim"` returns `{ ok, document_id, seq, blocks,
  /// last_block_id, block_ids }` instead of shipping the full snapshot payload.
  #[serde(default)]
  pub ack: Option<String>,
}

fn default_replacement_format() -> String {
  "markdown".to_string()
}

#[cfg(test)]
#[path = "crud_edit_tests.rs"]
mod edit_tests;

/// `PATCH /api/workspaces/{workspace_id}/documents/{document_id}/markdown`
///
/// Write markdown into an EXISTING document (the AI-facing write path). Content
/// is markdown-in — the block/CRDT ops are derived server-side (reusing
/// `import_markdown` + the authoritative `apply_document_operations`), so callers
/// never construct raw ops. `append` is the safe default; `replace_all` wipes
/// first. (Anchored `insert_at`/`find_replace` land in M2.)
pub async fn update_document_markdown(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path((workspace_id, document_id)): Path<(Uuid, Uuid)>,
  Json(request): Json<UpdateMarkdownRequest>,
) -> ApiResult<Json<serde_json::Value>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_editor(&state.db, workspace_id, user_id).await?;
  ensure_document_in_workspace(&state.db, workspace_id, document_id).await?;

  // Every field that carries authored content: find_replace writes through
  // `replace`, and a swapped-in formula is mangled by the same under-escaping.
  reject_mangled_latex(&request.markdown)?;
  if let Some(replace) = request.replace.as_deref() {
    reject_mangled_latex(replace)?;
  }

  if request.dry_run {
    let (payload, seq) = store::current_payload_with_seq(&state.db, document_id)
      .await?
      .ok_or(ApiError::NotFound)?;
    if let Some(expected) = request.expected_seq
      && seq != expected
    {
      return Err(ApiError::Conflict(format!(
        "document changed since seq {expected} (now at seq {seq}); re-read before writing"
      )));
    }
    let ops =
      markdown_update_ops(&payload, &request, workspace_id).map_err(ApiError::BadRequest)?;
    let preview = super::section_ops::dry_run_single_response(document_id, seq, &payload, &ops)
      .map_err(ApiError::BadRequest)?;
    return Ok(Json(preview));
  }

  let slim = request.ack.as_deref() == Some("slim");
  let derived_ops: std::sync::Mutex<Vec<DocumentOperation>> = std::sync::Mutex::new(Vec::new());

  // Derive the ops from the snapshot INSIDE the write lock (no read-then-apply
  // TOCTOU: an anchor index / delete target can't drift under a concurrent edit).
  let applied = store::apply_derived_operations(
    &state.db,
    workspace_id,
    document_id,
    user_id,
    request.expected_seq,
    &state.config.sync_tuning,
    |payload| {
      let ops = markdown_update_ops(payload, &request, workspace_id)?;
      if slim && let Ok(mut slot) = derived_ops.lock() {
        *slot = ops.clone();
      }
      Ok(ops)
    },
  )
  .await?;
  ws::broadcast_applied_update(&state.hub, &applied, Uuid::nil(), None);

  if slim {
    let ops = derived_ops.into_inner().unwrap_or_default();
    let mut ack = super::section_ops::slim_single_ack(
      applied.document.id,
      applied.update.seq,
      &applied.snapshot.payload,
      &ops,
    );
    add_unresolved_links(&state.db, workspace_id, document_id, &mut ack).await?;
    return Ok(Json(ack));
  }

  let full = serde_json::to_value(DocumentUpdateResponse {
    document: applied.document,
    snapshot: applied.snapshot,
    update: applied.update,
  })
  .map_err(|error| ApiError::Internal(error.to_string()))?;
  Ok(Json(full))
}

/// Name the links to pages that do not exist in a write's reply, so that whoever wrote
/// them can correct a path or create the page.
pub(super) async fn add_unresolved_links(
  db: &PgPool,
  workspace_id: Uuid,
  document_id: Uuid,
  reply: &mut Value,
) -> ApiResult<()> {
  let links = page_links::unresolved(db, workspace_id, document_id).await?;
  if !links.is_empty() {
    reply["unresolved_links"] = json!(links);
  }
  Ok(())
}

/// Pure: derive the block ops that write [markdown] into a doc whose current
/// state is [current]. `replace_all` first deletes the root's top-level children
/// (delete cascades their subtrees); then the parsed markdown tree is grafted
/// under the root — each block inserted with its `children` stripped and re-linked
/// via `parent_id`, in pre-order so parents exist first. Testable without a DB.
/// [workspace_id] scopes the blob hrefs this may rewire back into file
/// references — see [rewire_blob_hrefs].
pub(super) fn markdown_update_ops(
  current: &mica_md::DocumentSnapshotPayload,
  request: &UpdateMarkdownRequest,
  workspace_id: Uuid,
) -> Result<Vec<DocumentOperation>, String> {
  let root_id = current.root_block_id.as_str();

  // Section / block / properties modes live in `section_ops.rs` to keep crud.rs focused.
  match request.mode {
    MarkdownUpdateMode::ReplaceSection => {
      return super::section_ops::replace_section_ops(current, request, workspace_id);
    }
    MarkdownUpdateMode::DeleteSection => {
      return super::section_ops::delete_section_ops(current, request);
    }
    MarkdownUpdateMode::ReplaceBlock => {
      return super::section_ops::replace_block_ops(current, request, workspace_id);
    }
    MarkdownUpdateMode::SetProperties => {
      let props = request
        .properties
        .as_ref()
        .ok_or("set_properties requires a `properties` object")?;
      return super::section_ops::set_properties_ops(current, props);
    }
    _ => {}
  }

  // delete removes an existing block — no markdown parse/graft either.
  if matches!(request.mode, MarkdownUpdateMode::Delete) {
    let raw_anchor = request
      .anchor
      .as_deref()
      .filter(|s| !s.is_empty())
      .ok_or("delete requires an `anchor` block id")?;
    let anchor = super::section_ops::resolve_anchor_in_doc(current, raw_anchor, "delete", true)?;
    if anchor == root_id {
      return Err("delete cannot remove the document root".to_string());
    }
    if !current.blocks.iter().any(|b| b.id == anchor) {
      return Err(format!("no block {anchor:?} in this document"));
    }
    return Ok(vec![DocumentOperation::DeleteBlock { block_id: anchor }]);
  }

  // Splice text and marks without regenerating block ids or unrelated content.
  if matches!(request.mode, MarkdownUpdateMode::FindReplace) {
    use mica_markdown::{block_text_matches, markdown_find_text, replace_block_text};
    let find = request
      .find
      .as_deref()
      .filter(|s| !s.is_empty())
      .ok_or("find_replace requires a non-empty `find`")?;
    let replace = request.replace.as_deref().unwrap_or("");
    let markdown = match request.replacement_format.as_str() {
      "markdown" => true,
      "plain_text" => false,
      _ => return Err("replacement_format must be markdown or plain_text".into()),
    };
    let count = |needle: &str| {
      current
        .blocks
        .iter()
        .filter(|b| b.id != root_id)
        .map(|b| block_text_matches(b, needle))
        .sum::<usize>()
    };
    // Prefer literal visible text. Only when absent, decode a single Markdown
    // block, so agents can copy a sentence/list item from read_document verbatim.
    let normalized = (count(find) == 0)
      .then(|| markdown_find_text(find))
      .flatten();
    let needle = normalized.as_deref().unwrap_or(find);
    let matches = count(needle);
    if matches == 0 {
      return Err(format!(
        "no block text contains {find:?}; find must fit within one block or table cell. \
         Use mica_get_outline blocks (type/preview) to locate the content; \
         Markdown delimiters are optional, but matches cannot cross blocks or cells"
      ));
    }
    if request.unique && matches != 1 {
      return Err(format!(
        "unique find_replace: {find:?} occurs {matches} time(s); need exactly 1"
      ));
    }
    let mut ops = Vec::new();
    for block in current.blocks.iter().filter(|b| b.id != root_id) {
      if block_text_matches(block, needle) == 0 {
        continue;
      }
      let edited = replace_block_text(block, needle, replace, markdown);
      ops.push(DocumentOperation::UpdateBlock {
        block_id: block.id.clone(),
        kind: None,
        text: Some(edited.text),
        data: Some(edited.data),
      });
    }
    return Ok(ops);
  }

  // Parse the incoming markdown up front so an empty body is rejected BEFORE any
  // destructive delete (a replace_all with empty markdown must not wipe the doc).
  let tmp_root = format!("block_{}", Uuid::new_v4().simple());
  // FRAGMENT parsing for the modes that graft into an existing document, and
  // whole-document parsing only for the one that IS the whole document.
  //
  // Every mode used to call `import_markdown`, which strips YAML front matter
  // off the front of what it is handed. For a fragment that is a position
  // error: appending `---\nbody\n---\ntail` had `body` lifted out as YAML and
  // dropped on `tmp_root` (thrown away below), so the caller silently got only
  // `tail`. A leading `---` in an appended chunk is a thematic break — that is
  // what the format says and what the caller meant.
  let mut parsed = match request.mode {
    MarkdownUpdateMode::ReplaceAll => import_markdown(&request.markdown, &tmp_root),
    _ => import_markdown_fragment(&request.markdown, &tmp_root),
  };
  rewire_blob_hrefs(&mut parsed.blocks, workspace_id);
  let has_content = parsed
    .blocks
    .iter()
    .find(|b| b.id == tmp_root)
    .is_some_and(|r| !r.children.is_empty());

  let mut ops = Vec::new();
  // Where the new content grafts under the root: append (None), replace_all
  // (None, after wiping), or insert_at (right after the anchor).
  let start_index = match request.mode {
    MarkdownUpdateMode::ReplaceAll => {
      if !has_content {
        return Err(
          "replace_all needs markdown content — refusing to wipe the document".to_string(),
        );
      }
      if let Some(root) = current.blocks.iter().find(|b| b.id == root_id) {
        for child in &root.children {
          ops.push(DocumentOperation::DeleteBlock {
            block_id: child.clone(),
          });
        }
      }
      // Front matter belongs to the DOCUMENT, not to any block, so grafting the
      // parsed children leaves it behind on `tmp_root` — where it used to be
      // thrown away. Exporting a page with properties and replace_all-ing it
      // straight back therefore lost them, silently: a round-trip the dialect
      // is supposed to hold (AGENTS.md). Carry it onto the real root.
      //
      // Only when the incoming markdown HAS front matter: a body-only
      // replace_all must not wipe properties the caller never mentioned.
      // And built from the root's CURRENT data, because UpdateBlock replaces
      // `data` wholesale rather than merging into it.
      if let Some(fm) = parsed
        .blocks
        .iter()
        .find(|b| b.id == tmp_root)
        .and_then(|b| b.data.get("front_matter"))
        .cloned()
      {
        let mut data = current
          .blocks
          .iter()
          .find(|b| b.id == root_id)
          .map(|b| b.data.clone())
          .unwrap_or(serde_json::Value::Null);
        if !data.is_object() {
          data = serde_json::Value::Object(serde_json::Map::new());
        }
        if let Some(map) = data.as_object_mut() {
          map.insert("front_matter".to_string(), fm);
        }
        ops.push(DocumentOperation::UpdateBlock {
          block_id: root_id.to_string(),
          kind: None,
          text: None,
          data: Some(data),
        });
      }
      None
    }
    MarkdownUpdateMode::Append => None,
    MarkdownUpdateMode::InsertAt => {
      let raw_anchor = request
        .anchor
        .as_deref()
        .ok_or("insert_at requires an `anchor` block id")?;
      let anchor =
        super::section_ops::resolve_anchor_in_doc(current, raw_anchor, "insert_at", false)?;
      let root = current
        .blocks
        .iter()
        .find(|b| b.id == root_id)
        .ok_or("document has no root block")?;
      let pos = root
        .children
        .iter()
        .position(|c| c == &anchor)
        .ok_or_else(|| format!("anchor {anchor:?} is not a top-level block"))?;
      Some(pos + 1)
    }
    MarkdownUpdateMode::FindReplace
    | MarkdownUpdateMode::Delete
    | MarkdownUpdateMode::ReplaceSection
    | MarkdownUpdateMode::DeleteSection
    | MarkdownUpdateMode::ReplaceBlock
    | MarkdownUpdateMode::SetProperties => {
      unreachable!("handled above")
    }
  };

  let by_id: std::collections::HashMap<&str, &mica_md::Block> =
    parsed.blocks.iter().map(|b| (b.id.as_str(), b)).collect();
  graft_ops(&tmp_root, root_id, start_index, &by_id, &mut ops);
  Ok(ops)
}

/// Emit InsertBlock ops for every child of [parsed_parent], re-parenting them
/// under [op_parent] (children stripped; re-linked by insertion order). Top-level
/// blocks land at [start_index] (incrementing) so `insert_at` positions after an
/// anchor; `None` appends. Descendants recurse appended under the real block id.
pub(super) fn graft_ops(
  parsed_parent: &str,
  op_parent: &str,
  start_index: Option<usize>,
  by_id: &std::collections::HashMap<&str, &mica_md::Block>,
  ops: &mut Vec<DocumentOperation>,
) {
  let Some(parent) = by_id.get(parsed_parent) else {
    return;
  };
  let mut index = start_index;
  for child_id in &parent.children {
    let Some(child) = by_id.get(child_id.as_str()) else {
      continue;
    };
    let mut block = (*child).clone();
    block.children = Vec::new();
    ops.push(DocumentOperation::InsertBlock {
      block,
      parent_id: op_parent.to_string(),
      index,
    });
    graft_ops(&child.id, &child.id, None, by_id, ops);
    index = index.map(|i| i + 1);
  }
}

#[cfg(test)]
mod markdown_update_tests {
  use super::*;

  /// A one-paragraph document to write into.
  fn current_doc() -> mica_md::DocumentSnapshotPayload {
    mica_md::DocumentSnapshotPayload {
      schema_version: 1,
      root_block_id: "root".to_string(),
      blocks: vec![
        mica_md::Block {
          id: "root".to_string(),
          kind: "paragraph".to_string(),
          text: String::new(),
          data: serde_json::json!({"front_matter": "title: Kept"}),
          children: vec!["p1".to_string()],
        },
        mica_md::Block {
          id: "p1".to_string(),
          kind: "paragraph".to_string(),
          text: "existing".to_string(),
          data: serde_json::Value::Null,
          children: Vec::new(),
        },
      ],
    }
  }

  fn request(mode: MarkdownUpdateMode, markdown: &str) -> UpdateMarkdownRequest {
    UpdateMarkdownRequest {
      mode,
      markdown: markdown.to_string(),
      anchor: None,
      find: None,
      replace: None,
      replacement_format: default_replacement_format(),
      unique: false,
      expected_seq: None,
      keep_heading: None,
      properties: None,
      dry_run: false,
      ack: None,
    }
  }

  /// Every text an InsertBlock op carries, in order.
  fn inserted_texts(ops: &[DocumentOperation]) -> Vec<String> {
    ops
      .iter()
      .filter_map(|op| match op {
        DocumentOperation::InsertBlock { block, .. } if !block.text.is_empty() => {
          Some(block.text.clone())
        }
        _ => None,
      })
      .collect()
  }

  /// Appending content that OPENS with `---` used to lose everything up to the
  /// closing fence: the fragment was parsed as a whole document, so the parser
  /// read that as YAML front matter and stashed it on a throwaway root. The
  /// caller got the tail and no error. Reported 2026-08-07 from an MCP write.
  #[test]
  fn append_does_not_swallow_content_between_dashes() {
    let ops = markdown_update_ops(
      &current_doc(),
      &request(MarkdownUpdateMode::Append, "---\nbody\n---\ntail"),
      Uuid::new_v4(),
    )
    .expect("append should build ops");

    assert_eq!(
      inserted_texts(&ops),
      vec!["body", "tail"],
      "the body between the fences must reach the document"
    );
  }

  /// Same position error, same fix, other grafting mode.
  #[test]
  fn insert_at_does_not_swallow_content_between_dashes() {
    let mut req = request(MarkdownUpdateMode::InsertAt, "---\nbody\n---\ntail");
    req.anchor = Some("p1".to_string());
    let ops = markdown_update_ops(&current_doc(), &req, Uuid::new_v4())
      .expect("insert_at should build ops");
    assert_eq!(inserted_texts(&ops), vec!["body", "tail"]);
  }

  /// `replace_all` IS the whole document, so it keeps reading front matter —
  /// and now carries it onto the real root instead of dropping it with the
  /// temporary one. Without this, export → replace_all → export lost the page's
  /// properties silently.
  #[test]
  fn replace_all_carries_front_matter_onto_the_root() {
    let ops = markdown_update_ops(
      &current_doc(),
      &request(MarkdownUpdateMode::ReplaceAll, "---\ntitle: New\n---\nbody"),
      Uuid::new_v4(),
    )
    .expect("replace_all should build ops");

    let fm = ops
      .iter()
      .find_map(|op| match op {
        DocumentOperation::UpdateBlock {
          block_id,
          data: Some(data),
          ..
        } if block_id == "root" => data.get("front_matter").and_then(|v| v.as_str()),
        _ => None,
      })
      .expect("replace_all must write the front matter to the root");
    assert_eq!(fm, "title: New");
    assert_eq!(inserted_texts(&ops), vec!["body"]);
  }

  /// A body-only `replace_all` must not wipe properties the caller never
  /// mentioned — "replace the text" is not "delete my metadata".
  #[test]
  fn replace_all_without_front_matter_leaves_existing_properties_alone() {
    let ops = markdown_update_ops(
      &current_doc(),
      &request(MarkdownUpdateMode::ReplaceAll, "just body"),
      Uuid::new_v4(),
    )
    .expect("replace_all should build ops");

    assert!(
      !ops.iter().any(|op| matches!(
        op,
        DocumentOperation::UpdateBlock { block_id, .. } if block_id == "root"
      )),
      "no root update means the existing front matter survives untouched"
    );
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn outline_lists_headings_and_block_ids_in_document_order() {
    use mica_md::{Block, DocumentSnapshotPayload};
    let blk = |id: &str, kind: &str, text: &str, data: serde_json::Value, kids: Vec<&str>| Block {
      id: id.into(),
      kind: kind.into(),
      text: text.into(),
      data,
      children: kids.into_iter().map(String::from).collect(),
    };
    let payload = DocumentSnapshotPayload {
      schema_version: 1,
      root_block_id: "root".into(),
      blocks: vec![
        blk(
          "root",
          "page",
          "",
          serde_json::Value::Null,
          vec!["h1", "p", "h2"],
        ),
        blk(
          "h1",
          "heading",
          "Intro",
          serde_json::json!({"level": 1}),
          vec![],
        ),
        blk("p", "paragraph", "body", serde_json::Value::Null, vec![]),
        blk(
          "h2",
          "heading",
          "Details",
          serde_json::json!({"level": 2}),
          vec![],
        ),
      ],
    };
    let out = outline_from_payload(&payload, 7);
    assert_eq!(out.seq, 7);
    assert_eq!(out.block_ids, ["h1", "p", "h2"]);
    assert_eq!(
      out
        .headings
        .iter()
        .map(|h| (h.level, h.text.as_str()))
        .collect::<Vec<_>>(),
      [(1, "Intro"), (2, "Details")],
    );
  }

  fn doc_with_children(kids: &[&str]) -> mica_md::DocumentSnapshotPayload {
    use mica_md::{Block, DocumentSnapshotPayload};
    let mut blocks = vec![Block {
      id: "root".into(),
      kind: "page".into(),
      text: "".into(),
      data: serde_json::Value::Null,
      children: kids.iter().map(|s| s.to_string()).collect(),
    }];
    for k in kids {
      blocks.push(Block {
        id: (*k).into(),
        kind: "paragraph".into(),
        text: "existing".into(),
        data: serde_json::Value::Null,
        children: vec![],
      });
    }
    DocumentSnapshotPayload {
      schema_version: 1,
      root_block_id: "root".into(),
      blocks,
    }
  }

  fn upd(mode: MarkdownUpdateMode, markdown: &str) -> UpdateMarkdownRequest {
    UpdateMarkdownRequest {
      mode,
      markdown: markdown.into(),
      anchor: None,
      find: None,
      replace: None,
      replacement_format: default_replacement_format(),
      unique: false,
      expected_seq: None,
      keep_heading: None,
      properties: None,
      dry_run: false,
      ack: None,
    }
  }

  #[test]
  fn markdown_update_append_grafts_under_root_without_deletes() {
    use mica_app_core::documents::DocumentOperation;
    let current = doc_with_children(&["old"]);
    let ops = markdown_update_ops(
      &current,
      &upd(MarkdownUpdateMode::Append, "# Title\n\nhello"),
      Uuid::new_v4(),
    )
    .unwrap();
    assert!(
      ops
        .iter()
        .all(|o| !matches!(o, DocumentOperation::DeleteBlock { .. })),
      "append never deletes",
    );
    let top_inserts = ops
      .iter()
      .filter(
        |o| matches!(o, DocumentOperation::InsertBlock { parent_id, .. } if parent_id == "root"),
      )
      .count();
    assert!(
      top_inserts >= 2,
      "heading + paragraph grafted under the existing root"
    );
    assert!(
      ops.iter().all(|o| match o {
        DocumentOperation::InsertBlock { block, .. } => block.children.is_empty(),
        _ => true,
      }),
      "inserted blocks have children stripped (re-linked via parent_id)",
    );
  }

  #[test]
  fn markdown_update_replace_all_deletes_existing_top_level_first() {
    use mica_app_core::documents::DocumentOperation;
    let current = doc_with_children(&["a", "b"]);
    let ops = markdown_update_ops(
      &current,
      &upd(MarkdownUpdateMode::ReplaceAll, "fresh body"),
      Uuid::new_v4(),
    )
    .unwrap();
    let deletes: Vec<&str> = ops
      .iter()
      .filter_map(|o| match o {
        DocumentOperation::DeleteBlock { block_id } => Some(block_id.as_str()),
        _ => None,
      })
      .collect();
    assert_eq!(
      deletes,
      ["a", "b"],
      "existing top-level children deleted first"
    );
    assert!(
      ops
        .iter()
        .any(|o| matches!(o, DocumentOperation::InsertBlock { .. })),
      "then the new markdown is grafted in",
    );
  }

  #[test]
  fn markdown_update_insert_at_positions_after_the_anchor() {
    use mica_app_core::documents::DocumentOperation;
    let current = doc_with_children(&["a", "b", "c"]);
    let mut request = upd(MarkdownUpdateMode::InsertAt, "inserted");
    request.anchor = Some("a".into());
    let ops = markdown_update_ops(&current, &request, Uuid::new_v4()).unwrap();
    // The (single) new top-level paragraph lands at index 1 — right after "a".
    let top = ops
      .iter()
      .find(
        |o| matches!(o, DocumentOperation::InsertBlock { parent_id, .. } if parent_id == "root"),
      )
      .expect("a top-level insert");
    match top {
      DocumentOperation::InsertBlock { index, .. } => assert_eq!(*index, Some(1)),
      _ => unreachable!(),
    }
  }

  #[test]
  fn markdown_update_insert_at_unknown_anchor_errors() {
    let current = doc_with_children(&["a"]);
    let mut request = upd(MarkdownUpdateMode::InsertAt, "x");
    request.anchor = Some("ghost".into());
    assert!(markdown_update_ops(&current, &request, Uuid::new_v4()).is_err());
  }

  #[test]
  fn markdown_update_delete_removes_exactly_the_anchored_block() {
    use mica_app_core::documents::DocumentOperation;
    let current = doc_with_children(&["a", "b"]);
    let mut request = upd(MarkdownUpdateMode::Delete, "");
    request.anchor = Some("b".into());
    let ops = markdown_update_ops(&current, &request, Uuid::new_v4()).unwrap();
    assert_eq!(
      ops,
      [DocumentOperation::DeleteBlock {
        block_id: "b".into()
      }],
      "one targeted op — deleting a block must not rewrite the page around it"
    );
  }

  #[test]
  fn markdown_update_delete_refuses_the_root_and_unknown_anchors() {
    let current = doc_with_children(&["a"]);

    // Deleting the root would empty the document through a call that reads as
    // "remove one block". `delete_block` also refuses, but by the time the op
    // reaches it the caller has already been told the request was accepted.
    let mut root = upd(MarkdownUpdateMode::Delete, "");
    root.anchor = Some("root".into());
    assert!(markdown_update_ops(&current, &root, Uuid::new_v4()).is_err());

    // A stale block id is the normal failure here — an outline read minutes ago,
    // the block since removed. It must say so, not delete something else.
    let mut gone = upd(MarkdownUpdateMode::Delete, "");
    gone.anchor = Some("vanished".into());
    let err = markdown_update_ops(&current, &gone, Uuid::new_v4()).unwrap_err();
    assert!(
      err.contains("vanished"),
      "the error names the anchor: {err}"
    );

    // No anchor at all must not be read as "delete nothing, succeed".
    let bare = upd(MarkdownUpdateMode::Delete, "");
    assert!(markdown_update_ops(&current, &bare, Uuid::new_v4()).is_err());
  }

  #[test]
  fn markdown_update_find_replace_updates_matching_blocks() {
    use mica_app_core::documents::DocumentOperation;
    let current = doc_with_children(&["a", "b"]); // both blocks' text == "existing"
    let request = UpdateMarkdownRequest {
      mode: MarkdownUpdateMode::FindReplace,
      markdown: String::new(),
      anchor: None,
      find: Some("existing".into()),
      replace: Some("updated".into()),
      replacement_format: default_replacement_format(),
      unique: false,
      expected_seq: None,
      keep_heading: None,
      properties: None,
      dry_run: false,
      ack: None,
    };
    let ops = markdown_update_ops(&current, &request, Uuid::new_v4()).unwrap();
    let updated: Vec<(&str, &str)> = ops
      .iter()
      .filter_map(|o| match o {
        DocumentOperation::UpdateBlock {
          block_id,
          text: Some(t),
          ..
        } => Some((block_id.as_str(), t.as_str())),
        _ => None,
      })
      .collect();
    assert_eq!(updated, [("a", "updated"), ("b", "updated")]);
    // No matches → an error, not a silent no-op.
    let mut miss = request;
    miss.find = Some("nope".into());
    assert!(markdown_update_ops(&current, &miss, Uuid::new_v4()).is_err());
  }

  #[test]
  fn markdown_update_find_replace_preserves_formatted_blocks() {
    use mica_md::{Block, DocumentSnapshotPayload};
    // Removing the prefix must shift the link's UTF-16 range with its text.
    let payload = DocumentSnapshotPayload {
      schema_version: 1,
      root_block_id: "root".into(),
      blocks: vec![
        Block {
          id: "root".into(),
          kind: "page".into(),
          text: "".into(),
          data: serde_json::Value::Null,
          children: vec!["p".into()],
        },
        Block {
          id: "p".into(),
          kind: "paragraph".into(),
          text: "see docs now".into(),
          data: serde_json::json!({"marks": [{"type": "link", "start": 4, "end": 8}]}),
          children: vec![],
        },
      ],
    };
    let request = UpdateMarkdownRequest {
      mode: MarkdownUpdateMode::FindReplace,
      markdown: String::new(),
      anchor: None,
      find: Some("see ".into()),
      replace: Some(String::new()),
      replacement_format: default_replacement_format(),
      unique: false,
      expected_seq: None,
      keep_heading: None,
      properties: None,
      dry_run: false,
      ack: None,
    };
    let ops = markdown_update_ops(&payload, &request, Uuid::new_v4()).unwrap();
    let updated = mica_app_core::documents::apply_operations(payload, &ops).unwrap();
    let block = updated.blocks.iter().find(|b| b.id == "p").unwrap();
    assert_eq!(block.text, "docs now");
    assert_eq!(block.data["marks"][0]["start"], 0);
    assert_eq!(block.data["marks"][0]["end"], 4);
  }

  #[test]
  fn markdown_update_replace_all_empty_refuses_to_wipe() {
    let current = doc_with_children(&["a", "b"]);
    let err = markdown_update_ops(
      &current,
      &upd(MarkdownUpdateMode::ReplaceAll, "  \n "),
      Uuid::new_v4(),
    )
    .unwrap_err();
    assert!(
      err.contains("wipe") || err.contains("content"),
      "empty replace_all must not wipe the doc, got: {err}",
    );
  }

  // ── Gold-file contract test (#85) ──────────────────────────────────────────
  //
  // `contracts/batch_read.json` is decoded by the cli (raw `["documents"]`
  // navigation) and the mcp suite (its batch-read result rows). Per item,
  // exactly one of `markdown` / `error` is present — never both, never neither.

  #[test]
  fn import_markdown_request_icon_defaults_to_none_and_accepts_emoji() {
    let without_icon: ImportMarkdownRequest = serde_json::from_value(serde_json::json!({
      "name": "Clipped Page",
      "markdown": "hello"
    }))
    .unwrap();
    assert_eq!(without_icon.icon, None);

    let with_icon: ImportMarkdownRequest = serde_json::from_value(serde_json::json!({
      "name": "Clipped Page",
      "markdown": "hello",
      "icon": "🔖"
    }))
    .unwrap();
    assert_eq!(with_icon.icon.as_deref(), Some("🔖"));
  }

  #[test]
  fn gold_batch_read_response() {
    crate::routes::contract_gold::check(
      "batch_read",
      &serde_json::json!(BatchReadResponse {
        documents: vec![
          BatchReadItem {
            document_id: Uuid::parse_str("66666666-6666-4666-8666-666666666666").unwrap(),
            markdown: Some("# First\n\nbody".to_string()),
            outline: None,
            error: None,
          },
          BatchReadItem {
            document_id: Uuid::parse_str("77777777-7777-4777-8777-777777777777").unwrap(),
            markdown: None,
            outline: None,
            error: Some("not found".to_string()),
          },
        ],
      }),
    );
  }
}
