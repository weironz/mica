//! Sends edits made on a Markdown copy of a cloud page (split pane, popout
//! window) to the page itself: one request at a time per page, in order.

use crate::i18n::{t, tf};
use std::{collections::HashMap, rc::Rc, time::Duration};

use mica_client::page_edit::{PageEdit, UnsentPage};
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

/// `(login, cache origin, document)`: edits never cross over to another account.
type PageKey = (Option<u64>, String, Uuid);

/// Edits not yet confirmed by the server.
#[derive(Default)]
pub(crate) struct PageEditQueue {
  pages: HashMap<PageKey, PageEdits>,
  /// The app is closing: a request started now would be cut off.
  closing: bool,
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
  /// Queue `edit`.
  fn push(&mut self, key: PageKey, workspace: Uuid, edit: PageEdit) {
    // Another login cannot send these any more.
    self.pages.retain(|(login, ..), _| *login == key.0);
    let page = self.pages.entry(key).or_default();
    page.workspace = workspace;
    append(&mut page.waiting, edit);
  }

  /// Returns `true` when the caller has to start sending.
  fn start(&mut self, key: &PageKey) -> bool {
    !self.closing
      && self
        .pages
        .get_mut(key)
        .is_some_and(|page| !std::mem::replace(&mut page.sending, true))
  }

  /// The pages of `login` with edits, and their workspaces.
  fn of(&self, login: Option<u64>) -> Vec<(PageKey, Uuid)> {
    let own = self.pages.iter().filter(|((l, ..), _)| *l == login);
    own
      .map(|(key, page)| (key.clone(), page.workspace))
      .collect()
  }

  /// Every edit the server has not confirmed. What was on its way may have
  /// arrived; sending it again changes nothing.
  fn unsent(&self) -> Vec<UnsentPage> {
    self
      .pages
      .iter()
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

  /// Keep `edits` that could not be sent until sending starts again.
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
  /// Store and send what still waits for a pause in typing when the app closes or
  /// goes to the background, and take over what an earlier run left.
  pub(crate) fn keep_edits_across_restart(
    &self,
    bridge: Rc<MicaDocumentBridge>,
    doc_sync: DocSyncController,
  ) {
    let take_over: Rc<dyn Fn()> = {
      let (h, ds) = (self.clone(), doc_sync.clone());
      Rc::new(move || {
        ds.replay_left();
        h.send_left_behind();
        h.send_left_updates(&ds, &h.active_origin.get_untracked());
      })
    };
    {
      let (h, ds) = (self.clone(), doc_sync.clone());
      doc_sync.set_on_unconfirmed(Rc::new(move |origin| {
        if h.is_cloud_signed_in.get_untracked() {
          h.retry_page_edits();
          h.send_left_updates(&ds, &origin);
        }
      }));
    }
    #[cfg(target_arch = "wasm32")]
    let look_around = self.typing.watch_other_tabs(take_over.clone());
    #[cfg(not(target_arch = "wasm32"))]
    let look_around = || ();

    // A phone may drop a page in the background without telling it.
    {
      let (br, ds) = (bridge.clone(), doc_sync.clone());
      effect(move || {
        let active = lifecycle() == Lifecycle::Active;
        untracked(|| {
          if active {
            look_around();
          } else {
            br.flush_pending_persist();
            ds.flush_now();
          }
        });
      });
    }

    let h = self.clone();
    on_app_quit(move || {
      h.page_edits.borrow_mut().closing = true;
      bridge.flush_pending_persist();
      // Hands over what was written on a page that never finished syncing.
      doc_sync.shut_down();
      // Seals the encrypted pages' edits into their cached copies.
      h.lock_other_accounts(None);
      async {}
    });

    let h = self.clone();
    effect(move || {
      // Unlocking a workspace makes its entries readable.
      h.e2ee_state.unlock_rev.get();
      if !h.is_cloud_signed_in.get() || !is_cloud_origin(&h.active_origin.get()) {
        return;
      }
      let take_over = take_over.clone();
      h.spawn_on_app(async move {
        // The sign-in is still filling in the session.
        timer(SEND_INTERVAL).await;
        take_over();
      });
    });
  }

  fn send_left_behind(&self) {
    let origin = self.active_origin.get_untracked();
    if !self.is_cloud_signed_in.get_untracked() || !is_cloud_origin(&origin) {
      return;
    }
    let server = super::canonicalize_cloud_url(&self.server_url.get_untracked());
    let server = (!server.is_empty())
      .then_some(server)
      .or_else(mica_client::web_runtime::web_origin);
    let left = self.typing.take_left_edits(&origin, |ws_id, blocks| {
      crate::image_blocks::build_blocks_image_urls(blocks, ws_id, server.as_deref())
    });
    for (entries, page) in left {
      for edit in page.edits {
        self.save_page_edit(
          self.toast,
          origin.clone(),
          page.workspace,
          page.document,
          edit,
        );
      }
      // The queue has written them down again.
      self.typing.forget(&entries);
    }
  }

  /// Updates only merge into the document they were made in: sync each page they
  /// are for in the background, unless it is the open one, which sends its own.
  fn send_left_updates(&self, open: &DocSyncController, origin: &str) {
    const GIVE_UP_AFTER: usize = 2000;
    if !self.is_cloud_signed_in.get_untracked() || !is_cloud_origin(origin) {
      return;
    }
    let login = self.active_auth_epoch.get_untracked();
    for page in self.typing.pages_with_left_updates(origin) {
      let is_open = {
        let (open, page) = (open.clone(), page.clone());
        move || open.is_active_for(&page.origin, page.workspace, page.document)
      };
      if is_open() || !self.sending_left.borrow_mut().insert(page.clone()) {
        continue;
      }
      let h = self.clone();
      self.spawn_on_app(async move {
        let stop = || {
          is_open()
            || !h.is_cloud_signed_in.get_untracked()
            || h.active_auth_epoch.get_untracked() != login
        };
        // The page that was left may be the next one opened.
        if stop() {
          h.sending_left.borrow_mut().remove(&page);
          return;
        }
        let sync = h.app_owner.run(|| {
          DocSyncController::new(
            h.vault.clone(),
            MicaDocumentBridge::from_markdown(""),
            h.docs_store.clone(),
            h.cloud_connector.clone(),
            signal(String::new()),
            signal(mica_sync::SyncPhase::Offline),
            signal(Vec::new()),
            signal(String::new()),
            signal(false),
            signal(None),
          )
          .with_e2ee_state(h.e2ee_state.clone())
          .with_typing_log(h.typing.clone())
        });
        sync.open_cloud_doc(
          h.server_url.get_untracked(),
          page.origin.clone(),
          page.workspace,
          page.document,
          String::new(),
        );
        // Reconnects on its own; a page that is gone never gets there.
        for _ in 0..GIVE_UP_AFTER {
          timer(SEND_INTERVAL).await;
          // It may have been open again meanwhile.
          sync.replay_known();
          if !h.typing.has_left_updates_of(&page.origin, page.document) || stop() {
            break;
          }
        }
        sync.close();
        h.sending_left.borrow_mut().remove(&page);
      });
    }
  }

  fn keep_unsent(&self) {
    self.typing.keep_edits(self.page_edits.borrow().unsent());
  }

  /// Save an edit to a cloud page that is not live in the main editor. `false`
  /// when nobody is signed in to send it.
  pub(crate) fn save_page_edit(
    &self,
    toast: crate::toast::ToastHost,
    origin: String,
    ws_id: Uuid,
    doc_id: Uuid,
    edit: PageEdit,
  ) -> bool {
    if edit.before == edit.after || !is_cloud_origin(&origin) || ws_id.is_nil() {
      return true;
    }
    if !self.is_cloud_signed_in.get_untracked() {
      toast.show(t!("云端登录已过期，修改没有保存到云端，请重新登录"));
      return false;
    }
    let login = self.active_auth_epoch.get_untracked();
    let key = (login, origin.clone(), doc_id);
    self.page_edits.borrow_mut().push(key.clone(), ws_id, edit);
    self.keep_unsent();
    self.send_page_edits(toast, key, ws_id);
    true
  }

  /// Whether the server has every edit to the pages of `ws_id`. Waits for it: an action
  /// that has the server copy a page would miss the last keystrokes.
  pub(super) async fn server_catches_up(&self, origin: &str, ws_id: Uuid) -> bool {
    const STEPS: usize = 40;
    // A page that is gone never catches up.
    let listed = |doc_id| {
      let tree = self.tree.borrow();
      tree
        .all_live_rows()
        .iter()
        .any(|row| row.object_id == doc_id)
    };
    let behind = || {
      let login = self.active_auth_epoch.get_untracked();
      let left = self.typing.pages_with_left_updates(origin);
      self.doc_sync.pending_edits() > 0
        || left
          .iter()
          .any(|page| page.workspace == ws_id && listed(page.document))
        || self
          .page_edits
          .borrow()
          .of(login)
          .iter()
          .any(|((.., doc_id), ws)| *ws == ws_id && listed(*doc_id))
    };
    for _ in 0..STEPS {
      if !behind() {
        return true;
      }
      timer(SEND_INTERVAL).await;
    }
    !behind()
  }

  /// Send again what could not be sent.
  fn retry_page_edits(&self) {
    let waiting = self
      .page_edits
      .borrow()
      .of(self.active_auth_epoch.get_untracked());
    for (key, ws_id) in waiting {
      self.send_page_edits(self.toast, key, ws_id);
    }
  }

  fn send_page_edits(&self, toast: crate::toast::ToastHost, key: PageKey, ws_id: Uuid) {
    if !self.page_edits.borrow_mut().start(&key) {
      return;
    }
    let (login, origin, doc_id) = key.clone();
    let server = self.server_url.get_untracked();
    let mut conn = self.cloud_connector.borrow().clone();
    let h = self.clone();
    self.spawn_on_app(async move {
      loop {
        let edits = h.page_edits.borrow_mut().take(&key);
        h.keep_unsent();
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
          toast.show(tf!(
            "修改还没有保存到云端，稍后会自动重试：{err}",
            "This change is not saved to the cloud yet. It will be retried automatically: {err}"
          ));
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
    queue.push(key.clone(), Uuid::nil(), edit("a", "ab"));
    assert!(queue.start(&key));
    let first = queue.take(&key).unwrap();
    queue.push(key.clone(), Uuid::nil(), edit("ab", "abc"));
    assert!(!queue.start(&key), "already sending");
    queue.push(key.clone(), Uuid::nil(), edit("abc", "abcd"));

    queue.put_back(&key, first);
    queue.push(key.clone(), Uuid::nil(), edit("other", "x"));
    assert_eq!(queue.of(Some(1)), [(key.clone(), Uuid::nil())]);
    assert!(queue.start(&key), "retry starts");
    assert_eq!(
      queue.take(&key).unwrap(),
      vec![edit("a", "abcd"), edit("other", "x")]
    );
    assert!(queue.take(&key).is_none());

    // Someone else signed in: the first account's leftovers are gone.
    queue.push(key.clone(), Uuid::nil(), edit("a", "b"));
    let other = (Some(2), "o".to_string(), Uuid::nil());
    queue.push(other.clone(), Uuid::nil(), edit("a", "b"));
    assert!(queue.start(&other));
    assert!(queue.take(&key).is_none());
  }

  #[test]
  fn everything_unconfirmed_is_kept() {
    let mut queue = PageEditQueue::default();
    let page = |doc| (Some(1), "a".to_string(), Uuid::from_u128(doc));
    queue.push(page(1), Uuid::nil(), edit("x", "xy"));
    queue.take(&page(1)).unwrap();
    queue.push(page(1), Uuid::nil(), edit("xy", "xyz"));
    queue.push(page(3), Uuid::nil(), edit("x", "confirmed"));
    queue.take(&page(3)).unwrap();
    assert!(queue.take(&page(3)).is_none());
    queue.closing = true;
    queue.push(page(1), Uuid::nil(), edit("xyz", "xyz!"));
    assert!(!queue.start(&page(1)), "no new send");
    let unsent = queue.unsent();
    assert_eq!(unsent.len(), 1);
    assert_eq!(unsent[0].edits, vec![edit("x", "xyz!")]);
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
