//! Records every edit of the open page as it is made, and gives back what a run
//! that crashed left (`mica_client::typing_journal`).
//!
//! Entries of an encrypted workspace are sealed with its key before they are stored.

use std::{
  cell::{Cell, RefCell},
  collections::{BTreeMap, HashMap, HashSet},
  rc::Rc,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
#[cfg(not(target_arch = "wasm32"))]
use mica_client::storage::VaultStore;
use mica_client::{
  page_edit::{PageEdit, UnsentPage},
  typing_journal::{EntryKey, StoredEntry, TypingJournal},
};
use mica_core::MicaDoc;
use mica_editor::{EditorBlock, EditorSession};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{e2ee_views::E2eeAppState, editor_bridge::page_edit_since};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct PageId {
  pub origin: String,
  pub workspace: Uuid,
  pub document: Uuid,
}

impl PageId {
  fn is_local(&self) -> bool {
    !crate::cloud_sync::is_cloud_origin(&self.origin)
  }
}

#[derive(Clone, Serialize, Deserialize)]
struct Record {
  page: PageId,
  /// [`Entry::Update`]: merging it twice changes nothing, so any tab may.
  is_update: bool,
  /// Operation id the entry is sealed under; none when it is plain JSON.
  sealed: Option<Uuid>,
  entry: String,
}

/// Binary fields are base64.
#[derive(Debug, Serialize, Deserialize)]
enum Entry {
  /// CRDT update of a page whose synced document is open.
  Update(String),
  /// First edit of a copy that shares no history with the page: the Markdown it
  /// was opened from and its state after that edit. The entry's number names the draft.
  Draft {
    before: String,
    state: String,
  },
  DraftUpdate {
    draft: u64,
    update: String,
  },
  /// The draft up to and including `through` is saved in the vault.
  DraftSaved {
    draft: u64,
    through: u64,
  },
  /// Edits on their way to the server.
  Edits(Vec<PageEdit>),
}

struct Draft {
  page: PageId,
  epoch: u64,
  seqs: Vec<u64>,
  saved_through: Option<u64>,
  /// The entry that says so.
  saved_entry: Option<u64>,
}

impl Draft {
  fn is_saved(&self) -> bool {
    self.saved_through >= self.seqs.last().copied()
  }
}

/// By page, the entry that holds its edits and those edits.
type KeptEdits = HashMap<PageId, (u64, Vec<PageEdit>)>;

#[derive(Clone)]
pub(crate) struct TypingLog {
  store: TypingJournal,
  e2ee: E2eeAppState,
  /// For tasks: they read signals.
  #[cfg(target_arch = "wasm32")]
  owner: nsh_core::prelude::Owner,
  next_seq: Rc<Cell<u64>>,
  drafts: Rc<RefCell<Vec<Draft>>>,
  edits: Rc<RefCell<KeptEdits>>,
  /// Of gone runs, not handed out yet, and every update of a synced document the
  /// server has not confirmed, this run's included.
  left: Rc<RefCell<Vec<(EntryKey, Record)>>>,
}

fn parse(entries: Vec<StoredEntry>) -> impl Iterator<Item = (EntryKey, Record)> {
  entries
    .into_iter()
    .filter_map(|e| Some((e.key, serde_json::from_str(&e.body).ok()?)))
}

impl TypingLog {
  pub(crate) fn new(store: TypingJournal, e2ee: E2eeAppState) -> Self {
    let log = Self {
      store,
      e2ee,
      #[cfg(target_arch = "wasm32")]
      owner: nsh_core::prelude::Owner::current(),
      next_seq: Rc::new(Cell::new(1)),
      drafts: Rc::default(),
      edits: Rc::default(),
      left: Rc::default(),
    };
    #[cfg(not(target_arch = "wasm32"))]
    log.left.borrow_mut().extend(parse(log.store.left_behind()));
    log
  }

  #[cfg(target_arch = "wasm32")]
  fn spawn(&self, task: impl std::future::Future<Output = ()> + 'static) {
    self.owner.run(|| {
      nsh_core::prelude::spawn(task);
    });
  }

  /// Call `arrived` whenever the entries of another tab that is gone come in. The
  /// returned function looks for tabs not known yet.
  #[cfg(target_arch = "wasm32")]
  pub(crate) fn watch_other_tabs(&self, arrived: Rc<dyn Fn()>) -> impl Fn() + 'static {
    let known: Rc<RefCell<HashSet<Uuid>>> = Rc::default();
    let log = self.clone();
    let watch = Rc::new(move |run| {
      if !known.borrow_mut().insert(run) {
        return;
      }
      let (log, known, arrived) = (log.clone(), known.clone(), arrived.clone());
      let here = log.clone();
      here.spawn(async move {
        let entries = log.store.left_by(run).await;
        // Asked again later, what this tab has taken since is no longer stored.
        known.borrow_mut().remove(&run);
        if entries.is_empty() {
          return;
        }
        log.add_left(entries, |_| true);
        arrived();
      });
    });
    {
      let (watch, store) = (watch.clone(), self.store.clone());
      self.spawn(async move {
        loop {
          store
            .started_runs()
            .await
            .into_iter()
            .for_each(|run| watch(run));
        }
      });
    }
    let log = self.clone();
    move || {
      let (store, watch) = (log.store.clone(), watch.clone());
      log.spawn(async move {
        store
          .other_runs()
          .await
          .into_iter()
          .for_each(|run| watch(run));
      });
    }
  }

  // ── Writing ───────────────────────────────────────────────────────────────

  fn write(&self, page: &PageId, seq: u64, entry: &Entry) {
    if let Some(record) = self.record(page, entry) {
      self.store_record(seq, &record);
    }
  }

  fn store_record(&self, seq: u64, record: &Record) {
    if let Ok(body) = serde_json::to_string(record) {
      self.store.put(seq, &body);
    }
  }

  /// `None` when it cannot be sealed: never in the clear.
  fn record(&self, page: &PageId, entry: &Entry) -> Option<Record> {
    let is_update = matches!(entry, Entry::Update(_));
    let json = serde_json::to_string(entry).ok()?;
    let (sealed, entry) = if self.e2ee.is_workspace_encrypted(page.workspace) {
      let op = Uuid::new_v4();
      let sealed = self.e2ee.key_manager.encrypt_doc_update_b64(
        &page.origin,
        page.workspace,
        page.document,
        op,
        json.as_bytes(),
      );
      (Some(op), sealed.ok()?.1)
    } else {
      (None, json)
    };
    Some(Record {
      page: page.clone(),
      is_update,
      sealed,
      entry,
    })
  }

  fn new_seq(&self) -> u64 {
    self.next_seq.replace(self.next_seq.get() + 1)
  }

  fn append(&self, page: &PageId, entry: &Entry) -> u64 {
    let seq = self.new_seq();
    self.write(page, seq, entry);
    seq
  }

  pub(crate) fn forget(&self, keys: &[EntryKey]) {
    self.store.remove(keys);
    let keys: HashSet<_> = keys.iter().collect();
    self
      .left
      .borrow_mut()
      .retain(|(key, _)| !keys.contains(key));
  }

  fn forget_own(&self, seqs: &[u64]) {
    let run = self.store.run();
    let keys: Vec<_> = seqs.iter().map(|seq| (run, *seq)).collect();
    self.forget(&keys);
  }

  fn forget_draft(&self, draft: &Draft) {
    let mut seqs = draft.seqs.clone();
    seqs.extend(draft.saved_entry);
    self.forget_own(&seqs);
  }

  /// An edit of the synced document. [`Self::forget`] it once the server has it.
  pub(crate) fn note_update(&self, page: &PageId, update: &[u8]) -> EntryKey {
    let key = (self.store.run(), self.new_seq());
    if let Some(record) = self.record(page, &Entry::Update(STANDARD.encode(update))) {
      self.store_record(key.1, &record);
      self.left.borrow_mut().push((key, record));
    }
    key
  }

  /// An edit of a local page, or of a cloud page that is still syncing. `epoch`
  /// changes when the editor loads something else; `start` gives the Markdown the
  /// copy was loaded from and its state now.
  pub(crate) fn note_draft(
    &self,
    page: PageId,
    epoch: u64,
    update: &[u8],
    start: impl FnOnce() -> (String, Vec<u8>),
  ) {
    let mut drafts = self.drafts.borrow_mut();
    if let Some(draft) = drafts
      .iter_mut()
      .find(|d| d.epoch == epoch && d.page == page)
    {
      let entry = Entry::DraftUpdate {
        draft: draft.seqs[0],
        update: STANDARD.encode(update),
      };
      draft.seqs.push(self.append(&page, &entry));
      return;
    }
    drafts.retain(|d| {
      let done = d.page.is_local() && d.is_saved();
      if done {
        self.forget_draft(d);
      }
      !done
    });
    let (before, state) = start();
    let entry = Entry::Draft {
      before,
      state: STANDARD.encode(state),
    };
    let seq = self.append(&page, &entry);
    drafts.push(Draft {
      page,
      epoch,
      seqs: vec![seq],
      saved_through: None,
      saved_entry: None,
    });
  }

  /// Everything written so far has a lower number.
  pub(crate) fn mark(&self) -> u64 {
    self.next_seq.get()
  }

  /// The vault holds the local page as it was at `mark`.
  pub(crate) fn note_saved(&self, origin: &str, document: Uuid, mark: u64) {
    for draft in self.drafts.borrow_mut().iter_mut() {
      if draft.page.origin != origin || draft.page.document != document {
        continue;
      }
      let through = draft.seqs.iter().copied().rfind(|seq| *seq < mark);
      let Some(last) = through.filter(|_| through > draft.saved_through) else {
        continue;
      };
      draft.saved_through = through;
      let entry = Entry::DraftSaved {
        draft: draft.seqs[0],
        through: last,
      };
      match draft.saved_entry {
        Some(seq) => self.write(&draft.page, seq, &entry),
        None => draft.saved_entry = Some(self.append(&draft.page, &entry)),
      }
    }
  }

  /// What was written while a cloud page was syncing is merged or queued.
  pub(crate) fn drafts_handed_over(&self) {
    self.drafts.borrow_mut().retain(|d| {
      if !d.page.is_local() {
        self.forget_draft(d);
      }
      d.page.is_local()
    });
  }

  /// Bring storage in line with the edits the server has not confirmed.
  pub(crate) fn keep_edits(&self, unsent: Vec<UnsentPage>) {
    let mut kept = self.edits.borrow_mut();
    let mut before = std::mem::take(&mut *kept);
    for page in unsent {
      let id = PageId {
        origin: page.origin,
        workspace: page.workspace,
        document: page.document,
      };
      let entry = match before.remove(&id) {
        Some((seq, edits)) if edits == page.edits => (seq, edits),
        old => {
          let entry = Entry::Edits(page.edits);
          let seq = match old {
            Some((seq, _)) => {
              self.write(&id, seq, &entry);
              seq
            }
            None => self.append(&id, &entry),
          };
          let Entry::Edits(edits) = entry else {
            unreachable!()
          };
          (seq, edits)
        }
      };
      kept.insert(id, entry);
    }
    let confirmed: Vec<u64> = before.into_values().map(|(seq, _)| seq).collect();
    if !confirmed.is_empty() {
      self.forget_own(&confirmed);
    }
  }

  // ── Taking over ───────────────────────────────────────────────────────────

  /// `None` while the key of its workspace is not at hand.
  fn unseal(&self, record: &Record) -> Option<Entry> {
    let Some(op) = record.sealed else {
      return serde_json::from_str(&record.entry).ok();
    };
    let PageId {
      origin,
      workspace,
      document,
    } = &record.page;
    let envelope = STANDARD.decode(&record.entry).ok()?;
    let keys = &self.e2ee.key_manager;
    let (epoch, key) = keys.get_key_for_envelope(origin, *workspace, &envelope)?;
    let json = key
      .decrypt_doc_update(*workspace, *document, epoch, op, &envelope)
      .ok()?;
    serde_json::from_slice(&json).ok()
  }

  #[cfg(target_arch = "wasm32")]
  fn add_left(&self, entries: Vec<StoredEntry>, wanted: impl Fn(&Record) -> bool) {
    let mut left = self.left.borrow_mut();
    let have: HashSet<_> = left.iter().map(|(key, _)| *key).collect();
    left.extend(parse(entries).filter(|(key, record)| !have.contains(key) && wanted(record)));
  }

  /// Run `then` once [`Self::left_updates`] can answer for `page`.
  pub(crate) fn when_updates_are_read(&self, page: PageId, then: impl FnOnce() + 'static) {
    #[cfg(target_arch = "wasm32")]
    {
      let log = self.clone();
      self.spawn(async move {
        let entries = log.store.all_others().await;
        log.add_left(entries, |record| record.is_update && record.page == page);
        then();
      });
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
      let _ = page;
      then();
    }
  }

  /// The updates of `page` the server has not confirmed, in order, but for those in
  /// `known`. [`Self::forget`] them once it has.
  pub(crate) fn left_updates(&self, page: &PageId, known: &[EntryKey]) -> Vec<(EntryKey, Vec<u8>)> {
    let known: HashSet<_> = known.iter().collect();
    let left = self.left.borrow();
    left
      .iter()
      .filter(|(key, r)| r.is_update && r.page == *page && !known.contains(key))
      .filter_map(|(key, record)| match self.unseal(record)? {
        Entry::Update(update) => Some((*key, STANDARD.decode(update).ok()?)),
        _ => None,
      })
      .collect()
  }

  pub(crate) fn has_left_updates_of(&self, origin: &str, document: Uuid) -> bool {
    let left = self.left.borrow();
    left
      .iter()
      .any(|(_, r)| r.is_update && r.page.origin == origin && r.page.document == document)
  }

  /// The pages of `origin` that updates are left for and that can be read now.
  pub(crate) fn pages_with_left_updates(&self, origin: &str) -> Vec<PageId> {
    let mut pages: Vec<PageId> = Vec::new();
    for (_, record) in self.left.borrow().iter() {
      if record.page.origin == origin
        && record.is_update
        && !pages.contains(&record.page)
        && self.unseal(record).is_some()
      {
        pages.push(record.page.clone());
      }
    }
    pages
  }

  /// Every other edit left for the pages of `origin`, with the entries to forget
  /// once it is queued again. `urls` gives the addresses of a page's images.
  pub(crate) fn take_left_edits(
    &self,
    origin: &str,
    urls: impl Fn(Uuid, &[EditorBlock]) -> BTreeMap<String, String>,
  ) -> Vec<(Vec<EntryKey>, UnsentPage)> {
    let mut readable = Vec::new();
    self.left.borrow_mut().retain(|(key, record)| {
      if record.page.origin != origin {
        return true;
      }
      match self.unseal(record) {
        None | Some(Entry::Update(_)) => true,
        Some(entry) => {
          readable.push((*key, record.page.clone(), entry));
          false
        }
      }
    });
    edits_of(readable, urls)
  }
}

/// Put back what a crash kept from being saved to the local pages of `vault`.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn restore_local_pages(store: &TypingJournal, vault: &VaultStore) {
  let entries = parse(store.left_behind())
    .filter(|(_, record)| record.page.is_local() && record.sealed.is_none())
    .filter_map(|(key, r)| Some((key, r.page, serde_json::from_str(&r.entry).ok()?)))
    .collect();
  let urls =
    |ws, blocks: &[EditorBlock]| crate::image_blocks::build_blocks_image_urls(blocks, ws, None);
  for (keys, page) in edits_of(entries, urls) {
    if vault
      .merge_page_edits(&page.origin, page.document, &page.edits)
      .is_ok()
    {
      store.remove(&keys);
    }
  }
}

type Readable = Vec<(EntryKey, PageId, Entry)>;

fn edits_of(
  entries: Readable,
  urls: impl Fn(Uuid, &[EditorBlock]) -> BTreeMap<String, String>,
) -> Vec<(Vec<EntryKey>, UnsentPage)> {
  let mut out = Vec::new();
  let mut drafts: Vec<(EntryKey, PageId, Readable)> = Vec::new();
  let page = |id: PageId, edits| UnsentPage {
    origin: id.origin,
    workspace: id.workspace,
    document: id.document,
    edits,
  };
  for (key, id, entry) in entries {
    let draft = match &entry {
      Entry::Edits(edits) => {
        out.push((vec![key], page(id, edits.clone())));
        continue;
      }
      Entry::Update(_) => continue,
      Entry::Draft { .. } => {
        drafts.push((key, id.clone(), vec![(key, id, entry)]));
        continue;
      }
      Entry::DraftUpdate { draft, .. } | Entry::DraftSaved { draft, .. } => (key.0, *draft),
    };
    if let Some((.., entries)) = drafts.iter_mut().find(|(start, ..)| *start == draft) {
      entries.push((key, id, entry));
    }
  }
  for (_, id, entries) in drafts {
    let edit = draft_edit(&entries, |blocks| urls(id.workspace, blocks));
    let edits = edit.filter(|e| e.before != e.after).into_iter().collect();
    let keys = entries.iter().map(|(key, ..)| *key).collect();
    out.push((keys, page(id, edits)));
  }
  out
}

/// The part of a draft that was not saved.
fn draft_edit(
  entries: &Readable,
  urls: impl Fn(&[EditorBlock]) -> BTreeMap<String, String>,
) -> Option<PageEdit> {
  let (_, _, Entry::Draft { before, state }) = entries.first()? else {
    return None;
  };
  let saved = entries.iter().rev().find_map(|(.., entry)| match entry {
    Entry::DraftSaved { through, .. } => Some(*through),
    _ => None,
  });
  let state = STANDARD.decode(state).ok()?;
  let until = |last: u64| {
    let mut doc = MicaDoc::from_update(&state).ok()?;
    for ((_, seq), _, entry) in entries {
      if let Entry::DraftUpdate { update, .. } = entry
        && *seq <= last
      {
        doc.apply_update(&STANDARD.decode(update).ok()?).ok()?;
      }
    }
    Some(EditorSession::from_doc(doc))
  };
  let export = |session: &EditorSession| session.export_markdown(&urls(session.blocks()));
  let before = match saved {
    Some(through) => export(&until(through)?),
    None => before.clone(),
  };
  let session = until(u64::MAX)?;
  Some(page_edit_since(before, &session, &urls(session.blocks())))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
  use mica_editor::{DocPosition, DocSelection, EditorCommand};

  use super::*;
  use crate::{
    doc_sync_session::DocSyncController,
    e2ee_views::E2eeWorkspaceUiMeta,
    editor_bridge::MicaDocumentBridge,
    net::{CloudConfig, CloudConnector},
  };

  fn encrypted(workspace_id: Uuid) -> E2eeWorkspaceUiMeta {
    E2eeWorkspaceUiMeta {
      workspace_id,
      key_epoch: 1,
      allow_web_unlock: true,
      encrypted_name_b64: String::new(),
      key_info: None,
    }
  }

  struct Dir(std::path::PathBuf);

  impl Dir {
    fn new() -> Self {
      let dir = std::env::temp_dir().join(format!("mica-log-{}", Uuid::new_v4()));
      std::fs::create_dir_all(&dir).unwrap();
      Self(dir)
    }

    fn log(&self, e2ee: &E2eeAppState) -> TypingLog {
      TypingLog::new(TypingJournal::open(Some(&self.0)), e2ee.clone())
    }
  }

  impl Drop for Dir {
    fn drop(&mut self) {
      let _ = std::fs::remove_dir_all(&self.0);
    }
  }

  fn with_runtime(f: impl FnOnce(E2eeAppState)) {
    let runtime = nsh_core::element::Runtime::default();
    let _guard = runtime.enter();
    f(E2eeAppState::new(mica_client::E2eeKeyManager::in_memory()));
  }

  const CLOUD: &str = "https://mica.test::u1";

  fn page(origin: &str) -> PageId {
    PageId {
      origin: origin.into(),
      workspace: Uuid::from_u128(1),
      document: Uuid::from_u128(2),
    }
  }

  /// An editor on `markdown` whose edits go to `log`, as the app wires it.
  fn editor(log: &TypingLog, page: PageId, markdown: &str) -> Rc<MicaDocumentBridge> {
    let bridge = MicaDocumentBridge::from_markdown(markdown);
    let (log, br) = (log.clone(), Rc::downgrade(&bridge));
    bridge.set_on_unsynced_update(Rc::new(move |update| {
      let br = br.upgrade().unwrap();
      let epoch = br.doc_epoch_signal().get_untracked();
      log.note_draft(page.clone(), epoch, update, || br.unsynced_copy());
    }));
    bridge
  }

  fn type_at_end(bridge: &MicaDocumentBridge, text: &str) {
    let at = DocPosition::new(0, bridge.block_at(0).unwrap().text.len() as u32);
    bridge.dispatch(EditorCommand::SetSelection {
      selection: Some(DocSelection::from_positions(at, at)),
    });
    for c in text.chars() {
      bridge.dispatch(EditorCommand::InsertText { text: c.into() });
    }
  }

  fn left(log: &TypingLog) -> Vec<(String, String)> {
    log
      .take_left_edits(CLOUD, |_, _| BTreeMap::new())
      .into_iter()
      .flat_map(|(_, page)| page.edits)
      .map(|e| (e.before.trim().into(), e.after.trim().into()))
      .collect()
  }

  #[test]
  fn regression_the_last_key_before_a_crash_is_kept_on_a_syncing_page() {
    with_runtime(|e2ee| {
      let dir = Dir::new();
      let log = dir.log(&e2ee);
      type_at_end(&editor(&log, page(CLOUD), "one"), " two");
      // No pause, no save, no exit: the next run reads what the crash left.
      assert_eq!(left(&dir.log(&e2ee)), [("one".into(), "one two".into())]);

      log.drafts_handed_over();
      assert!(
        left(&dir.log(&e2ee)).is_empty(),
        "merged: nothing to repeat"
      );
    });
  }

  #[test]
  fn regression_the_last_key_before_a_crash_is_kept_on_a_local_page() {
    with_runtime(|e2ee| {
      let dir = Dir::new();
      let vault = VaultStore::in_memory();
      let id = page("local");
      let saved = || vault.load_markdown("local", id.document).unwrap();
      vault.save_markdown("local", id.document, "one").unwrap();
      let restore = || restore_local_pages(&TypingJournal::open(Some(&dir.0)), &vault);

      let log = dir.log(&e2ee);
      let bridge = editor(&log, id.clone(), "one");
      type_at_end(&bridge, " two");
      let mark = log.mark();
      let markdown = bridge.export_markdown();
      type_at_end(&bridge, " three");
      // The save that was under way when " three" was typed.
      vault
        .save_markdown("local", id.document, &markdown)
        .unwrap();
      log.note_saved("local", id.document, mark);

      restore();
      assert_eq!(saved().trim(), "one two three");
      restore();
      assert_eq!(saved().trim(), "one two three");

      // Saved to the end: a later change from elsewhere is left alone.
      let log = dir.log(&e2ee);
      let bridge = editor(&log, id.clone(), "one");
      type_at_end(&bridge, " two");
      log.note_saved("local", id.document, log.mark());
      vault.save_markdown("local", id.document, "other").unwrap();
      restore();
      assert_eq!(saved().trim(), "other");
    });
  }

  #[test]
  fn regression_queued_edits_are_kept_until_confirmed() {
    with_runtime(|e2ee| {
      let dir = Dir::new();
      let log = dir.log(&e2ee);
      let unsent = |after: &str| UnsentPage {
        origin: CLOUD.into(),
        workspace: Uuid::from_u128(1),
        document: Uuid::from_u128(2),
        edits: vec![PageEdit {
          before: "a".into(),
          after: after.into(),
          ..Default::default()
        }],
      };
      log.keep_edits(vec![unsent("ab")]);
      log.keep_edits(vec![unsent("abc")]);
      assert_eq!(left(&dir.log(&e2ee)), [("a".into(), "abc".into())]);
      log.keep_edits(Vec::new());
      assert!(left(&dir.log(&e2ee)).is_empty());
    });
  }

  #[test]
  fn an_encrypted_page_is_logged_only_sealed() {
    with_runtime(|e2ee| {
      let (dir, id) = (Dir::new(), page(CLOUD));
      e2ee.register_encrypted_workspace(encrypted(id.workspace));
      let log = dir.log(&e2ee);
      type_at_end(&editor(&log, id.clone(), "secret"), "s");
      assert!(log.store.left_behind().is_empty());
      assert!(
        dir.log(&e2ee).left.borrow().is_empty(),
        "no key: not stored at all"
      );

      let key = mica_crypto::WorkspaceMasterKey::generate();
      e2ee
        .key_manager
        .install_key(CLOUD, id.workspace, 1, key, false)
        .unwrap();
      let log = dir.log(&e2ee);
      type_at_end(&editor(&log, id.clone(), "secret"), "s");
      log.note_update(&id, b"secret update");
      let next = dir.log(&e2ee);
      let stored = next.store.left_behind();
      assert_eq!(stored.len(), 2);
      assert!(
        stored.iter().all(
          |e| !e.body.contains("secret") && !e.body.contains(&STANDARD.encode("secret update"))
        )
      );
      assert_eq!(left(&next), [("secret".into(), "secrets".into())]);
      let updates = next.left_updates(&id, &[]);
      assert_eq!(updates[0].1, b"secret update");
    });
  }

  /// The app runs its tasks for these: syncing starts some.
  mod in_app {
    use nsh_core::prelude::*;

    use super::*;

    #[component]
    pub(super) fn Synced() -> impl IntoElement {
      synced_page(E2eeAppState::new(mica_client::E2eeKeyManager::in_memory()));
      text("kept")
    }

    #[component]
    pub(super) fn Encrypted() -> impl IntoElement {
      encrypted_page(E2eeAppState::new(mica_client::E2eeKeyManager::in_memory()));
      text("kept")
    }
  }

  /// A run of the app with `page` open and its synced document shown.
  fn synced_run(
    dir: &Dir,
    vault: &Rc<VaultStore>,
    e2ee: &E2eeAppState,
  ) -> (Rc<MicaDocumentBridge>, DocSyncController, TypingLog) {
    use nsh_core::prelude::signal;
    let log = dir.log(e2ee);
    let bridge = MicaDocumentBridge::from_markdown("");
    let sync = DocSyncController::new(
      vault.clone(),
      bridge.clone(),
      Rc::default(),
      Rc::new(RefCell::new(CloudConnector::new(CloudConfig::default()))),
      signal(String::new()),
      signal(mica_sync::SyncPhase::Offline),
      signal(Vec::new()),
      signal(String::new()),
      signal(false),
      signal(None),
    )
    .with_e2ee_state(e2ee.clone())
    .with_typing_log(log.clone());
    let ds = sync.clone();
    bridge.set_on_crdt_diff(Rc::new(move |update| ds.push_local_diff(update)));
    let id = page(CLOUD);
    sync.open_cloud_doc(
      "https://mica.test".into(),
      id.origin,
      id.workspace,
      id.document,
      "Tester".into(),
    );
    assert!(bridge.is_crdt_synced());
    (bridge, sync, log)
  }

  fn the_last_key_survives(e2ee: &E2eeAppState, vault: VaultStore) {
    let (dir, vault) = (Dir::new(), Rc::new(vault));
    let (bridge, _crashed, _) = synced_run(&dir, &vault, e2ee);
    type_at_end(&bridge, " two");

    let (bridge, sync, log) = synced_run(&dir, &vault, e2ee);
    assert_eq!(bridge.export_markdown().trim(), "one two");
    let id = page(CLOUD);
    let unsent = || log.left_updates(&id, &[]).len();
    assert_eq!(unsent(), " two".len(), "still to be sent");
    // The replayed edit and new ones do not get into each other's way.
    type_at_end(&bridge, " three");

    // Leaving the page before the server has them hands them over at once.
    let asked: Rc<RefCell<Vec<String>>> = Rc::default();
    let seen = asked.clone();
    sync.set_on_unconfirmed(Rc::new(move |origin| seen.borrow_mut().push(origin)));
    sync.close();
    assert_eq!(asked.take(), [CLOUD]);
    assert_eq!(unsent(), " two three".len());

    let (bridge, ..) = synced_run(&dir, &vault, e2ee);
    assert_eq!(bridge.export_markdown().trim(), "one two three");
  }

  fn synced_page(e2ee: E2eeAppState) {
    let vault = VaultStore::in_memory();
    let id = page(CLOUD);
    vault.save_markdown(CLOUD, id.document, "one").unwrap();
    the_last_key_survives(&e2ee, vault);
  }

  fn encrypted_page(e2ee: E2eeAppState) {
    let (vault, id) = (VaultStore::in_memory(), page(CLOUD));
    e2ee.register_encrypted_workspace(encrypted(id.workspace));
    let keys = &e2ee.key_manager;
    let key = mica_crypto::WorkspaceMasterKey::generate();
    keys
      .install_key(CLOUD, id.workspace, 1, key, false)
      .unwrap();
    let doc = mica_client::doc_markdown::doc_from_markdown("one", None);
    mica_client::E2eeVaultBridge::save_doc_ciphertext(
      &vault,
      CLOUD,
      id.workspace,
      id.document,
      &doc,
      keys,
    )
    .unwrap();
    the_last_key_survives(&e2ee, vault);
  }

  #[test]
  fn regression_the_last_key_before_a_crash_is_kept_on_a_synced_page() {
    use nsh_testing::{Headless, windowed_root};
    for root in [
      windowed_root::<in_app::Synced>(),
      windowed_root::<in_app::Encrypted>(),
    ] {
      let mut app = Headless::start(nsh_engine::EngineConfig::new(root)).unwrap();
      app.wait_for("kept").unwrap();
    }
  }
}
