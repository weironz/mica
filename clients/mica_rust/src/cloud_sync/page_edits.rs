//! Sends edits made on a Markdown copy of a cloud page (split pane, popout
//! window) to the page itself: one request at a time per page, in order.

use crate::i18n::{t, tf};
use std::{collections::HashMap, time::Duration};

use mica_client::page_edit::PageEdit;
use nsh_core::prelude::*;
use uuid::Uuid;

use super::{CloudSessionHandles, is_cloud_origin, is_session_expired_error, with_auto_refresh};

/// Pause between two sends, so typing does not cost a request per key.
const SEND_INTERVAL: Duration = Duration::from_millis(300);

/// `(login, cache origin, document)`: edits never cross over to another account.
type PageKey = (Option<u64>, String, Uuid);

/// Edits not yet confirmed by the server.
#[derive(Default)]
pub(crate) struct PageEditQueue {
  pages: HashMap<PageKey, PageEdits>,
}

#[derive(Default)]
struct PageEdits {
  workspace: Uuid,
  waiting: Vec<PageEdit>,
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
    !std::mem::replace(&mut page.sending, true)
  }

  /// Whether the server still lacks edits to this page.
  pub(crate) fn has_edits(&self, login: Option<u64>, origin: &str, doc_id: Uuid) -> bool {
    self.pages.contains_key(&(login, origin.to_owned(), doc_id))
  }

  /// Everything waiting, or `None` once there is nothing left to send.
  fn take(&mut self, key: &PageKey) -> Option<Vec<PageEdit>> {
    let page = self.pages.get_mut(key)?;
    if page.waiting.is_empty() {
      self.pages.remove(key);
      return None;
    }
    Some(std::mem::take(&mut page.waiting))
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
    if !self.page_edits.borrow_mut().push(key.clone(), ws_id, edit) {
      return;
    }
    let server = self.server_url.get_untracked();
    let mut conn = self.cloud_connector.borrow().clone();
    let h = self.clone();
    self.spawn_on_app(async move {
      loop {
        let Some(edits) = h.page_edits.borrow_mut().take(&key) else {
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
