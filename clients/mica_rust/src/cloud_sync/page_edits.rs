//! Sends edits made on a Markdown copy of a cloud page (split pane, popout
//! window) to the page itself: one request at a time per page, in order.

use crate::i18n::{t, tf};
use std::{cell::Cell, collections::HashMap, rc::Rc, time::Duration};

use mica_client::{
  page_edit::{PageEdit, UnsentPage},
  storage::{OTHER_TAB_GRACE_MS, UnsentOwner},
};
use nsh_core::{
  element::{desktop::on_app_quit, untracked},
  platform::Lifecycle,
  prelude::*,
};
use uuid::Uuid;

use crate::{doc_sync_session::DocSyncController, editor_bridge::MicaDocumentBridge};

use super::{CloudSessionHandles, is_cloud_origin, is_session_expired_error, with_auto_refresh};

/// Pause between two sends, so typing does not cost a request per key.
const SEND_INTERVAL: Duration = Duration::from_millis(300);

/// How long an unsent edit may exist in memory only.
const KEEP_INTERVAL: Duration = Duration::from_millis(200);

/// `(login, cache origin, document)`: edits never cross over to another account.
type PageKey = (Option<u64>, String, Uuid);

/// Edits not yet confirmed by the server.
#[derive(Default)]
pub(crate) struct PageEditQueue {
  pages: HashMap<PageKey, PageEdits>,
  /// The app is closing: a request started now would be cut off.
  closing: bool,
  /// What is written on the open page while it is still syncing.
  open_page: Option<UnsentPage>,
  owner: UnsentOwner,
  /// Whether this run has edits in storage.
  kept: bool,
  keep_scheduled: bool,
}

#[derive(Default)]
struct PageEdits {
  workspace: Uuid,
  waiting: Vec<PageEdit>,
  /// On their way, not confirmed yet.
  sent: Vec<PageEdit>,
  sending: bool,
}

impl PageEditQueue {
  /// Queue `edit`. Returns `true` when the caller has to start sending.
  fn push(&mut self, key: PageKey, workspace: Uuid, edit: PageEdit) -> bool {
    // Another login cannot send these any more.
    self.pages.retain(|(login, ..), _| *login == key.0);
    let page = self.pages.entry(key).or_default();
    page.workspace = workspace;
    append(&mut page.waiting, edit);
    !self.closing && !std::mem::replace(&mut page.sending, true)
  }

  /// Every edit the server has not confirmed, except to encrypted pages: those
  /// must not be stored readable. What was on its way may have arrived; sending
  /// it again changes nothing.
  fn unsent(&self, is_encrypted: impl Fn(Uuid) -> bool) -> Vec<UnsentPage> {
    self
      .pages
      .iter()
      .filter(|(_, page)| !is_encrypted(page.workspace))
      .map(|((_, origin, document), page)| {
        let mut edits = page.sent.clone();
        for edit in &page.waiting {
          append(&mut edits, edit.clone());
        }
        UnsentPage {
          origin: origin.clone(),
          workspace: page.workspace,
          document: *document,
          edits,
        }
      })
      .filter(|page| !page.edits.is_empty())
      .chain(
        self
          .open_page
          .iter()
          .filter(|page| !is_encrypted(page.workspace))
          .cloned(),
      )
      .collect()
  }

  /// Whether the server still lacks edits to this page.
  pub(crate) fn has_edits(&self, login: Option<u64>, origin: &str, doc_id: Uuid) -> bool {
    self.pages.contains_key(&(login, origin.to_owned(), doc_id))
  }

  /// Everything waiting, or `None` once there is nothing left to send.
  fn take(&mut self, key: &PageKey) -> Option<Vec<PageEdit>> {
    let page = self.pages.get_mut(key)?;
    page.sent.clear();
    if page.waiting.is_empty() {
      self.pages.remove(key);
      return None;
    }
    page.sent = std::mem::take(&mut page.waiting);
    Some(page.sent.clone())
  }

  /// Remove and return what waits for the encrypted pages of every account but
  /// `keep`, as `(cache origin, workspace, document, edits)`.
  fn take_encrypted_of_others(
    &mut self,
    keep: Option<&str>,
    is_encrypted: impl Fn(Uuid) -> bool,
  ) -> Vec<(String, Uuid, Uuid, Vec<PageEdit>)> {
    let leaving: Vec<PageKey> = self
      .pages
      .iter()
      .filter(|((_, origin, _), page)| {
        keep != Some(origin.as_str()) && is_encrypted(page.workspace)
      })
      .map(|(key, _)| key.clone())
      .collect();
    leaving
      .into_iter()
      .filter_map(|key| {
        let page = self.pages.remove(&key)?;
        let (_, origin, doc_id) = key;
        (!page.waiting.is_empty()).then_some((origin, page.workspace, doc_id, page.waiting))
      })
      .collect()
  }

  /// Keep `edits` that could not be sent; the next edit takes them along.
  fn put_back(&mut self, key: &PageKey, edits: Vec<PageEdit>) {
    if let Some(page) = self.pages.get_mut(key) {
      let newer = std::mem::replace(&mut page.waiting, edits);
      for edit in newer {
        append(&mut page.waiting, edit);
      }
      page.sent.clear();
      page.sending = false;
    }
  }
}

/// Add `edit`, joined with the one before it when it carries straight on.
fn append(edits: &mut Vec<PageEdit>, edit: PageEdit) {
  match edits.last_mut() {
    Some(last) if last.after == edit.before => {
      last.after = edit.after;
      last.images.extend(edit.images);
    }
    _ => edits.push(edit),
  }
}

impl CloudSessionHandles {
  /// Keep what the server does not have yet in storage as it is written, so that
  /// neither quitting nor a crash loses it, and send what an earlier run left
  /// once its account is signed in.
  pub(crate) fn keep_edits_across_restart(
    &self,
    bridge: Rc<MicaDocumentBridge>,
    doc_sync: DocSyncController,
    doc_dirty_gen: Signal<u64>,
  ) {
    self.page_edits.borrow_mut().owner = UnsentOwner::this_run();

    let note_open_page = {
      let (h, ds) = (self.clone(), doc_sync.clone());
      move || {
        h.page_edits.borrow_mut().open_page =
          ds.unsynced_edit()
            .map(|(origin, workspace, document, edit)| UnsentPage {
              origin,
              workspace,
              document,
              edits: vec![edit],
            });
      }
    };
    {
      let (h, note) = (self.clone(), note_open_page.clone());
      doc_sync.set_on_unsynced_settled(Rc::new(move || {
        note();
        h.keep_unsent_soon();
      }));
    }
    {
      let (h, br, note) = (self.clone(), bridge.clone(), note_open_page.clone());
      let scheduled = Rc::new(Cell::new(false));
      effect(move || {
        doc_dirty_gen.get();
        if !br.has_pre_sync_edits() || scheduled.replace(true) {
          return;
        }
        let (h2, note, scheduled) = (h.clone(), note.clone(), scheduled.clone());
        h.spawn_on_app(async move {
          timer(KEEP_INTERVAL).await;
          scheduled.set(false);
          note();
          h2.keep_unsent();
        });
      });
    }
    // A phone may drop a page in the background without telling it.
    {
      let (h, br, ds) = (self.clone(), bridge.clone(), doc_sync.clone());
      effect(move || {
        if lifecycle() == Lifecycle::Active {
          return;
        }
        untracked(|| {
          br.flush_pending_persist();
          ds.flush_now();
          note_open_page();
          h.keep_unsent();
        });
      });
    }

    let h = self.clone();
    on_app_quit(move || {
      h.page_edits.borrow_mut().closing = true;
      bridge.flush_pending_persist();
      // Hands over what was written on a page that never finished syncing.
      doc_sync.close();
      h.keep_unsent();
      // Seals the encrypted pages' edits into their cached copies.
      h.lock_other_accounts(None);
      async {}
    });

    let h = self.clone();
    effect(move || {
      if !h.is_cloud_signed_in.get() || !is_cloud_origin(&h.active_origin.get()) {
        return;
      }
      let origin = h.active_origin.get_untracked();
      let h = h.clone();
      h.clone().spawn_on_app(async move {
        // The sign-in is still filling in the session.
        timer(SEND_INTERVAL).await;
        h.send_left_behind(&origin);
        // What a tab that is gone left just now counts as abandoned by then.
        timer(Duration::from_millis(OTHER_TAB_GRACE_MS as u64 + 1000)).await;
        h.send_left_behind(&origin);
      });
    });
  }

  fn send_left_behind(&self, origin: &str) {
    if !self.is_cloud_signed_in.get_untracked() || self.active_origin.get_untracked() != origin {
      return;
    }
    let owner = self.page_edits.borrow().owner.clone();
    let now = chrono::Utc::now().timestamp_millis();
    let pages = self.vault.claim_unsent_pages(&owner, now, origin);
    self.page_edits.borrow_mut().kept |= !pages.is_empty();
    for page in pages {
      for edit in page.edits {
        self.save_page_edit(
          self.toast,
          origin.to_owned(),
          page.workspace,
          page.document,
          edit,
        );
      }
    }
  }

  /// Bring storage in line with what the server has not confirmed.
  fn keep_unsent(&self) {
    let (owner, unsent) = {
      let mut queue = self.page_edits.borrow_mut();
      let unsent = queue.unsent(|ws_id| self.is_workspace_e2ee(ws_id));
      if unsent.is_empty() && !queue.kept {
        return;
      }
      queue.kept = !unsent.is_empty();
      (queue.owner.clone(), unsent)
    };
    let now = chrono::Utc::now().timestamp_millis();
    let _ = self.vault.keep_unsent_pages(&owner, now, unsent);
  }

  fn keep_unsent_soon(&self) {
    if std::mem::replace(&mut self.page_edits.borrow_mut().keep_scheduled, true) {
      return;
    }
    let h = self.clone();
    self.spawn_on_app(async move {
      timer(KEEP_INTERVAL).await;
      h.page_edits.borrow_mut().keep_scheduled = false;
      h.keep_unsent();
    });
  }

  /// Save an edit to a cloud page that is not live in the main editor.
  pub(crate) fn save_page_edit(
    &self,
    toast: crate::toast::ToastHost,
    origin: String,
    ws_id: Uuid,
    doc_id: Uuid,
    edit: PageEdit,
  ) {
    if edit.before == edit.after || !is_cloud_origin(&origin) || ws_id.is_nil() {
      return;
    }
    if !self.is_cloud_signed_in.get_untracked() {
      toast.show(t!("云端登录已过期，修改没有保存到云端，请重新登录"));
      return;
    }
    let login = self.active_auth_epoch.get_untracked();
    let key = (login, origin.clone(), doc_id);
    let start = self.page_edits.borrow_mut().push(key.clone(), ws_id, edit);
    self.keep_unsent_soon();
    if !start {
      return;
    }
    let server = self.server_url.get_untracked();
    let mut conn = self.cloud_connector.borrow().clone();
    let h = self.clone();
    self.spawn_on_app(async move {
      loop {
        let edits = h.page_edits.borrow_mut().take(&key);
        h.keep_unsent_soon();
        let Some(edits) = edits else {
          return;
        };
        let sent = if h.is_workspace_e2ee(ws_id) {
          match h.seal_page_edits(&origin, ws_id, doc_id, &edits) {
            Ok(None) => Ok(()),
            Ok(Some(req)) => with_auto_refresh(&mut conn, move |c| {
              let req = req.clone();
              async move { c.push_e2ee_document_update(ws_id, doc_id, &req).await }
            })
            .await
            .map(|_| ()),
            Err(message) => Err(message.to_string()),
          }
        } else {
          let batch = edits.clone();
          with_auto_refresh(&mut conn, move |c| {
            let batch = batch.clone();
            async move { c.save_page_edits(ws_id, doc_id, &batch).await }
          })
          .await
          .map(|_| ())
        };
        if let Err(err) = sent {
          h.page_edits.borrow_mut().put_back(&key, edits);
          if h.active_auth_epoch.get_untracked() != login {
            return;
          }
          if is_session_expired_error(&err) {
            h.mark_cloud_session_expired(&server, false);
          }
          toast.show(tf!("修改没有保存到云端，下次编辑此页时会重试：{err}", "This change was not saved to the cloud. It will be retried the next time you edit the page: {err}"));
          return;
        }
        timer(SEND_INTERVAL).await;
      }
    });
  }

  /// Wipe the encryption keys of every account but `keep` from memory.
  ///
  /// Edits still waiting need those keys, so they are sealed first. Sealing also
  /// stores them in the cached copy: if the send fails, they go out the next
  /// time the page is opened.
  pub(super) fn lock_other_accounts(&self, keep: Option<&str>) {
    let waiting = self
      .page_edits
      .borrow_mut()
      .take_encrypted_of_others(keep, |ws_id| self.is_workspace_e2ee(ws_id));
    for (origin, ws_id, doc_id, edits) in waiting {
      let Ok(Some(req)) = self.seal_page_edits(&origin, ws_id, doc_id, &edits) else {
        continue;
      };
      let mut conn = self.cloud_connector.borrow().clone();
      self.spawn_on_app(async move {
        let _ = with_auto_refresh(&mut conn, move |c| {
          let req = req.clone();
          async move { c.push_e2ee_document_update(ws_id, doc_id, &req).await }
        })
        .await;
      });
    }
    self.e2ee_state.key_manager.lock_other_origins(keep);
    self.e2ee_state.bump_rev();
  }

  /// Apply `edits` to this device's cached copy of an encrypted page, which has
  /// no server-side Markdown path, and seal the resulting update.
  fn seal_page_edits(
    &self,
    origin: &str,
    ws_id: Uuid,
    doc_id: Uuid,
    edits: &[PageEdit],
  ) -> Result<Option<mica_api_types::e2ee::E2eePushUpdateRequest>, &'static str> {
    crate::e2ee_runtime::seal_cached_page_change(
      &self.vault,
      &self.e2ee_state,
      origin,
      ws_id,
      doc_id,
      |doc| mica_client::page_edit::apply_page_edits(doc, edits),
    )
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn edit(before: &str, after: &str) -> PageEdit {
    PageEdit {
      before: before.into(),
      after: after.into(),
      ..Default::default()
    }
  }

  #[test]
  fn edits_go_out_in_order_one_send_at_a_time_and_survive_a_failure() {
    let mut queue = PageEditQueue::default();
    let key = (Some(1), "o".to_string(), Uuid::nil());
    assert!(queue.push(key.clone(), Uuid::nil(), edit("a", "ab")));
    let first = queue.take(&key).unwrap();
    assert!(
      !queue.push(key.clone(), Uuid::nil(), edit("ab", "abc")),
      "already sending"
    );
    assert!(!queue.push(key.clone(), Uuid::nil(), edit("abc", "abcd")));

    queue.put_back(&key, first);
    assert!(
      queue.push(key.clone(), Uuid::nil(), edit("other", "x")),
      "retry starts"
    );
    assert_eq!(
      queue.take(&key).unwrap(),
      vec![edit("a", "abcd"), edit("other", "x")]
    );
    assert!(queue.take(&key).is_none());

    // Someone else signed in: the first account's leftovers are gone.
    queue.push(key.clone(), Uuid::nil(), edit("a", "b"));
    let other = (Some(2), "o".to_string(), Uuid::nil());
    assert!(queue.push(other, Uuid::nil(), edit("a", "b")));
    assert!(queue.take(&key).is_none());
  }

  #[test]
  fn regression_unconfirmed_edits_survive_a_restart_but_never_encrypted_ones() {
    let mut queue = PageEditQueue::default();
    let (secret, plain) = (Uuid::from_u128(1), Uuid::from_u128(2));
    let page = |doc| (Some(1), "a".to_string(), Uuid::from_u128(doc));
    queue.push(page(1), plain, edit("x", "xy"));
    queue.take(&page(1)).unwrap();
    queue.push(page(1), plain, edit("xy", "xyz"));
    queue.push(page(2), secret, edit("x", "secret"));
    queue.push(page(3), plain, edit("x", "confirmed"));
    queue.take(&page(3)).unwrap();
    assert!(queue.take(&page(3)).is_none());
    queue.closing = true;
    assert!(!queue.push(page(4), secret, edit("x", "y")), "no new send");

    let open_page = |ws| UnsentPage {
      origin: "a".into(),
      workspace: ws,
      document: Uuid::from_u128(5),
      edits: vec![edit("x", "open")],
    };
    queue.open_page = Some(open_page(secret));
    assert_eq!(queue.unsent(|ws| ws == secret).len(), 1);
    queue.open_page = Some(open_page(plain));
    let unsent = queue.unsent(|ws| ws == secret);
    assert_eq!(unsent.len(), 2);
    assert_eq!(unsent[0].document, Uuid::from_u128(1));
    assert_eq!(unsent[0].edits, vec![edit("x", "xyz")]);
    assert_eq!(unsent[1], open_page(plain));
  }

  #[test]
  fn only_edits_a_gone_run_left_are_claimed_and_they_stay_until_confirmed() {
    let vault = mica_client::storage::VaultStore::in_memory();
    let owner = |tab: &str, run| UnsentOwner {
      tab: tab.into(),
      run: Uuid::from_u128(run),
    };
    let page = UnsentPage {
      origin: "a".into(),
      workspace: Uuid::from_u128(2),
      document: Uuid::from_u128(1),
      edits: vec![edit("x", "xy")],
    };
    let kept = vec![page.clone()];
    let (crashed, reloaded) = (owner("t1", 1), owner("t1", 2));
    let (other, third) = (owner("t2", 3), owner("t3", 4));
    vault.keep_unsent_pages(&crashed, 0, kept.clone()).unwrap();
    assert!(vault.claim_unsent_pages(&crashed, 0, "a").is_empty());
    assert!(vault.claim_unsent_pages(&reloaded, 0, "b").is_empty());
    assert!(
      vault.claim_unsent_pages(&other, 10, "a").is_empty(),
      "that tab may still be open"
    );
    // The same tab after a reload takes over at once; a crash now loses nothing.
    assert_eq!(vault.claim_unsent_pages(&reloaded, 10, "a"), kept);
    assert_eq!(
      vault.claim_unsent_pages(&other, OTHER_TAB_GRACE_MS, "a"),
      kept
    );
    // Confirmed: gone for everyone, and only this run's entries go.
    vault.keep_unsent_pages(&crashed, 0, kept.clone()).unwrap();
    vault.keep_unsent_pages(&other, 0, Vec::new()).unwrap();
    let late = 2 * OTHER_TAB_GRACE_MS;
    assert_eq!(vault.claim_unsent_pages(&third, late, "a"), kept);
    vault.keep_unsent_pages(&third, 0, Vec::new()).unwrap();
    assert!(vault.claim_unsent_pages(&other, late, "a").is_empty());
  }

  #[test]
  fn leaving_an_account_takes_only_its_encrypted_edits() {
    let mut queue = PageEditQueue::default();
    let (secret, plain) = (Uuid::from_u128(1), Uuid::from_u128(2));
    let page = |origin: &str, doc| (Some(1), origin.to_string(), Uuid::from_u128(doc));
    queue.push(page("a", 1), secret, edit("x", "xy"));
    queue.push(page("a", 2), plain, edit("x", "xy"));
    queue.push(page("b", 3), secret, edit("x", "xy"));
    // Everything on this page is already on its way.
    queue.push(page("a", 4), secret, edit("x", "xy"));
    queue.take(&page("a", 4)).unwrap();

    let taken = queue.take_encrypted_of_others(Some("b"), |ws| ws == secret);
    let expected = (
      "a".to_string(),
      secret,
      Uuid::from_u128(1),
      vec![edit("x", "xy")],
    );
    assert_eq!(taken, vec![expected]);
    assert!(queue.take(&page("a", 1)).is_none());
    assert!(queue.take(&page("a", 2)).is_some());
    assert!(queue.take(&page("b", 3)).is_some());
  }
}
