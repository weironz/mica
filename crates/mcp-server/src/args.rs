//! The Parameters<T> argument structs every tool deserialises its call into.
//!
//! Every id here is a `Uuid`, never a `String`. The tools splice ids into
//! request paths, and reqwest resolves a URL the WHATWG way — `..` segments
//! collapse and everything after `#` is dropped — so a string id of
//! `../../../workspaces/<V>#` turned `mica_unshare` into
//! `DELETE /api/workspaces/<V>`, past every confirm/expect_name guard. Every id
//! the API routes on is a UUID, so the type is the whole check: a non-UUID is
//! refused at deserialization, before any tool code (or request) runs, and a
//! `Uuid` can only ever print as hex and hyphens. The schema the model sees is
//! still `"type": "string", "format": "uuid"`.
use rmcp::schemars;
use serde::Deserialize;
use uuid::Uuid;

/// Refuse to inline an image so large it would blow the context it is being
/// read into. MCP has no streaming for ImageContent — it is one base64 string
/// in one tool result — and base64 inflates by 4/3 before the model's encoder
/// ever sees it. A cap with a readable reason beats a 40MB reply that wedges
/// the conversation; the href still works in a browser.
pub(crate) const MAX_INLINE_IMAGE_BYTES: usize = 4 * 1024 * 1024;

/// Same ceiling the server puts on its batch-read route (see
/// `MAX_BATCH_VIEWS` in api-server). Enforced here too so an over-large list is
/// refused with a readable message instead of a 400 after the round trip.
pub(crate) const MAX_BATCH_DOCUMENTS: usize = 1000;

// ── Tool parameters ─────────────────────────────────────────────────────────

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct WorkspaceArg {
  /// The workspace id (from `mica_list_workspaces`).
  pub(crate) workspace_id: Uuid,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct SearchArgs {
  /// Workspace id to restrict search to. OMIT to search across ALL accessible
  /// workspaces in ONE call (`GET /api/search`).
  #[serde(default)]
  pub(crate) workspace_id: Option<Uuid>,
  /// Free-text query matched against page/folder titles and page body text.
  pub(crate) query: String,
  /// When searching across all workspaces (`workspace_id` omitted), rank hits
  /// from this workspace above equally-relevant hits elsewhere.
  #[serde(default)]
  pub(crate) prefer_workspace_id: Option<Uuid>,
  /// Optional cap on returned hits (default: server default).
  #[serde(default)]
  pub(crate) limit: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct ResolvePathArgs {
  /// Slash-separated Mica path such as `notes/infra/gpu/checklist` (first
  /// segment = workspace name, matching the app's "copy path"). When
  /// `workspace_id` is passed, segments start directly inside that workspace.
  pub(crate) path: String,
  /// Optional workspace id if `path` is relative to a known workspace.
  #[serde(default)]
  pub(crate) workspace_id: Option<Uuid>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct DocArg {
  pub(crate) workspace_id: Uuid,
  /// The document's object id (a page view's `object_id`).
  pub(crate) document_id: Uuid,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct ReadDocArgs {
  pub(crate) workspace_id: Uuid,
  /// The document's object id (a page view's `object_id`).
  pub(crate) document_id: Uuid,
  /// Read only a WINDOW: 1-based first line to return. Omit to start at line 1.
  /// Windowed reads save tokens on long pages — pull a slice, not the whole doc.
  #[serde(default)]
  pub(crate) offset: Option<usize>,
  /// Read only a WINDOW: max lines to return from `offset`. Omit for the rest.
  #[serde(default)]
  pub(crate) limit: Option<usize>,
  /// Read only the SECTION under a heading whose text contains this (case-
  /// insensitive), up to the next heading of the same or higher level. Takes
  /// precedence over offset/limit. Use `mica_get_outline` to see headings.
  #[serde(default)]
  pub(crate) section: Option<String>,
  /// Force a fresh fetch, bypassing the warm cache. Rarely needed — the cache is
  /// invalidated by your own writes; set this only if the page may have been
  /// edited elsewhere since you last read it.
  #[serde(default)]
  pub(crate) refresh: bool,
  /// When true, return compact JSON `{ "markdown": "...", "seq": N }` so you
  /// immediately have `expected_seq` for a safe follow-up write without calling
  /// `mica_get_outline`. Default false (returns bare Markdown text).
  #[serde(default)]
  pub(crate) include_seq: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct ReadDocumentsArgs {
  pub(crate) workspace_id: Uuid,
  /// The document object ids to read (each a page's `object_id` from
  /// mica_list_pages) — one call reads them all instead of N.
  pub(crate) document_ids: Vec<Uuid>,
  /// "full" (default — each doc's whole Markdown) or "outline" (headings + block
  /// ids with type/preview + seq, far cheaper). Use "outline" to SCAN structure across many docs
  /// token-cheaply, then read the few you need in full.
  #[serde(default)]
  pub(crate) mode: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct CreateDocArgs {
  /// Target workspace id. Optional when `path` starts with the workspace name
  /// (e.g. `path: "notes/infra/spec"`).
  #[serde(default)]
  pub(crate) workspace_id: Option<Uuid>,
  /// Page title. Optional when `path` is given (inferred from the last segment).
  #[serde(default)]
  pub(crate) name: Option<String>,
  /// Initial body as Markdown. Omit for an empty page.
  #[serde(default)]
  pub(crate) markdown: Option<String>,
  /// Parent folder view id to nest under. Omit for a top-level page (or use `path`).
  #[serde(default)]
  pub(crate) parent_view_id: Option<Uuid>,
  /// Optional slash-separated path such as `notes/infra/gpu/checklist` (when
  /// `workspace_id` is omitted) or `infra/gpu/checklist` (relative to
  /// `workspace_id`). Intermediate segments are folders; the final segment is
  /// the page title.
  #[serde(default)]
  pub(crate) path: Option<String>,
  /// When `path` references folders that do not exist yet, create them
  /// automatically (`mkdir -p`) instead of failing. Default false.
  #[serde(default)]
  pub(crate) create_parents: bool,
  /// What to do when a page with the same name already exists under the target
  /// folder (only active with `path` / `create_parents` / explicit `on_conflict`):
  /// `"error"` (default), `"replace"`, or `"append"`.
  #[serde(default)]
  pub(crate) on_conflict: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct BatchCreateItemArg {
  /// Page title.
  pub(crate) name: String,
  /// Optional initial Markdown body.
  #[serde(default)]
  pub(crate) markdown: Option<String>,
  /// Optional per-item parent folder view id (overrides batch `parent_view_id`).
  #[serde(default)]
  pub(crate) parent_view_id: Option<Uuid>,
  /// Optional relative folder path below the batch parent (e.g. `sub/nested`).
  #[serde(default)]
  pub(crate) sub_path: Option<String>,
  /// Optional per-item conflict policy: `"error"`, `"replace"`, or `"append"`.
  #[serde(default)]
  pub(crate) on_conflict: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct CreateDocumentsArgs {
  /// Target workspace id. Optional when `parent_path` starts with the workspace
  /// name (e.g. `parent_path: "notes/infra/gpu"`).
  #[serde(default)]
  pub(crate) workspace_id: Option<Uuid>,
  /// Base parent folder view id. Omit for workspace root (or use `parent_path`).
  #[serde(default)]
  pub(crate) parent_view_id: Option<Uuid>,
  /// Optional folder path to place all created pages under.
  #[serde(default)]
  pub(crate) parent_path: Option<String>,
  /// Create missing intermediate folders (`mkdir -p`) automatically.
  #[serde(default)]
  pub(crate) create_parents: bool,
  /// Default conflict policy for all items: `"error"` (default), `"replace"`, or `"append"`.
  #[serde(default)]
  pub(crate) on_conflict: Option<String>,
  /// Pages to create in ONE call (1..=100).
  pub(crate) items: Vec<BatchCreateItemArg>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct SetPropertiesArgs {
  pub(crate) workspace_id: Uuid,
  /// The document's object id (a page view's `object_id`).
  pub(crate) document_id: Uuid,
  /// YAML front-matter key-value pairs to merge on the document root without
  /// touching body blocks. Values may be string, number, boolean, YYYY-MM-DD
  /// date string, array of strings, or `null` to remove a key.
  pub(crate) properties: serde_json::Map<String, serde_json::Value>,
  /// Optional optimistic concurrency `seq`.
  #[serde(default)]
  pub(crate) expected_seq: Option<i64>,
  /// Validate and preview the resulting properties without writing.
  #[serde(default)]
  pub(crate) dry_run: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct CreateWorkspaceArgs {
  /// The new workspace's name.
  pub(crate) name: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct UpdateDocArgs {
  pub(crate) workspace_id: Uuid,
  /// The document's object id (a page's `object_id` from mica_list_pages) —
  /// NOT its view id (that's for move/trash).
  pub(crate) document_id: Uuid,
  /// One of: "append" (add after current content — safe default),
  /// "replace_all" (rewrite the page), "insert_at" (insert after `anchor`),
  /// "find_replace" (swap text; uses `find`/`replace`, not `markdown`),
  /// "delete" (remove the block at `anchor`, and its subtree; no `markdown`),
  /// "replace_section" (replace a heading's section up to the next heading of
  /// same/higher level; keeps heading by default via `keep_heading`),
  /// "delete_section" (remove a heading AND its entire section),
  /// "replace_block" (replace one top-level block such as a table/code/math block
  /// at its exact position),
  /// "set_properties" (merge/remove YAML front-matter keys via `properties`).
  pub(crate) mode: String,
  /// Markdown to write (append/replace_all/insert_at/replace_section/replace_block).
  /// Omit for find_replace, delete, delete_section, set_properties.
  #[serde(default)]
  pub(crate) markdown: Option<String>,
  /// Target block id from `mica_get_outline` OR heading text (for insert_at,
  /// delete, replace_section, delete_section). Destructive/section modes refuse
  /// ambiguous heading text and list candidates.
  #[serde(default)]
  pub(crate) anchor: Option<String>,
  /// find_replace: visible text within one block or table cell. A single
  /// Markdown block (inline delimiters / list prefix included) is also accepted
  /// if the literal text does not occur. Cannot span blocks or cells.
  #[serde(default)]
  pub(crate) find: Option<String>,
  #[serde(default)]
  pub(crate) replace: Option<String>,
  /// find_replace: "markdown" (default: parse replacement inline formatting) or
  /// "plain_text" (insert literally). Code/math blocks always insert literally.
  #[serde(default = "default_replacement_format")]
  pub(crate) replacement_format: String,
  /// find_replace: require EXACTLY ONE occurrence, else refuse and report the
  /// count — a precise single edit instead of a blind replace-all. Default false
  /// (replace every match, the existing behaviour).
  #[serde(default)]
  pub(crate) unique: bool,
  /// Optimistic concurrency: the `seq` from `mica_get_outline` or a prior write
  /// ack. If given and the doc has changed since, the write is refused (409) so
  /// you re-read first — no silent clobber of a concurrent edit. Omit for the
  /// default last-writer-wins.
  #[serde(default)]
  pub(crate) expected_seq: Option<i64>,
  /// replace_section: keep the target heading block and replace only its body
  /// (default true). Set false to replace the heading block itself too.
  #[serde(default)]
  pub(crate) keep_heading: Option<bool>,
  /// set_properties: front-matter keys to upsert (`null` removes a key).
  #[serde(default)]
  pub(crate) properties: Option<serde_json::Map<String, serde_json::Value>>,
  /// Validate and compute the exact diff summary without committing any write.
  #[serde(default)]
  pub(crate) dry_run: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct EditOp {
  /// One of: append, replace_all, insert_at, find_replace, delete,
  /// replace_section, delete_section, replace_block, set_properties.
  pub(crate) mode: String,
  /// Markdown to write (append/replace_all/insert_at/replace_section/replace_block).
  #[serde(default)]
  pub(crate) markdown: Option<String>,
  /// Target block id OR heading text (for insert_at/delete/replace_section/delete_section;
  /// block id for replace_block).
  #[serde(default)]
  pub(crate) anchor: Option<String>,
  /// find_replace: visible text or single-block Markdown; cannot cross blocks
  /// or table cells. Replacement inline syntax follows replacement_format.
  #[serde(default)]
  pub(crate) find: Option<String>,
  #[serde(default)]
  pub(crate) replace: Option<String>,
  /// "markdown" (default) or "plain_text"; code/math blocks stay literal.
  #[serde(default = "default_replacement_format")]
  pub(crate) replacement_format: String,
  /// find_replace: require EXACTLY ONE match (a precise single edit).
  #[serde(default)]
  pub(crate) unique: bool,
  /// replace_section: keep the target heading block intact (default true).
  #[serde(default)]
  pub(crate) keep_heading: Option<bool>,
  /// set_properties: front-matter keys to merge (`null` removes a key).
  #[serde(default)]
  pub(crate) properties: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct ApplyEditsArgs {
  pub(crate) workspace_id: Uuid,
  /// The document's object id (a page's `object_id`).
  pub(crate) document_id: Uuid,
  /// The edits to apply IN ORDER — executed ATOMICALLY in one server transaction
  /// (all succeed or all roll back). Later edits see earlier ones.
  pub(crate) edits: Vec<EditOp>,
  /// Optimistic concurrency for the batch: the seq you last saw (outline /
  /// prior ack). Checked inside the atomic write lock.
  #[serde(default)]
  pub(crate) expected_seq: Option<i64>,
  /// Validate all edits and preview the resulting block counts without writing.
  #[serde(default)]
  pub(crate) dry_run: bool,
}

fn default_replacement_format() -> String {
  "markdown".to_string()
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct MoveDocArgs {
  pub(crate) workspace_id: Uuid,
  /// The page's VIEW id (from `mica_list_pages`), not its object_id.
  pub(crate) view_id: Uuid,
  /// New parent view id (a folder), or omit/null to move to the top level.
  #[serde(default)]
  pub(crate) parent_view_id: Option<Uuid>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct TransferArgs {
  /// The SOURCE workspace id (where the page/folder currently lives).
  pub(crate) workspace_id: Uuid,
  /// The VIEW id of the page or folder to transfer (from `mica_list_pages`).
  pub(crate) view_id: Uuid,
  /// The DESTINATION workspace id (from `mica_list_workspaces`; must differ from
  /// the source).
  pub(crate) dest_workspace_id: Uuid,
  /// Destination parent folder view id; omit/null for the destination root.
  #[serde(default)]
  pub(crate) parent_view_id: Option<Uuid>,
  /// true = COPY (keep the source); false/omit = MOVE (the source is trashed to
  /// the recycle bin after copying).
  #[serde(default)]
  pub(crate) copy: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct CloneArgs {
  /// The workspace id (the copy is created in the SAME workspace).
  pub(crate) workspace_id: Uuid,
  /// The VIEW id of the page or folder to duplicate (from `mica_list_pages`).
  pub(crate) view_id: Uuid,
  /// Destination parent folder view id; omit/null to place the copy beside the
  /// original (under its own parent).
  #[serde(default)]
  pub(crate) parent_view_id: Option<Uuid>,
  /// Name for the copy; omit for a "{source} 副本" default. Deduped against
  /// siblings server-side.
  #[serde(default)]
  pub(crate) name: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct ReorderArgs {
  pub(crate) workspace_id: Uuid,
  /// The folder whose children to reorder (a folder's view id), or omit/null
  /// for the workspace's top level.
  #[serde(default)]
  pub(crate) parent_view_id: Option<Uuid>,
  /// The COMPLETE list of that parent's child VIEW ids, in the order you want
  /// them. Pass every child — leaving one out keeps it at a stale position that
  /// interleaves with the sorted ones.
  pub(crate) ordered_view_ids: Vec<Uuid>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct RenameArgs {
  pub(crate) workspace_id: Uuid,
  /// The VIEW id to rename (a page OR a folder), from `mica_list_pages`.
  pub(crate) view_id: Uuid,
  /// The new name (or current name if only updating `icon`).
  pub(crate) name: String,
  /// Optional Emoji icon: omit to leave the current icon untouched, pass `""`
  /// to clear it, or pass an emoji such as `"📗"` to set it.
  #[serde(default)]
  pub(crate) icon: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct CreateFolderArgs {
  pub(crate) workspace_id: Uuid,
  /// The new folder's name.
  pub(crate) name: String,
  /// Parent folder view id, or omit/null for the workspace's top level.
  #[serde(default)]
  pub(crate) parent_view_id: Option<Uuid>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct ViewArg {
  pub(crate) workspace_id: Uuid,
  /// The VIEW id (page or folder).
  pub(crate) view_id: Uuid,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct BatchViewsArgs {
  pub(crate) workspace_id: Uuid,
  /// The VIEW ids (pages or folders) to act on — one call instead of N. A
  /// folder carries its whole subtree, so list the folder, not its children.
  pub(crate) view_ids: Vec<Uuid>,
  /// Must be true to proceed. Deliberate friction on a bulk destructive call:
  /// the single-view form asks for it too, and here the blast radius is larger.
  #[serde(default)]
  pub(crate) confirm: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct DeleteWorkspaceArgs {
  pub(crate) workspace_id: Uuid,
  /// The workspace's exact name, as `mica_list_workspaces` reports it.
  ///
  /// Not redundant with `workspace_id`, and not ceremony. This is the only tool
  /// here that destroys content nobody deleted first — there is no workspace
  /// recycle bin — and an agent holding thirty workspace UUIDs is one
  /// transposition away from erasing the wrong one. An id is unverifiable by
  /// eye; the name is the thing the user actually said. A mismatch is refused
  /// with both names shown.
  pub(crate) expect_name: String,
  /// Must be true to proceed.
  #[serde(default)]
  pub(crate) confirm: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct ListPagesArgs {
  pub(crate) workspace_id: Uuid,
  /// List only what is under this VIEW id. Omit to start at the top level.
  #[serde(default)]
  pub(crate) parent_view_id: Option<Uuid>,
  /// Levels to descend from there; 1 = direct children only. Omit for all.
  #[serde(default)]
  pub(crate) depth: Option<i32>,
  /// Page size. Omit for everything (no silent ceiling is applied).
  #[serde(default)]
  pub(crate) limit: Option<i64>,
  #[serde(default)]
  pub(crate) offset: Option<i64>,
  /// Add `state_bytes` per page. Small = nearly empty; large does NOT mean
  /// long. Off by default because it joins the content table.
  #[serde(default)]
  pub(crate) with_stats: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct ConfirmArg {
  pub(crate) workspace_id: Uuid,
  /// Must be true to proceed with an unrecoverable delete.
  #[serde(default)]
  pub(crate) confirm: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct BatchRestoreArgs {
  pub(crate) workspace_id: Uuid,
  /// The VIEW ids to bring back out of the recycle bin (from mica_list_trash).
  pub(crate) view_ids: Vec<Uuid>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct BatchMoveArgs {
  pub(crate) workspace_id: Uuid,
  /// The VIEW ids to re-parent, in the order they should end up in.
  pub(crate) view_ids: Vec<Uuid>,
  /// The destination FOLDER's view id. Omit for the workspace root. Only a
  /// folder can hold children; a page id is refused with a readable reason.
  #[serde(default)]
  pub(crate) parent_view_id: Option<Uuid>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct CreateVersionArgs {
  pub(crate) workspace_id: Uuid,
  /// The document's object id (a page view's `object_id`).
  pub(crate) document_id: Uuid,
  /// A label for this checkpoint (e.g. "before the rewrite").
  pub(crate) name: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct RestoreVersionArgs {
  pub(crate) workspace_id: Uuid,
  /// The document's object id.
  pub(crate) document_id: Uuid,
  /// The version id to restore to (from `mica_list_versions`).
  pub(crate) version_id: Uuid,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct AddImageArgs {
  pub(crate) workspace_id: Uuid,
  /// A public http(s) URL. The server fetches it once and keeps the bytes;
  /// identical bytes deduplicate to one stored file. Provide EITHER `url` OR `file_path`.
  #[serde(default)]
  pub(crate) url: Option<String>,
  /// A local image file path on disk (PNG, JPEG, GIF, WebP, SVG, AVIF, BMP; up
  /// to 25 MiB). Uploaded via presigned PUT + content-addressed dedup. Provide
  /// EITHER `file_path` OR `url`.
  #[serde(default)]
  pub(crate) file_path: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct FileArgs {
  pub(crate) workspace_id: Uuid,
  /// The file's id — the uuid in an image href's `/files/{file_id}/blob/…`.
  pub(crate) file_id: Uuid,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct CreateUploadUrlArgs {
  pub(crate) workspace_id: Uuid,
  /// Single-segment filename (e.g. `diagram.png` or `report.pdf`).
  pub(crate) file_name: String,
  /// MIME type of the file (e.g. `image/png`, `application/pdf`).
  pub(crate) mime_type: String,
  /// Exact byte size of the file to upload (1..=26214400).
  pub(crate) byte_size: i64,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct TrashArgs {
  pub(crate) workspace_id: Uuid,
  /// The VIEW id to trash (its whole subtree goes to the recycle bin).
  pub(crate) view_id: Uuid,
  /// Must be true to proceed — a guard against accidental deletion.
  pub(crate) confirm: bool,
}

// ── Tools ───────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct CommentThreadArgs {
  pub(crate) workspace_id: Uuid,
  /// The page's document id (its `object_id`).
  pub(crate) document_id: Uuid,
  /// The thread id from `mica_list_comments`.
  pub(crate) thread_id: Uuid,
  /// Must be true to proceed — the thread cannot be recovered.
  #[serde(default)]
  pub(crate) confirm: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct MemberArgs {
  pub(crate) workspace_id: Uuid,
  /// The member's user id from `mica_list_members`.
  pub(crate) user_id: Uuid,
  /// Must be true to proceed.
  #[serde(default)]
  pub(crate) confirm: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct DeleteFileArgs {
  pub(crate) workspace_id: Uuid,
  /// The file's id — the uuid in an href's `/files/{file_id}/blob/…`.
  pub(crate) file_id: Uuid,
  /// Must be true to proceed — the file cannot be recovered.
  #[serde(default)]
  pub(crate) confirm: bool,
}
