//! The server's current content of pages listed in a database table, board or
//! gallery. This device holds only the pages it has opened, some of them old.
//!
//! These copies are for display only. They never enter the vault or
//! `docs_store`, so they cannot replace an edit that has yet to be synced.

use crate::i18n::tf;
use std::{
  cell::RefCell,
  collections::{HashMap, HashSet},
  hash::{DefaultHasher, Hash, Hasher},
  rc::Rc,
};

use nsh_core::prelude::*;
use uuid::Uuid;

use super::{CloudSessionHandles, is_cloud_origin, is_session_expired_error, with_auto_refresh};

/// Pages per request.
const CHUNK: usize = 200;
/// A page shown again within this time is not read again.
const FRESH_MS: i64 = 30_000;

/// `(login, cache origin, workspace)` all copies belong to.
type Scope = (Option<u64>, String, Uuid);

#[derive(Clone)]
pub(crate) struct PageCopies {
  /// Bumped when newly read content is there to show.
  pub rev: Signal<u64>,
  inner: Rc<RefCell<Copies>>,
}

#[derive(Default)]
struct Copies {
  scope: Option<Scope>,
  pages: HashMap<Uuid, PageCopy>,
  waiting: Vec<Uuid>,
  reading: bool,
}

#[derive(Default)]
struct PageCopy {
  /// When the page was last asked for, answered or not.
  asked_ms: Option<i64>,
  /// The server's Markdown, with the fingerprint of the local copy at the time.
  /// Once the local copy has changed, that one is newer.
  content: Option<(String, u64)>,
  /// Counts property edits, so an answer from before one is recognised.
  edits: u64,
  saving: u32,
}

/// What a page looked like when it was requested.
type Asked = (Uuid, u64, u64);

fn fingerprint(local: Option<&str>) -> u64 {
  let mut hasher = DefaultHasher::new();
  local.hash(&mut hasher);
  hasher.finish()
}

impl Copies {
  /// Drop everything that belongs to another login or workspace.
  fn enter(&mut self, scope: &Scope) {
    if self.scope.as_ref() != Some(scope) {
      *self = Self {
        scope: Some(scope.clone()),
        reading: self.reading,
        ..Self::default()
      };
    }
  }

  fn ask(&mut self, ids: impl IntoIterator<Item = Uuid>, now_ms: i64) {
    for id in ids {
      let page = self.pages.entry(id).or_default();
      if page.asked_ms.is_none_or(|at| now_ms - at >= FRESH_MS) {
        page.asked_ms = Some(now_ms);
        self.waiting.push(id);
      }
    }
  }

  fn take_chunk(&mut self) -> Vec<Uuid> {
    let mut seen = HashSet::new();
    let n = self.waiting.len().min(CHUNK);
    self
      .waiting
      .drain(..n)
      .filter(|id| seen.insert(*id))
      .collect()
  }

  /// `None` while a property is being saved: saving reads the page again.
  fn request(&self, id: Uuid, local: Option<&str>) -> Option<Asked> {
    let page = self.pages.get(&id)?;
    (page.saving == 0).then(|| (id, fingerprint(local), page.edits))
  }

  /// Returns whether the answer was still current.
  fn answer(&mut self, (id, local, edits): Asked, markdown: String) -> bool {
    let Some(page) = self.pages.get_mut(&id) else {
      return false;
    };
    if page.edits != edits {
      return false;
    }
    page.content = Some((markdown, local));
    true
  }

  fn shown(&self, id: Uuid, local: Option<&str>) -> Option<&str> {
    let (markdown, seen) = self.pages.get(&id)?.content.as_ref()?;
    (*seen == fingerprint(local)).then_some(markdown)
  }
}

impl PageCopies {
  pub(crate) fn new() -> Self {
    Self {
      rev: signal(0),
      inner: Rc::default(),
    }
  }
}

impl CloudSessionHandles {
  /// Set only where the server can read the pages: a signed-in, unencrypted
  /// cloud workspace.
  fn page_copy_scope(&self) -> Option<Scope> {
    let origin = self.active_origin.get_untracked();
    let ws_id = self.active_workspace_id.get_untracked();
    (is_cloud_origin(&origin)
      && self.is_cloud_signed_in.get_untracked()
      && !ws_id.is_nil()
      && !self.is_workspace_e2ee(ws_id))
    .then(|| (self.active_auth_epoch.get_untracked(), origin, ws_id))
  }

  /// The newest content known for a page: what this device has edited since, else
  /// the server's copy. `None` when neither is in memory.
  pub(crate) fn page_markdown(&self, doc_id: Uuid) -> Option<String> {
    let docs = self.docs_store.borrow();
    let local = docs.get(&doc_id).map(String::as_str);
    let copies = self.page_copies.inner.borrow();
    let scope = self.page_copy_scope();
    scope
      .filter(|scope| copies.scope.as_ref() == Some(scope))
      .and_then(|_| copies.shown(doc_id, local))
      .or(local)
      .map(str::to_owned)
  }

  /// Read the given pages from the server unless that was done just now.
  /// [`PageCopies::rev`] moves when there is something new to show.
  pub(crate) fn load_page_copies(&self, ids: impl IntoIterator<Item = Uuid>) {
    let Some(scope) = self.page_copy_scope() else {
      return;
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    {
      let mut copies = self.page_copies.inner.borrow_mut();
      copies.enter(&scope);
      copies.ask(ids, now_ms);
    }
    self.read_page_copies();
  }

  /// Apply a property edit to the shown copy. `before` and `after` are the local
  /// copy, if there is one.
  pub(crate) fn edit_page_copy(
    &self,
    doc_id: Uuid,
    before: Option<&str>,
    after: Option<&str>,
    change: impl FnOnce(&str) -> String,
  ) {
    let mut copies = self.page_copies.inner.borrow_mut();
    let next = copies
      .shown(doc_id, before)
      .map(|md| (change(md), fingerprint(after)));
    let page = copies.pages.entry(doc_id).or_default();
    page.edits += 1;
    page.content = next;
    drop(copies);
    self
      .tree
      .borrow_mut()
      .record_edited(doc_id, chrono::Utc::now());
    self.bump_page_copies();
  }

  pub(crate) fn page_save_started(&self, doc_id: Uuid) {
    let Some(scope) = self.page_copy_scope() else {
      return;
    };
    let mut copies = self.page_copies.inner.borrow_mut();
    copies.enter(&scope);
    copies.pages.entry(doc_id).or_default().saving += 1;
  }

  /// Saved or not, show what the server has now.
  pub(crate) fn page_save_finished(&self, scope: &(Option<u64>, String, Uuid), doc_id: Uuid) {
    {
      let mut copies = self.page_copies.inner.borrow_mut();
      if copies.scope.as_ref() != Some(scope) {
        return;
      }
      let page = copies.pages.entry(doc_id).or_default();
      page.saving = page.saving.saturating_sub(1);
      if page.saving > 0 {
        return;
      }
      copies.waiting.push(doc_id);
    }
    self.read_page_copies();
  }

  fn bump_page_copies(&self) {
    let rev = self.page_copies.rev;
    rev.set(rev.get_untracked().wrapping_add(1));
  }

  /// One request at a time, so a later answer is never older.
  fn read_page_copies(&self) {
    {
      let mut copies = self.page_copies.inner.borrow_mut();
      if copies.reading || copies.waiting.is_empty() {
        return;
      }
      copies.reading = true;
    }
    let h = self.clone();
    self.spawn_on_app(async move {
      while let Some((scope, asked)) = h.next_page_copies() {
        if asked.is_empty() {
          continue;
        }
        let ws_id = scope.2;
        let ids: Vec<Uuid> = asked.iter().map(|(id, ..)| *id).collect();
        let mut conn = h.cloud_connector.borrow().clone();
        let res = with_auto_refresh(&mut conn, move |c| {
          let ids = ids.clone();
          async move { c.fetch_documents_markdown(ws_id, &ids).await }
        })
        .await;
        if h.page_copy_scope().as_ref() != Some(&scope) {
          continue;
        }
        match res {
          Ok((mut pages, _)) => {
            let mut copies = h.page_copies.inner.borrow_mut();
            let mut changed = false;
            for asked in asked {
              if let Some(markdown) = pages.remove(&asked.0) {
                changed |= copies.answer(asked, markdown);
              }
            }
            drop(copies);
            if changed {
              h.bump_page_copies();
            }
          }
          Err(err) => {
            h.page_copies.inner.borrow_mut().waiting.clear();
            if is_session_expired_error(&err) {
              h.mark_cloud_session_expired(&h.server_url.get_untracked(), false);
            }
            h.toast.show(tf!(
              "有些页面的属性没有加载出来：{err}",
              "Some pages' properties could not be loaded: {err}"
            ));
          }
        }
      }
    });
  }

  /// The next pages to request, or `None` once all are read. Pages with edits
  /// the server does not have yet are left out: the local copy is newer.
  fn next_page_copies(&self) -> Option<(Scope, Vec<Asked>)> {
    let mut copies = self.page_copies.inner.borrow_mut();
    let scope = self.page_copy_scope();
    if scope.is_none() || scope != copies.scope || copies.waiting.is_empty() {
      copies.waiting.clear();
      copies.reading = false;
      return None;
    }
    let scope = scope?;
    let docs = self.docs_store.borrow();
    let edits = self.page_edits.borrow();
    let asked = copies
      .take_chunk()
      .into_iter()
      .filter(|id| {
        self.active_doc.get_untracked() != Some(*id)
          && !edits.has_edits(scope.0, &scope.1, *id)
          && !self.typing.has_left_updates_of(&scope.1, *id)
          && !self.vault.has_unsynced_edits(&scope.1, *id)
      })
      .filter_map(|id| copies.request(id, docs.get(&id).map(String::as_str)))
      .collect();
    Some((scope, asked))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  const ID: Uuid = Uuid::from_u128(1);

  #[test]
  fn a_server_copy_never_hides_a_newer_edit() {
    let mut copies = Copies::default();
    copies.ask([ID], 0);
    assert_eq!(copies.take_chunk(), [ID]);
    copies.ask([ID], FRESH_MS - 1);
    assert!(copies.take_chunk().is_empty(), "read just now");

    let asked = copies.request(ID, Some("old")).unwrap();
    assert!(copies.answer(asked, "server".into()));
    assert_eq!(copies.shown(ID, Some("old")), Some("server"));
    assert_eq!(copies.shown(ID, Some("edited here")), None);

    // An answer from before a property edit, or during its save, is not used.
    let asked = copies.request(ID, None).unwrap();
    copies.pages.get_mut(&ID).unwrap().edits += 1;
    assert!(!copies.answer(asked, "outdated".into()));
    copies.pages.get_mut(&ID).unwrap().saving = 1;
    assert!(copies.request(ID, None).is_none());
  }

  #[test]
  fn another_login_or_workspace_starts_empty() {
    let mut copies = Copies::default();
    let scope = (Some(1), "o".to_string(), Uuid::nil());
    copies.enter(&scope);
    copies.ask([ID], 0);
    copies.enter(&scope);
    assert_eq!(copies.waiting, [ID]);
    copies.enter(&(Some(2), "o".to_string(), Uuid::nil()));
    assert!(copies.waiting.is_empty() && copies.pages.is_empty());
  }
}
