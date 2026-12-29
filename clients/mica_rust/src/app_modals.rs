//! Extracted root application modal/dialog state builders and pure view/tree
//! helpers (`ShareDialogState`, AI dialogs, workspace switcher callbacks, version
//! formatting, backlinks computation, and startup helpers) keeping `lib.rs` concise.

use crate::i18n::{t, tf};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

use chrono::{DateTime, Local, Utc};
use mica_api_types::View;
use mica_client::PageTreeModel;
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
use nsh_core::desktop::{TitleBarOptions, TitleBarStyle, WindowAttributes};
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
use nsh_core::element::desktop::current_window;
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
use nsh_core::geometry::px;
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::{
  APP_VERSION, WorkspaceEntry,
  ai_dialog::{self, InlineAiPhase, InlineAiState},
  app_menu::AccountMenuState,
  cloud_sync::{self, CloudSessionHandles},
  editor_bridge::MicaDocumentBridge,
  net::{CloudConfig, CloudConnector},
  right_sidebar::{BacklinkEntry, SnapshotEntry},
  share_dialog::{ShareDialogState, ShareMeta},
  sidebar::WorkspaceSwitcherCallbacks,
  storage::{DEFAULT_ORIGIN, VaultStore},
  transfer::ArchiveExportFormat,
  version_history::{
    VersionGroup, VersionHistoryItem, VersionHistoryState, format_version_stamp_now,
  },
  world_switcher::WorldSwitcherState,
};

pub(crate) fn configure_hidden_title_bar() {
  #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
  {
    let window = current_window();
    let mut tb = TitleBarOptions::default();
    tb.style = TitleBarStyle::Hidden;
    tb.height = Some(px(34.0));
    let mut attrs = WindowAttributes::default();
    attrs.title_bar = Some(tb);
    window.set(attrs);
  }
}

/// Writes a non-empty startup receipt once the root window produces its first
/// non-zero layout frame when `MICA_STARTUP_PROBE_FILE` is set by installer /
/// release canary smoke harnesses.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn record_startup_probe_once() {
  static PROBE_WRITTEN: std::sync::Once = std::sync::Once::new();
  PROBE_WRITTEN.call_once(|| {
    if let Some(path) = std::env::var_os("MICA_STARTUP_PROBE_FILE")
      && !path.is_empty()
    {
      let path = std::path::PathBuf::from(path);
      if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
      }
      let _ = std::fs::write(&path, format!("Mica {APP_VERSION}\n"));
    }
  });
}

/// What an unnamed, automatic version is called.
pub(crate) const AUTO_VERSION_LABEL: &str = "自动快照";

pub(crate) fn format_version_entries(
  vault: &VaultStore,
  origin: &str,
  doc_id: Uuid,
) -> (Vec<SnapshotEntry>, Vec<String>, Vec<VersionHistoryItem>) {
  format_version_rows(vault.list_versions(origin, doc_id))
}

/// Timeline rows `(id, label, created_at_ms)`, newest first, for the sidebar list
/// and the Version History dialog.
pub(crate) fn format_version_rows(
  raw: Vec<(String, String, i64)>,
) -> (Vec<SnapshotEntry>, Vec<String>, Vec<VersionHistoryItem>) {
  let mut entries = Vec::with_capacity(raw.len());
  let mut ids = Vec::with_capacity(raw.len());
  let mut history_items = Vec::with_capacity(raw.len());
  for (idx, (ver_id, label, ts_ms)) in raw.into_iter().enumerate() {
    let dt_iso = DateTime::from_timestamp_millis(ts_ms)
      .map(|d| d.to_rfc3339())
      .unwrap_or_default();
    let (group, stamp) = if ts_ms > 0 {
      format_version_stamp_now(&dt_iso)
    } else {
      (VersionGroup::Today, t!("刚刚").to_string())
    };
    let created_short = if ts_ms > 0 {
      DateTime::from_timestamp_millis(ts_ms)
        .map(|dt| dt.with_timezone(&Local).format("%m/%d %H:%M").to_string())
        .unwrap_or_else(|| t!("刚刚").to_string())
    } else {
      t!("刚刚").to_string()
    };
    let is_named = !label.is_empty() && label != AUTO_VERSION_LABEL;
    entries.push(SnapshotEntry {
      id: idx as i64,
      label: label.clone(),
      created_at: created_short,
    });
    history_items.push(VersionHistoryItem {
      id: ver_id.clone(),
      label: if is_named { label } else { stamp.clone() },
      is_named,
      created_at: stamp,
      author: None,
      is_today: matches!(group, VersionGroup::Today),
    });
    ids.push(ver_id);
  }
  (entries, ids, history_items)
}

pub(crate) fn collect_all_views(tree: &PageTreeModel) -> (Vec<View>, Vec<View>) {
  let mut live = Vec::new();
  let mut trashed = Vec::new();
  for row in tree.all_live_rows() {
    if let Some(v) = tree.get(row.view_id).cloned() {
      live.push(v);
    }
  }
  for v in tree.trashed_views() {
    trashed.push(v.clone());
  }
  (live, trashed)
}

pub(crate) fn compute_backlinks_for(
  tree: &PageTreeModel,
  docs: &HashMap<Uuid, String>,
  target_doc: Option<Uuid>,
  target_title: &str,
) -> Vec<BacklinkEntry> {
  let Some(target_id) = target_doc else {
    return Vec::new();
  };
  let rows = tree.all_live_rows();
  let view_link = rows
    .iter()
    .find(|r| !r.is_folder && r.object_id == target_id)
    .map(|r| format!("mica://page/{}", r.view_id));
  let doc_link = format!("mica://page/{target_id}");
  let wiki_needle = if target_title.trim().is_empty() {
    None
  } else {
    Some(format!("[[{}]]", target_title.trim()))
  };
  let mut out = Vec::new();
  for row in rows {
    if row.is_folder || row.object_id == target_id {
      continue;
    }
    if let Some(body) = docs.get(&row.object_id) {
      let matches_id =
        body.contains(&doc_link) || view_link.as_ref().is_some_and(|link| body.contains(link));
      let matches_wiki = wiki_needle
        .as_ref()
        .is_some_and(|w| body.contains(w.as_str()));
      if matches_id || matches_wiki {
        out.push(BacklinkEntry {
          doc_id: row.object_id,
          title: row.name,
        });
      }
    }
  }
  out
}

pub(crate) fn resolve_ancestor_folders(tree: &PageTreeModel, doc_id: Uuid) -> Vec<(Uuid, String)> {
  let rows = tree.all_live_rows();
  let Some(page) = rows.iter().find(|r| !r.is_folder && r.object_id == doc_id) else {
    return Vec::new();
  };
  let mut ancestors = Vec::new();
  let mut cursor = page.parent_view_id;
  let mut seen = std::collections::HashSet::new();
  while let Some(pid) = cursor {
    if !seen.insert(pid) {
      break;
    }
    let Some(folder) = tree.get(pid) else {
      break;
    };
    if !folder.is_deleted && folder.object_type == "folder" {
      let label = if folder.name.trim().is_empty() {
        t!("未命名文件夹").to_string()
      } else {
        folder.name.trim().to_string()
      };
      ancestors.push((folder.id, label));
    }
    cursor = folder.parent_view_id;
  }
  ancestors.reverse();
  ancestors
}

pub(crate) fn resolve_parent_folder_name(tree: &PageTreeModel, doc_id: Uuid) -> Option<String> {
  let ancestors = resolve_ancestor_folders(tree, doc_id);
  if ancestors.is_empty() {
    None
  } else {
    Some(
      ancestors
        .into_iter()
        .map(|(_, name)| name)
        .collect::<Vec<_>>()
        .join(" > "),
    )
  }
}

pub(crate) fn make_view(
  ws_id: Uuid,
  object_id: Uuid,
  name: &str,
  object_type: &str,
  parent_view_id: Option<Uuid>,
  position: &str,
) -> View {
  let now = Utc::now();
  View {
    id: if object_type == "folder" {
      object_id
    } else {
      Uuid::new_v4()
    },
    workspace_id: ws_id,
    object_id,
    name: name.to_string(),
    object_type: object_type.to_string(),
    icon: None,
    parent_view_id,
    position: position.to_string(),
    is_deleted: false,
    created_by: Uuid::nil(),
    created_at: now,
    updated_at: now,
    state_bytes: None,
    encrypted_meta: None,
  }
}

pub(crate) struct ShareModalCtx {
  pub(crate) app_owner: Owner,
  pub(crate) cloud_connector: Rc<RefCell<CloudConnector>>,
  pub(crate) active_origin: Signal<String>,
  pub(crate) active_workspace_id: Signal<Uuid>,
  pub(crate) active_doc: Signal<Option<Uuid>>,
  pub(crate) is_cloud_signed_in: Signal<bool>,
  pub(crate) server_url: Signal<String>,
  pub(crate) open: Signal<bool>,
  pub(crate) loading: Signal<bool>,
  pub(crate) busy: Signal<bool>,
  pub(crate) shared: Signal<bool>,
  pub(crate) token: Signal<Option<String>>,
  pub(crate) meta: Signal<ShareMeta>,
  pub(crate) error: Signal<Option<String>>,
  /// `Some(view_id)` when sharing a folder; `None` when sharing `active_doc`.
  pub(crate) target_folder: Signal<Option<Uuid>>,
}

/// Open the public share dialog for either the active page (`target_folder = None`)
/// or a specific folder view (`target_folder = Some(view_id)`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn open_share_dialog_for(
  app_owner: Owner,
  cloud_connector: Rc<RefCell<CloudConnector>>,
  e2ee_state: &crate::e2ee_views::E2eeAppState,
  active_origin: Signal<String>,
  active_workspace_id: Signal<Uuid>,
  active_doc: Signal<Option<Uuid>>,
  is_cloud_signed_in: Signal<bool>,
  open: Signal<bool>,
  loading: Signal<bool>,
  busy: Signal<bool>,
  shared: Signal<bool>,
  token: Signal<Option<String>>,
  meta: Signal<ShareMeta>,
  error: Signal<Option<String>>,
  target_folder: Signal<Option<Uuid>>,
  fetch_gen: Signal<u64>,
  folder_view_id: Option<Uuid>,
) {
  target_folder.set(folder_view_id);
  error.set(None);
  busy.set(false);
  shared.set(false);
  token.set(None);
  meta.set(ShareMeta::default());
  open.set(true);
  if e2ee_state.is_workspace_encrypted(active_workspace_id.get_untracked()) {
    loading.set(false);
    error.set(Some(
      t!("端到端加密工作区不支持公开分享，以保护您的数据隐私。").to_string(),
    ));
    return;
  }
  let orig = active_origin.get_untracked();
  if !cloud_sync::is_cloud_origin(&orig) || !is_cloud_signed_in.get_untracked() {
    loading.set(false);
    error.set(Some(
      t!("公开分享仅支持云端工作区，请先登录云端账号。").to_string(),
    ));
    return;
  }
  let target_id = match folder_view_id {
    Some(fid) => Some(fid),
    None => active_doc.get_untracked(),
  };
  if let Some(tid) = target_id {
    let ws_id = active_workspace_id.get_untracked();
    let epoch = fetch_gen.get_untracked().wrapping_add(1);
    fetch_gen.set(epoch);
    loading.set(true);
    app_owner.run(move || {
      spawn(async move {
        let mut conn = cloud_connector.borrow().clone();
        let res = cloud_sync::with_auto_refresh(&mut conn, move |c| async move {
          if folder_view_id.is_some() {
            c.get_folder_share(ws_id, tid).await
          } else {
            c.get_share(ws_id, tid).await
          }
        })
        .await;
        if fetch_gen.get_untracked() != epoch {
          return;
        }
        loading.set(false);
        if active_origin.get_untracked() != orig
          || target_folder.get_untracked() != folder_view_id
          || (folder_view_id.is_none() && active_doc.get_untracked() != Some(tid))
        {
          return;
        }
        match res {
          Ok((st, _)) => {
            shared.set(st.shared);
            token.set(st.token);
            meta.set(ShareMeta {
              slug: st.slug,
              has_password: st.has_password,
              expires_at: st.expires_at,
            });
            error.set(None);
          }
          Err(e) => error.set(Some(e)),
        }
      });
    });
  }
}

pub(crate) fn build_share_dialog_state(ctx: ShareModalCtx) -> ShareDialogState {
  let ShareModalCtx {
    app_owner,
    cloud_connector,
    active_origin,
    active_workspace_id,
    active_doc,
    is_cloud_signed_in,
    server_url,
    open,
    loading,
    busy,
    shared,
    token,
    meta,
    error,
    target_folder,
  } = ctx;
  let cc_for_opts = cloud_connector.clone();
  ShareDialogState {
    open,
    loading,
    busy,
    shared,
    token,
    meta,
    origin: server_url,
    error,
    on_toggle_public: {
      let toggle_gen = signal(0u64);
      Rc::new(move |enable: bool| {
        let orig = active_origin.get_untracked();
        if !cloud_sync::is_cloud_origin(&orig) || !is_cloud_signed_in.get_untracked() {
          error.set(Some(
            t!("公开分享仅支持云端工作区，请先登录云端账号。").to_string(),
          ));
          return;
        }
        let folder_id = target_folder.get_untracked();
        let target_id = match folder_id {
          Some(fid) => Some(fid),
          None => active_doc.get_untracked(),
        };
        let Some(tid) = target_id else {
          return;
        };
        let ws = active_workspace_id.get_untracked();
        let cc_a = cloud_connector.clone();
        let epoch = toggle_gen.get_untracked().wrapping_add(1);
        toggle_gen.set(epoch);
        busy.set(true);
        error.set(None);
        app_owner.run(move || {
          spawn(async move {
            let mut conn = cc_a.borrow().clone();
            let res = cloud_sync::with_auto_refresh(&mut conn, move |c| async move {
              if folder_id.is_some() {
                if enable {
                  c.create_folder_share(ws, tid).await
                } else {
                  c.delete_folder_share(ws, tid)
                    .await
                    .map(|_| crate::net::ShareState::default())
                }
              } else if enable {
                c.create_share(ws, tid).await
              } else {
                c.delete_share(ws, tid)
                  .await
                  .map(|_| crate::net::ShareState::default())
              }
            })
            .await;
            if toggle_gen.get_untracked() != epoch {
              return;
            }
            busy.set(false);
            if active_origin.get_untracked() != orig
              || target_folder.get_untracked() != folder_id
              || (folder_id.is_none() && active_doc.get_untracked() != Some(tid))
            {
              return;
            }
            match res {
              Ok((st, _)) => {
                shared.set(st.shared);
                token.set(st.token);
                meta.set(ShareMeta {
                  slug: st.slug,
                  has_password: st.has_password,
                  expires_at: st.expires_at,
                });
                error.set(None);
              }
              Err(e) => error.set(Some(e)),
            }
          });
        });
      })
    },
    on_update_options: {
      let update_gen = signal(0u64);
      Rc::new(move |opts: crate::net::ShareUpdateOptions| {
        let orig = active_origin.get_untracked();
        if !cloud_sync::is_cloud_origin(&orig) || !is_cloud_signed_in.get_untracked() {
          return;
        }
        let folder_id = target_folder.get_untracked();
        let target_id = match folder_id {
          Some(fid) => Some(fid),
          None => active_doc.get_untracked(),
        };
        let Some(tid) = target_id else {
          return;
        };
        let ws = active_workspace_id.get_untracked();
        let cc_a = cc_for_opts.clone();
        let epoch = update_gen.get_untracked().wrapping_add(1);
        update_gen.set(epoch);
        busy.set(true);
        error.set(None);
        app_owner.run(move || {
          spawn(async move {
            let mut conn = cc_a.borrow().clone();
            let res = cloud_sync::with_auto_refresh(&mut conn, move |c| {
              let o = opts.clone();
              async move {
                if folder_id.is_some() {
                  c.update_folder_share(ws, tid, &o).await
                } else {
                  c.update_share(ws, tid, &o).await
                }
              }
            })
            .await;
            if update_gen.get_untracked() != epoch {
              return;
            }
            busy.set(false);
            match res {
              Ok((st, _)) => {
                shared.set(st.shared);
                token.set(st.token);
                meta.set(ShareMeta {
                  slug: st.slug,
                  has_password: st.has_password,
                  expires_at: st.expires_at,
                });
                error.set(None);
              }
              Err(e) => error.set(Some(e)),
            }
          });
        });
      })
    },
    on_close: Rc::new(move || open.set(false)),
  }
}

pub(crate) struct AiDialogsCtx {
  pub(crate) app_owner: Owner,
  pub(crate) cloud_connector: Rc<RefCell<CloudConnector>>,
  pub(crate) bridge: Rc<MicaDocumentBridge>,
  pub(crate) inline_ai_open: Signal<bool>,
  pub(crate) inline_ai_prompt: Signal<String>,
  pub(crate) inline_ai_context: Signal<String>,
  pub(crate) inline_ai_allow_replace: Signal<bool>,
  pub(crate) inline_ai_output: Signal<String>,
  pub(crate) inline_ai_phase: Signal<InlineAiPhase>,
  pub(crate) inline_ai_error: Signal<Option<String>>,
}

pub(crate) fn build_inline_ai_state(ctx: AiDialogsCtx) -> InlineAiState {
  let AiDialogsCtx {
    app_owner,
    cloud_connector,
    bridge,
    inline_ai_open,
    inline_ai_prompt,
    inline_ai_context,
    inline_ai_allow_replace,
    inline_ai_output,
    inline_ai_phase,
    inline_ai_error,
  } = ctx;

  InlineAiState {
    open: inline_ai_open,
    prompt: inline_ai_prompt,
    context_text: inline_ai_context,
    allow_replace: inline_ai_allow_replace,
    output: inline_ai_output,
    phase: inline_ai_phase,
    error: inline_ai_error,
    on_generate: {
      let cc = cloud_connector;
      let ai_gen = signal(0u64);
      Rc::new(move |prompt: String, ctx_text: String| {
        let epoch = ai_gen.get_untracked().wrapping_add(1);
        ai_gen.set(epoch);
        inline_ai_phase.set(InlineAiPhase::Running);
        inline_ai_error.set(None);
        let full = if ctx_text.is_empty() {
          prompt
        } else {
          tf!(
            "{prompt}\n\n原文：\n{ctx_text}",
            "{prompt}\n\nText:\n{ctx_text}"
          )
        };
        let conn = cc.borrow().clone();
        app_owner.run(move || {
          spawn(async move {
            let res = conn
              .stream_ai_prompt(ai_dialog::K_AI_REWRITE_SYSTEM, &full)
              .await;
            if ai_gen.get_untracked() != epoch {
              return;
            }
            match res {
              Ok(out) => {
                inline_ai_output.set(out);
                inline_ai_phase.set(InlineAiPhase::Succeeded);
              }
              Err(e) => {
                inline_ai_error.set(Some(e));
                inline_ai_phase.set(InlineAiPhase::Failed);
              }
            }
          });
        });
      })
    },
    on_insert_below: {
      let br = bridge.clone();
      Rc::new(move |md: String| {
        br.insert_custom_block("paragraph", md.trim(), None);
        inline_ai_open.set(false);
      })
    },
    on_replace_selection: {
      let br = bridge;
      Rc::new(move |md: String| {
        br.insert_custom_block("paragraph", md.trim(), None);
        inline_ai_open.set(false);
      })
    },
    on_close: Rc::new(move || inline_ai_open.set(false)),
  }
}

pub(crate) struct WsSwitcherCtx {
  pub(crate) vault: Rc<VaultStore>,
  pub(crate) cloud_session: Rc<CloudSessionHandles>,
  pub(crate) workspaces: Signal<Vec<WorkspaceEntry>>,
  pub(crate) active_origin: Signal<String>,
  pub(crate) active_workspace_id: Signal<Uuid>,
  pub(crate) workspace_name: Signal<String>,
  pub(crate) workspace_menu_open: Signal<bool>,
  pub(crate) is_cloud_signed_in: Signal<bool>,
  pub(crate) on_switch_workspace: Rc<dyn Fn(WorkspaceEntry)>,
  pub(crate) on_open_create_e2ee: Rc<dyn Fn(String)>,
  pub(crate) export_workspace_zip: Rc<dyn Fn(Option<Uuid>, ArchiveExportFormat)>,
  pub(crate) on_import_files_picker: Rc<dyn Fn(Option<Uuid>)>,
  pub(crate) on_import_folder_picker: Rc<dyn Fn(Option<Uuid>)>,
  pub(crate) on_import_zip_picker: Rc<dyn Fn(Option<Uuid>, bool)>,
}

pub(crate) fn build_ws_switcher_callbacks(ctx: WsSwitcherCtx) -> Rc<WorkspaceSwitcherCallbacks> {
  let WsSwitcherCtx {
    vault,
    cloud_session,
    workspaces,
    active_origin,
    active_workspace_id,
    workspace_name,
    workspace_menu_open,
    is_cloud_signed_in,
    on_switch_workspace,
    on_open_create_e2ee,
    export_workspace_zip,
    on_import_files_picker,
    on_import_folder_picker,
    on_import_zip_picker,
  } = ctx;

  Rc::new(WorkspaceSwitcherCallbacks {
    on_select: {
      let sw = on_switch_workspace.clone();
      Rc::new(move |id: Uuid| {
        if let Some(entry) = workspaces.get_untracked().into_iter().find(|w| w.id == id) {
          sw(entry);
        }
      })
    },
    on_create: {
      let sw = on_switch_workspace.clone();
      let v = vault.clone();
      let cs = cloud_session.clone();
      Rc::new(move |name: String| {
        let cur_orig = active_origin.get_untracked();
        if cloud_sync::is_cloud_origin(&cur_orig) && is_cloud_signed_in.get_untracked() {
          workspace_menu_open.set(false);
          cs.create_cloud_workspace(cur_orig, name);
          return;
        }
        let id = Uuid::new_v4();
        let origin = DEFAULT_ORIGIN.to_string();
        let _ = v.save_workspace_name(&origin, id, &name);
        let entry = WorkspaceEntry {
          id,
          name,
          origin,
          page_count: None,
          can_write_documents: true,
        };
        let mut all = workspaces.get_untracked();
        all.push(entry.clone());
        workspaces.set(all);
        sw(entry);
      })
    },
    on_open_create_e2ee,
    on_rename: {
      let v = vault.clone();
      let cs = cloud_session.clone();
      Rc::new(move |id: Uuid, next_name: String| {
        let mut all = workspaces.get_untracked();
        for w in &mut all {
          if w.id == id {
            let _ = v.save_workspace_name(&w.origin, id, &next_name);
            w.name = next_name.clone();
          }
        }
        workspaces.set(all);
        let name_req = next_name.clone();
        cs.spawn_cloud_op("云端重命名工作区", move |c| {
          let name_req = name_req.clone();
          async move { c.update_workspace(id, &name_req).await }
        });
        if active_workspace_id.get_untracked() == id {
          workspace_name.set(next_name);
        }
      })
    },
    on_export_backup: {
      let exp = export_workspace_zip.clone();
      Rc::new(move |ws_id: Uuid| exp(Some(ws_id), ArchiveExportFormat::BackupMicaZip))
    },
    on_export_markdown: {
      Rc::new(move |ws_id: Uuid| {
        export_workspace_zip(Some(ws_id), ArchiveExportFormat::MarkdownZip)
      })
    },
    on_import_files: Rc::new(move |_| on_import_files_picker(None)),
    on_import_folder: Rc::new(move |_| on_import_folder_picker(None)),
    on_delete: {
      let sw = on_switch_workspace;
      let v = vault;
      let cs = cloud_session;
      Rc::new(move |id: Uuid| {
        let mut all = workspaces.get_untracked();
        if all.len() <= 1 {
          return;
        }
        if let Some(target) = all.iter().find(|w| w.id == id) {
          let _ = v.delete_workspace(&target.origin, id);
        }
        cs.spawn_cloud_op("云端删除工作区", move |c| async move {
          c.delete_workspace(id).await
        });
        all.retain(|w| w.id != id);
        let next = all[0].clone();
        workspaces.set(all);
        if active_workspace_id.get_untracked() == id {
          sw(next);
        }
      })
    },
    on_import_workspace_zip: {
      let imp = on_import_zip_picker.clone();
      Rc::new(move || imp(None, false))
    },
    on_import_workspace_notion: Rc::new(move || on_import_zip_picker(None, true)),
    on_close: Rc::new(move || workspace_menu_open.set(false)),
  })
}

pub(crate) struct WorldAccountCtx {
  pub(crate) app_owner: Owner,
  pub(crate) vault: Rc<VaultStore>,
  pub(crate) cloud_session: CloudSessionHandles,
  pub(crate) allow_local: bool,
  pub(crate) dark_mode: Signal<bool>,
  pub(crate) is_cloud_signed_in: Signal<bool>,
  pub(crate) account_name: Signal<String>,
  pub(crate) account_email: Signal<String>,
  pub(crate) account_avatar_url: Signal<Option<String>>,
  pub(crate) account_menu_open: Signal<bool>,
  pub(crate) world_switcher_open: Signal<bool>,
  pub(crate) world_can_close: Signal<bool>,
  pub(crate) world_start_in_auth: Signal<bool>,
  pub(crate) world_active_origin: Signal<String>,
  pub(crate) known_servers_sig: Signal<Vec<String>>,
  pub(crate) signed_in_origins_sig: Signal<Vec<(String, String)>>,
  pub(crate) selected_cloud_origin: Signal<String>,
  pub(crate) server_url: Signal<String>,
  pub(crate) world_health_status: Signal<String>,
  pub(crate) world_busy: Signal<bool>,
  pub(crate) world_error: Signal<String>,
  pub(crate) world_info: Signal<String>,
  pub(crate) probe_gen: Signal<u64>,
  pub(crate) auth_gen: Signal<u64>,
  pub(crate) update_status: Signal<String>,
  pub(crate) on_open_settings: Rc<dyn Fn()>,
  pub(crate) on_open_usage_stats: Rc<dyn Fn()>,
  pub(crate) run_check_update: Rc<dyn Fn(bool)>,
  pub(crate) settings_modal_open: Signal<bool>,
  pub(crate) do_cloud_logout: Rc<dyn Fn()>,
  pub(crate) do_cloud_login: Rc<dyn Fn(String, String, String)>,
}

pub(crate) fn build_world_and_account_states(
  ctx: WorldAccountCtx,
) -> (AccountMenuState, WorldSwitcherState) {
  let WorldAccountCtx {
    app_owner,
    vault,
    cloud_session,
    allow_local,
    dark_mode,
    is_cloud_signed_in,
    account_name,
    account_email,
    account_avatar_url,
    account_menu_open,
    world_switcher_open,
    world_can_close,
    world_start_in_auth,
    world_active_origin,
    known_servers_sig,
    signed_in_origins_sig,
    selected_cloud_origin,
    server_url,
    world_health_status,
    world_busy,
    world_error,
    world_info,
    probe_gen,
    auth_gen,
    update_status,
    on_open_settings,
    on_open_usage_stats,
    run_check_update,
    settings_modal_open,
    do_cloud_logout,
    do_cloud_login,
  } = ctx;

  let on_enter_local_world: Rc<dyn Fn()> = {
    let cs = cloud_session.clone();
    Rc::new(move || {
      settings_modal_open.set(false);
      account_menu_open.set(false);
      let cs_run = cs.clone();
      app_owner.run(move || cs_run.switch_to_local());
      world_start_in_auth.set(false);
      world_switcher_open.set(false);
    })
  };

  let on_enter_signed_in_world: Rc<dyn Fn(String)> = {
    let cs = cloud_session.clone();
    Rc::new(move |origin: String| {
      let cs_run = cs.clone();
      app_owner.run(move || cs_run.enter_origin(origin, true));
    })
  };

  let account_menu_state = AccountMenuState {
    allow_local,
    is_local: signal(allow_local),
    is_signed_in: is_cloud_signed_in,
    show_cloud_signin: signal(true),
    display_name: account_name,
    email: account_email,
    avatar_url: account_avatar_url,
    active_origin: world_active_origin,
    signed_in_origins: signed_in_origins_sig,
    app_version: APP_VERSION,
    update_status,
    on_open_settings,
    on_open_usage_stats: Some(on_open_usage_stats),
    on_enter_local: on_enter_local_world.clone(),
    on_enter_signed_in: on_enter_signed_in_world.clone(),
    on_switch_world: Rc::new(move || {
      account_menu_open.set(false);
      world_error.set(String::new());
      world_info.set(String::new());
      world_start_in_auth.set(false);
      world_switcher_open.set(true);
    }),
    on_check_update: Rc::new(move || run_check_update(true)),
    on_sign_out: do_cloud_logout,
    on_sign_in: Rc::new(move || {
      account_menu_open.set(false);
      world_start_in_auth.set(true);
      world_switcher_open.set(true);
    }),
  };
  {
    let is_loc = account_menu_state.is_local;
    effect(move || {
      is_loc.set(allow_local && !is_cloud_signed_in.get());
    });
  }

  let on_probe_server: Rc<dyn Fn(String)> = Rc::new(move |origin: String| {
    let epoch = probe_gen.get_untracked().wrapping_add(1);
    probe_gen.set(epoch);
    world_health_status.set("checking".to_string());
    let origin_req = origin.clone();
    app_owner.run(move || {
      spawn(async move {
        let conn = CloudConnector::new(CloudConfig {
          server_url: origin_req,
          access_token: None,
          email: None,
        });
        let ok = conn.check_health().await.is_ok();
        if probe_gen.get_untracked() != epoch {
          return;
        }
        world_health_status.set(if ok { "reachable" } else { "unreachable" }.to_string());
      });
    });
  });
  {
    let probe = on_probe_server.clone();
    effect(move || {
      if world_switcher_open.get() {
        let sel = selected_cloud_origin.get_untracked();
        let origin = if !sel.trim().is_empty() {
          sel
        } else {
          known_servers_sig
            .get_untracked()
            .first()
            .cloned()
            .unwrap_or_default()
        };
        if !origin.trim().is_empty() {
          probe(origin);
        }
      }
    });
  }

  let world_state = WorldSwitcherState {
    open: world_switcher_open,
    can_close: world_can_close,
    allow_local,
    initial_auth_view: world_start_in_auth,
    dark_mode,
    app_version: APP_VERSION,
    active_origin: world_active_origin,
    servers: known_servers_sig,
    signed_in_origins: signed_in_origins_sig,
    selected_cloud_origin,
    health_status: world_health_status,
    busy: world_busy,
    error_msg: world_error,
    info_msg: world_info,
    on_close: Rc::new(move || {
      world_start_in_auth.set(false);
      world_switcher_open.set(false);
    }),
    on_enter_local: on_enter_local_world,
    on_select_server: Rc::new(move |origin: String| {
      selected_cloud_origin.set(origin.clone());
      server_url.set(origin);
    }),
    on_probe_server,
    on_add_server: {
      let v = vault.clone();
      Rc::new(move |url: String| {
        let mut list = known_servers_sig.get_untracked();
        if list.iter().any(|s| s == &url) {
          return Err(t!("这台服务器已经在列表里了").to_string());
        }
        list.push(url);
        let _ = v.set_known_servers(&list);
        known_servers_sig.set(list);
        Ok(())
      })
    },
    on_remove_server: {
      let v = vault;
      Rc::new(move |url: String| {
        let mut list = known_servers_sig.get_untracked();
        list.retain(|s| s != &url);
        let _ = v.set_known_servers(&list);
        let _ = v.clear_server_credential(&url);
        known_servers_sig.set(list);
        let mut creds = signed_in_origins_sig.get_untracked();
        creds.retain(|(o, _)| o != &url);
        signed_in_origins_sig.set(creds);
      })
    },
    on_enter_signed_in: on_enter_signed_in_world,
    on_login: do_cloud_login,
    on_register: {
      let cs = cloud_session;
      Rc::new(
        move |url: String, email: String, display_name: String, password: String| {
          let cs_run = cs.clone();
          app_owner.run(move || cs_run.register(url, email, display_name, password));
        },
      )
    },
    on_forgot_password: Rc::new(move |url: String, email: String| {
      let epoch = auth_gen.get_untracked().wrapping_add(1);
      auth_gen.set(epoch);
      world_busy.set(true);
      world_error.set(String::new());
      world_info.set(String::new());
      app_owner.run(move || {
        spawn(async move {
          let conn = CloudConnector::new(CloudConfig {
            server_url: url,
            access_token: None,
            email: None,
          });
          let outcome = conn.forgot_password(&email).await;
          if auth_gen.get_untracked() != epoch {
            return;
          }
          match outcome {
            Ok(()) => world_info.set(t!("重置密码邮件已发送，请检查收件箱。").to_string()),
            Err(e) => world_error.set(e),
          }
          world_busy.set(false);
        });
      });
    }),
  };

  (account_menu_state, world_state)
}

pub(crate) struct VersionHistoryCtx {
  pub(crate) open: Signal<bool>,
  pub(crate) items: Signal<Vec<VersionHistoryItem>>,
  pub(crate) selected_id: Signal<Option<String>>,
  pub(crate) current_md: Signal<String>,
  pub(crate) prev_md: Signal<Option<String>>,
  pub(crate) loading: Signal<bool>,
  pub(crate) preview_loading: Signal<bool>,
  pub(crate) error: Signal<Option<String>>,
  pub(crate) on_select: Rc<dyn Fn(String)>,
  pub(crate) on_create_checkpoint: Rc<dyn Fn(String)>,
  pub(crate) on_restore: Rc<dyn Fn(String)>,
}

pub(crate) fn build_version_history_state(ctx: VersionHistoryCtx) -> VersionHistoryState {
  let VersionHistoryCtx {
    open,
    items,
    selected_id,
    current_md,
    prev_md,
    loading,
    preview_loading,
    error,
    on_select,
    on_create_checkpoint,
    on_restore,
  } = ctx;
  VersionHistoryState {
    open,
    items,
    selected_id,
    current_md,
    prev_md,
    loading,
    preview_loading,
    error,
    on_select,
    on_create_checkpoint,
    on_restore,
    on_close: Rc::new(move || open.set(false)),
  }
}

pub(crate) const STARTER_MARKDOWN: &str = "\
# 欢迎使用 Mica

这是一个 100% 全栈纯 Rust 知识库与无限白板工作区，支持本地离线 SQLite 存储与云端 CRDT 同步。

## 核心能力

- 原生富文本块编辑：跨块鼠标拖选、多块框选、回车分块、行首退格合并、`Ctrl+A` 全选与原位中文 IME
- 真实多行代码编辑器、表格、RaTeX 公式、Mermaid 流程图与内嵌无限白板
- 无边框融合标题栏、应用菜单、可拖拽调宽正文与侧栏、右键/多选拖拽目录树、关系图谱与版本历史 Diff

```rust
fn main() {
    println!(\"Hello from Mica Pure Rust!\");
}
```
";
