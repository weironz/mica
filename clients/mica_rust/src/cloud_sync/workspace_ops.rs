//! Cloud workspace view-tree hydration, switching, live refresh, cross-workspace
//! search, and workspace settings loaders for [`CloudSessionHandles`].

use crate::i18n::{t, tf};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use mica_api_types::View;
use mica_client::PageTreeModel;
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::workspace_views::{PendingInvitationEntry, WorkspaceMemberEntry, WorkspaceStorageUsage};
use crate::{MODE_DOC, OpenTab, WorkspaceEntry};

use super::{
  CloudSessionHandles, cached_cloud_markdown, fetch_cloud_document, is_cloud_origin, is_page_view,
  is_session_expired_error, join2, join3, live_document_ids, merge_live_and_trash,
  remember_cloud_markdown, with_auto_refresh,
};

impl CloudSessionHandles {
  /// Apply a workspace's view tree and optional opening document to the UI shell
  /// (and optionally mirror them into the local SQLite vault).
  pub(crate) fn apply_workspace_views(
    &self,
    origin: String,
    ws_id: Uuid,
    ws_name: String,
    views: Vec<View>,
    initial_doc: Option<(Uuid, String)>,
    mirror_to_vault: bool,
  ) {
    self.apply_workspace_views_with_options(
      origin,
      ws_id,
      ws_name,
      views,
      initial_doc,
      None,
      mirror_to_vault,
      false,
    );
  }

  #[allow(clippy::too_many_arguments)]
  pub(crate) fn apply_workspace_views_with_mode(
    &self,
    origin: String,
    ws_id: Uuid,
    ws_name: String,
    views: Vec<View>,
    initial_doc: Option<(Uuid, String)>,
    mirror_to_vault: bool,
    is_startup: bool,
  ) {
    self.apply_workspace_views_with_options(
      origin,
      ws_id,
      ws_name,
      views,
      initial_doc,
      None,
      mirror_to_vault,
      is_startup,
    );
  }

  #[allow(clippy::too_many_arguments)]
  pub(crate) fn apply_workspace_views_with_options(
    &self,
    origin: String,
    ws_id: Uuid,
    ws_name: String,
    views: Vec<View>,
    initial_doc: Option<(Uuid, String)>,
    explicit_doc_id: Option<Uuid>,
    mirror_to_vault: bool,
    is_startup: bool,
  ) {
    self.bridge.flush_pending_persist();
    self
      .views_refresh_gen
      .set(self.views_refresh_gen.get_untracked().wrapping_add(1));
    self
      .pending_view_ops
      .borrow_mut()
      .clear_all_pending_titles();
    let is_cloud = is_cloud_origin(&origin);
    let is_e2ee = self.is_workspace_e2ee(ws_id);
    if mirror_to_vault {
      self.save_workspace_views(&origin, ws_id, &views);
      // For cloud origins, `SqliteSyncStorage` / `E2eeSyncEngine` owns the authoritative
      // Yrs CRDT snapshot; never overwrite it with a synthetic Markdown parse.
      if !is_cloud && let Some((did, ref md)) = initial_doc {
        if is_e2ee {
          let _ = mica_client::E2eeVaultBridge::save_markdown_ciphertext(
            &self.vault,
            &origin,
            ws_id,
            did,
            md,
            &self.e2ee_state.key_manager,
          );
        } else {
          let _ = self.vault.save_markdown(&origin, did, md);
        }
      }
    }
    let views = self.hydrate_views_for_workspace(&origin, ws_id, views);

    let explicit_doc = if is_startup {
      None
    } else {
      explicit_doc_id.or_else(|| initial_doc.as_ref().map(|(did, _)| *did))
    };
    let plan = crate::startup_prefs::resolve_opening_plan(
      &self.vault,
      &origin,
      ws_id,
      &views,
      explicit_doc,
      is_startup,
    );
    let opening_page = plan.active_doc_id().and_then(|did| {
      views
        .iter()
        .find(|r| is_page_view(r) && !r.is_deleted && r.object_id == did)
    });

    // Avoid synchronously reading thousands of SQLite snapshots on the UI thread
    // when switching large cloud workspaces (e.g. 3,000+ pages). Cloud pages are
    // loaded lazily on open, and uncached pages are deliberately omitted from
    // `next_docs` so `open_doc_internal` can distinguish "not yet fetched" from
    // "genuinely empty" and show a loading skeleton instead of a blank page.
    let mut next_docs = HashMap::new();
    if is_cloud {
      if let Some((did, md)) = initial_doc.clone() {
        next_docs.insert(did, md);
      }
      if let Some(page) = opening_page
        && !next_docs.contains_key(&page.object_id)
        && let Some(md) = self
          .load_doc_markdown_for_workspace(&origin, ws_id, page.object_id)
          .or_else(|| {
            (!self.is_workspace_e2ee(ws_id))
              .then(|| cached_cloud_markdown(&origin, page.object_id))
              .flatten()
          })
      {
        next_docs.insert(page.object_id, md);
      }
    } else {
      for row in &views {
        if is_page_view(row)
          && let Some(md) = self.load_doc_markdown_for_workspace(&origin, ws_id, row.object_id)
        {
          next_docs.insert(row.object_id, md);
        }
      }
      if let Some((did, md)) = initial_doc.clone() {
        next_docs.insert(did, md);
      }
    }

    // Folders start collapsed, except the ones around the page a switch opens: the
    // sidebar has to show where that page is (#225).
    let mut next_tree = PageTreeModel::new(views.clone());
    next_tree.keep_edit_times_of(&self.tree.borrow());
    if !is_startup && let Some(page) = opening_page {
      next_tree.reveal(page.id);
    }
    // Derive breadcrumb folder strictly from `opening_page`'s real parent chain;
    // never fall back to `ws_name` (which produced `compute > compute > 暂无页面`).
    let (fid, fname) = if let Some(page) = opening_page {
      (
        page.parent_view_id.unwrap_or_else(Uuid::nil),
        crate::app_modals::resolve_parent_folder_name(&next_tree, page.object_id)
          .unwrap_or_default(),
      )
    } else {
      (Uuid::nil(), String::new())
    };
    let opening_already_synced = opening_page.is_some_and(|page| {
      is_cloud
        && self.is_cloud_signed_in.get_untracked()
        && !ws_id.is_nil()
        && self.doc_sync.is_active_for(&origin, ws_id, page.object_id)
        && (self.doc_sync.is_ready_for(&origin, ws_id, page.object_id)
          || self.bridge.is_crdt_synced()
          || !self.bridge.is_effectively_empty())
    });
    if opening_already_synced && let Some(page) = opening_page {
      next_docs.insert(page.object_id, self.bridge.export_markdown());
    }
    *self.tree.borrow_mut() = next_tree;
    *self.docs_store.borrow_mut() = next_docs.clone();
    *self.favorites.borrow_mut() = self.vault.favorites_for(ws_id);

    self.active_workspace_id.set(ws_id);
    self.active_origin.set(origin.clone());
    self.workspace_name.set(ws_name);
    self.active_folder_id.set(fid);
    self.active_folder_name.set(fname);
    self.root_focused.set(false);
    self.focused_nav_id.set(opening_page.map(|p| p.id));

    if is_cloud
      && self.is_cloud_signed_in.get_untracked()
      && !ws_id.is_nil()
      && self.e2ee_state.is_workspace_locked(&origin, ws_id)
    {
      self.sync_e2ee_account(origin.clone(), vec![ws_id]);
    }

    if let Some(page) = opening_page {
      let doc_id = page.object_id;
      let title = page.name.clone();
      let cached_md = next_docs.get(&doc_id).cloned();
      let is_cloud_signed = is_cloud && self.is_cloud_signed_in.get_untracked() && !ws_id.is_nil();
      let active_md = cached_md.clone().unwrap_or_default();
      self.active_doc.set(Some(doc_id));
      self.page_link_view_id.set(Some(page.id));
      self.active_title.set(title.clone());
      self
        .active_is_favorite
        .set(self.favorites.borrow().contains(&doc_id));
      (self.refresh_snapshots)(doc_id);
      self
        .doc_loading
        .set(!opening_already_synced && is_cloud_signed && cached_md.is_none());
      if is_cloud && !is_cloud_signed && cached_md.is_none() {
        self.doc_load_error.set(Some(
          t!("云端登录已过期，暂无法拉取该页面最新内容（云端数据安全无损），请重新登录后继续。")
            .to_string(),
        ));
      } else {
        self.doc_load_error.set(None);
      }
      // Never overwrite a live CRDT-synced cloud document with a synthetic
      // `load_markdown` session when bootstrap / workspace refresh lands on the
      // already-open page: doing so drops `crdt_synced` to `false` while
      // `doc_sync.open_cloud_doc` returns early, letting fallback `PATCH /markdown`
      // (`replace_all`) race with the live WS room (yanking the caret to line start
      // and duplicating un-pushed local blocks on every edit).
      if !opening_already_synced {
        self.bridge.load_markdown(&active_md);
      }
      let tabs = if plan.tabs.is_empty() {
        vec![OpenTab::single(doc_id, title)]
      } else {
        plan.tabs
      };
      let active_idx = plan.active_idx.min(tabs.len().saturating_sub(1));
      self.open_tabs.set(tabs);
      self.active_tab_idx.set(active_idx);
      if is_cloud_signed {
        let srv_url = self.server_url.get_untracked();
        self.doc_sync.open_cloud_doc(
          srv_url.clone(),
          origin.clone(),
          ws_id,
          doc_id,
          self.account_name.get_untracked(),
        );
        // Race pooled HTTP `GET /markdown` against cold WebSocket CRDT bootstrap
        // for uncached non-E2EE pages so cross-workspace jumps / workspace
        // switches never stall behind a cold TCP+TLS+WS handshake or WS 401.
        if !opening_already_synced && cached_md.is_none() && !self.is_workspace_e2ee(ws_id) {
          let auth_epoch = self.active_auth_epoch.get_untracked();
          let fetch_epoch = self.doc_fetch_gen.get_untracked().wrapping_add(1);
          self.doc_fetch_gen.set(fetch_epoch);
          let mut conn = self.cloud_connector.borrow().clone();
          let h = self.clone();
          let orig_req = origin.clone();
          self.spawn_on_app(async move {
            let res = fetch_cloud_document(&mut conn, ws_id, doc_id).await;
            if h.active_auth_epoch.get_untracked() != auth_epoch
              || h.doc_fetch_gen.get_untracked() != fetch_epoch
              || h.active_origin.get_untracked() != orig_req
              || h.active_workspace_id.get_untracked() != ws_id
              || h.active_doc.get_untracked() != Some(doc_id)
            {
              return;
            }
            h.doc_loading.set(false);
            match res {
              Ok((remote_md, _)) => {
                h.doc_load_error.set(None);
                remember_cloud_markdown(&orig_req, doc_id, &remote_md);
                h.docs_store.borrow_mut().insert(doc_id, remote_md.clone());
                if !h.doc_sync.is_ready_for(&orig_req, ws_id, doc_id)
                  && !h.bridge.is_crdt_synced()
                  && h.bridge.is_effectively_empty()
                {
                  h.bridge.load_markdown(&remote_md);
                }
              }
              Err(err) => {
                if is_session_expired_error(&err) {
                  h.mark_cloud_session_expired(&srv_url, false);
                } else if !h.doc_sync.is_ready_for(&orig_req, ws_id, doc_id)
                  && h.bridge.is_effectively_empty()
                {
                  h.doc_load_error.set(Some(tf!(
                    "无法从云端加载页面：{err}",
                    "Could not load pages from the cloud: {err}"
                  )));
                }
              }
            }
          });
        }
      } else {
        self.doc_sync.close();
      }
    } else {
      self.close_active_doc();
    }

    if is_cloud && self.is_cloud_signed_in.get_untracked() && !ws_id.is_nil() {
      let srv_url = self.server_url.get_untracked();
      self.views_watcher.watch(srv_url, origin, ws_id);
    } else {
      self.views_watcher.stop();
    }

    (self.refresh_favorite_pages)();
    self.active_mode.set(MODE_DOC);
    (self.sync_tree_snapshots)();
  }

  /// Apply a complete snapshot of the current workspace to tabs and their back/forward
  /// stacks. Keep the active tab in place when only background pages disappeared.
  pub(crate) fn reconcile_open_tabs(&self, live_docs: &HashSet<Uuid>) {
    if self
      .focused_nav_id
      .get_untracked()
      .is_some_and(|id| self.tree.borrow().get(id).is_none_or(|v| v.is_deleted))
    {
      self.focused_nav_id.set(None);
    }

    let mut tabs = self.open_tabs.get_untracked();
    let active = self.active_doc.get_untracked();
    let active_gone = active.is_some_and(|id| !live_docs.contains(&id));
    let old_idx = self.active_tab_idx.get_untracked().min(tabs.len());
    // Prefer the tab on the right of a deleted active tab, falling back to its left.
    // Counting survivors also preserves the exact tab when one document is open twice.
    let next_idx = tabs[..old_idx]
      .iter()
      .filter(|t| live_docs.contains(&t.doc_id))
      .count();
    let before = tabs.len();
    tabs.retain(|t| live_docs.contains(&t.doc_id));
    let mut changed = before != tabs.len();
    for tab in &mut tabs {
      let before = tab.history.len();
      let cursor = tab
        .history
        .iter()
        .take(tab.cursor)
        .filter(|(id, _)| live_docs.contains(id))
        .count();
      tab.history.retain(|(id, _)| live_docs.contains(id));
      tab.cursor = cursor.min(tab.history.len().saturating_sub(1));
      changed |= tab.history.len() != before;
    }
    if !changed && !active_gone {
      return;
    }
    if tabs.is_empty() {
      if active_gone {
        self.bridge.flush_pending_persist();
        self.close_active_doc();
      } else {
        self.open_tabs.set(tabs);
        self.active_tab_idx.set(0);
      }
      return;
    }
    let idx = next_idx.min(tabs.len() - 1);
    let next = active_gone.then(|| (tabs[idx].doc_id, tabs[idx].title.clone()));
    self.open_tabs.set(tabs);
    self.active_tab_idx.set(idx);
    if let Some((id, title)) = next {
      (self.open_doc_internal)(id, title, false, false);
    }
  }

  /// Leave the editor with no page open (the start pane shows instead): used
  /// when a workspace has no pages and when the last open page is trashed.
  pub(crate) fn close_active_doc(&self) {
    self.doc_sync.close();
    self.doc_loading.set(false);
    self.doc_load_error.set(None);
    self.active_doc.set(None);
    self.page_link_view_id.set(None);
    self.active_title.set(t!("暂无页面").to_string());
    self.active_is_favorite.set(false);
    self.bridge.load_markdown("");
    self.open_tabs.set(Vec::new());
    self.active_tab_idx.set(0);
  }

  /// Lightweight sidebar-only tree refresh triggered by `/ws/workspaces/{ws}/views`
  /// (`{"type":"views_changed"}`) — updates folders, pages, titles, and trash
  /// without disturbing the active editor CRDT document, any in-flight local view
  /// mutation, or an in-progress title edit.
  pub(crate) fn refresh_views_only(&self, server_url: String, cache_origin: String, ws_id: Uuid) {
    if !is_cloud_origin(&cache_origin) || !self.is_cloud_signed_in.get_untracked() || ws_id.is_nil()
    {
      return;
    }
    if self.pending_view_ops.borrow_mut().defer_if_busy(
      server_url.clone(),
      cache_origin.clone(),
      ws_id,
    ) {
      return;
    }
    let views_mark = self.pending_view_ops.borrow().mark();
    let refresh_epoch = self.views_refresh_gen.get_untracked().wrapping_add(1);
    self.views_refresh_gen.set(refresh_epoch);
    let mut conn = self.cloud_connector.borrow().clone();
    let h = self.clone();
    self.spawn_on_app(async move {
      let res = async {
        let ((live, trash), _) = with_auto_refresh(&mut conn, move |c| async move {
          let (live_res, trash_res) = join2(c.list_views(ws_id), c.list_trash(ws_id)).await;
          let live = live_res?;
          let trash = trash_res.unwrap_or_default();
          Ok((live, trash))
        })
        .await?;
        Ok::<_, String>(merge_live_and_trash(live, trash, ws_id))
      }
      .await;
      if h.active_origin.get_untracked() != cache_origin
        || h.active_workspace_id.get_untracked() != ws_id
        || !h.is_cloud_signed_in.get_untracked()
      {
        return;
      }
      if h.pending_view_ops.borrow().changed_since(views_mark) {
        // This list can miss a change made here meanwhile: ask again, once any
        // running change is done.
        h.refresh_views_only(server_url, cache_origin, ws_id);
        return;
      }
      if h.views_refresh_gen.get_untracked() != refresh_epoch {
        return;
      }
      if let Ok(merged) = res {
        h.save_workspace_views(&cache_origin, ws_id, &merged);
        let mut merged = h.hydrate_views_for_workspace(&cache_origin, ws_id, merged);
        // Preserve any locally typed, not-yet-flushed title edits so a background
        // `views_changed` refresh never reverts the sidebar or title input mid-edit.
        {
          let ops = h.pending_view_ops.borrow();
          for row in &mut merged {
            if let Some(local_name) = ops.pending_title_for(row.id) {
              row.name = local_name.to_string();
            }
          }
        }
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

        h.tree.borrow_mut().replace_views(merged.clone());
        h.reconcile_open_tabs(&live_document_ids(&merged));

        if let Some(cur_doc) = h.active_doc.get_untracked()
          && let Some(row) = merged
            .iter()
            .find(|v| is_page_view(v) && !v.is_deleted && v.object_id == cur_doc)
        {
          let editing_this_title = h.title_input_focused.get_untracked()
            || h
              .pending_view_ops
              .borrow()
              .pending_title_for(row.id)
              .is_some();
          if !editing_this_title && h.active_title.get_untracked() != row.name {
            h.active_title.set(row.name.clone());
            let mut tabs = h.open_tabs.get_untracked();
            for tab in &mut tabs {
              if tab.doc_id == cur_doc {
                tab.title = row.name.clone();
              }
            }
            h.open_tabs.set(tabs);
          }
        }
        (h.refresh_favorite_pages)();
        (h.sync_tree_snapshots)();
      }
    });
  }

  /// Put the UI shell into an immediate, clean loading state when switching to an
  /// uncached cloud workspace (instead of clearing to a misleading "暂无页面" empty
  /// state while `GET /views` is still in flight).
  pub(crate) fn begin_cloud_workspace_switch(&self, origin: String, ws_id: Uuid, ws_name: String) {
    self.bridge.flush_pending_persist();
    self
      .views_refresh_gen
      .set(self.views_refresh_gen.get_untracked().wrapping_add(1));
    self
      .pending_view_ops
      .borrow_mut()
      .clear_all_pending_titles();
    self.doc_sync.close();
    self.views_watcher.stop();

    *self.tree.borrow_mut() = PageTreeModel::new(Vec::new());
    *self.docs_store.borrow_mut() = HashMap::new();
    *self.favorites.borrow_mut() = self.vault.favorites_for(ws_id);

    self.active_workspace_id.set(ws_id);
    self.active_origin.set(origin);
    self.workspace_name.set(ws_name.clone());
    self.active_folder_id.set(Uuid::nil());
    self.active_folder_name.set(String::new());
    self.root_focused.set(false);
    self.focused_nav_id.set(None);
    self.active_doc.set(None);
    self.page_link_view_id.set(None);
    self
      .active_title
      .set(tf!("正在加载 {ws_name}…", "Loading {ws_name}…"));
    self.active_is_favorite.set(false);
    self.doc_load_error.set(None);
    self.doc_loading.set(true);
    self.bridge.load_markdown("");
    self.open_tabs.set(Vec::new());
    self.active_tab_idx.set(0);
    self.active_mode.set(MODE_DOC);
    (self.refresh_favorite_pages)();
    (self.sync_tree_snapshots)();
  }

  /// Refresh a single cloud workspace's tree and opening document asynchronously.
  ///
  /// Fetches `list_views` + `list_trash` first and renders the sidebar tree
  /// immediately upon arrival (so 1,000+ page workspaces do not block on opening
  /// document Markdown); the opening page then streams through `doc_sync`.
  pub(crate) fn refresh_workspace(
    &self,
    origin: String,
    ws_id: Uuid,
    ws_name: String,
    preferred_doc: Option<Uuid>,
  ) {
    self.refresh_workspace_with_target(origin, ws_id, ws_name, preferred_doc, None);
  }

  pub(super) fn refresh_workspace_with_target(
    &self,
    origin: String,
    ws_id: Uuid,
    ws_name: String,
    preferred_doc: Option<Uuid>,
    preferred_folder: Option<Uuid>,
  ) {
    if !is_cloud_origin(&origin) || !self.is_cloud_signed_in.get_untracked() {
      self.doc_loading.set(false);
      return;
    }
    let epoch = self.cloud_load_gen.get_untracked().wrapping_add(1);
    self.cloud_load_gen.set(epoch);
    self.doc_load_error.set(None);
    self.cloud_status.set(tf!(
      "正在同步云端工作区：{ws_name}…",
      "Syncing cloud workspace: {ws_name}…"
    ));
    let srv_url = self.server_url.get_untracked();
    let mut conn = self.cloud_connector.borrow().clone();
    let auth_epoch = self.active_auth_epoch.get_untracked();
    let views_mark = self.pending_view_ops.borrow().mark();
    let doc_before = self.active_doc.get_untracked();
    let prefetch_doc_id = preferred_doc.filter(|&did| {
      !self.is_workspace_e2ee(ws_id)
        && self
          .load_doc_markdown_for_workspace(&origin, ws_id, did)
          .is_none()
        && cached_cloud_markdown(&origin, did).is_none()
    });
    let h = self.clone();
    self.spawn_on_app(async move {
      let res = with_auto_refresh(&mut conn, move |c| async move {
        let doc_fut = async {
          if let Some(did) = prefetch_doc_id {
            c.fetch_document_markdown(ws_id, did)
              .await
              .ok()
              .map(|md| (did, md))
          } else {
            None
          }
        };
        let (live_res, trash_res, prefetched_doc) =
          join3(c.list_views(ws_id), c.list_trash(ws_id), doc_fut).await;
        let live = live_res?;
        let trash = trash_res.unwrap_or_default();
        Ok((merge_live_and_trash(live, trash, ws_id), prefetched_doc))
      })
      .await;
      if h.active_auth_epoch.get_untracked() != auth_epoch
        || h.cloud_load_gen.get_untracked() != epoch
        || h.active_origin.get_untracked() != origin
        || h.active_workspace_id.get_untracked() != ws_id
      {
        return;
      }
      match res {
        Ok(((merged, prefetched_doc), _)) => {
          if let Some((did, ref md)) = prefetched_doc {
            remember_cloud_markdown(&origin, did, md);
          }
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
          let initial_hint = prefetched_doc.or_else(|| {
            preferred_doc.and_then(|did| {
              h.load_doc_markdown_for_workspace(&origin, ws_id, did)
                .or_else(|| {
                  (!h.is_workspace_e2ee(ws_id))
                    .then(|| cached_cloud_markdown(&origin, did))
                    .flatten()
                })
                .map(|md| (did, md))
            })
          });
          // A list requested before the user created, moved or deleted something
          // here does not know about it. Applying it would hide the new page and
          // jump away from it, so keep the screen and ask for the list again.
          let outdated = h.pending_view_ops.borrow().changed_since(views_mark);
          let shown = h.active_doc.get_untracked();
          let keep_screen = outdated
            && shown.is_some()
            && (shown != doc_before || preferred_doc.is_none() || shown == preferred_doc);
          if !keep_screen {
            h.apply_workspace_views_with_options(
              origin.clone(),
              ws_id,
              ws_name.clone(),
              merged,
              initial_hint,
              preferred_doc,
              true,
              false,
            );
          }
          if outdated {
            h.refresh_views_only(srv_url.clone(), origin, ws_id);
          }
          if let Some(fid) = preferred_folder {
            h.tree.borrow_mut().reveal(fid);
            h.tree.borrow_mut().set_expanded(fid, true);
            (h.sync_tree_snapshots)();
          }
          h.cloud_status.set(tf!(
            "已同步云端工作区：{ws_name}",
            "Cloud workspace synced: {ws_name}"
          ));
        }
        Err(err) => {
          h.doc_loading.set(false);
          if is_session_expired_error(&err) {
            h.mark_cloud_session_expired(&srv_url, false);
          } else {
            let msg = tf!(
              "同步云端工作区「{ws_name}」失败：{err}",
              "Could not sync cloud workspace “{ws_name}”: {err}"
            );
            h.cloud_status.set(msg.clone());
            // Preserve an already-readable cached/synced document on transient
            // network/DNS failures instead of covering it with a full-pane error
            // overlay; only block the pane when no readable body exists yet.
            let has_readable_doc = h.active_doc.get_untracked().is_some_and(|did| {
              h.docs_store.borrow().contains_key(&did)
                || h.vault.load_markdown(&origin, did).is_some()
                || h.doc_sync.is_ready_for(&origin, ws_id, did)
            });
            if !has_readable_doc {
              h.doc_load_error.set(Some(msg));
            }
            h.bridge.set_status_flash(t!("同步云端工作区失败"));
          }
        }
      }
    });
  }

  /// Switch to `entry` and immediately open `doc_id` (even when `doc_id` is not
  /// yet cached in the local SQLite vault).
  pub(crate) fn switch_workspace_and_open_doc(&self, entry: WorkspaceEntry, doc_id: Uuid) {
    let ws_views = self.load_workspace_views(&entry.origin, entry.id);
    let initial_hint = self
      .load_doc_markdown_for_workspace(&entry.origin, entry.id, doc_id)
      .or_else(|| {
        (!self.is_workspace_e2ee(entry.id))
          .then(|| cached_cloud_markdown(&entry.origin, doc_id))
          .flatten()
      })
      .map(|md| (doc_id, md));
    if is_cloud_origin(&entry.origin) {
      if ws_views.is_empty() {
        self.begin_cloud_workspace_switch(entry.origin.clone(), entry.id, entry.name.clone());
      } else {
        self.apply_workspace_views_with_options(
          entry.origin.clone(),
          entry.id,
          entry.name.clone(),
          ws_views,
          initial_hint,
          Some(doc_id),
          false,
          false,
        );
      }
      self.refresh_workspace(entry.origin, entry.id, entry.name, Some(doc_id));
      return;
    }
    self.apply_workspace_views_with_options(
      entry.origin,
      entry.id,
      entry.name,
      ws_views,
      initial_hint,
      Some(doc_id),
      false,
      false,
    );
  }

  /// Switch to `entry` and reveal `folder_view_id` in the sidebar once its
  /// workspace tree is mounted.
  pub(crate) fn switch_workspace_and_reveal_folder(
    &self,
    entry: WorkspaceEntry,
    folder_view_id: Uuid,
  ) {
    let ws_views = self.load_workspace_views(&entry.origin, entry.id);
    if is_cloud_origin(&entry.origin) {
      if ws_views.is_empty() {
        self.begin_cloud_workspace_switch(entry.origin.clone(), entry.id, entry.name.clone());
      } else {
        self.apply_workspace_views(
          entry.origin.clone(),
          entry.id,
          entry.name.clone(),
          ws_views,
          None,
          false,
        );
        self.tree.borrow_mut().reveal(folder_view_id);
        self.tree.borrow_mut().set_expanded(folder_view_id, true);
        (self.sync_tree_snapshots)();
      }
      self.refresh_workspace_with_target(
        entry.origin,
        entry.id,
        entry.name,
        None,
        Some(folder_view_id),
      );
      return;
    }
    self.apply_workspace_views(entry.origin, entry.id, entry.name, ws_views, None, false);
    self.tree.borrow_mut().reveal(folder_view_id);
    self.tree.borrow_mut().set_expanded(folder_view_id, true);
    (self.sync_tree_snapshots)();
  }

  /// Run full-text search in the active cloud workspace (`GET /api/workspaces/{ws}/search`)
  /// or across every signed-in cloud workspace (`GET /api/search`) when `all_workspaces` is true,
  /// guarded by `active_auth_epoch` + `active_origin` ownership checks across await.
  pub(crate) fn search_cloud(
    &self,
    query: String,
    workspace_id: Option<Uuid>,
    all_workspaces: bool,
    on_done: Rc<dyn Fn(Result<Vec<mica_client::CloudSearchResult>, String>)>,
  ) {
    let origin = self.active_origin.get_untracked();
    if !is_cloud_origin(&origin) || !self.is_cloud_signed_in.get_untracked() {
      on_done(Ok(Vec::new()));
      return;
    }
    let srv_url = self.server_url.get_untracked();
    let mut conn = self.cloud_connector.borrow().clone();
    let auth_epoch = self.active_auth_epoch.get_untracked();
    let h = self.clone();
    self.spawn_on_app(async move {
      let res = with_auto_refresh(&mut conn, move |c| {
        let q = query.clone();
        async move {
          if !all_workspaces && let Some(ws_id) = workspace_id.filter(|id| !id.is_nil()) {
            c.search_workspace(ws_id, &q, true).await
          } else {
            c.search_all_workspaces(&q, true, workspace_id).await
          }
        }
      })
      .await;
      // Async ownership guard: discard results if account/origin changed mid-flight.
      if h.active_auth_epoch.get_untracked() != auth_epoch
        || h.active_origin.get_untracked() != origin
      {
        return;
      }
      match res {
        Ok((results, _)) => on_done(Ok(results)),
        Err(err) => {
          if is_session_expired_error(&err) {
            h.mark_cloud_session_expired(&srv_url, false);
          }
          on_done(Err(err));
        }
      }
    });
  }

  /// Opportunistically warm `CLOUD_MD_CACHE` when the user hovers a sidebar
  /// cloud page (~120ms debounce in `sidebar.rs`), so clicking opens the page
  /// immediately without waiting for a cold RTT.
  ///
  /// Concurrency-capped (max 2 in-flight), deduplicated via RAII guard, skips
  /// `e2ee_v1` / already-cached / active pages, and validates `active_auth_epoch`
  /// + `active_origin` after `.await` before caching.
  pub(crate) fn prefetch_cloud_document(&self, doc_id: Uuid) {
    const MAX_PREFETCH_INFLIGHT: usize = 2;
    thread_local! {
      static PREFETCH_INFLIGHT: std::cell::RefCell<std::collections::HashSet<(String, Uuid)>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
    }
    struct PrefetchGuard {
      key: (String, Uuid),
    }
    impl Drop for PrefetchGuard {
      fn drop(&mut self) {
        PREFETCH_INFLIGHT.with(|set| {
          set.borrow_mut().remove(&self.key);
        });
      }
    }

    let origin = self.active_origin.get_untracked();
    let ws_id = self.active_workspace_id.get_untracked();
    if !is_cloud_origin(&origin)
      || !self.is_cloud_signed_in.get_untracked()
      || ws_id.is_nil()
      || self.active_doc.get_untracked() == Some(doc_id)
      || self.e2ee_state.is_workspace_encrypted(ws_id)
      || cached_cloud_markdown(&origin, doc_id).is_some()
    {
      return;
    }

    let key = (origin.clone(), doc_id);
    let acquired = PREFETCH_INFLIGHT.with(|set| {
      let mut s = set.borrow_mut();
      if s.contains(&key) || s.len() >= MAX_PREFETCH_INFLIGHT {
        return false;
      }
      s.insert(key.clone());
      true
    });
    if !acquired {
      return;
    }

    let mut conn = self.cloud_connector.borrow().clone();
    let auth_epoch = self.active_auth_epoch.get_untracked();
    let h = self.clone();
    self.spawn_on_app(async move {
      let _guard = PrefetchGuard { key };
      let res = with_auto_refresh(&mut conn, move |c| async move {
        c.fetch_document_markdown(ws_id, doc_id).await
      })
      .await;
      // Async ownership guard: discard if account, origin, or sign-in changed.
      if h.active_auth_epoch.get_untracked() != auth_epoch
        || h.active_origin.get_untracked() != origin
        || !h.is_cloud_signed_in.get_untracked()
      {
        return;
      }
      if let Ok((md, _)) = res {
        remember_cloud_markdown(&origin, doc_id, &md);
      }
    });
  }

  /// Fetch cloud workspace storage usage, members, and pending invitations into
  /// the Workspace Settings modal signals (guarded by `gen` + origin/ws ownership).
  pub(crate) fn load_workspace_settings(
    &self,
    gen_sig: Signal<u64>,
    storage_usage: Signal<Option<WorkspaceStorageUsage>>,
    members_sig: Signal<Vec<WorkspaceMemberEntry>>,
    invitations_sig: Signal<Vec<PendingInvitationEntry>>,
  ) {
    let orig = self.active_origin.get_untracked();
    let ws_id = self.active_workspace_id.get_untracked();
    if !is_cloud_origin(&orig) || !self.is_cloud_signed_in.get_untracked() || ws_id.is_nil() {
      storage_usage.set(None);
      members_sig.set(Vec::new());
      invitations_sig.set(Vec::new());
      return;
    }
    let epoch = gen_sig.get_untracked().wrapping_add(1);
    gen_sig.set(epoch);
    let srv_url = self.server_url.get_untracked();
    let mut conn = self.cloud_connector.borrow().clone();
    let h = self.clone();
    self.spawn_on_app(async move {
      let usage = with_auto_refresh(
        &mut conn,
        move |c| async move { c.workspace_usage(ws_id).await },
      )
      .await
      .ok()
      .map(|(usage, _)| usage);
      let members = with_auto_refresh(
        &mut conn,
        move |c| async move { c.list_members(ws_id).await },
      )
      .await
      .map(|(members, _)| members)
      .unwrap_or_default();
      let invs = with_auto_refresh(&mut conn, move |c| async move {
        c.list_invitations(ws_id).await
      })
      .await
      .map(|(invitations, _)| invitations)
      .unwrap_or_default();
      if gen_sig.get_untracked() != epoch
        || h.active_origin.get_untracked() != orig
        || h.active_workspace_id.get_untracked() != ws_id
      {
        return;
      }
      storage_usage.set(
        usage.map(|(used_bytes, quota_bytes)| WorkspaceStorageUsage {
          used_bytes,
          quota_bytes,
        }),
      );
      members_sig.set(
        members
          .into_iter()
          .map(|m| WorkspaceMemberEntry {
            avatar_url: mica_client::build_avatar_url(
              &srv_url,
              &m.user_id,
              m.avatar_version.as_deref(),
            ),
            user_id: m.user_id,
            display_name: m.display_name,
            email: m.email,
            role: m.role,
          })
          .collect(),
      );
      invitations_sig.set(
        invs
          .into_iter()
          .map(|i| PendingInvitationEntry {
            id: i.id,
            email: i.email.unwrap_or_default(),
            role: i.role,
          })
          .collect(),
      );
    });
  }
}

/// Cache only the current account's writable workspace IDs for offline editor commands.
pub(super) fn cache_workspace_writers(
  vault: &mica_client::storage::VaultStore,
  origin: &str,
  entries: &[WorkspaceEntry],
) {
  let writers: std::collections::BTreeSet<Uuid> = entries
    .iter()
    .filter(|entry| entry.origin == origin && entry.can_write_documents)
    .map(|entry| entry.id)
    .collect();
  if let Ok(raw) = serde_json::to_string(&writers) {
    let _ = vault.set_pref(&format!("workspace-writers:{origin}"), &raw);
  }
}
