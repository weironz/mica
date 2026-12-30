//! L3 end-to-end encrypted runtime bridge helpers for local ciphertext-only
//! `VaultStore` reads/writes, icon/rename ciphertext updates, and encrypted cloud
//! version checkpoints (`e2ee/versions`).
//!
//! Kept in a dedicated module so `lib.rs` stays concise and well below the
//! 4,000-line file-size ceiling.

use crate::i18n::{t, tf};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

use chrono::{DateTime, Local, Utc};
use mica_api_types::View;
use mica_client::{E2eeVaultBridge, doc_markdown::set_doc_property, storage::VaultStore};
use mica_core::MicaDoc;
use mica_md::properties::PropertyValue;
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::cloud_versions::CloudVersions;
use crate::{
  cloud_sync::{CloudSessionHandles, is_cloud_origin, with_auto_refresh},
  e2ee_views::E2eeAppState,
  editor_bridge::MicaDocumentBridge,
  right_sidebar::SnapshotEntry,
  version_history::VersionHistoryItem,
};

/// Persist a local document to `VaultStore`: ciphertext-only (`MCE1`) for
/// `e2ee_v1` workspaces; for plaintext workspaces, uses `save_markdown_tracked`
/// when `tracked` is true (user edit) and `save_markdown` when `tracked` is
/// false (initial page creation / import, which records creation separately).
pub(crate) fn save_local_doc_for_workspace(
  vault: &VaultStore,
  e2ee: &E2eeAppState,
  origin: &str,
  ws_id: Uuid,
  doc_id: Uuid,
  md: &str,
  tracked: bool,
) {
  if !ws_id.is_nil() && e2ee.is_workspace_encrypted(ws_id) {
    let _ = E2eeVaultBridge::save_markdown_ciphertext(
      vault,
      origin,
      ws_id,
      doc_id,
      md,
      &e2ee.key_manager,
    );
  } else if tracked {
    let _ =
      vault.save_markdown_tracked(origin, ws_id, doc_id, md, mica_core::ActivitySource::Manual);
  } else {
    let _ = vault.save_markdown(origin, doc_id, md);
  }
}

/// Persist a single view row to `VaultStore`: scrubs `name`/`icon` and stores
/// `MCE1` `encrypted_meta` for `e2ee_v1` workspaces.
pub(crate) fn save_local_view_for_workspace(
  vault: &VaultStore,
  e2ee: &E2eeAppState,
  origin: &str,
  ws_id: Uuid,
  view: &View,
) {
  if !ws_id.is_nil() && e2ee.is_workspace_encrypted(ws_id) {
    let mut row = view.clone();
    if let Ok(enc) =
      e2ee
        .key_manager
        .encrypt_view_meta(origin, ws_id, row.id, &row.name, row.icon.clone())
    {
      row.encrypted_meta = Some(enc);
    }
    let _ = E2eeVaultBridge::save_view_ciphertext(vault, origin, &row);
  } else {
    let _ = vault.save_view(origin, view);
  }
}

/// Load a cached document's Markdown from `VaultStore`, decrypting in memory
/// for `e2ee_v1` workspaces.
pub(crate) fn load_local_doc_for_workspace(
  vault: &VaultStore,
  e2ee: &E2eeAppState,
  origin: &str,
  ws_id: Uuid,
  doc_id: Uuid,
) -> Option<String> {
  if !ws_id.is_nil() && e2ee.is_workspace_encrypted(ws_id) {
    E2eeVaultBridge::load_doc_markdown_decrypted(vault, origin, ws_id, doc_id, &e2ee.key_manager)
  } else {
    vault.load_markdown(origin, doc_id)
  }
}

/// Load a workspace's views from `VaultStore`, decrypting `{name, icon}` in
/// memory for `e2ee_v1` workspaces.
pub(crate) fn load_local_views_for_workspace(
  vault: &VaultStore,
  e2ee: &E2eeAppState,
  origin: &str,
  ws_id: Uuid,
) -> Vec<View> {
  if !ws_id.is_nil() && e2ee.is_workspace_encrypted(ws_id) {
    E2eeVaultBridge::load_views_decrypted(vault, origin, ws_id, &e2ee.key_manager)
  } else {
    vault.list_workspace_views(origin, ws_id)
  }
}

/// Update a view's icon locally (ciphertext-only for `e2ee_v1`) and sync to
/// cloud (`PATCH .../views/{vid}` with `encrypted_meta` for `e2ee_v1`).
pub(crate) fn persist_view_icon_for_workspace(
  vault: &VaultStore,
  e2ee: &E2eeAppState,
  cs: &CloudSessionHandles,
  origin: &str,
  ws_id: Uuid,
  view: &View,
) {
  if !ws_id.is_nil() && e2ee.is_workspace_encrypted(ws_id) {
    let Ok(enc) =
      e2ee
        .key_manager
        .encrypt_view_meta(origin, ws_id, view.id, &view.name, view.icon.clone())
    else {
      return;
    };
    let mut row = view.clone();
    row.encrypted_meta = Some(enc.clone());
    let _ = E2eeVaultBridge::save_view_ciphertext(vault, origin, &row);
    if is_cloud_origin(origin) && cs.is_cloud_signed_in.get_untracked() {
      let vid = view.id;
      cs.spawn_cloud_op("云端更新加密图标", move |c| {
        let meta = enc.clone();
        async move { c.update_e2ee_view(ws_id, vid, &meta).await.map(|_| ()) }
      });
    }
  } else {
    let _ = vault.set_view_icon(view.id, view.icon.as_deref());
  }
}

/// In-memory cache of decrypted cloud `e2ee/versions` Markdown keyed by version UUID string.
pub(crate) type E2eeVersionPreviewCache = Rc<RefCell<HashMap<String, String>>>;

pub(crate) struct VersionHandlersCtx {
  pub(crate) app_owner: Owner,
  pub(crate) vault: Rc<VaultStore>,
  pub(crate) bridge: Rc<MicaDocumentBridge>,
  pub(crate) docs_store: Rc<RefCell<HashMap<Uuid, String>>>,
  pub(crate) docs_saved_gen: Signal<u64>,
  pub(crate) cloud_session: CloudSessionHandles,
  pub(crate) e2ee: E2eeAppState,
  pub(crate) active_origin: Signal<String>,
  pub(crate) active_workspace_id: Signal<Uuid>,
  pub(crate) active_doc: Signal<Option<Uuid>>,
  pub(crate) reading_mode: Signal<bool>,
  pub(crate) right_panel_open: Signal<bool>,
  pub(crate) version_modal_open: Signal<bool>,
  pub(crate) snapshots_rev: Signal<u64>,
  pub(crate) version_loading: Signal<bool>,
  pub(crate) version_preview_loading: Signal<bool>,
  pub(crate) version_error: Signal<Option<String>>,
  pub(crate) version_selected_id: Signal<Option<String>>,
  pub(crate) version_current_md: Signal<String>,
  pub(crate) version_prev_md: Signal<Option<String>>,
  pub(crate) snapshot_id_map: Rc<RefCell<Vec<String>>>,
  pub(crate) snapshot_count: Signal<usize>,
  pub(crate) snapshots_sig: Signal<Vec<SnapshotEntry>>,
  pub(crate) version_items_sig: Signal<Vec<VersionHistoryItem>>,
  pub(crate) export_preview: Signal<String>,
  pub(crate) refresh_snapshots: Rc<dyn Fn(Uuid)>,
}

pub(crate) struct VersionHandlers {
  pub(crate) load_version_diff_preview: Rc<dyn Fn(String)>,
  pub(crate) on_open_version_history: Rc<dyn Fn()>,
  pub(crate) on_save_snapshot: Rc<dyn Fn()>,
  pub(crate) on_create_named_checkpoint: Rc<dyn Fn(String)>,
  pub(crate) on_restore_version_by_id: Rc<dyn Fn(String)>,
  pub(crate) on_restore_snapshot: Rc<dyn Fn(i64)>,
}

/// Build version history & checkpoint callbacks supporting both plaintext local
/// snapshots and end-to-end encrypted cloud `e2ee/versions` (decrypted strictly
/// in memory).
pub(crate) fn build_version_history_handlers(ctx: VersionHandlersCtx) -> VersionHandlers {
  let VersionHandlersCtx {
    app_owner,
    vault,
    bridge,
    docs_store,
    docs_saved_gen,
    cloud_session,
    e2ee,
    active_origin,
    active_workspace_id,
    active_doc,
    reading_mode,
    right_panel_open,
    version_modal_open,
    snapshots_rev,
    version_loading,
    version_preview_loading,
    version_error,
    version_selected_id,
    version_current_md,
    version_prev_md,
    snapshot_id_map,
    snapshot_count,
    snapshots_sig,
    version_items_sig,
    export_preview,
    refresh_snapshots,
  } = ctx;

  let preview_cache: E2eeVersionPreviewCache = Rc::new(RefCell::new(HashMap::new()));

  let cloud = CloudVersions {
    cs: cloud_session.clone(),
    vault: vault.clone(),
    bridge: bridge.clone(),
    active_doc,
    selected_id: version_selected_id,
    current_md: version_current_md,
    prev_md: version_prev_md,
    loading: version_loading,
    preview_loading: version_preview_loading,
    error: version_error,
    id_map: snapshot_id_map.clone(),
    count: snapshot_count,
    snapshots: snapshots_sig,
    items: version_items_sig,
    cache: preview_cache.clone(),
  };
  // The page panel lists versions too; ask the server only while it shows them.
  {
    let cloud = cloud.clone();
    let signed_in = cloud_session.is_cloud_signed_in;
    effect(move || {
      let _ = (active_doc.get(), signed_in.get(), snapshots_rev.get());
      if right_panel_open.get() {
        cloud.refresh(false);
      }
    });
  }

  let load_version_diff_preview: Rc<dyn Fn(String)> = {
    let cloud = cloud.clone();
    let v = vault.clone();
    let id_map = snapshot_id_map.clone();
    let cache = preview_cache.clone();
    let e2 = e2ee.clone();
    Rc::new(move |ver_id: String| {
      if cloud.applies() {
        cloud.select(ver_id);
        return;
      }
      version_error.set(None);
      version_preview_loading.set(false);
      version_selected_id.set(Some(ver_id.clone()));
      let Some(doc_id) = active_doc.get_untracked() else {
        return;
      };
      let orig = active_origin.get_untracked();
      let ws_id = active_workspace_id.get_untracked();
      if !ws_id.is_nil() && e2.is_workspace_encrypted(ws_id) {
        let map = cache.borrow();
        if let Some(curr_md) = map.get(&ver_id) {
          version_current_md.set(curr_md.clone());
        }
        let ids = id_map.borrow();
        let prev = ids
          .iter()
          .position(|x| x == &ver_id)
          .and_then(|pos| ids.get(pos + 1))
          .and_then(|prev_id| map.get(prev_id).cloned());
        version_prev_md.set(prev);
        return;
      }
      if let Ok(curr_md) = v.load_version_markdown(&orig, doc_id, &ver_id) {
        version_current_md.set(curr_md);
      }
      let ids = id_map.borrow();
      let prev = ids
        .iter()
        .position(|x| x == &ver_id)
        .and_then(|pos| ids.get(pos + 1))
        .and_then(|prev_id| v.load_version_markdown(&orig, doc_id, prev_id).ok());
      version_prev_md.set(prev);
    })
  };

  let on_open_version_history: Rc<dyn Fn()> = {
    let cloud = cloud.clone();
    let ref_snaps = refresh_snapshots.clone();
    let load_prev = load_version_diff_preview.clone();
    let id_map = snapshot_id_map.clone();
    let cache = preview_cache.clone();
    let cs = cloud_session.clone();
    let e2 = e2ee.clone();
    Rc::new(move || {
      version_loading.set(false);
      if cloud.applies() {
        cloud.refresh(true);
      } else if let Some(doc_id) = active_doc.get_untracked() {
        let orig = active_origin.get_untracked();
        let ws_id = active_workspace_id.get_untracked();
        if !ws_id.is_nil() && e2.is_workspace_encrypted(ws_id) {
          refresh_e2ee_cloud_versions(
            app_owner,
            cs.clone(),
            e2.clone(),
            orig,
            ws_id,
            doc_id,
            cache.clone(),
            id_map.clone(),
            snapshot_count,
            snapshots_sig,
            version_items_sig,
            Some(load_prev.clone()),
          );
        } else {
          ref_snaps(doc_id);
          let first_id = id_map.borrow().first().cloned();
          if let Some(first_id) = first_id {
            load_prev(first_id);
          }
        }
      }
      version_modal_open.set(true);
    })
  };

  let on_create_named_checkpoint: Rc<dyn Fn(String)> = {
    let cloud = cloud.clone();
    let v = vault.clone();
    let br = bridge.clone();
    let ref_snaps = refresh_snapshots.clone();
    let cs = cloud_session.clone();
    let e2 = e2ee.clone();
    let cache = preview_cache.clone();
    let id_map = snapshot_id_map.clone();
    let load_prev = load_version_diff_preview.clone();
    Rc::new(move |name: String| {
      br.flush_pending_persist();
      let Some(doc_id) = active_doc.get_untracked() else {
        return;
      };
      let orig = active_origin.get_untracked();
      let ws_id = active_workspace_id.get_untracked();
      let label = if name.trim().is_empty() {
        t!("检查点")
      } else {
        name.trim()
      };
      if !ws_id.is_nil() && e2.is_workspace_encrypted(ws_id) {
        let cs_done = cs.clone();
        let e2_done = e2.clone();
        let cache_done = cache.clone();
        let id_map_done = id_map.clone();
        let load_done = load_prev.clone();
        let orig_done = orig.clone();
        let _ = create_e2ee_checkpoint(
          app_owner,
          cs.clone(),
          br.clone(),
          E2eeCheckpointTarget {
            origin: orig,
            ws_id,
            doc_id,
            label: label.to_string(),
          },
          Rc::new(move || {
            refresh_e2ee_cloud_versions(
              app_owner,
              cs_done.clone(),
              e2_done.clone(),
              orig_done.clone(),
              ws_id,
              doc_id,
              cache_done.clone(),
              id_map_done.clone(),
              snapshot_count,
              snapshots_sig,
              version_items_sig,
              Some(load_done.clone()),
            );
          }),
        );
        return;
      }
      if cloud.applies() {
        cloud.create(label.to_string());
        return;
      }
      match v.create_version_snapshot(&orig, doc_id, Some(label)) {
        Ok(()) => {
          ref_snaps(doc_id);
          let count = snapshot_count.get_untracked();
          export_preview.set(tf!(
            "版本快照已保存（共 {count} 个）",
            "Snapshot saved ({count} in total)"
          ));
          br.set_status_flash(t!("已保存检查点"));
        }
        Err(err) => cs.toast.show(tf!(
          "保存检查点失败：{err}",
          "Could not save the checkpoint: {err}"
        )),
      }
    })
  };

  let on_save_snapshot: Rc<dyn Fn()> = {
    let create = on_create_named_checkpoint.clone();
    Rc::new(move || create(t!("手动快照").to_string()))
  };

  let on_restore_version_by_id: Rc<dyn Fn(String)> = {
    let v = vault;
    let br = bridge;
    let docs = docs_store;
    let ref_snaps = refresh_snapshots;
    let cache = preview_cache;
    let e2 = e2ee;
    Rc::new(move |ver_id: String| {
      if reading_mode.get_untracked() {
        br.set_status_flash(t!("请先退出阅读模式再恢复版本"));
        return;
      }
      if cloud.restore(&ver_id) {
        version_modal_open.set(false);
        return;
      }
      let Some(doc_id) = active_doc.get_untracked() else {
        return;
      };
      let orig = active_origin.get_untracked();
      let ws_id = active_workspace_id.get_untracked();
      if !ws_id.is_nil() && e2.is_workspace_encrypted(ws_id) {
        if let Some(md) = cache.borrow().get(&ver_id).cloned() {
          docs.borrow_mut().insert(doc_id, md.clone());
          if br.is_crdt_synced() {
            br.replay_pending_markdown(&md);
          } else {
            br.load_markdown(&md);
          }
          version_modal_open.set(false);
          br.set_status_flash(t!("🔒 已恢复加密历史版本"));
        } else {
          br.set_status_flash(t!("未找到该加密版本内容"));
        }
        return;
      }
      match v.restore_version_markdown(&orig, doc_id, &ver_id) {
        Ok(md) => {
          docs.borrow_mut().insert(doc_id, md.clone());
          br.load_markdown(&md);
          // Links and the pages that link here are read again.
          docs_saved_gen.set(docs_saved_gen.get_untracked().wrapping_add(1));
          ref_snaps(doc_id);
          version_modal_open.set(false);
          br.set_status_flash(t!("已恢复历史版本"));
        }
        Err(e) => br.set_status_flash(tf!("恢复失败：{e}", "Could not restore: {e}")),
      }
    })
  };

  let on_restore_snapshot: Rc<dyn Fn(i64)> = {
    let id_map = snapshot_id_map;
    let restore_id = on_restore_version_by_id.clone();
    Rc::new(move |idx: i64| {
      let ver_id = id_map.borrow().get(idx as usize).cloned();
      if let Some(ver_id) = ver_id {
        restore_id(ver_id);
      }
    })
  };

  VersionHandlers {
    load_version_diff_preview,
    on_open_version_history,
    on_save_snapshot,
    on_create_named_checkpoint,
    on_restore_version_by_id,
    on_restore_snapshot,
  }
}

/// Fetch and decrypt `GET /api/workspaces/{ws}/documents/{doc}/e2ee/versions`
/// into memory for the Version History modal when viewing a cloud `e2ee_v1` doc.
#[allow(clippy::too_many_arguments)]
pub(crate) fn refresh_e2ee_cloud_versions(
  app_owner: Owner,
  cs: CloudSessionHandles,
  e2ee: E2eeAppState,
  origin: String,
  ws_id: Uuid,
  doc_id: Uuid,
  preview_cache: E2eeVersionPreviewCache,
  snapshot_id_map: Rc<RefCell<Vec<String>>>,
  snapshot_count: Signal<usize>,
  snapshots_sig: Signal<Vec<SnapshotEntry>>,
  version_items_sig: Signal<Vec<VersionHistoryItem>>,
  on_select_first: Option<Rc<dyn Fn(String)>>,
) {
  if !is_cloud_origin(&origin) || !cs.is_cloud_signed_in.get_untracked() || ws_id.is_nil() {
    return;
  }
  let mut conn = cs.cloud_connector.borrow().clone();
  app_owner.run(move || {
    spawn(async move {
      let res = with_auto_refresh(&mut conn, move |c| async move {
        c.list_e2ee_versions(ws_id, doc_id).await
      })
      .await;
      let Ok((entries, _)) = res else {
        return;
      };
      let mut snaps = Vec::new();
      let mut ids = Vec::new();
      let mut hist = Vec::new();
      let mut cache = preview_cache.borrow_mut();
      for entry in entries {
        let Ok((label_opt, md)) = e2ee
          .key_manager
          .decrypt_e2ee_version(&origin, ws_id, &entry)
        else {
          continue;
        };
        let id_str = entry.id.to_string();
        let dt_local: DateTime<Local> = DateTime::from(entry.created_at);
        let is_today = dt_local.date_naive() == Local::now().date_naive();
        let stamp = dt_local.format("%Y-%m-%d %H:%M").to_string();
        let label = label_opt.unwrap_or_else(|| t!("🔒 加密检查点").to_string());
        cache.insert(id_str.clone(), md);
        ids.push(id_str.clone());
        snaps.push(SnapshotEntry {
          id: entry.created_at.timestamp(),
          label: label.clone(),
          created_at: stamp.clone(),
        });
        hist.push(VersionHistoryItem {
          id: id_str,
          label,
          created_at: stamp,
          author: None,
          is_today,
          is_named: entry.is_named,
        });
      }
      drop(cache);
      let first_id = ids.first().cloned();
      snapshot_count.set(snaps.len());
      snapshots_sig.set(snaps);
      version_items_sig.set(hist);
      *snapshot_id_map.borrow_mut() = ids;
      if let (Some(fid), Some(cb)) = (first_id, on_select_first) {
        cb(fid);
      }
    });
  });
}

pub(crate) struct E2eeCheckpointTarget {
  pub(crate) origin: String,
  pub(crate) ws_id: Uuid,
  pub(crate) doc_id: Uuid,
  pub(crate) label: String,
}

/// Create an encrypted version checkpoint via `POST .../e2ee/versions` (cloud)
/// without writing plaintext snapshots to SQLite.
pub(crate) fn create_e2ee_checkpoint(
  app_owner: Owner,
  cs: CloudSessionHandles,
  bridge: Rc<MicaDocumentBridge>,
  target: E2eeCheckpointTarget,
  on_done: Rc<dyn Fn()>,
) -> bool {
  let E2eeCheckpointTarget {
    origin,
    ws_id,
    doc_id,
    label,
  } = target;
  let md = bridge.export_markdown();
  let doc = mica_client::doc_markdown::doc_from_markdown(&md, None);
  let Ok(req) = cs.e2ee_state.key_manager.prepare_create_e2ee_version(
    &origin,
    ws_id,
    doc_id,
    &doc,
    Some(&label),
  ) else {
    bridge.set_status_flash(t!("加密工作区已锁定，无法创建加密快照"));
    return false;
  };
  if is_cloud_origin(&origin) && cs.is_cloud_signed_in.get_untracked() {
    let mut conn = cs.cloud_connector.borrow().clone();
    let br_a = bridge.clone();
    app_owner.run(move || {
      spawn(async move {
        let res = with_auto_refresh(&mut conn, move |c| {
          let r = req.clone();
          async move { c.create_e2ee_version(ws_id, doc_id, &r).await }
        })
        .await;
        match res {
          Ok(_) => {
            on_done();
            br_a.set_status_flash(t!("🔒 已保存端到端加密检查点"));
          }
          Err(err) => {
            br_a.set_status_flash(tf!(
              "保存加密检查点失败：{err}",
              "Could not save the encrypted checkpoint: {err}"
            ));
          }
        }
      });
    });
    true
  } else {
    let _ = Utc::now();
    bridge.set_status_flash(t!("🔒 本地加密文档已更新密文缓存"));
    true
  }
}

/// Set one property of a cloud page that is not open in the main editor, from a
/// database table or board.
///
/// Encrypted pages have no server-side property path, so the edit is applied to
/// this device's cached CRDT copy and only the resulting update is sent. Without
/// a cached copy there is nothing to edit, and the user is asked to open the page.
///
/// Always checks `(auth_epoch, origin, ws_id)` across `await` and surfaces an
/// error toast if cloud persistence fails.
#[allow(clippy::too_many_arguments)]
pub(crate) fn save_page_property_to_cloud(
  cs: &CloudSessionHandles,
  e2ee: &E2eeAppState,
  toast_host: crate::toast::ToastHost,
  origin: String,
  ws_id: Uuid,
  doc_id: Uuid,
  key: String,
  value: PropertyValue,
) {
  if !is_cloud_origin(&origin) || !cs.is_cloud_signed_in.get_untracked() || ws_id.is_nil() {
    return;
  }
  let auth_epoch = cs.active_auth_epoch.get_untracked();
  let mut conn = cs.cloud_connector.borrow().clone();
  let cs_c = cs.clone();

  let sealed = if e2ee.is_workspace_encrypted(ws_id) {
    let change = |doc: &mut MicaDoc| set_doc_property(doc, &key, &value);
    match seal_cached_page_change(&cs.vault, e2ee, &origin, ws_id, doc_id, change) {
      Ok(Some(req)) => Some(req),
      Ok(None) => return,
      Err(message) => {
        toast_host.show(message);
        return;
      }
    }
  } else {
    None
  };
  let scope = (auth_epoch, origin.clone(), ws_id);
  cs.page_save_started(doc_id);
  cs.spawn_on_app(async move {
    let edit = Rc::new((key, value, sealed));
    let res = with_auto_refresh(&mut conn, move |c| {
      let edit = edit.clone();
      async move {
        match edit.as_ref() {
          (_, _, Some(req)) => c
            .push_e2ee_document_update(ws_id, doc_id, req)
            .await
            .map(|_| ()),
          (key, value, None) => c.set_document_property(ws_id, doc_id, key, value).await,
        }
      }
    })
    .await;
    cs_c.page_save_finished(&scope, doc_id);
    if cs_c.active_auth_epoch.get_untracked() != auth_epoch
      || cs_c.active_origin.get_untracked() != origin
      || cs_c.active_workspace_id.get_untracked() != ws_id
    {
      return;
    }
    if let Err(err) = res {
      toast_host.show(tf!(
        "云端属性同步失败：{err}",
        "Could not sync properties to the cloud: {err}"
      ));
    }
  });
}

/// Change this device's cached copy of an encrypted page and seal the update to
/// send. `Ok(None)` when `change` had nothing to do.
pub(crate) fn seal_cached_page_change(
  vault: &VaultStore,
  e2ee: &E2eeAppState,
  origin: &str,
  ws_id: Uuid,
  doc_id: Uuid,
  change: impl FnOnce(&mut MicaDoc) -> Option<Vec<u8>>,
) -> Result<Option<mica_api_types::e2ee::E2eePushUpdateRequest>, &'static str> {
  const LOCKED: &str = "加密工作区已锁定，无法同步此页修改到云端";
  const OPEN_FIRST: &str = "这台设备还没有该加密页面的内容，请先打开页面再修改";
  let km = &e2ee.key_manager;
  let mut doc = E2eeVaultBridge::load_doc_decrypted(vault, origin, ws_id, doc_id, km)
    .map_err(|_| t!(LOCKED))?
    .filter(|doc| doc.has_block(&doc.root_block_id()))
    .ok_or(t!(OPEN_FIRST))?;
  let Some(update) = change(&mut doc) else {
    return Ok(None);
  };
  let client_op_id = Uuid::new_v4();
  let (key_epoch, ciphertext_b64) = km
    .encrypt_doc_update_b64(origin, ws_id, doc_id, client_op_id, &update)
    .map_err(|_| t!(LOCKED))?;
  // Same CRDT lineage plus our own update. If the push fails, the next time the
  // page opens the sync engine finds this edit missing upstream and sends it.
  let _ = E2eeVaultBridge::save_doc_ciphertext(vault, origin, ws_id, doc_id, &doc, km);
  Ok(Some(mica_api_types::e2ee::E2eePushUpdateRequest {
    key_epoch,
    client_op_id,
    ciphertext_b64,
    added_file_ids: Some(mica_sync::e2ee::extract_doc_file_ids(&doc)),
  }))
}

#[cfg(test)]
mod tests {
  use super::*;

  /// Blob GC deletes images nobody declares, and these edits declared none.
  #[test]
  fn a_background_edit_declares_the_images_of_the_page() {
    let runtime = nsh_core::element::Runtime::default();
    let _guard = runtime.enter();
    let vault = VaultStore::in_memory();
    let keys = mica_client::E2eeKeyManager::in_memory();
    let (origin, ws, doc_id) = ("https://mica.test::u1", Uuid::new_v4(), Uuid::new_v4());
    let key = mica_crypto::WorkspaceMasterKey::generate();
    keys.install_key(origin, ws, 1, key, false).unwrap();
    let doc = mica_client::doc_markdown::doc_from_markdown("Text", None);
    E2eeVaultBridge::save_doc_ciphertext(&vault, origin, ws, doc_id, &doc, &keys).unwrap();

    let file = Uuid::new_v4();
    let edit = |doc: &mut MicaDoc| {
      let before = doc.state_vector();
      let mut image = mica_core::Block::new("img", "image");
      image.data = serde_json::json!({ "file_id": file });
      doc.insert_block(&doc.root_block_id(), 1, &image);
      doc.encode_diff(&before).ok()
    };
    let e2ee = E2eeAppState::new(keys);
    let sealed = seal_cached_page_change(&vault, &e2ee, origin, ws, doc_id, edit);
    assert_eq!(sealed.unwrap().unwrap().added_file_ids, Some(vec![file]));
  }
}
