//! The writing tools: create/import documents, edit ops, atomic batches,
//! front-matter properties, versions, and images (URL or local file).
use rmcp::{
  ErrorData as McpError,
  handler::server::wrapper::Parameters,
  model::{CallToolResult, Content},
  tool, tool_router,
};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::args::*;
use crate::markdown_windows::*;
use crate::results::*;
use crate::*;

const MAX_BATCH_CREATE_ITEMS: usize = 100;
const MAX_BATCH_EDITS: usize = 200;

fn split_path_segments(raw: &str) -> Vec<String> {
  raw
    .trim()
    .trim_matches('/')
    .split('/')
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_string)
    .collect()
}

fn validate_conflict_policy(policy: Option<&str>) -> Result<(), McpError> {
  match policy {
    None | Some("error") | Some("replace") | Some("append") => Ok(()),
    Some(other) => Err(McpError::invalid_params(
      format!("on_conflict must be \"error\", \"replace\", or \"append\"; got {other:?}"),
      None,
    )),
  }
}

#[tool_router(router = write_router, vis = "pub(crate)")]
impl MicaMcp {
  /// Resolve a workspace name (first path segment) via `/api/paths/resolve`
  /// when `workspace_id` was omitted on path-based create calls.
  async fn resolve_workspace_by_name(&self, ws_name: &str) -> Result<Uuid, McpError> {
    let resolved = self
      .get_with_query("/api/paths/resolve", &[("path", ws_name.to_string())])
      .await?;
    if resolved.get("found").and_then(Value::as_bool) == Some(true)
      && let Some(id_str) = resolved.get("workspace_id").and_then(Value::as_str)
      && let Ok(id) = id_str.parse::<Uuid>()
    {
      return Ok(id);
    }
    Err(McpError::invalid_params(
      format!("could not resolve workspace {ws_name:?}: {resolved}"),
      None,
    ))
  }

  #[tool(
    description = "Create a new page (optionally with Markdown body). Supports EITHER \
                       `workspace_id` + `name` (+ optional `parent_view_id`), OR a slash-separated \
                       `path` like `notes/infra/gpu/checklist` with `create_parents: true` \
                       (`mkdir -p` for missing folders) and `on_conflict` (`error` | `replace` | \
                       `append`) in ONE call.",
    annotations(read_only_hint = false)
  )]
  pub(crate) async fn mica_create_document(
    &self,
    Parameters(CreateDocArgs {
      workspace_id,
      name,
      markdown,
      parent_view_id,
      path,
      create_parents,
      on_conflict,
    }): Parameters<CreateDocArgs>,
  ) -> Result<CallToolResult, McpError> {
    writable!(self);
    if let Err(error) = validate_conflict_policy(on_conflict.as_deref()) {
      return Ok(tool_error(error));
    }
    if let Some(ref md) = markdown
      && let Err(error) = reject_mangled_latex(md)
    {
      return Ok(tool_error(error));
    }

    // Path / mkdir-p / upsert mode → server-side transactional batch-create (1 item).
    let use_path_flow = path.is_some() || create_parents || on_conflict.is_some();
    if use_path_flow {
      let (ws_id, parent_path, leaf_name) = match (workspace_id, path, name) {
        (Some(ws), Some(p), explicit_name) => {
          let segs = split_path_segments(&p);
          if let Some(n) = explicit_name {
            let parent = (!segs.is_empty()).then(|| segs.join("/"));
            (ws, parent, n)
          } else {
            let Some((last, parents)) = segs.split_last() else {
              return Ok(tool_error(McpError::invalid_params(
                "path must contain a page name".to_string(),
                None,
              )));
            };
            let parent = (!parents.is_empty()).then(|| parents.join("/"));
            (ws, parent, last.clone())
          }
        }
        (None, Some(p), explicit_name) => {
          let segs = split_path_segments(&p);
          if segs.is_empty() {
            return Ok(tool_error(McpError::invalid_params(
              "path must start with the workspace name (e.g. `notes/folder/page`)".to_string(),
              None,
            )));
          }
          let ws = match self.resolve_workspace_by_name(&segs[0]).await {
            Ok(ws) => ws,
            Err(error) => return Ok(tool_error(error)),
          };
          let rest = &segs[1..];
          if let Some(n) = explicit_name {
            let parent = (!rest.is_empty()).then(|| rest.join("/"));
            (ws, parent, n)
          } else {
            let Some((last, parents)) = rest.split_last() else {
              return Ok(tool_error(McpError::invalid_params(
                "path without workspace_id must include `workspace/page` (at least 2 segments)"
                  .to_string(),
                None,
              )));
            };
            let parent = (!parents.is_empty()).then(|| parents.join("/"));
            (ws, parent, last.clone())
          }
        }
        (Some(ws), None, Some(n)) => (ws, None, n),
        _ => {
          return Ok(tool_error(McpError::invalid_params(
            "provide either (`workspace_id` + `name`) or `path`".to_string(),
            None,
          )));
        }
      };

      let body = json!({
        "parent_view_id": parent_view_id,
        "parent_path": parent_path,
        "create_parents": create_parents,
        "on_conflict": on_conflict.as_deref().unwrap_or("error"),
        "items": [{
          "name": leaf_name,
          "markdown": markdown,
        }],
      });
      let reply = match self
        .post(
          &format!("/api/workspaces/{ws_id}/documents/batch-create"),
          body,
        )
        .await
      {
        Ok(value) => value,
        Err(error) => return Ok(tool_error(error)),
      };
      if let Some(first) = reply.pointer("/results/0").and_then(Value::as_object) {
        if let Some(doc_id) = first
          .get("document_id")
          .and_then(Value::as_str)
          .and_then(|s| s.parse::<Uuid>().ok())
        {
          let action = first.get("action").and_then(Value::as_str).unwrap_or("");
          if action == "appended" {
            self.cache_invalidate(doc_id);
          } else if let Some(md) = markdown.as_deref() {
            self.cache_put(doc_id, md);
          }
        }
        let mut ack = first.clone();
        ack.insert("ok".to_string(), json!(true));
        ack.insert("workspace_id".to_string(), json!(ws_id));
        if let Some(folders) = reply
          .get("created_folders")
          .and_then(Value::as_array)
          .filter(|a| !a.is_empty())
        {
          ack.insert("created_folders".to_string(), Value::Array(folders.clone()));
        }
        return tool_result(Ok(Value::Object(ack)));
      }
      return tool_result(Ok(reply));
    }

    // Traditional create flow (100% compatible with older API servers).
    let Some(workspace_id) = workspace_id else {
      return Ok(tool_error(McpError::invalid_params(
        "workspace_id is required when `path` is not provided".to_string(),
        None,
      )));
    };
    let Some(name) = name else {
      return Ok(tool_error(McpError::invalid_params(
        "name is required when `path` is not provided".to_string(),
        None,
      )));
    };

    // Markdown → the import endpoint (parses content server-side); empty →
    // the plain create endpoint.
    if let Some(markdown) = markdown {
      let body = json!({
          "name": name,
          "markdown": markdown,
          "parent_view_id": parent_view_id,
      });
      match self
        .post(
          &format!("/api/workspaces/{workspace_id}/documents/import/markdown"),
          body,
        )
        .await
      {
        Ok(value) => {
          if let Some(doc_id) = value
            .pointer("/document/id")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<Uuid>().ok())
          {
            self.cache_put(doc_id, &markdown);
          }
          write_ack(value)
        }
        Err(error) => Ok(tool_error(error)),
      }
    } else {
      let body = json!({ "name": name, "parent_view_id": parent_view_id });
      match self
        .post(&format!("/api/workspaces/{workspace_id}/documents"), body)
        .await
      {
        Ok(value) => write_ack(value),
        Err(error) => Ok(tool_error(error)),
      }
    }
  }

  #[tool(
    description = "Create MANY pages (1..=100) in ONE call instead of looping \
                       mica_create_document. Supports `parent_view_id`, `parent_path` (with \
                       `create_parents: true` for `mkdir -p`), per-item `sub_path`, and \
                       `on_conflict` (`error` | `replace` | `append`).",
    annotations(title = "Create documents (batch)", read_only_hint = false)
  )]
  pub(crate) async fn mica_create_documents(
    &self,
    Parameters(CreateDocumentsArgs {
      workspace_id,
      parent_view_id,
      parent_path,
      create_parents,
      on_conflict,
      items,
    }): Parameters<CreateDocumentsArgs>,
  ) -> Result<CallToolResult, McpError> {
    writable!(self);
    if items.is_empty() {
      return Ok(tool_error(McpError::invalid_params(
        "items is empty — pass at least one document to create".to_string(),
        None,
      )));
    }
    if items.len() > MAX_BATCH_CREATE_ITEMS {
      return Ok(tool_error(McpError::invalid_params(
        format!(
          "at most {MAX_BATCH_CREATE_ITEMS} items per batch-create, got {}",
          items.len()
        ),
        None,
      )));
    }
    if let Err(error) = validate_conflict_policy(on_conflict.as_deref()) {
      return Ok(tool_error(error));
    }
    for item in &items {
      if let Err(error) = validate_conflict_policy(item.on_conflict.as_deref()) {
        return Ok(tool_error(error));
      }
      if let Some(md) = item.markdown.as_deref()
        && let Err(error) = reject_mangled_latex(md)
      {
        return Ok(tool_error(error));
      }
    }

    let (ws_id, resolved_parent_path) = match (workspace_id, parent_path) {
      (Some(ws), p) => (ws, p),
      (None, Some(p)) => {
        let segs = split_path_segments(&p);
        if segs.is_empty() {
          return Ok(tool_error(McpError::invalid_params(
            "parent_path must start with the workspace name when workspace_id is omitted"
              .to_string(),
            None,
          )));
        }
        let ws = match self.resolve_workspace_by_name(&segs[0]).await {
          Ok(ws) => ws,
          Err(error) => return Ok(tool_error(error)),
        };
        let rest = &segs[1..];
        (ws, (!rest.is_empty()).then(|| rest.join("/")))
      }
      (None, None) => {
        return Ok(tool_error(McpError::invalid_params(
          "provide either `workspace_id` or `parent_path` starting with the workspace name"
            .to_string(),
          None,
        )));
      }
    };

    let markdown_by_idx: Vec<Option<String>> = items.iter().map(|i| i.markdown.clone()).collect();
    let payload_items: Vec<Value> = items
      .into_iter()
      .map(|item| {
        json!({
          "name": item.name,
          "markdown": item.markdown,
          "parent_view_id": item.parent_view_id,
          "sub_path": item.sub_path,
          "on_conflict": item.on_conflict,
        })
      })
      .collect();

    let body = json!({
      "parent_view_id": parent_view_id,
      "parent_path": resolved_parent_path,
      "create_parents": create_parents,
      "on_conflict": on_conflict.as_deref().unwrap_or("error"),
      "items": payload_items,
    });
    match self
      .post(
        &format!("/api/workspaces/{ws_id}/documents/batch-create"),
        body,
      )
      .await
    {
      Ok(value) => {
        if let Some(results) = value.get("results").and_then(Value::as_array) {
          for (idx, row) in results.iter().enumerate() {
            if let Some(doc_id) = row
              .get("document_id")
              .and_then(Value::as_str)
              .and_then(|s| s.parse::<Uuid>().ok())
            {
              let action = row.get("action").and_then(Value::as_str).unwrap_or("");
              if action == "appended" {
                self.cache_invalidate(doc_id);
              } else if let Some(Some(md)) = markdown_by_idx.get(idx) {
                self.cache_put(doc_id, md);
              }
            }
          }
        }
        tool_result(Ok(value))
      }
      Err(error) => Ok(tool_error(error)),
    }
  }

  #[tool(
    description = "Create a new Mica workspace. Returns the new workspace (id, name, role); \
                       use the id with the page tools.",
    annotations(read_only_hint = false)
  )]
  pub(crate) async fn mica_create_workspace(
    &self,
    Parameters(CreateWorkspaceArgs { name }): Parameters<CreateWorkspaceArgs>,
  ) -> Result<CallToolResult, McpError> {
    writable!(self);
    match self.post("/api/workspaces", json!({ "name": name })).await {
      Ok(value) => write_ack(value),
      Err(error) => Ok(tool_error(error)),
    }
  }

  #[tool(
    description = "Write into an EXISTING doc. mode: append (safe default), \
                       replace_all (rewrite), insert_at (place after `anchor` — a block id \
                       or heading text), replace_section (replace a heading's section up to \
                       the next same/higher-level heading; `keep_heading` defaults to true), \
                       delete_section (remove a heading AND its entire section), replace_block \
                       (replace one block such as a table/code/math block by block id), \
                       find_replace (swap `find`→`replace`; set unique=true for a single edit), \
                       delete (remove one block at `anchor`), set_properties (merge/remove YAML \
                       front-matter keys via `properties`). Pass `dry_run: true` to validate \
                       and preview block counts without writing.",
    annotations(
      title = "Write document",
      read_only_hint = false,
      destructive_hint = true
    )
  )]
  pub(crate) async fn mica_update_document(
    &self,
    Parameters(UpdateDocArgs {
      workspace_id,
      document_id,
      mode,
      markdown,
      anchor,
      find,
      replace,
      replacement_format,
      unique,
      expected_seq,
      keep_heading,
      properties,
      dry_run,
    }): Parameters<UpdateDocArgs>,
  ) -> Result<CallToolResult, McpError> {
    writable!(self);
    match self
      .write_markdown_ex(
        workspace_id,
        document_id,
        &mode,
        markdown.as_deref(),
        anchor,
        find.as_deref(),
        replace.as_deref(),
        &replacement_format,
        unique,
        expected_seq,
        keep_heading,
        properties,
        dry_run,
      )
      .await
    {
      Ok(value) => write_ack(value),
      Err(error) => Ok(tool_error(error)),
    }
  }

  /// Compatibility helper kept for unit tests that call `write_markdown` with
  /// the original 10-argument signature.
  #[cfg(test)]
  #[allow(clippy::too_many_arguments)]
  pub(crate) async fn write_markdown(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
    mode: &str,
    markdown: Option<&str>,
    anchor: Option<String>,
    find: Option<&str>,
    replace: Option<&str>,
    replacement_format: &str,
    unique: bool,
    expected_seq: Option<i64>,
  ) -> Result<Value, McpError> {
    self
      .write_markdown_ex(
        workspace_id,
        document_id,
        mode,
        markdown,
        anchor,
        find,
        replace,
        replacement_format,
        unique,
        expected_seq,
        None,
        None,
        false,
      )
      .await
  }

  /// The shared markdown-write path behind `mica_update_document` AND the
  /// legacy fallback of `mica_apply_edits`: latex guard, one-time v2 capability
  /// check, heading-anchor resolution, then `PATCH /markdown` with `ack: "slim"`.
  #[allow(clippy::too_many_arguments)]
  pub(crate) async fn write_markdown_ex(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
    mode: &str,
    markdown: Option<&str>,
    anchor: Option<String>,
    find: Option<&str>,
    replace: Option<&str>,
    replacement_format: &str,
    unique: bool,
    expected_seq: Option<i64>,
    keep_heading: Option<bool>,
    properties: Option<Map<String, Value>>,
    dry_run: bool,
  ) -> Result<Value, McpError> {
    // Every field that carries authored content, not just `markdown`:
    // find_replace writes through `replace`, and a swapped-in formula is
    // mangled by the same under-escaping.
    for text in [markdown, replace].into_iter().flatten() {
      reject_mangled_latex(text)?;
    }

    if mode == "find_replace" {
      if !matches!(replacement_format, "markdown" | "plain_text") {
        return Err(McpError::invalid_params(
          "replacement_format must be markdown or plain_text",
          None,
        ));
      }
      // Probe server v2 capability ONCE per MCP session instead of firing
      // `GET /outline` before every single `find_replace` call.
      let supported = match self.cached_v2_find_replace() {
        Some(flag) => flag,
        None => {
          let outline = self
            .get(&format!(
              "/api/workspaces/{workspace_id}/documents/{document_id}/outline"
            ))
            .await?;
          let ok = outline.get("blocks").is_some_and(Value::is_array);
          self.set_v2_find_replace(ok);
          ok
        }
      };
      if !supported {
        return Err(McpError::invalid_params(
          "find_replace requires an updated Mica API (outline blocks with type/preview). \
           Upgrade the API before using this CLI's find_replace; nothing was written.",
          None,
        ));
      }
    }

    // insert_at and delete resolve heading text locally when targeting older
    // servers; replace_section / delete_section are server-native modes whose
    // heading anchor resolution runs atomically inside the server write lock.
    let anchor = if mode == "insert_at" || mode == "delete" {
      self
        .resolve_anchor(workspace_id, document_id, anchor, mode == "delete")
        .await?
    } else {
      anchor
    };

    let mut body = json!({
        "mode": mode,
        "markdown": markdown.unwrap_or_default(),
        "anchor": anchor,
        "find": find,
        "replace": replace,
        "unique": unique,
        "replacement_format": replacement_format,
        "expected_seq": expected_seq,
        "ack": "slim",
    });
    if let Some(kh) = keep_heading {
      body["keep_heading"] = json!(kh);
    }
    if let Some(props) = properties {
      body["properties"] = Value::Object(props);
    }
    if dry_run {
      body["dry_run"] = json!(true);
    }
    let result = self
      .patch(
        &format!("/api/workspaces/{workspace_id}/documents/{document_id}/markdown"),
        body,
      )
      .await;
    // The doc may have changed even when the request reports failure — drop the
    // warm copy on ANY non-dry-run outcome so the next read re-confirms server state.
    if !dry_run {
      self.cache_invalidate(document_id);
    }
    result
  }

  /// insert_at / delete anchor resolution: a `block_…` id passes through
  /// unchanged; None passes through; anything else is resolved against the
  /// outline's headings.
  pub(crate) async fn resolve_anchor(
    &self,
    ws: Uuid,
    doc: Uuid,
    anchor: Option<String>,
    strict: bool,
  ) -> Result<Option<String>, McpError> {
    let Some(anchor) = anchor else {
      return Ok(None);
    };
    if anchor.starts_with("block_") {
      return Ok(Some(anchor));
    }
    let outline = self
      .get(&format!("/api/workspaces/{ws}/documents/{doc}/outline"))
      .await?;
    self.note_outline_capability(&outline);
    pick_anchor(outline.get("headings"), &anchor, strict)
      .map(Some)
      .map_err(|message| McpError::invalid_params(message, None))
  }

  #[tool(
    description = "Apply a BATCH of edits to ONE document ATOMICALLY in a single call and \
                       single server transaction — all edits succeed or all roll back. `edits` \
                       run IN ORDER (append / insert_at / replace_section / delete_section / \
                       replace_block / find_replace / delete / set_properties / replace_all); \
                       later edits see earlier ones. Pass `dry_run: true` to validate all edits \
                       and preview block counts without writing.",
    annotations(
      title = "Apply edits (atomic batch)",
      read_only_hint = false,
      destructive_hint = true
    )
  )]
  pub(crate) async fn mica_apply_edits(
    &self,
    Parameters(ApplyEditsArgs {
      workspace_id,
      document_id,
      edits,
      expected_seq,
      dry_run,
    }): Parameters<ApplyEditsArgs>,
  ) -> Result<CallToolResult, McpError> {
    writable!(self);
    if edits.is_empty() {
      return Ok(tool_error(McpError::invalid_params(
        "edits is empty — pass at least one edit".to_string(),
        None,
      )));
    }
    if edits.len() > MAX_BATCH_EDITS {
      return Ok(tool_error(McpError::invalid_params(
        format!(
          "at most {MAX_BATCH_EDITS} edits per batch, got {}",
          edits.len()
        ),
        None,
      )));
    }

    // Validate every edit locally BEFORE any network call.
    for e in &edits {
      for text in [e.markdown.as_deref(), e.replace.as_deref()]
        .into_iter()
        .flatten()
      {
        if let Err(error) = reject_mangled_latex(text) {
          return Ok(tool_error(error));
        }
      }
      if e.mode == "find_replace"
        && !matches!(e.replacement_format.as_str(), "markdown" | "plain_text")
      {
        return Ok(tool_error(McpError::invalid_params(
          "replacement_format must be markdown or plain_text",
          None,
        )));
      }
    }

    // Fast path: ONE server-side atomic POST /edits request (one write lock,
    // one Postgres transaction, one yrs diff, one WS broadcast).
    let serialized_edits: Vec<Value> = edits
      .iter()
      .map(|e| {
        let mut obj = json!({
          "mode": e.mode,
          "markdown": e.markdown.as_deref().unwrap_or_default(),
          "anchor": e.anchor,
          "find": e.find,
          "replace": e.replace,
          "unique": e.unique,
          "replacement_format": e.replacement_format,
        });
        if let Some(kh) = e.keep_heading {
          obj["keep_heading"] = json!(kh);
        }
        if let Some(ref props) = e.properties {
          obj["properties"] = Value::Object(props.clone());
        }
        obj
      })
      .collect();
    let batch_body = json!({
      "edits": serialized_edits,
      "expected_seq": expected_seq,
      "dry_run": dry_run,
    });

    let atomic_result = self
      .post_with_status(
        &format!("/api/workspaces/{workspace_id}/documents/{document_id}/edits"),
        batch_body,
      )
      .await;
    match atomic_result {
      Ok(value) => {
        if !dry_run {
          self.cache_invalidate(document_id);
        }
        self.set_v2_find_replace(true);
        return write_ack(value);
      }
      Err((Some(status), _))
        if !dry_run
          && (status == reqwest::StatusCode::NOT_FOUND
            || status == reqwest::StatusCode::METHOD_NOT_ALLOWED) =>
      {
        // Older API server without `/edits` — fall back to sequential PATCHes below.
      }
      Err((_, error)) => {
        if !dry_run {
          self.cache_invalidate(document_id);
        }
        return Ok(tool_error(error));
      }
    }

    // Legacy sequential fallback (older servers without `POST .../edits`).
    let total = edits.len();
    let mut last: Option<Value> = None;
    let mut steps: Vec<Value> = Vec::with_capacity(total);
    for (i, e) in edits.into_iter().enumerate() {
      let EditOp {
        mode,
        markdown,
        ref anchor,
        find,
        replace,
        replacement_format,
        unique,
        keep_heading,
        properties,
      } = e;
      let seq = if i == 0 { expected_seq } else { None };
      match self
        .write_markdown_ex(
          workspace_id,
          document_id,
          &mode,
          markdown.as_deref(),
          anchor.clone(),
          find.as_deref(),
          replace.as_deref(),
          &replacement_format,
          unique,
          seq,
          keep_heading,
          properties,
          false,
        )
        .await
      {
        Ok(value) => {
          let mut step = serde_json::Map::new();
          step.insert("mode".to_string(), json!(mode));
          if let Some(a) = anchor {
            step.insert("anchor".to_string(), json!(a));
          }
          if let Some(ids) = update_block_ids(&value) {
            step.insert("block_ids".to_string(), json!(ids));
          }
          steps.push(Value::Object(step));
          last = Some(value);
        }
        Err(error) => {
          return batch_failure(
            i,
            last,
            steps,
            &mode,
            format!(
              "applied {i}/{total} edits; edit #{i} ({mode}) failed: {}",
              error.message
            ),
          );
        }
      }
    }
    batch_ack(total, last, steps)
  }

  #[tool(
    description = "Update YAML front-matter properties on a document without touching any body \
                       blocks. Keys in `properties` are merged surgically (untouched keys and \
                       comments stay byte-exact); pass `null` as a key's value to remove it. \
                       Pass `dry_run: true` to preview the resulting properties without writing.",
    annotations(title = "Set document properties", read_only_hint = false)
  )]
  pub(crate) async fn mica_set_properties(
    &self,
    Parameters(SetPropertiesArgs {
      workspace_id,
      document_id,
      properties,
      expected_seq,
      dry_run,
    }): Parameters<SetPropertiesArgs>,
  ) -> Result<CallToolResult, McpError> {
    writable!(self);
    if properties.is_empty() {
      return Ok(tool_error(McpError::invalid_params(
        "properties is empty — pass at least one key to upsert or remove".to_string(),
        None,
      )));
    }
    let result = self
      .patch(
        &format!("/api/workspaces/{workspace_id}/documents/{document_id}/properties"),
        json!({
          "properties": properties,
          "expected_seq": expected_seq,
          "dry_run": dry_run,
        }),
      )
      .await;
    if !dry_run {
      self.cache_invalidate(document_id);
    }
    tool_result(result)
  }

  // Images: supports BOTH public http(s) URLs (`import-url`) AND local files on
  // disk (`presign` → `PUT` → `complete`, content-addressed dedup).
  #[tool(
    description = "Store an image in this workspace from EITHER a public http(s) `url` OR a \
                       local `file_path` on disk, and return its file_id plus the exact Markdown \
                       to paste. Identical bytes deduplicate automatically. Use this instead of \
                       writing `![](https://…)` directly so Mica holds the image bytes.",
    annotations(title = "Store image", read_only_hint = false)
  )]
  pub(crate) async fn mica_add_image(
    &self,
    Parameters(AddImageArgs {
      workspace_id,
      url,
      file_path,
    }): Parameters<AddImageArgs>,
  ) -> Result<CallToolResult, McpError> {
    writable!(self);
    let url = url.filter(|s| !s.trim().is_empty());
    let file_path = file_path.filter(|s| !s.trim().is_empty());
    let stored = match (url, file_path) {
      (Some(_), Some(_)) => {
        return Ok(tool_error(McpError::invalid_params(
          "provide EITHER `url` OR `file_path`, not both".to_string(),
          None,
        )));
      }
      (None, None) => {
        return Ok(tool_error(McpError::invalid_params(
          "provide either a public `url` or a local `file_path`".to_string(),
          None,
        )));
      }
      (Some(url), None) => {
        self
          .post(
            &format!("/api/workspaces/{workspace_id}/files/import-url"),
            json!({ "url": url }),
          )
          .await
      }
      (None, Some(path)) => self.upload_local_image(workspace_id, &path).await,
    };
    let value = match stored {
      Ok(value) => value,
      Err(error) => return Ok(tool_error(error)),
    };
    let file_id = value
      .pointer("/file/id")
      .and_then(Value::as_str)
      .unwrap_or_default()
      .to_string();
    let name = value
      .pointer("/file/original_name")
      .and_then(Value::as_str)
      .unwrap_or("image");
    tool_result(Ok(json!({
        "ok": true,
        "action": "stored",
        "file_id": file_id,
        "name": name,
        "bytes": value.pointer("/file/byte_size").and_then(Value::as_i64),
        "markdown": format!(
            "![{name}](/api/workspaces/{workspace_id}/files/{file_id}/blob/{name})"
        ),
    })))
  }

  #[tool(
    description = "Fetch a stored image's actual pixels, so you can SEE it. Takes the \
                       file_id from an image href in a page's Markdown \
                       (`/files/{file_id}/blob/…`) or from mica_add_image. Reading the page \
                       gives you the link; this gives you the picture.",
    annotations(title = "Read image", read_only_hint = true)
  )]
  pub(crate) async fn mica_read_image(
    &self,
    Parameters(FileArgs {
      workspace_id,
      file_id,
    }): Parameters<FileArgs>,
  ) -> Result<CallToolResult, McpError> {
    let meta = match self
      .get(&format!("/api/workspaces/{workspace_id}/files/{file_id}"))
      .await
    {
      Ok(value) => value,
      Err(error) => return Ok(tool_error(error)),
    };
    let Some(download_url) = meta.pointer("/download_url").and_then(Value::as_str) else {
      return Ok(tool_error(McpError::internal_error(
        "Mica returned no download url for that file".to_string(),
        None,
      )));
    };
    let declared = meta
      .pointer("/file/mime_type")
      .and_then(Value::as_str)
      .unwrap_or("");
    let size = meta.pointer("/file/byte_size").and_then(Value::as_i64);
    if let Some(size) = size
      && size as usize > MAX_INLINE_IMAGE_BYTES
    {
      return Ok(tool_error(McpError::invalid_params(
        format!(
          "that image is {size} bytes — too large to inline (limit \
                     {MAX_INLINE_IMAGE_BYTES}). Open its href in a browser instead."
        ),
        None,
      )));
    }

    let (bytes, served) = if self.allow_local_files {
      match self.get_bytes(download_url, MAX_INLINE_IMAGE_BYTES).await {
        Ok(pair) => pair,
        Err(error) => return Ok(tool_error(error)),
      }
    } else {
      // Embedded HTTP `/mcp` runs inside `api-server`; fetch through the
      // loopback `/content` endpoint so the API reads via `S3_INTERNAL_ENDPOINT`
      // instead of hairpinning through the browser-facing `download_url`.
      match self
        .get_api_bytes(
          &format!("/api/workspaces/{workspace_id}/files/{file_id}/content"),
          MAX_INLINE_IMAGE_BYTES,
        )
        .await
      {
        Ok(pair) => pair,
        Err(error) => return Ok(tool_error(error)),
      }
    };
    let mime = if declared.starts_with("image/") {
      declared.to_string()
    } else {
      served.unwrap_or_else(|| "application/octet-stream".to_string())
    };
    if !mime.starts_with("image/") {
      return Ok(tool_error(McpError::invalid_params(
        format!("that file is {mime}, not an image — this tool only reads images"),
        None,
      )));
    }
    if bytes.len() > MAX_INLINE_IMAGE_BYTES {
      return Ok(tool_error(McpError::invalid_params(
        format!(
          "that image is {} bytes — too large to inline (limit {MAX_INLINE_IMAGE_BYTES})",
          bytes.len()
        ),
        None,
      )));
    }
    Ok(CallToolResult::success(vec![Content::image(
      base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &bytes),
      mime,
    )]))
  }

  #[tool(
    description = "Mint a short-lived (15 min), single-file, byte-size-bound presigned PUT \
                       upload URL so a remote MCP caller can upload a local image/attachment \
                       with `curl` without ever exposing the master PAT. Refused on E2EE workspaces.",
    annotations(title = "Create presigned upload URL", read_only_hint = false)
  )]
  pub(crate) async fn mica_create_upload_url(
    &self,
    Parameters(CreateUploadUrlArgs {
      workspace_id,
      file_name,
      mime_type,
      byte_size,
    }): Parameters<CreateUploadUrlArgs>,
  ) -> Result<CallToolResult, McpError> {
    writable!(self);
    let body = json!({
      "file_name": file_name,
      "mime_type": mime_type,
      "byte_size": byte_size,
    });
    tool_result(
      self
        .post(
          &format!("/api/workspaces/{workspace_id}/files/mcp-upload-ticket"),
          body,
        )
        .await,
    )
  }

  #[tool(
    description = "Mint a short-lived (15 min) presigned download URL for a stored attachment \
                       without exposing the master PAT. The download URL live-checks PAT/OAuth \
                       revocation and workspace scope on use. Refused on E2EE workspaces.",
    annotations(title = "Create presigned download URL", read_only_hint = true)
  )]
  pub(crate) async fn mica_create_download_url(
    &self,
    Parameters(FileArgs {
      workspace_id,
      file_id,
    }): Parameters<FileArgs>,
  ) -> Result<CallToolResult, McpError> {
    tool_result(
      self
        .post(
          &format!("/api/workspaces/{workspace_id}/files/{file_id}/mcp-download-ticket"),
          json!({}),
        )
        .await,
    )
  }
}

#[cfg(test)]
#[path = "batch_tests.rs"]
mod batch_tests;
