//! Cloud view CRUD (rename, create page/folder, clone, create workspace) and
//! bulk Markdown/ZIP/Folder import orchestration for [`CloudSessionHandles`].

use crate::i18n::{t, tf};
use std::collections::HashMap;

use mica_api_types::View;
use mica_client::PageTreeModel;
use uuid::Uuid;

use crate::{WorkspaceEntry, net::CloudConnector};

use super::outage::Outage;
use super::{
  CloudSessionHandles, ViewOpGuard, cache_workspace_writers, is_cloud_origin, is_page_view,
  is_session_expired_error, too_many_requests, with_auto_refresh,
};

/// Why the server did not do what was asked, in words the user can act on.
fn failure_reason(err: &str) -> String {
  if let Some(busy) = too_many_requests(err) {
    return busy;
  }
  match CloudConnector::error_http_status(err) {
    Some(403) => t!("没有编辑权限").to_string(),
    Some(code) => tf!("服务器返回错误 {code}", "The server returned error {code}"),
    None => t!("没有收到服务器的回应，请检查网络后重试").to_string(),
  }
}

impl CloudSessionHandles {
  pub(crate) fn rename_cloud_view(
    &self,
    origin: &str,
    ws_id: Uuid,
    view_id: Uuid,
    next_name: String,
  ) {
    if !is_cloud_origin(origin) || !self.is_cloud_signed_in.get_untracked() || ws_id.is_nil() {
      self
        .pending_view_ops
        .borrow_mut()
        .clear_pending_title(view_id);
      return;
    }
    self
      .pending_view_ops
      .borrow_mut()
      .set_pending_title(view_id, next_name.clone());
    let rename_req = next_name.clone();
    let ops_done = self.pending_view_ops.clone();
    let e2ee_meta_opt = if self.is_workspace_e2ee(ws_id) {
      let cur_icon = self.tree.borrow().get(view_id).and_then(|v| v.icon.clone());
      self
        .e2ee_state
        .key_manager
        .encrypt_view_meta(origin, ws_id, view_id, &rename_req, cur_icon)
        .ok()
    } else {
      None
    };
    let is_e2ee = self.is_workspace_e2ee(ws_id);
    self.spawn_cloud_op_with_done(
      "云端重命名",
      move |c| {
        let rename_req = rename_req.clone();
        let e2ee_meta_opt = e2ee_meta_opt.clone();
        async move {
          if is_e2ee {
            let meta =
              e2ee_meta_opt.ok_or_else(|| t!("加密工作区已锁定，无法加密视图标题").to_string())?;
            c.update_e2ee_view(ws_id, view_id, &meta).await.map(|_| ())
          } else {
            c.update_view(ws_id, view_id, &rename_req, None)
              .await
              .map(|_| ())
          }
        }
      },
      Some(Box::new(move |_ok| {
        ops_done
          .borrow_mut()
          .clear_pending_title_if_matches(view_id, &next_name);
      })),
    );
  }

  /// Reload `tree` from `vault` after a local `reorder_views`, decrypting
  /// `encrypted_meta` in memory for `e2ee_v1` workspaces, preserving every
  /// currently expanded folder and ensuring `reveal_id`'s ancestors (and
  /// optionally `reveal_id` itself, for folders) are expanded.
  pub(crate) fn reload_tree_preserving_expanded_for(
    &self,
    origin: &str,
    ws_id: Uuid,
    reveal_id: Uuid,
    expand_self: bool,
  ) {
    let expanded: Vec<Uuid> = self
      .tree
      .borrow()
      .all_live_rows()
      .into_iter()
      .filter(|r| r.is_folder && r.expanded)
      .map(|r| r.view_id)
      .collect();
    let views = self.load_workspace_views(origin, ws_id);
    let mut next_tree = PageTreeModel::new(views);
    for id in expanded {
      next_tree.set_expanded(id, true);
    }
    next_tree.reveal(reveal_id);
    if expand_self {
      next_tree.set_expanded(reveal_id, true);
    }
    *self.tree.borrow_mut() = next_tree;
  }

  /// Tell the user that something they asked for did not happen. The full error
  /// goes to `cloud_status`, which only the account settings show; the editor's
  /// own flash needs an open page, so the reason is a window-level toast.
  fn report_failure(&self, action: &str, reason: &str, err: &str) {
    self
      .cloud_status
      .set(tf!("{action}失败：{err}", "{action} failed: {err}"));
    self
      .toast
      .show(tf!("{action}失败：{reason}", "{action} failed: {reason}"));
  }

  /// Create a cloud page via `POST /api/workspaces/{ws}/documents` so its `id`
  /// and `object_id` match the server authoritatively. When `after_view_id` is
  /// `Some`, places the newly created page immediately after that sibling via
  /// `POST /api/workspaces/{ws}/views/reorder` inside a `ViewOpGuard` so
  /// intermediate WS broadcasts cannot jump the tree order.
  #[allow(clippy::too_many_arguments)]
  pub(crate) fn create_cloud_page(
    &self,
    origin: String,
    ws_id: Uuid,
    parent: Option<Uuid>,
    after_view_id: Option<Uuid>,
    name: String,
    markdown: String,
    in_new_tab: bool,
  ) {
    let srv_url = self.server_url.get_untracked();
    let mut conn = self.cloud_connector.borrow().clone();
    let auth_epoch = self.active_auth_epoch.get_untracked();
    let h = self.clone();
    let is_blank = markdown.is_empty();
    let name_req = name.clone();
    let md_req = markdown.clone();
    let is_e2ee = self.is_workspace_e2ee(ws_id);
    let e2ee_create_meta = if is_e2ee {
      let vid = Uuid::new_v4();
      match self
        .e2ee_state
        .key_manager
        .encrypt_view_meta(&origin, ws_id, vid, &name_req, None)
      {
        Ok(meta) => Some((vid, meta)),
        Err(err) => {
          self.report_failure(
            t!("新建页面"),
            t!("请先解锁这个加密工作区"),
            &err.to_string(),
          );
          return;
        }
      }
    } else {
      None
    };
    let pending = self.toast.pending(t!("正在新建页面…"));
    let guard = ViewOpGuard::enter(self.clone());
    self.spawn_on_app(async move {
      let _guard = guard;
      let res = async {
        let name_c = name_req.clone();
        let (mut view, _) = if let Some((vid, enc_meta)) = e2ee_create_meta.clone() {
          with_auto_refresh(&mut conn, move |c| {
            let meta = enc_meta.clone();
            async move { c.create_e2ee_document(ws_id, vid, parent, &meta).await }
          })
          .await?
        } else {
          with_auto_refresh(&mut conn, move |c| {
            let n = name_c.clone();
            async move { c.create_document(ws_id, &n, parent, None).await }
          })
          .await?
        };
        if view.workspace_id.is_nil() {
          view.workspace_id = ws_id;
        }
        if is_e2ee {
          if let Some((_, ref enc_meta)) = e2ee_create_meta
            && view.encrypted_meta.is_none()
          {
            view.encrypted_meta = Some(enc_meta.clone());
          }
          view.name = name_req.clone();
        } else if !md_req.trim().is_empty() {
          let obj_id = view.object_id;
          let md_c = md_req.clone();
          with_auto_refresh(&mut conn, move |c| {
            let m = md_c.clone();
            async move { c.save_document_markdown(ws_id, obj_id, &m).await }
          })
          .await?;
        }
        Ok::<_, String>(view)
      }
      .await;
      drop(pending);
      if h.active_auth_epoch.get_untracked() != auth_epoch
        || h.active_origin.get_untracked() != origin
        || h.active_workspace_id.get_untracked() != ws_id
      {
        return;
      }
      match res {
        Ok(view) => {
          let view_id = view.id;
          let doc_id = view.object_id;
          let title = view.name.clone();
          h.save_single_view(&origin, ws_id, &view);
          {
            let mut t = h.tree.borrow_mut();
            t.upsert_view(view);
            t.reveal(view_id);
          }
          let reorder_ids = after_view_id.and_then(|anchor_id| {
            let rows = h.tree.borrow().all_live_rows();
            crate::tree_dnd::ordered_siblings_placing_after(&rows, parent, anchor_id, view_id)
          });
          if let Some(ref ordered) = reorder_ids
            && h.vault.reorder_views(&origin, parent, ordered).is_ok()
          {
            h.reload_tree_preserving_expanded_for(&origin, ws_id, view_id, false);
          }
          h.root_focused.set(false);
          h.focused_nav_id.set(Some(view_id));
          h.docs_store.borrow_mut().insert(doc_id, markdown);
          (h.sync_tree_snapshots)();
          (h.open_doc_internal)(doc_id, title, true, in_new_tab);
          if is_blank {
            h.focus_title_rev
              .set(h.focus_title_rev.get_untracked().wrapping_add(1));
          }

          if let Some(ordered) = reorder_ids {
            let ord_req = ordered.clone();
            let reorder_res = with_auto_refresh(&mut conn, move |c| {
              let ids = ord_req.clone();
              async move { c.reorder_views(ws_id, parent, &ids).await }
            })
            .await;
            if h.active_auth_epoch.get_untracked() != auth_epoch
              || h.active_origin.get_untracked() != origin
            {
              return;
            }
            match reorder_res {
              Ok(_) => {}
              Err(err) => {
                if is_session_expired_error(&err) {
                  h.mark_cloud_session_expired(&srv_url, false);
                } else {
                  let msg = tf!(
                    "云端新建页面定位排序失败：{err}",
                    "The page was created, but could not be moved into place: {err}"
                  );
                  h.cloud_status.set(msg.clone());
                  h.bridge.set_status_flash(msg);
                  h.pending_view_ops
                    .borrow_mut()
                    .mark_deferred_refresh(srv_url, origin, ws_id);
                }
              }
            }
          }
        }
        Err(err) => {
          if is_session_expired_error(&err) {
            h.mark_cloud_session_expired(&srv_url, false);
          } else {
            h.report_failure(t!("新建页面"), &failure_reason(&err), &err);
          }
        }
      }
    });
  }

  /// Create a cloud folder via `POST /api/workspaces/{ws}/folders`, optionally
  /// placing it directly after `after_view_id` via `POST /views/reorder`.
  pub(crate) fn create_cloud_folder(
    &self,
    origin: String,
    ws_id: Uuid,
    parent: Option<Uuid>,
    after_view_id: Option<Uuid>,
    name: String,
  ) {
    let srv_url = self.server_url.get_untracked();
    let mut conn = self.cloud_connector.borrow().clone();
    let auth_epoch = self.active_auth_epoch.get_untracked();
    let h = self.clone();
    let is_e2ee = self.is_workspace_e2ee(ws_id);
    let e2ee_create_meta = if is_e2ee {
      let vid = Uuid::new_v4();
      match self
        .e2ee_state
        .key_manager
        .encrypt_view_meta(&origin, ws_id, vid, &name, None)
      {
        Ok(meta) => Some((vid, meta)),
        Err(err) => {
          self.report_failure(
            t!("新建文件夹"),
            t!("请先解锁这个加密工作区"),
            &err.to_string(),
          );
          return;
        }
      }
    } else {
      None
    };
    let pending = self.toast.pending(t!("正在新建文件夹…"));
    let guard = ViewOpGuard::enter(self.clone());
    self.spawn_on_app(async move {
      let _guard = guard;
      let res = async {
        let name_c = name.clone();
        let (mut view, _) = if let Some((vid, enc_meta)) = e2ee_create_meta.clone() {
          with_auto_refresh(&mut conn, move |c| {
            let meta = enc_meta.clone();
            async move { c.create_e2ee_folder(ws_id, vid, parent, &meta).await }
          })
          .await?
        } else {
          with_auto_refresh(&mut conn, move |c| {
            let n = name_c.clone();
            async move { c.create_folder(ws_id, &n, parent, None).await }
          })
          .await?
        };
        if view.workspace_id.is_nil() {
          view.workspace_id = ws_id;
        }
        if is_e2ee {
          if let Some((_, ref enc_meta)) = e2ee_create_meta
            && view.encrypted_meta.is_none()
          {
            view.encrypted_meta = Some(enc_meta.clone());
          }
          view.name = name.clone();
        }
        Ok::<_, String>(view)
      }
      .await;
      drop(pending);
      if h.active_auth_epoch.get_untracked() != auth_epoch
        || h.active_origin.get_untracked() != origin
        || h.active_workspace_id.get_untracked() != ws_id
      {
        return;
      }
      match res {
        Ok(view) => {
          let fid = view.id;
          h.save_single_view(&origin, ws_id, &view);
          {
            let mut t = h.tree.borrow_mut();
            t.upsert_view(view);
            t.set_expanded(fid, true);
            t.reveal(fid);
          }
          let reorder_ids = after_view_id.and_then(|anchor_id| {
            let rows = h.tree.borrow().all_live_rows();
            crate::tree_dnd::ordered_siblings_placing_after(&rows, parent, anchor_id, fid)
          });
          if let Some(ref ordered) = reorder_ids
            && h.vault.reorder_views(&origin, parent, ordered).is_ok()
          {
            h.reload_tree_preserving_expanded_for(&origin, ws_id, fid, true);
          }
          h.root_focused.set(false);
          h.focused_nav_id.set(Some(fid));
          (h.sync_tree_snapshots)();
          h.sidebar_inline_rename.set(Some(fid));

          if let Some(ordered) = reorder_ids {
            let ord_req = ordered.clone();
            let reorder_res = with_auto_refresh(&mut conn, move |c| {
              let ids = ord_req.clone();
              async move { c.reorder_views(ws_id, parent, &ids).await }
            })
            .await;
            if h.active_auth_epoch.get_untracked() != auth_epoch
              || h.active_origin.get_untracked() != origin
            {
              return;
            }
            match reorder_res {
              Ok(_) => {}
              Err(err) => {
                if is_session_expired_error(&err) {
                  h.mark_cloud_session_expired(&srv_url, false);
                } else {
                  let msg = tf!(
                    "云端新建文件夹定位排序失败：{err}",
                    "The folder was created, but could not be moved into place: {err}"
                  );
                  h.cloud_status.set(msg.clone());
                  h.bridge.set_status_flash(msg);
                  h.pending_view_ops
                    .borrow_mut()
                    .mark_deferred_refresh(srv_url, origin, ws_id);
                }
              }
            }
          }
        }
        Err(err) => {
          if is_session_expired_error(&err) {
            h.mark_cloud_session_expired(&srv_url, false);
          } else {
            h.report_failure(t!("新建文件夹"), &failure_reason(&err), &err);
          }
        }
      }
    });
  }

  /// Duplicate a cloud view (page or folder subtree) via
  /// `POST /api/workspaces/{ws}/views/{view}/clone` and refresh the live tree
  /// from the server so the newly created copy is persisted and revealed.
  pub(crate) fn clone_cloud_view(
    &self,
    origin: String,
    ws_id: Uuid,
    view_id: Uuid,
    desired_name: String,
  ) {
    if !is_cloud_origin(&origin) || !self.is_cloud_signed_in.get_untracked() || ws_id.is_nil() {
      return;
    }
    let srv_url = self.server_url.get_untracked();
    let mut conn = self.cloud_connector.borrow().clone();
    let auth_epoch = self.active_auth_epoch.get_untracked();
    let h = self.clone();
    let guard = ViewOpGuard::enter(self.clone());
    self.spawn_on_app(async move {
      let _guard = guard;
      let res = async {
        if !h.server_catches_up(&origin, ws_id).await {
          return Err(t!("还有改动没同步到服务器").to_string());
        }
        let name_c = desired_name.clone();
        let (report, _) = with_auto_refresh(&mut conn, move |c| {
          let n = name_c.clone();
          async move { c.clone_view(ws_id, view_id, None, Some(&n)).await }
        })
        .await?;
        let views_mark = h.pending_view_ops.borrow().mark();
        let (live_views, _) =
          with_auto_refresh(&mut conn, move |c| async move { c.list_views(ws_id).await }).await?;
        let trashed_views =
          with_auto_refresh(&mut conn, move |c| async move { c.list_trash(ws_id).await })
            .await
            .map(|(v, _)| v)
            .unwrap_or_default();
        Ok::<_, String>((report, live_views, trashed_views, views_mark))
      }
      .await;
      if h.active_auth_epoch.get_untracked() != auth_epoch
        || h.active_origin.get_untracked() != origin
        || h.active_workspace_id.get_untracked() != ws_id
      {
        return;
      }
      match res {
        Ok((report, live_views, trashed_views, views_mark)) => {
          if !report.new_name.is_empty() {
            h.bridge
              .set_status_flash(tf!("已创建副本：{}", "Duplicated: {}", report.new_name));
          }
          if h.pending_view_ops.borrow().others_since(views_mark) {
            // This list can miss a page or folder made here meanwhile. The refresh that
            // follows this operation brings the copy.
            h.pending_view_ops
              .borrow_mut()
              .mark_deferred_refresh(srv_url, origin, ws_id);
            return;
          }
          let mut merged = live_views;
          for mut t in trashed_views {
            t.is_deleted = true;
            if !merged.iter().any(|v| v.id == t.id) {
              merged.push(t);
            }
          }
          for v in &mut merged {
            if v.workspace_id.is_nil() {
              v.workspace_id = ws_id;
            }
          }
          h.save_workspace_views(&origin, ws_id, &merged);
          let merged = h.hydrate_views_for_workspace(&origin, ws_id, merged);
          let page_cnt = merged
            .iter()
            .filter(|v| is_page_view(v) && !v.is_deleted)
            .count();
          let mut all = h.workspaces.get_untracked();
          for w in &mut all {
            if w.id == ws_id {
              w.page_count = Some(page_cnt);
            }
          }
          h.workspaces.set(all);
          if let Some(new_id) = report.new_root_view_id {
            h.reload_tree_preserving_expanded_for(&origin, ws_id, new_id, false);
            h.root_focused.set(false);
            h.focused_nav_id.set(Some(new_id));
          } else {
            h.tree.borrow_mut().replace_views(merged);
          }
          (h.sync_tree_snapshots)();
        }
        Err(err) => {
          if is_session_expired_error(&err) {
            h.mark_cloud_session_expired(&srv_url, false);
          } else {
            let msg = tf!(
              "云端创建副本失败：{err}",
              "Could not duplicate the page: {err}"
            );
            h.cloud_status.set(msg.clone());
            h.bridge.set_status_flash(msg);
          }
        }
      }
    });
  }

  /// Create a cloud workspace via `POST /api/workspaces` and switch into it.
  pub(crate) fn create_cloud_workspace(&self, origin: String, name: String) {
    let mut conn = self.cloud_connector.borrow().clone();
    let h = self.clone();
    self.spawn_on_app(async move {
      let res = with_auto_refresh(&mut conn, move |c| {
        let n = name.clone();
        async move { c.create_workspace(&n).await }
      })
      .await;
      if h.active_origin.get_untracked() != origin {
        return;
      }
      match res {
        Ok((ws, _)) => {
          let _ = h.vault.save_workspace_name(&origin, ws.id, &ws.name);
          let entry = WorkspaceEntry {
            id: ws.id,
            name: ws.name.clone(),
            origin: origin.clone(),
            page_count: Some(0),
            can_write_documents: mica_api_types::role_can_write_documents(&ws.role),
          };
          let mut all = h.workspaces.get_untracked();
          all.push(entry);
          cache_workspace_writers(&h.vault, &origin, &all);
          h.workspaces.set(all);
          h.apply_workspace_views(
            origin.clone(),
            ws.id,
            ws.name.clone(),
            Vec::new(),
            None,
            false,
          );
          h.refresh_workspace(origin, ws.id, ws.name, None);
        }
        Err(err) => h.report_failure(t!("新建工作区"), &failure_reason(&err), &err),
      }
    });
  }

  /// Import a batch of parsed pages (and any nested folder paths) directly into
  /// the active cloud workspace via the server API, reporting live progress and
  /// honoring cooperative cancellation.
  pub(crate) fn import_cloud_pages(
    &self,
    origin: String,
    ws_id: Uuid,
    base_parent: Option<Uuid>,
    specs: Vec<crate::transfer::ImportedPageSpec>,
    progress: Option<(crate::import_progress::ImportProgressState, u64, String)>,
  ) {
    if specs.is_empty()
      || !is_cloud_origin(&origin)
      || !self.is_cloud_signed_in.get_untracked()
      || ws_id.is_nil()
    {
      if let Some((prog, gen_id, label)) = progress {
        prog.finish(gen_id, label, 0, 0, false, Some(self.app_owner));
      }
      return;
    }
    let total = specs.len();
    if let Some((ref prog, gen_id, ref label)) = progress {
      prog.start_importing(gen_id, label.clone(), total);
    }
    self.cloud_status.set(tf!(
      "正在导入 {total} 篇页面到云端…",
      "Importing {total} pages to the cloud…"
    ));
    let mut conn = self.cloud_connector.borrow().clone();
    let h = self.clone();
    self.spawn_on_app(async move {
      let is_e2ee = h.is_workspace_e2ee(ws_id);
      if is_e2ee && h.e2ee_state.is_workspace_locked(&origin, ws_id) {
        let msg = t!("加密工作区已锁定，请先解锁后再导入页面").to_string();
        h.cloud_status.set(msg.clone());
        h.bridge.set_status_flash(msg.clone());
        if let Some((prog, gen_id, label)) = progress {
          prog.fail(gen_id, label, msg);
        }
        return;
      }

      let mut folder_cache: HashMap<(Option<Uuid>, String), Uuid> = HashMap::new();
      let mut created_views: Vec<View> = Vec::new();
      let mut created_docs: Vec<(Uuid, String, String)> = Vec::new();
      // Content SHA-256 deduplication cache within one batch import:
      // plaintext -> permanent blob URL; E2EE -> `(file_id, E2eeFileBlockMeta)`.
      let mut uploaded_plain_by_sha: HashMap<String, String> = HashMap::new();
      let mut uploaded_e2ee_by_sha: HashMap<
        String,
        (Uuid, mica_api_types::e2ee::E2eeFileBlockMeta),
      > = HashMap::new();
      let mut failed_count = 0usize;
      let mut last_err: Option<String> = None;
      let mut cancelled = false;
      let mut processed = 0usize;

      let stopped = || {
        progress
          .as_ref()
          .is_some_and(|(prog, gen_id, _)| prog.is_cancelled(*gen_id))
          || h.active_origin.get_untracked() != origin
          || h.active_workspace_id.get_untracked() != ws_id
      };

      for spec in specs {
        if stopped() {
          cancelled = true;
          break;
        }
        let spec_title = spec.title.clone();
        let failed_before = failed_count;
        let waiting = || {
          if let Some((prog, gen_id, label)) = &progress {
            let note = t!("服务器暂时连不上，恢复后自动继续");
            prog.advance(*gen_id, label, processed, total, note, failed_before);
          }
        };
        let outage = Outage {
          stopped: &stopped,
          waiting: &waiting,
          gave_up: false.into(),
        };
        if let Some((ref prog, gen_id, ref label)) = progress {
          prog.advance(gen_id, label, processed, total, &spec_title, failed_count);
        }

        let mut parent = base_parent;
        let mut folder_ok = true;
        for seg in spec.folder_path {
          let seg_trim = seg.trim().to_string();
          if seg_trim.is_empty() {
            continue;
          }
          let key = (parent, seg_trim.clone());
          let fid = if let Some(&existing) = folder_cache.get(&key) {
            existing
          } else if is_e2ee {
            let new_fid = Uuid::new_v4();
            match h
              .e2ee_state
              .key_manager
              .encrypt_view_meta(&origin, ws_id, new_fid, &seg_trim, None)
            {
              Ok(enc_b64) => {
                let enc_c = enc_b64.clone();
                match outage
                  .create(&mut conn, ws_id, new_fid, move |c| {
                    let e = enc_c.clone();
                    async move { c.create_e2ee_folder(ws_id, new_fid, parent, &e).await }
                  })
                  .await
                {
                  Ok((mut fview, _)) => {
                    if fview.workspace_id.is_nil() {
                      fview.workspace_id = ws_id;
                    }
                    fview.name = seg_trim.clone();
                    let fid = fview.id;
                    created_views.push(fview);
                    folder_cache.insert(key, fid);
                    fid
                  }
                  Err(err) => {
                    failed_count += 1;
                    last_err = Some(err);
                    folder_ok = false;
                    break;
                  }
                }
              }
              Err(err) => {
                failed_count += 1;
                last_err = Some(err.to_string());
                folder_ok = false;
                break;
              }
            }
          } else {
            let seg_c = seg_trim.clone();
            let new_fid = Uuid::new_v4();
            match outage
              .create(&mut conn, ws_id, new_fid, move |c| {
                let s = seg_c.clone();
                async move { c.create_folder(ws_id, &s, parent, Some(new_fid)).await }
              })
              .await
            {
              Ok((mut fview, _)) => {
                if fview.workspace_id.is_nil() {
                  fview.workspace_id = ws_id;
                }
                let fid = fview.id;
                created_views.push(fview);
                folder_cache.insert(key, fid);
                fid
              }
              Err(err) => {
                failed_count += 1;
                last_err = Some(err);
                folder_ok = false;
                break;
              }
            }
          };
          parent = Some(fid);
        }

        if folder_ok {
          // 1. Auto-upload any local image attachments referenced by this page
          //    (plaintext blob URLs or E2EE `MCEF` ciphertext blobs).
          let mut plain_replacements: HashMap<String, String> = HashMap::new();
          let mut e2ee_asset_map: HashMap<String, (Uuid, mica_api_types::e2ee::E2eeFileBlockMeta)> =
            HashMap::new();
          for asset in &spec.assets {
            let sha = mica_client::net::sha256_hex(&asset.bytes);
            if is_e2ee {
              if let Some(hit) = uploaded_e2ee_by_sha.get(&sha) {
                e2ee_asset_map.insert(asset.raw_ref.clone(), hit.clone());
                continue;
              }
              let fid = Uuid::new_v4();
              if let Ok((mcef, meta)) = mica_client::E2eeKeyManager::encrypt_file_for_upload(
                ws_id,
                fid,
                &asset.bytes,
                &asset.file_name,
                &asset.mime_type,
              ) {
                let mcef_c = mcef.clone();
                let chunk_sz = meta.chunk_size;
                if outage
                  .ride_out(&mut conn, move |c| {
                    let b = mcef_c.clone();
                    async move { c.upload_encrypted_blob(ws_id, fid, &b, chunk_sz).await }
                  })
                  .await
                  .is_ok()
                {
                  crate::image_blocks::cas_put_blob_as(&fid.to_string(), &mcef);
                  uploaded_e2ee_by_sha.insert(sha, (fid, meta.clone()));
                  e2ee_asset_map.insert(asset.raw_ref.clone(), (fid, meta));
                }
              }
            } else {
              if let Some(url) = uploaded_plain_by_sha.get(&sha) {
                plain_replacements.insert(asset.raw_ref.clone(), url.clone());
                continue;
              }
              let fname = asset.file_name.clone();
              let mime = asset.mime_type.clone();
              let bytes_c = asset.bytes.clone();
              if let Ok((up, _)) = outage
                .ride_out(&mut conn, move |c| {
                  let f = fname.clone();
                  let m = mime.clone();
                  let b = bytes_c.clone();
                  async move { c.upload_image(ws_id, &f, &m, &b).await }
                })
                .await
              {
                let blob_url = mica_client::net::build_file_blob_url(
                  &origin,
                  ws_id,
                  &up.file_id,
                  Some(&asset.file_name),
                );
                uploaded_plain_by_sha.insert(sha, blob_url.clone());
                plain_replacements.insert(asset.raw_ref.clone(), blob_url);
              }
            }
          }

          let final_md = if is_e2ee {
            spec.markdown.clone()
          } else {
            crate::transfer::rewrite_markdown_image_refs(&spec.markdown, &plain_replacements)
          };

          let new_vid = spec.view_id;
          if is_e2ee {
            match h.e2ee_state.key_manager.encrypt_view_meta(
              &origin,
              ws_id,
              new_vid,
              &spec.title,
              None,
            ) {
              Ok(enc_b64) => {
                let enc_c = enc_b64.clone();
                match outage
                  .create(&mut conn, ws_id, new_vid, move |c| {
                    let e = enc_c.clone();
                    async move { c.create_e2ee_document(ws_id, new_vid, parent, &e).await }
                  })
                  .await
                {
                  Ok((mut pview, _)) => {
                    if pview.workspace_id.is_nil() {
                      pview.workspace_id = ws_id;
                    }
                    pview.name = spec.title.clone();
                    let obj_id = pview.object_id;
                    let doc = crate::transfer::build_e2ee_imported_doc(&final_md, &e2ee_asset_map);
                    let state_bytes = doc.encode_state();
                    let client_op_id = Uuid::new_v4();
                    let mut write_ok = true;
                    if !final_md.trim().is_empty() || !e2ee_asset_map.is_empty() {
                      match h.e2ee_state.key_manager.encrypt_doc_update_b64(
                        &origin,
                        ws_id,
                        obj_id,
                        client_op_id,
                        &state_bytes,
                      ) {
                        Ok((key_epoch, ct_b64)) => {
                          let req = mica_api_types::e2ee::E2eePushUpdateRequest {
                            key_epoch,
                            client_op_id,
                            ciphertext_b64: ct_b64,
                            added_file_ids: Some(mica_sync::e2ee::extract_doc_file_ids(&doc)),
                          };
                          if let Err(err) = outage
                            .ride_out(&mut conn, move |c| {
                              let r = req.clone();
                              async move { c.push_e2ee_document_update(ws_id, obj_id, &r).await }
                            })
                            .await
                          {
                            failed_count += 1;
                            last_err = Some(err);
                            write_ok = false;
                          }
                        }
                        Err(err) => {
                          failed_count += 1;
                          last_err = Some(err.to_string());
                          write_ok = false;
                        }
                      }
                    }
                    if write_ok {
                      let _ = mica_client::E2eeVaultBridge::save_doc_ciphertext(
                        &h.vault,
                        &origin,
                        ws_id,
                        obj_id,
                        &doc,
                        &h.e2ee_state.key_manager,
                      );
                      created_docs.push((pview.object_id, pview.name.clone(), final_md));
                      created_views.push(pview);
                    }
                  }
                  Err(err) => {
                    failed_count += 1;
                    last_err = Some(err);
                  }
                }
              }
              Err(err) => {
                failed_count += 1;
                last_err = Some(err.to_string());
              }
            }
          } else {
            let title_c = spec.title.clone();
            match outage
              .create(&mut conn, ws_id, new_vid, move |c| {
                let t = title_c.clone();
                async move { c.create_document(ws_id, &t, parent, Some(new_vid)).await }
              })
              .await
            {
              Ok((mut pview, _)) => {
                if pview.workspace_id.is_nil() {
                  pview.workspace_id = ws_id;
                }
                let mut write_ok = true;
                if !final_md.trim().is_empty() {
                  let obj_id = pview.object_id;
                  let md_c = final_md.clone();
                  if let Err(err) = outage
                    .ride_out(&mut conn, move |c| {
                      let m = md_c.clone();
                      async move { c.save_document_markdown(ws_id, obj_id, &m).await }
                    })
                    .await
                  {
                    failed_count += 1;
                    last_err = Some(err);
                    write_ok = false;
                  }
                }
                if write_ok {
                  created_docs.push((pview.object_id, pview.name.clone(), final_md));
                  created_views.push(pview);
                }
              }
              Err(err) => {
                failed_count += 1;
                last_err = Some(err);
              }
            }
          }
        }
        if outage.gave_up.get() {
          // This page is counted already; the rest would only wait as long again.
          failed_count = failed_before + (total - processed);
          break;
        }
        if stopped() && failed_count > failed_before {
          // Cancelled while waiting: that page did not fail, it was given up.
          failed_count = failed_before;
          cancelled = true;
          break;
        }
        processed += 1;
        if let Some((ref prog, gen_id, ref label)) = progress {
          prog.advance(gen_id, label, processed, total, &spec_title, failed_count);
        }
      }

      if h.active_origin.get_untracked() != origin || h.active_workspace_id.get_untracked() != ws_id
      {
        if let Some((prog, gen_id, label)) = progress {
          prog.finish(
            gen_id,
            label,
            created_docs.len(),
            failed_count,
            true,
            Some(h.app_owner),
          );
        }
        return;
      }

      let count = created_docs.len();
      if count > 0 || !created_views.is_empty() {
        {
          let mut t = h.tree.borrow_mut();
          for v in created_views {
            let is_folder = v.object_type == "folder";
            let vid = v.id;
            let pid = v.parent_view_id;
            crate::e2ee_runtime::save_local_view_for_workspace(
              &h.vault,
              &h.e2ee_state,
              &origin,
              ws_id,
              &v,
            );
            t.upsert_view(v);
            if is_folder {
              t.set_expanded(vid, true);
            }
            if let Some(p) = pid {
              t.set_expanded(p, true);
            }
          }
        }
        let mut last_doc = None;
        {
          let mut ds = h.docs_store.borrow_mut();
          for (did, title, md) in created_docs {
            ds.insert(did, md);
            last_doc = Some((did, title));
          }
        }
        (h.sync_tree_snapshots)();
        if let Some((did, title)) = last_doc {
          (h.open_doc_internal)(did, title, true, false);
        }
      }

      if count == 0
        && !cancelled
        && let Some(err) = last_err
      {
        h.cloud_status.set(tf!(
          "云端导入失败：{err}",
          "Could not import to the cloud: {err}"
        ));
        h.bridge
          .set_status_flash(tf!("导入失败：{err}", "Import failed: {err}"));
        if let Some((prog, gen_id, label)) = progress {
          prog.fail(gen_id, label, err);
        }
      } else {
        let msg = if cancelled {
          tf!(
            "已取消导入，已完成 {count} 篇页面",
            "Import cancelled. {count} pages were imported"
          )
        } else if failed_count > 0 {
          tf!(
            "已导入 {count} 篇页面到云端（{failed_count} 篇失败）",
            "Imported {count} pages to the cloud ({failed_count} failed)"
          )
        } else {
          tf!(
            "已导入 {count} 篇页面到云端",
            "Imported {count} pages to the cloud"
          )
        };
        h.cloud_status.set(msg.clone());
        h.bridge.set_status_flash(msg);
        if let Some((prog, gen_id, label)) = progress {
          prog.finish(
            gen_id,
            label,
            count,
            failed_count,
            cancelled,
            Some(h.app_owner),
          );
        }
      }
    });
  }
}

#[cfg(test)]
mod tests {
  use super::failure_reason;

  #[test]
  fn failures_are_explained_without_technical_detail() {
    let post = "POST /api/workspaces/403/folders failed: ";
    assert_eq!(
      failure_reason(&format!("{post}HTTP 403: forbidden")),
      "没有编辑权限"
    );
    assert_eq!(
      failure_reason(&format!("{post}HTTP 500")),
      "服务器返回错误 500"
    );
    assert_eq!(
      failure_reason(&format!("{post}HTTP 429")),
      "操作太频繁或服务器正忙，请稍等片刻再试"
    );
    assert_eq!(
      failure_reason(&format!("{post}network error: JsValue(TypeError)")),
      "没有收到服务器的回应，请检查网络后重试"
    );
  }
}
