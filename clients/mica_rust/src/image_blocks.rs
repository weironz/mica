//! Full-featured image block lifecycle & UI for Mica's pure-Rust L3 shell.
//!
//! Restores 1:1 parity with `v0.14.11` across Desktop and WebAssembly:
//! - Resolves `data.file_id` (Mica cloud `/api/workspaces/{ws}/files/{id}/blob/{name}`
//!   and Desktop on-device CAS mirror for instant offline reads) as well as external
//!   `data.url` / `data.src` and legacy `file://` / `data:` URIs.
//! - Uploads picked / pasted images to cloud storage (`presign → PUT → complete`)
//!   or Desktop local CAS, storing `file_id + name` in CRDT blocks so images sync
//!   cleanly across Desktop, Web, and collaborators.
//! - Single-click block selection (blue border, `Ctrl+C` / `Ctrl+X` / `Delete`),
//!   double-click fullscreen zoom lightbox, true natural aspect ratio via `on_load`,
//!   compact dark-glass icon hover toolbar (放大 / 复制 / 对齐 / 图注 / `⋯`) with
//!   hover tooltips, right-edge drag resize handle (`data.width`), external-link
//!   badge + server/client re-hosting, and complete action/context menu (including
//!   alignment switcher, copy bitmap, cut, copy link, open in browser, replace,
//!   paste-replace, download/save-as, delete).

use crate::i18n::{t, text, tf, ui};
use std::{
  cell::RefCell,
  collections::{BTreeMap, HashMap, HashSet},
  rc::Rc,
  time::Duration,
};

#[cfg(not(target_arch = "wasm32"))]
use mica_client::sha256_hex;
use mica_client::{build_file_blob_url, download_url_bytes, parse_mica_blob_link};
use mica_editor::{DocSelection, EditorBlock};
use nsh_base::{button, input};
use nsh_core::{
  ContextMenuEvent, Cursor, MouseEvent, PointerEvents, SubmitBehavior,
  color::rgba,
  element::{ImageSrc, ResponderEvent, TouchClaim, overlay, set_clipboard_text},
  geometry::{DevicePixels, Size, px},
  prelude::*,
};
use serde_json::Value;
use uuid::Uuid;

#[cfg(not(target_arch = "wasm32"))]
use crate::clipboard_platform::probe_local_image_dimensions;
use crate::{
  block_views::{BlockRenderEnv, LightboxContent},
  clipboard_platform::{decode_data_uri, encode_base64, mime_for_image},
  cloud_sync::{canonicalize_cloud_url, with_auto_refresh},
  editor_bridge::MicaDocumentBridge,
  floating_menu::{menu_at_pointer, menu_rows},
  mica_icons,
  mica_theme::palette,
  net::CloudConnector,
  tooltip::{hide_tooltip, with_dynamic_tooltip, with_tooltip},
};

const IMAGE_PICK_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg"];

/// Shared reactive context for resolving, uploading, caching, and acting on images.
#[derive(Clone)]
pub struct ImageContext {
  /// App-root reactive owner so async image tasks (copy, cut, download, upload,
  /// replace, toast dismissal) survive closing transient context menus / hover bars.
  pub owner: Owner,
  pub is_cloud_signed_in: Signal<bool>,
  pub server_url: Signal<String>,
  pub active_workspace_id: Signal<Uuid>,
  pub active_doc: Signal<Option<Uuid>>,
  pub cloud_connector: Rc<RefCell<CloudConnector>>,
  pub rehost_images: Signal<bool>,
  /// Decoded natural `(width, height)` cache keyed by display URI so recycled
  /// `virtual_list` cells render at exact aspect ratio without layout jumps.
  pub natural_sizes: Rc<RefCell<HashMap<String, (f32, f32)>>>,
  /// Active right-click context menu state (rendered in top-level `overlay()`).
  pub context_menu: Signal<Option<ImageContextMenuState>>,
  /// Active caption edit dialog state.
  pub caption_edit: Signal<Option<ImageCaptionEditState>>,
  /// Root unified toast host (`None` only in headless unit tests without shell).
  pub toast_host: Option<crate::toast::ToastHost>,
  /// Currently hovered image block ID (preserved across `block_rev` rebuilds such as align cycling).
  pub hovered_block: Signal<Option<String>>,
  /// Tracks `(workspace_id, doc_id, block_id)` pairs whose local-only images
  /// have already been queued for silent cloud auto-backfill on Desktop.
  pub auto_uploaded_blocks: Rc<RefCell<HashSet<(Uuid, Uuid, String)>>>,
  /// Optional E2EE workspace state for client-side `MCEF` image encryption/decryption.
  pub e2ee_state: Option<crate::e2ee_views::E2eeAppState>,
  /// In-memory-only decrypted `data:<mime>;base64,...` cache keyed by encrypted
  /// `file_id`. Cleared whenever the active encrypted workspace locks; plaintext
  /// bytes for E2EE attachments are NEVER written to Desktop CAS.
  pub decrypted_e2ee_images: Rc<RefCell<HashMap<String, String>>>,
  /// Block data of cut and copied images by address, for pasting them back. The
  /// clipboard gets the address only: an encrypted file's key stays in memory.
  pub copied_images: Rc<RefCell<BTreeMap<String, Value>>>,
  /// In-flight encrypted blob downloads deduplicated by `file_id`.
  pub decrypted_e2ee_inflight: Rc<RefCell<HashSet<String>>>,
  /// Reactive revision bumped whenever an encrypted image finishes decrypting
  /// or the in-memory cache is cleared.
  pub decrypted_e2ee_rev: Signal<u64>,
}

impl ImageContext {
  pub fn new(
    is_cloud_signed_in: Signal<bool>,
    server_url: Signal<String>,
    active_workspace_id: Signal<Uuid>,
    active_doc: Signal<Option<Uuid>>,
    cloud_connector: Rc<RefCell<CloudConnector>>,
    rehost_images: Signal<bool>,
  ) -> Self {
    Self {
      owner: Owner::current(),
      is_cloud_signed_in,
      server_url,
      active_workspace_id,
      active_doc,
      cloud_connector,
      rehost_images,
      natural_sizes: Rc::new(RefCell::new(HashMap::new())),
      context_menu: signal(None),
      caption_edit: signal(None),
      toast_host: use_context::<crate::toast::ToastHost>(),
      hovered_block: signal(None),
      auto_uploaded_blocks: Rc::new(RefCell::new(HashSet::new())),
      e2ee_state: None,
      decrypted_e2ee_images: Rc::new(RefCell::new(HashMap::new())),
      copied_images: Rc::new(RefCell::new(BTreeMap::new())),
      decrypted_e2ee_inflight: Rc::new(RefCell::new(HashSet::new())),
      decrypted_e2ee_rev: signal(0),
    }
  }

  /// Attach the root [`E2eeAppState`] so image uploads/downloads automatically
  /// use `MCEF` end-to-end encryption inside `e2ee_v1` workspaces, and clear
  /// the in-memory decrypted image cache whenever the active workspace locks or
  /// another account comes into use.
  pub fn with_e2ee_state(
    mut self,
    e2ee: crate::e2ee_views::E2eeAppState,
    active_origin: Signal<String>,
  ) -> Self {
    let img_ctx_lock = self.clone();
    let e2_lock = e2ee.clone();
    let ws_sig = self.active_workspace_id;
    let last_origin = RefCell::new(active_origin.get_untracked());
    effect(move || {
      let _ = e2_lock.unlock_rev.get();
      let orig = active_origin.get();
      let ws = ws_sig.get();
      let left_account = last_origin.replace(orig.clone()) != orig;
      if left_account || e2_lock.is_workspace_locked(&orig, ws) {
        img_ctx_lock.clear_decrypted_e2ee_cache();
      }
    });
    self.e2ee_state = Some(e2ee);
    self
  }

  /// True when the active workspace is an `e2ee_v1` encrypted workspace.
  pub fn is_active_workspace_e2ee(&self) -> bool {
    let ws_id = self.active_workspace_id.get_untracked();
    !ws_id.is_nil()
      && self
        .e2ee_state
        .as_ref()
        .is_some_and(|e2| e2.is_workspace_encrypted(ws_id))
  }

  /// Purge all in-memory decrypted E2EE image data URIs (called on lock / logout).
  pub fn clear_decrypted_e2ee_cache(&self) {
    self.decrypted_e2ee_images.borrow_mut().clear();
    self.copied_images.borrow_mut().clear();
    self.decrypted_e2ee_inflight.borrow_mut().clear();
    self.decrypted_e2ee_rev.update(|n| *n = n.wrapping_add(1));
  }

  /// Spawn an async image action under the app-root `owner` so closing a
  /// right-click context menu (`menu_sig.set(None)`) or un-hovering the image
  /// toolbar NEVER cancels the in-flight task.
  pub fn spawn<T: 'static>(&self, future: impl std::future::Future<Output = T> + 'static) {
    self.owner.run(move || {
      drop(spawn(future));
    });
  }

  /// Minimal offline/test context for headless unit tests that don't mount the full shell.
  pub fn offline_default() -> Self {
    Self::new(
      signal(false),
      signal(String::new()),
      signal(Uuid::nil()),
      signal(None),
      Rc::new(RefCell::new(CloudConnector::new(Default::default()))),
      signal(true),
    )
  }

  /// Canonical cloud server origin (`https://...`), falling back to browser origin on Web.
  pub fn effective_cloud_origin(&self) -> Option<String> {
    let raw = self.server_url.get_untracked();
    let canon = canonicalize_cloud_url(&raw);
    if !canon.is_empty() {
      return Some(canon);
    }
    mica_client::web_runtime::web_origin()
  }

  /// Show a short transient toast message via the unified root `ToastHost`.
  pub fn show_toast(&self, msg: impl Into<String>) {
    if let Some(host) = self.toast_host {
      host.show(msg);
    }
  }
}

/// Active right-click image context menu descriptor.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageContextMenuState {
  pub block_id: String,
  pub block_index: usize,
  pub resolved: ResolvedImage,
  pub align: String,
  pub x: f32,
  pub y: f32,
}

/// Active caption editor modal descriptor.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageCaptionEditState {
  pub block_id: String,
  pub block_index: usize,
  pub initial: String,
}

/// Resolved display/share/storage metadata for a single `image` block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedImage {
  /// URI passed to `image(ImageSrc::from(...))` (`file:///...`, `https://.../blob/...`,
  /// external `http(s)://...`, or `data:...`). Empty only when the block truly has no source.
  pub display_uri: String,
  /// Shareable link for "复制链接" / "在浏览器打开" / selection copy.
  pub link_url: Option<String>,
  /// `Some(file_id)` when stored in Mica cloud storage or Desktop local CAS.
  pub file_id: Option<String>,
  /// `Some(url)` when pointing to an un-rehosted external `http(s)://` URL.
  pub external_url: Option<String>,
  /// Best filename for download / save-as.
  pub file_name: String,
  /// Caption (`data.caption`, falling back to `block.text` or `data.alt`).
  pub caption: String,
  /// True when backed by Mica cloud storage (as opposed to local-only CAS or external URL).
  pub is_cloud_stored: bool,
  /// Present when this image is an `MCEF` end-to-end encrypted attachment.
  pub e2ee_file: Option<mica_api_types::e2ee::E2eeFileBlockMeta>,
}

impl ResolvedImage {
  pub fn is_external(&self) -> bool {
    self.file_id.is_none() && self.external_url.is_some()
  }

  pub fn is_e2ee(&self) -> bool {
    self.e2ee_file.is_some()
  }

  pub fn external_host(&self) -> String {
    let raw = self.external_url.as_deref().unwrap_or(&self.display_uri);
    extract_url_host(raw)
  }
}

/// Extract the hostname from an `http(s)://` URL for badges and error captions.
pub fn extract_url_host(url: &str) -> String {
  let rest = url
    .trim()
    .strip_prefix("https://")
    .or_else(|| url.trim().strip_prefix("http://"))
    .unwrap_or(url.trim());
  let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
  if authority.is_empty() {
    url.trim().to_string()
  } else {
    authority.to_string()
  }
}

fn is_http_url(s: &str) -> bool {
  s.starts_with("http://") || s.starts_with("https://")
}

/// Resolve an `image` block's `data.file_id` / `data.url` / `data.src` into display
/// and shareable URIs for the current world (Cloud vs Local).
pub fn resolve_image_block(block: &EditorBlock, ctx: &ImageContext) -> ResolvedImage {
  let file_id = block
    .data
    .get("file_id")
    .and_then(Value::as_str)
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_owned);
  let raw_url = block
    .data
    .get("url")
    .and_then(Value::as_str)
    .or_else(|| block.data.get("src").and_then(Value::as_str))
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_owned);
  let raw_name = block
    .data
    .get("name")
    .and_then(Value::as_str)
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_owned);
  let caption = block
    .data
    .get("caption")
    .and_then(Value::as_str)
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .or_else(|| {
      let t = block.text.trim();
      (!t.is_empty()).then_some(t)
    })
    .or_else(|| {
      block
        .data
        .get("alt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    })
    .unwrap_or("")
    .to_owned();

  let file_name = raw_name
    .clone()
    .or_else(|| raw_url.as_deref().and_then(infer_filename_from_url))
    .unwrap_or_else(|| "image.png".to_string());
  let e2ee_file = block.data.get("e2ee_file").and_then(|v| {
    serde_json::from_value::<mica_api_types::e2ee::E2eeFileBlockMeta>(v.clone()).ok()
  });

  if let Some(fid) = file_id {
    let ws_id = ctx.active_workspace_id.get_untracked();
    if let Some(meta) = e2ee_file {
      let cached_uri = ctx.decrypted_e2ee_images.borrow().get(&fid).cloned();
      let is_cloud = ctx.is_cloud_signed_in.get_untracked() && Uuid::parse_str(&fid).is_ok();
      let display_name = if !meta.name.trim().is_empty() {
        meta.name.clone()
      } else {
        file_name
      };
      return ResolvedImage {
        display_uri: cached_uri.unwrap_or_default(),
        link_url: None,
        file_id: Some(fid),
        external_url: None,
        file_name: display_name,
        caption,
        is_cloud_stored: is_cloud,
        e2ee_file: Some(meta),
      };
    }

    let origin = ctx.effective_cloud_origin();
    let is_uuid = Uuid::parse_str(&fid).is_ok();
    let cloud_blob_url = if !ws_id.is_nil() && is_uuid {
      origin
        .as_deref()
        .map(|orig| build_file_blob_url(orig, ws_id, &fid, raw_name.as_deref()))
    } else {
      None
    };

    let cas_uri = cas_blob_file_uri(&fid);
    let is_cloud_stored = cloud_blob_url.is_some();
    let display_uri = cas_uri
      .clone()
      .or_else(|| cloud_blob_url.clone())
      .or(raw_url)
      .unwrap_or_default();
    let link_url = cloud_blob_url.or(cas_uri);

    return ResolvedImage {
      display_uri,
      link_url,
      file_id: Some(fid),
      external_url: None,
      file_name,
      caption,
      is_cloud_stored,
      e2ee_file: None,
    };
  }

  if let Some(u) = raw_url {
    // Handle both server-relative `/api/workspaces/{ws}/files/{fid}/blob[/{name}]`
    // and full `<origin>/api/workspaces/{ws}/files/{fid}/blob[/{name}]` URLs
    // emitted by `GET /documents/{id}/markdown` or client Markdown persistence.
    if let Some(orig) = ctx.effective_cloud_origin() {
      let abs_opt = if u.starts_with("/api/") {
        Some(format!("{orig}{u}"))
      } else if is_http_url(&u) {
        Some(u.clone())
      } else {
        None
      };
      if let Some(abs) = abs_opt {
        if let Some((_ws, fid, parsed_name)) = parse_mica_blob_link(&abs, &orig) {
          // An encrypted file is unreadable at its URL; this session may have it decrypted.
          let decrypted = ctx.decrypted_e2ee_images.borrow().get(&fid).cloned();
          let display_uri = decrypted
            .or_else(|| cas_blob_file_uri(&fid))
            .unwrap_or_else(|| abs.clone());
          return ResolvedImage {
            display_uri,
            link_url: Some(abs),
            file_id: Some(fid),
            external_url: None,
            file_name: parsed_name.unwrap_or(file_name),
            caption,
            is_cloud_stored: true,
            e2ee_file: None,
          };
        }
        if u.starts_with("/api/") {
          return ResolvedImage {
            display_uri: abs.clone(),
            link_url: Some(abs),
            file_id: None,
            external_url: None,
            file_name,
            caption,
            is_cloud_stored: true,
            e2ee_file: None,
          };
        }
      }
    }

    let external = is_http_url(&u).then(|| u.clone());
    let local_pasted = (!is_http_url(&u) && !u.starts_with("data:") && !u.starts_with("file://"))
      .then(|| pasted_image_local_uri(&u))
      .flatten();
    let display_uri = local_pasted.unwrap_or_else(|| u.clone());
    return ResolvedImage {
      display_uri,
      link_url: Some(u),
      file_id: None,
      external_url: external,
      file_name,
      caption,
      is_cloud_stored: false,
      e2ee_file: None,
    };
  }

  ResolvedImage {
    display_uri: String::new(),
    link_url: None,
    file_id: None,
    external_url: None,
    file_name,
    caption,
    is_cloud_stored: false,
    e2ee_file: None,
  }
}

fn infer_filename_from_url(url: &str) -> Option<String> {
  let without_q = url.split(['?', '#']).next()?;
  let seg = without_q.rsplit('/').next()?.trim();
  if seg.is_empty() || !seg.contains('.') {
    return None;
  }
  Some(seg.to_string())
}

/// Build `file_id -> permanent URL` map directly from a slice of `EditorBlock`s
/// so both synchronous exports (`MicaDocumentBridge::export_markdown`) and
/// off-thread debounced persistence (`export_blocks_markdown`) preserve working
/// cloud blob links (`/api/workspaces/{ws}/files/{fid}/blob/{name}`) and Desktop
/// CAS URIs (`file:///...`) instead of degrading uploaded images to bare filenames.
pub fn build_blocks_image_urls(
  blocks: &[EditorBlock],
  ws_id: Uuid,
  cloud_origin: Option<&str>,
) -> BTreeMap<String, String> {
  let mut out = BTreeMap::new();
  for block in blocks {
    if block.kind != "image" {
      continue;
    }
    let Some(fid) = block
      .data
      .get("file_id")
      .and_then(Value::as_str)
      .map(str::trim)
      .filter(|s| !s.is_empty())
    else {
      continue;
    };
    if out.contains_key(fid) {
      continue;
    }
    let name = block
      .data
      .get("name")
      .and_then(Value::as_str)
      .map(str::trim)
      .filter(|s| !s.is_empty());
    if !ws_id.is_nil()
      && Uuid::parse_str(fid).is_ok()
      && let Some(orig) = cloud_origin.filter(|s| !s.trim().is_empty())
    {
      out.insert(fid.to_string(), build_file_blob_url(orig, ws_id, fid, name));
    } else if let Some(uri) = cas_blob_file_uri(fid) {
      out.insert(fid.to_string(), uri);
    }
  }
  out
}

/// [`build_blocks_image_urls`] for the workspace `ctx` shows.
pub(crate) fn image_urls_for_markdown(
  blocks: &[EditorBlock],
  ctx: &ImageContext,
) -> BTreeMap<String, String> {
  let origin = ctx.effective_cloud_origin();
  build_blocks_image_urls(
    blocks,
    ctx.active_workspace_id.get_untracked(),
    origin.as_deref(),
  )
}

/// Block data of the uploaded images in `bridge`, by the URL its Markdown shows.
/// An image read back from Markdown gets its file id from that URL; an encrypted
/// one cannot, because its key is not in there.
pub(crate) fn uploaded_images(
  bridge: &MicaDocumentBridge,
  ctx: &ImageContext,
) -> BTreeMap<String, Value> {
  let images: Vec<EditorBlock> = (0..bridge.block_len())
    .filter_map(|i| bridge.block_at(i))
    .filter(|b| b.kind == "image")
    .collect();
  let urls = image_urls_for_markdown(&images, ctx);
  let mut out = BTreeMap::new();
  for block in images {
    let Value::Object(mut data) = block.data.clone() else {
      continue;
    };
    if let Some(url) = data
      .get("file_id")
      .and_then(Value::as_str)
      .and_then(|id| urls.get(id))
    {
      out.insert(url.clone(), Value::Object(data));
    } else if let Some(Value::String(url)) = data.get("url").cloned()
      && !ctx.is_active_workspace_e2ee()
      && let resolved = resolve_image_block(&block, ctx)
      && let Some(file_id) = resolved.file_id
    {
      data.remove("url");
      data.insert("file_id".to_owned(), Value::String(file_id));
      data.insert("name".to_owned(), Value::String(resolved.file_name));
      out.insert(url, Value::Object(data));
    }
  }
  out
}

/// Images that are cut, copied and pasted keep their stored file.
pub(crate) fn keep_files_of_pasted_images(bridge: &Rc<MicaDocumentBridge>, ctx: &ImageContext) {
  let on_copy = {
    let ctx = ctx.clone();
    move |br: &MicaDocumentBridge| {
      let images = uploaded_images(br, &ctx);
      ctx.copied_images.borrow_mut().extend(images);
    }
  };
  let lookup = {
    let ctx = ctx.clone();
    move |url: &str| pasted_image_data(url, &ctx)
  };
  let on_paste = {
    let ctx = ctx.clone();
    let bridge = Rc::downgrade(bridge);
    move || {
      if let Some(bridge) = bridge.upgrade() {
        reupload_foreign_encrypted_images(&bridge, &ctx);
      }
    }
  };
  bridge.set_clipboard_image_hooks(Rc::new(on_copy), Rc::new(lookup), Rc::new(on_paste));
}

/// Block data for the image at `url`, if it is a file of the open workspace.
fn pasted_image_data(url: &str, ctx: &ImageContext) -> Option<Value> {
  let origin = ctx.effective_cloud_origin()?;
  let (link_ws, file_id, name) = parse_mica_blob_link(url, &origin)?;
  if link_ws != ctx.active_workspace_id.get_untracked() || !ctx.is_cloud_signed_in.get_untracked() {
    return None;
  }
  let copied = ctx.copied_images.borrow().get(url).cloned();
  // Without its key an encrypted image cannot be shown, so do not claim the file.
  copied.or_else(|| {
    (!ctx.is_active_workspace_e2ee())
      .then(|| serde_json::json!({ "file_id": file_id, "name": name }))
  })
}

/// Encrypted images pasted into another workspace: their file is unreadable
/// there, so store what this session has decrypted as a file of that workspace.
fn reupload_foreign_encrypted_images(bridge: &Rc<MicaDocumentBridge>, ctx: &ImageContext) {
  let encrypted_elsewhere = |block: &EditorBlock| {
    block.kind == "image"
      && block.data["url"].as_str().is_some_and(|url| {
        ctx
          .copied_images
          .borrow()
          .get(url)
          .is_some_and(|data| data.get("e2ee_file").is_some())
      })
  };
  for block in (0..bridge.block_len())
    .filter_map(|i| bridge.block_at(i))
    .filter(encrypted_elsewhere)
  {
    let resolved = resolve_image_block(&block, ctx);
    if !resolved.display_uri.starts_with("data:") {
      continue;
    }
    let (bridge, task_ctx) = (bridge.clone(), ctx.clone());
    ctx.spawn(async move {
      if let Ok((bytes, mime)) = load_resolved_image_bytes(&resolved).await {
        replace_image_from_bytes(bridge, task_ctx, block.id, bytes, resolved.file_name, mime).await;
      }
    });
  }
}

/// Build `file_id -> permanent URL` map for every image block in the active
/// document so `EditorCommand::CopySelection` / `CutSelection` emits working
/// Markdown & HTML image links (exact match with `v0.14.11`'s `_imageUrlCache`).
pub fn build_document_image_urls(
  bridge: &MicaDocumentBridge,
  ctx: &ImageContext,
) -> BTreeMap<String, String> {
  let mut out = BTreeMap::new();
  let ws_id = ctx.active_workspace_id.get_untracked();
  let origin = ctx.effective_cloud_origin();
  for (fid, name) in bridge.document_image_file_ids() {
    if !ws_id.is_nil()
      && Uuid::parse_str(&fid).is_ok()
      && let Some(orig) = origin.as_deref()
    {
      out.insert(
        fid.clone(),
        build_file_blob_url(orig, ws_id, &fid, name.as_deref()),
      );
    } else if let Some(uri) = cas_blob_file_uri(&fid) {
      out.insert(fid, uri);
    }
  }
  out
}

// ── On-Device Content-Addressed Blob Mirror (Desktop CAS) ────────────────────

#[cfg(not(target_arch = "wasm32"))]
fn cas_blobs_dir() -> Option<std::path::PathBuf> {
  #[cfg(target_os = "android")]
  {
    crate::android::profile_dir()
      .ok()
      .map(|dir| dir.join("blobs"))
  }
  #[cfg(not(target_os = "android"))]
  {
    Some(
      dirs_next::data_local_dir()
        .map(|d| d.join("mica").join("blobs"))
        .unwrap_or_else(|| std::env::temp_dir().join("mica-blobs")),
    )
  }
}

#[cfg(not(target_arch = "wasm32"))]
fn sanitize_cas_key(key: &str) -> Option<&str> {
  let k = key.trim();
  if k.is_empty()
    || k.len() > 128
    || !k
      .bytes()
      .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
  {
    return None;
  }
  Some(k)
}

/// Store `bytes` under its lowercase SHA-256 hex digest in the Desktop CAS.
#[cfg(not(target_arch = "wasm32"))]
pub fn cas_put_blob(bytes: &[u8]) -> Option<String> {
  if bytes.is_empty() {
    return None;
  }
  let sha = sha256_hex(bytes);
  cas_put_blob_as(&sha, bytes).then_some(sha)
}

#[cfg(target_arch = "wasm32")]
pub fn cas_put_blob(_bytes: &[u8]) -> Option<String> {
  None
}

/// Mirror `bytes` under an explicit `key` (e.g. cloud `file_id` UUID or sha256)
/// in the Desktop CAS so offline sessions display cloud images immediately.
#[cfg(not(target_arch = "wasm32"))]
pub fn cas_put_blob_as(key: &str, bytes: &[u8]) -> bool {
  let Some(clean) = sanitize_cas_key(key) else {
    return false;
  };
  let Some(dir) = cas_blobs_dir() else {
    return false;
  };
  if std::fs::create_dir_all(&dir).is_err() {
    return false;
  }
  let path = dir.join(clean);
  if path.is_file() {
    return true;
  }
  let tmp = dir.join(format!("{clean}.{}.tmp", Uuid::new_v4()));
  if std::fs::write(&tmp, bytes).is_err() {
    let _ = std::fs::remove_file(&tmp);
    return false;
  }
  if std::fs::rename(&tmp, &path).is_err() {
    let _ = std::fs::remove_file(&tmp);
    return false;
  }
  true
}

#[cfg(target_arch = "wasm32")]
pub fn cas_put_blob_as(_key: &str, _bytes: &[u8]) -> bool {
  false
}

/// Return a `file:///...` URI if `key` is mirrored in the Desktop CAS.
#[cfg(not(target_arch = "wasm32"))]
pub fn cas_blob_file_uri(key: &str) -> Option<String> {
  let clean = sanitize_cas_key(key)?;
  let path = cas_blobs_dir()?.join(clean);
  path
    .is_file()
    .then(|| crate::clipboard_platform::path_to_file_uri(&path))
}

#[cfg(target_arch = "wasm32")]
pub fn cas_blob_file_uri(_key: &str) -> Option<String> {
  None
}

/// Read raw bytes of `key` from the Desktop CAS, if cached.
#[cfg(not(target_arch = "wasm32"))]
pub fn cas_read_blob(key: &str) -> Option<Vec<u8>> {
  let clean = sanitize_cas_key(key)?;
  let path = cas_blobs_dir()?.join(clean);
  std::fs::read(path).ok()
}

#[cfg(target_arch = "wasm32")]
pub fn cas_read_blob(_key: &str) -> Option<Vec<u8>> {
  None
}

/// Resolve a bare legacy pasted-image filename (e.g. `img-<uuid>.bmp`) to its
/// on-device `file:///...` URI when present in Desktop's `pasted-images/` folder.
#[cfg(not(target_arch = "wasm32"))]
fn pasted_image_local_uri(raw: &str) -> Option<String> {
  let trimmed = raw.trim();
  if trimmed.is_empty()
    || trimmed.contains('/')
    || trimmed.contains('\\')
    || trimmed.contains("..")
    || trimmed.contains(':')
  {
    return None;
  }
  #[cfg(target_os = "android")]
  let base_dir = crate::android::profile_dir().ok()?.join("pasted-images");
  #[cfg(not(target_os = "android"))]
  let base_dir = dirs_next::data_local_dir()
    .map(|d| d.join("mica").join("pasted-images"))
    .unwrap_or_else(|| std::env::temp_dir().join("mica-pasted-images"));
  let path = base_dir.join(trimmed);
  path
    .is_file()
    .then(|| crate::clipboard_platform::path_to_file_uri(&path))
}

#[cfg(target_arch = "wasm32")]
fn pasted_image_local_uri(_raw: &str) -> Option<String> {
  None
}

/// When Desktop opens a cloud-workspace document containing a legacy local-only
/// image (`file://` pasted image or offline non-UUID CAS blob) that exists on
/// this device, silently upload it to Mica cloud storage (converting BMP -> PNG
/// for universal browser compatibility and smaller payloads) and upgrade the
/// block to a permanent cloud `file_id` UUID so Web and other devices load it.
#[cfg(not(target_arch = "wasm32"))]
fn maybe_auto_upload_local_image(
  bridge: Rc<MicaDocumentBridge>,
  ctx: ImageContext,
  block_id: String,
  resolved: ResolvedImage,
) {
  if resolved.is_cloud_stored
    || resolved.is_external()
    || resolved.is_e2ee()
    || ctx.is_active_workspace_e2ee()
  {
    return;
  }
  if !ctx.is_cloud_signed_in.get_untracked() {
    return;
  }
  let ws_id = ctx.active_workspace_id.get_untracked();
  let Some(doc_id) = ctx.active_doc.get_untracked() else {
    return;
  };
  if ws_id.is_nil() {
    return;
  }
  let local_source = if let Some(fid) = resolved.file_id.as_deref()
    && Uuid::parse_str(fid).is_err()
  {
    Some((Some(fid.to_string()), None))
  } else {
    crate::clipboard_platform::file_uri_to_local_path(&resolved.display_uri)
      .map(|path| (None, Some(path)))
  };
  let Some((cas_fid, local_path)) = local_source else {
    return;
  };

  let key = (ws_id, doc_id, block_id.clone());
  if !ctx.auto_uploaded_blocks.borrow_mut().insert(key.clone()) {
    return;
  }

  let file_name = resolved.file_name.clone();
  let ctx_task = ctx.clone();
  ctx.spawn(async move {
    let prepared = mica_client::net::run_blocking(move || {
      let raw_bytes = if let Some(fid) = cas_fid {
        cas_read_blob(&fid)
      } else if let Some(path) = local_path {
        std::fs::read(&path).ok()
      } else {
        None
      }?;
      if raw_bytes.is_empty() {
        return None;
      }
      Some(prepare_cloud_upload_payload(raw_bytes, &file_name))
    })
    .await;
    let Some((upload_bytes, mime, clean_name)) = prepared else {
      ctx_task.auto_uploaded_blocks.borrow_mut().remove(&key);
      return;
    };
    if !ctx_task.is_cloud_signed_in.get_untracked()
      || ctx_task.active_workspace_id.get_untracked() != ws_id
      || ctx_task.active_doc.get_untracked() != Some(doc_id)
    {
      ctx_task.auto_uploaded_blocks.borrow_mut().remove(&key);
      return;
    }
    let conn_rc = ctx_task.cloud_connector.clone();
    let mut conn = conn_rc.borrow().clone();
    let res = with_auto_refresh(&mut conn, |c| {
      let fname = clean_name.clone();
      let m = mime.clone();
      let data = upload_bytes.clone();
      async move { c.upload_image(ws_id, &fname, &m, &data).await }
    })
    .await;
    match res {
      Ok((uploaded, _)) => {
        let fid_cas = uploaded.file_id.clone();
        let _ =
          mica_client::net::run_blocking(move || cas_put_blob_as(&fid_cas, &upload_bytes)).await;
        if ctx_task.is_cloud_signed_in.get_untracked()
          && ctx_task.active_workspace_id.get_untracked() == ws_id
          && ctx_task.active_doc.get_untracked() == Some(doc_id)
        {
          bridge.set_image_source_by_id(
            &block_id,
            Some(uploaded.file_id),
            None,
            Some(uploaded.name),
          );
        }
      }
      Err(_) => {
        ctx_task.auto_uploaded_blocks.borrow_mut().remove(&key);
      }
    }
  });
}

#[cfg(not(target_arch = "wasm32"))]
fn prepare_cloud_upload_payload(raw_bytes: Vec<u8>, raw_name: &str) -> (Vec<u8>, String, String) {
  let detected_mime = mime_for_image(&raw_bytes, raw_name);
  if detected_mime == "image/bmp"
    && let Ok(img) = image::load_from_memory(&raw_bytes)
  {
    let mut png_buf = std::io::Cursor::new(Vec::new());
    if img.write_to(&mut png_buf, image::ImageFormat::Png).is_ok() {
      let png_bytes = png_buf.into_inner();
      if !png_bytes.is_empty() {
        let stem = std::path::Path::new(raw_name)
          .file_stem()
          .and_then(|s| s.to_str())
          .filter(|s| !s.is_empty())
          .unwrap_or("image");
        return (png_bytes, "image/png".to_string(), format!("{stem}.png"));
      }
    }
  }
  let mime = detected_mime.to_string();
  let clean_name = normalize_image_filename(raw_name, &mime);
  (raw_bytes, mime, clean_name)
}

#[cfg(target_arch = "wasm32")]
fn maybe_auto_upload_local_image(
  _bridge: Rc<MicaDocumentBridge>,
  _ctx: ImageContext,
  _block_id: String,
  _resolved: ResolvedImage,
) {
}

// ── Async Upload, Insert, Replace, Re-host, Copy & Download ──────────────────

/// Ensure an `MCEF` encrypted image block is decrypted into `ctx.decrypted_e2ee_images`
/// (in-memory only; Desktop CAS holds strictly `MCEF` ciphertext).
pub fn ensure_e2ee_image_decrypted(
  ctx: ImageContext,
  ws_id: Uuid,
  file_id: String,
  meta: mica_api_types::e2ee::E2eeFileBlockMeta,
) {
  if ws_id.is_nil() || file_id.trim().is_empty() {
    return;
  }
  if ctx.decrypted_e2ee_images.borrow().contains_key(&file_id) {
    return;
  }
  let Ok(fid_uuid) = Uuid::parse_str(&file_id) else {
    return;
  };
  if !ctx
    .decrypted_e2ee_inflight
    .borrow_mut()
    .insert(file_id.clone())
  {
    return;
  }

  let ctx_task = ctx.clone();
  let fid_task = file_id.clone();
  let unlock_rev_before = ctx
    .e2ee_state
    .as_ref()
    .map(|e2| e2.unlock_rev.get_untracked());
  ctx.spawn(async move {
    let is_still_same_unlocked_session = |c: &ImageContext| {
      c.active_workspace_id.get_untracked() == ws_id
        && c.is_active_workspace_e2ee()
        && c
          .e2ee_state
          .as_ref()
          .map(|e2| e2.unlock_rev.get_untracked())
          == unlock_rev_before
    };
    // Fast path: Desktop CAS holds the raw MCEF ciphertext locally -> read & decrypt off UI thread.
    #[cfg(not(target_arch = "wasm32"))]
    {
      let fid_local = fid_task.clone();
      let meta_local = meta.clone();
      let local_uri = mica_client::net::run_blocking(move || {
        let mcef_bytes = cas_read_blob(&fid_local)?;
        if mcef_bytes.is_empty() {
          return None;
        }
        let plain = crate::e2ee_views::decrypt_image_from_e2ee_block(
          ws_id,
          fid_uuid,
          &mcef_bytes,
          &meta_local,
        )
        .ok()?;
        let mime = if meta_local.mime.starts_with("image/") {
          meta_local.mime.as_str()
        } else {
          mime_for_image(&plain, &meta_local.name)
        };
        Some(format!("data:{mime};base64,{}", encode_base64(&plain)))
      })
      .await;
      if let Some(data_uri) = local_uri {
        if is_still_same_unlocked_session(&ctx_task) {
          ctx_task
            .decrypted_e2ee_images
            .borrow_mut()
            .insert(fid_task.clone(), data_uri);
          ctx_task
            .decrypted_e2ee_rev
            .update(|n| *n = n.wrapping_add(1));
        }
        ctx_task
          .decrypted_e2ee_inflight
          .borrow_mut()
          .remove(&fid_task);
        return;
      }
    }

    // Cloud path: fetch authenticated MCEF ciphertext via `/files/{fid}/encrypted-blob`.
    if !ctx_task.is_cloud_signed_in.get_untracked() {
      ctx_task
        .decrypted_e2ee_inflight
        .borrow_mut()
        .remove(&fid_task);
      return;
    }
    let conn_rc = ctx_task.cloud_connector.clone();
    let mut conn = conn_rc.borrow().clone();
    let res = with_auto_refresh(&mut conn, |c| async move {
      c.download_encrypted_blob(ws_id, fid_uuid).await
    })
    .await;
    if let Ok((mcef_bytes, _)) = res
      && !mcef_bytes.is_empty()
    {
      let fid_bg = fid_task.clone();
      let meta_bg = meta.clone();
      let data_uri = mica_client::net::run_blocking(move || {
        // Mirror ONLY ciphertext in Desktop CAS (never plaintext!).
        cas_put_blob_as(&fid_bg, &mcef_bytes);
        let plain =
          crate::e2ee_views::decrypt_image_from_e2ee_block(ws_id, fid_uuid, &mcef_bytes, &meta_bg)
            .ok()?;
        let mime = if meta_bg.mime.starts_with("image/") {
          meta_bg.mime.as_str()
        } else {
          mime_for_image(&plain, &meta_bg.name)
        };
        Some(format!("data:{mime};base64,{}", encode_base64(&plain)))
      })
      .await;
      if let Some(data_uri) = data_uri
        && is_still_same_unlocked_session(&ctx_task)
      {
        ctx_task
          .decrypted_e2ee_images
          .borrow_mut()
          .insert(fid_task.clone(), data_uri);
        ctx_task
          .decrypted_e2ee_rev
          .update(|n| *n = n.wrapping_add(1));
      }
    }
    ctx_task
      .decrypted_e2ee_inflight
      .borrow_mut()
      .remove(&fid_task);
  });
}

/// Upload (in Cloud mode) or CAS-store (in Local mode) raw image bytes and insert
/// a new `image` block into `bridge`. In `e2ee_v1` workspaces, encrypts bytes
/// client-side with `MCEF` so neither the server nor Desktop CAS sees plaintext.
pub fn insert_image_from_bytes(
  bridge: Rc<MicaDocumentBridge>,
  ctx: ImageContext,
  bytes: Vec<u8>,
  file_name: String,
  mime_hint: String,
  alt: String,
) {
  if bytes.is_empty() {
    return;
  }
  let mime = if mime_hint.starts_with("image/") {
    mime_hint
  } else {
    mime_for_image(&bytes, &file_name).to_string()
  };
  let clean_name = normalize_image_filename(&file_name, &mime);

  let is_cloud = ctx.is_cloud_signed_in.get_untracked();
  let ws_id = ctx.active_workspace_id.get_untracked();
  let doc_id = ctx.active_doc.get_untracked();

  if ctx.is_active_workspace_e2ee() && !ws_id.is_nil() {
    let file_id = Uuid::new_v4();
    let fid_str = file_id.to_string();
    let (mcef_bytes, e2ee_meta) = match crate::e2ee_views::encrypt_image_for_e2ee_block(
      ws_id,
      file_id,
      &bytes,
      &clean_name,
      &mime,
    ) {
      Ok(pair) => pair,
      Err(err) => {
        ctx.show_toast(tf!(
          "图片本地加密失败：{err}",
          "Could not encrypt the image: {err}"
        ));
        return;
      }
    };
    // Desktop CAS mirrors ONLY MCEF ciphertext; plaintext stays strictly in memory.
    cas_put_blob_as(&fid_str, &mcef_bytes);
    let data_uri = format!("data:{mime};base64,{}", encode_base64(&bytes));
    ctx
      .decrypted_e2ee_images
      .borrow_mut()
      .insert(fid_str.clone(), data_uri);
    ctx.decrypted_e2ee_rev.update(|n| *n = n.wrapping_add(1));

    if is_cloud {
      let conn_rc = ctx.cloud_connector.clone();
      let ctx_task = ctx.clone();
      let chunk_size = e2ee_meta.chunk_size;
      ctx.spawn(async move {
        let mut conn = conn_rc.borrow().clone();
        let res = with_auto_refresh(&mut conn, |c| {
          let ct = mcef_bytes.clone();
          async move {
            c.upload_encrypted_blob(ws_id, file_id, &ct, chunk_size)
              .await
          }
        })
        .await;
        match res {
          Ok((uploaded, _)) => {
            if ctx_task.active_doc.get_untracked() == doc_id
              && ctx_task.active_workspace_id.get_untracked() == ws_id
            {
              bridge.insert_encrypted_image_block(uploaded.file_id, clean_name, &alt, &e2ee_meta);
            }
          }
          Err(err) => {
            // Offline Desktop fallback keeps ONLY the MCEF ciphertext in CAS.
            if ctx_task.active_doc.get_untracked() == doc_id
              && ctx_task.active_workspace_id.get_untracked() == ws_id
            {
              bridge.insert_encrypted_image_block(fid_str, clean_name, &alt, &e2ee_meta);
            }
            ctx_task.show_toast(tf!("加密图片云端上传失败，已密文暂存本地：{err}", "Could not upload the encrypted image. An encrypted copy was kept on this device: {err}"));
          }
        }
      });
    } else {
      bridge.insert_encrypted_image_block(fid_str, clean_name, &alt, &e2ee_meta);
    }
    return;
  }

  if is_cloud && !ws_id.is_nil() {
    let conn_rc = ctx.cloud_connector.clone();
    let ctx_task = ctx.clone();
    ctx.spawn(async move {
      let mut conn = conn_rc.borrow().clone();
      let res = with_auto_refresh(&mut conn, |c| {
        let fname = clean_name.clone();
        let m = mime.clone();
        let data = bytes.clone();
        async move { c.upload_image(ws_id, &fname, &m, &data).await }
      })
      .await;
      match res {
        Ok((uploaded, _)) => {
          cas_put_blob_as(&uploaded.file_id, &bytes);
          // Guard cross-await ownership: only mutate if still on the same doc/workspace.
          if ctx_task.active_doc.get_untracked() == doc_id
            && ctx_task.active_workspace_id.get_untracked() == ws_id
          {
            bridge.insert_image_block(Some(uploaded.file_id), None, Some(uploaded.name), &alt);
          }
        }
        Err(err) => {
          // Offline Desktop fallback: persist in local CAS so pasted screenshots are never lost.
          if let Some(sha) = cas_put_blob(&bytes) {
            if ctx_task.active_doc.get_untracked() == doc_id {
              bridge.insert_image_block(Some(sha), None, Some(clean_name), &alt);
            }
            ctx_task.show_toast(tf!(
              "云端上传失败，已暂存到本地：{err}",
              "Could not upload the image. It was kept on this device: {err}"
            ));
          } else {
            ctx_task.show_toast(tf!(
              "图片上传失败：{err}",
              "Could not upload the image: {err}"
            ));
          }
        }
      }
    });
    return;
  }

  // Local workspace (Desktop): content-addressed CAS storage.
  if let Some(sha) = cas_put_blob(&bytes) {
    bridge.insert_image_block(Some(sha), None, Some(clean_name), &alt);
  } else if let Some(uri) =
    crate::clipboard_platform::persist_pasted_image(&bytes, &mime, &clean_name)
  {
    bridge.insert_image_block(None, Some(uri), Some(clean_name), &alt);
  }
}

/// Open the cross-platform image file picker (Desktop OS dialog or Web `<input type="file">`)
/// and insert the chosen image (uploading to cloud when signed in).
pub fn pick_and_insert_image(bridge: Rc<MicaDocumentBridge>, ctx: ImageContext) {
  let ctx_task = ctx.clone();
  ctx.spawn(async move {
    match crate::transfer::pick_import_file_bytes("Images", IMAGE_PICK_EXTS, false).await {
      Ok(files) => {
        if let Some(f) = files.into_iter().next() {
          let mime = mime_for_image(&f.bytes, &f.name).to_string();
          insert_image_from_bytes(bridge, ctx_task, f.bytes, f.name, mime, String::new());
        }
      }
      Err(err) => ctx_task.show_toast(tf!(
        "选择图片失败：{err}",
        "Could not choose an image: {err}"
      )),
    }
  });
}

/// Replace an existing image block's content by picking a new file from disk.
pub fn pick_and_replace_image(bridge: Rc<MicaDocumentBridge>, ctx: ImageContext, block_id: String) {
  let ctx_task = ctx.clone();
  ctx.spawn(async move {
    match crate::transfer::pick_import_file_bytes("Images", IMAGE_PICK_EXTS, false).await {
      Ok(files) => {
        if let Some(f) = files.into_iter().next() {
          let mime = mime_for_image(&f.bytes, &f.name).to_string();
          replace_image_from_bytes(bridge, ctx_task, block_id, f.bytes, f.name, mime).await;
        }
      }
      Err(err) => ctx_task.show_toast(tf!(
        "选择图片失败：{err}",
        "Could not choose an image: {err}"
      )),
    }
  });
}

/// Replace an existing image block with raw `bytes` (uploading in Cloud mode or CAS in Local mode).
pub async fn replace_image_from_bytes(
  bridge: Rc<MicaDocumentBridge>,
  ctx: ImageContext,
  block_id: String,
  bytes: Vec<u8>,
  file_name: String,
  mime: String,
) {
  if bytes.is_empty() {
    return;
  }
  let clean_name = normalize_image_filename(&file_name, &mime);
  let is_cloud = ctx.is_cloud_signed_in.get_untracked();
  let ws_id = ctx.active_workspace_id.get_untracked();
  let doc_id = ctx.active_doc.get_untracked();

  if ctx.is_active_workspace_e2ee() && !ws_id.is_nil() {
    let file_id = Uuid::new_v4();
    let fid_str = file_id.to_string();
    let (mcef_bytes, e2ee_meta) = match crate::e2ee_views::encrypt_image_for_e2ee_block(
      ws_id,
      file_id,
      &bytes,
      &clean_name,
      &mime,
    ) {
      Ok(pair) => pair,
      Err(err) => {
        ctx.show_toast(tf!(
          "替换图片加密失败：{err}",
          "Could not encrypt the new image: {err}"
        ));
        return;
      }
    };
    cas_put_blob_as(&fid_str, &mcef_bytes);
    let data_uri = format!("data:{mime};base64,{}", encode_base64(&bytes));
    ctx
      .decrypted_e2ee_images
      .borrow_mut()
      .insert(fid_str.clone(), data_uri);
    ctx.decrypted_e2ee_rev.update(|n| *n = n.wrapping_add(1));

    if is_cloud {
      let conn_rc = ctx.cloud_connector.clone();
      let mut conn = conn_rc.borrow().clone();
      let chunk_size = e2ee_meta.chunk_size;
      let res = with_auto_refresh(&mut conn, |c| {
        let ct = mcef_bytes.clone();
        async move {
          c.upload_encrypted_blob(ws_id, file_id, &ct, chunk_size)
            .await
        }
      })
      .await;
      match res {
        Ok((uploaded, _)) => {
          if ctx.active_doc.get_untracked() == doc_id
            && ctx.active_workspace_id.get_untracked() == ws_id
          {
            bridge.set_encrypted_image_source_by_id(
              &block_id,
              uploaded.file_id,
              clean_name,
              &e2ee_meta,
            );
            ctx.show_toast(t!("🔒 已端到端加密替换图片"));
          }
        }
        Err(err) => ctx.show_toast(tf!(
          "替换加密图片上传失败：{err}",
          "Could not upload the new encrypted image: {err}"
        )),
      }
    } else if ctx.active_doc.get_untracked() == doc_id {
      bridge.set_encrypted_image_source_by_id(&block_id, fid_str, clean_name, &e2ee_meta);
      ctx.show_toast(t!("🔒 已端到端加密替换图片"));
    }
    return;
  }

  if is_cloud && !ws_id.is_nil() {
    let conn_rc = ctx.cloud_connector.clone();
    let mut conn = conn_rc.borrow().clone();
    let res = with_auto_refresh(&mut conn, |c| {
      let fname = clean_name.clone();
      let m = mime.clone();
      let data = bytes.clone();
      async move { c.upload_image(ws_id, &fname, &m, &data).await }
    })
    .await;
    match res {
      Ok((uploaded, _)) => {
        cas_put_blob_as(&uploaded.file_id, &bytes);
        if ctx.active_doc.get_untracked() == doc_id
          && ctx.active_workspace_id.get_untracked() == ws_id
        {
          bridge.set_image_source_by_id(
            &block_id,
            Some(uploaded.file_id),
            None,
            Some(uploaded.name),
          );
          ctx.show_toast(t!("已替换图片"));
        }
      }
      Err(err) => ctx.show_toast(tf!(
        "替换图片上传失败：{err}",
        "Could not upload the new image: {err}"
      )),
    }
  } else if let Some(sha) = cas_put_blob(&bytes) {
    if ctx.active_doc.get_untracked() == doc_id {
      bridge.set_image_source_by_id(&block_id, Some(sha), None, Some(clean_name));
      ctx.show_toast(t!("已替换图片"));
    }
  } else if let Some(uri) =
    crate::clipboard_platform::persist_pasted_image(&bytes, &mime, &clean_name)
    && ctx.active_doc.get_untracked() == doc_id
  {
    bridge.set_image_source_by_id(&block_id, None, Some(uri), Some(clean_name));
    ctx.show_toast(t!("已替换图片"));
  }
}

/// Re-host an external `http(s)://` image block into Mica storage (server-side
/// `import-url` first, then client-side download + `upload_image` fallback — exact
/// match with `v0.14.11`'s two-stage ladder).
pub fn rehost_external_image_block(
  bridge: Rc<MicaDocumentBridge>,
  ctx: ImageContext,
  block_id: String,
  external_url: String,
) {
  let ws_id = ctx.active_workspace_id.get_untracked();
  let doc_id = ctx.active_doc.get_untracked();
  let is_cloud = ctx.is_cloud_signed_in.get_untracked();

  let ctx_task = ctx.clone();
  ctx.spawn(async move {
    // In E2EE workspaces, never send external URLs to the server (`import-url` is forbidden);
    // always fetch from the local device and upload as an `MCEF` encrypted blob.
    if is_cloud && !ws_id.is_nil() && !ctx_task.is_active_workspace_e2ee() {
      let conn_rc = ctx_task.cloud_connector.clone();
      let mut conn = conn_rc.borrow().clone();
      // 1. Server-side import-url (SSRF-guarded, reuses own workspace blob link).
      let server_res = with_auto_refresh(&mut conn, |c| {
        let u = external_url.clone();
        async move { c.import_image_url(ws_id, &u).await }
      })
      .await;
      if let Ok((uploaded, _)) = server_res {
        if ctx_task.active_doc.get_untracked() == doc_id
          && ctx_task.active_workspace_id.get_untracked() == ws_id
        {
          bridge.set_image_source_by_id(
            &block_id,
            Some(uploaded.file_id),
            None,
            Some(uploaded.name),
          );
          ctx_task.show_toast(t!("已转存到 Mica 存储"));
        }
        return;
      }

      // 2. Client-side fallback: download from this device & upload.
      match download_url_bytes(&external_url, 20).await {
        Ok((bytes, ct)) if !bytes.is_empty() => {
          let name = infer_filename_from_url(&external_url).unwrap_or_else(|| "image.png".into());
          let mime = if ct.starts_with("image/") {
            ct.split(';')
              .next()
              .unwrap_or("image/png")
              .trim()
              .to_string()
          } else {
            mime_for_image(&bytes, &name).to_string()
          };
          replace_image_from_bytes(bridge, ctx_task, block_id, bytes, name, mime).await;
        }
        Ok(_) => ctx_task.show_toast(t!("转存失败：外链返回空内容")),
        Err(err) => ctx_task.show_toast(tf!("转存失败：{err}", "Could not save the image: {err}")),
      }
      return;
    }

    // Local workspace: download into Desktop CAS.
    match download_url_bytes(&external_url, 20).await {
      Ok((bytes, ct)) if !bytes.is_empty() => {
        let name = infer_filename_from_url(&external_url).unwrap_or_else(|| "image.png".into());
        let mime = if ct.starts_with("image/") {
          ct.split(';')
            .next()
            .unwrap_or("image/png")
            .trim()
            .to_string()
        } else {
          mime_for_image(&bytes, &name).to_string()
        };
        replace_image_from_bytes(bridge, ctx_task, block_id, bytes, name, mime).await;
      }
      Ok(_) => ctx_task.show_toast(t!("转存失败：外链返回空内容")),
      Err(err) => ctx_task.show_toast(tf!("转存失败：{err}", "Could not save the image: {err}")),
    }
  });
}

/// Fetch raw image bytes + MIME type for `resolved` (supporting CAS, `file://`,
/// `data:` base64, and `http(s)://` URLs; mirrors cloud files into Desktop CAS).
pub async fn load_resolved_image_bytes(
  resolved: &ResolvedImage,
) -> Result<(Vec<u8>, String), String> {
  // E2EE attachments: NEVER treat raw CAS ciphertext as a plaintext image.
  if resolved.e2ee_file.is_some() {
    if let Some((mime, bytes)) = decode_data_uri(resolved.display_uri.trim()) {
      return Ok((bytes, mime));
    }
    return Err(t!("加密图片尚未在内存中完成解密，请稍后重试").to_string());
  }

  #[cfg(not(target_arch = "wasm32"))]
  if let Some(fid) = resolved.file_id.as_deref() {
    let fid_owned = fid.to_owned();
    let fname_owned = resolved.file_name.clone();
    if let Some((bytes, mime)) = mica_client::net::run_blocking(move || {
      let bytes = cas_read_blob(&fid_owned)?;
      if bytes.is_empty() {
        return None;
      }
      let mime = mime_for_image(&bytes, &fname_owned).to_string();
      Some((bytes, mime))
    })
    .await
    {
      return Ok((bytes, mime));
    }
  }

  let uri = resolved.display_uri.trim();
  if uri.is_empty() {
    return Err(t!("图片地址为空").to_string());
  }

  if let Some((mime, bytes)) = decode_data_uri(uri) {
    return Ok((bytes, mime));
  }

  #[cfg(not(target_arch = "wasm32"))]
  if let Some(path) = crate::clipboard_platform::file_uri_to_local_path(uri) {
    let fname_owned = resolved.file_name.clone();
    match mica_client::net::run_blocking(move || {
      let bytes = std::fs::read(&path).ok()?;
      if bytes.is_empty() {
        return None;
      }
      let mime = mime_for_image(&bytes, &fname_owned).to_string();
      Some((bytes, mime))
    })
    .await
    {
      Some((bytes, mime)) => return Ok((bytes, mime)),
      None => {
        // Fall through to `resolved.link_url` when a local CAS mirror disappeared
        // while a permanent cloud URL is still available.
        if !resolved.link_url.as_deref().is_some_and(is_http_url) {
          return Err(t!("读取本地图片失败").to_string());
        }
      }
    }
  }

  let fetch_url = if is_http_url(uri) {
    Some(uri)
  } else {
    resolved.link_url.as_deref().filter(|u| is_http_url(u))
  };
  if let Some(http_uri) = fetch_url {
    let (bytes, ct) = download_url_bytes(http_uri, 25).await?;
    if bytes.is_empty() {
      return Err(t!("图片内容为空").to_string());
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(fid) = resolved.file_id.as_deref() {
      let fid_owned = fid.to_owned();
      let bytes_bg = bytes.clone();
      let _ = mica_client::net::run_blocking(move || cas_put_blob_as(&fid_owned, &bytes_bg)).await;
    }
    let mime = if ct.starts_with("image/") {
      ct.split(';')
        .next()
        .unwrap_or("image/png")
        .trim()
        .to_string()
    } else {
      mime_for_image(&bytes, &resolved.file_name).to_string()
    };
    return Ok((bytes, mime));
  }

  Err(t!("不支持的图片地址").to_string())
}

/// On WebAssembly, browser `navigator.clipboard.write(...)` requires synchronous
/// invocation inside the click/key gesture; `nsh.js`'s `writeClipboardImage` accepts
/// `data:` and same-origin `http(s)://` URLs directly and wraps the fetch inside
/// `new ClipboardItem({ "image/png": promise })` so Safari/Chrome never reject with
/// `NotAllowedError`.
#[cfg(target_arch = "wasm32")]
fn try_sync_web_clipboard_copy(resolved: &ResolvedImage, ctx: &ImageContext) -> bool {
  let uri = resolved.display_uri.trim();
  if uri.is_empty() {
    return false;
  }
  let can_direct_write = uri.starts_with("data:")
    || (is_http_url(uri)
      && (resolved.is_cloud_stored
        || mica_client::web_runtime::web_origin()
          .is_some_and(|orig| !orig.is_empty() && uri.starts_with(&orig))));
  if !can_direct_write {
    return false;
  }
  nsh_core::element::set_clipboard_image(uri.to_string());
  ctx.show_toast(t!("已复制图片"));
  true
}

/// Trigger an image bitmap copy from a user gesture (context menu, hover toolbar,
/// or `Ctrl+C`), spawning any async fetch under `ctx.owner` so closing the menu
/// never cancels the copy.
pub fn copy_image_from_user_action(resolved: ResolvedImage, ctx: ImageContext) {
  #[cfg(target_arch = "wasm32")]
  if try_sync_web_clipboard_copy(&resolved, &ctx) {
    return;
  }
  let ctx_task = ctx.clone();
  ctx.spawn(async move {
    let _ = copy_resolved_image_bitmap(&resolved, &ctx_task).await;
  });
}

/// Copy `resolved`'s bitmap onto the system clipboard (returns `true` on success).
pub async fn copy_resolved_image_bitmap(resolved: &ResolvedImage, ctx: &ImageContext) -> bool {
  match load_resolved_image_bytes(resolved).await {
    Ok((bytes, mime)) => {
      let ok = crate::clipboard_platform::copy_image_bytes_to_clipboard_async(bytes, mime).await;
      ctx.show_toast(if ok {
        t!("已复制图片")
      } else {
        t!("复制图片失败")
      });
      ok
    }
    Err(err) => {
      ctx.show_toast(tf!(
        "读取图片失败：{err}",
        "Could not read the image: {err}"
      ));
      false
    }
  }
}

/// Copy an image block's bitmap to the system clipboard, and delete the block
/// ONLY if the clipboard write succeeded (exact match with `v0.14.11`'s `_cutImage`).
pub fn cut_image_block(
  bridge: Rc<MicaDocumentBridge>,
  block_id: String,
  resolved: ResolvedImage,
  ctx: ImageContext,
) {
  #[cfg(target_arch = "wasm32")]
  if try_sync_web_clipboard_copy(&resolved, &ctx) {
    if let Some(idx) = find_block_index_by_id(&bridge, &block_id) {
      bridge.delete_block_at(idx);
    }
    return;
  }
  let doc_id = ctx.active_doc.get_untracked();
  let ctx_task = ctx.clone();
  ctx.spawn(async move {
    if !copy_resolved_image_bitmap(&resolved, &ctx_task).await {
      return;
    }
    if ctx_task.active_doc.get_untracked() != doc_id {
      return;
    }
    if let Some(idx) = find_block_index_by_id(&bridge, &block_id) {
      bridge.delete_block_at(idx);
    }
  });
}

/// Download / Save-As an image block to disk (OS Save-As dialog on Desktop,
/// browser Blob download on Web).
pub fn download_image_block(resolved: ResolvedImage, ctx: ImageContext) {
  let ctx_task = ctx.clone();
  ctx.spawn(async move {
    match load_resolved_image_bytes(&resolved).await {
      Ok((bytes, mime)) => {
        let name = normalize_image_filename(&resolved.file_name, &mime);
        match crate::transfer::save_bytes_with_dialog(&name, "Images", IMAGE_PICK_EXTS, &bytes)
          .await
        {
          Ok(Some(_)) => ctx_task.show_toast(tf!("已保存 {name}", "Saved {name}")),
          Ok(None) => {}
          Err(err) => ctx_task.show_toast(tf!(
            "保存图片失败：{err}",
            "Could not save the image: {err}"
          )),
        }
      }
      Err(err) => ctx_task.show_toast(tf!(
        "下载图片失败：{err}",
        "Could not download the image: {err}"
      )),
    }
  });
}

/// Desktop-only: read the current image (bitmap or copied image file) off the OS
/// clipboard and replace `block_id`.
#[cfg(not(target_arch = "wasm32"))]
pub fn paste_clipboard_image_over(
  bridge: Rc<MicaDocumentBridge>,
  block_id: String,
  ctx: ImageContext,
) {
  let ctx_task = ctx.clone();
  ctx.spawn(async move {
    let mut loaded: Option<(Vec<u8>, String, String)> = None;
    if let Some(clip) = nsh_core::element::clipboard_image().await {
      if let Some((mime, bytes)) = decode_data_uri(&clip.url) {
        loaded = Some((bytes, "pasted-image.png".into(), mime));
      } else if let Some(path) = crate::clipboard_platform::file_uri_to_local_path(&clip.url)
        && let Ok(bytes) = std::fs::read(&path)
      {
        let name = path
          .file_name()
          .and_then(|s| s.to_str())
          .unwrap_or("pasted-image.png")
          .to_string();
        let mime = mime_for_image(&bytes, &name).to_string();
        loaded = Some((bytes, name, mime));
      }
    }
    // Also support images copied as files in Explorer / Finder (`CF_HDROP`).
    if loaded.is_none() {
      for uri in nsh_core::element::clipboard_files().await {
        if let Some((file_uri, _)) = crate::clipboard_platform::image_uri_from_pasted_file_uri(&uri)
          && let Some(path) = crate::clipboard_platform::file_uri_to_local_path(&file_uri)
          && let Ok(bytes) = std::fs::read(&path)
          && !bytes.is_empty()
        {
          let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("pasted-image.png")
            .to_string();
          let mime = mime_for_image(&bytes, &name).to_string();
          loaded = Some((bytes, name, mime));
          break;
        }
      }
    }
    let Some((bytes, name, mime)) = loaded.filter(|(b, _, _)| !b.is_empty()) else {
      ctx_task.show_toast(t!("剪贴板中没有图片"));
      return;
    };
    replace_image_from_bytes(bridge, ctx_task, block_id, bytes, name, mime).await;
  });
}

#[cfg(target_arch = "wasm32")]
pub fn paste_clipboard_image_over(
  _bridge: Rc<MicaDocumentBridge>,
  _block_id: String,
  ctx: ImageContext,
) {
  ctx.show_toast(t!("请直接按 Ctrl+V 粘贴图片"));
}

/// If the editor's current selection is a collapsed caret (or single-block selection)
/// sitting directly on an `image` block, return `(block_index, block_id, ResolvedImage)`.
pub fn selected_single_image_block(
  bridge: &MicaDocumentBridge,
  ctx: &ImageContext,
) -> Option<(usize, String, ResolvedImage)> {
  let sel = bridge.selection()?;
  if sel.is_multi_node() {
    return None;
  }
  let idx = sel.focus_pos().node;
  let blk = bridge.block_at(idx)?;
  if blk.kind != "image" {
    return None;
  }
  let resolved = resolve_image_block(&blk, ctx);
  Some((idx, blk.id, resolved))
}

/// Maximum number of external images auto-rehosted from a single rich paste
/// (prevents flooding connections on giant web captures; remaining images keep
/// their URLs and can still be rehosted individually).
const MAX_AUTO_REHOST_PER_PASTE: usize = 20;

/// Snapshot all current `image` block IDs in `bridge` prior to a paste so we
/// can identify newly pasted external image blocks afterward.
pub fn snapshot_image_block_ids(bridge: &MicaDocumentBridge) -> std::collections::HashSet<String> {
  (0..bridge.block_len())
    .filter_map(|i| bridge.block_at(i))
    .filter(|b| b.kind == "image")
    .map(|b| b.id)
    .collect()
}

/// Collect `(block_id, external_url)` pairs for newly pasted `image` blocks
/// that have no `file_id`, point to an external `http(s)://` URL, and are not
/// already blob links belonging to `ws_id`.
pub fn collect_new_external_image_blocks(
  bridge: &MicaDocumentBridge,
  before_ids: &std::collections::HashSet<String>,
  origin: &str,
  ws_id: Uuid,
) -> Vec<(String, String)> {
  let mut out = Vec::new();
  for i in 0..bridge.block_len() {
    if out.len() >= MAX_AUTO_REHOST_PER_PASTE {
      break;
    }
    let Some(blk) = bridge.block_at(i) else {
      continue;
    };
    if blk.kind != "image" || before_ids.contains(&blk.id) {
      continue;
    }
    let has_file_id = blk
      .data
      .get("file_id")
      .and_then(|v| v.as_str())
      .is_some_and(|s| !s.trim().is_empty());
    if has_file_id {
      continue;
    }
    let Some(url) = blk
      .data
      .get("url")
      .and_then(|v| v.as_str())
      .map(str::trim)
      .filter(|u| is_http_url(u))
    else {
      continue;
    };
    if parse_mica_blob_link(url, origin).is_some_and(|(link_ws, ..)| link_ws == ws_id) {
      continue;
    }
    out.push((blk.id, url.to_string()));
  }
  out
}

/// After pasting rich HTML or Markdown, auto-rehost any newly inserted external
/// image blocks when the user's「转存网络图片」setting is enabled.
pub fn rehost_new_pasted_external_images(
  bridge: &Rc<MicaDocumentBridge>,
  ctx: &ImageContext,
  before_ids: &std::collections::HashSet<String>,
) -> usize {
  if !ctx.rehost_images.get_untracked() {
    return 0;
  }
  let origin = ctx.effective_cloud_origin().unwrap_or_default();
  let ws_id = ctx.active_workspace_id.get_untracked();
  let targets = collect_new_external_image_blocks(bridge, before_ids, &origin, ws_id);
  let count = targets.len();
  for (block_id, url) in targets {
    rehost_external_image_block(bridge.clone(), ctx.clone(), block_id, url);
  }
  count
}

/// If `text` is a bare external image URL pasted while `rehost_images` is enabled,
/// recognize and upload/re-host it asynchronously (also reusing same-workspace Mica blob links).
pub fn try_handle_pasted_image_url(
  raw_text: &str,
  bridge: &Rc<MicaDocumentBridge>,
  ctx: &ImageContext,
) -> bool {
  let trimmed = raw_text.trim();
  if trimmed.contains('\n') || !is_http_url(trimmed) {
    return false;
  }
  let origin = ctx.effective_cloud_origin().unwrap_or_default();
  let ws_id = ctx.active_workspace_id.get_untracked();
  // A file of this workspace is not external: the paste itself reuses it.
  if parse_mica_blob_link(trimmed, &origin).is_some_and(|(link_ws, ..)| link_ws == ws_id) {
    return false;
  }
  // 「转存网络图片」: an external image link becomes an image block and is
  // re-hosted into Mica storage. Off (or not image-shaped) falls through to the
  // normal paste, which keeps it as a standard external Markdown link.
  if ctx.rehost_images.get_untracked() && looks_like_image_url(trimmed) {
    if let Some(new_id) = insert_external_image_block(bridge, trimmed) {
      rehost_external_image_block(bridge.clone(), ctx.clone(), new_id, trimmed.to_string());
    }
    return true;
  }
  false
}

/// Insert an image block pointing at external `url` and return its block id.
fn insert_external_image_block(bridge: &MicaDocumentBridge, url: &str) -> Option<String> {
  let image_ids_with_url = |br: &MicaDocumentBridge| -> Vec<String> {
    (0..br.block_len())
      .filter_map(|i| br.block_at(i))
      .filter(|b| b.kind == "image" && b.data.get("url").and_then(|u| u.as_str()) == Some(url))
      .map(|b| b.id)
      .collect()
  };
  let before = image_ids_with_url(bridge);
  bridge.insert_image_block(
    None,
    Some(url.to_string()),
    infer_filename_from_url(url),
    "",
  );
  image_ids_with_url(bridge)
    .into_iter()
    .find(|id| !before.contains(id))
}

/// `true` when the URL path ends in a raster/vector image extension.
fn looks_like_image_url(url: &str) -> bool {
  crate::editor_bridge::is_bare_image_url(url)
}

pub(crate) fn find_block_index_by_id(bridge: &MicaDocumentBridge, block_id: &str) -> Option<usize> {
  let count = bridge.block_len();
  (0..count).find(|&i| bridge.block_at(i).is_some_and(|b| b.id == block_id))
}

fn normalize_image_filename(raw: &str, mime: &str) -> String {
  let trimmed = raw.trim();
  let ext = match mime {
    "image/jpeg" => "jpg",
    "image/gif" => "gif",
    "image/webp" => "webp",
    "image/bmp" => "bmp",
    "image/svg+xml" => "svg",
    _ => "png",
  };
  if trimmed.is_empty() {
    return format!("image.{ext}");
  }
  if trimmed.contains('.') {
    trimmed.to_string()
  } else {
    format!("{trimmed}.{ext}")
  }
}

// ── Image Block Renderer (1:1 v0.14.11 Parity) ───────────────────────────────

fn compute_display_dimensions(
  natural: Option<(f32, f32)>,
  explicit_w: Option<f32>,
  max_content_w: f32,
) -> (f32, f32) {
  let cap_w = max_content_w.clamp(220.0, 960.0);
  let max_h = 520.0_f32;
  if let Some((nw, nh)) = natural
    && nw > 1.0
    && nh > 1.0
  {
    if let Some(w) = explicit_w {
      let cw = w.clamp(80.0, cap_w);
      let ch = (cw * nh / nw).clamp(48.0, 960.0);
      return (cw, ch);
    }
    let scale = (cap_w / nw).min(max_h / nh).min(1.0);
    return (
      (nw * scale).clamp(80.0, cap_w),
      (nh * scale).clamp(48.0, max_h),
    );
  }
  let w = explicit_w.unwrap_or(360.0).clamp(80.0, cap_w);
  (w, 220.0)
}

pub fn render_image_block_view(
  env: &BlockRenderEnv,
  at: Position,
  block: EditorBlock,
) -> impl IntoElement {
  let dark_mode = env.dark_mode;
  let bridge = env.bridge.clone();
  let lightbox = env.lightbox;
  let img_ctx = env.image_ctx.clone();
  let page_width = env.page_width;
  let marquee_selected = env.marquee_selected;
  let editor_focused = env.editor_focused;
  let caret_blink_on = env.caret_blink_on;
  let focused_code = env.focused_code_block;
  let focused_cell = env.focused_table_cell;
  let table_sel = env.table_selection;
  let table_drag = env.table_drag_anchor;
  let drag_anchor = env.drag_anchor;
  let blank_marquee_ready = env.body_blank_marquee_ready;
  let marquee_origin_page = env.marquee_origin_page;
  let sink_clear_rev = env.sink_clear_rev;
  let last_click = env.last_click;
  let last_ptr_touch = env.last_pointer_is_touch;

  let copied_flash = signal(false);
  let copied_gen = signal(0u64);
  let load_failed = signal(false);

  // Live block index helper matching `block_views::live_index`.
  let live_idx = move || crate::block_views::live_index(at);

  let block_id = block.id.clone();
  let hovered_sig = img_ctx.hovered_block;
  let bid_is_hov = block_id.clone();
  let is_hovered = move || hovered_sig.get().as_deref() == Some(bid_is_hov.as_str());
  let mut resolved = resolve_image_block(&block, &img_ctx);
  if resolved.display_uri.is_empty()
    && let (Some(fid), Some(meta)) = (resolved.file_id.clone(), resolved.e2ee_file.clone())
  {
    let ws_id = img_ctx.active_workspace_id.get_untracked();
    ensure_e2ee_image_decrypted(img_ctx.clone(), ws_id, fid, meta);
    resolved = resolve_image_block(&block, &img_ctx);
  }
  maybe_auto_upload_local_image(
    bridge.clone(),
    img_ctx.clone(),
    block_id.clone(),
    resolved.clone(),
  );
  let align = block
    .data
    .get("align")
    .and_then(Value::as_str)
    .unwrap_or("left")
    .to_string();
  let stored_width = block
    .data
    .get("width")
    .and_then(Value::as_f64)
    .map(|v| (v as f32).clamp(80.0, 960.0));

  // Initial natural size from in-memory cache; uncached local `file://` headers
  // are probed off the UI thread so virtual scrolling never blocks on disk IO.
  let init_natural: Option<(f32, f32)> = img_ctx
    .natural_sizes
    .borrow()
    .get(&resolved.display_uri)
    .copied();
  let natural_size: Signal<Option<(f32, f32)>> = signal(init_natural);
  #[cfg(not(target_arch = "wasm32"))]
  if init_natural.is_none()
    && crate::clipboard_platform::file_uri_to_local_path(&resolved.display_uri).is_some()
  {
    let uri_bg = resolved.display_uri.clone();
    let natural_cache = img_ctx.natural_sizes.clone();
    img_ctx.spawn(async move {
      let uri_key = uri_bg.clone();
      if let Some((w, h)) =
        mica_client::net::run_blocking(move || probe_local_image_dimensions(&uri_bg)).await
      {
        let sz = (w as f32, h as f32);
        natural_cache.borrow_mut().insert(uri_key, sz);
        let _ = natural_size.try_set(Some(sz));
      }
    });
  }

  // Resize handle drag state (preview width locally, commit `data.width` on release).
  let resize_preview_w: Signal<Option<f32>> = signal(None);
  let resize_dragging = signal(false);
  let resize_start_x = signal(0.0_f32);
  let resize_start_w = signal(360.0_f32);

  // Whether this image block is currently selected (collapsed caret on block or range selection).
  let sel_sig = bridge.selection_signal();
  let is_selected = move || {
    let idx = live_idx();
    if let Some((lo, hi)) = marquee_selected.get()
      && idx >= lo
      && idx <= hi
    {
      return true;
    }
    sel_sig.get().is_some_and(|s| {
      let a = s.start_pos().node;
      let b = s.end_pos().node;
      idx >= a && idx <= b
    })
  };

  // Whether the editor's active collapsed caret currently sits on this image block
  // (shows a blinking vertical caret right next to the image's right edge so pressing
  // Enter naturally inserts a new paragraph line below).
  let is_caret_on_image = computed(move || {
    if !editor_focused.get() || marquee_selected.get().is_some() {
      return false;
    }
    let idx = live_idx();
    sel_sig
      .get()
      .is_some_and(|s| s.is_collapsed() && s.focus_pos().node == idx)
  });

  let br_outer = bridge.clone();
  let bid_enter = block_id.clone();
  let bid_move = block_id.clone();
  let bid_leave = block_id.clone();
  let mut outer = view()
    .test_id("node-view-image")
    .focusable(false)
    .w_full()
    .my_2()
    .cursor(Cursor::Text)
    .on_mouse_enter(move |_: &MouseEvent| {
      if hovered_sig.get_untracked().as_deref() != Some(bid_enter.as_str()) {
        hovered_sig.set(Some(bid_enter.clone()));
      }
    })
    .on_mouse_move(move |_: &MouseEvent| {
      if hovered_sig.get_untracked().as_deref() != Some(bid_move.as_str()) {
        hovered_sig.set(Some(bid_move.clone()));
      }
    })
    .on_mouse_leave(move |_: &MouseEvent| {
      if hovered_sig.get_untracked().as_deref() == Some(bid_leave.as_str()) {
        hovered_sig.set(None);
      }
    })
    .on_press_down(move |_: &PressEvent| {
      if last_ptr_touch.get_untracked() {
        return;
      }
      focused_code.set(None);
      focused_cell.set(None);
      table_sel.set(None);
      table_drag.set(None);
      marquee_selected.set(None);
      drag_anchor.set(None);
      blank_marquee_ready.set(false);
      marquee_origin_page.set(None);
      sink_clear_rev.update(|v| *v = v.wrapping_add(1));
      editor_focused.set(true);
      let idx = live_idx();
      br_outer.set_selection(DocSelection::caret(idx, 0));
      br_outer.request_focus();
    });
  outer = match align.as_str() {
    "center" => outer.items_center(),
    "right" => outer.items_end(),
    _ => outer.items_start(),
  };

  let is_external = resolved.is_external();
  let is_e2ee = resolved.is_e2ee();
  let external_host = resolved.external_host();
  let display_uri = resolved.display_uri.clone();
  let caption_text = resolved.caption.clone();
  let caption_display = caption_text.clone();
  let caption_for_btn = caption_text.clone();
  let bid_cap = block_id.clone();
  let bid_ctx = block_id.clone();
  let resolved_ctx = resolved.clone();
  let ctx_menu_sig = img_ctx.context_menu;
  let cap_edit_sig = img_ctx.caption_edit;
  let br_ctx = bridge.clone();
  let br_resize = bridge.clone();

  let body: AnyElement = if display_uri.is_empty() && is_e2ee {
    let e2ee_fid = resolved.file_id.clone().unwrap_or_default();
    let img_ctx_dec = img_ctx.clone();
    let alt_zoom_dec = caption_text.clone();
    let bid_zoom_dec = block_id.clone();
    let res_zoom_base = resolved.clone();
    let br_click_dec = bridge.clone();
    let sizes_cache_dec = img_ctx.natural_sizes.clone();
    dynamic(move || {
      let _ = img_ctx_dec.decrypted_e2ee_rev.get();
      let uri_opt = img_ctx_dec
        .decrypted_e2ee_images
        .borrow()
        .get(&e2ee_fid)
        .cloned();
      let Some(uri_ready) = uri_opt else {
        return view()
          .test_id("e2ee-image-decrypting")
          .w(px(360.0))
          .h(px(120.0))
          .items_center()
          .justify_center()
          .child(
            text("🔒 正在本地解密图片…")
              .text_size(px(13.0))
              .text_color(move || palette(dark_mode.get()).text_muted),
          )
          .into_element();
      };
      let uri_zoom = uri_ready.clone();
      let uri_cache = uri_ready.clone();
      let alt_z = alt_zoom_dec.clone();
      let bid_z = bid_zoom_dec.clone();
      let mut res_z = res_zoom_base.clone();
      res_z.display_uri = uri_ready.clone();
      let br_c = br_click_dec.clone();
      let sc = sizes_cache_dec.clone();
      button()
        .test_id("image-preview-btn")
        .accessibility_label(ui("单击选中加密图片，双击放大查看"))
        .relative()
        .cursor(Cursor::Pointer)
        .on_press(move || {
          marquee_selected.set(None);
          let is_touch = last_ptr_touch.get_untracked();
          editor_focused.set(!is_touch);
          let idx = live_idx();
          br_c.set_selection(DocSelection::caret(idx, 0));
          if !is_touch {
            br_c.request_focus();
          }
          let now_ms = crate::touch_selection::now_ms();
          let (prev_idx, _prev_off, prev_t, prev_clicks) = last_click.get_untracked();
          let next_clicks = if prev_idx == idx && (now_ms - prev_t).abs() < 420.0 {
            prev_clicks.saturating_add(1)
          } else {
            1
          };
          last_click.set((idx, 0, now_ms, next_clicks));
          if next_clicks >= 2 {
            last_click.set((idx, 0, 0.0, 0));
            lightbox.set(Some(LightboxContent::Image {
              url: uri_zoom.clone(),
              alt: alt_z.clone(),
              natural_size: natural_size.get_untracked(),
              block_id: Some(bid_z.clone()),
              resolved: Some(Box::new(res_z.clone())),
            }));
          }
        })
        .child(
          image(ImageSrc::from(uri_ready))
            .w(move || {
              let max_w = (page_width.get() - 48.0).clamp(240.0, 920.0);
              let w_opt = resize_preview_w.get().or(stored_width);
              let (w, _) = compute_display_dimensions(natural_size.get(), w_opt, max_w);
              px(w)
            })
            .h(move || {
              let max_w = (page_width.get() - 48.0).clamp(240.0, 920.0);
              let w_opt = resize_preview_w.get().or(stored_width);
              let (_, h) = compute_display_dimensions(natural_size.get(), w_opt, max_w);
              px(h)
            })
            .on_load(move |sz: &Size<DevicePixels>| {
              let w = sz.width.0 as f32;
              let h = sz.height.0 as f32;
              if w > 1.0 && h > 1.0 {
                load_failed.set(false);
                sc.borrow_mut().insert(uri_cache.clone(), (w, h));
                if natural_size.get_untracked() != Some((w, h)) {
                  natural_size.set(Some((w, h)));
                }
              }
            }),
        )
        .child(
          view()
            .test_id("e2ee-image-badge")
            .absolute()
            .top(px(8.0))
            .left(px(8.0))
            .px(px(6.0))
            .py(px(2.0))
            .rounded(px(4.0))
            .bg(move || palette(dark_mode.get()).backdrop)
            .pointer_events(PointerEvents::None)
            .child(
              text("🔒 端到端加密")
                .text_size(px(10.5))
                .text_color(nsh_core::color::white()),
            ),
        )
        .into_element()
    })
    .into_element()
  } else if display_uri.is_empty() {
    view()
      .w(px(360.0))
      .h(px(120.0))
      .items_center()
      .justify_center()
      .child(
        text("图片地址为空")
          .text_size(px(13.0))
          .text_color(move || palette(dark_mode.get()).text_muted),
      )
      .into_element()
  } else {
    let uri_img = display_uri.clone();
    let uri_zoom = display_uri.clone();
    let uri_cache = display_uri.clone();
    let alt_zoom = caption_text.clone();
    let bid_zoom = block_id.clone();
    let res_zoom = resolved.clone();
    let sizes_cache = img_ctx.natural_sizes.clone();
    let br_click = bridge.clone();
    let fail_host = external_host.clone();

    button()
      .test_id("image-preview-btn")
      .accessibility_label(ui("单击选中图片，双击放大查看"))
      .relative()
      .cursor(Cursor::Pointer)
      .on_press(move || {
        marquee_selected.set(None);
        let is_touch = last_ptr_touch.get_untracked();
        editor_focused.set(!is_touch);
        let idx = live_idx();
        br_click.set_selection(DocSelection::caret(idx, 0));
        if !is_touch {
          br_click.request_focus();
        }
        // Double-click detection (matching `v0.14.11`: single click selects, double click zooms).
        let now_ms = crate::touch_selection::now_ms();
        let (prev_idx, _prev_off, prev_t, prev_clicks) = last_click.get_untracked();
        let next_clicks = if prev_idx == idx && (now_ms - prev_t).abs() < 420.0 {
          prev_clicks.saturating_add(1)
        } else {
          1
        };
        last_click.set((idx, 0, now_ms, next_clicks));
        if next_clicks >= 2 {
          last_click.set((idx, 0, 0.0, 0));
          lightbox.set(Some(LightboxContent::Image {
            url: uri_zoom.clone(),
            alt: alt_zoom.clone(),
            natural_size: natural_size.get_untracked(),
            block_id: Some(bid_zoom.clone()),
            resolved: Some(Box::new(res_zoom.clone())),
          }));
        }
      })
      .child(
        image(ImageSrc::from(uri_img))
          .w(move || {
            let max_w = (page_width.get() - 48.0).clamp(240.0, 920.0);
            let w_opt = resize_preview_w.get().or(stored_width);
            let (w, _) = compute_display_dimensions(natural_size.get(), w_opt, max_w);
            px(w)
          })
          .h(move || {
            let max_w = (page_width.get() - 48.0).clamp(240.0, 920.0);
            let w_opt = resize_preview_w.get().or(stored_width);
            let (_, h) = compute_display_dimensions(natural_size.get(), w_opt, max_w);
            px(h)
          })
          .on_load(move |sz: &Size<DevicePixels>| {
            let w = sz.width.0 as f32;
            let h = sz.height.0 as f32;
            if w > 1.0 && h > 1.0 {
              load_failed.set(false);
              sizes_cache.borrow_mut().insert(uri_cache.clone(), (w, h));
              if natural_size.get_untracked() != Some((w, h)) {
                natural_size.set(Some((w, h)));
              }
            }
          })
          .on_error(move |_msg: &str| {
            load_failed.set(true);
          }),
      )
      // Graceful broken-image overlay when network/external/local-only image fails to load.
      .child(when(move || load_failed.get(), {
        let is_local_only = !resolved.is_cloud_stored
          && !is_external
          && !display_uri.is_empty()
          && !display_uri.starts_with("data:");
        let host_label = if is_external && !fail_host.is_empty() {
          tf!(
            "无法加载外链图片（{fail_host}）",
            "Could not load the external image ({fail_host})"
          )
        } else if is_local_only {
          t!("该图片仅保存在原设备本地，请在原桌面端打开此页以自动同步到云端").to_string()
        } else {
          t!("图片加载失败").to_string()
        };
        move || {
          view()
            .absolute()
            .inset_0()
            .items_center()
            .justify_center()
            .bg(move || palette(dark_mode.get()).code_bg)
            .px_3()
            .child(
              text(host_label.clone())
                .text_size(px(12.5))
                .text_color(move || palette(dark_mode.get()).text_muted),
            )
        }
      }))
      // External-link / E2EE top-left badge.
      .child(when(
        move || is_external || is_e2ee,
        move || {
          view()
            .test_id(if is_e2ee {
              "e2ee-image-badge"
            } else {
              "external-image-badge"
            })
            .absolute()
            .top(px(8.0))
            .left(px(8.0))
            .px(px(6.0))
            .py(px(2.0))
            .rounded(px(4.0))
            .bg(move || palette(dark_mode.get()).backdrop)
            .pointer_events(PointerEvents::None)
            .child(
              text(if is_e2ee {
                "🔒 端到端加密"
              } else {
                "外链"
              })
              .text_size(px(11.0))
              .text_color(nsh_core::color::white()),
            )
        },
      ))
      .into_element()
  };

  let url_expand = display_uri.clone();
  let alt_expand = caption_text.clone();
  let bid_expand = block_id.clone();
  let res_expand = resolved.clone();
  let resolved_copy = resolved.clone();
  let ctx_copy = img_ctx.clone();
  let br_align = bridge.clone();
  let br_tb_more = bridge.clone();
  let bid_tb_cap = block_id.clone();
  let bid_tb_more = block_id.clone();
  let resolved_tb_more = resolved.clone();
  let cap_tb_init = caption_text.clone();
  let align_ctx = align.clone();

  let card = view()
    .test_id("image-card")
    .relative()
    .rounded(px(8.0))
    .overflow_hidden()
    .border_2()
    .border_color(move || {
      let p = palette(dark_mode.get());
      if is_selected() {
        p.accent
      } else {
        p.border_subtle
      }
    })
    .bg(move || palette(dark_mode.get()).surface_raised)
    .on_context_menu(move |e: &ContextMenuEvent| {
      let idx = live_idx();
      editor_focused.set(true);
      br_ctx.set_selection(DocSelection::caret(idx, 0));
      ctx_menu_sig.set(Some(ImageContextMenuState {
        block_id: bid_ctx.clone(),
        block_index: idx,
        resolved: resolved_ctx.clone(),
        align: align_ctx.clone(),
        x: e.page_position.x.0.max(8.0),
        y: e.page_position.y.0.max(8.0),
      }));
    })
    .child(body)
    // Compact dark-glass icon hover toolbar (放大 / 复制 / 对齐 / 图注 / ⋯).
    .child(when(
      {
        let is_h = is_hovered.clone();
        move || is_h() || resize_dragging.get()
      },
      {
        let align_cur = align.clone();
        let has_caption = !cap_tb_init.trim().is_empty();
        let has_zoom_url = !url_expand.is_empty();
        move || {
          let br_a = br_align.clone();
          let br_m = br_tb_more.clone();
          let res_cp = resolved_copy.clone();
          let res_m = resolved_tb_more.clone();
          let c_cp = ctx_copy.clone();
          let bid_c = bid_tb_cap.clone();
          let bid_m = bid_tb_more.clone();
          let init_c = cap_tb_init.clone();
          let a_cur = align_cur.clone();
          let a_for_btn = align_cur.clone();
          let a_for_tip = align_cur.clone();
          let a_for_more = align_cur.clone();
          let next_align = match a_cur.as_str() {
            "left" => "center",
            "right" => "left",
            _ => "right",
          };
          let align_tip = match a_for_tip.as_str() {
            "left" => t!("左对齐（点击居中）"),
            "right" => t!("右对齐（点击左对齐）"),
            _ => t!("居中对齐（点击右对齐）"),
          };
          let more_anchor = signal((320.0_f32, 120.0_f32));

          view()
            .test_id("image-hover-toolbar")
            .absolute()
            .top(px(6.0))
            .right(px(6.0))
            .z_index(20)
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .p(px(3.0))
            .rounded(px(6.0))
            .bg(move || {
              if dark_mode.get() {
                rgba(0x181A_1EE0)
              } else {
                rgba(0x1E20_24CC)
              }
            })
            .border_1()
            .border_color(rgba(0xFFFF_FF26))
            .shadow_sm()
            .child(when(move || has_zoom_url, {
              let u2 = url_expand.clone();
              let a2 = alt_expand.clone();
              let bid2 = bid_expand.clone();
              let res2 = res_expand.clone();
              move || {
                let u3 = u2.clone();
                let a3 = a2.clone();
                let bid3 = bid2.clone();
                let res3 = res2.clone();
                with_tooltip(
                  img_toolbar_icon_btn(
                    "image-zoom-btn",
                    "全屏查看",
                    mica_icons::expand_fullscreen_icon("#F4F4F5"),
                    false,
                    move || {
                      hide_tooltip();
                      lightbox.set(Some(LightboxContent::Image {
                        url: u3.clone(),
                        alt: a3.clone(),
                        natural_size: natural_size.get_untracked(),
                        block_id: Some(bid3.clone()),
                        resolved: Some(Box::new(res3.clone())),
                      }));
                    },
                  ),
                  "全屏查看",
                )
              }
            }))
            .child(with_dynamic_tooltip(
              button()
                .test_id("image-copy-btn")
                .accessibility_label(ui("复制图片"))
                .w(px(24.0))
                .h(px(24.0))
                .rounded(px(4.0))
                .items_center()
                .justify_center()
                .hover(|s| s.bg(rgba(0xFFFF_FF26)))
                .on_press(move || {
                  hide_tooltip();
                  let r = res_cp.clone();
                  let c = c_cp.clone();
                  let next_gen = copied_gen.get_untracked().wrapping_add(1);
                  copied_gen.set(next_gen);
                  #[cfg(target_arch = "wasm32")]
                  if try_sync_web_clipboard_copy(&r, &c) {
                    copied_flash.set(true);
                    c.spawn(async move {
                      timer(Duration::from_millis(1600)).await;
                      if copied_gen.get_untracked() == next_gen {
                        copied_flash.set(false);
                      }
                    });
                    return;
                  }
                  let c_task = c.clone();
                  c.spawn(async move {
                    if copy_resolved_image_bitmap(&r, &c_task).await {
                      copied_flash.set(true);
                      timer(Duration::from_millis(1600)).await;
                      if copied_gen.get_untracked() == next_gen {
                        copied_flash.set(false);
                      }
                    }
                  });
                })
                .child(dynamic(move || {
                  if copied_flash.get() {
                    mica_icons::check_icon("#4ADE80").into_element()
                  } else {
                    mica_icons::copy_icon("#F4F4F5").into_element()
                  }
                })),
              move || {
                if copied_flash.get() {
                  t!("已复制")
                } else {
                  t!("复制图片")
                }
              },
            ))
            .child(with_tooltip(
              img_toolbar_icon_btn(
                "image-align-btn",
                align_tip,
                match a_for_btn.as_str() {
                  "left" => mica_icons::align_left_icon("#F4F4F5"),
                  "right" => mica_icons::align_right_icon("#F4F4F5"),
                  _ => mica_icons::align_center_icon("#F4F4F5"),
                },
                false,
                move || {
                  hide_tooltip();
                  br_a.update_block_data_attr_at(
                    live_idx(),
                    "align",
                    Value::String(next_align.into()),
                  );
                },
              ),
              align_tip,
            ))
            .child(with_tooltip(
              img_toolbar_icon_btn(
                "image-caption-btn",
                "编辑图注",
                mica_icons::caption_icon(if has_caption { "#93C5FD" } else { "#F4F4F5" }),
                has_caption,
                move || {
                  hide_tooltip();
                  cap_edit_sig.set(Some(ImageCaptionEditState {
                    block_id: bid_c.clone(),
                    block_index: live_idx(),
                    initial: init_c.clone(),
                  }));
                },
              ),
              "编辑图注",
            ))
            .child(with_tooltip(
              button()
                .test_id("image-more-btn")
                .accessibility_label(ui("更多"))
                .w(px(24.0))
                .h(px(24.0))
                .rounded(px(4.0))
                .items_center()
                .justify_center()
                .hover(|s| s.bg(rgba(0xFFFF_FF26)))
                .on_mouse_enter(move |e: &MouseEvent| {
                  more_anchor.set((
                    (e.page_position.x.0 - 186.0).max(8.0),
                    (e.page_position.y.0 + 18.0).max(8.0),
                  ));
                })
                .on_mouse_move(move |e: &MouseEvent| {
                  more_anchor.set((
                    (e.page_position.x.0 - 186.0).max(8.0),
                    (e.page_position.y.0 + 18.0).max(8.0),
                  ));
                })
                .on_press(move || {
                  hide_tooltip();
                  let idx = live_idx();
                  editor_focused.set(true);
                  br_m.set_selection(DocSelection::caret(idx, 0));
                  let (ax, ay) = more_anchor.get_untracked();
                  ctx_menu_sig.set(Some(ImageContextMenuState {
                    block_id: bid_m.clone(),
                    block_index: idx,
                    resolved: res_m.clone(),
                    align: a_for_more.clone(),
                    x: ax,
                    y: ay,
                  }));
                })
                .child(mica_icons::more_dots("#F4F4F5")),
              "更多",
            ))
        }
      },
    ))
    // Right-edge draggable resize handle (exact parity with v0.14.11).
    .child(when(
      {
        let is_h = is_hovered.clone();
        move || (is_h() || resize_dragging.get()) && !display_uri.is_empty()
      },
      move || {
        let br_r = br_resize.clone();
        view()
          .test_id("image-resize-handle")
          .absolute()
          .right(px(4.0))
          .top(relative(0.5))
          .mt(px(-20.0))
          .w(px(8.0))
          .h(px(40.0))
          .rounded(px(4.0))
          .bg(move || palette(dark_mode.get()).backdrop)
          .border_1()
          .border_color(nsh_core::color::white())
          .cursor(Cursor::ColResize)
          .z_index(21)
          .claim_touches(TouchClaim::on_start())
          .keep_touches(true)
          .on_responder_grant(move |e: &ResponderEvent| {
            let max_w = (page_width.get_untracked() - 48.0).clamp(240.0, 920.0);
            let (cur_w, _) = compute_display_dimensions(
              natural_size.get_untracked(),
              resize_preview_w.get_untracked().or(stored_width),
              max_w,
            );
            resize_dragging.set(true);
            resize_start_x.set(f32::from(e.page.x));
            resize_start_w.set(cur_w);
            resize_preview_w.set(Some(cur_w));
          })
          .on_responder_move(move |e: &ResponderEvent| {
            if !resize_dragging.get_untracked() {
              return;
            }
            let max_w = (page_width.get_untracked() - 48.0).clamp(240.0, 920.0);
            let dx = f32::from(e.page.x) - resize_start_x.get_untracked();
            let next_w = (resize_start_w.get_untracked() + dx).clamp(80.0, max_w);
            resize_preview_w.set(Some(next_w));
          })
          .on_responder_release(move |_: &ResponderEvent| {
            resize_dragging.set(false);
            if let Some(final_w) = resize_preview_w.get_untracked() {
              let rounded = final_w.round() as f64;
              br_r.update_block_data_attr_at(live_idx(), "width", Value::from(rounded));
            }
          })
      },
    ));

  let card_with_caret = view().flex_row().items_end().child(card).child(when(
    move || is_caret_on_image.get(),
    move || {
      view()
        .test_id("image-trailing-caret")
        .ml(px(4.0))
        .mb(px(2.0))
        .w(px(2.0))
        .h(px(22.0))
        .rounded(px(1.0))
        .pointer_events(PointerEvents::None)
        .bg(move || {
          if caret_blink_on.get() {
            palette(dark_mode.get()).accent
          } else {
            crate::block_views::TRANSPARENT_RGBA
          }
        })
    },
  ));

  outer.child(card_with_caret).child(when(
    move || !caption_display.trim().is_empty(),
    move || {
      let cap_label = caption_for_btn.clone();
      let bid_c = bid_cap.clone();
      let cap_init = caption_for_btn.clone();
      button()
        .pt_1()
        .on_press(move || {
          cap_edit_sig.set(Some(ImageCaptionEditState {
            block_id: bid_c.clone(),
            block_index: live_idx(),
            initial: cap_init.clone(),
          }));
        })
        .child(
          text(cap_label)
            .text_size(px(12.0))
            .text_color(move || palette(dark_mode.get()).text_muted),
        )
    },
  ))
}

fn img_toolbar_icon_btn(
  tid: &'static str,
  label: &'static str,
  icon: impl IntoElement,
  active: bool,
  on_press: impl Fn() + 'static,
) -> impl IntoElement {
  button()
    .test_id(tid)
    .accessibility_label(ui(label))
    .w(px(24.0))
    .h(px(24.0))
    .rounded(px(4.0))
    .items_center()
    .justify_center()
    .bg(if active {
      rgba(0xFFFF_FF2E)
    } else {
      crate::block_views::TRANSPARENT_RGBA
    })
    .hover(|s| s.bg(rgba(0xFFFF_FF26)))
    .on_press(on_press)
    .child(icon)
}

// ── Top-Level Image Context Menu, Caption Modal & Toast ──────────────────────

pub fn render_image_context_menu_overlay(
  ctx: ImageContext,
  bridge: Rc<MicaDocumentBridge>,
  lightbox: Signal<Option<LightboxContent>>,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  let menu_sig = ctx.context_menu;
  when(move || menu_sig.get().is_some(), {
    let ctx_o = ctx.clone();
    let br_o = bridge.clone();
    move || {
      let Some(state) = menu_sig.get() else {
        return view().into_element();
      };
      let status_label = if state.resolved.is_external() {
        tf!("外链 · {}", "External · {}", state.resolved.external_host())
      } else if state.resolved.is_cloud_stored {
        t!("Mica 云端公开存储").to_string()
      } else {
        t!("本地存储").to_string()
      };
      let is_ext = state.resolved.is_external();
      let ext_url = state.resolved.external_url.clone();
      let link_opt = state.resolved.link_url.clone();
      let display_uri = state.resolved.display_uri.clone();
      let caption_cur = state.resolved.caption.clone();
      let bid = state.block_id.clone();
      let bidx = state.block_index;

      let mut menu = view().w_full().child(
        view()
          .w_full()
          .px_3()
          .py(px(6.0))
          .border_b_1()
          .border_color(move || palette(dark_mode.get()).border_subtle)
          .child(
            text(status_label)
              .text_size(px(11.5))
              .text_color(move || palette(dark_mode.get()).text_faint),
          ),
      );

      // 1. 全屏查看
      if !display_uri.is_empty() {
        let u = display_uri.clone();
        let a = caption_cur.clone();
        let bid_fs = bid.clone();
        let res_fs = state.resolved.clone();
        let sizes = ctx_o.natural_sizes.clone();
        menu = menu.child(ctx_menu_row(
          "img-menu-fullscreen",
          "全屏查看",
          false,
          dark_mode,
          move || {
            menu_sig.set(None);
            let nat = sizes.borrow().get(&u).copied();
            lightbox.set(Some(LightboxContent::Image {
              url: u.clone(),
              alt: a.clone(),
              natural_size: nat,
              block_id: Some(bid_fs.clone()),
              resolved: Some(Box::new(res_fs.clone())),
            }));
          },
        ));
      }

      // 2. 编辑图注
      {
        let cap_sig = ctx_o.caption_edit;
        let bid_c = bid.clone();
        let init_c = caption_cur.clone();
        menu = menu.child(ctx_menu_row(
          "img-menu-caption",
          "编辑图注",
          false,
          dark_mode,
          move || {
            menu_sig.set(None);
            cap_sig.set(Some(ImageCaptionEditState {
              block_id: bid_c.clone(),
              block_index: bidx,
              initial: init_c.clone(),
            }));
          },
        ));
      }

      // 2b. 对齐方式（左 / 中 / 右）
      {
        let align_cur = state.align.clone();
        let align_btn = |tid: &'static str, key: &'static str, label: &'static str| {
          let active = align_cur == key;
          let br_a = br_o.clone();
          let bid_a = bid.clone();
          let icon_hex = if active {
            palette(dark_mode.get()).accent_hex
          } else {
            palette(dark_mode.get()).text_primary_hex
          };
          let icon = match key {
            "left" => mica_icons::align_left_icon(icon_hex),
            "right" => mica_icons::align_right_icon(icon_hex),
            _ => mica_icons::align_center_icon(icon_hex),
          };
          button()
            .test_id(tid)
            .accessibility_label(ui(label))
            .w(px(26.0))
            .h(px(24.0))
            .rounded(px(4.0))
            .items_center()
            .justify_center()
            .bg(move || {
              let p = palette(dark_mode.get());
              if active {
                p.accent_soft
              } else {
                crate::block_views::TRANSPARENT_RGBA
              }
            })
            .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
            .on_press(move || {
              menu_sig.set(None);
              let idx = find_block_index_by_id(&br_a, &bid_a).unwrap_or(bidx);
              br_a.update_block_data_attr_at(idx, "align", Value::String(key.into()));
            })
            .child(icon)
        };
        menu = menu.child(
          view()
            .w_full()
            .px_3()
            .py(px(4.0))
            .flex_row()
            .items_center()
            .justify_between()
            .child(
              text("对齐")
                .text_size(px(12.5))
                .text_color(move || palette(dark_mode.get()).text_muted),
            )
            .child(
              view()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .child(align_btn("img-menu-align-left", "left", t!("左对齐")))
                .child(align_btn("img-menu-align-center", "center", t!("居中对齐")))
                .child(align_btn("img-menu-align-right", "right", t!("右对齐"))),
            ),
        );
      }

      // 3. 替换图片…
      {
        let br_r = br_o.clone();
        let ctx_r = ctx_o.clone();
        let bid_r = bid.clone();
        menu = menu.child(ctx_menu_row(
          "img-menu-replace",
          "替换图片…",
          false,
          dark_mode,
          move || {
            menu_sig.set(None);
            pick_and_replace_image(br_r.clone(), ctx_r.clone(), bid_r.clone());
          },
        ));
      }

      // 4. 转存到 Mica (external only)
      if is_ext && let Some(eu) = ext_url {
        let br_h = br_o.clone();
        let ctx_h = ctx_o.clone();
        let bid_h = bid.clone();
        menu = menu.child(ctx_menu_row(
          "img-menu-rehost",
          "转存到 Mica",
          false,
          dark_mode,
          move || {
            menu_sig.set(None);
            rehost_external_image_block(br_h.clone(), ctx_h.clone(), bid_h.clone(), eu.clone());
          },
        ));
      }

      menu = menu.child(ctx_menu_divider(dark_mode));

      // 5. 复制图片 (bitmap)
      {
        let res_cp = state.resolved.clone();
        let ctx_cp = ctx_o.clone();
        menu = menu.child(ctx_menu_row(
          "img-menu-copy",
          "复制图片",
          false,
          dark_mode,
          move || {
            menu_sig.set(None);
            copy_image_from_user_action(res_cp.clone(), ctx_cp.clone());
          },
        ));
      }

      // 6. 剪切图片
      {
        let res_ct = state.resolved.clone();
        let ctx_ct = ctx_o.clone();
        let br_ct = br_o.clone();
        let bid_ct = bid.clone();
        menu = menu.child(ctx_menu_row(
          "img-menu-cut",
          "剪切图片",
          false,
          dark_mode,
          move || {
            menu_sig.set(None);
            cut_image_block(
              br_ct.clone(),
              bid_ct.clone(),
              res_ct.clone(),
              ctx_ct.clone(),
            );
          },
        ));
      }

      // 7. 粘贴替换 (Desktop only, matching v0.14.11)
      #[cfg(not(target_arch = "wasm32"))]
      {
        let br_pr = br_o.clone();
        let ctx_pr = ctx_o.clone();
        let bid_pr = bid.clone();
        menu = menu.child(ctx_menu_row(
          "img-menu-paste-replace",
          "粘贴替换",
          false,
          dark_mode,
          move || {
            menu_sig.set(None);
            paste_clipboard_image_over(br_pr.clone(), bid_pr.clone(), ctx_pr.clone());
          },
        ));
      }

      // 8. 复制链接 / 在浏览器打开
      if let Some(link) = link_opt {
        let l1 = link.clone();
        let ctx_l = ctx_o.clone();
        menu = menu.child(ctx_menu_row(
          "img-menu-copy-link",
          "复制链接",
          false,
          dark_mode,
          move || {
            menu_sig.set(None);
            drop(set_clipboard_text(l1.clone()));
            ctx_l.show_toast(if is_ext {
              t!("已复制原图链接")
            } else {
              t!("已复制图片公开链接")
            });
          },
        ));
        if is_http_url(&link) {
          let l2 = link;
          menu = menu.child(ctx_menu_row(
            "img-menu-open-browser",
            "在浏览器打开",
            false,
            dark_mode,
            move || {
              menu_sig.set(None);
              drop(open_url(&l2));
            },
          ));
        }
      }

      // 9. 下载图片
      {
        let res_dl = state.resolved.clone();
        let ctx_dl = ctx_o.clone();
        menu = menu.child(ctx_menu_row(
          "img-menu-download",
          "下载图片",
          false,
          dark_mode,
          move || {
            menu_sig.set(None);
            download_image_block(res_dl.clone(), ctx_dl.clone());
          },
        ));
      }

      menu = menu.child(ctx_menu_divider(dark_mode));

      // 10. 删除
      {
        let br_d = br_o.clone();
        let bid_d = bid;
        menu = menu.child(ctx_menu_row(
          "img-menu-delete",
          "删除",
          true,
          dark_mode,
          move || {
            menu_sig.set(None);
            if let Some(idx) = find_block_index_by_id(&br_d, &bid_d) {
              br_d.delete_block_at(idx);
            }
          },
        ));
      }

      let panel = view()
        .test_id("image-context-menu")
        .w(px(210.0))
        .py_1()
        .rounded(px(8.0))
        .border_1()
        .border_color(move || palette(dark_mode.get()).border_normal)
        .bg(move || palette(dark_mode.get()).surface_overlay)
        .shadow_md()
        .child(menu_rows(menu));
      menu_at_pointer(state.x, state.y, panel, move || menu_sig.set(None)).into_element()
    }
  })
}

fn ctx_menu_row(
  tid: &'static str,
  label: &'static str,
  danger: bool,
  dark_mode: Signal<bool>,
  on_press: impl Fn() + 'static,
) -> impl IntoElement {
  crate::floating_menu::menu_item(tid, t!(label), danger, dark_mode, on_press)
}

fn ctx_menu_divider(dark_mode: Signal<bool>) -> impl IntoElement {
  crate::floating_menu::menu_divider(dark_mode)
}

pub fn render_image_caption_modal(
  ctx: ImageContext,
  bridge: Rc<MicaDocumentBridge>,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  let cap_sig = ctx.caption_edit;
  when(move || cap_sig.get().is_some(), {
    let br_o = bridge.clone();
    move || {
      let Some(st) = cap_sig.get() else {
        return view().into_element();
      };
      let draft = signal(st.initial.clone());
      let bid_save = st.block_id.clone();
      let bidx_fallback = st.block_index;
      let br_save = br_o.clone();
      let commit = move || {
        let val = draft.get_untracked().trim().to_string();
        let target_idx = find_block_index_by_id(&br_save, &bid_save).unwrap_or(bidx_fallback);
        let attr = if val.is_empty() {
          Value::Null
        } else {
          Value::String(val)
        };
        br_save.update_block_data_attr_at(target_idx, "caption", attr);
        cap_sig.set(None);
      };
      let commit_submit = commit.clone();
      let close = move || cap_sig.set(None);

      overlay()
        .child(
          view()
            .absolute()
            .inset_0()
            .z_index(85)
            .items_center()
            .justify_center()
            .bg(move || palette(dark_mode.get()).backdrop)
            .child(
              button()
                .accessibility_label(ui("取消编辑图注"))
                .absolute()
                .inset_0()
                .on_press(close),
            )
            .child(
              view()
                .w(px(380.0))
                .p_4()
                .gap_3()
                .rounded(px(10.0))
                .border_1()
                .border_color(move || palette(dark_mode.get()).border_normal)
                .bg(move || palette(dark_mode.get()).surface_overlay)
                .shadow_md()
                .z_index(86)
                .child(
                  text("编辑图片说明")
                    .text_size(px(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || palette(dark_mode.get()).text_primary),
                )
                .child(
                  input()
                    .test_id("image-caption-input")
                    .auto_focus(true)
                    .placeholder(ui("输入图注内容（留空清除）"))
                    .submit_behavior(SubmitBehavior::Submit)
                    .w_full()
                    .h(px(34.0))
                    .px_3()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(move || palette(dark_mode.get()).border_normal)
                    .bg(move || palette(dark_mode.get()).surface_base)
                    .text_size(px(13.0))
                    .text_color(move || palette(dark_mode.get()).text_primary)
                    .value(move || draft.get())
                    .on_change(move |v: &str| draft.set(v.to_owned()))
                    .on_submit(move |_: &str| commit_submit()),
                )
                .child(
                  view()
                    .w_full()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .child(
                      button()
                        .px_3()
                        .py_1()
                        .rounded(px(6.0))
                        .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                        .on_press(close)
                        .child(
                          text("取消")
                            .text_size(px(12.5))
                            .text_color(move || palette(dark_mode.get()).text_muted),
                        ),
                    )
                    .child(
                      button()
                        .test_id("image-caption-save")
                        .px_3()
                        .py_1()
                        .rounded(px(6.0))
                        .bg(move || palette(dark_mode.get()).accent)
                        .on_press(commit)
                        .child(
                          text("保存")
                            .text_size(px(12.5))
                            .text_color(nsh_core::color::white()),
                        ),
                    ),
                ),
            ),
        )
        .into_element()
    }
  })
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  fn with_runtime(f: impl FnOnce()) {
    let rt = nsh_core::element::Runtime::default();
    let _g = rt.enter();
    f();
  }

  fn image_urls(br: &MicaDocumentBridge) -> Vec<String> {
    (0..br.block_len())
      .filter_map(|i| br.block_at(i))
      .filter(|b| b.kind == "image")
      .filter_map(|b| {
        b.data
          .get("url")
          .and_then(|u| u.as_str())
          .map(str::to_string)
      })
      .collect()
  }

  #[test]
  fn rehost_switch_decides_whether_a_pasted_image_link_becomes_an_image_block() {
    with_runtime(|| {
      let url = "https://cdn.example.test/a/photo.png?x=1";
      let ctx = ImageContext::offline_default();
      ctx.rehost_images.set(false);
      let off = MicaDocumentBridge::from_markdown("hello");
      assert!(!try_handle_pasted_image_url(url, &off, &ctx));
      assert!(image_urls(&off).is_empty());

      // On: the link becomes an image block (the async re-host upload is
      // started from there and needs the app executor, so it is not run here).
      let on = MicaDocumentBridge::from_markdown("hello");
      let id = insert_external_image_block(&on, url).expect("image block inserted");
      assert_eq!(image_urls(&on), vec![url.to_string()]);
      assert!(
        (0..on.block_len())
          .filter_map(|i| on.block_at(i))
          .any(|b| b.id == id && b.kind == "image")
      );

      // A non-image link is never turned into an image, switch or not.
      assert!(!try_handle_pasted_image_url(
        "https://example.test/page",
        &on,
        &ctx
      ));
    });
  }

  #[test]
  fn image_url_detection_ignores_query_and_case() {
    assert!(looks_like_image_url("https://x.test/a.JPG?w=2#f"));
    assert!(looks_like_image_url("http://x.test/a.webp"));
    assert!(!looks_like_image_url("https://x.test/png"));
    assert!(!looks_like_image_url("https://x.test/a.png.html"));
  }

  #[test]
  fn resolve_cloud_file_id_builds_permanent_blob_url() {
    with_runtime(|| {
      let ws = Uuid::parse_str("11111111-2222-3333-4444-555555555555").unwrap();
      let fid = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
      let ctx = ImageContext::new(
        signal(true),
        signal("https://mica.cloudcele.com".to_string()),
        signal(ws),
        signal(None),
        Rc::new(RefCell::new(CloudConnector::new(Default::default()))),
        signal(true),
      );
      let mut blk = EditorBlock::new("img-1", "image", "");
      blk.data = json!({ "file_id": fid, "name": "cx8-label.png", "caption": "B300 标签" });

      let resolved = resolve_image_block(&blk, &ctx);
      assert_eq!(resolved.file_id.as_deref(), Some(fid));
      assert!(resolved.is_cloud_stored);
      assert!(!resolved.is_external());
      assert_eq!(resolved.caption, "B300 标签");
      assert_eq!(
        resolved.link_url.as_deref(),
        Some(
          "https://mica.cloudcele.com/api/workspaces/11111111-2222-3333-4444-555555555555/files/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee/blob/cx8-label.png"
        )
      );
      assert!(!resolved.display_uri.is_empty());
    });
  }

  #[test]
  fn resolve_server_relative_blob_path_prepends_origin_and_recognizes_file_id() {
    with_runtime(|| {
      let ws = Uuid::parse_str("11111111-2222-3333-4444-555555555555").unwrap();
      let fid = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
      let ctx = ImageContext::new(
        signal(true),
        signal("https://mica.cloudcele.com".to_string()),
        signal(ws),
        signal(None),
        Rc::new(RefCell::new(CloudConnector::new(Default::default()))),
        signal(true),
      );
      let mut blk = EditorBlock::new("img-rel", "image", "");
      blk.data = json!({
        "url": format!("/api/workspaces/{ws}/files/{fid}/blob/cx8.png")
      });
      let resolved = resolve_image_block(&blk, &ctx);
      assert!(resolved.is_cloud_stored);
      assert!(!resolved.is_external());
      assert_eq!(resolved.file_id.as_deref(), Some(fid));
      assert_eq!(
        resolved.link_url.as_deref(),
        Some(
          "https://mica.cloudcele.com/api/workspaces/11111111-2222-3333-4444-555555555555/files/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee/blob/cx8.png"
        )
      );
      assert!(
        resolved
          .display_uri
          .starts_with("https://mica.cloudcele.com/")
          || resolved.display_uri.starts_with("file:///")
      );
    });
  }

  #[test]
  fn resolve_external_url_marks_external_and_extracts_host() {
    with_runtime(|| {
      let ctx = ImageContext::offline_default();
      let mut blk = EditorBlock::new("img-2", "image", "alt caption");
      blk.data = json!({ "url": "https://cdn.example.com/pics/rack.jpg?v=1" });

      let resolved = resolve_image_block(&blk, &ctx);
      assert!(resolved.is_external());
      assert!(!resolved.is_cloud_stored);
      assert_eq!(resolved.external_host(), "cdn.example.com");
      assert_eq!(resolved.file_name, "rack.jpg");
      assert_eq!(resolved.caption, "alt caption");
    });
  }

  /// The clipboard carries only an address; without its file the image would be
  /// deleted from the server, and an encrypted one could not be opened again.
  #[test]
  fn cut_and_pasted_images_keep_their_file_and_key() {
    with_runtime(|| {
      let (ws, other) = (Uuid::new_v4(), Uuid::new_v4());
      let active = signal(ws);
      let ctx = ImageContext::new(
        signal(true),
        signal("https://mica.test".to_string()),
        active,
        signal(None),
        Rc::new(RefCell::new(CloudConnector::new(Default::default()))),
        signal(true),
      );
      let bridge = MicaDocumentBridge::from_markdown("one\n\ntwo");
      keep_files_of_pasted_images(&bridge, &ctx);
      bridge.load_markdown("one\n\ntwo"); // opening a page starts a new session
      let fid = Uuid::new_v4().to_string();
      bridge.insert_image_block(Some(fid.clone()), None, Some("a b.png".into()), "");
      let block =
        (0..bridge.block_len()).find_map(|i| bridge.block_at(i).filter(|b| b.kind == "image"));
      let meta = serde_json::from_value(serde_json::json!({
        "ver": 1, "dek_b64": "key", "chunk_size": 1, "mime": "image/png", "name": "a b.png", "plain_size": 1
      }))
      .unwrap();
      assert!(bridge.set_encrypted_image_source_by_id(
        &block.unwrap().id,
        fid.clone(),
        "a b.png".into(),
        &meta
      ));
      let images = || -> Vec<Value> {
        (0..bridge.block_len())
          .filter_map(|i| bridge.block_at(i))
          .filter(|b| b.kind == "image")
          .map(|b| b.data)
          .collect()
      };
      let original = images();
      let urls = build_document_image_urls(&bridge, &ctx);

      bridge.select_all();
      let clip = bridge.cut_selection_with_images(urls.clone()).unwrap();
      assert!(images().is_empty());
      assert!(!clip.html.contains("key") && !clip.markdown.contains("dek_b64"));
      bridge.paste_clipboard(clip.text_flavor(), &clip.html, false);
      assert_eq!(images(), original, "rich paste");

      bridge.select_all();
      bridge.paste_clipboard(&clip.markdown, "", false);
      assert_eq!(images(), original, "Markdown paste");

      // The same image in another workspace keeps its address: the file is not there.
      active.set(other);
      bridge.select_all();
      bridge.paste_clipboard(&clip.markdown, "", false);
      assert_eq!(images()[0].get("file_id"), None);
      active.set(ws);

      // Copied elsewhere: a plain image is found by its address alone.
      ctx.copied_images.borrow_mut().clear();
      bridge.select_all();
      bridge.paste_clipboard(&clip.markdown, "", false);
      assert_eq!(images()[0]["file_id"], fid.as_str());
    });
  }

  #[test]
  fn build_document_image_urls_maps_file_ids_for_selection_copy() {
    with_runtime(|| {
      let ws = Uuid::parse_str("11111111-2222-3333-4444-555555555555").unwrap();
      let fid = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
      let ctx = ImageContext::new(
        signal(true),
        signal("https://mica.cloudcele.com".to_string()),
        signal(ws),
        signal(None),
        Rc::new(RefCell::new(CloudConnector::new(Default::default()))),
        signal(true),
      );
      let bridge = MicaDocumentBridge::from_markdown("");
      bridge.insert_image_block(Some(fid.to_string()), None, Some("photo.png".into()), "图1");
      let urls = build_document_image_urls(&bridge, &ctx);
      assert_eq!(
        urls.get(fid).map(String::as_str),
        Some(
          "https://mica.cloudcele.com/api/workspaces/11111111-2222-3333-4444-555555555555/files/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee/blob/photo.png"
        )
      );

      // Selection copy with resolved image URLs must emit a working Markdown image link!
      bridge.select_all();
      let payload = bridge
        .copy_selection_with_images(urls)
        .expect("clipboard payload");
      assert!(
        payload
          .markdown
          .contains("/files/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee/blob/photo.png"),
        "markdown copy must resolve file_id to permanent blob URL, got: {}",
        payload.markdown
      );
      assert!(
        payload
          .html
          .contains("/files/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee/blob/photo.png"),
        "html copy must resolve file_id to permanent blob URL, got: {}",
        payload.html
      );
    });
  }

  #[test]
  fn set_image_source_by_id_preserves_width_align_and_caption() {
    with_runtime(|| {
      let bridge = MicaDocumentBridge::from_markdown("");
      bridge.insert_image_block(
        None,
        Some("https://cdn.example.com/old.png".into()),
        Some("old.png".into()),
        "",
      );
      let img_idx = (0..bridge.block_len())
        .find(|&i| bridge.block_at(i).is_some_and(|b| b.kind == "image"))
        .expect("image block exists");
      bridge.update_block_data_attr_at(img_idx, "align", Value::String("center".into()));
      bridge.update_block_data_attr_at(img_idx, "width", Value::from(420.0));
      bridge.update_block_data_attr_at(img_idx, "caption", Value::String("保留图注".into()));

      let bid = bridge.block_at(img_idx).unwrap().id;
      assert!(bridge.set_image_source_by_id(
        &bid,
        Some("11111111-2222-3333-4444-555555555555".into()),
        None,
        Some("rehosted.png".into()),
      ));
      let updated = bridge.block_at(img_idx).unwrap();
      assert_eq!(
        updated.data.get("file_id").and_then(Value::as_str),
        Some("11111111-2222-3333-4444-555555555555")
      );
      assert!(updated.data.get("url").is_none());
      assert_eq!(
        updated.data.get("align").and_then(Value::as_str),
        Some("center")
      );
      assert_eq!(
        updated.data.get("width").and_then(Value::as_f64),
        Some(420.0)
      );
      assert_eq!(
        updated.data.get("caption").and_then(Value::as_str),
        Some("保留图注")
      );
    });
  }

  #[test]
  fn resolve_full_mica_blob_url_stays_cloud_stored_not_external() {
    with_runtime(|| {
      let ws = Uuid::parse_str("11111111-2222-3333-4444-555555555555").unwrap();
      let fid = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
      let ctx = ImageContext::new(
        signal(true),
        signal("https://mica.cloudcele.com".to_string()),
        signal(ws),
        signal(None),
        Rc::new(RefCell::new(CloudConnector::new(Default::default()))),
        signal(true),
      );
      let mut blk = EditorBlock::new("img-3", "image", "");
      blk.data = json!({
        "url": format!("https://mica.cloudcele.com/api/workspaces/{ws}/files/{fid}/blob/arch.png")
      });

      let resolved = resolve_image_block(&blk, &ctx);
      assert!(
        !resolved.is_external(),
        "own Mica blob URL must not be flagged as external"
      );
      assert!(resolved.is_cloud_stored);
      assert_eq!(resolved.file_id.as_deref(), Some(fid));
      assert_eq!(resolved.file_name, "arch.png");

      // build_blocks_image_urls preserves permanent blob hrefs for off-thread markdown export.
      let mut blk_fid = EditorBlock::new("img-4", "image", "");
      blk_fid.data = json!({ "file_id": fid, "name": "arch.png" });
      let map = build_blocks_image_urls(&[blk_fid], ws, Some("https://mica.cloudcele.com"));
      assert_eq!(
        map.get(fid).map(String::as_str),
        Some(
          "https://mica.cloudcele.com/api/workspaces/11111111-2222-3333-4444-555555555555/files/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee/blob/arch.png"
        )
      );
    });
  }

  #[cfg(not(target_arch = "wasm32"))]
  #[test]
  fn prepare_cloud_upload_payload_converts_legacy_bmp_to_png() {
    let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([0x25, 0x63, 0xEB, 0xFF]));
    let mut bmp_bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
      .write_to(&mut bmp_bytes, image::ImageFormat::Bmp)
      .expect("encode bmp");
    let raw = bmp_bytes.into_inner();
    assert!(raw.starts_with(b"BM"));

    let (converted, mime, name) =
      prepare_cloud_upload_payload(raw, "img-44befc69-c40e-4724-ba4b-e76612ab9060.bmp");
    assert_eq!(mime, "image/png");
    assert_eq!(name, "img-44befc69-c40e-4724-ba4b-e76612ab9060.png");
    assert!(
      converted.starts_with(b"\x89PNG\r\n\x1a\n"),
      "converted payload must be a valid PNG"
    );
  }

  #[test]
  fn collect_new_external_image_blocks_filters_existing_own_blobs_and_caps_batch() {
    with_runtime(|| {
      let ws = Uuid::parse_str("11111111-2222-3333-4444-555555555555").unwrap();
      let fid = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
      let origin = "https://mica.cloudcele.com";
      let bridge = MicaDocumentBridge::from_markdown("![old](https://cdn.example.com/old.png)");
      let before = snapshot_image_block_ids(&bridge);
      assert_eq!(before.len(), 1);

      // Paste rich HTML containing: an external image, a same-workspace blob link,
      // and a local file URI — only the new external image should be queued.
      let html = format!(
        "<p>Intro</p>\
         <img src=\"https://cdn.example.com/new-1.png\" alt=\"a\" />\
         <img src=\"{origin}/api/workspaces/{ws}/files/{fid}/blob/own.png\" alt=\"b\" />\
         <img src=\"https://cdn.example.com/new-2.webp\" alt=\"c\" />"
      );
      bridge.paste_clipboard("", &html, false);

      let found = collect_new_external_image_blocks(&bridge, &before, origin, ws);
      let urls: Vec<&str> = found.iter().map(|(_, u)| u.as_str()).collect();
      assert_eq!(
        urls,
        vec![
          "https://cdn.example.com/new-1.png",
          "https://cdn.example.com/new-2.webp"
        ]
      );
    });
  }
}
