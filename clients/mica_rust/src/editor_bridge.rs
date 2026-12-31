//! Reactive L3 bridge wrapping `crates/mica-editor::EditorSession` (L2 headless
//! pure-Rust block editor kernel backed directly by `mica_core::MicaDoc`).
//!
//! Architecture invariants (`AGENTS.md`):
//! - **Virtualization signal isolation**: `structure_rev` bumps ONLY when the
//!   top-level block count, IDs, or ordering change. `virtual_list` `count` and
//!   `keys` subscribe ONLY to `structure_rev`, NEVER to body typing signals.
//! - **Per-block fine-grained reactivity**: typing inside block `id` bumps ONLY
//!   `block_rev(id)` (`Signal<u64>`), leaving all other mounted blocks untouched.
//! - **Single CRDT + history stack**: every edit mutates the owned `MicaDoc`
//!   inside `EditorSession`, emitting incremental yrs updates and canonical
//!   Markdown through `crates/md-core`.

use crate::i18n::{t, tf};
use std::{
  cell::RefCell,
  collections::{BTreeMap, HashMap, HashSet},
  rc::Rc,
};

use crate::page_links::html_outside;
use mica_client::page_edit::{PageCopy, PageEdit, apply_copy_change};
use mica_core::MicaDoc;
use mica_editor::rules::detect_page_link_trigger;
use mica_editor::{
  ClipboardPayload, DocPosition, DocSelection, EditorBlock, EditorCommand, EditorPatch,
  EditorSession, FindMatch, FindReplaceOp, PasteInput, TableModel, TableOp, TableTextRange,
  marks::EditorMark,
  model::BlockPatch,
  utf16::{utf16_len, utf16_slice},
};
use mica_md::page_link::{link_hrefs, page_id};
use mica_md::{HtmlNode, HtmlProfile, html_to_markdown};
use nsh_core::prelude::{Owner, Signal, signal};
use serde_json::{Map, Value, json};

const DEFAULT_STATUS_TEXT: &str = "上次编辑 刚刚";

/// How `virtual_list` should react to a scroll request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollMode {
  /// Explicit navigation (page switch, outline jump, find match): align target into view.
  Jump,
  /// Editing/caret movement (Enter, Backspace, typing, arrows): keep target visible
  /// ONLY if it actually scrolled outside the viewport; NEVER jump when already visible!
  KeepVisible,
}

/// One heading entry in the live page outline (consumed by `right_sidebar.rs`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutlineItem {
  pub block_index: usize,
  pub pos: usize,
  pub level: u64,
  pub text: String,
}

type PersistCallback = Rc<dyn Fn(String, Option<Vec<u8>>)>;
type UnsyncedUpdateCallback = Rc<dyn Fn(&[u8])>;
type CrdtDiffCallback = Rc<dyn Fn(Vec<u8>)>;

pub type ImageAssetResolver = Rc<dyn Fn(&[EditorBlock]) -> BTreeMap<String, String>>;

/// Runs before blocks go to the clipboard.
pub type BeforeCopy = Rc<dyn Fn(&MicaDocumentBridge)>;

/// The server the open pages are on; none for local ones.
pub(crate) type PageSite = Rc<dyn Fn() -> Option<String>>;

/// Reactive bridge connecting `mica_editor::EditorSession` to `virtual_list`
/// and all outer Mica chrome (header, outline, find bar, slash menu, version history).
pub struct MicaDocumentBridge {
  /// Root reactive owner that outlives all `virtual_list` recycled cells & `dynamic` runs.
  owner: Owner,
  session: RefCell<EditorSession>,
  reading_mode: Signal<bool>,
  /// Cached ordered block IDs for detecting structural diffs without cloning blocks.
  cached_ids: RefCell<Vec<String>>,
  /// Cached ordered `effective_block_kind(block)` strings aligned with `cached_ids`
  /// so `block_kind_rev` bumps ONLY when structure or a block's effective kind changes.
  cached_kinds: RefCell<Vec<String>>,
  /// O(1) `block_id -> index` map rebuilt only when `structure_rev` changes.
  id_to_index: RefCell<HashMap<String, usize>>,
  /// `old id -> new id` of the unchanged blocks the last [`Self::load_crdt_doc`] replaced.
  replaced_ids: RefCell<HashMap<String, String>>,
  /// The formulas and diagrams whose source is open, and whether it has the focus.
  open_sources: RefCell<HashMap<String, bool>>,
  /// Per-block word counts for O(1) incremental updates on in-block typing.
  block_word_counts: RefCell<Vec<mica_core::WordCount>>,
  /// Cached total document word/char count kept in sync with `block_word_counts`.
  total_word_count: std::cell::Cell<mica_core::WordCount>,
  /// IDs of blocks currently in the outline so plain paragraph edits skip scanning.
  heading_ids: RefCell<HashSet<String>>,
  /// Per-block fine-grained revision signals (`block_id -> Signal<u64>`).
  block_revs: RefCell<HashMap<String, Signal<u64>>>,
  on_persist: RefCell<Option<PersistCallback>>,
  /// Lightweight dirty notification for debounced persistence (avoids synchronous
  /// full-document Markdown export & SQLite disk writes on every keystroke).
  on_dirty: RefCell<Option<Rc<dyn Fn()>>>,
  /// Incremental yrs CRDT diff callback invoked on every local content edit
  /// (drives real-time `/ws/` cloud sync without full-document `replace_all`).
  on_crdt_diff: RefCell<Option<CrdtDiffCallback>>,
  on_unsynced_update: RefCell<Option<UnsyncedUpdateCallback>>,
  /// Resolves `file_id -> permanent URL / CAS URI` during Markdown exports so
  /// uploaded or local-CAS images never degrade into bare filenames.
  image_asset_resolver: RefCell<Option<ImageAssetResolver>>,
  page_site: RefCell<Option<PageSite>>,
  on_copy: RefCell<Option<BeforeCopy>>,
  on_paste: RefCell<Option<Rc<dyn Fn()>>>,
  pending_persist: std::cell::Cell<bool>,
  /// `true` ONLY when `session` was hydrated via [`Self::load_crdt_doc`] (shared CRDT
  /// lineage with `DocSyncController` / `SyncEngine`). Synthetic Markdown sessions
  /// created by [`Self::load_markdown`] MUST NEVER emit `on_crdt_diff`, otherwise their
  /// private `0..N` setup clocks are missing on the server and every subsequent edit
  /// lands as an unintegratable causal gap in `pending_updates`.
  crdt_synced: std::cell::Cell<bool>,
  /// `true` when the user edited a synthetic pre-sync session before `SyncEffect::Ready`
  /// arrived; [`Self::load_crdt_doc`] merges those edits into the authoritative CRDT doc.
  pre_sync_dirty: std::cell::Cell<bool>,
  /// The Markdown that session was loaded from.
  pre_sync_base: RefCell<String>,
  /// Such edits to the page [`Self::load_markdown`] replaced, until [`Self::take_left_edit`].
  left_edit: RefCell<Option<PageEdit>>,

  // ── Reactive UI Signals ──────────────────────────────────────────────────
  /// Bumps ONLY when block count, IDs, or order change (`virtual_list` count/keys).
  structure_rev: Signal<u64>,
  /// Bumps ONLY on structure changes or when a dirty block's `effective_block_kind`
  /// actually changes (used by adjacent non-prose gap checks instead of neighbor `block_rev`).
  block_kind_rev: Signal<u64>,
  /// Current selection / caret (`DocSelection`), paint-only.
  selection_sig: Signal<Option<DocSelection>>,
  selection_title: std::cell::Cell<Option<Signal<String>>>,
  title_selection_start: Signal<Option<u32>>,
  /// Monotonic counter bumped when the editor body IME sink should focus & sync.
  focus_sink_rev: Signal<u64>,
  /// Scroll-to-block request `(block_index, mode, seq)` consumed by `virtual_list`.
  scroll_request: Signal<Option<(usize, ScrollMode, u64)>>,
  /// Active CJK IME composition preedit `(block_index, start_u16, preedit_text)`.
  ime_preedit: Signal<Option<(usize, u32, String)>>,
  /// Active in-page find matches for inline highlighting.
  find_matches_sig: Signal<Vec<FindMatch>>,
  find_active_idx: Signal<usize>,

  // ── Header / Inspector Signals (API-compatible with legacy bridge) ───────
  word_count: Signal<mica_core::WordCount>,
  block_count: Signal<usize>,
  outline: Signal<Vec<OutlineItem>>,
  can_undo: Signal<bool>,
  can_redo: Signal<bool>,
  active_kind: Signal<String>,
  active_level: Signal<u64>,
  active_marks: Signal<Vec<String>>,
  /// Table text the formatting commands act on while a cell or a rectangle of
  /// cells is active; the document selection only names the table block.
  table_text: Signal<Option<(String, TableTextRange)>>,
  /// Shared alignment of the active table columns (`""` when they differ),
  /// `None` outside a table.
  table_align: Signal<Option<String>>,
  last_edited: Signal<String>,
  status_flash: Signal<Option<(String, u64)>>,
  front_matter: Signal<String>,
  session_rev: Signal<u64>,
  /// Bumped ONLY by [`replace_session`] (page switches / full doc reloads),
  /// never by in-document edits. Used to isolate recycled `list()` cell keys
  /// across documents without invalidating untouched sibling cells on keystrokes.
  doc_epoch: Signal<u64>,
}

/// The edit that turned the copy `before` into what `session` holds. `urls` are the
/// addresses its images have in Markdown.
pub(crate) fn page_edit_since(
  before: String,
  session: &EditorSession,
  urls: &BTreeMap<String, String>,
) -> PageEdit {
  let images = session
    .blocks()
    .iter()
    .filter_map(|b| {
      Some((
        urls.get(b.data.get("file_id")?.as_str()?)?.clone(),
        b.data.clone(),
      ))
    })
    .collect();
  PageEdit {
    before,
    after: session.export_markdown(urls),
    images,
  }
}

impl MicaDocumentBridge {
  /// Constructs a live [`MicaDocumentBridge`] initialized from `markdown`.
  pub fn from_markdown(markdown: &str) -> Rc<Self> {
    Self::with_reading_mode(markdown, signal(false))
  }

  pub(crate) fn with_reading_mode(markdown: &str, reading_mode: Signal<bool>) -> Rc<Self> {
    let session = session_from_markdown(markdown);
    let ids: Vec<String> = session.blocks().iter().map(|b| b.id.clone()).collect();
    let kinds: Vec<String> = session
      .blocks()
      .iter()
      .map(|b| effective_block_kind(b).to_owned())
      .collect();
    let id_to_index: HashMap<String, usize> = ids
      .iter()
      .enumerate()
      .map(|(i, id)| (id.clone(), i))
      .collect();
    let (per_block_wc, total_wc) = compute_block_word_counts(session.blocks());
    let word_count = signal(total_wc);
    let block_count = signal(session.blocks().len());
    let (ol_items, heading_ids) = compute_outline_with_ids(session.blocks());
    let outline = signal(ol_items);
    let can_undo = signal(session.can_undo());
    let can_redo = signal(session.can_redo());
    let (ak, al, am) = compute_active_state(&session);
    let fm = read_root_front_matter(session.doc(), session.root_block_id());
    let sel = session.selection().cloned();

    Rc::new(Self {
      owner: Owner::current(),
      session: RefCell::new(session),
      reading_mode,
      cached_ids: RefCell::new(ids),
      cached_kinds: RefCell::new(kinds),
      id_to_index: RefCell::new(id_to_index),
      replaced_ids: RefCell::new(HashMap::new()),
      open_sources: RefCell::new(HashMap::new()),
      block_word_counts: RefCell::new(per_block_wc),
      total_word_count: std::cell::Cell::new(total_wc),
      heading_ids: RefCell::new(heading_ids),
      block_revs: RefCell::new(HashMap::new()),
      on_persist: RefCell::new(None),
      on_dirty: RefCell::new(None),
      on_crdt_diff: RefCell::new(None),
      on_unsynced_update: RefCell::new(None),
      image_asset_resolver: RefCell::new(None),
      page_site: RefCell::new(None),
      on_copy: RefCell::new(None),
      on_paste: RefCell::new(None),
      pending_persist: std::cell::Cell::new(false),
      crdt_synced: std::cell::Cell::new(false),
      pre_sync_dirty: std::cell::Cell::new(false),
      pre_sync_base: RefCell::new(markdown.to_owned()),
      left_edit: RefCell::new(None),
      structure_rev: signal(0u64),
      block_kind_rev: signal(0u64),
      selection_sig: signal(sel),
      selection_title: std::cell::Cell::new(None),
      title_selection_start: signal(None),
      focus_sink_rev: signal(0u64),
      scroll_request: signal(None),
      ime_preedit: signal(None),
      find_matches_sig: signal(Vec::new()),
      find_active_idx: signal(0usize),
      word_count,
      block_count,
      outline,
      can_undo,
      can_redo,
      active_kind: signal(ak),
      active_level: signal(al),
      active_marks: signal(am),
      table_text: signal(None),
      table_align: signal(None),
      last_edited: signal(String::from(DEFAULT_STATUS_TEXT)),
      status_flash: signal(None),
      front_matter: signal(fm),
      session_rev: signal(0u64),
      doc_epoch: signal(0u64),
    })
  }

  pub fn set_on_persist(&self, cb: Rc<dyn Fn(String, Option<Vec<u8>>)>) {
    *self.on_persist.borrow_mut() = Some(cb);
  }

  /// Called at once with the CRDT update of every edit to a copy that is not the
  /// synced document: a local page, or a cloud page that is still syncing.
  pub(crate) fn set_on_unsynced_update(&self, cb: UnsyncedUpdateCallback) {
    *self.on_unsynced_update.borrow_mut() = Some(cb);
  }

  fn note_unsynced(&self, update: Option<&[u8]>) {
    self.pre_sync_dirty.set(true);
    let cb = self.on_unsynced_update.borrow().clone();
    if let (Some(cb), Some(update)) = (cb, update) {
      cb(update);
    }
  }

  /// The Markdown the copy was loaded from, and its state now.
  pub(crate) fn unsynced_copy(&self) -> (String, Vec<u8>) {
    (
      self.pre_sync_base.borrow().clone(),
      self.session.borrow().doc().encode_state(),
    )
  }

  /// Registers a lightweight dirty callback invoked synchronously on content
  /// edits instead of exporting Markdown synchronously on every keystroke.
  /// Callers should debounce and invoke [`Self::take_pending_markdown`] or
  /// [`Self::flush_pending_persist`].
  pub fn set_on_dirty(&self, cb: Rc<dyn Fn()>) {
    *self.on_dirty.borrow_mut() = Some(cb);
  }

  /// Registers a callback invoked with the incremental lib0 v1 yrs CRDT diff on
  /// every local edit (never fired for remote updates applied via
  /// [`Self::apply_remote_update`]).
  pub fn set_on_crdt_diff(&self, cb: Rc<dyn Fn(Vec<u8>)>) {
    *self.on_crdt_diff.borrow_mut() = Some(cb);
  }

  /// Registers a resolver mapping `file_id -> displayable/persistent URL` for
  /// [`Self::export_markdown`] and [`Self::export_html`] so uploaded cloud
  /// images and Desktop CAS images survive Markdown round-trips cleanly.
  pub fn set_image_asset_resolver(&self, resolver: ImageAssetResolver) {
    *self.image_asset_resolver.borrow_mut() = Some(resolver);
  }

  /// Hooks that let images keep their stored file across cut, copy and paste:
  /// `on_copy` runs before blocks go to the clipboard, `lookup` turns a pasted
  /// address back into block data, `on_paste` runs once the paste is in.
  pub fn set_clipboard_image_hooks(
    &self,
    on_copy: BeforeCopy,
    lookup: mica_editor::ImageLookup,
    on_paste: Rc<dyn Fn()>,
  ) {
    *self.on_copy.borrow_mut() = Some(on_copy);
    self.session.borrow_mut().set_image_lookup(lookup);
    *self.on_paste.borrow_mut() = Some(on_paste);
  }

  fn before_copy(&self) {
    let hook = self.on_copy.borrow().clone();
    if let Some(hook) = hook {
      hook(self);
    }
  }

  /// Addresses of the page's images, by file id.
  fn image_urls(&self) -> BTreeMap<String, String> {
    let resolver = self.image_asset_resolver.borrow().clone();
    resolver
      .map(|f| f(self.session.borrow().blocks()))
      .unwrap_or_default()
  }

  /// Current yrs state vector of the active editor document (used to compute
  /// minimal remote diffs from `SyncEngine::doc()`).
  pub fn state_vector(&self) -> Vec<u8> {
    self.session.borrow().state_vector()
  }

  /// If edits are waiting to be persisted, clears the dirty flag and exports
  /// the current Markdown snapshot once.
  pub fn take_pending_markdown(&self) -> Option<String> {
    if self.pending_persist.replace(false) {
      Some(self.export_markdown())
    } else {
      None
    }
  }

  /// If edits are waiting to be persisted, clears the dirty flag and returns a
  /// snapshot of `(front matter, blocks)` so Markdown serialization can run off
  /// the UI thread.
  pub fn take_pending_export(&self) -> Option<(String, Vec<EditorBlock>)> {
    if self.pending_persist.replace(false) {
      let session = self.session.borrow();
      let front_matter = read_root_front_matter(session.doc(), session.root_block_id());
      Some((front_matter, session.blocks().to_vec()))
    } else {
      None
    }
  }

  /// Synchronously flushes any pending debounced edits through `on_persist`.
  pub fn flush_pending_persist(&self) {
    if let Some(md) = self.take_pending_markdown() {
      let cb = self.on_persist.borrow().clone();
      if let Some(cb) = cb {
        cb(md, None);
      }
    }
  }

  // ── Core Virtual-List Read Accessors ─────────────────────────────────────

  /// Signal bumped ONLY on structural block changes (`virtual_list` `count` & `keys`).
  pub fn structure_rev_signal(&self) -> Signal<u64> {
    self.structure_rev
  }

  /// Signal bumped ONLY on structure changes or when a block's `effective_block_kind` changes.
  pub fn block_kind_rev_signal(&self) -> Signal<u64> {
    self.block_kind_rev
  }

  /// Signal bumped ONLY on [`replace_session`] (page switches / full reloads).
  pub fn doc_epoch_signal(&self) -> Signal<u64> {
    self.doc_epoch
  }

  /// Fine-grained per-block revision signal (`Signal<u64>`) bumped ONLY when
  /// block `block_id` itself changes. Created under the bridge's root `Owner`
  /// so recycled `virtual_list` cells / `dynamic` reruns NEVER dispose it.
  pub fn block_rev_signal(&self, block_id: &str) -> Signal<u64> {
    if let Some(&sig) = self.block_revs.borrow().get(block_id) {
      return sig;
    }
    let sig = self.owner.run(|| signal(0u64));
    let mut map = self.block_revs.borrow_mut();
    *map.entry(block_id.to_owned()).or_insert(sig)
  }

  /// Current number of top-level blocks (O(1)).
  pub fn block_len(&self) -> usize {
    self.session.borrow().blocks().len()
  }

  /// Ordered block IDs for `virtual_list::keys`.
  pub fn block_ids(&self) -> Vec<String> {
    self.cached_ids.borrow().clone()
  }

  /// Session-scoped keys for `virtual_list.keys(...)`: stable across edits within
  /// the same document (so untouched sibling cells are never rebuilt), yet distinct
  /// across `replace_session` (so switching pages never reuses a stale cell whose
  /// per-block `block_rev` signal was cleared).
  pub fn session_block_keys(&self) -> Vec<String> {
    let epoch = self.doc_epoch.get_untracked();
    self
      .cached_ids
      .borrow()
      .iter()
      .map(|id| format!("{epoch}:{id}"))
      .collect()
  }

  /// O(1) lookup of the block ID currently at `index`.
  pub fn block_id_at(&self, index: usize) -> Option<String> {
    self.cached_ids.borrow().get(index).cloned()
  }

  /// Read a snapshot clone of block at `index`.
  pub fn block_at(&self, index: usize) -> Option<EditorBlock> {
    self.session.borrow().blocks().get(index).cloned()
  }

  /// O(1) lookup of a snapshot clone of block by `block_id`.
  pub fn block_by_id(&self, block_id: &str) -> Option<EditorBlock> {
    let idx = self.id_to_index.borrow().get(block_id).copied()?;
    self.session.borrow().blocks().get(idx).cloned()
  }

  /// O(1) lookup of current index of `block_id` (or `None` if removed).
  pub fn index_of_block_id(&self, block_id: &str) -> Option<usize> {
    self.id_to_index.borrow().get(block_id).copied()
  }

  /// Compute the visible 1-based ordinal for a `numbered_list` block at `index`.
  pub fn visible_ordinal_at(&self, index: usize) -> usize {
    let s = self.session.borrow();
    mica_editor::visible_ordinal(s.blocks(), index).unwrap_or(1) as usize
  }

  /// Borrow read-only access to the full block slice for lightweight queries.
  pub fn with_blocks<R>(&self, f: impl FnOnce(&[EditorBlock]) -> R) -> R {
    let s = self.session.borrow();
    f(s.blocks())
  }

  pub fn selection_signal(&self) -> Signal<Option<DocSelection>> {
    self.selection_sig
  }

  pub(crate) fn bind_selection_title(&self, title: Signal<String>) {
    self.selection_title.set(Some(title));
  }

  pub(crate) fn title_selection_start(&self) -> Signal<Option<u32>> {
    self.title_selection_start
  }

  pub(crate) fn protect_title_selection(&self) -> bool {
    if self.title_selection_start.get_untracked().is_none() {
      return false;
    }
    self.set_status_flash(t!(
      "选区跨越标题和正文，可复制。编辑请在标题或正文内重新选择。"
    ));
    true
  }

  fn page_clipboard(
    &self,
    title_start: u32,
    images: &BTreeMap<String, String>,
  ) -> Option<ClipboardPayload> {
    let title = self.selection_title.get()?.get_untracked();
    let sel = self.selection()?;
    let end = sel.anchor_pos().max(sel.focus_pos());
    self.with_blocks(|body| {
      let mut blocks = vec![EditorBlock::new("", "paragraph", title)];
      blocks.extend_from_slice(body.get(..=end.node)?);
      let range = DocSelection::from_positions(
        DocPosition::new(0, title_start),
        DocPosition::new(end.node + 1, end.offset),
      );
      mica_editor::build_clipboard_payload(&blocks, &range, images)
    })
  }

  pub fn selection(&self) -> Option<DocSelection> {
    self.session.borrow().selection().cloned()
  }

  pub fn focus_sink_rev_signal(&self) -> Signal<u64> {
    self.focus_sink_rev
  }

  pub fn reading_mode(&self) -> Signal<bool> {
    self.reading_mode
  }

  pub fn request_focus(&self) {
    if self.reading_mode.get_untracked() {
      return;
    }
    self
      .focus_sink_rev
      .set(self.focus_sink_rev.get_untracked().wrapping_add(1));
  }

  pub fn scroll_request_signal(&self) -> Signal<Option<(usize, ScrollMode, u64)>> {
    self.scroll_request
  }

  pub fn request_scroll_to_block(&self, block_index: usize) {
    let seq = self
      .scroll_request
      .get_untracked()
      .map(|(_, _, n)| n.wrapping_add(1))
      .unwrap_or(1);
    self
      .scroll_request
      .set(Some((block_index, ScrollMode::Jump, seq)));
  }

  pub fn request_keep_block_visible(&self, block_index: usize) {
    let seq = self
      .scroll_request
      .get_untracked()
      .map(|(_, _, n)| n.wrapping_add(1))
      .unwrap_or(1);
    self
      .scroll_request
      .set(Some((block_index, ScrollMode::KeepVisible, seq)));
  }

  pub fn ime_preedit_signal(&self) -> Signal<Option<(usize, u32, String)>> {
    self.ime_preedit
  }

  pub fn set_ime_preedit(&self, preedit: Option<(usize, u32, String)>) {
    self.ime_preedit.set(preedit);
  }

  pub fn find_matches_signal(&self) -> Signal<Vec<FindMatch>> {
    self.find_matches_sig
  }

  pub fn find_active_idx_signal(&self) -> Signal<usize> {
    self.find_active_idx
  }

  pub fn set_find_highlights(&self, matches: Vec<FindMatch>, active_idx: usize) {
    self.find_matches_sig.set(matches);
    self.find_active_idx.set(active_idx);
  }

  pub fn clear_find_highlights(&self) {
    self.find_matches_sig.set(Vec::new());
    self.find_active_idx.set(0);
  }

  // ── Document Load & Remote CRDT Sync ─────────────────────────────────────

  /// Replaces the entire document with `markdown` (e.g. when switching pages).
  /// Clears stale per-block signals and bumps `structure_rev` once.
  pub fn load_markdown(&self, markdown: &str) {
    if let Some(edit) = self.take_pre_sync_edit() {
      *self.left_edit.borrow_mut() = Some(edit);
    }
    self.crdt_synced.set(false);
    self.pre_sync_dirty.set(false);
    *self.pre_sync_base.borrow_mut() = markdown.to_owned();
    self.replace_session(session_from_markdown(markdown), HashMap::new(), true);
  }

  /// Replaces the editor session with an authoritative yrs CRDT document state
  /// (e.g. when `SyncEngine` emits `SyncEffect::Ready` after `sync.base` or
  /// local SQLite seed), preserving the exact server Yrs block IDs without
  /// triggering `on_persist` or `on_crdt_diff`.
  pub fn load_crdt_doc(&self, state: &[u8], client_id: Option<u64>) -> Result<(), String> {
    let doc = MicaDoc::from_update_with_client_id(state, client_id).map_err(|e| e.to_string())?;
    // What the user wrote in the cached copy meanwhile goes into the synced document, not
    // over it: the copy can be older than the page.
    let has_edits = self.has_pre_sync_edits();
    // Without a root block there is nothing to merge into.
    let replay =
      (has_edits && !doc.has_block(&doc.root_block_id())).then(|| self.export_markdown());
    let (mut next_session, merged) = if has_edits {
      EditorSession::from_doc_with_change(doc, |doc| {
        let page = PageCopy::from_doc(doc);
        let cached = PageCopy::from_doc(session_from_markdown(&self.pre_sync_base.borrow()).doc());
        // A page that is still blank on the server takes the copy whole.
        let before = if page.is_blank() { page } else { cached };
        let after = PageCopy::from_doc(self.session.borrow().doc());
        apply_copy_change(doc, &before, &after)
      })
    } else {
      (EditorSession::from_doc(doc), None)
    };
    // The caret stays in its text, and editing inside a table goes on there. Blocks get the
    // server's ids, and the server may have others (empty paragraphs, which the cached
    // Markdown drops): match them from both ends.
    let (preserved_sel, replaced_ids) = {
      let prev = self.session.borrow();
      let (old, new) = (prev.blocks(), next_session.blocks());
      let same = |(a, b): &(&EditorBlock, &EditorBlock)| {
        a.kind == b.kind && a.text == b.text && (a.kind != "table" || same_table_text(a, b))
      };
      let shorter = old.len().min(new.len());
      let head = old.iter().zip(new).take_while(same).count();
      let tail = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(shorter - head)
        .take_while(same)
        .count();
      let moved_to = |i: usize| {
        if i < head {
          Some(i)
        } else {
          (i < old.len() && i >= old.len() - tail).then(|| i + new.len() - old.len())
        }
      };
      let replaced_ids = (0..old.len())
        .filter_map(|i| Some((old[i].id.clone(), new[moved_to(i)?].id.clone())))
        .collect();
      let sel = prev
        .selection()
        .and_then(|s| s.clone().map_blocks(moved_to)?.clamp_and_snap(new));
      (sel, replaced_ids)
    };
    if let Some(sel) = preserved_sel {
      next_session.dispatch(EditorCommand::SetSelection {
        selection: Some(sel),
      });
    }
    self.crdt_synced.set(true);
    self.pre_sync_dirty.set(false);
    self.replace_session(next_session, replaced_ids, false);
    let send = self.on_crdt_diff.borrow().clone();
    if let (Some(update), Some(send)) = (merged, send) {
      send(update);
    }
    if let Some(md) = replay
      && self.is_effectively_empty()
    {
      self.replay_pending_markdown(&md);
    }
    Ok(())
  }

  /// The block that took the place of `block_id` when the synced document replaced the
  /// cached one with the same content.
  pub(crate) fn replaced_block_id(&self, block_id: &str) -> Option<String> {
    let replaced_ids = self.replaced_ids.borrow();
    replaced_ids
      .get(block_id)
      .filter(|id| id.as_str() != block_id)
      .cloned()
  }

  /// Whether the source of the formula or diagram `block_id` is open. Kept here and not in
  /// its view, which is drawn anew when the synced document arrives.
  pub(crate) fn is_source_open(&self, block_id: &str) -> bool {
    self.open_sources.borrow().contains_key(block_id)
  }

  pub(crate) fn is_source_focused(&self, block_id: &str) -> bool {
    self.open_sources.borrow().get(block_id) == Some(&true)
  }

  pub(crate) fn set_source_open(&self, block_id: &str, open: bool, focused: bool) {
    // A click can reach the view of the cached block after the synced one took its place.
    let id = self
      .replaced_block_id(block_id)
      .unwrap_or_else(|| block_id.to_owned());
    let mut sources = self.open_sources.borrow_mut();
    if open {
      sources.insert(id, focused);
    } else {
      sources.remove(&id);
    }
  }

  /// The source input of `block_id` got or lost the focus.
  pub(crate) fn source_focus_changed(&self, block_id: &str, focused: bool) {
    if let Some(now) = self.open_sources.borrow_mut().get_mut(block_id) {
      *now = focused;
    }
  }

  /// `true` when the active session shares CRDT lineage with the cloud `SyncEngine`.
  pub fn is_crdt_synced(&self) -> bool {
    self.crdt_synced.get()
  }

  /// Whether the user edited a copy that the synced document has not replaced yet.
  pub fn has_pre_sync_edits(&self) -> bool {
    !self.crdt_synced.get() && self.pre_sync_dirty.get()
  }

  /// What was written since the page opened and is not merged into the synced document yet.
  fn take_pre_sync_edit(&self) -> Option<PageEdit> {
    if !self.has_pre_sync_edits() {
      return None;
    }
    self.pre_sync_dirty.set(false);
    let session = self.session.borrow();
    let resolver = self.image_asset_resolver.borrow().clone();
    let urls = resolver.map(|f| f(session.blocks())).unwrap_or_default();
    Some(page_edit_since(
      self.pre_sync_base.borrow().clone(),
      &session,
      &urls,
    ))
  }

  /// Edits to the page being left that never reached the synced document, whether or not the
  /// next page is loaded already.
  pub(crate) fn take_left_edit(&self) -> Option<PageEdit> {
    let left = self.left_edit.take();
    left.or_else(|| self.take_pre_sync_edit())
  }

  /// `true` when the document has no visible content (single empty paragraph or zero blocks).
  pub fn is_effectively_empty(&self) -> bool {
    let s = self.session.borrow();
    let blocks = s.blocks();
    blocks.is_empty()
      || (blocks.len() == 1 && blocks[0].kind == "paragraph" && blocks[0].text.trim().is_empty())
  }

  /// Append Markdown at the end of the document using live CRDT editor operations
  /// (never replacing the underlying `MicaDoc`), safe for real-time cloud sync.
  pub fn append_markdown_preserving_crdt(&self, markdown: &str) {
    if !self.reading_mode.get_untracked() {
      self.replay_pending_markdown(markdown);
    }
  }

  /// Also used after hydration to commit local edits made before the reader was locked.
  pub(crate) fn replay_pending_markdown(&self, markdown: &str) {
    let trimmed = markdown.trim();
    if trimmed.is_empty() {
      return;
    }
    let last_idx = self.block_len().saturating_sub(1);
    let last_len = self
      .block_at(last_idx)
      .map(|b| mica_editor::utf16_len(&b.text))
      .unwrap_or(0);
    let apply = |cmd| self.apply_command(cmd, true, Some(ScrollMode::KeepVisible), false);
    apply(EditorCommand::SetSelection {
      selection: Some(DocSelection::caret(last_idx, last_len)),
    });
    if !self.is_effectively_empty() && last_len > 0 {
      apply(EditorCommand::SplitBlock);
    }
    paste_text_or_markdown(trimmed, normalize_pasted_text(trimmed), apply);
  }

  fn replace_session(
    &self,
    mut next_session: EditorSession,
    replaced_ids: HashMap<String, String>,
    scroll_to_top: bool,
  ) {
    self.title_selection_start.set(None);
    let table_text = self
      .table_text()
      .and_then(|(id, range)| Some((replaced_ids.get(&id)?.clone(), range)));
    self.table_text.set(None);
    self.table_align.set(None);
    let ids: Vec<String> = next_session.blocks().iter().map(|b| b.id.clone()).collect();
    let kinds: Vec<String> = next_session
      .blocks()
      .iter()
      .map(|b| effective_block_kind(b).to_owned())
      .collect();
    let fm = read_root_front_matter(next_session.doc(), next_session.root_block_id());
    let sel = next_session.selection().cloned();
    let (per_block_wc, total_wc) = compute_block_word_counts(next_session.blocks());
    let wc = total_wc;
    let bc = next_session.blocks().len();
    let (ol, next_heading_ids) = compute_outline_with_ids(next_session.blocks());
    let (ak, al, am) = compute_active_state(&next_session);

    if let Some(lookup) = self.session.borrow().image_lookup() {
      next_session.set_image_lookup(lookup);
    }
    *self.session.borrow_mut() = next_session;
    {
      let mut idx_map = self.id_to_index.borrow_mut();
      idx_map.clear();
      idx_map.reserve(ids.len());
      for (i, id) in ids.iter().enumerate() {
        idx_map.insert(id.clone(), i);
      }
    }
    let sources = self.open_sources.take().into_iter();
    self.open_sources.replace(
      sources
        .filter_map(|(id, focused)| Some((replaced_ids.get(&id)?.clone(), focused)))
        .collect(),
    );
    *self.replaced_ids.borrow_mut() = replaced_ids;
    *self.cached_ids.borrow_mut() = ids;
    *self.cached_kinds.borrow_mut() = kinds;
    *self.block_word_counts.borrow_mut() = per_block_wc;
    self.total_word_count.set(total_wc);
    *self.heading_ids.borrow_mut() = next_heading_ids;
    self.block_revs.borrow_mut().clear();
    self.pending_persist.set(false);

    self.ime_preedit.set(None);
    self.find_matches_sig.set(Vec::new());
    self.find_active_idx.set(0);
    self.selection_sig.set(sel);
    self.front_matter.set(fm);
    self.word_count.set(wc);
    self.block_count.set(bc);
    self.outline.set(ol);
    self.can_undo.set(false);
    self.can_redo.set(false);
    set_if_changed(self.active_kind, ak);
    set_if_changed(self.active_level, al);
    set_if_changed(self.active_marks, am);
    self.set_table_text(table_text);
    self.last_edited.set(String::from(DEFAULT_STATUS_TEXT));
    self
      .structure_rev
      .set(self.structure_rev.get_untracked().wrapping_add(1));
    self
      .block_kind_rev
      .set(self.block_kind_rev.get_untracked().wrapping_add(1));
    self
      .session_rev
      .set(self.session_rev.get_untracked().wrapping_add(1));
    self
      .doc_epoch
      .set(self.doc_epoch.get_untracked().wrapping_add(1));
    if scroll_to_top {
      self.request_scroll_to_block(0);
    }
  }

  /// Merges an edit made on a Markdown copy of this page (split pane, popout
  /// window) into the live document. Returns the CRDT update to send, if any.
  pub fn merge_page_edit(&self, edit: &PageEdit) -> Option<Vec<u8>> {
    let state = self.session.borrow().doc().encode_state();
    let mut doc = MicaDoc::from_update(&state).ok()?;
    let update = mica_client::page_edit::apply_page_edits(&mut doc, std::slice::from_ref(edit))?;
    self.apply_remote_update(&update).ok()?;
    Some(update)
  }

  /// Applies a remote peer's yrs CRDT update without echoing it back to `on_persist`.
  pub fn apply_remote_update(&self, update: &[u8]) -> Result<(), String> {
    let patch = self.dispatch_inner(
      EditorCommand::ApplyRemoteUpdate {
        update: update.to_vec(),
      },
      false,
      None,
    );
    if let Some(err) = patch.error {
      Err(err)
    } else {
      Ok(())
    }
  }

  /// Replace each link for which `f` returns another one. The user did not write this: it
  /// is no undo step, and the caret stays. True when any changed.
  pub(crate) fn rewrite_links(&self, f: &dyn Fn(&str) -> Option<String>) -> bool {
    let differs = |href: &&str| f(href).is_some_and(|next| next != *href);
    let found = self.with_blocks(|blocks| {
      let hrefs = |b: &EditorBlock| link_hrefs(&b.data).iter().any(differs);
      blocks.iter().any(hrefs)
    });
    if !found {
      return false;
    }
    let state = self.session.borrow().doc().encode_state();
    let Ok(mut doc) = MicaDoc::from_update(&state) else {
      return false;
    };
    let before = doc.state_vector();
    doc.rewrite_links(f);
    let Ok(update) = doc.encode_diff(&before) else {
      return false;
    };
    if self.apply_remote_update(&update).is_err() {
      return false;
    }
    self.pending_persist.set(true);
    if self.crdt_synced.get() {
      let send = self.on_crdt_diff.borrow().clone();
      if let Some(send) = send {
        send(update);
      }
    } else {
      self.note_unsynced(Some(&update));
    }
    self.flush_pending_persist();
    true
  }

  /// Turn the `[[query` before the caret into a link to a page.
  pub(crate) fn insert_page_link(&self, href: &str, title: &str) {
    let Some(sel) = self.selection().filter(DocSelection::is_collapsed) else {
      return;
    };
    let at = sel.focus_pos();
    let trigger = self
      .block_at(at.node)
      .and_then(|block| detect_page_link_trigger(&block, at.offset));
    if let Some((start, end, _)) = trigger {
      self.dispatch(EditorCommand::SetLink {
        block_index: at.node,
        start,
        end,
        href: Some(href.to_owned()),
        text: Some(title.to_owned()),
      });
    }
    self.request_focus();
  }

  // ── Unified Command Dispatch ─────────────────────────────────────────────

  /// Executes an [`EditorCommand`] on the headless `EditorSession`, propagates
  /// minimal reactive updates (`structure_rev` ONLY on structural changes,
  /// `block_revs[id]` ONLY for dirty blocks), and triggers persistence.
  pub fn dispatch(&self, cmd: EditorCommand) -> EditorPatch {
    let scroll_mode = if matches!(
      cmd,
      EditorCommand::SplitBlock
        | EditorCommand::InsertText { .. }
        | EditorCommand::ImeUpdate { .. }
        | EditorCommand::DeleteBackward
        | EditorCommand::DeleteForward
        | EditorCommand::Paste { .. }
        | EditorCommand::PluginMarkdown { .. }
        | EditorCommand::Undo
        | EditorCommand::Redo
        | EditorCommand::InsertDivider
        | EditorCommand::InsertImage { .. }
        | EditorCommand::ApplySlashCommand { .. }
        | EditorCommand::AppendEmptyParagraph
        | EditorCommand::PrependEmptyParagraph
    ) {
      Some(ScrollMode::KeepVisible)
    } else {
      None
    };
    self.dispatch_inner_opts(cmd, true, scroll_mode, false)
  }

  fn dispatch_inner(
    &self,
    cmd: EditorCommand,
    emit_persist: bool,
    scroll_mode: Option<ScrollMode>,
  ) -> EditorPatch {
    self.dispatch_inner_opts(cmd, emit_persist, scroll_mode, false)
  }

  fn dispatch_inner_opts(
    &self,
    cmd: EditorCommand,
    emit_persist: bool,
    scroll_mode: Option<ScrollMode>,
    suppress_block_revs: bool,
  ) -> EditorPatch {
    if matches!(&cmd, EditorCommand::SetSelection { .. }) {
      self.title_selection_start.set(None);
    }
    let title_start = self.title_selection_start.get_untracked();
    if (self.reading_mode.get_untracked() || title_start.is_some())
      && !matches!(
        &cmd,
        EditorCommand::SetSelection { .. }
          | EditorCommand::FindReplace {
            op: FindReplaceOp::FindAll { .. }
          }
          | EditorCommand::TableOp {
            op: TableOp::CopyWhole | TableOp::CopyArea { .. },
            ..
          }
          | EditorCommand::CopySelection { .. }
          | EditorCommand::ExportMarkdown { .. }
          | EditorCommand::ApplyRemoteUpdate { .. }
          | EditorCommand::FlushHistoryBatch
      )
    {
      self.protect_title_selection();
      return self.unchanged_patch();
    }
    if let Some(start) = title_start
      && let EditorCommand::CopySelection { image_urls } = &cmd
    {
      return EditorPatch {
        clipboard_out: self
          .page_clipboard(start, image_urls)
          .map(|copied| self.copied_outside(copied)),
        ..self.unchanged_patch()
      };
    }
    self.apply_command(cmd, emit_persist, scroll_mode, suppress_block_revs)
  }

  fn unchanged_patch(&self) -> EditorPatch {
    let s = self.session.borrow();
    EditorPatch {
      content_revision: s.content_revision(),
      selection: s.selection().cloned(),
      active_marks: s.active_marks(),
      can_undo: s.can_undo(),
      can_redo: s.can_redo(),
      ..EditorPatch::default()
    }
  }

  fn apply_command(
    &self,
    cmd: EditorCommand,
    emit_persist: bool,
    scroll_mode: Option<ScrollMode>,
    suppress_block_revs: bool,
  ) -> EditorPatch {
    let may_touch_front_matter = matches!(
      cmd,
      EditorCommand::Undo | EditorCommand::Redo | EditorCommand::ApplyRemoteUpdate { .. }
    );
    let mut patch = {
      let mut s = self.session.borrow_mut();
      s.dispatch(cmd)
    };
    patch.clipboard_out = patch
      .clipboard_out
      .map(|copied| self.copied_outside(copied));

    // 1. Check whether top-level block structure (IDs / order / count) or any
    // block's effective kind changed without cloning all block IDs on plain edits.
    let (structure_changed, kind_changed, wc, bc, ol, can_u, can_r, ak, al, am, sel, fm) = {
      let s = self.session.borrow();
      let blocks = s.blocks();
      let structure_changed = {
        let mut cached = self.cached_ids.borrow_mut();
        let same =
          blocks.len() == cached.len() && blocks.iter().zip(cached.iter()).all(|(b, c)| b.id == *c);
        if same {
          false
        } else {
          cached.clear();
          cached.extend(blocks.iter().map(|b| b.id.clone()));
          let mut idx_map = self.id_to_index.borrow_mut();
          idx_map.clear();
          idx_map.reserve(cached.len());
          for (i, id) in cached.iter().enumerate() {
            idx_map.insert(id.clone(), i);
          }
          true
        }
      };
      let kind_changed = if structure_changed {
        let mut kinds = self.cached_kinds.borrow_mut();
        kinds.clear();
        kinds.extend(blocks.iter().map(|b| effective_block_kind(b).to_owned()));
        true
      } else if patch.content_changed {
        let idx_map = self.id_to_index.borrow();
        let mut kinds = self.cached_kinds.borrow_mut();
        if kinds.len() != blocks.len() {
          kinds.clear();
          kinds.extend(blocks.iter().map(|b| effective_block_kind(b).to_owned()));
          true
        } else {
          let mut changed = false;
          for bp in &patch.dirty_blocks {
            if let BlockPatch::Upsert { block, .. } = bp
              && let Some(&idx) = idx_map.get(block.id.as_str())
              && idx < blocks.len()
            {
              let next_kind = effective_block_kind(&blocks[idx]);
              if kinds[idx] != next_kind {
                kinds[idx].clear();
                kinds[idx].push_str(next_kind);
                changed = true;
              }
            }
          }
          changed
        }
      } else {
        false
      };
      let wc = if patch.content_changed {
        if structure_changed {
          let (per_block_wc, total_wc) = compute_block_word_counts(blocks);
          *self.block_word_counts.borrow_mut() = per_block_wc;
          self.total_word_count.set(total_wc);
          Some(total_wc)
        } else {
          let idx_map = self.id_to_index.borrow();
          let mut per_block = self.block_word_counts.borrow_mut();
          if per_block.len() != blocks.len() {
            let (rebuilt, total_wc) = compute_block_word_counts(blocks);
            *per_block = rebuilt;
            self.total_word_count.set(total_wc);
            Some(total_wc)
          } else {
            let mut total_wc = self.total_word_count.get();
            for bp in &patch.dirty_blocks {
              if let BlockPatch::Upsert { block, .. } = bp
                && let Some(&idx) = idx_map.get(block.id.as_str())
                && idx < blocks.len()
              {
                let old_wc = per_block[idx];
                let new_wc = count_block_words(&blocks[idx]);
                if new_wc != old_wc {
                  total_wc.words = total_wc
                    .words
                    .saturating_sub(old_wc.words)
                    .saturating_add(new_wc.words);
                  total_wc.chars = total_wc
                    .chars
                    .saturating_sub(old_wc.chars)
                    .saturating_add(new_wc.chars);
                  per_block[idx] = new_wc;
                }
              }
            }
            self.total_word_count.set(total_wc);
            Some(total_wc)
          }
        }
      } else {
        None
      };
      let bc = blocks.len();
      let ol = if patch.content_changed {
        let needs_outline = structure_changed || {
          let hids = self.heading_ids.borrow();
          patch.dirty_blocks.iter().any(|bp| match bp {
            BlockPatch::Upsert { block, .. } => {
              block.kind == "heading" || hids.contains(block.id.as_str())
            }
            BlockPatch::Remove { block_id } => hids.contains(block_id.as_str()),
            BlockPatch::Reorder { .. } => true,
          })
        };
        if needs_outline {
          let (items, next_hids) = compute_outline_with_ids(blocks);
          *self.heading_ids.borrow_mut() = next_hids;
          Some(items)
        } else {
          None
        }
      } else {
        None
      };
      let (ak, al, am) = compute_active_state(&s);
      let fm = if patch.content_changed && may_touch_front_matter {
        Some(read_root_front_matter(s.doc(), s.root_block_id()))
      } else {
        None
      };
      (
        structure_changed,
        kind_changed,
        wc,
        bc,
        ol,
        s.can_undo(),
        s.can_redo(),
        ak,
        al,
        am,
        s.selection().cloned(),
        fm,
      )
    };

    if structure_changed {
      // Prune signals for deleted block IDs so the map stays O(live_blocks).
      {
        let idx_map = self.id_to_index.borrow();
        self
          .block_revs
          .borrow_mut()
          .retain(|id, _| idx_map.contains_key(id));
      }
      self
        .structure_rev
        .set(self.structure_rev.get_untracked().wrapping_add(1));
    }
    if kind_changed {
      self
        .block_kind_rev
        .set(self.block_kind_rev.get_untracked().wrapping_add(1));
    }

    // 2. Bump ONLY the per-block signals for dirty blocks (never re-renders siblings!).
    // Collect first and drop the `RefCell` borrow BEFORE calling `.set(...)` so
    // synchronous reactive observers can safely call `block_rev_signal(...)`.
    if !suppress_block_revs && !patch.dirty_blocks.is_empty() {
      let to_bump: Vec<Signal<u64>> = {
        let revs = self.block_revs.borrow();
        patch
          .dirty_blocks
          .iter()
          .filter_map(|bp| {
            let id = match bp {
              BlockPatch::Upsert { block, .. } => Some(block.id.as_str()),
              BlockPatch::Remove { block_id } => Some(block_id.as_str()),
              BlockPatch::Reorder { .. } => None,
            };
            id.and_then(|k| revs.get(k).copied())
          })
          .collect()
      };
      for sig in to_bump {
        sig.set(sig.get_untracked().wrapping_add(1));
      }
    }

    // 3. Update selection & lightweight header signals.
    self.selection_sig.set(sel.clone());
    set_if_changed(self.can_undo, can_u);
    set_if_changed(self.can_redo, can_r);
    set_if_changed(self.active_kind, ak);
    set_if_changed(self.active_level, al);
    if self.table_text.get_untracked().is_some() {
      self.publish_table_text_state();
    } else {
      set_if_changed(self.active_marks, am);
    }
    set_if_changed(self.block_count, bc);

    if let Some(wc_str) = wc {
      set_if_changed(self.word_count, wc_str);
    }
    if let Some(ol_vec) = ol {
      set_if_changed(self.outline, ol_vec);
    }
    if let Some(fm_str) = fm {
      set_if_changed(self.front_matter, fm_str);
    }

    if let Some(mode) = scroll_mode
      && let Some(ref s) = sel
    {
      match mode {
        ScrollMode::Jump => self.request_scroll_to_block(s.focus_node()),
        ScrollMode::KeepVisible => self.request_keep_block_visible(s.focus_node()),
      }
    }

    if patch.content_changed {
      set_if_changed(self.last_edited, String::from(DEFAULT_STATUS_TEXT));
      self
        .session_rev
        .set(self.session_rev.get_untracked().wrapping_add(1));
      if emit_persist {
        if self.crdt_synced.get() {
          if let Some(diff) = patch.crdt_update.clone().filter(|d| !d.is_empty()) {
            let crdt_cb = self.on_crdt_diff.borrow().clone();
            if let Some(crdt_cb) = crdt_cb {
              crdt_cb(diff);
            }
          }
        } else {
          self.note_unsynced(patch.crdt_update.as_deref());
        }
        let dirty_cb = self.on_dirty.borrow().clone();
        if let Some(dirty_cb) = dirty_cb {
          self.pending_persist.set(true);
          dirty_cb();
        } else {
          let cb = self.on_persist.borrow().clone();
          if let Some(cb) = cb {
            let md = self.export_markdown();
            cb(md, patch.crdt_update.clone());
          }
        }
      }
    }

    patch
  }

  // ── High-Level Editing & Formatting Operations ───────────────────────────

  pub fn undo(&self) {
    self.dispatch(EditorCommand::Undo);
  }

  pub fn redo(&self) {
    self.dispatch(EditorCommand::Redo);
  }

  pub(crate) fn table_text(&self) -> Option<(String, TableTextRange)> {
    self.table_text.get_untracked()
  }

  pub(crate) fn set_table_text(&self, next: Option<(String, TableTextRange)>) {
    if self.table_text.get_untracked() == next {
      return;
    }
    self.table_text.set(next);
    self.publish_table_text_state();
  }

  fn publish_table_text_state(&self) {
    let table = self.table_text().and_then(|(id, range)| {
      let block = self.block_at(self.index_of_block_id(&id)?)?;
      Some((TableModel::from_block_data(&block.data), range))
    });
    let Some((table, range)) = table else {
      set_if_changed(self.table_align, None);
      let (_, _, marks) = compute_active_state(&self.session.borrow());
      set_if_changed(self.active_marks, marks);
      return;
    };
    let caret = range.text.filter(|(s, e)| s == e).map(|(s, _)| s);
    let marks = ["bold", "italic", "strike", "highlight", "code", "link"]
      .into_iter()
      .filter(|kind| match caret {
        Some(at) => table
          .rows
          .get(range.r0)
          .and_then(|row| row.get(range.c0))
          .is_some_and(|cell| {
            cell
              .marks
              .iter()
              .any(|m| m.kind == *kind && m.start < at && at <= m.end)
          }),
        None => table.range_has_mark(&range, kind),
      })
      .map(str::to_owned)
      .collect();
    set_if_changed(self.active_marks, marks);
    let align = table.align_for(range.c0);
    let shared = (range.c0..=range.c1).all(|c| table.align_for(c) == align);
    set_if_changed(
      self.table_align,
      Some(if shared {
        align.to_owned()
      } else {
        String::new()
      }),
    );
  }

  pub fn table_align_signal(&self) -> Signal<Option<String>> {
    self.table_align
  }

  /// Aligns the columns of the active cell or cell rectangle.
  pub fn align_table_columns(&self, align: &str) {
    if let Some((id, range)) = self.table_text()
      && let Some(idx) = self.index_of_block_id(&id)
    {
      self.table_op(
        idx,
        TableOp::SetColumnsAlign {
          c0: range.c0,
          c1: range.c1,
          align: align.to_owned(),
        },
      );
    }
  }

  pub fn toggle_mark(&self, mark_name: &str) {
    if let Some((id, range)) = self.table_text() {
      if let Some(idx) = self.index_of_block_id(&id) {
        self.table_op(
          idx,
          TableOp::ToggleMark {
            range,
            kind: mark_name.to_owned(),
          },
        );
      }
      return;
    }
    self.dispatch(EditorCommand::ToggleMark {
      kind: mark_name.to_owned(),
      href: None,
    });
  }

  pub fn set_block_type(&self, kind: &str, level: Option<u64>) {
    let _ = self.try_set_block_type(kind, level);
  }

  /// Returns `true` when the current selection contains at least one
  /// convertible text block for `kind` AND every such convertible block already
  /// matches `(kind, level)`. Used by toolbar toggle buttons so mixed
  /// multi-line selections convert uniformly instead of prematurely toggling off.
  pub fn selection_all_convertible_match(&self, kind: &str, level: Option<u64>) -> bool {
    let canonical = canonical_block_kind(kind);
    let sess = self.session.borrow();
    let Some(sel) = sess.selection() else {
      return false;
    };
    let blocks = sess.blocks();
    if blocks.is_empty() {
      return false;
    }
    let (lo, hi) = match sel.normalized() {
      mica_editor::NormalizedSelection::BlockAtom { block_index }
      | mica_editor::NormalizedSelection::TableArea { block_index, .. } => {
        (block_index, block_index)
      }
      mica_editor::NormalizedSelection::Text { start, end } => (start.node, end.node),
    };
    let last = blocks.len() - 1;
    let lo = lo.min(last);
    let hi = hi.clamp(lo, last);

    let mut matched_count = 0usize;
    for b in blocks.iter().take(hi + 1).skip(lo) {
      let eligible = if canonical == "code_block" {
        b.is_convertible_text_block()
      } else {
        b.is_inline_text()
      };
      if !eligible {
        continue;
      }
      matched_count += 1;
      let eff = effective_block_kind(b);
      if eff != canonical {
        return false;
      }
      if canonical == "heading"
        && let Some(want_lvl) = level
        && b.data.get("level").and_then(Value::as_u64).unwrap_or(1) != want_lvl
      {
        return false;
      }
    }
    if canonical == "code_block" {
      // Only toggle off when a single plain code block is targeted; selecting
      // multiple code blocks merges them into one.
      matched_count == 1
    } else {
      matched_count > 0
    }
  }

  /// Converts the focused or selected convertible text block(s) to `kind`.
  /// Returns `true` if any document change was applied, or `false` when the
  /// selection covers only non-convertible special blocks (e.g. table, image,
  /// divider, math, Mermaid/board/database widgets).
  pub fn try_set_block_type(&self, kind: &str, level: Option<u64>) -> bool {
    let canonical = canonical_block_kind(kind);
    match canonical {
      "divider" => {
        self.insert_divider();
        return true;
      }
      "table" => {
        self.insert_table(3, 3);
        return true;
      }
      "math" | "math_block" | "mermaid" | "board" | "image" => {
        self.insert_custom_block(canonical, "", None);
        return true;
      }
      _ => {}
    }

    // When there is no body selection yet (e.g. clicking the top toolbar right
    // after creating a blank page while focus is still in the title input):
    // convert a trailing empty paragraph in place, or for `code_block` append
    // a fresh code block at the end of the document.
    if self.selection().is_none() {
      let last = self.block_len().saturating_sub(1);
      let last_is_empty_para = self
        .block_at(last)
        .is_some_and(|b| b.kind == "paragraph" && b.text.is_empty());
      if last_is_empty_para {
        self.set_selection(DocSelection::caret(last, 0));
      } else if canonical == "code_block" {
        self.insert_custom_block("code_block", "", None);
        return true;
      } else {
        return false;
      }
    }

    let Some(sel) = self.selection() else {
      return false;
    };
    let is_multi = sel.is_multi_node();
    let has_convertible = {
      let sess = self.session.borrow();
      let blocks = sess.blocks();
      if blocks.is_empty() {
        false
      } else {
        let (lo, hi) = match sel.normalized() {
          mica_editor::NormalizedSelection::BlockAtom { block_index }
          | mica_editor::NormalizedSelection::TableArea { block_index, .. } => {
            (block_index, block_index)
          }
          mica_editor::NormalizedSelection::Text { start, end } => (start.node, end.node),
        };
        let last = blocks.len() - 1;
        let lo = lo.min(last);
        let hi = hi.clamp(lo, last);
        blocks.iter().take(hi + 1).skip(lo).any(|b| {
          if canonical == "code_block" || !is_multi {
            b.is_convertible_text_block()
          } else {
            b.is_inline_text()
          }
        })
      }
    };
    if !has_convertible {
      return false;
    }

    let data = match canonical {
      "heading" => Some(json!({ "level": level.unwrap_or(1).clamp(1, 6) })),
      "todo" => Some(json!({ "checked": false })),
      "code_block" => Some(json!({ "language": "" })),
      _ => None,
    };
    if is_multi {
      self.dispatch(EditorCommand::BatchTransform {
        kind: canonical.to_owned(),
        data,
      });
    } else {
      self.dispatch(EditorCommand::TransformBlock {
        kind: canonical.to_owned(),
        data,
      });
    }
    if canonical == "code_block" {
      self.request_focus();
    }
    true
  }

  pub fn insert_divider(&self) {
    self.dispatch(EditorCommand::InsertDivider);
  }

  pub fn insert_table(&self, rows: usize, cols: usize) {
    let r = rows.max(2);
    let c = cols.max(2);
    let mut table_rows = Vec::with_capacity(r);
    for _ in 0..r {
      table_rows.push(Value::Array(vec![Value::String(String::new()); c]));
    }
    let aligns = vec![Value::String(String::new()); c];
    let data = json!({ "rows": table_rows, "aligns": aligns });
    self.insert_block_after_caret("table", "", data);
  }

  pub fn insert_custom_block(&self, kind: &str, text: &str, language: Option<&str>) {
    match kind {
      "divider" => self.insert_divider(),
      "image" => {
        let (url, alt) = match language {
          Some(u) if !u.is_empty() => (Some(u.to_owned()), text.to_owned()),
          _ => (Some(text.to_owned()), String::new()),
        };
        self.dispatch(EditorCommand::InsertImage {
          file_id: None,
          url,
          name: None,
          alt,
          align: Some("left".to_owned()),
        });
      }
      "math" | "math_block" => {
        let src = if text.trim().is_empty() {
          r"E = mc^2"
        } else {
          text
        };
        self.insert_block_after_caret("math_block", src, Value::Null);
      }
      "mermaid" => {
        let src = if text.trim().is_empty() {
          "graph LR\n  A[Mica] --> B[Pure Rust]"
        } else {
          text
        };
        self.insert_block_after_caret("code_block", src, json!({ "language": "mermaid" }));
      }
      "board" | "mica-board" => {
        let src = if text.trim().is_empty() {
          crate::i18n::starter_board_json("whiteboard")
        } else {
          text.to_owned()
        };
        self.insert_block_after_caret("code_block", &src, json!({ "language": "mica-board" }));
      }
      "database" | "mica-db" => {
        let src = if text.trim().is_empty() {
          crate::embedded_db::starter_embedded_db_json()
        } else {
          text.to_owned()
        };
        self.insert_block_after_caret("code_block", &src, json!({ "language": "mica-db" }));
      }
      "code_block" | "code" => {
        let lang = language.unwrap_or_default();
        self.insert_block_after_caret("code_block", text, json!({ "language": lang }));
        self.request_focus();
      }
      other => {
        self.insert_block_after_caret(other, text, Value::Null);
      }
    }
  }

  fn insert_block_after_caret(&self, kind: &str, text: &str, data: Value) {
    let sel = match self.selection() {
      Some(s) => s,
      None => {
        let last = self.block_len().saturating_sub(1);
        let end_off = self.block_at(last).map(|b| utf16_len(&b.text)).unwrap_or(0);
        let fallback = DocSelection::caret(last, end_off);
        self.dispatch_inner(
          EditorCommand::SetSelection {
            selection: Some(fallback.clone()),
          },
          false,
          None,
        );
        fallback
      }
    };
    let cur_idx = sel.focus_node();
    let cur_empty = self
      .block_at(cur_idx)
      .is_some_and(|b| b.kind == "paragraph" && b.text.is_empty());
    if cur_empty {
      self.dispatch(EditorCommand::ApplySlashCommand {
        start: 0,
        end: 0,
        kind: kind.to_owned(),
        data,
      });
      if !text.is_empty() {
        self.update_block_source_at(cur_idx, text);
      }
    } else {
      let end_off = self
        .block_at(cur_idx)
        .map(|b| utf16_len(&b.text))
        .unwrap_or(0);
      self.dispatch(EditorCommand::SetSelection {
        selection: Some(DocSelection::caret(cur_idx, end_off)),
      });
      self.dispatch(EditorCommand::SplitBlock);
      let new_idx = self
        .selection()
        .map(|s| s.focus_node())
        .unwrap_or(cur_idx + 1);
      self.dispatch(EditorCommand::ApplySlashCommand {
        start: 0,
        end: 0,
        kind: kind.to_owned(),
        data,
      });
      if !text.is_empty() {
        self.update_block_source_at(new_idx, text);
      }
    }
  }

  pub fn set_quote_alert(&self, alert: &str) {
    let data = if alert.trim().is_empty() {
      json!({})
    } else {
      json!({ "alert": alert.trim() })
    };
    self.dispatch(EditorCommand::TransformBlock {
      kind: "quote".to_owned(),
      data: Some(data),
    });
  }

  /// Replaces the `/query` token ending at the caret (preserving preceding text)
  /// and applies the chosen slash command block/callout/board template.
  pub fn replace_slash_token_and_apply(
    &self,
    kind: &str,
    level: Option<u64>,
    alert: Option<&str>,
    template: Option<&str>,
  ) {
    let sel = self
      .selection()
      .unwrap_or_else(|| DocSelection::caret(0, 0));
    let focus = sel.focus_pos();
    let bi = focus.node;
    let caret = focus.offset;
    let (slash_start, slash_end) = self
      .block_at(bi)
      .and_then(|b| {
        let prefix = utf16_slice(&b.text, 0, caret);
        let slash_byte = prefix.rfind('/')?;
        let before = &prefix[..slash_byte];
        if !before.is_empty() && !before.ends_with(|c: char| c.is_whitespace()) {
          return None;
        }
        let s_u16 = utf16_len(before);
        Some((s_u16, caret))
      })
      .unwrap_or((caret, caret));

    let delete_slash = || {
      if slash_end > slash_start {
        self.dispatch(EditorCommand::SetSelection {
          selection: Some(DocSelection::from_positions(
            DocPosition::new(bi, slash_start),
            DocPosition::new(bi, slash_end),
          )),
        });
        self.dispatch(EditorCommand::DeleteBackward);
      }
    };

    match kind {
      "heading" => {
        delete_slash();
        self.set_block_type("heading", level);
      }
      "bulleted_list" | "numbered_list" | "todo" => {
        delete_slash();
        self.set_block_type(kind, None);
      }
      "quote" => {
        delete_slash();
        self.set_quote_alert(alert.unwrap_or(""));
      }
      "code_block" => {
        delete_slash();
        // Default to auto language detection (`None` -> `""`) so pasting/typing
        // shell, Python, JSON, Rust, etc. detects and highlights automatically.
        self.insert_custom_block("code_block", "", None);
        // `insert_custom_block("code_block", ...)` already requested focus on
        // the live code block editor — do NOT steal focus back to the prose sink!
        return;
      }
      "math" | "math_block" => {
        delete_slash();
        self.insert_custom_block("math", r"E = mc^2", None);
      }
      "mermaid" => {
        delete_slash();
        self.insert_custom_block("mermaid", "graph LR\n  A[Mica] --> B[Pure Rust]", None);
      }
      "board" => {
        delete_slash();
        let starter = crate::i18n::starter_board_json(template.unwrap_or("whiteboard"));
        self.insert_custom_block("board", &starter, None);
      }
      "database" | "mica-db" => {
        delete_slash();
        let starter = crate::embedded_db::starter_embedded_db_json();
        self.insert_custom_block("database", &starter, None);
      }
      "table" => {
        delete_slash();
        self.insert_table(2, 2);
      }
      "divider" => {
        delete_slash();
        self.insert_divider();
      }
      "image" => {
        delete_slash();
        self.insert_custom_block("image", "", Some(""));
      }
      _ => {
        delete_slash();
        self.set_block_type("paragraph", None);
      }
    }
    self.request_focus();
  }

  /// Updates the raw text/source of block at `block_index` (e.g. embedded board
  /// 3-way merged JSON or external replace) and refreshes that block's view.
  pub fn update_block_source_at(&self, block_index: usize, new_source: &str) {
    self.dispatch_inner_opts(
      EditorCommand::SetBlockText {
        block_index,
        text: new_source.to_owned(),
      },
      true,
      None,
      false,
    );
  }

  /// Updates a single JSON `data` key on block at `block_index` (e.g. `language`,
  /// `wrap`, `lineNumbers`, `title`, `width`, `height`, `align`, `alert`).
  pub fn update_block_data_attr_at(&self, block_index: usize, key: &str, value: Value) {
    let block_info = self.block_at(block_index);
    let Some(block) = block_info else {
      return;
    };
    if key == "language" && block.kind == "code_block" {
      let lang = value.as_str().map(str::to_owned);
      self.dispatch(EditorCommand::SetCodeLanguage {
        block_index,
        language: lang,
      });
      return;
    }
    let mut map = match block.data {
      Value::Object(m) => m,
      _ => Map::new(),
    };
    if value.is_null() {
      map.remove(key);
    } else {
      map.insert(key.to_owned(), value);
    }
    let next_data = if map.is_empty() {
      Value::Null
    } else {
      Value::Object(map)
    };
    let prev_sel = self.selection();
    let _ = self.dispatch_inner(
      EditorCommand::SetSelection {
        selection: Some(DocSelection::caret(block_index, 0)),
      },
      false,
      None,
    );
    self.dispatch_inner(
      EditorCommand::TransformBlock {
        kind: block.kind,
        data: Some(next_data),
      },
      true,
      None,
    );
    if let Some(sel) = prev_sel {
      let _ = self.dispatch_inner(
        EditorCommand::SetSelection {
          selection: Some(sel),
        },
        false,
        None,
      );
    }
  }

  pub fn insert_image_block(
    &self,
    file_id: Option<String>,
    url: Option<String>,
    name: Option<String>,
    alt: &str,
  ) {
    self.dispatch(EditorCommand::InsertImage {
      file_id,
      url,
      name,
      alt: alt.to_owned(),
      align: Some("left".to_owned()),
    });
  }

  /// Insert a new `MCEF` end-to-end encrypted image block carrying `file_id`,
  /// decrypted display `name` (inside the encrypted CRDT), and `data.e2ee_file`.
  pub fn insert_encrypted_image_block(
    &self,
    file_id: String,
    name: String,
    alt: &str,
    e2ee_meta: &mica_api_types::e2ee::E2eeFileBlockMeta,
  ) {
    let before: std::collections::HashSet<String> = (0..self.block_len())
      .filter_map(|i| self.block_at(i).map(|b| b.id))
      .collect();
    self.insert_image_block(Some(file_id.clone()), None, Some(name.clone()), alt);
    let inserted_id = (0..self.block_len())
      .filter_map(|i| self.block_at(i))
      .find(|b| b.kind == "image" && !before.contains(&b.id))
      .map(|b| b.id);
    if let Some(bid) = inserted_id {
      self.set_encrypted_image_source_by_id(&bid, file_id, name, e2ee_meta);
    }
  }

  /// Replaces an existing image block with an `MCEF` encrypted attachment,
  /// storing `data.e2ee_file` alongside `file_id` and `name`.
  pub fn set_encrypted_image_source_by_id(
    &self,
    block_id: &str,
    file_id: String,
    name: String,
    e2ee_meta: &mica_api_types::e2ee::E2eeFileBlockMeta,
  ) -> bool {
    let idx = {
      let sess = self.session.borrow();
      sess
        .blocks()
        .iter()
        .position(|b| b.id == block_id && b.kind == "image")
    };
    let Some(block_index) = idx else {
      return false;
    };
    let Some(block) = self.block_at(block_index) else {
      return false;
    };
    let mut map = match block.data {
      Value::Object(m) => m,
      _ => Map::new(),
    };
    map.insert("file_id".to_owned(), Value::String(file_id));
    map.insert("name".to_owned(), Value::String(name));
    map.remove("url");
    map.remove("src");
    if let Ok(meta_val) = serde_json::to_value(e2ee_meta) {
      map.insert("e2ee_file".to_owned(), meta_val);
    }
    let prev_sel = self.selection();
    let _ = self.dispatch_inner(
      EditorCommand::SetSelection {
        selection: Some(DocSelection::caret(block_index, 0)),
      },
      false,
      None,
    );
    self.dispatch_inner(
      EditorCommand::TransformBlock {
        kind: "image".to_owned(),
        data: Some(Value::Object(map)),
      },
      true,
      None,
    );
    if let Some(sel) = prev_sel {
      let _ = self.dispatch_inner(
        EditorCommand::SetSelection {
          selection: Some(sel),
        },
        false,
        None,
      );
    }
    true
  }

  /// Replaces an existing image block's source (`file_id` / `url` / `name`) by
  /// its stable block `id`, preserving `width`, `align`, and `caption` — used
  /// after async upload, replace-from-file, or external-URL re-hosting.
  pub fn set_image_source_by_id(
    &self,
    block_id: &str,
    file_id: Option<String>,
    url: Option<String>,
    name: Option<String>,
  ) -> bool {
    let idx = {
      let sess = self.session.borrow();
      sess
        .blocks()
        .iter()
        .position(|b| b.id == block_id && b.kind == "image")
    };
    let Some(block_index) = idx else {
      return false;
    };
    let Some(block) = self.block_at(block_index) else {
      return false;
    };
    let mut map = match block.data {
      Value::Object(m) => m,
      _ => Map::new(),
    };
    match file_id {
      Some(fid) if !fid.trim().is_empty() => {
        map.insert("file_id".to_owned(), Value::String(fid));
        map.remove("url");
        map.remove("src");
        map.remove("e2ee_file");
      }
      _ => {
        map.remove("file_id");
        map.remove("e2ee_file");
      }
    }
    if let Some(u) = url.filter(|s| !s.trim().is_empty()) {
      map.insert("url".to_owned(), Value::String(u));
    }
    if let Some(n) = name.filter(|s| !s.trim().is_empty()) {
      map.insert("name".to_owned(), Value::String(n));
    }
    let next_data = if map.is_empty() {
      Value::Null
    } else {
      Value::Object(map)
    };
    let prev_sel = self.selection();
    let _ = self.dispatch_inner(
      EditorCommand::SetSelection {
        selection: Some(DocSelection::caret(block_index, 0)),
      },
      false,
      None,
    );
    self.dispatch_inner(
      EditorCommand::TransformBlock {
        kind: "image".to_owned(),
        data: Some(next_data),
      },
      true,
      None,
    );
    if let Some(sel) = prev_sel {
      let _ = self.dispatch_inner(
        EditorCommand::SetSelection {
          selection: Some(sel),
        },
        false,
        None,
      );
    }
    true
  }

  /// Collects all `(file_id, name)` pairs referenced by `image` blocks in the
  /// current document so selection copy/cut can resolve permanent `/blob` URLs.
  pub fn document_image_file_ids(&self) -> Vec<(String, Option<String>)> {
    let sess = self.session.borrow();
    let mut out = Vec::new();
    for b in sess.blocks() {
      if b.kind == "image"
        && let Some(fid) = b
          .data
          .get("file_id")
          .and_then(Value::as_str)
          .map(str::trim)
          .filter(|s| !s.is_empty())
      {
        let name = b
          .data
          .get("name")
          .and_then(Value::as_str)
          .map(str::trim)
          .filter(|s| !s.is_empty())
          .map(str::to_owned);
        out.push((fid.to_owned(), name));
      }
    }
    out
  }

  pub fn delete_block_at(&self, block_index: usize) {
    self.delete_block_range(block_index, block_index);
  }

  /// Deletes the block at `block_index` (e.g. pressing Backspace at offset 0 of
  /// a code block) and places the caret cleanly on the neighboring block.
  pub fn delete_block_and_focus_neighbor(&self, block_index: usize) {
    let count = self.block_len();
    if count == 0 || block_index >= count {
      return;
    }
    self.delete_block_at(block_index);
    let new_count = self.block_len();
    if new_count == 0 {
      return;
    }
    let target_idx = if block_index > 0 {
      (block_index - 1).min(new_count - 1)
    } else {
      0
    };
    let target_off = if block_index > 0 {
      self
        .block_at(target_idx)
        .map(|b| utf16_len(&b.text))
        .unwrap_or(0)
    } else {
      0
    };
    self.dispatch_inner(
      EditorCommand::SetSelection {
        selection: Some(DocSelection::caret(target_idx, target_off)),
      },
      false,
      Some(ScrollMode::KeepVisible),
    );
    self.request_focus();
  }

  pub fn toggle_todo_at(&self, block_index: usize) {
    self.dispatch(EditorCommand::ToggleTodo { block_index });
  }

  pub fn table_op(&self, block_index: usize, op: TableOp) -> EditorPatch {
    self.dispatch(EditorCommand::TableOp { block_index, op })
  }

  /// Like [`Self::table_op`], but suppresses self-remounting while typing inside a focused cell.
  pub fn table_op_live(&self, block_index: usize, op: TableOp) -> EditorPatch {
    self.dispatch_inner_opts(EditorCommand::TableOp { block_index, op }, true, None, true)
  }

  /// Copies a rectangular sub-grid `(r0..=r1, c0..=c1)` of table block `block_index`.
  pub fn copy_table_area(
    &self,
    block_index: usize,
    r0: usize,
    c0: usize,
    r1: usize,
    c1: usize,
  ) -> Option<ClipboardPayload> {
    let block = self.block_at(block_index)?;
    if block.kind != "table" {
      return None;
    }
    let model = mica_editor::TableModel::from_block_data(&block.data);
    let payload = model.copy_area(r0, c0, r1, c1);
    if payload.plain.is_empty() && payload.markdown.is_empty() && payload.html.is_empty() {
      None
    } else {
      Some(payload)
    }
  }

  /// Sets selection to `block_index` at UTF-16 `offset` and scrolls it into view.
  pub fn focus_block(&self, block_index: usize, offset: u32) {
    let clamped_idx = block_index.min(self.block_len().saturating_sub(1));
    let max_off = self
      .block_at(clamped_idx)
      .map(|b| utf16_len(&b.text))
      .unwrap_or(0);
    self.dispatch_inner(
      EditorCommand::SetSelection {
        selection: Some(DocSelection::caret(clamped_idx, offset.min(max_off))),
      },
      false,
      Some(ScrollMode::Jump),
    );
    self.request_focus();
  }

  /// Ensures the document ends with an editable empty paragraph (appending one
  /// if the last block has content or is non-paragraph) and focuses it.
  pub fn append_empty_paragraph_and_focus(&self) {
    self.dispatch(EditorCommand::AppendEmptyParagraph);
    self.request_focus();
  }

  /// Inserts an editable empty paragraph at index 0 so existing first-line
  /// content moves down (or focuses the sole empty paragraph on a blank page).
  pub fn prepend_empty_paragraph_and_focus(&self) {
    self.dispatch(EditorCommand::PrependEmptyParagraph);
    self.request_focus();
  }

  /// Prepend a plain unformatted paragraph carrying `text` as body line 1 and
  /// focus `(0, 0)` (used when pressing Enter inside the page title).
  pub fn prepend_plain_paragraph_and_focus(&self, text: String) {
    self.dispatch(EditorCommand::PrependParagraphWithText { text });
    self.request_focus();
  }

  /// Compatibility alias for `lib.rs` / `right_sidebar.rs` outline jump (`pos == block_index`).
  pub fn focus_pos(&self, block_index: usize) {
    self.focus_block(block_index, 0);
  }

  pub fn set_selection(&self, sel: DocSelection) {
    self.dispatch_inner(
      EditorCommand::SetSelection {
        selection: Some(sel),
      },
      false,
      None,
    );
  }

  /// Clears any active document selection / caret (e.g. clicking outside prose).
  pub fn clear_selection(&self) {
    self.title_selection_start.set(None);
    if self.selection().is_some() {
      self.dispatch_inner(EditorCommand::SetSelection { selection: None }, false, None);
    }
  }

  pub fn select_all(&self) {
    let count = self.block_len();
    if count == 0 {
      return;
    }
    let last_idx = count - 1;
    let last_len = self
      .block_at(last_idx)
      .map(|b| utf16_len(&b.text))
      .unwrap_or(0);
    self.set_selection(DocSelection::from_positions(
      DocPosition::new(0, 0),
      DocPosition::new(last_idx, last_len),
    ));
  }

  // ── Structured Clipboard Paste / Copy / Cut ──────────────────────────────

  /// Pastes clipboard `text` and/or `html` through `crates/mica-editor::paste`
  /// and `crates/md-core` (single Markdown source of truth).
  pub fn paste_clipboard(&self, text: &str, html: &str, plain_literal: bool) -> bool {
    let pasted = self.paste_clipboard_blocks(text, html, plain_literal);
    let hook = self.on_paste.borrow().clone();
    if let Some(hook) = hook {
      hook();
    }
    pasted
  }

  fn paste_clipboard_blocks(&self, text: &str, html: &str, plain_literal: bool) -> bool {
    if self.protect_title_selection() {
      return false;
    }
    if text.is_empty() && html.is_empty() {
      return false;
    }
    if plain_literal {
      let patch = self.dispatch(EditorCommand::Paste {
        input: PasteInput::PlainLiteral {
          text: text.to_owned(),
        },
      });
      return patch.content_changed;
    }

    let normalized = normalize_pasted_text(text);
    let text_has_explicit_fence = normalized.lines().any(|l| {
      let t = l.trim_start();
      t.starts_with("```") || t.starts_with("~~~")
    });
    let html_frag = crate::clipboard_platform::extract_cf_html_fragment(html).unwrap_or_default();
    let html_has_semantics = !html_frag.trim().is_empty() && has_semantic_html_tags(&html_frag);
    let html_has_pre = html_frag.to_ascii_lowercase().contains("<pre");
    let html_is_table = crate::clipboard_platform::clipboard_html_is_data_table(&html_frag);

    // 1. Prefer semantic HTML (Windows CF_HTML / text/html copied from v0.14.11
    // Flutter Mica, Notion, Typora, browsers, Word, Feishu, Excel) BEFORE plain
    // text heuristics! Old Flutter Mica intentionally strips Markdown fences from
    // plain text while keeping full `<h3>`, `<pre><code>`, `<ul><li>`, `<code>`
    // structure in `CF_HTML`; preferring `looks_like_mica_markdown` over HTML
    // would false-positive on shell `# comments` / `- flags` / `1. items` inside
    // plain text and throw away all HTML structure.
    // Only skip HTML when plain text itself carries explicit Markdown fences
    // (` ``` `) while HTML lacks `<pre>` and `<table>` (raw Markdown source).
    let prefer_plain_fenced_md = text_has_explicit_fence && !html_has_pre && !html_is_table;
    if html_has_semantics && !prefer_plain_fenced_md {
      let body = parse_html_fragment_to_node(&html_frag);
      let md = html_to_markdown(&body);
      let trimmed = md.trim();
      if !trimmed.is_empty() {
        let patch = self.dispatch(EditorCommand::Paste {
          input: PasteInput::Markdown {
            markdown: trimmed.to_owned(),
            plain: text.to_owned(),
            rich: true,
          },
        });
        if patch.content_changed {
          return true;
        }
      }
    }

    paste_text_or_markdown(text, normalized, |cmd| self.dispatch(cmd))
  }

  pub fn copy_selection(&self) -> Option<ClipboardPayload> {
    self.copy_selection_with_images(self.image_urls())
  }

  pub fn copy_selection_with_images(
    &self,
    image_urls: BTreeMap<String, String>,
  ) -> Option<ClipboardPayload> {
    self.before_copy();
    let patch = self.dispatch_inner(EditorCommand::CopySelection { image_urls }, false, None);
    patch.clipboard_out
  }

  pub fn cut_selection_with_images(
    &self,
    image_urls: BTreeMap<String, String>,
  ) -> Option<ClipboardPayload> {
    self.before_copy();
    let patch = self.dispatch(EditorCommand::CutSelection { image_urls });
    patch.clipboard_out
  }

  // ── Block Range, Links, Find & Front Matter ──────────────────────────────

  pub fn delete_block_range(&self, lo: usize, hi: usize) {
    let count = self.block_len();
    if count == 0 || lo >= count {
      return;
    }
    let hi = hi.min(count - 1);
    let end_off = self.block_at(hi).map(|b| utf16_len(&b.text)).unwrap_or(0);
    self.dispatch_inner(
      EditorCommand::SetSelection {
        selection: Some(DocSelection::from_positions(
          DocPosition::new(lo, 0),
          DocPosition::new(hi, end_off),
        )),
      },
      false,
      None,
    );
    self.dispatch(EditorCommand::DeleteSelectedBlocks);
  }

  pub fn copy_block_range_payload(&self, lo: usize, hi: usize) -> Option<ClipboardPayload> {
    let count = self.block_len();
    if count == 0 || lo >= count {
      return None;
    }
    let hi = hi.min(count - 1);
    let end_off = self.block_at(hi).map(|b| utf16_len(&b.text)).unwrap_or(0);
    let prev = self.selection();
    self.dispatch_inner(
      EditorCommand::SetSelection {
        selection: Some(DocSelection::from_positions(
          DocPosition::new(lo, 0),
          DocPosition::new(hi, end_off),
        )),
      },
      false,
      None,
    );
    let payload = self.copy_selection();
    if let Some(p) = prev {
      self.set_selection(p);
    }
    payload
  }

  pub fn set_link_mark(&self, href: &str) {
    let href = href.trim();
    if href.is_empty() {
      self.unset_link_mark();
      return;
    }
    let Some(sel) = self.selection() else {
      return;
    };
    let start = sel.start_pos();
    let end = sel.end_pos();
    if start.node == end.node && start.offset < end.offset {
      self.dispatch(EditorCommand::SetLink {
        block_index: start.node,
        start: start.offset,
        end: end.offset,
        href: Some(href.to_owned()),
        text: None,
      });
    } else {
      self.dispatch(EditorCommand::ToggleMark {
        kind: "link".to_owned(),
        href: Some(href.to_owned()),
      });
    }
  }

  pub fn unset_link_mark(&self) {
    let Some(sel) = self.selection() else {
      return;
    };
    let start = sel.start_pos();
    let end = sel.end_pos();
    if start.node == end.node && start.offset < end.offset {
      self.dispatch(EditorCommand::SetLink {
        block_index: start.node,
        start: start.offset,
        end: end.offset,
        href: None,
        text: None,
      });
    } else {
      self.dispatch(EditorCommand::ToggleMark {
        kind: "link".to_owned(),
        href: None,
      });
    }
  }

  pub fn current_link_href(&self) -> Option<String> {
    let s = self.session.borrow();
    s.active_marks().link_href
  }

  pub fn selected_text(&self) -> String {
    let s = self.session.borrow();
    let Some(sel) = s.selection() else {
      return String::new();
    };
    if sel.is_collapsed() {
      return String::new();
    }
    mica_editor::selection_clipboard_text(s.blocks(), sel, &BTreeMap::new())
  }

  pub fn find_matches(&self, query: &str) -> Vec<FindMatch> {
    if query.is_empty() {
      self.set_find_highlights(Vec::new(), 0);
      return Vec::new();
    }
    let patch = self.dispatch_inner(
      EditorCommand::FindReplace {
        op: FindReplaceOp::FindAll {
          query: query.to_owned(),
          case_sensitive: false,
        },
      },
      false,
      None,
    );
    let matches = patch.find_matches.unwrap_or_default();
    self.set_find_highlights(matches.clone(), 0);
    matches
  }

  pub fn select_find_match(&self, m: &FindMatch, active_idx: usize) {
    self.find_active_idx.set(active_idx);
    self.dispatch_inner(
      EditorCommand::SetSelection {
        selection: Some(DocSelection::from_positions(
          DocPosition::new(m.block_index, m.start),
          DocPosition::new(m.block_index, m.end),
        )),
      },
      false,
      Some(ScrollMode::Jump),
    );
  }

  pub fn set_front_matter(&self, yaml: &str) {
    if self.reading_mode.get_untracked() {
      return;
    }
    let trimmed = yaml.trim();
    let (crdt_bytes, changed) = {
      let mut s = self.session.borrow_mut();
      let root_id = s.root_block_id().to_owned();
      let cur = read_root_front_matter(s.doc(), &root_id);
      if cur == trimmed {
        (None, false)
      } else {
        let sv = s.state_vector();
        let mut root_data = s
          .doc()
          .to_blocks()
          .into_iter()
          .find(|b| b.id == root_id)
          .and_then(|b| b.data.as_object().cloned())
          .unwrap_or_default();
        if trimmed.is_empty() {
          root_data.remove("front_matter");
        } else {
          root_data.insert("front_matter".into(), Value::String(trimmed.to_owned()));
        }
        let next_val = if root_data.is_empty() {
          Value::Null
        } else {
          Value::Object(root_data)
        };
        s.doc_mut().set_block_data(&root_id, &next_val);
        let diff = s.doc().encode_diff(&sv).ok().filter(|d| !d.is_empty());
        (diff, true)
      }
    };
    if changed {
      self.front_matter.set(trimmed.to_owned());
      self.last_edited.set(String::from(DEFAULT_STATUS_TEXT));
      self
        .session_rev
        .set(self.session_rev.get_untracked().wrapping_add(1));
      if self.crdt_synced.get() {
        if let Some(diff) = crdt_bytes.clone().filter(|d| !d.is_empty()) {
          let crdt_cb = self.on_crdt_diff.borrow().clone();
          if let Some(crdt_cb) = crdt_cb {
            crdt_cb(diff);
          }
        }
      } else {
        self.note_unsynced(crdt_bytes.as_deref());
      }
      let cb = self.on_persist.borrow().clone();
      if let Some(cb) = cb {
        cb(self.export_markdown(), crdt_bytes);
      }
    }
  }

  pub fn export_markdown(&self) -> String {
    let session = self.session.borrow();
    let images = self
      .image_asset_resolver
      .borrow()
      .as_ref()
      .map(|f| f(session.blocks()))
      .unwrap_or_default();
    session.export_markdown(&images)
  }

  pub fn export_html(&self) -> String {
    let session = self.session.borrow();
    let images = self
      .image_asset_resolver
      .borrow()
      .as_ref()
      .map(|f| f(session.blocks()))
      .unwrap_or_default();
    let html = session.export_html(&images, HtmlProfile::Export);
    match self.page_site() {
      Some(site) => html_outside(&html, &site),
      None => html,
    }
  }

  /// Where the open pages have their address: what leaves the editor names pages by it.
  pub(crate) fn set_page_site(&self, site: PageSite) {
    *self.page_site.borrow_mut() = Some(site);
  }

  pub(crate) fn page_site(&self) -> Option<String> {
    let site = self.page_site.borrow().clone();
    site.and_then(|site| site())
  }

  fn copied_outside(&self, mut copied: ClipboardPayload) -> ClipboardPayload {
    if let Some(site) = self.page_site() {
      copied.html = html_outside(&copied.html, &site);
      if copied.markdown.contains("/page/") {
        copied.markdown = mica_client::doc_markdown::rewrite_links(&copied.markdown, |href| {
          page_id(href).map(|_| format!("{site}{href}"))
        });
      }
    }
    copied
  }

  // ── Signal Getters (API-compatible with all shell consumers) ─────────────

  pub fn front_matter_signal(&self) -> Signal<String> {
    self.front_matter
  }
  pub fn word_count_signal(&self) -> Signal<mica_core::WordCount> {
    self.word_count
  }
  pub fn block_count_signal(&self) -> Signal<usize> {
    self.block_count
  }
  pub fn outline_signal(&self) -> Signal<Vec<OutlineItem>> {
    self.outline
  }
  pub fn can_undo_signal(&self) -> Signal<bool> {
    self.can_undo
  }
  pub fn can_redo_signal(&self) -> Signal<bool> {
    self.can_redo
  }
  pub fn active_kind_signal(&self) -> Signal<String> {
    self.active_kind
  }
  pub fn active_level_signal(&self) -> Signal<u64> {
    self.active_level
  }
  pub fn active_marks_signal(&self) -> Signal<Vec<String>> {
    self.active_marks
  }
  pub fn last_edited_signal(&self) -> Signal<String> {
    self.last_edited
  }
  pub fn status_flash_signal(&self) -> Signal<Option<(String, u64)>> {
    self.status_flash
  }
  pub fn set_status_flash(&self, msg: impl Into<String>) {
    let next_gen = self
      .status_flash
      .get_untracked()
      .map(|(_, g)| g.wrapping_add(1))
      .unwrap_or(1);
    // Shared crates report their fixed errors in Chinese.
    let msg = crate::i18n::stored_label(&msg.into());
    self.status_flash.set(Some((msg, next_gen)));
  }
}

// ── Derived Document Metrics & Active State Helpers ──────────────────────────

fn session_from_markdown(markdown: &str) -> EditorSession {
  let session = EditorSession::from_markdown(markdown);
  if session.blocks().is_empty() {
    EditorSession::from_blocks(
      session.root_block_id().to_owned(),
      vec![EditorBlock::new(
        uuid::Uuid::new_v4().to_string(),
        "paragraph",
        "",
      )],
    )
  } else {
    session
  }
}

/// Table cells live in the block's data, so `EditorBlock::text` does not tell them apart.
fn same_table_text(a: &EditorBlock, b: &EditorBlock) -> bool {
  let texts = |block: &EditorBlock| -> Vec<Vec<String>> {
    let rows = TableModel::from_block_data(&block.data).rows.into_iter();
    rows
      .map(|row| row.into_iter().map(|cell| cell.text).collect())
      .collect()
  };
  texts(a) == texts(b)
}

fn set_if_changed<T: Clone + PartialEq + 'static>(sig: Signal<T>, val: T) {
  if sig.get_untracked() != val {
    sig.set(val);
  }
}

fn read_root_front_matter(doc: &MicaDoc, root_id: &str) -> String {
  doc
    .get_block(root_id)
    .and_then(|b| {
      b.data
        .get("front_matter")
        .and_then(Value::as_str)
        .map(str::to_owned)
    })
    .unwrap_or_default()
}

fn compute_outline_with_ids(blocks: &[EditorBlock]) -> (Vec<OutlineItem>, HashSet<String>) {
  let mut items = Vec::new();
  let mut ids = HashSet::new();
  for (idx, b) in blocks.iter().enumerate() {
    if b.kind == "heading" {
      ids.insert(b.id.clone());
      let level = b
        .data
        .get("level")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .clamp(1, 6);
      let label = b.text.trim();
      if !label.is_empty() {
        items.push(OutlineItem {
          block_index: idx,
          pos: idx,
          level,
          text: label.to_owned(),
        });
      }
    }
  }
  (items, ids)
}

fn count_block_words(b: &EditorBlock) -> mica_core::WordCount {
  mica_core::word_count::count_block_parts(&b.kind, &b.text, &b.data)
}

fn compute_block_word_counts(
  blocks: &[EditorBlock],
) -> (Vec<mica_core::WordCount>, mica_core::WordCount) {
  let mut per_block = Vec::with_capacity(blocks.len());
  let mut total = mica_core::WordCount::default();
  for b in blocks {
    let wc = count_block_words(b);
    total = total.saturating_add(wc);
    per_block.push(wc);
  }
  (per_block, total)
}

pub(crate) fn format_word_count_label(total: mica_core::WordCount) -> String {
  tf!(
    "{} 词 · {} 字",
    "{} words · {} characters",
    total.words,
    total.chars
  )
}

fn compute_active_state(session: &EditorSession) -> (String, u64, Vec<String>) {
  let blocks = session.blocks();
  let sel_idx = session.selection().map(|s| s.focus_node()).unwrap_or(0);
  let (kind, level) = blocks
    .get(sel_idx)
    .map(|b| {
      let lvl = if b.kind == "heading" {
        b.data.get("level").and_then(Value::as_u64).unwrap_or(1)
      } else {
        0
      };
      (effective_block_kind(b).to_owned(), lvl)
    })
    .unwrap_or_else(|| ("paragraph".to_owned(), 0));

  let active = session.active_marks();
  let mut marks = Vec::new();
  if active.has("bold") {
    marks.push("bold".to_owned());
  }
  if active.has("italic") {
    marks.push("italic".to_owned());
  }
  if active.has("strike") {
    marks.push("strike".to_owned());
  }
  if active.has("highlight") {
    marks.push("highlight".to_owned());
  }
  if active.has("code") {
    marks.push("code".to_owned());
  }
  if active.link_href.is_some() {
    marks.push("link".to_owned());
  }
  (kind, level, marks)
}

fn canonical_block_kind(kind: &str) -> &str {
  match kind {
    "bulletList" | "bullet_list" => "bulleted_list",
    "orderedList" | "number_list" => "numbered_list",
    "taskItem" => "todo",
    "blockquote" => "quote",
    "codeBlock" | "code" => "code_block",
    "horizontalRule" => "divider",
    other => other,
  }
}

/// Canonical block kind helper (`code_block` with `language == "mermaid"` /
/// `"mica-board"` / `"mica-db"` resolves to `"mermaid"` / `"board"` / `"database"`).
/// Delegates to the L2 single source of truth (`EditorBlock::effective_kind`).
pub fn effective_block_kind(block: &EditorBlock) -> &str {
  block.effective_kind()
}

/// Extract normalized UTF-16 marks from an `EditorBlock`.
pub fn block_marks(block: &EditorBlock) -> Vec<EditorMark> {
  mica_editor::marks_from_data(&block.data)
}

// ── Markdown & HTML Clipboard Helpers ────────────────────────────────────────

fn has_semantic_html_tags(html: &str) -> bool {
  let lower = html.to_ascii_lowercase();
  [
    "<h1",
    "<h2",
    "<h3",
    "<h4",
    "<h5",
    "<h6",
    "<ul",
    "<ol",
    "<li",
    "<blockquote",
    "<table",
    "<strong",
    "<b>",
    "<b ",
    "<em",
    "<i>",
    "<i ",
    "<pre",
    "<code",
    "<img",
    "<a ",
    "<hr",
    "<del",
    "<s>",
    "<s ",
    "<mark",
    "data-mica-math",
    "data-mica-footnote",
    "data-mica-fndef",
    "data-math-source",
    "data-math",
    "katex",
  ]
  .iter()
  .any(|t| lower.contains(t))
}

pub(crate) fn is_bare_image_url(line: &str) -> bool {
  let trimmed = line.trim();
  if trimmed.contains(char::is_whitespace) {
    return false;
  }
  let without_frag = trimmed.split('#').next().unwrap_or(trimmed);
  mica_editor::looks_like_image_url(without_frag)
}

fn paste_text_or_markdown(
  text: &str,
  normalized: String,
  apply: impl Fn(EditorCommand) -> EditorPatch,
) -> bool {
  if looks_like_mica_markdown(&normalized)
    && apply(EditorCommand::Paste {
      input: PasteInput::Markdown {
        markdown: normalized,
        plain: text.to_owned(),
        rich: true,
      },
    })
    .content_changed
  {
    return true;
  }
  apply(EditorCommand::Paste {
    input: PasteInput::Plain {
      text: text.to_owned(),
    },
  })
  .content_changed
}

fn normalize_pasted_text(raw: &str) -> String {
  let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
  let mut out = Vec::new();
  let mut in_fence = false;
  for line in normalized.lines() {
    let trimmed = line.trim_start();
    if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
      in_fence = !in_fence;
      out.push(line.to_owned());
      continue;
    }
    if !in_fence {
      if let Some(rest) = trimmed.strip_prefix("• ") {
        let indent = &line[..line.len() - trimmed.len()];
        out.push(format!("{indent}- {rest}"));
        continue;
      }
      if is_bare_image_url(line) {
        out.push(format!("![]({})", line.trim()));
        continue;
      }
    }
    out.push(line.to_owned());
  }
  out.join("\n")
}

fn looks_like_mica_markdown(text: &str) -> bool {
  for line in text.lines() {
    let trimmed = line.trim_start();
    if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
      return true;
    }
    if trimmed.starts_with('#') {
      let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
      if (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ') {
        return true;
      }
    }
    if trimmed == ">" || trimmed.starts_with("> ") {
      return true;
    }
    if trimmed.starts_with("- ")
      || trimmed.starts_with("* ")
      || trimmed.starts_with("+ ")
      || trimmed.starts_with("• ")
    {
      return true;
    }
    let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0
      && matches!(trimmed.as_bytes().get(digits), Some(b'.' | b')'))
      && trimmed.as_bytes().get(digits + 1) == Some(&b' ')
    {
      return true;
    }
    let t = trimmed.trim_end();
    if t.len() >= 3
      && (t.bytes().all(|b| b == b'-')
        || t.bytes().all(|b| b == b'*')
        || t.bytes().all(|b| b == b'_'))
    {
      return true;
    }
    if t.contains('|')
      && t.contains("---")
      && t
        .bytes()
        .all(|b| matches!(b, b'|' | b'-' | b':' | b' ' | b'\t'))
    {
      return true;
    }
    if is_bare_image_url(t) {
      return true;
    }
  }
  let has_pair = |delim: &str| -> bool {
    if let Some(i) = text.find(delim) {
      let rest = &text[i + delim.len()..];
      if let Some(j) = rest.find(delim) {
        return j > 0 && !rest[..j].contains('\n');
      }
    }
    false
  };
  if has_pair("**") || has_pair("__") || has_pair("~~") || has_pair("`") {
    return true;
  }
  if let Some(i) = text.find("](") {
    let before = &text[..i];
    let after = &text[i + 2..];
    if before
      .rfind('[')
      .is_some_and(|b| !before[b..].contains('\n'))
      && after
        .find(')')
        .is_some_and(|e| e > 0 && !after[..e].contains('\n'))
    {
      return true;
    }
  }
  false
}

/// Lightweight zero-dependency HTML fragment parser into `mica_md::HtmlNode`
/// (handles Windows `CF_HTML` fragment markers, common semantic tags, attributes, and entities).
fn parse_html_fragment_to_node(raw: &str) -> HtmlNode {
  let extracted = crate::clipboard_platform::extract_cf_html_fragment(raw);
  let fragment = extracted.as_deref().unwrap_or(raw);

  let mut stack: Vec<(String, BTreeMap<String, String>, Vec<HtmlNode>)> =
    vec![("body".into(), BTreeMap::new(), Vec::new())];
  let bytes = fragment.as_bytes();
  let mut i = 0usize;

  while i < bytes.len() {
    if bytes[i] == b'<' {
      // Skip comments / doctype
      if fragment[i..].starts_with("<!--") {
        if let Some(end) = fragment[i + 4..].find("-->") {
          i += 4 + end + 3;
          continue;
        }
        break;
      }
      if let Some(rel_close) = find_html_tag_close(&fragment[i + 1..]) {
        let tag_inner = fragment[i + 1..i + 1 + rel_close].trim();
        i += rel_close + 2;
        if tag_inner.is_empty() || tag_inner.starts_with('!') || tag_inner.starts_with('?') {
          continue;
        }
        if let Some(close_name) = tag_inner.strip_prefix('/') {
          let cname = close_name.trim().to_ascii_lowercase();
          if stack.len() > 1
            && let Some(pos) = stack.iter().rposition(|(n, _, _)| *n == cname)
            && pos > 0
          {
            while stack.len() > pos {
              let (e, a, c) = stack.pop().unwrap();
              let el = HtmlNode::Element { e, a, c };
              if let Some(parent) = stack.last_mut() {
                parent.2.push(el);
              }
            }
          }
          continue;
        }
        let self_closing = tag_inner.ends_with('/');
        let body = tag_inner.trim_end_matches('/').trim();
        let (tag_name, attrs) = parse_tag_and_attrs(body);
        if tag_name.is_empty() {
          continue;
        }
        // Skip script/style contents
        if matches!(
          tag_name.as_str(),
          "script" | "style" | "head" | "meta" | "link"
        ) {
          if !self_closing && matches!(tag_name.as_str(), "script" | "style" | "head") {
            let needle = format!("</{tag_name}>");
            if let Some(end) = fragment[i..].to_ascii_lowercase().find(&needle) {
              i += end + needle.len();
            }
          }
          continue;
        }
        let is_void = self_closing
          || matches!(
            tag_name.as_str(),
            "br" | "hr" | "img" | "input" | "col" | "source"
          );
        if is_void {
          let el = HtmlNode::Element {
            e: tag_name,
            a: attrs,
            c: Vec::new(),
          };
          if let Some(parent) = stack.last_mut() {
            parent.2.push(el);
          }
        } else {
          stack.push((tag_name, attrs, Vec::new()));
        }
        continue;
      }
    }
    let start = i;
    while i < bytes.len() && bytes[i] != b'<' {
      i += 1;
    }
    if i > start {
      let decoded = decode_html_entities(&fragment[start..i]);
      if !decoded.is_empty()
        && let Some(parent) = stack.last_mut()
      {
        parent.2.push(HtmlNode::Text { t: decoded });
      }
    }
  }

  while stack.len() > 1 {
    let (e, a, c) = stack.pop().unwrap();
    let el = HtmlNode::Element { e, a, c };
    if let Some(parent) = stack.last_mut() {
      parent.2.push(el);
    }
  }
  let (e, a, c) = stack.pop().unwrap();
  HtmlNode::Element { e, a, c }
}

fn find_html_tag_close(s: &str) -> Option<usize> {
  let mut quote: Option<u8> = None;
  for (idx, b) in s.bytes().enumerate() {
    match quote {
      Some(q) if b == q => quote = None,
      Some(_) => {}
      None if b == b'"' || b == b'\'' => quote = Some(b),
      None if b == b'>' => return Some(idx),
      None => {}
    }
  }
  None
}

fn parse_tag_and_attrs(s: &str) -> (String, BTreeMap<String, String>) {
  let mut attrs = BTreeMap::new();
  let mut parts = s.splitn(2, char::is_whitespace);
  let tag = parts.next().unwrap_or_default().to_ascii_lowercase();
  let mut rest = parts.next().unwrap_or_default().trim();
  while !rest.is_empty() {
    let name_end = rest
      .find(|c: char| c.is_whitespace() || c == '=')
      .unwrap_or(rest.len());
    let key = rest[..name_end].trim().to_ascii_lowercase();
    rest = rest[name_end..].trim_start();
    if let Some(after_eq) = rest.strip_prefix('=') {
      let after_eq = after_eq.trim_start();
      let (val, next_rest) = if let Some(q) = after_eq.strip_prefix('"') {
        match q.find('"') {
          Some(end) => (&q[..end], &q[end + 1..]),
          None => (q, ""),
        }
      } else if let Some(q) = after_eq.strip_prefix('\'') {
        match q.find('\'') {
          Some(end) => (&q[..end], &q[end + 1..]),
          None => (q, ""),
        }
      } else {
        let end = after_eq.find(char::is_whitespace).unwrap_or(after_eq.len());
        (&after_eq[..end], &after_eq[end..])
      };
      if !key.is_empty() {
        attrs.insert(key, decode_html_entities(val));
      }
      rest = next_rest.trim_start();
    } else if !key.is_empty() {
      attrs.insert(key, String::new());
    }
  }
  (tag, attrs)
}

fn decode_html_entities(s: &str) -> String {
  if !s.contains('&') {
    return s.to_owned();
  }
  let mut out = String::with_capacity(s.len());
  let bytes = s.as_bytes();
  let mut i = 0usize;
  while i < bytes.len() {
    if bytes[i] == b'&'
      && let Some(semi) = s[i + 1..].find(';')
      && semi <= 10
    {
      let ent = &s[i + 1..i + 1 + semi];
      let decoded = match ent {
        "amp" => Some("&".to_owned()),
        "lt" => Some("<".to_owned()),
        "gt" => Some(">".to_owned()),
        "quot" => Some("\"".to_owned()),
        "apos" | "#39" => Some("'".to_owned()),
        "nbsp" => Some(" ".to_owned()),
        _ if ent.starts_with("#x") || ent.starts_with("#X") => u32::from_str_radix(&ent[2..], 16)
          .ok()
          .and_then(char::from_u32)
          .map(|c| c.to_string()),
        _ if ent.starts_with('#') => ent[1..]
          .parse::<u32>()
          .ok()
          .and_then(char::from_u32)
          .map(|c| c.to_string()),
        _ => None,
      };
      if let Some(d) = decoded {
        out.push_str(&d);
        i += semi + 2;
        continue;
      }
    }
    let ch = s[i..].chars().next().unwrap();
    out.push(ch);
    i += ch.len_utf8();
  }
  out
}

#[cfg(test)]
mod tests {
  use super::*;

  fn with_runtime(f: impl FnOnce()) {
    let rt = nsh_core::element::Runtime::default();
    let _g = rt.enter();
    f();
  }

  #[test]
  fn page_selection_copies_title_suffix_and_styled_body_in_page_order() {
    with_runtime(|| {
      let b = MicaDocumentBridge::from_markdown("**bold** sentence\n\nlast word");
      b.bind_selection_title(signal("😀Title".into()));
      for (a, z) in [
        (DocPosition::new(0, 0), DocPosition::new(1, 4)),
        (DocPosition::new(1, 4), DocPosition::new(0, 0)),
      ] {
        b.set_selection(DocSelection::from_positions(a, z));
        b.title_selection_start().set(Some(2));
        let copied = b.copy_selection().unwrap();
        assert_eq!(
          copied.plain.split_whitespace().collect::<Vec<_>>(),
          ["Title", "bold", "sentence", "last"]
        );
        assert!(copied.markdown.starts_with("Title") && copied.markdown.contains("**bold**"));
        assert!(copied.html.contains("Title") && copied.html.contains("<strong>bold</strong>"));
      }
    });
  }

  #[test]
  fn page_selection_cannot_partially_edit_or_leak_into_the_next_page() {
    with_runtime(|| {
      let b = MicaDocumentBridge::from_markdown("body unchanged");
      let title = signal("title unchanged".to_owned());
      b.bind_selection_title(title);
      b.set_selection(DocSelection::from_positions(
        DocPosition::new(0, 0),
        DocPosition::new(0, 4),
      ));
      b.title_selection_start().set(Some(0));
      let original = b.export_markdown();
      assert!(b.cut_selection_with_images(BTreeMap::new()).is_none());
      assert!(
        !b.dispatch(EditorCommand::InsertText { text: "x".into() })
          .content_changed
      );
      assert!(!b.paste_clipboard("replacement", "", true));
      assert_eq!(b.export_markdown(), original);
      assert_eq!(title.get_untracked(), "title unchanged");
      assert_eq!(b.title_selection_start().get_untracked(), Some(0));
      b.focus_block(0, 0);
      assert_eq!(b.title_selection_start().get_untracked(), None);
      b.title_selection_start().set(Some(0));
      b.load_markdown("another");
      assert_eq!(b.title_selection_start().get_untracked(), None);
    });
  }

  #[test]
  fn a_formula_opened_just_as_the_synced_page_arrives_stays_open() {
    with_runtime(|| {
      let formula = "$$\na\n$$";
      let state = EditorSession::from_markdown(formula).doc().encode_state();
      let b = MicaDocumentBridge::from_markdown("");
      b.load_markdown(formula);
      let cached = b.block_at(0).unwrap().id;
      b.load_crdt_doc(&state, Some(7)).unwrap();
      let synced = b.block_at(0).unwrap().id;
      assert_ne!(cached, synced);
      // The view of the cached block is still on the screen and takes the click.
      b.set_source_open(&cached, true, false);
      assert!(b.is_source_open(&synced));
      b.set_source_open(&cached, false, false);
      assert!(!b.is_source_open(&synced));
    });
  }

  #[test]
  fn regression_what_was_typed_before_the_page_synced_can_be_undone() {
    with_runtime(|| {
      let state = EditorSession::from_markdown("original")
        .doc()
        .encode_state();
      let b = MicaDocumentBridge::from_markdown("");
      b.load_markdown("original");
      b.focus_block(0, 8);
      b.dispatch(EditorCommand::InsertText { text: "!".into() });
      b.load_crdt_doc(&state, Some(7)).unwrap();
      assert_eq!(b.export_markdown().trim(), "original!");
      b.undo();
      assert_eq!(b.export_markdown().trim(), "original");
      b.redo();
      assert_eq!(b.export_markdown().trim(), "original!");
    });
  }

  /// The page being left hands its edit over only once the next one is loaded.
  #[test]
  fn regression_an_edit_to_the_page_being_left_survives_a_second_load() {
    with_runtime(|| {
      let b = MicaDocumentBridge::from_markdown("");
      b.load_markdown("original");
      b.focus_block(0, 8);
      b.dispatch(EditorCommand::InsertText { text: "!".into() });
      b.load_markdown("original");
      b.load_markdown("another page");
      let edit = b.take_left_edit().expect("kept");
      assert_eq!(
        (edit.before.trim(), edit.after.trim()),
        ("original", "original!")
      );
    });
  }

  #[test]
  fn reading_mode_blocks_local_writes_without_losing_selection_or_pending_edits() {
    with_runtime(|| {
      let b = MicaDocumentBridge::from_markdown("original");
      b.focus_block(0, 8);
      b.dispatch(EditorCommand::InsertText { text: "!".into() });
      let original = b.export_markdown();
      b.reading_mode().set(true);
      b.select_all();
      assert!(b.copy_selection().is_some());
      b.undo();
      b.delete_block_at(0);
      b.append_empty_paragraph_and_focus();
      b.set_front_matter("field: value");
      assert!(!b.paste_clipboard("changed", "", true));
      assert_eq!(b.export_markdown(), original);
      // An edit made before the lock still reaches the server during hydration.
      b.replay_pending_markdown("pending edit");
      assert!(b.export_markdown().contains("pending edit"));
      b.reading_mode().set(false);
      assert!(b.paste_clipboard("editable", "", true));
      assert!(b.export_markdown().contains("editable"));
    });
  }

  #[test]
  fn typing_bumps_only_single_block_rev_never_structure_rev() {
    with_runtime(|| {
      let bridge = MicaDocumentBridge::from_markdown("# Title\n\nParagraph A\n\nParagraph B");
      assert_eq!(bridge.block_len(), 3);
      let s0 = bridge.structure_rev_signal().get_untracked();
      let id1 = bridge.block_at(1).unwrap().id;
      let id2 = bridge.block_at(2).unwrap().id;
      let rev1 = bridge.block_rev_signal(&id1);
      let rev2 = bridge.block_rev_signal(&id2);
      let r1_0 = rev1.get_untracked();
      let r2_0 = rev2.get_untracked();

      bridge.focus_block(1, 11);
      bridge.dispatch(EditorCommand::InsertText { text: "!".into() });

      assert_eq!(
        bridge.structure_rev_signal().get_untracked(),
        s0,
        "typing inside a block must NEVER bump structure_rev"
      );
      assert!(rev1.get_untracked() > r1_0, "edited block rev must bump");
      assert_eq!(
        rev2.get_untracked(),
        r2_0,
        "untouched sibling block rev must NOT bump"
      );
      assert_eq!(bridge.block_at(1).unwrap().text, "Paragraph A!");

      // Splitting a block DOES bump structure_rev
      bridge.dispatch(EditorCommand::SplitBlock);
      assert!(bridge.structure_rev_signal().get_untracked() > s0);
      assert_eq!(bridge.block_len(), 4);
    });
  }

  /// GitHub issue 215: pasting reads the HTML first, and the lines were lost there.
  #[test]
  fn copied_line_breaks_are_still_there_after_pasting() {
    with_runtime(|| {
      let blocks = |b: &MicaDocumentBridge| -> Vec<(String, String)> {
        b.with_blocks(|bs| {
          bs.iter()
            .map(|b| (b.kind.clone(), b.text.clone()))
            .collect()
        })
      };
      for source in [
        "1. 哪一版?\\\n   我們 580\\\n   -> one\\\n   -> two\n2. next",
        // Pasted plain text keeps bare newlines, shown as lines all the same.
        "1. 哪一版?\n   我們 580\n   -> one\n2. next",
        "**bold**\\\nline\\\n\\- not a list\n\nplain\nlines",
        "- [ ] todo\\\n  more\n  - child\\\n    more",
        "> quote\\\n> more\n>\n> 1. item\\\n>    more",
        "# title\n\n- `code` a\\\n  \\\n  after a blank line",
        "first\\\nsecond\n===\n\ntext",
        "\\---\nplain **bold**\n\n\\-\nplain",
        "[^1]: note\\\n    more\n\ntext",
      ] {
        let from = MicaDocumentBridge::from_markdown(source);
        let before = blocks(&from);
        assert!(before[0].1.contains('\n') || before[1].1.contains('\n'));
        from.select_all();
        let clip = from.copy_selection().expect("a selection");
        assert!(!clip.html.contains("\\\n"), "{}", clip.html);
        let into = MicaDocumentBridge::from_markdown("");
        assert!(into.paste_clipboard(clip.text_flavor(), &clip.html, false));
        assert_eq!(blocks(&into), before, "{source:?} via {}", clip.html);
      }

      // Lines of one block join the line they are pasted into, like one line does.
      let into = MicaDocumentBridge::from_markdown("- ab");
      into.set_selection(DocSelection::caret(0, 1));
      assert!(into.paste_clipboard("x", "<p><b>1</b><br>2</p>", false));
      assert_eq!(
        blocks(&into),
        [("bulleted_list".to_string(), "a1\\\n2b".to_string())]
      );
    });
  }

  #[test]
  fn markdown_and_html_paste_round_trip_headings_quotes_lists_tables_and_images() {
    with_runtime(|| {
      let bridge = MicaDocumentBridge::from_markdown("");
      let md_paste = concat!(
        "# HGX B300 清单\n\n",
        "> 用途：**对外待确认事项**\n\n",
        "## 0. 优先级总览\n\n",
        "| P0 阻塞项 | 收件方 |\n",
        "| --- | --- |\n",
        "| 单柜功率 | IDC |\n\n",
        "---\n\n",
        "• 日期：2026-11-04\n\n",
        "https://mica.cloudcele.com/api/workspaces/w1/files/f1/blob/pasted-image.png"
      );
      assert!(bridge.paste_clipboard(md_paste, "", false));
      let kinds: Vec<String> = bridge.with_blocks(|bs| bs.iter().map(|b| b.kind.clone()).collect());
      assert!(
        kinds.iter().any(|k| k == "heading"),
        "expected heading in {kinds:?}"
      );
      assert!(
        kinds.iter().any(|k| k == "quote"),
        "expected quote in {kinds:?}"
      );
      assert!(
        kinds.iter().any(|k| k == "table"),
        "expected table in {kinds:?}"
      );
      assert!(
        kinds.iter().any(|k| k == "divider"),
        "expected divider in {kinds:?}"
      );
      assert!(
        kinds.iter().any(|k| k == "bulleted_list"),
        "expected bulleted_list in {kinds:?}"
      );
      assert!(
        kinds.iter().any(|k| k == "image"),
        "expected image in {kinds:?}"
      );

      // HTML paste (including Windows CF_HTML fragment markers)
      let bridge2 = MicaDocumentBridge::from_markdown("");
      let html = r#"<!--StartFragment--><ul><li><strong>日期：</strong>2026-11-04</li></ul><h2>现象</h2><img src="https://example.com/a.png" alt="图1"><!--EndFragment-->"#;
      assert!(bridge2.paste_clipboard("fallback", html, false));
      let kinds2: Vec<String> =
        bridge2.with_blocks(|bs| bs.iter().map(|b| b.kind.clone()).collect());
      assert!(
        kinds2.iter().any(|k| k == "bulleted_list"),
        "expected bulleted_list in {kinds2:?}"
      );
      assert!(
        kinds2.iter().any(|k| k == "heading"),
        "expected heading in {kinds2:?}"
      );
      assert!(
        kinds2.iter().any(|k| k == "image"),
        "expected image in {kinds2:?}"
      );
    });
  }

  #[test]
  fn large_document_loads_fast_and_undo_redo_stay_single_stack() {
    with_runtime(|| {
      let mut big = String::new();
      for i in 0..300 {
        big.push_str(&format!(
          "## Section {i}\n\n- [ ] Task item {i} with **bold** and `code`\n\n"
        ));
      }
      let t0 = std::time::Instant::now();
      let bridge = MicaDocumentBridge::from_markdown(&big);
      assert!(bridge.block_len() >= 600);
      assert!(
        t0.elapsed() < std::time::Duration::from_millis(500),
        "loading 600+ block markdown should be fast, took {:?}",
        t0.elapsed()
      );
      bridge.focus_block(0, 0);
      bridge.dispatch(EditorCommand::InsertText { text: "X".into() });
      assert!(bridge.can_undo_signal().get_untracked());
      bridge.undo();
      assert!(bridge.can_redo_signal().get_untracked());
      bridge.redo();
    });
  }

  #[test]
  fn rapid_enter_and_backspace_do_not_rebuild_siblings_or_sync_persist() {
    with_runtime(|| {
      let mut md = String::from(
        "# Runbook\n\nIntro line\n\n```mermaid\nflowchart LR\n  A[阶段0] --> B[阶段1]\n```\n\n",
      );
      for i in 0..40 {
        md.push_str(&format!("Paragraph {i} body content\n\n"));
      }
      let bridge = MicaDocumentBridge::from_markdown(&md);
      let initial_len = bridge.block_len();
      let mermaid_id = bridge.block_at(2).unwrap().id;
      let tail_id = bridge.block_at(initial_len - 1).unwrap().id;
      let mermaid_rev = bridge.block_rev_signal(&mermaid_id);
      let tail_rev = bridge.block_rev_signal(&tail_id);
      let m0 = mermaid_rev.get_untracked();
      let t0_rev = tail_rev.get_untracked();

      let dirty_count = Rc::new(std::cell::Cell::new(0usize));
      let persist_count = Rc::new(std::cell::Cell::new(0usize));
      {
        let dc = dirty_count.clone();
        bridge.set_on_dirty(Rc::new(move || dc.set(dc.get() + 1)));
      }
      {
        let pc = persist_count.clone();
        bridge.set_on_persist(Rc::new(move |_md, _crdt| pc.set(pc.get() + 1)));
      }

      bridge.focus_block(1, 5);
      let start = std::time::Instant::now();
      for _ in 0..30 {
        bridge.dispatch(EditorCommand::SplitBlock);
      }
      assert_eq!(bridge.block_len(), initial_len + 30);
      assert_eq!(bridge.index_of_block_id(&mermaid_id), Some(32));
      assert_eq!(bridge.block_by_id(&mermaid_id).unwrap().id, mermaid_id);

      for _ in 0..30 {
        bridge.dispatch(EditorCommand::DeleteBackward);
      }
      let elapsed = start.elapsed();

      assert_eq!(bridge.block_len(), initial_len);
      assert_eq!(bridge.index_of_block_id(&mermaid_id), Some(2));
      assert_eq!(
        mermaid_rev.get_untracked(),
        m0,
        "Mermaid sibling below Enter/Backspace must NEVER have its block_rev bumped"
      );
      assert_eq!(
        tail_rev.get_untracked(),
        t0_rev,
        "Tail sibling below Enter/Backspace must NEVER have its block_rev bumped"
      );
      assert_eq!(dirty_count.get(), 60);
      assert_eq!(
        persist_count.get(),
        0,
        "rapid Enter/Backspace must coalesce via on_dirty rather than exporting synchronously on every keystroke"
      );

      bridge.flush_pending_persist();
      assert_eq!(
        persist_count.get(),
        1,
        "flush_pending_persist must export once"
      );
      assert!(
        elapsed < std::time::Duration::from_millis(500),
        "60 structural Enter/Backspace ops should stay snappy, took {elapsed:?}"
      );
    });
  }

  #[test]
  fn flutter_cf_html_paste_preserves_headings_code_blocks_and_lists_over_plain_shell_text() {
    with_runtime(|| {
      let bridge = MicaDocumentBridge::from_markdown("");
      // Mirrors old Flutter Mica (v0.14.11) clipboard flavors from CX8 inspection doc:
      // plain text strips Markdown fences while containing shell `# comments` & `~`/`*`,
      // while CF_HTML carries authoritative `<h3>`, `<pre><code>`, `<ul><li>`, `<code>`.
      let plain = concat!(
        "查看网卡设备\n",
        "# 检查IB设备\n",
        "root@B300-10:~# lspci -d 15b3: | grep \"Infiniband controller.*ConnectX-8\"\n",
        "root@B300-10:~#\n",
        "参数说明\n",
        "-d 15b3: — 只看厂商 ID = 15b3 的设备。\n",
        "grep — 精确挑出 CX-8\n",
      );
      let html = concat!(
        "Version:0.9\r\n",
        "StartHTML:0000000097\r\n",
        "EndHTML:0000000510\r\n",
        "StartFragment:0000000131\r\n",
        "EndFragment:0000000476\r\n",
        "<html><body><!--StartFragment-->",
        "<h3>查看网卡设备</h3>",
        "<pre><code class=\"language-bash\"># 检查IB设备\n",
        "root@B300-10:~# lspci -d 15b3: | grep \"Infiniband controller.*ConnectX-8\"\n",
        "root@B300-10:~#</code></pre>",
        "<h3>参数说明</h3>",
        "<ul><li><code>-d 15b3:</code> — 只看厂商 ID = 15b3 的设备。</li>",
        "<li><code>grep</code> — 精确挑出 CX-8</li></ul>",
        "<!--EndFragment--></body></html>"
      );
      assert!(bridge.paste_clipboard(plain, html, false));
      let blocks = bridge.with_blocks(|bs| bs.to_vec());
      assert!(
        blocks
          .iter()
          .any(|b| b.kind == "heading" && b.text == "查看网卡设备"),
        "expected heading '查看网卡设备', got {blocks:?}"
      );
      assert!(
        blocks
          .iter()
          .any(|b| b.kind == "code_block" && b.text.contains("root@B300-10:~# lspci")),
        "expected verbatim code_block without strikethrough corruption, got {blocks:?}"
      );
      assert!(
        blocks
          .iter()
          .any(|b| b.kind == "bulleted_list" && b.text.contains("-d 15b3:")),
        "expected bulleted_list item, got {blocks:?}"
      );
      let has_strikethrough = blocks
        .iter()
        .any(|b| block_marks(b).iter().any(|m| m.kind == "strikethrough"));
      assert!(
        !has_strikethrough,
        "shell tildes inside copied code block must NEVER turn into strikethrough marks"
      );
    });
  }

  #[test]
  fn gemini_web_cf_html_embedded_document_preserves_div_paragraph_breaks() {
    with_runtime(|| {
      let bridge = MicaDocumentBridge::from_markdown("");
      // Mirrors Gemini web Copy button CF_HTML: Chrome wraps Gemini's own
      // `<html><head></head><body><div class="markdown"><div dir="ltr">...</div><br>...`
      // inside `<!--StartFragment-->...<!--EndFragment-->` with no `<p>` tags.
      let frag = concat!(
        "<html><head></head><body>",
        "<div class=\"markdown markdown-main-panel\" dir=\"ltr\">",
        "<div dir=\"ltr\"><span class=\"citation-21\">第一段集齐了</span>",
        "<b><span class=\"citation-21\">网络与GPU</span></b>",
        "<span class=\"citation-21\">闭环。</span></div><br>",
        "<div dir=\"ltr\">第二段使用 <code>nccl-tests</code> 定位瓶颈。</div><br>",
        "<div dir=\"ltr\"><b>第三段结论</b></div>",
        "</div></body></html>"
      );
      let prefix = "<html><body><!--StartFragment-->";
      let suffix = "<!--EndFragment--></body></html>";
      let body_html = format!("{prefix}{frag}{suffix}");
      let header_stub = format!(
        "Version:0.9\r\nStartHTML:{:010}\r\nEndHTML:{:010}\r\nStartFragment:{:010}\r\nEndFragment:{:010}\r\n",
        0, 0, 0, 0
      );
      let start_html = header_stub.len();
      let end_html = start_html + body_html.len();
      let start_frag = start_html + prefix.len();
      let end_frag = start_frag + frag.len();
      let cf_html = format!(
        "Version:0.9\r\nStartHTML:{start_html:010}\r\nEndHTML:{end_html:010}\r\nStartFragment:{start_frag:010}\r\nEndFragment:{end_frag:010}\r\n{body_html}"
      );
      let plain =
        "第一段集齐了**网络与GPU**闭环。\n\n第二段使用 `nccl-tests` 定位瓶颈。\n\n**第三段结论**";

      assert!(bridge.paste_clipboard(plain, &cf_html, false));
      let blocks = bridge.with_blocks(|bs| bs.to_vec());
      let texts: Vec<&str> = blocks.iter().map(|b| b.text.as_str()).collect();
      assert_eq!(
        texts,
        vec![
          "第一段集齐了网络与GPU闭环。",
          "第二段使用 nccl-tests 定位瓶颈。",
          "第三段结论",
        ],
        "Gemini CF_HTML div paragraphs must not collapse into a single paragraph: {blocks:?}"
      );
      assert!(
        block_marks(&blocks[0]).iter().any(|m| m.kind == "bold"),
        "expected bold mark in first paragraph"
      );
      assert!(
        block_marks(&blocks[1]).iter().any(|m| m.kind == "code"),
        "expected inline code mark in second paragraph"
      );
    });
  }

  #[test]
  fn chatgpt_web_cf_html_math_source_pastes_as_math_block_and_renders_cjk_svg() {
    with_runtime(|| {
      let bridge = MicaDocumentBridge::from_markdown("");
      let tex = "\\text{收入增长}\n\\approx\n\\text{技术稀缺性}\n\\times\n\\text{业务价值}\n\\times\n\\text{商业化能力}";
      let frag = format!(
        concat!(
          "<p>我希望你记住一个公式：</p>",
          "<div><span data-math-source=\"{tex}\" data-math-display=\"true\">\\[\n{tex}\n\\]</span></div>",
          "<p>行内公式 <span data-math-source=\"x > 0\">\\(x &gt; 0\\)</span> 结束。</p>"
        ),
        tex = tex
      );
      let cf_html = nsh_core::platform::clipboard::cf_html(&frag);
      let plain = "我希望你记住一个公式：\n\n\\\\[ \\text{收入增长} \\approx \\text{技术稀缺性} \\times \\text{业务价值} \\times \\text{商业化能力} \\\\]\n\n行内公式 x > 0 结束。";

      assert!(bridge.paste_clipboard(plain, &cf_html, false));
      let blocks = bridge.with_blocks(|bs| bs.to_vec());
      assert_eq!(blocks.len(), 3, "expected 3 blocks, got {blocks:?}");
      assert_eq!(blocks[0].kind, "paragraph");
      assert_eq!(blocks[0].text, "我希望你记住一个公式：");
      assert_eq!(blocks[1].kind, "math_block");
      assert_eq!(blocks[1].text, tex);
      assert_eq!(blocks[2].kind, "paragraph");
      assert!(
        block_marks(&blocks[2])
          .iter()
          .any(|m| { m.kind == "math" && utf16_slice(&blocks[2].text, m.start, m.end) == "x > 0" }),
        "expected inline math mark with unsplit `>` attribute, got {:?} in {:?}",
        block_marks(&blocks[2]),
        blocks[2].text
      );

      // Verify RaTeX actually renders the pasted CJK display math into vector SVG.
      let svg = crate::preview_render::render_math_cached(&blocks[1].text, true, "#18181b")
        .expect("RaTeX must render pasted CJK display formula");
      assert!(svg.width > 0.0 && svg.height > 0.0);
      assert!(
        svg.svg.contains("<path"),
        "expected outlined SVG paths for CJK formula"
      );
    });
  }

  #[test]
  fn incremental_word_count_outline_and_offthread_export_match_full_recompute() {
    with_runtime(|| {
      let bridge =
        MicaDocumentBridge::from_markdown("# 标题一\n\n第一段测试\n\n## 二级\n\nhello world");
      bridge.set_on_dirty(Rc::new(|| {}));

      let assert_synced = |b: &MicaDocumentBridge| {
        let (expected_wc, expected_ol) = b.with_blocks(|bs| {
          let (_, tot) = compute_block_word_counts(bs);
          let (ol, _) = compute_outline_with_ids(bs);
          (tot, ol)
        });
        assert_eq!(b.word_count_signal().get_untracked(), expected_wc);
        assert_eq!(b.outline_signal().get_untracked(), expected_ol);
      };

      assert_synced(&bridge);

      // 1. Plain paragraph edit updates word count incrementally and keeps outline intact.
      bridge.set_selection(DocSelection::caret(1, 5));
      bridge.dispatch(EditorCommand::InsertText {
        text: " 追加内容".into(),
      });
      assert_synced(&bridge);

      // 2. Editing heading updates both word count and outline.
      bridge.set_selection(DocSelection::caret(0, 3));
      bridge.dispatch(EditorCommand::InsertText {
        text: "修订".into(),
      });
      assert_synced(&bridge);
      assert_eq!(
        bridge.outline_signal().get_untracked()[0].text,
        "标题一修订"
      );

      // 3. Converting heading -> paragraph removes it from outline cleanly.
      bridge.set_selection(DocSelection::caret(2, 0));
      bridge.dispatch(EditorCommand::TransformBlock {
        kind: "paragraph".into(),
        data: None,
      });
      assert_synced(&bridge);
      assert_eq!(bridge.outline_signal().get_untracked().len(), 1);

      // 4. take_pending_export matches export_markdown byte-for-byte, properties
      // included: this is what the debounced autosave writes to disk.
      bridge.set_front_matter("status: todo");
      bridge.dispatch(EditorCommand::InsertText { text: "!".into() });
      let expected_md = bridge.export_markdown();
      assert!(expected_md.starts_with("---\nstatus: todo\n---\n"));
      let (front_matter, cloned_blocks) = bridge
        .take_pending_export()
        .expect("dirty flag should yield a snapshot once");
      assert!(bridge.take_pending_export().is_none());
      let off_thread_md = mica_editor::join_front_matter(
        &front_matter,
        mica_editor::export_blocks_markdown(&cloned_blocks, &BTreeMap::new()),
      );
      assert_eq!(off_thread_md, expected_md);
    });
  }

  #[test]
  fn single_line_copy_is_plain_in_text_flavor_and_round_trips_rich_html_in_mica() {
    with_runtime(|| {
      let src = MicaDocumentBridge::from_markdown(concat!(
        "## 配置说明\n\n",
        "支持 ==高亮== 与 $E=mc^2$ 与 [^1]\n\n",
        "- [x] 已上线"
      ));

      // 1. Single heading: plain text flavor has no `## `, pasting back with HTML keeps heading.
      let h_len = src.block_at(0).unwrap().utf16_len();
      src.set_selection(DocSelection::from_positions(
        DocPosition::new(0, 0),
        DocPosition::new(0, h_len),
      ));
      let h_clip = src.copy_selection().expect("heading copy");
      assert_eq!(h_clip.text_flavor(), "配置说明");
      let dst_h = MicaDocumentBridge::from_markdown("");
      assert!(dst_h.paste_clipboard(h_clip.text_flavor(), &h_clip.html, false));
      let pasted_h = dst_h.block_at(0).unwrap();
      assert_eq!(pasted_h.kind, "heading");
      assert_eq!(pasted_h.text, "配置说明");

      // 2. Single line with highlight + inline math + footnote: plain text has no syntax,
      // pasting back via HTML preserves all three Mica marks.
      let p_len = src.block_at(1).unwrap().utf16_len();
      src.set_selection(DocSelection::from_positions(
        DocPosition::new(1, 0),
        DocPosition::new(1, p_len),
      ));
      let p_clip = src.copy_selection().expect("rich inline copy");
      assert!(!p_clip.text_flavor().contains("=="));
      assert!(!p_clip.text_flavor().contains('$'));
      let dst_p = MicaDocumentBridge::from_markdown("");
      assert!(dst_p.paste_clipboard(p_clip.text_flavor(), &p_clip.html, false));
      let pasted_marks: Vec<String> = dst_p
        .block_at(0)
        .unwrap()
        .marks()
        .into_iter()
        .map(|m| m.kind)
        .collect();
      assert!(
        pasted_marks.iter().any(|k| k == "highlight"),
        "expected highlight mark in {pasted_marks:?}"
      );
      assert!(
        pasted_marks.iter().any(|k| k == "math"),
        "expected math mark in {pasted_marks:?}"
      );
      assert!(
        pasted_marks.iter().any(|k| k == "footnote"),
        "expected footnote mark in {pasted_marks:?}"
      );

      // 3. Single checked todo: plain text has no `- [x] `, pasting back keeps checked todo.
      let t_len = src.block_at(2).unwrap().utf16_len();
      src.set_selection(DocSelection::from_positions(
        DocPosition::new(2, 0),
        DocPosition::new(2, t_len),
      ));
      let t_clip = src.copy_selection().expect("todo copy");
      assert_eq!(t_clip.text_flavor(), "已上线");
      let dst_t = MicaDocumentBridge::from_markdown("");
      assert!(dst_t.paste_clipboard(t_clip.text_flavor(), &t_clip.html, false));
      let pasted_t = dst_t.block_at(0).unwrap();
      assert_eq!(pasted_t.kind, "todo");
      assert_eq!(
        pasted_t.data.get("checked").and_then(|v| v.as_bool()),
        Some(true)
      );

      // 4. Multi-line (2 blocks): text flavor retains Markdown syntax even when pasted plain-only.
      src.set_selection(DocSelection::from_positions(
        DocPosition::new(0, 0),
        DocPosition::new(2, t_len),
      ));
      let multi = src.copy_selection().expect("multi-block copy");
      assert!(multi.text_flavor().starts_with("## 配置说明"));
      assert!(multi.text_flavor().contains("- [x] 已上线"));
    });
  }

  #[test]
  fn block_kind_rev_bumps_only_on_structure_or_effective_kind_changes() {
    with_runtime(|| {
      let bridge = MicaDocumentBridge::from_markdown("hello\n\n```rust\nlet x = 1;\n```");
      let kind_rev = bridge.block_kind_rev_signal();
      let r0 = kind_rev.get_untracked();

      // Typing inside prose does NOT bump block_kind_rev.
      bridge.set_selection(DocSelection::caret(0, 5));
      bridge.dispatch(EditorCommand::InsertText {
        text: " world".into(),
      });
      assert_eq!(kind_rev.get_untracked(), r0);

      // Typing inside code block does NOT bump block_kind_rev.
      bridge.set_selection(DocSelection::caret(1, 0));
      bridge.dispatch(EditorCommand::InsertText {
        text: "// comment\n".into(),
      });
      assert_eq!(kind_rev.get_untracked(), r0);

      // Changing a code block's language to `mermaid` changes effective_block_kind -> bumps!
      bridge.update_block_data_attr_at(1, "language", Value::String("mermaid".into()));
      let r1 = kind_rev.get_untracked();
      assert_eq!(r1, r0 + 1);

      // Changing prose paragraph to heading changes effective_block_kind -> bumps!
      bridge.set_selection(DocSelection::caret(0, 0));
      bridge.set_block_type("heading", Some(2));
      let r2 = kind_rev.get_untracked();
      assert_eq!(r2, r1 + 1);

      // Inserting a new block (structure change) -> bumps!
      bridge.dispatch(EditorCommand::InsertEmptyParagraphAfter { block_index: 1 });
      assert_eq!(kind_rev.get_untracked(), r2 + 1);

      // Shared image URL detection handles fragments & rejects whitespace.
      assert!(is_bare_image_url("https://example.com/pic.png#section"));
      assert!(is_bare_image_url("https://example.com/pic.JPG?w=2#frag"));
      assert!(!is_bare_image_url("https://example.com/pic.png #bad"));
      assert!(!is_bare_image_url("https://example.com/not-image.html"));
    });
  }
}
