//! Root overlay / modal mounting and desktop updater wiring extracted from `lib.rs`.

use crate::i18n::{t, tf};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

use mica_client::PageTreeModel;
use nsh_core::prelude::*;
use uuid::Uuid;

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
use crate::net;
use crate::{
  APP_VERSION, WorkspaceEntry,
  ai_dialog::{self, InlineAiState},
  app_chrome,
  app_menu::{self, AccountMenuState, AppMenuCallbacks},
  app_state::ModalSignals,
  app_transfer_io::{self, CrossWorkspaceTransferCtx},
  cloud_sync::CloudSessionHandles,
  editor_bridge::MicaDocumentBridge,
  emoji_picker, graph_dialog,
  net::CloudConnector,
  responsive_shell,
  search_view::{self, RichSearchHit, SearchViewProps, SearchWorkspaceChip},
  settings_view::{self, SettingsViewProps},
  share_dialog::{self, ShareDialogState},
  sidebar::{self, WorkspaceSwitcherCallbacks, WorkspaceSwitcherItem},
  storage::VaultStore,
  toast::{self, ToastHost},
  tooltip::{self, TooltipHost},
  transfer_dialog, updater,
  version_history::{self, VersionHistoryState},
  workspace_views::{self, WorkspaceSettingsState},
  world_switcher::{self, WorldSwitcherState},
  zoom_controller::{self, ZoomController},
};

#[derive(Clone)]
pub(crate) struct UpdaterBundle {
  pub available_update: Signal<Option<updater::UpdateInfo>>,
  pub update_busy: Signal<bool>,
  pub run_check_update: Rc<dyn Fn(bool)>,
  pub on_install_update: Rc<dyn Fn()>,
}

#[cfg(any(target_arch = "wasm32", target_os = "android"))]
fn platform_update_message() -> String {
  if cfg!(target_os = "android") {
    tf!(
      "Android 版请安装新版 Mica APK 更新（v{APP_VERSION}）",
      "On Android, install the new Mica APK to update (v{APP_VERSION})"
    )
  } else {
    tf!(
      "Web 版随服务器自动更新（v{APP_VERSION}）",
      "The web app updates with the server (v{APP_VERSION})"
    )
  }
}

/// Wire desktop update check/install callbacks and 5s gentle startup update check.
pub(crate) fn init_desktop_updater(
  app_owner: Owner,
  allow_local: bool,
  modals: ModalSignals,
  bridge: Rc<MicaDocumentBridge>,
) -> UpdaterBundle {
  #[cfg(any(target_arch = "wasm32", target_os = "android"))]
  let _ = &app_owner;
  let available_update: Signal<Option<updater::UpdateInfo>> = signal(None);
  let update_busy = signal(false);
  #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
  let update_check_gen = signal(0u64);

  let about_modal_open = modals.about_modal_open;
  let update_status = modals.update_status;

  let run_check_update: Rc<dyn Fn(bool)> = Rc::new(move |open_dialog: bool| {
    if open_dialog {
      about_modal_open.set(true);
    }
    #[cfg(any(target_arch = "wasm32", target_os = "android"))]
    {
      update_status.set(platform_update_message());
    }
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    {
      if update_busy.get_untracked() {
        return;
      }
      let epoch = update_check_gen.get_untracked().wrapping_add(1);
      update_check_gen.set(epoch);
      update_busy.set(true);
      update_status.set(t!("正在检查更新…").to_string());
      app_owner.run(move || {
        spawn(async move {
          let res = net::run_blocking(|| updater::check_for_update_blocking(APP_VERSION)).await;
          if update_check_gen.get_untracked() != epoch {
            return;
          }
          update_busy.set(false);
          match res {
            Ok(Some(info)) => {
              let ver = info.version.clone();
              available_update.set(Some(info));
              update_status.set(tf!(
                "发现新版本 v{ver}（当前 v{APP_VERSION}）",
                "Version {ver} is available (you have v{APP_VERSION})"
              ));
            }
            Ok(None) => {
              available_update.set(None);
              update_status.set(tf!(
                "已是最新版本（v{APP_VERSION}）",
                "Mica is up to date (v{APP_VERSION})"
              ));
            }
            Err(err) => update_status.set(tf!(
              "检查更新失败：{err}",
              "Could not check for updates: {err}"
            )),
          }
        });
      });
    }
  });

  let on_install_update: Rc<dyn Fn()> = {
    let br_upd = bridge;
    Rc::new(move || {
      #[cfg(any(target_arch = "wasm32", target_os = "android"))]
      {
        let _ = &br_upd;
        update_status.set(platform_update_message());
      }
      #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
      {
        if update_busy.get_untracked() {
          return;
        }
        let Some(info) = available_update.get_untracked() else {
          return;
        };
        if !updater::update_supported() {
          update_status.set(updater::UpdateError::UnsupportedPlatform.to_string());
          return;
        }
        br_upd.flush_pending_persist();
        update_busy.set(true);
        let ver = info.version.clone();
        update_status.set(tf!(
          "正在下载并校验 v{ver} 安装包…",
          "Downloading and checking v{ver}…"
        ));
        let pid = std::process::id();
        app_owner.run(move || {
          spawn(async move {
            let res = net::run_blocking(move || {
              updater::download_and_launch_installer_blocking(&info, pid, |_| {})
            })
            .await;
            match res {
              Ok(_) => {
                update_status.set(tf!(
                  "正在启动 v{ver} 安装程序并重启…",
                  "Starting the v{ver} installer and restarting…"
                ));
                std::process::exit(0);
              }
              Err(err) => {
                update_busy.set(false);
                update_status.set(err.to_string());
              }
            }
          });
        });
      }
    })
  };

  if allow_local {
    provide_context(sidebar::SidebarUpdateState {
      available_update,
      update_busy,
      update_status,
      on_click_update: Rc::new(move || {
        about_modal_open.set(true);
      }),
    });
  }

  #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
  {
    app_owner.run(move || {
      spawn(async move {
        timer(std::time::Duration::from_secs(5)).await;
        if update_busy.get_untracked() || available_update.get_untracked().is_some() {
          return;
        }
        if let Ok(Some(info)) =
          net::run_blocking(|| updater::check_for_update_blocking(APP_VERSION)).await
        {
          let ver = info.version.clone();
          available_update.set(Some(info));
          update_status.set(tf!("发现新版本 v{ver}", "Version {ver} is available"));
        }
      });
    });
  }

  UpdaterBundle {
    available_update,
    update_busy,
    run_check_update,
    on_install_update,
  }
}

pub(crate) struct AppOverlaysProps {
  pub app_owner: Owner,
  pub allow_local: bool,
  pub dark_mode: Signal<bool>,
  pub vault: Rc<VaultStore>,
  pub tree: Rc<RefCell<PageTreeModel>>,
  pub docs_store: Rc<RefCell<HashMap<Uuid, String>>>,
  pub bridge: Rc<MicaDocumentBridge>,
  pub cloud_connector: Rc<RefCell<CloudConnector>>,
  pub cloud_session: CloudSessionHandles,
  pub modals: ModalSignals,
  pub is_cloud_signed_in: Signal<bool>,
  pub server_url: Signal<String>,
  pub active_origin: Signal<String>,
  pub active_workspace_id: Signal<Uuid>,
  pub workspace_name: Signal<String>,
  pub workspaces: Signal<Vec<WorkspaceEntry>>,
  pub active_doc: Signal<Option<Uuid>>,
  pub tree_rev: Signal<u64>,
  pub ws_switcher_items: Signal<Vec<WorkspaceSwitcherItem>>,
  pub ws_switcher_cb: Rc<WorkspaceSwitcherCallbacks>,
  pub app_menu_cb: AppMenuCallbacks,
  pub account_menu_state: AccountMenuState,
  pub world_state: WorldSwitcherState,
  pub ws_settings_state: WorkspaceSettingsState,
  pub version_history_state: VersionHistoryState,
  pub is_narrow: Memo<bool>,
  pub share_state: ShareDialogState,
  pub inline_ai_state: InlineAiState,
  pub settings_props: Rc<SettingsViewProps>,
  pub updater: UpdaterBundle,
  pub tooltip_host: TooltipHost,
  pub toast_host: ToastHost,
  pub zoom_ctrl: ZoomController,
  pub reload_tree_from_vault: Rc<dyn Fn()>,
  pub on_new_page: Rc<dyn Fn()>,
  pub on_open_search_with: Rc<dyn Fn(Option<String>, bool)>,
  pub on_select_doc: Rc<dyn Fn(Uuid, String)>,
  pub on_open_in_new_tab: Rc<dyn Fn(Uuid, String)>,
  pub on_switch_workspace: Rc<dyn Fn(WorkspaceEntry)>,
  pub on_rename_view: Rc<dyn Fn(Uuid, String)>,
  pub on_set_icon: Rc<dyn Fn(Uuid, Option<String>)>,
  pub e2ee_state: crate::e2ee_views::E2eeAppState,
  pub e2ee_fast_kdf: bool,
  pub on_commit_create_e2ee: Rc<
    dyn Fn(
      mica_api_types::e2ee::CreateE2eeWorkspaceRequest,
      mica_crypto::WorkspaceMasterKey,
      String,
    ),
  >,
  pub e2ee_pairing_actions: crate::e2ee_pairing::PairingApprovalActions,
  pub template_lib: crate::templates::TemplateLibraryState,
  pub popout_windows: crate::popout_windows::PopoutWindowsState,
  pub image_ctx: crate::image_blocks::ImageContext,
  pub on_create_from_template: Rc<dyn Fn(String, String, Option<Uuid>)>,
  pub(crate) on_save_secondary_md: crate::split_view::SaveCopy,
  pub graph_tag_filter: Signal<Option<String>>,
  pub command_palette_open: Signal<bool>,
  pub command_palette_cb: crate::command_palette::CommandPaletteCallbacks,
  pub workspace_ai_qa: crate::workspace_ai_qa::WorkspaceAiQaState,
  pub overview_folder: Signal<Option<Uuid>>,
}

/// Attach all root popovers, modals, and floating feedback layers directly to
/// the root `View` so positioning and `z_index` stacking remain unchanged.
pub(crate) fn mount_app_overlays(root: View, p: AppOverlaysProps) -> View {
  let modals = p.modals;
  let dark_mode = p.dark_mode;
  let app_menu_open = modals.app_menu_open;
  let about_modal_open = modals.about_modal_open;
  let new_tab_menu_open = modals.new_tab_menu_open;
  let workspace_menu_open = modals.workspace_menu_open;
  let account_menu_open = modals.account_menu_open;
  let graph_modal_open = modals.graph_modal_open;
  let transfer_modal_open = modals.transfer_modal_open;
  let sidebar_rename_open = modals.sidebar_rename_open;
  let sidebar_rename_view = modals.sidebar_rename_view;
  let sidebar_rename_initial = modals.sidebar_rename_initial;
  let sidebar_emoji_open = modals.sidebar_emoji_open;
  let sidebar_emoji_view = modals.sidebar_emoji_view;
  let sidebar_emoji_current = modals.sidebar_emoji_current;
  let search_modal_open = modals.search_modal_open;
  let search_open_in_new_tab = modals.search_open_in_new_tab;
  let search_initial_query = modals.search_initial_query;
  let settings_modal_open = modals.settings_modal_open;
  let embedded_board_edit = modals.embedded_board_edit;
  let tree_rev = p.tree_rev;
  let workspaces = p.workspaces;
  let active_workspace_id = p.active_workspace_id;
  let workspace_name = p.workspace_name;

  root
    // 3. New-Tab `+` 2-item popup menu
    .child(when(move || new_tab_menu_open.get(), {
      let np = p.on_new_page.clone();
      let os = p.on_open_search_with.clone();
      move || {
        app_chrome::render_new_tab_menu_popover(
          new_tab_menu_open,
          dark_mode,
          np.clone(),
          os.clone(),
        )
      }
    }))
    // 4. Top-left Application Menu & About modal
    .child(app_menu::app_menu_popover(
      app_menu_open,
      dark_mode,
      p.app_menu_cb,
    ))
    .child(app_menu::about_modal_view(app_menu::AboutModalProps {
      open: about_modal_open,
      dark_mode,
      app_version: APP_VERSION,
      show_check_update: p.allow_local,
      update_status: modals.update_status,
      available_update: p.updater.available_update,
      update_busy: p.updater.update_busy,
      on_check_update: {
        let chk = p.updater.run_check_update;
        Rc::new(move || chk(false))
      },
      on_install_update: p.updater.on_install_update,
    }))
    // 5. 320px Workspace Switcher Popover & Stacked-Card Account Menu Popover
    .child(sidebar::workspace_switcher_popover(
      workspace_menu_open,
      p.ws_switcher_items,
      active_workspace_id,
      dark_mode,
      p.ws_switcher_cb,
    ))
    .child(app_menu::account_menu_popover(
      account_menu_open,
      dark_mode,
      p.account_menu_state,
    ))
    // 6. Full-Window Split World Switcher (`切换世界…`)
    .child(world_switcher::world_switcher_overlay(p.world_state))
    // 7. Workspace Settings, Knowledge Graph (900×640), Version History Diff (980×640), Share (440px)
    .child(workspace_views::workspace_settings_modal(
      p.ws_settings_state,
      dark_mode,
    ))
    .child(crate::e2ee_views::create_e2ee_workspace_modal(
      p.e2ee_state.clone(),
      dark_mode,
      p.e2ee_fast_kdf,
      p.on_commit_create_e2ee,
    ))
    .child(crate::e2ee_pairing::e2ee_pairing_approval_modal(
      p.e2ee_state.clone(),
      dark_mode,
      p.e2ee_pairing_actions,
    ))
    .child(graph_dialog::graph_dialog_modal_with_tag_filter(
      graph_modal_open,
      modals.graph_data,
      p.graph_tag_filter,
      p.active_doc,
      dark_mode,
      {
        let tree_graph = p.tree.clone();
        let sel = p.on_select_doc.clone();
        Rc::new(move |doc_id: Uuid| {
          let title = tree_graph
            .borrow()
            .all_live_rows()
            .into_iter()
            .find(|r| !r.is_folder && r.object_id == doc_id)
            .map(|r| r.name)
            .unwrap_or_else(|| t!("新页面").to_string());
          graph_modal_open.set(false);
          sel(doc_id, title);
        })
      },
      Rc::new(move || graph_modal_open.set(false)),
    ))
    .child(version_history::version_history_dialog(
      p.version_history_state,
      dark_mode,
      p.is_narrow,
    ))
    .child(share_dialog::share_dialog_modal(p.share_state, dark_mode))
    // 8. Inline AI Dialog
    .child(ai_dialog::inline_ai_dialog(p.inline_ai_state, dark_mode))
    // 9. Cross-Workspace Transfer Dialog (440px)
    .child(when(move || transfer_modal_open.get(), {
      let vt = p.vault.clone();
      let br = p.bridge.clone();
      let docs = p.docs_store.clone();
      let cc = p.cloud_connector.clone();
      let cs = p.cloud_session.clone();
      let rel = p.reload_tree_from_vault;
      let app_owner = p.app_owner;
      let is_cloud_signed_in = p.is_cloud_signed_in;
      let server_url = p.server_url;
      let active_origin = p.active_origin;
      let transfer_source_ids = modals.transfer_source_ids;
      let transfer_copy_mode = modals.transfer_copy_mode;
      move || {
        let state = app_transfer_io::build_transfer_dialog_state(CrossWorkspaceTransferCtx {
          app_owner,
          vault: vt.clone(),
          bridge: br.clone(),
          docs_store: docs.clone(),
          cloud_connector: cc.clone(),
          cloud_session: cs.clone(),
          is_cloud_signed_in,
          server_url,
          reload_tree: rel.clone(),
          active_workspace_id,
          active_origin,
          workspaces,
          transfer_source_ids,
          transfer_copy_mode,
          transfer_modal_open,
        });
        transfer_dialog::transfer_dialog_modal(state, dark_mode)
      }
    }))
    // 9b. Root-mounted Sidebar Rename & Emoji Picker modals (never clipped by 280px sidebar)
    .child(sidebar::rename_dialog_modal(
      sidebar_rename_open,
      sidebar_rename_initial,
      "重命名",
      dark_mode,
      {
        let on_ren = p.on_rename_view;
        Rc::new(move |new_name: String| {
          if let Some(vid) = sidebar_rename_view.get_untracked() {
            on_ren(vid, new_name);
          }
          sidebar_rename_open.set(false);
          sidebar_rename_view.set(None);
        })
      },
      Rc::new(move || {
        sidebar_rename_open.set(false);
        sidebar_rename_view.set(None);
      }),
    ))
    .child(emoji_picker::emoji_picker_modal(
      sidebar_emoji_open,
      sidebar_emoji_current,
      dark_mode,
      {
        let on_ic = p.on_set_icon;
        Rc::new(move |picked: Option<String>| {
          if let Some(vid) = sidebar_emoji_view.get_untracked() {
            on_ic(vid, picked);
          }
          sidebar_emoji_open.set(false);
          sidebar_emoji_view.set(None);
        })
      },
      Rc::new(move || {
        sidebar_emoji_open.set(false);
        sidebar_emoji_view.set(None);
      }),
    ))
    // 10. Search Modal (600×440) & Settings Modal (1120×840)
    .child(when(move || search_modal_open.get(), {
      let ts = p.tree.clone();
      let ds = p.docs_store.clone();
      let vault_s = p.vault.clone();
      let cs_s = p.cloud_session.clone();
      let origin_sig = p.active_origin;
      let signed_in_sig = p.is_cloud_signed_in;
      let od = p.on_select_doc.clone();
      let od_new = p.on_open_in_new_tab;
      let sw = p.on_switch_workspace;
      move || {
        let cur_ws = active_workspace_id.get_untracked();
        let cur_origin = origin_sig.get_untracked();
        let ws_entries = workspaces.get_untracked();
        let ws_name_by_id: HashMap<Uuid, String> =
          ws_entries.iter().map(|w| (w.id, w.name.clone())).collect();
        let ws_chips: Vec<SearchWorkspaceChip> = ws_entries
          .iter()
          .map(|w| SearchWorkspaceChip {
            id: w.id,
            name: w.name.clone(),
          })
          .collect();
        let recents = search_view::derive_recents_from_tree(&ts.borrow());
        let open_in_new = search_open_in_new_tab.get_untracked();
        let on_open_primary = if open_in_new {
          od_new.clone()
        } else {
          od.clone()
        };
        let resolve_hit_path = {
          let ts_p = ts.clone();
          let vault_p = vault_s.clone();
          let orig_p = cur_origin.clone();
          let ws_names_p = ws_name_by_id.clone();
          let other_trees_cache: RefCell<HashMap<Uuid, PageTreeModel>> =
            RefCell::new(HashMap::new());
          Rc::new(
            move |hit_ws_id: Uuid, view_id: Uuid, parent_view_id: Option<Uuid>| -> Vec<String> {
              let mut segs = Vec::new();
              if let Some(ws_label) = ws_names_p.get(&hit_ws_id)
                && !ws_label.trim().is_empty()
              {
                segs.push(ws_label.trim().to_string());
              }
              if hit_ws_id == cur_ws {
                let tree_ref = ts_p.borrow();
                let crumbs = tree_ref.breadcrumbs(view_id);
                if !crumbs.is_empty() {
                  for crumb in crumbs {
                    if crumb.id != view_id {
                      segs.push(crumb.name.clone());
                    }
                  }
                  return segs;
                }
                if let Some(pid) = parent_view_id {
                  for crumb in tree_ref.breadcrumbs(pid) {
                    segs.push(crumb.name.clone());
                  }
                }
                return segs;
              }
              let mut cache = other_trees_cache.borrow_mut();
              let other_tree = cache.entry(hit_ws_id).or_insert_with(|| {
                PageTreeModel::new(vault_p.list_workspace_views(&orig_p, hit_ws_id))
              });
              let crumbs = other_tree.breadcrumbs(view_id);
              if !crumbs.is_empty() {
                for crumb in crumbs {
                  if crumb.id != view_id {
                    segs.push(crumb.name.clone());
                  }
                }
              } else if let Some(pid) = parent_view_id {
                for crumb in other_tree.breadcrumbs(pid) {
                  segs.push(crumb.name.clone());
                }
              }
              segs
            },
          )
        };
        let is_e2ee_ws = !cur_ws.is_nil() && cs_s.is_workspace_e2ee(cur_ws);
        // Warm stale SQLite search projections asynchronously on modal open so
        // the first typed query does not pay yrs decode latency on the UI thread.
        if !is_e2ee_ws {
          let vault_warm = vault_s.clone();
          let orig_warm = cur_origin.clone();
          spawn(async move {
            vault_warm.warm_origin_projections_async(orig_warm).await;
          });
        }
        let supplemental_local_search: Option<search_view::SupplementalLocalSearchFn> = {
          let vault_q = vault_s.clone();
          let orig_q = cur_origin.clone();
          let path_q = resolve_hit_path.clone();
          let km_q = cs_s.e2ee_state.key_manager.clone();
          Some(Rc::new(move |q: &str, all_ws: bool| {
            let hits = if is_e2ee_ws {
              mica_client::E2eeVaultBridge::search_workspace_local(
                &vault_q, &orig_q, cur_ws, q, &km_q,
              )
            } else {
              let only_ws = (!all_ws && !cur_ws.is_nil()).then_some(cur_ws);
              vault_q.search_origin_scoped(&orig_q, only_ws, Some(cur_ws), q, 50)
            };
            hits
              .into_iter()
              .map(|h| RichSearchHit {
                view_id: h.view_id,
                document_id: h.object_id,
                workspace_id: Some(h.workspace_id),
                title: h.name,
                is_folder: h.is_folder,
                title_match: h.title_match,
                snippet: h.snippet,
                ancestor_path: path_q(h.workspace_id, h.view_id, h.parent_view_id),
              })
              .collect()
          }))
        };
        let async_local_search: Option<search_view::AsyncLocalSearchFn> = if is_e2ee_ws {
          // Run E2EE decryption + full-text scan off the UI thread on native
          // so large encrypted workspaces stay 60fps while typing (still strictly
          // local, zero cloud `/search` traffic, zero plaintext on disk).
          let vault_a = vault_s.clone();
          let orig_a = cur_origin.clone();
          let path_a = resolve_hit_path.clone();
          let km_a = cs_s.e2ee_state.key_manager.clone();
          Some(Rc::new(move |q: String, _all_ws: bool, on_done| {
            let v = vault_a.clone();
            let o = orig_a.clone();
            let path_cb = path_a.clone();
            let km = km_a.clone();
            spawn(async move {
              let hits = mica_client::E2eeVaultBridge::search_workspace_local_async(
                (*v).clone(),
                o,
                cur_ws,
                q,
                km,
              )
              .await;
              let mapped = hits
                .into_iter()
                .map(|h| RichSearchHit {
                  view_id: h.view_id,
                  document_id: h.object_id,
                  workspace_id: Some(h.workspace_id),
                  title: h.name,
                  is_folder: h.is_folder,
                  title_match: h.title_match,
                  snippet: h.snippet,
                  ancestor_path: path_cb(h.workspace_id, h.view_id, h.parent_view_id),
                })
                .collect();
              on_done(mapped);
            });
          }))
        } else {
          let vault_a = vault_s.clone();
          let orig_a = cur_origin.clone();
          let path_a = resolve_hit_path.clone();
          Some(Rc::new(move |q: String, all_ws: bool, on_done| {
            let v = vault_a.clone();
            let o = orig_a.clone();
            let path_cb = path_a.clone();
            let only_ws = (!all_ws && !cur_ws.is_nil()).then_some(cur_ws);
            spawn(async move {
              let hits = v
                .search_origin_scoped_async(o, only_ws, Some(cur_ws), q, 50)
                .await;
              let mapped = hits
                .into_iter()
                .map(|h| RichSearchHit {
                  view_id: h.view_id,
                  document_id: h.object_id,
                  workspace_id: Some(h.workspace_id),
                  title: h.name,
                  is_folder: h.is_folder,
                  title_match: h.title_match,
                  snippet: h.snippet,
                  ancestor_path: path_cb(h.workspace_id, h.view_id, h.parent_view_id),
                })
                .collect();
              on_done(mapped);
            });
          }))
        };
        // Never send secret search queries to the cloud server for `e2ee_v1` workspaces;
        // search executes strictly locally over decrypted memory/cache.
        let remote_search: Option<search_view::RemoteSearchFn> = if !is_e2ee_ws
          && crate::cloud_sync::is_cloud_origin(&cur_origin)
          && signed_in_sig.get_untracked()
        {
          let cs_r = cs_s.clone();
          let path_r = resolve_hit_path.clone();
          Some(Rc::new(move |q: String, all_ws: bool, on_done| {
            let path_cb = path_r.clone();
            cs_r.search_cloud(
              q,
              Some(cur_ws),
              all_ws,
              Rc::new(move |res| {
                let mapped = res.map(|rows| {
                  rows
                    .into_iter()
                    .map(|r| RichSearchHit {
                      view_id: r.view_id,
                      document_id: r.object_id,
                      workspace_id: Some(r.workspace_id),
                      title: r.name,
                      is_folder: r.is_folder,
                      title_match: r.title_match,
                      snippet: r.snippet,
                      ancestor_path: path_cb(r.workspace_id, r.view_id, r.parent_view_id),
                    })
                    .collect()
                });
                on_done(mapped);
              }),
            );
          }))
        } else {
          None
        };
        let allow_global_scope = !is_e2ee_ws && ws_chips.len() > 1;
        let sw_c = sw.clone();
        let cs_open_doc = cs_s.clone();
        let cs_reveal_folder = cs_s.clone();
        search_view::search_modal_view_with_props(Rc::new(SearchViewProps {
          tree: ts.clone(),
          docs: ds.clone(),
          dark_mode,
          current_workspace_id: Some(cur_ws),
          current_workspace_name: Some(workspace_name.get_untracked()),
          workspaces: ws_chips,
          allow_global_scope,
          recents,
          initial_query: search_initial_query.get_untracked(),
          on_open_doc: on_open_primary,
          on_open_doc_new_tab: Some(od_new.clone()),
          on_open_doc_in_workspace: Some(Rc::new(
            move |ws_id: Uuid, doc_id: Uuid, _title: String, _in_new_tab: bool| {
              if let Some(entry) = workspaces
                .get_untracked()
                .into_iter()
                .find(|w| w.id == ws_id)
              {
                cs_open_doc.switch_workspace_and_open_doc(entry, doc_id);
              }
            },
          )),
          on_reveal_folder: Some({
            let t_rev = ts.clone();
            Rc::new(move |fid: Uuid| {
              t_rev.borrow_mut().set_expanded(fid, true);
              tree_rev.set(tree_rev.get_untracked() + 1);
            })
          }),
          on_reveal_folder_in_workspace: Some(Rc::new(move |ws_id: Uuid, fid: Uuid| {
            if let Some(entry) = workspaces
              .get_untracked()
              .into_iter()
              .find(|w| w.id == ws_id)
            {
              cs_reveal_folder.switch_workspace_and_reveal_folder(entry, fid);
            }
          })),
          on_switch_workspace: Some(Rc::new(move |ws_id: Uuid| {
            if let Some(entry) = workspaces
              .get_untracked()
              .into_iter()
              .find(|w| w.id == ws_id)
            {
              sw_c(entry);
            }
          })),
          supplemental_local_search,
          async_local_search,
          remote_search,
          on_close: Rc::new(move || search_modal_open.set(false)),
        }))
      }
    }))
    .child(when(move || settings_modal_open.get(), {
      let sp = p.settings_props;
      move || settings_view::settings_modal_view_with_props(sp.clone())
    }))
    // 11. Embedded Document Board Fullscreen Modal (mounted below 34px titlebar)
    .child(when(move || embedded_board_edit.get().is_some(), {
      let br_m = p.bridge.clone();
      move || app_chrome::render_embedded_board_modal(embedded_board_edit, br_m.clone(), dark_mode)
    }))
    // 11B. Page Template Library, Command Palette (`Ctrl+K`), Workspace AI Q&A & Multi-Window Host
    .child(crate::templates::template_picker_modal(
      p.template_lib,
      p.vault.clone(),
      dark_mode,
      p.on_create_from_template.clone(),
    ))
    .child(crate::command_palette::command_palette_modal(
      p.command_palette_open,
      p.tree.clone(),
      p.bridge,
      dark_mode,
      p.command_palette_cb,
    ))
    .child(crate::workspace_ai_qa::workspace_ai_qa_modal(
      crate::workspace_ai_qa::WorkspaceAiQaProps {
        state: p.workspace_ai_qa,
        app_owner: p.app_owner,
        tree: p.tree,
        docs_store: p.docs_store,
        vault: p.vault.clone(),
        cloud_connector: p.cloud_connector,
        e2ee_state: p.e2ee_state.clone(),
        active_origin: p.active_origin,
        active_workspace_id: p.active_workspace_id,
        overview_folder: p.overview_folder,
        is_cloud_signed_in: p.is_cloud_signed_in,
        dark_mode,
        on_open_doc: p.on_select_doc.clone(),
        on_create_summary_page: Some({
          let create_tpl = p.on_create_from_template;
          Rc::new(move |title: String, md: String| create_tpl(title, md, None))
        }),
      },
    ))
    .child({
      let acp_vault = p.vault;
      let acp_e2ee = p.e2ee_state;
      let acp_owner = p.app_owner;
      let acp_origin = p.active_origin;
      let acp_ws = p.active_workspace_id;
      let acp_srv = p.server_url;
      let acp_signed = p.is_cloud_signed_in;
      dynamic(move || {
        if let Some(ctl) = use_context::<crate::acp_panel::AcpPanelController>() {
          crate::acp_panel::acp_agent_panel(crate::acp_panel::AcpPanelProps {
            controller: ctl,
            app_owner: acp_owner,
            vault: acp_vault.clone(),
            e2ee_state: acp_e2ee.clone(),
            active_origin: acp_origin,
            active_workspace_id: acp_ws,
            server_url: acp_srv,
            is_cloud_signed_in: acp_signed,
            dark_mode,
          })
          .into_element()
        } else {
          view().into_element()
        }
      })
    })
    .child({
      let on_open_notif_doc = p.on_select_doc.clone();
      dynamic(move || {
        if let Some(ctl) = use_context::<crate::notifications_panel::NotificationsController>() {
          crate::notifications_panel::notifications_panel_modal(
            ctl,
            dark_mode,
            on_open_notif_doc.clone(),
          )
          .into_element()
        } else {
          view().into_element()
        }
      })
    })
    .child(crate::popout_windows::render_popout_windows_host(
      p.popout_windows,
      dark_mode,
      p.image_ctx,
      p.on_select_doc,
      p.on_save_secondary_md,
    ))
    // 12. Global dark-pill hover tooltip, unified toast, import progress HUD, and zoom badge overlays
    .child(tooltip::tooltip_overlay(p.tooltip_host, dark_mode))
    .child(toast::toast_overlay(p.toast_host, dark_mode))
    .child(dynamic(move || {
      if let Some(st) = use_context::<crate::import_progress::ImportProgressState>() {
        crate::import_progress::import_progress_overlay(st, dark_mode).into_element()
      } else {
        view().into_element()
      }
    }))
    .child(zoom_controller::zoom_badge_overlay(&p.zoom_ctrl, dark_mode))
}

/// Bind `narrow_tab_count` & `narrow_tab_entries` reactively to open tabs state.
pub(crate) fn bind_narrow_tab_signals(
  open_tabs: Signal<Vec<crate::OpenTab>>,
  active_tab_idx: Signal<usize>,
) -> (Signal<usize>, Signal<Vec<responsive_shell::NarrowTabEntry>>) {
  let narrow_tab_count = signal(open_tabs.get_untracked().len().max(1));
  let narrow_tab_entries: Signal<Vec<responsive_shell::NarrowTabEntry>> = signal(Vec::new());
  effect(move || {
    let tabs = open_tabs.get();
    let active_idx = active_tab_idx.get();
    narrow_tab_count.set(tabs.len().max(1));
    narrow_tab_entries.set(
      tabs
        .into_iter()
        .enumerate()
        .map(|(idx, t)| responsive_shell::NarrowTabEntry {
          idx,
          doc_id: t.doc_id,
          title: t.title,
          active: idx == active_idx,
        })
        .collect(),
    );
  });
  (narrow_tab_count, narrow_tab_entries)
}
