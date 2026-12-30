//! Section-level / block-level editing, atomic batch edits, front-matter
//! properties updates, dry-run derivation, and slim write acknowledgements.
//!
//! Kept in a dedicated module alongside `crud.rs` so the pure operation
//! derivation logic stays small, readable, and testable without a database.

use std::collections::HashMap;
use std::sync::Mutex;

use axum::{
  Json,
  extract::{Path, State},
  http::HeaderMap,
};
use mica_app_core::{
  AppState,
  documents::{DocumentOperation, apply_operations},
  store,
};
use mica_infra::{ApiError, ApiResult};
use mica_md::{
  Block, DocumentSnapshotPayload,
  compat::import_markdown_fragment,
  properties::{PropertyValue, parse_properties, remove_property, upsert_property},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::crud::{MarkdownUpdateMode, UpdateMarkdownRequest, graft_ops, markdown_update_ops};
use super::export::rewire_blob_hrefs;
use super::{ensure_document_in_workspace, ensure_workspace_editor, reject_mangled_latex};
use crate::routes::auth::user_id_from_headers;
use crate::routes::ws;

/// Maximum operations accepted in a single atomic batch edit request.
pub(crate) const MAX_BATCH_EDITS: usize = 200;

/// Resolve an `anchor` against the current document inside the write lock.
///
/// - Direct `block_...` id (or any exact existing block id) passes through.
/// - Otherwise treated as a case-insensitive substring match against top-level
///   heading blocks.
/// - When `strict` is true (`delete`, `replace_section`, `delete_section`),
///   more than one matching heading is refused with a list of candidates so
///   destructive edits can never hit the wrong section silently.
pub(super) fn resolve_anchor_in_doc(
  current: &DocumentSnapshotPayload,
  anchor: &str,
  mode_name: &str,
  strict: bool,
) -> Result<String, String> {
  if anchor.is_empty() {
    return Err(format!("{mode_name} requires a non-empty `anchor`"));
  }
  // Exact block id match first (never confuse a real block id with heading text).
  if anchor.starts_with("block_") || current.blocks.iter().any(|b| b.id == anchor) {
    return Ok(anchor.to_string());
  }

  let by_id: HashMap<&str, &Block> = current.blocks.iter().map(|b| (b.id.as_str(), b)).collect();
  let Some(root) = by_id.get(current.root_block_id.as_str()) else {
    return Err("document has no root block".to_string());
  };

  let needle = anchor.to_lowercase();
  let hits: Vec<(&str, &str)> = root
    .children
    .iter()
    .filter_map(|id| by_id.get(id.as_str()).copied())
    .filter(|b| b.kind == "heading" && b.text.to_lowercase().contains(&needle))
    .map(|b| (b.text.as_str(), b.id.as_str()))
    .collect();

  if strict && hits.len() > 1 {
    let listed = hits
      .iter()
      .map(|(text, id)| format!("{text:?} ({id})"))
      .collect::<Vec<_>>()
      .join(", ");
    return Err(format!(
      "{mode_name}: {anchor:?} matches {} headings — {listed}. Pass the block id of \
       the one you mean.",
      hits.len()
    ));
  }

  match hits.first() {
    Some((_, block_id)) => Ok((*block_id).to_string()),
    None => Err(format!(
      "{mode_name}: no heading contains {anchor:?}; pass a block id from \
       mica_get_outline, or the exact text of a heading."
    )),
  }
}

/// Compute the half-open index span `[start, end)` in `root.children` covered by
/// the heading block `heading_block_id` (Mica's flat block model: headings and
/// body blocks are siblings under `root.children`).
///
/// The span runs from the heading itself up to (exclusive of) the next heading
/// with `level <= target_level`, or the end of `root.children`.
pub(super) fn section_span(
  current: &DocumentSnapshotPayload,
  heading_block_id: &str,
) -> Result<(usize, usize), String> {
  let by_id: HashMap<&str, &Block> = current.blocks.iter().map(|b| (b.id.as_str(), b)).collect();
  let root = by_id
    .get(current.root_block_id.as_str())
    .ok_or("document has no root block")?;
  let start = root
    .children
    .iter()
    .position(|id| id == heading_block_id)
    .ok_or_else(|| format!("anchor {heading_block_id:?} is not a top-level block"))?;
  let heading = by_id
    .get(heading_block_id)
    .ok_or_else(|| format!("no block {heading_block_id:?} in this document"))?;
  if heading.kind != "heading" {
    return Err(format!(
      "anchor {heading_block_id:?} is a {:?} block, not a heading; pass a heading block id or heading text",
      heading.kind
    ));
  }
  let target_level = heading_level(heading);
  let mut end = root.children.len();
  for (idx, child_id) in root.children.iter().enumerate().skip(start + 1) {
    if let Some(child) = by_id.get(child_id.as_str())
      && child.kind == "heading"
      && heading_level(child) <= target_level
    {
      end = idx;
      break;
    }
  }
  Ok((start, end))
}

/// Count blocks and visible characters inside a section span `[start, end)`.
pub(super) fn section_stats(
  by_id: &HashMap<&str, &Block>,
  root_children: &[String],
  start: usize,
  end: usize,
) -> (usize, usize) {
  let slice = root_children.get(start..end).unwrap_or(&[]);
  let block_count = slice.len();
  let char_count: usize = slice
    .iter()
    .filter_map(|id| by_id.get(id.as_str()))
    .map(|b| b.text.chars().count())
    .sum();
  (block_count, char_count)
}

pub(super) fn heading_level(block: &Block) -> i64 {
  block
    .data
    .get("level")
    .and_then(|v| v.as_i64())
    .unwrap_or(1)
}

/// Derive ops for `replace_section`: replace a heading's body (or the heading
/// plus its body when `keep_heading == Some(false)`) atomically in place.
pub(super) fn replace_section_ops(
  current: &DocumentSnapshotPayload,
  request: &UpdateMarkdownRequest,
  workspace_id: Uuid,
) -> Result<Vec<DocumentOperation>, String> {
  let raw_anchor = request
    .anchor
    .as_deref()
    .filter(|s| !s.is_empty())
    .ok_or("replace_section requires an `anchor` (heading block id or heading text)")?;
  let heading_id = resolve_anchor_in_doc(current, raw_anchor, "replace_section", true)?;
  let (start, end) = section_span(current, &heading_id)?;
  let keep_heading = request.keep_heading.unwrap_or(true);

  let tmp_root = format!("block_{}", Uuid::new_v4().simple());
  let mut parsed = import_markdown_fragment(&request.markdown, &tmp_root);
  rewire_blob_hrefs(&mut parsed.blocks, workspace_id);
  let has_content = parsed
    .blocks
    .iter()
    .find(|b| b.id == tmp_root)
    .is_some_and(|r| !r.children.is_empty());

  if !keep_heading && !has_content {
    return Err(
      "replace_section with keep_heading=false needs markdown content — use delete_section to remove a section"
        .to_string(),
    );
  }

  let root = current
    .blocks
    .iter()
    .find(|b| b.id == current.root_block_id)
    .ok_or("document has no root block")?;
  let delete_from = if keep_heading { start + 1 } else { start };
  let insert_at = delete_from;

  let mut ops = Vec::new();
  for child_id in &root.children[delete_from..end] {
    ops.push(DocumentOperation::DeleteBlock {
      block_id: child_id.clone(),
    });
  }
  let by_id: HashMap<&str, &Block> = parsed.blocks.iter().map(|b| (b.id.as_str(), b)).collect();
  graft_ops(
    &tmp_root,
    &current.root_block_id,
    Some(insert_at),
    &by_id,
    &mut ops,
  );
  if ops.is_empty() {
    return Err("replace_section produced no changes (section body is already empty)".to_string());
  }
  Ok(ops)
}

/// Derive ops for `delete_section`: remove a heading and every block belonging
/// to its section up to the next heading of the same or higher level.
pub(super) fn delete_section_ops(
  current: &DocumentSnapshotPayload,
  request: &UpdateMarkdownRequest,
) -> Result<Vec<DocumentOperation>, String> {
  let raw_anchor = request
    .anchor
    .as_deref()
    .filter(|s| !s.is_empty())
    .ok_or("delete_section requires an `anchor` (heading block id or heading text)")?;
  let heading_id = resolve_anchor_in_doc(current, raw_anchor, "delete_section", true)?;
  let (start, end) = section_span(current, &heading_id)?;
  let root = current
    .blocks
    .iter()
    .find(|b| b.id == current.root_block_id)
    .ok_or("document has no root block")?;

  let ops: Vec<DocumentOperation> = root.children[start..end]
    .iter()
    .map(|child_id| DocumentOperation::DeleteBlock {
      block_id: child_id.clone(),
    })
    .collect();
  Ok(ops)
}

/// Derive ops for `replace_block`: replace a single top-level block (such as a
/// table, code block, callout, or math block) at its exact position.
pub(super) fn replace_block_ops(
  current: &DocumentSnapshotPayload,
  request: &UpdateMarkdownRequest,
  workspace_id: Uuid,
) -> Result<Vec<DocumentOperation>, String> {
  let raw_anchor = request
    .anchor
    .as_deref()
    .filter(|s| !s.is_empty())
    .ok_or("replace_block requires an `anchor` block id")?;
  if raw_anchor == current.root_block_id {
    return Err("replace_block cannot replace the document root".to_string());
  }
  let root = current
    .blocks
    .iter()
    .find(|b| b.id == current.root_block_id)
    .ok_or("document has no root block")?;
  let pos = root
    .children
    .iter()
    .position(|c| c == raw_anchor)
    .ok_or_else(|| format!("anchor {raw_anchor:?} is not a top-level block"))?;

  let tmp_root = format!("block_{}", Uuid::new_v4().simple());
  let mut parsed = import_markdown_fragment(&request.markdown, &tmp_root);
  rewire_blob_hrefs(&mut parsed.blocks, workspace_id);
  let has_content = parsed
    .blocks
    .iter()
    .find(|b| b.id == tmp_root)
    .is_some_and(|r| !r.children.is_empty());
  if !has_content {
    return Err("replace_block needs markdown content — use delete to remove a block".to_string());
  }

  let mut ops = vec![DocumentOperation::DeleteBlock {
    block_id: raw_anchor.to_string(),
  }];
  let by_id: HashMap<&str, &Block> = parsed.blocks.iter().map(|b| (b.id.as_str(), b)).collect();
  graft_ops(
    &tmp_root,
    &current.root_block_id,
    Some(pos),
    &by_id,
    &mut ops,
  );
  Ok(ops)
}

/// Convert a JSON property value from MCP/REST into a typed `mica_md::properties::PropertyValue`.
fn json_to_property_value(key: &str, value: &Value) -> Result<PropertyValue, String> {
  match value {
    Value::Bool(b) => Ok(PropertyValue::Checkbox(*b)),
    Value::Number(n) => {
      let f = n
        .as_f64()
        .ok_or_else(|| format!("property {key:?}: number out of range"))?;
      Ok(PropertyValue::Number(f))
    }
    Value::String(s) => {
      if is_iso_date(s) {
        Ok(PropertyValue::Date(s.clone()))
      } else {
        Ok(PropertyValue::Text(s.clone()))
      }
    }
    Value::Array(items) => {
      let mut list = Vec::with_capacity(items.len());
      for item in items {
        match item {
          Value::String(s) => list.push(s.clone()),
          Value::Number(n) => list.push(n.to_string()),
          Value::Bool(b) => list.push(b.to_string()),
          _ => {
            return Err(format!(
              "property {key:?}: list elements must be strings, numbers, or booleans"
            ));
          }
        }
      }
      Ok(PropertyValue::List(list))
    }
    Value::Object(_) => Err(format!(
      "property {key:?}: nested objects are not supported; use string, number, boolean, date (YYYY-MM-DD), array, or null (to remove)"
    )),
    Value::Null => unreachable!("null handled as removal"),
  }
}

fn is_iso_date(s: &str) -> bool {
  let b = s.as_bytes();
  b.len() == 10
    && b[4] == b'-'
    && b[7] == b'-'
    && b[0..4].iter().all(u8::is_ascii_digit)
    && b[5..7].iter().all(u8::is_ascii_digit)
    && b[8..10].iter().all(u8::is_ascii_digit)
}

/// Derive an `UpdateBlock` op on the root block that surgically merges/deletes
/// YAML front-matter keys via `mica_md::properties`, leaving untouched keys and
/// body blocks byte-exact.
pub(super) fn set_properties_ops(
  current: &DocumentSnapshotPayload,
  properties: &Map<String, Value>,
) -> Result<Vec<DocumentOperation>, String> {
  if properties.is_empty() {
    return Err("set_properties requires at least one key in `properties`".to_string());
  }
  let root = current
    .blocks
    .iter()
    .find(|b| b.id == current.root_block_id)
    .ok_or("document has no root block")?;

  let mut fm = root
    .data
    .get("front_matter")
    .and_then(Value::as_str)
    .unwrap_or("")
    .to_string();

  for (raw_key, val) in properties {
    let key = raw_key.trim();
    if key.is_empty() || key.contains(':') || key.contains('\n') || key.contains('\r') {
      return Err(format!("invalid property key {raw_key:?}"));
    }
    if val.is_null() {
      fm = remove_property(&fm, key);
    } else {
      let typed = json_to_property_value(key, val)?;
      fm = upsert_property(&fm, key, &typed);
    }
  }

  let mut data = if root.data.is_object() {
    root.data.clone()
  } else {
    Value::Object(Map::new())
  };
  if let Some(map) = data.as_object_mut() {
    if fm.trim().is_empty() {
      map.remove("front_matter");
    } else {
      map.insert("front_matter".to_string(), Value::String(fm));
    }
  }

  Ok(vec![DocumentOperation::UpdateBlock {
    block_id: current.root_block_id.clone(),
    kind: None,
    text: None,
    data: Some(data),
  }])
}

/// Extract unique block IDs touched by a slice of operations in order.
pub(super) fn touched_block_ids(ops: &[DocumentOperation]) -> Vec<String> {
  let mut out = Vec::new();
  for op in ops {
    let id = match op {
      DocumentOperation::InsertBlock { block, .. } => block.id.as_str(),
      DocumentOperation::UpdateBlock { block_id, .. }
      | DocumentOperation::DeleteBlock { block_id }
      | DocumentOperation::MoveBlock { block_id, .. } => block_id.as_str(),
    };
    if !out.iter().any(|existing| existing == id) {
      out.push(id.to_string());
    }
  }
  out
}

/// Find the last top-level block ID in a snapshot payload.
pub(super) fn payload_last_block_id(payload: &DocumentSnapshotPayload) -> Option<String> {
  payload
    .blocks
    .iter()
    .find(|b| b.id == payload.root_block_id)
    .and_then(|r| r.children.last().cloned())
}

/// Count inserted / updated / deleted ops for compact write & dry-run summaries.
#[derive(Debug, Clone, Default, Serialize)]
pub struct OpCounts {
  pub inserted: usize,
  pub updated: usize,
  pub deleted: usize,
}

pub(super) fn count_ops(ops: &[DocumentOperation]) -> OpCounts {
  let mut counts = OpCounts::default();
  for op in ops {
    match op {
      DocumentOperation::InsertBlock { .. } => counts.inserted += 1,
      DocumentOperation::UpdateBlock { .. } => counts.updated += 1,
      DocumentOperation::DeleteBlock { .. } => counts.deleted += 1,
      DocumentOperation::MoveBlock { .. } => {}
    }
  }
  counts
}

/// Build the compact `?ack=slim` response for a single `PATCH /markdown` write.
pub(super) fn slim_single_ack(
  document_id: Uuid,
  seq: i64,
  snapshot_payload: &Value,
  ops: &[DocumentOperation],
) -> Value {
  let blocks = snapshot_payload
    .get("blocks")
    .and_then(Value::as_array)
    .map(Vec::len)
    .unwrap_or(0);
  let last_block_id = snapshot_payload
    .get("root_block_id")
    .and_then(Value::as_str)
    .and_then(|root_id| {
      snapshot_payload
        .get("blocks")
        .and_then(Value::as_array)?
        .iter()
        .find(|b| b.get("id").and_then(Value::as_str) == Some(root_id))
        .and_then(|r| r.get("children"))
        .and_then(Value::as_array)
        .and_then(|c| c.last())
        .and_then(Value::as_str)
    });
  let mut map = Map::new();
  map.insert("ok".to_string(), json!(true));
  map.insert("document_id".to_string(), json!(document_id));
  map.insert("seq".to_string(), json!(seq));
  map.insert("blocks".to_string(), json!(blocks));
  if let Some(last) = last_block_id {
    map.insert("last_block_id".to_string(), json!(last));
  }
  map.insert("block_ids".to_string(), json!(touched_block_ids(ops)));
  Value::Object(map)
}

/// Build a compact dry-run preview response (zero mutation).
pub(super) fn dry_run_single_response(
  document_id: Uuid,
  seq: i64,
  current: &DocumentSnapshotPayload,
  ops: &[DocumentOperation],
) -> Result<Value, String> {
  let next = apply_operations(current.clone(), ops).map_err(|e| e.to_string())?;
  let counts = count_ops(ops);
  let mut map = Map::new();
  map.insert("ok".to_string(), json!(true));
  map.insert("dry_run".to_string(), json!(true));
  map.insert("document_id".to_string(), json!(document_id));
  map.insert("seq".to_string(), json!(seq));
  map.insert("blocks".to_string(), json!(next.blocks.len()));
  if let Some(last) = payload_last_block_id(&next) {
    map.insert("last_block_id".to_string(), json!(last));
  }
  map.insert("block_ids".to_string(), json!(touched_block_ids(ops)));
  map.insert("summary".to_string(), json!(counts));
  Ok(Value::Object(map))
}

#[derive(Debug, Clone, Serialize)]
pub struct BatchStepEcho {
  pub mode: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub anchor: Option<String>,
  pub block_ids: Vec<String>,
  pub summary: OpCounts,
}

pub(super) struct DerivedBatch {
  pub operations: Vec<DocumentOperation>,
  pub steps: Vec<BatchStepEcho>,
  pub final_payload: DocumentSnapshotPayload,
}

#[derive(Debug, Clone)]
pub(super) struct BatchDeriveError {
  pub failed_index: usize,
  pub failed_mode: String,
  pub message: String,
}

impl std::fmt::Display for BatchDeriveError {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    write!(
      f,
      "atomic batch rolled back (0 applied); edit #{} ({}) failed: {}",
      self.failed_index, self.failed_mode, self.message
    )
  }
}

fn mode_str(mode: &MarkdownUpdateMode) -> &'static str {
  match mode {
    MarkdownUpdateMode::ReplaceAll => "replace_all",
    MarkdownUpdateMode::Append => "append",
    MarkdownUpdateMode::InsertAt => "insert_at",
    MarkdownUpdateMode::FindReplace => "find_replace",
    MarkdownUpdateMode::Delete => "delete",
    MarkdownUpdateMode::ReplaceSection => "replace_section",
    MarkdownUpdateMode::DeleteSection => "delete_section",
    MarkdownUpdateMode::ReplaceBlock => "replace_block",
    MarkdownUpdateMode::SetProperties => "set_properties",
  }
}

/// Derive and simulate a multi-op edit batch sequentially on an in-memory
/// working copy of the document. Any failure aborts the entire batch with zero
/// side effects; on success, `operations` can be committed in one transaction.
pub(super) fn derive_batch_ops(
  initial: &DocumentSnapshotPayload,
  edits: &[UpdateMarkdownRequest],
  workspace_id: Uuid,
) -> Result<DerivedBatch, BatchDeriveError> {
  let mut working = initial.clone();
  let mut all_ops = Vec::new();
  let mut steps = Vec::with_capacity(edits.len());

  for (idx, edit) in edits.iter().enumerate() {
    let m = mode_str(&edit.mode);
    let step_ops =
      markdown_update_ops(&working, edit, workspace_id).map_err(|msg| BatchDeriveError {
        failed_index: idx,
        failed_mode: m.to_string(),
        message: msg,
      })?;
    let ids = touched_block_ids(&step_ops);
    let summary = count_ops(&step_ops);
    working = apply_operations(working, &step_ops).map_err(|e| BatchDeriveError {
      failed_index: idx,
      failed_mode: m.to_string(),
      message: e.to_string(),
    })?;
    all_ops.extend(step_ops);
    steps.push(BatchStepEcho {
      mode: m.to_string(),
      anchor: edit.anchor.clone(),
      block_ids: ids,
      summary,
    });
  }

  Ok(DerivedBatch {
    operations: all_ops,
    steps,
    final_payload: working,
  })
}

#[derive(Debug, Deserialize)]
pub struct BatchEditsRequest {
  pub edits: Vec<UpdateMarkdownRequest>,
  #[serde(default)]
  pub expected_seq: Option<i64>,
  #[serde(default)]
  pub dry_run: bool,
}

/// `POST /api/workspaces/{workspace_id}/documents/{document_id}/edits`
///
/// Apply a batch of Markdown edits ATOMICALLY inside ONE document write lock,
/// ONE Postgres transaction, ONE `yrs` diff, and ONE WebSocket broadcast.
/// If any edit fails, the entire batch rolls back and zero edits land.
pub async fn apply_document_edits(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path((workspace_id, document_id)): Path<(Uuid, Uuid)>,
  Json(request): Json<BatchEditsRequest>,
) -> ApiResult<Json<Value>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_editor(&state.db, workspace_id, user_id).await?;
  ensure_document_in_workspace(&state.db, workspace_id, document_id).await?;

  if request.edits.is_empty() {
    return Err(ApiError::BadRequest(
      "edits is empty — pass at least one edit".to_string(),
    ));
  }
  if request.edits.len() > MAX_BATCH_EDITS {
    return Err(ApiError::BadRequest(format!(
      "at most {MAX_BATCH_EDITS} edits per atomic batch, got {}",
      request.edits.len()
    )));
  }

  for edit in &request.edits {
    reject_mangled_latex(&edit.markdown)?;
    if let Some(replace) = edit.replace.as_deref() {
      reject_mangled_latex(replace)?;
    }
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
    let derived = derive_batch_ops(&payload, &request.edits, workspace_id)
      .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    let total_summary = count_ops(&derived.operations);
    let mut ack = Map::new();
    ack.insert("ok".to_string(), json!(true));
    ack.insert("dry_run".to_string(), json!(true));
    ack.insert("atomic".to_string(), json!(true));
    ack.insert("document_id".to_string(), json!(document_id));
    ack.insert("seq".to_string(), json!(seq));
    ack.insert("applied".to_string(), json!(derived.steps.len()));
    ack.insert(
      "blocks".to_string(),
      json!(derived.final_payload.blocks.len()),
    );
    if let Some(last) = payload_last_block_id(&derived.final_payload) {
      ack.insert("last_block_id".to_string(), json!(last));
    }
    ack.insert("summary".to_string(), json!(total_summary));
    ack.insert("edits".to_string(), json!(derived.steps));
    return Ok(Json(Value::Object(ack)));
  }

  struct CapturedBatch {
    steps: Vec<BatchStepEcho>,
    blocks: usize,
    last_block_id: Option<String>,
    summary: OpCounts,
  }
  let captured: Mutex<Option<CapturedBatch>> = Mutex::new(None);
  let applied = store::apply_derived_operations(
    &state.db,
    workspace_id,
    document_id,
    user_id,
    request.expected_seq,
    &state.config.sync_tuning,
    |payload| {
      let derived =
        derive_batch_ops(payload, &request.edits, workspace_id).map_err(|e| e.to_string())?;
      let summary = count_ops(&derived.operations);
      let blocks = derived.final_payload.blocks.len();
      let last_block_id = payload_last_block_id(&derived.final_payload);
      if let Ok(mut slot) = captured.lock() {
        *slot = Some(CapturedBatch {
          steps: derived.steps,
          blocks,
          last_block_id,
          summary,
        });
      }
      Ok(derived.operations)
    },
  )
  .await?;
  ws::broadcast_applied_update(&state.hub, &applied, Uuid::nil(), None);

  let CapturedBatch {
    steps,
    blocks,
    last_block_id,
    summary,
  } = captured
    .into_inner()
    .ok()
    .flatten()
    .unwrap_or(CapturedBatch {
      steps: Vec::new(),
      blocks: 0,
      last_block_id: None,
      summary: OpCounts::default(),
    });

  let mut ack = Map::new();
  ack.insert("ok".to_string(), json!(true));
  ack.insert("atomic".to_string(), json!(true));
  ack.insert("document_id".to_string(), json!(applied.document.id));
  ack.insert("seq".to_string(), json!(applied.update.seq));
  ack.insert("applied".to_string(), json!(steps.len()));
  ack.insert("blocks".to_string(), json!(blocks));
  if let Some(last) = last_block_id {
    ack.insert("last_block_id".to_string(), json!(last));
  }
  ack.insert("summary".to_string(), json!(summary));
  ack.insert("edits".to_string(), json!(steps));
  let mut ack = Value::Object(ack);
  super::crud::add_unresolved_links(&state.db, workspace_id, document_id, &mut ack).await?;
  Ok(Json(ack))
}

#[derive(Debug, Deserialize)]
pub struct UpdatePropertiesRequest {
  pub properties: Map<String, Value>,
  #[serde(default)]
  pub expected_seq: Option<i64>,
  #[serde(default)]
  pub dry_run: bool,
}

/// `PATCH /api/workspaces/{workspace_id}/documents/{document_id}/properties`
///
/// Surgically upsert or remove YAML front-matter properties on a document's
/// root block without rewriting or disturbing any body blocks.
pub async fn update_document_properties(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path((workspace_id, document_id)): Path<(Uuid, Uuid)>,
  Json(request): Json<UpdatePropertiesRequest>,
) -> ApiResult<Json<Value>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_editor(&state.db, workspace_id, user_id).await?;
  ensure_document_in_workspace(&state.db, workspace_id, document_id).await?;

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
    let ops = set_properties_ops(&payload, &request.properties).map_err(ApiError::BadRequest)?;
    let next = apply_operations(payload, &ops).map_err(|e| ApiError::BadRequest(e.to_string()))?;
    let parsed = extract_properties_json(&next);
    return Ok(Json(json!({
      "ok": true,
      "dry_run": true,
      "document_id": document_id,
      "seq": seq,
      "properties": parsed,
    })));
  }

  let applied = store::apply_derived_operations(
    &state.db,
    workspace_id,
    document_id,
    user_id,
    request.expected_seq,
    &state.config.sync_tuning,
    |payload| set_properties_ops(payload, &request.properties),
  )
  .await?;
  ws::broadcast_applied_update(&state.hub, &applied, Uuid::nil(), None);

  let next_fm = applied
    .snapshot
    .payload
    .pointer("/blocks")
    .and_then(Value::as_array)
    .and_then(|blocks| {
      let root_id = applied.document.root_block_id.as_str();
      blocks
        .iter()
        .find(|b| b.get("id").and_then(Value::as_str) == Some(root_id))
        .and_then(|r| r.pointer("/data/front_matter"))
        .and_then(Value::as_str)
    })
    .unwrap_or("");
  let parsed = parse_properties(next_fm);

  Ok(Json(json!({
    "ok": true,
    "document_id": applied.document.id,
    "seq": applied.update.seq,
    "properties": parsed,
  })))
}

fn extract_properties_json(payload: &DocumentSnapshotPayload) -> Value {
  let fm = payload
    .blocks
    .iter()
    .find(|b| b.id == payload.root_block_id)
    .and_then(|r| r.data.get("front_matter"))
    .and_then(Value::as_str)
    .unwrap_or("");
  json!(parse_properties(fm))
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::routes::documents::crud::outline_from_payload;
  use mica_md::compat::{export_markdown, import_markdown};

  fn req(v: Value) -> UpdateMarkdownRequest {
    serde_json::from_value(v).expect("valid UpdateMarkdownRequest JSON")
  }

  fn sample_doc() -> DocumentSnapshotPayload {
    import_markdown(
      "---\ntitle: Spec\n# keep comment\ntags: [gpu]\n---\n# Intro\n\nOpening line.\n\n## Setup\n\nOld step 1.\n\n### Sub\n\nOld sub.\n\n## Usage\n\nKeep usage.\n",
      "root",
    )
  }

  #[test]
  fn replace_section_keeps_heading_and_replaces_nested_subsections() {
    let doc = sample_doc();
    let heading_id = outline_from_payload(&doc, 1)
      .headings
      .into_iter()
      .find(|h| h.text == "Setup")
      .unwrap()
      .block_id;
    let ops = markdown_update_ops(
      &doc,
      &req(json!({
        "mode": "replace_section",
        "anchor": "Setup",
        "markdown": "New step A.\n\nNew step B."
      })),
      Uuid::nil(),
    )
    .unwrap();
    let next = apply_operations(doc, &ops).unwrap();
    // Heading block id is preserved when keep_heading defaults to true.
    assert!(
      next.blocks.iter().any(|b| b.id == heading_id),
      "heading id must survive keep_heading=true"
    );
    let md = export_markdown(&next).unwrap();
    assert!(md.contains("Opening line."), "intro untouched: {md}");
    assert!(md.contains("## Setup"), "heading kept: {md}");
    assert!(
      md.contains("New step A.") && md.contains("New step B."),
      "new body: {md}"
    );
    assert!(
      !md.contains("Old step 1.") && !md.contains("Old sub."),
      "old section gone: {md}"
    );
    assert!(
      md.contains("## Usage") && md.contains("Keep usage."),
      "sibling kept: {md}"
    );
  }

  #[test]
  fn replace_section_keep_heading_false_replaces_heading_and_refuses_empty() {
    let doc = sample_doc();
    let err = markdown_update_ops(
      &doc,
      &req(json!({
        "mode": "replace_section",
        "anchor": "Setup",
        "keep_heading": false,
        "markdown": "   "
      })),
      Uuid::nil(),
    )
    .unwrap_err();
    assert!(err.contains("delete_section"), "guides caller: {err}");

    let ops = markdown_update_ops(
      &doc,
      &req(json!({
        "mode": "replace_section",
        "anchor": "Setup",
        "keep_heading": false,
        "markdown": "## Installation\n\nFresh install."
      })),
      Uuid::nil(),
    )
    .unwrap();
    let next = apply_operations(doc, &ops).unwrap();
    let md = export_markdown(&next).unwrap();
    assert!(!md.contains("## Setup"), "old heading replaced: {md}");
    assert!(
      md.contains("## Installation") && md.contains("Fresh install."),
      "{md}"
    );
    assert!(md.contains("## Usage"), "next section preserved: {md}");
  }

  #[test]
  fn delete_section_removes_heading_and_body_and_refuses_ambiguity() {
    let doc = sample_doc();
    let ops = markdown_update_ops(
      &doc,
      &req(json!({"mode": "delete_section", "anchor": "Setup"})),
      Uuid::nil(),
    )
    .unwrap();
    let next = apply_operations(doc, &ops).unwrap();
    let md = export_markdown(&next).unwrap();
    assert!(
      !md.contains("## Setup") && !md.contains("Old step") && !md.contains("### Sub"),
      "{md}"
    );
    assert!(md.contains("# Intro") && md.contains("## Usage"), "{md}");

    let dup = import_markdown("## Setup\n\na\n\n## Setup Linux\n\nb", "root");
    let err = markdown_update_ops(
      &dup,
      &req(json!({"mode": "delete_section", "anchor": "Setup"})),
      Uuid::nil(),
    )
    .unwrap_err();
    assert!(
      err.contains("matches 2 headings"),
      "must refuse ambiguity: {err}"
    );
  }

  #[test]
  fn replace_block_swaps_single_block_at_exact_position() {
    let doc = import_markdown("First.\n\n| A | B |\n| - | - |\n| 1 | 2 |\n\nLast.", "root");
    let outline = outline_from_payload(&doc, 1);
    let table_id = outline
      .blocks
      .iter()
      .find(|b| b.kind == "table")
      .unwrap()
      .block_id
      .clone();
    let ops = markdown_update_ops(
      &doc,
      &req(json!({
        "mode": "replace_block",
        "anchor": table_id,
        "markdown": "| A | B |\n| - | - |\n| 9 | 10 |"
      })),
      Uuid::nil(),
    )
    .unwrap();
    let next = apply_operations(doc, &ops).unwrap();
    let md = export_markdown(&next).unwrap();
    let i_first = md.find("First.").unwrap();
    let i_new = md.find("| 9 | 10 |").unwrap();
    let i_last = md.find("Last.").unwrap();
    assert!(
      i_first < i_new && i_new < i_last,
      "exact index preserved: {md}"
    );
    assert!(!md.contains("| 1 | 2 |"), "old table gone: {md}");
  }

  #[test]
  fn set_properties_merges_and_removes_surgically_preserving_comments_and_body() {
    let doc = sample_doc();
    let ops = markdown_update_ops(
      &doc,
      &req(json!({
        "mode": "set_properties",
        "properties": {
          "status": "done",
          "priority": 2,
          "draft": false,
          "due": "2026-12-31",
          "tags": ["gpu", "rdma"],
          "title": null
        }
      })),
      Uuid::nil(),
    )
    .unwrap();
    let next = apply_operations(doc, &ops).unwrap();
    let fm = next
      .blocks
      .iter()
      .find(|b| b.id == "root")
      .unwrap()
      .data
      .get("front_matter")
      .and_then(Value::as_str)
      .unwrap();
    assert!(fm.contains("# keep comment"), "comment preserved: {fm}");
    assert!(!fm.contains("title:"), "null removed key: {fm}");
    assert!(fm.contains("status: done"), "{fm}");
    assert!(fm.contains("due: 2026-12-31"), "{fm}");
    assert!(fm.contains("draft: false"), "{fm}");
    assert!(fm.contains("rdma"), "{fm}");
    let md = export_markdown(&next).unwrap();
    assert!(md.contains("Keep usage."), "body untouched: {md}");
  }

  #[test]
  fn derive_batch_ops_chains_state_and_rolls_back_on_mid_batch_error() {
    let doc = sample_doc();
    let edits = vec![
      req(json!({
        "mode": "replace_section",
        "anchor": "Setup",
        "markdown": "Install TOKEN-OLD now."
      })),
      req(json!({
        "mode": "find_replace",
        "find": "TOKEN-OLD",
        "replace": "TOKEN-NEW",
        "unique": true
      })),
      req(json!({
        "mode": "set_properties",
        "properties": {"reviewed": true}
      })),
    ];
    let derived = derive_batch_ops(&doc, &edits, Uuid::nil()).unwrap();
    assert_eq!(derived.steps.len(), 3);
    let applied = apply_operations(doc.clone(), &derived.operations).unwrap();
    let md = export_markdown(&applied).unwrap();
    assert!(
      md.contains("Install TOKEN-NEW now."),
      "edit #2 saw edit #1: {md}"
    );
    assert!(md.contains("reviewed: true"), "edit #3 landed: {md}");

    // Failing edit #2 must fail the whole batch derivation.
    let failing = vec![
      req(json!({"mode": "append", "markdown": "temp"})),
      req(json!({"mode": "find_replace", "find": "NON_EXISTENT", "replace": "x"})),
    ];
    let err = derive_batch_ops(&doc, &failing, Uuid::nil()).err().unwrap();
    assert_eq!(err.failed_index, 1);
    assert_eq!(err.failed_mode, "find_replace");
    assert!(err.to_string().contains("rolled back"));
  }

  #[test]
  fn outline_reports_section_block_and_char_counts() {
    let doc = sample_doc();
    let outline = outline_from_payload(&doc, 5);
    let setup = outline.headings.iter().find(|h| h.text == "Setup").unwrap();
    // ## Setup + Old step 1. + ### Sub + Old sub. = 4 blocks
    assert_eq!(setup.block_count, 4);
    assert!(setup.char_count > 10);
    let usage = outline.headings.iter().find(|h| h.text == "Usage").unwrap();
    // ## Usage + Keep usage. = 2 blocks
    assert_eq!(usage.block_count, 2);
  }
}
