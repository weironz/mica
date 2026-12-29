//! Version history of plaintext cloud pages. The server keeps it, so a checkpoint
//! is there after a reload and on every device; the web client has no local
//! store that could hold one (#223).

use crate::i18n::{t, tf};
use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Duration};

use mica_client::storage::VaultStore;
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::{
  app_modals::{AUTO_VERSION_LABEL, format_version_rows},
  cloud_sync::{CloudSessionHandles, is_cloud_origin, with_auto_refresh},
  editor_bridge::MicaDocumentBridge,
  right_sidebar::SnapshotEntry,
  version_history::VersionHistoryItem,
};

/// Marks the ids of versions the server holds among this device's own.
const CLOUD_ID_PREFIX: &str = "cloud:";
/// How long a checkpoint waits for the latest edits to reach the server.
const SYNC_WAIT_STEPS: usize = 50;
const SYNC_WAIT_STEP_MS: u64 = 100;

fn cloud_version_id(id: &str) -> Option<Uuid> {
  id.strip_prefix(CLOUD_ID_PREFIX)?.parse().ok()
}

/// The account, workspace and page a request was made for.
#[derive(Clone, PartialEq)]
struct Scope {
  auth_epoch: Option<u64>,
  origin: String,
  ws_id: Uuid,
  doc_id: Uuid,
}

#[derive(Clone)]
pub(crate) struct CloudVersions {
  pub(crate) cs: CloudSessionHandles,
  pub(crate) vault: Rc<VaultStore>,
  pub(crate) bridge: Rc<MicaDocumentBridge>,
  pub(crate) active_doc: Signal<Option<Uuid>>,
  pub(crate) selected_id: Signal<Option<String>>,
  pub(crate) current_md: Signal<String>,
  pub(crate) prev_md: Signal<Option<String>>,
  pub(crate) loading: Signal<bool>,
  pub(crate) preview_loading: Signal<bool>,
  pub(crate) error: Signal<Option<String>>,
  pub(crate) id_map: Rc<RefCell<Vec<String>>>,
  pub(crate) count: Signal<usize>,
  pub(crate) snapshots: Signal<Vec<SnapshotEntry>>,
  pub(crate) items: Signal<Vec<VersionHistoryItem>>,
  /// Markdown by version id; a version never changes.
  pub(crate) cache: Rc<RefCell<HashMap<String, String>>>,
}

impl CloudVersions {
  /// `None` unless the open page keeps its history on the server.
  fn scope(&self) -> Option<Scope> {
    let origin = self.cs.active_origin.get_untracked();
    let ws_id = self.cs.active_workspace_id.get_untracked();
    if !is_cloud_origin(&origin)
      || !self.cs.is_cloud_signed_in.get_untracked()
      || ws_id.is_nil()
      || self.cs.is_workspace_e2ee(ws_id)
    {
      return None;
    }
    Some(Scope {
      auth_epoch: self.cs.active_auth_epoch.get_untracked(),
      origin,
      ws_id,
      doc_id: self.active_doc.get_untracked()?,
    })
  }

  pub(crate) fn applies(&self) -> bool {
    self.scope().is_some()
  }

  fn is_current(&self, scope: &Scope) -> bool {
    self.scope().as_ref() == Some(scope)
  }

  /// Load the timeline, and preview its newest version when `select_first`.
  pub(crate) fn refresh(&self, select_first: bool) {
    let Some(scope) = self.scope() else {
      return;
    };
    self.error.set(None);
    self.loading.set(true);
    if select_first {
      self.selected_id.set(None);
      self.preview_loading.set(false);
      self.current_md.set(String::new());
      self.prev_md.set(None);
    }
    let mut conn = self.cs.cloud_connector.borrow().clone();
    let this = self.clone();
    self.cs.spawn_on_app(async move {
      let (ws, doc) = (scope.ws_id, scope.doc_id);
      let res = with_auto_refresh(
        &mut conn,
        move |c| async move { c.list_versions(ws, doc).await },
      )
      .await;
      if !this.is_current(&scope) {
        return;
      }
      this.loading.set(false);
      // Checkpoints this device made before they went to the server stay listed.
      let mut rows: Vec<_> = this
        .vault
        .list_versions(&scope.origin, doc)
        .into_iter()
        .filter(|(_, label, _)| label != AUTO_VERSION_LABEL)
        .collect();
      match res {
        Ok((versions, _)) => rows.extend(versions.into_iter().map(|v| {
          (
            format!("{CLOUD_ID_PREFIX}{}", v.id),
            v.label.unwrap_or_else(|| AUTO_VERSION_LABEL.to_string()),
            v.created_at.timestamp_millis(),
          )
        })),
        Err(err) => {
          this.bridge.set_status_flash(tf!(
            "读取版本历史失败：{err}",
            "Could not load the version history: {err}"
          ));
        }
      }
      rows.sort_by_key(|(_, _, at)| std::cmp::Reverse(*at));
      let (snapshots, ids, items) = format_version_rows(rows);
      this.count.set(snapshots.len());
      this.snapshots.set(snapshots);
      this.items.set(items);
      let first = ids.first().cloned();
      *this.id_map.borrow_mut() = ids;
      if let Some(first) = first.filter(|_| select_first) {
        this.select(first);
      }
    });
  }

  /// Preview `id` against the version before it.
  pub(crate) fn select(&self, id: String) {
    let Some(scope) = self.scope() else {
      return;
    };
    let previous = {
      let ids = self.id_map.borrow();
      let at = ids.iter().position(|x| *x == id);
      at.and_then(|at| ids.get(at + 1).cloned())
    };
    self.selected_id.set(Some(id.clone()));
    self.error.set(None);
    self.preview_loading.set(true);
    let this = self.clone();
    self.cs.spawn_on_app(async move {
      let current = this.markdown(&scope, &id).await;
      let previous = match &previous {
        Some(previous) => this.markdown(&scope, previous).await.ok(),
        None => None,
      };
      // Another version, or another page, was picked meanwhile.
      if !this.is_current(&scope) || this.selected_id.get_untracked().as_ref() != Some(&id) {
        return;
      }
      match current {
        Ok(md) => {
          this.prev_md.set(previous);
          this.current_md.set(md);
        }
        Err(err) => this.error.set(Some(err)),
      }
      this.preview_loading.set(false);
    });
  }

  async fn markdown(&self, scope: &Scope, id: &str) -> Result<String, String> {
    if let Some(md) = self.cache.borrow().get(id) {
      return Ok(md.clone());
    }
    let (ws, doc) = (scope.ws_id, scope.doc_id);
    let Some(version) = cloud_version_id(id) else {
      return self.vault.load_version_markdown(&scope.origin, doc, id);
    };
    let mut conn = self.cs.cloud_connector.borrow().clone();
    let (md, _) = with_auto_refresh(&mut conn, move |c| async move {
      c.fetch_version_markdown(ws, doc, version).await
    })
    .await?;
    self.cache.borrow_mut().insert(id.to_owned(), md.clone());
    Ok(md)
  }

  pub(crate) fn create(&self, label: String) {
    let Some(scope) = self.scope() else {
      return;
    };
    let mut conn = self.cs.cloud_connector.borrow().clone();
    let this = self.clone();
    self.cs.spawn_on_app(async move {
      // The server pins what it holds, so the last keystrokes go first.
      for _ in 0..SYNC_WAIT_STEPS {
        if !this.is_current(&scope) || this.cs.doc_sync.pending_edits() == 0 {
          break;
        }
        timer(Duration::from_millis(SYNC_WAIT_STEP_MS)).await;
      }
      let res = if this.is_current(&scope) && this.cs.doc_sync.pending_edits() > 0 {
        Err(t!("当前页还有改动没同步到服务器").to_string())
      } else {
        let (ws, doc, name) = (scope.ws_id, scope.doc_id, label.clone());
        with_auto_refresh(&mut conn, move |c| {
          let name = name.clone();
          async move { c.create_version(ws, doc, &name).await }
        })
        .await
        .map(drop)
      };
      let saved = match res {
        Ok(()) => t!("已保存检查点"),
        // Offline, a desktop still has its own store; a browser has none.
        Err(_)
          if cfg!(not(target_arch = "wasm32"))
            && this
              .vault
              .create_version_snapshot(&scope.origin, scope.doc_id, Some(label.as_str()))
              .is_ok() =>
        {
          t!("没能存到服务器，检查点已存在本机")
        }
        Err(err) => {
          this.cs.toast.show(tf!(
            "检查点没有保存：{err}",
            "The checkpoint was not saved: {err}"
          ));
          return;
        }
      };
      if this.is_current(&scope) {
        this.bridge.set_status_flash(saved);
        this.refresh(true);
      }
    });
  }

  /// Restore a version the server holds. `false` for one kept on this device.
  pub(crate) fn restore(&self, id: &str) -> bool {
    let (Some(scope), Some(version)) = (self.scope(), cloud_version_id(id)) else {
      return false;
    };
    let mut conn = self.cs.cloud_connector.borrow().clone();
    let this = self.clone();
    self.cs.spawn_on_app(async move {
      let (ws, doc) = (scope.ws_id, scope.doc_id);
      let res = with_auto_refresh(&mut conn, move |c| async move {
        c.restore_version(ws, doc, version).await
      })
      .await;
      if let Err(err) = res {
        this
          .cs
          .toast
          .show(tf!("恢复失败：{err}", "Could not restore: {err}"));
      } else if this.is_current(&scope) {
        // The restored text arrives over the page's live connection.
        this.bridge.set_status_flash(t!("已恢复历史版本"));
        this.refresh(false);
      }
    });
    true
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn only_marked_ids_go_to_the_server() {
    let id = Uuid::from_u128(7);
    assert_eq!(cloud_version_id(&format!("cloud:{id}")), Some(id));
    assert_eq!(cloud_version_id(&id.to_string()), None);
    assert_eq!(cloud_version_id("cloud:x"), None);
  }
}
