//! Workspace Settings & Members/Invitations modal (`440px`),
//! Workspace/Folder OverviewPane (`卡片视图` / `列表视图`), and
//! HomeScreen empty-tab start pane (`max_w 440px`).

use crate::i18n::{t, text, tf, ui};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use mica_client::TreeSortOrder;
use nsh_base::{button, input};
use nsh_core::{
  element::{ImageSrc, Svg, element_ref, svg},
  geometry::px,
  prelude::*,
};
use uuid::Uuid;

use crate::{
  mica_icons,
  mica_theme::{MicaPalette, palette},
  overview_controls::{
    OverviewItemMenuState, overview_item_menu_overlay, overview_multi_column_list,
    sort_menu_popover, sort_trigger_button,
  },
  sidebar::SidebarCallbacks,
};

const INVITE_ROLES: &[&str] = &["admin", "editor", "viewer"];

// ============================================================================
// 1. Workspace Settings & Members / Invitations Modal (440px)
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceMemberEntry {
  pub user_id: String,
  pub display_name: String,
  pub email: String,
  pub role: String,
  pub avatar_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingInvitationEntry {
  pub id: String,
  pub email: String,
  pub role: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceStorageUsage {
  pub used_bytes: u64,
  pub quota_bytes: u64,
}

#[derive(Clone)]
pub struct WorkspaceSettingsState {
  pub open: Signal<bool>,
  pub workspace_id: Signal<String>,
  pub workspace_name: Signal<String>,
  pub role: Signal<String>,
  pub is_cloud: Signal<bool>,
  pub can_manage: Signal<bool>,
  pub storage_usage: Signal<Option<WorkspaceStorageUsage>>,
  pub members: Signal<Vec<WorkspaceMemberEntry>>,
  pub pending_invitations: Signal<Vec<PendingInvitationEntry>>,
  pub invite_status: Signal<Option<(String, bool)>>,
  pub files: Signal<Vec<mica_client::net::WorkspaceFileEntry>>,
  pub files_loading: Signal<bool>,
  pub files_loaded: Signal<bool>,
  pub files_status: Signal<Option<(String, bool)>>,
  pub on_load_files: Rc<dyn Fn()>,
  pub on_delete_file: Rc<dyn Fn(String)>,
  pub on_rename: Rc<dyn Fn(String)>,
  pub on_invite: Rc<dyn Fn(String, String)>,
  pub on_revoke_invitation: Rc<dyn Fn(String)>,
  pub on_change_member_role: Rc<dyn Fn(String, String)>,
  pub on_remove_member: Rc<dyn Fn(String)>,
  pub on_delete_workspace: Rc<dyn Fn()>,
  pub on_close: Rc<dyn Fn()>,
  pub e2ee_hooks: Option<crate::e2ee_views::E2eeSettingsHooks>,
}

/// Wiring bundle for [`build_workspace_settings_state`] (keeps `lib.rs` compact).
pub(crate) struct WorkspaceSettingsWiring {
  pub app_owner: Owner,
  pub vault: Rc<mica_client::storage::VaultStore>,
  pub cloud_session: crate::cloud_sync::CloudSessionHandles,
  pub workspace_settings_open: Signal<bool>,
  pub ws_settings_id_sig: Signal<String>,
  pub workspace_name: Signal<String>,
  pub is_cloud_signed_in: Signal<bool>,
  pub active_origin: Signal<String>,
  pub active_workspace_id: Signal<Uuid>,
  pub workspaces: Signal<Vec<crate::WorkspaceEntry>>,
  pub ws_settings_gen: Signal<u64>,
  pub ws_storage_usage: Signal<Option<WorkspaceStorageUsage>>,
  pub ws_members: Signal<Vec<WorkspaceMemberEntry>>,
  pub ws_pending_invitations: Signal<Vec<PendingInvitationEntry>>,
  pub ws_invite_status: Signal<Option<(String, bool)>>,
  pub on_switch_workspace: Rc<dyn Fn(crate::WorkspaceEntry)>,
  pub e2ee_hooks: Option<crate::e2ee_views::E2eeSettingsHooks>,
}

pub(crate) fn build_workspace_settings_state(w: WorkspaceSettingsWiring) -> WorkspaceSettingsState {
  let WorkspaceSettingsWiring {
    app_owner,
    vault,
    cloud_session,
    workspace_settings_open,
    ws_settings_id_sig,
    workspace_name,
    is_cloud_signed_in,
    active_origin,
    active_workspace_id,
    workspaces,
    ws_settings_gen,
    ws_storage_usage,
    ws_members,
    ws_pending_invitations,
    ws_invite_status,
    on_switch_workspace,
    e2ee_hooks,
  } = w;
  let ws_files: Signal<Vec<mica_client::net::WorkspaceFileEntry>> = signal(Vec::new());
  let ws_files_loading = signal(false);
  let ws_files_loaded = signal(false);
  let ws_files_status: Signal<Option<(String, bool)>> = signal(None);
  let ws_files_gen = signal(0u64);

  {
    effect(move || {
      let _ = active_workspace_id.get();
      let _ = active_origin.get();
      ws_files.set(Vec::new());
      ws_files_loaded.set(false);
      ws_files_loading.set(false);
      ws_files_status.set(None);
    });
  }

  let on_load_files: Rc<dyn Fn()> = {
    let cs = cloud_session.clone();
    Rc::new(move || {
      let cur_ws = active_workspace_id.get_untracked();
      let orig = active_origin.get_untracked();
      if !crate::cloud_sync::is_cloud_origin(&orig) || !is_cloud_signed_in.get_untracked() {
        return;
      }
      let next_gen = ws_files_gen.get_untracked().wrapping_add(1);
      ws_files_gen.set(next_gen);
      ws_files_loading.set(true);
      ws_files_status.set(None);
      let mut conn = cs.cloud_connector.borrow().clone();
      app_owner.run(move || {
        spawn(async move {
          let res = crate::cloud_sync::with_auto_refresh(&mut conn, move |c| async move {
            c.list_workspace_files(cur_ws).await
          })
          .await;
          if active_origin.get_untracked() != orig
            || active_workspace_id.get_untracked() != cur_ws
            || ws_files_gen.get_untracked() != next_gen
          {
            return;
          }
          ws_files_loading.set(false);
          match res {
            Ok((list, _)) => {
              ws_files.set(list.files);
              ws_files_loaded.set(true);
            }
            Err(e) => {
              ws_files_status.set(Some((
                tf!("加载附件失败：{e}", "Could not load attachments: {e}"),
                true,
              )));
            }
          }
        });
      });
    })
  };

  let on_delete_file: Rc<dyn Fn(String)> = {
    let cs = cloud_session.clone();
    Rc::new(move |file_id: String| {
      let cur_ws = active_workspace_id.get_untracked();
      let orig = active_origin.get_untracked();
      if !crate::cloud_sync::is_cloud_origin(&orig) || !is_cloud_signed_in.get_untracked() {
        return;
      }
      ws_files_status.set(None);
      let mut conn = cs.cloud_connector.borrow().clone();
      app_owner.run(move || {
        spawn(async move {
          let fid_req = file_id.clone();
          let res = crate::cloud_sync::with_auto_refresh(&mut conn, move |c| {
            let fid = fid_req.clone();
            async move { c.delete_workspace_file(cur_ws, &fid, false).await }
          })
          .await;
          if active_origin.get_untracked() != orig || active_workspace_id.get_untracked() != cur_ws
          {
            return;
          }
          match res {
            Ok(((), _)) => {
              ws_files.update(|list| list.retain(|f| f.id != file_id));
              ws_files_status.set(Some((t!("已删除未引用附件").to_string(), false)));
            }
            Err(e) => {
              ws_files_status.set(Some((tf!("无法删除：{e}", "Could not delete: {e}"), true)));
            }
          }
        });
      });
    })
  };

  WorkspaceSettingsState {
    open: workspace_settings_open,
    workspace_id: ws_settings_id_sig,
    workspace_name,
    role: signal("owner".to_string()),
    is_cloud: is_cloud_signed_in,
    can_manage: signal(true),
    storage_usage: ws_storage_usage,
    members: ws_members,
    pending_invitations: ws_pending_invitations,
    invite_status: ws_invite_status,
    files: ws_files,
    files_loading: ws_files_loading,
    files_loaded: ws_files_loaded,
    files_status: ws_files_status,
    on_load_files,
    on_delete_file,
    on_rename: {
      let v = vault.clone();
      let cs = cloud_session.clone();
      Rc::new(move |next_name: String| {
        let cur_ws = active_workspace_id.get_untracked();
        let orig = active_origin.get_untracked();
        let _ = v.save_workspace_name(&orig, cur_ws, &next_name);
        let name_req = next_name.clone();
        cs.spawn_cloud_op("云端重命名工作区", move |c| {
          let name_req = name_req.clone();
          async move { c.update_workspace(cur_ws, &name_req).await }
        });
        workspace_name.set(next_name.clone());
        let mut all = workspaces.get_untracked();
        for w in &mut all {
          if w.id == cur_ws {
            w.name = next_name.clone();
          }
        }
        workspaces.set(all);
      })
    },
    on_invite: {
      let cs = cloud_session.clone();
      Rc::new(move |email: String, role: String| {
        let cur_ws = active_workspace_id.get_untracked();
        let orig = active_origin.get_untracked();
        if !crate::cloud_sync::is_cloud_origin(&orig) || !is_cloud_signed_in.get_untracked() {
          return;
        }
        let mut conn = cs.cloud_connector.borrow().clone();
        let cs_done = cs.clone();
        app_owner.run(move || {
          spawn(async move {
            let res = crate::cloud_sync::with_auto_refresh(&mut conn, move |c| {
              let (email, role) = (email.clone(), role.clone());
              async move { c.invite_member(cur_ws, &email, &role).await }
            })
            .await;
            if active_origin.get_untracked() != orig
              || active_workspace_id.get_untracked() != cur_ws
            {
              return;
            }
            match res {
              Ok(_) => {
                ws_invite_status.set(Some((t!("邀请已发送").to_string(), false)));
                cs_done.load_workspace_settings(
                  ws_settings_gen,
                  ws_storage_usage,
                  ws_members,
                  ws_pending_invitations,
                );
              }
              Err(e) => {
                ws_invite_status.set(Some((tf!("邀请失败：{e}", "Could not invite: {e}"), true)))
              }
            }
          });
        });
      })
    },
    on_revoke_invitation: {
      let cs = cloud_session.clone();
      Rc::new(move |inv_id: String| {
        let cur_ws = active_workspace_id.get_untracked();
        let inv_req = inv_id.clone();
        cs.spawn_cloud_op("撤回邀请", move |c| {
          let inv_req = inv_req.clone();
          async move { c.revoke_invitation(cur_ws, &inv_req).await }
        });
        ws_pending_invitations.update(|list| list.retain(|i| i.id != inv_id));
      })
    },
    on_change_member_role: {
      let cs = cloud_session.clone();
      Rc::new(move |uid: String, role: String| {
        let cur_ws = active_workspace_id.get_untracked();
        let (uid_req, role_req) = (uid.clone(), role.clone());
        cs.spawn_cloud_op("修改成员角色", move |c| {
          let (uid_req, role_req) = (uid_req.clone(), role_req.clone());
          async move { c.update_member_role(cur_ws, &uid_req, &role_req).await }
        });
        ws_members.update(|list| {
          for m in list.iter_mut() {
            if m.user_id == uid {
              m.role = role.clone();
            }
          }
        });
      })
    },
    on_remove_member: {
      let cs = cloud_session.clone();
      Rc::new(move |uid: String| {
        let cur_ws = active_workspace_id.get_untracked();
        let uid_req = uid.clone();
        cs.spawn_cloud_op("移除成员", move |c| {
          let uid_req = uid_req.clone();
          async move { c.remove_member(cur_ws, &uid_req).await }
        });
        ws_members.update(|list| list.retain(|m| m.user_id != uid));
      })
    },
    on_delete_workspace: {
      let v = vault;
      let sw = on_switch_workspace;
      let cs = cloud_session;
      Rc::new(move || {
        let cur = active_workspace_id.get_untracked();
        let mut all = workspaces.get_untracked();
        if all.len() <= 1 {
          return;
        }
        let orig = active_origin.get_untracked();
        let _ = v.delete_workspace(&orig, cur);
        cs.spawn_cloud_op("云端删除工作区", move |c| async move {
          c.delete_workspace(cur).await
        });
        all.retain(|w| w.id != cur);
        let next = all[0].clone();
        workspaces.set(all);
        workspace_settings_open.set(false);
        sw(next);
      })
    },
    on_close: Rc::new(move || workspace_settings_open.set(false)),
    e2ee_hooks,
  }
}

/// Binary byte formatting (`B / KiB / MiB / GiB`).
pub fn format_bytes_binary(bytes: u64) -> String {
  const KIB: f64 = 1024.0;
  const MIB: f64 = 1024.0 * 1024.0;
  const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
  let b = bytes as f64;
  if b >= GIB {
    format!("{:.1} GiB", b / GIB)
  } else if b >= MIB {
    format!("{:.1} MiB", b / MIB)
  } else if b >= KIB {
    format!("{:.1} KiB", b / KIB)
  } else {
    format!("{bytes} B")
  }
}

/// Centered `440px` Workspace Settings modal (`工作区设置`).
pub fn workspace_settings_modal(
  state: WorkspaceSettingsState,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  when(move || state.open.get(), {
    let state = state.clone();
    move || {
      let rename_draft = signal(state.workspace_name.get_untracked());
      let invite_email = signal(String::new());
      let invite_role = signal("editor".to_string());
      let confirm_delete = signal(false);

      let st_bg = state.clone();
      let st_size = state.clone();
      let st_close_top = state.clone();
      let st_close_bottom = state.clone();
      let st_details = state.clone();
      let st_rename = state.clone();
      let st_files = state.clone();
      let st_members = state.clone();
      let st_del = state.clone();

      view()
        .test_id("workspace-settings-backdrop")
        .absolute()
        .inset_0()
        .z_index(60)
        .items_center()
        .justify_center()
        .bg(move || palette(dark_mode.get()).backdrop)
        .child(
          button()
            .test_id("workspace-settings-backdrop-dismiss")
            .accessibility_label(ui("关闭工作区设置"))
            .absolute()
            .inset_0()
            .on_press(move || (st_bg.on_close)()),
        )
        .child(
          view()
            .test_id("workspace-settings-modal")
            .w(px(460.0))
            .max_w(relative(0.92))
            .h(move || px(if st_size.is_cloud.get() { 560.0 } else { 440.0 }))
            .max_h(relative(0.86))
            .rounded(px(12.0))
            .border_1()
            .border_color(move || palette(dark_mode.get()).border_normal)
            .bg(move || palette(dark_mode.get()).surface_overlay)
            .overflow_hidden()
            .shadow_md()
            .z_index(61)
            .child(
              // Header
              view()
                .h(px(50.0))
                .flex_shrink_0()
                .px(px(20.0))
                .flex_row()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(move || palette(dark_mode.get()).border_subtle)
                .child(
                  text("工作区设置")
                    .text_size(px(16.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || palette(dark_mode.get()).text_primary),
                )
                .child(
                  button()
                    .test_id("ws-settings-close-icon")
                    .accessibility_label(ui("关闭"))
                    .w(px(26.0))
                    .h(px(26.0))
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                    .on_press(move || (st_close_top.on_close)())
                    .child(dynamic(move || {
                      mica_icons::close_sm(palette(dark_mode.get()).text_faint_hex)
                    })),
                ),
            )
            .child(
              // Scrollable settings body
              scroll().w_full().flex_1().min_h(px(0.0)).child(
                view()
                  .w_full()
                  .px(px(20.0))
                  .py(px(16.0))
                  .gap(px(16.0))
                  .child(ws_details_section(st_details, dark_mode))
                  .child(ws_rename_section(st_rename, rename_draft, dark_mode))
                  .child(when(
                    {
                      let is_cloud = st_files.is_cloud;
                      move || is_cloud.get()
                    },
                    {
                      let st_f = st_files.clone();
                      move || {
                        view()
                          .w_full()
                          .gap(px(16.0))
                          .child(ws_divider(dark_mode))
                          .child(ws_files_section(st_f.clone(), dark_mode))
                      }
                    },
                  ))
                  .child(ws_divider(dark_mode))
                  .child(dynamic(move || {
                    if let Some(hooks) = st_members.e2ee_hooks.clone()
                      && hooks
                        .state
                        .is_workspace_encrypted(hooks.active_workspace_id.get())
                    {
                      return view().w_full().child(
                        crate::e2ee_views::e2ee_workspace_settings_section(hooks, dark_mode),
                      );
                    }
                    view().w_full().child(ws_members_section(
                      st_members.clone(),
                      invite_email,
                      invite_role,
                      dark_mode,
                    ))
                  }))
                  .child(ws_divider(dark_mode))
                  .child(ws_delete_section(st_del, confirm_delete, dark_mode)),
              ),
            )
            .child(
              // Footer
              view()
                .flex_shrink_0()
                .px(px(20.0))
                .py(px(12.0))
                .flex_row()
                .items_center()
                .justify_end()
                .border_t_1()
                .border_color(move || palette(dark_mode.get()).border_subtle)
                .child(
                  button()
                    .test_id("ws-settings-close")
                    .accessibility_label(ui("关闭工作区设置"))
                    .px_3()
                    .py_1()
                    .rounded(px(6.0))
                    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                    .on_press(move || (st_close_bottom.on_close)())
                    .child(
                      text("关闭")
                        .text_size(px(13.0))
                        .text_color(move || palette(dark_mode.get()).text_primary),
                    ),
                ),
            ),
        )
    }
  })
}

fn ws_divider(dark_mode: Signal<bool>) -> impl IntoElement {
  view()
    .w_full()
    .h(px(1.0))
    .bg(move || palette(dark_mode.get()).border_subtle)
}

fn ws_details_section(state: WorkspaceSettingsState, dark_mode: Signal<bool>) -> impl IntoElement {
  view().w_full().gap(px(8.0)).child(dynamic(move || {
    let p = palette(dark_mode.get());
    let role = state.role.get();
    let ws_id = state.workspace_id.get();
    let usage = state.storage_usage.get();

    let mut col = view()
      .w_full()
      .gap(px(6.0))
      .child(detail_row("角色", role, p))
      .child(detail_row("ID", ws_id, p));

    if let Some(u) = usage {
      let label = if u.quota_bytes > 0 {
        format!(
          "{} / {}",
          format_bytes_binary(u.used_bytes),
          format_bytes_binary(u.quota_bytes)
        )
      } else {
        format_bytes_binary(u.used_bytes)
      };
      col = col.child(detail_row("存储", label, p));
      // Omit progress bar when nothing is stored so an empty track doesn't read as a stray rule.
      if u.quota_bytes > 0 && u.used_bytes > 0 {
        let ratio = (u.used_bytes as f32 / u.quota_bytes as f32).clamp(0.0, 1.0);
        col = col.child(
          view()
            .w_full()
            .h(px(6.0))
            .rounded(px(3.0))
            .bg(p.surface_sunken)
            .overflow_hidden()
            .child(
              view()
                .h_full()
                .w(relative(ratio))
                .rounded(px(3.0))
                .bg(p.accent),
            ),
        );
      }
    }
    col
  }))
}

fn detail_row(label: &'static str, value: String, p: MicaPalette) -> impl IntoElement {
  view()
    .w_full()
    .flex_row()
    .items_center()
    .justify_between()
    .gap_3()
    .child(text(label).text_size(px(12.5)).text_color(p.text_muted))
    .child(
      text(value)
        .text_size(px(12.5))
        .text_color(p.text_primary)
        .truncate(),
    )
}

fn ws_files_section(state: WorkspaceSettingsState, dark_mode: Signal<bool>) -> impl IntoElement {
  let on_load = state.on_load_files.clone();
  let on_delete = state.on_delete_file.clone();
  let files_sig = state.files;
  let loading_sig = state.files_loading;
  let loaded_sig = state.files_loaded;
  let status_sig = state.files_status;

  view()
    .test_id("ws-files-section")
    .w_full()
    .gap(px(8.0))
    .child(
      view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
          text("附件与引用反查")
            .text_size(px(12.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || palette(dark_mode.get()).text_muted),
        )
        .child(
          button()
            .test_id("ws-files-refresh-btn")
            .px_2p5()
            .py_1()
            .rounded(px(6.0))
            .border_1()
            .border_color(move || palette(dark_mode.get()).border_normal)
            .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
            .on_press(move || on_load())
            .child(
              text(move || {
                if loading_sig.get() {
                  "加载中…"
                } else if loaded_sig.get() {
                  "刷新附件"
                } else {
                  "查看附件"
                }
              })
              .text_size(px(11.5))
              .text_color(move || palette(dark_mode.get()).text_primary),
            ),
        ),
    )
    .child(when(
      move || status_sig.get().is_some(),
      move || {
        let p = palette(dark_mode.get());
        let (msg, is_err) = status_sig.get().unwrap_or_default();
        text(msg)
          .text_size(px(11.5))
          .text_color(if is_err { p.danger } else { p.success })
      },
    ))
    .child(when(
      move || loaded_sig.get(),
      move || {
        let on_del = on_delete.clone();
        dynamic(move || {
          let list = files_sig.get();
          let p = palette(dark_mode.get());
          if list.is_empty() {
            return view().w_full().child(
              text("当前工作区暂无已上传附件。")
                .text_size(px(12.0))
                .text_color(p.text_faint),
            );
          }
          let unref_count = list.iter().filter(|f| f.reference_count == 0).count();
          let total_bytes: u64 = list.iter().map(|f| f.byte_size.max(0) as u64).sum();
          let mut col = view().w_full().gap(px(6.0)).child(
            text(tf!(
              "共 {} 个附件 · {} · {} 个未引用",
              "{} attachments · {} · {} unused",
              list.len(),
              format_bytes_binary(total_bytes),
              unref_count
            ))
            .text_size(px(11.5))
            .text_color(p.text_faint),
          );
          for f in list.into_iter().take(50) {
            let fid = f.id.clone();
            let on_del_row = on_del.clone();
            let ref_summary = if f.reference_count == 0 {
              t!("未引用").to_string()
            } else {
              let titles: Vec<String> = f
                .referenced_by
                .iter()
                .take(2)
                .map(|r| {
                  if r.is_deleted {
                    tf!("{}（回收站）", "{} (trash)", r.title)
                  } else {
                    r.title.clone()
                  }
                })
                .collect();
              if f.reference_count > 2 {
                tf!(
                  "被 {} 篇引用：{} 等",
                  "Used in {} pages: {} and more",
                  f.reference_count,
                  titles.join(t!("、"))
                )
              } else {
                tf!(
                  "被 {} 篇引用：{}",
                  "Used in {} pages: {}",
                  f.reference_count,
                  titles.join(t!("、"))
                )
              }
            };
            col = col.child(
              view()
                .w_full()
                .px_2p5()
                .py_1p5()
                .rounded(px(6.0))
                .bg(p.surface_sunken)
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                  view()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(px(2.0))
                    .child(
                      text(format!(
                        "{} · {}",
                        f.original_name,
                        format_bytes_binary(f.byte_size.max(0) as u64)
                      ))
                      .text_size(px(12.0))
                      .text_color(p.text_primary)
                      .truncate(),
                    )
                    .child(
                      text(ref_summary)
                        .text_size(px(11.0))
                        .text_color(if f.reference_count == 0 {
                          p.warning
                        } else {
                          p.text_muted
                        })
                        .truncate(),
                    ),
                )
                .child(if f.reference_count == 0 {
                  button()
                    .test_id(&format!("ws-file-del-{}", f.id))
                    .px_2()
                    .py_1()
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(p.danger)
                    .on_press(move || on_del_row(fid.clone()))
                    .child(text("删除").text_size(px(11.0)).text_color(p.danger))
                    .into_element()
                } else {
                  view()
                    .px_2()
                    .py_1()
                    .rounded(px(5.0))
                    .bg(p.surface_hover)
                    .child(text("引用中").text_size(px(11.0)).text_color(p.text_faint))
                    .into_element()
                }),
            );
          }
          col
        })
      },
    ))
}

fn ws_rename_section(
  state: WorkspaceSettingsState,
  draft: Signal<String>,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  let on_rename_submit = state.on_rename.clone();
  let on_rename_btn = state.on_rename.clone();

  view()
    .w_full()
    .gap(px(8.0))
    .child(
      text("重命名工作区")
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(move || palette(dark_mode.get()).text_muted),
    )
    .child(
      view()
        .w_full()
        .flex_row()
        .items_center()
        .gap_2()
        .child(
          input()
            .test_id("ws-settings-rename-input")
            .flex_1()
            .h(px(34.0))
            .px_3()
            .rounded(px(6.0))
            .border_1()
            .border_color(move || palette(dark_mode.get()).border_normal)
            .bg(move || palette(dark_mode.get()).surface_base)
            .text_size(px(13.0))
            .text_color(move || palette(dark_mode.get()).text_primary)
            .placeholder(ui("工作区名称"))
            .value(move || draft.get())
            .on_change(move |v: &str| draft.set(v.to_owned()))
            .on_submit(move |v: &str| {
              let trimmed = v.trim();
              if !trimmed.is_empty() {
                on_rename_submit(trimmed.to_string());
              }
            }),
        )
        .child(
          button()
            .test_id("ws-settings-rename-save")
            .accessibility_label(ui("保存工作区名称"))
            .h(px(34.0))
            .px_3()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .bg(move || palette(dark_mode.get()).accent)
            .on_press(move || {
              let trimmed = draft.get_untracked().trim().to_string();
              if !trimmed.is_empty() {
                on_rename_btn(trimmed);
              }
            })
            .child(
              text("保存")
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || palette(dark_mode.get()).on_primary),
            ),
        ),
    )
}

fn ws_members_section(
  state: WorkspaceSettingsState,
  invite_email: Signal<String>,
  invite_role: Signal<String>,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  view().w_full().child(dynamic(move || {
    let p = palette(dark_mode.get());
    if !state.is_cloud.get() {
      return view()
        .test_id("ws-members-local-empty")
        .w_full()
        .p(px(14.0))
        .rounded(px(8.0))
        .bg(p.surface_raised)
        .border_1()
        .border_color(p.border_subtle)
        .items_center()
        .gap(px(6.0))
        .child(users_icon(p.text_faint_hex))
        .child(
          text("本地工作区没有成员")
            .text_size(px(13.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.text_primary),
        )
        .child(
          text("它只存在这台设备上，不需要账号，也不能共享。用工作区菜单里的「上云…」把它变成云端工作区，就能邀请协作者。")
            .text_size(px(12.0))
            .text_color(p.text_faint),
        )
        .into_element();
    }

    let can_manage = state.can_manage.get();
    let members = state.members.get();
    let pending = state.pending_invitations.get();
    let status = state.invite_status.get();

    let mut col = view().w_full().gap(px(10.0)).child(
      view()
        .flex_row()
        .items_center()
        .gap_2()
        .child(users_icon(p.text_muted_hex))
        .child(
          text("成员")
            .text_size(px(14.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.text_primary),
        ),
    );

    if can_manage {
      let cur_role = invite_role.get();
      let on_inv = state.on_invite.clone();
      let mut role_row = view().flex_row().items_center().gap_1();
      for role_opt in INVITE_ROLES {
        let active = cur_role == *role_opt;
        let r_str = *role_opt;
        role_row = role_row.child(
          button()
            .test_id(&format!("ws-invite-role-{r_str}"))
            .accessibility_label(tf!("角色 {r_str}", "Role {r_str}"))
            .px_2()
            .py_1()
            .rounded(px(6.0))
            .border_1()
            .border_color(if active { p.border_strong } else { p.border_normal })
            .bg(if active { p.surface_hover } else { p.surface_base })
            .on_press(move || invite_role.set(r_str.to_string()))
            .child(
              text(r_str)
                .text_size(px(12.0))
                .font_weight(if active { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                .text_color(if active { p.text_primary } else { p.text_muted }),
            ),
        );
      }

      col = col.child(
        view()
          .test_id("ws-member-invite-section")
          .w_full()
          .gap(px(8.0))
          .child(
            input()
              .test_id("ws-invite-email-input")
              .w_full()
              .h(px(34.0))
              .px_3()
              .rounded(px(6.0))
              .border_1()
              .border_color(p.border_normal)
              .bg(p.surface_base)
              .text_size(px(13.0))
              .text_color(p.text_primary)
              .placeholder(ui("成员邮箱"))
              .value(move || invite_email.get())
              .on_change(move |v: &str| invite_email.set(v.to_owned())),
          )
          .child(
            view()
              .w_full()
              .flex_row()
              .items_center()
              .justify_between()
              .gap_2()
              .child(role_row)
              .child(
                button()
                  .test_id("ws-invite-submit-btn")
                  .accessibility_label(ui("邀请成员"))
                  .h(px(30.0))
                  .px_3()
                  .items_center()
                  .justify_center()
                  .rounded(px(6.0))
                  .bg(p.accent)
                  .on_press(move || {
                    let email = invite_email.get_untracked().trim().to_string();
                    if !email.is_empty() {
                      on_inv(email, invite_role.get_untracked());
                      invite_email.set(String::new());
                    }
                  })
                  .child(
                    text("邀请")
                      .text_size(px(12.5))
                      .font_weight(FontWeight::MEDIUM)
                      .text_color(p.on_primary),
                  ),
              ),
          ),
      );

      if let Some((msg, is_err)) = status {
        col = col.child(
          text(msg)
            .text_size(px(12.0))
            .text_color(if is_err { p.danger } else { p.success }),
        );
      }

      if !pending.is_empty() {
        let mut p_list = view().w_full().gap(px(6.0)).child(
          text("待接受的邀请")
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.text_muted),
        );
        for (i, inv) in pending.into_iter().enumerate() {
          let revoke = state.on_revoke_invitation.clone();
          let inv_id = inv.id;
          p_list = p_list.child(
            view()
              .test_id(&format!("ws-pending-invite-{i}"))
              .w_full()
              .px_2()
              .py_1()
              .flex_row()
              .items_center()
              .gap_2()
              .rounded(px(6.0))
              .bg(p.surface_raised)
              .child(mail_icon(p.text_faint_hex))
              .child(
                text(format!("{} · {}", inv.email, inv.role))
                  .flex_1()
                  .text_size(px(12.5))
                  .text_color(p.text_primary)
                  .truncate(),
              )
              .child(
                view()
                  .px(px(6.0))
                  .py(px(2.0))
                  .rounded(px(6.0))
                  .bg(p.warning_wash)
                  .child(text("待接受").text_size(px(11.0)).text_color(p.warning)),
              )
              .child(
                button()
                  .test_id(&format!("ws-revoke-invite-{i}"))
                  .accessibility_label(ui("撤回邀请"))
                  .w(px(24.0))
                  .h(px(24.0))
                  .items_center()
                  .justify_center()
                  .rounded(px(6.0))
                  .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                  .on_press(move || revoke(inv_id.clone()))
                  .child(mica_icons::close_sm(p.text_faint_hex)),
              ),
          );
        }
        col = col.child(p_list);
      }
    }

    if members.is_empty() {
      col = col.child(text("未加载成员。").text_size(px(12.5)).text_color(p.text_faint));
    } else {
      for (i, m) in members.into_iter().enumerate() {
        let can_edit_member = can_manage && m.role != "owner";
        let on_cycle_role = state.on_change_member_role.clone();
        let on_rm = state.on_remove_member.clone();
        let uid_role = m.user_id.clone();
        let uid_rm = m.user_id.clone();
        let next_role = match m.role.as_str() {
          "admin" => "editor",
          "editor" => "viewer",
          _ => "admin",
        };
        let label_name = if m.display_name.trim().is_empty() {
          m.email.clone()
        } else {
          m.display_name.clone()
        };

        let mut row = view()
          .test_id(&format!("ws-member-row-{i}"))
          .w_full()
          .px_2()
          .py_2()
          .flex_row()
          .items_center()
          .gap_2()
          .rounded(px(8.0))
          .border_1()
          .border_color(p.border_subtle)
          .bg(p.surface_base)
          .child(crate::user_avatar::user_avatar_static(
            dark_mode,
            m.avatar_url.clone(),
            &m.display_name,
            &m.email,
            28.0,
            12.0,
            Some(p.surface_sunken),
          ))
          .child(
            view()
              .flex_1()
              .min_w(px(0.0))
              .child(
                text(label_name)
                  .text_size(px(13.0))
                  .font_weight(FontWeight::MEDIUM)
                  .text_color(p.text_primary)
                  .truncate(),
              )
              .child(
                text(m.email)
                  .text_size(px(11.5))
                  .text_color(p.text_faint)
                  .truncate(),
              ),
          );

        if can_edit_member {
          row = row
            .child(
              button()
                .test_id(&format!("ws-member-role-{i}"))
                .accessibility_label(ui("切换成员角色"))
                .px_2()
                .py_1()
                .rounded(px(6.0))
                .bg(p.surface_sunken)
                .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                .on_press(move || on_cycle_role(uid_role.clone(), next_role.to_string()))
                .child(text(m.role).text_size(px(11.5)).text_color(p.text_primary)),
            )
            .child(
              button()
                .test_id(&format!("ws-member-remove-{i}"))
                .accessibility_label(ui("移除成员"))
                .w(px(24.0))
                .h(px(24.0))
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .hover(move |s| s.bg(palette(dark_mode.get_untracked()).danger_wash))
                .on_press(move || on_rm(uid_rm.clone()))
                .child(mica_icons::trash_icon(p.danger_hex)),
            );
        } else {
          row = row.child(
            view()
              .px_2()
              .py_1()
              .rounded(px(6.0))
              .bg(p.surface_sunken)
              .child(text(m.role).text_size(px(11.5)).text_color(p.text_muted)),
          );
        }
        col = col.child(row);
      }
    }

    col.into_element()
  }))
}

fn ws_delete_section(
  state: WorkspaceSettingsState,
  confirm_delete: Signal<bool>,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  view().w_full().child(dynamic(move || {
    let p = palette(dark_mode.get());
    let ws_name = crate::i18n::workspace_label(&state.workspace_name.get());
    if !confirm_delete.get() {
      return button()
        .test_id("ws-settings-delete-btn")
        .accessibility_label(ui("删除工作区"))
        .w_full()
        .px_3()
        .py_2()
        .flex_row()
        .items_center()
        .justify_center()
        .gap_2()
        .rounded(px(6.0))
        .border_1()
        .border_color(p.border_normal)
        .bg(p.danger_wash)
        .on_press(move || confirm_delete.set(true))
        .child(mica_icons::trash_icon(p.danger_hex))
        .child(
          text("删除工作区")
            .text_size(px(13.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.danger),
        )
        .into_element();
    }

    let on_del = state.on_delete_workspace.clone();
    view()
      .test_id("ws-settings-delete-confirm")
      .w_full()
      .p_3()
      .rounded(px(8.0))
      .border_1()
      .border_color(p.danger)
      .bg(p.danger_wash)
      .gap(px(10.0))
      .child(
        text(tf!(
          "删除“{ws_name}”及其所有页面吗？此操作不可撤销。",
          "Delete “{ws_name}” and all its pages? This can't be undone."
        ))
        .text_size(px(12.5))
        .text_color(p.danger),
      )
      .child(
        view()
          .flex_row()
          .items_center()
          .justify_end()
          .gap_2()
          .child(
            button()
              .test_id("ws-settings-cancel-delete")
              .px_3()
              .py_1()
              .rounded(px(6.0))
              .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
              .on_press(move || confirm_delete.set(false))
              .child(text("取消").text_size(px(12.5)).text_color(p.text_primary)),
          )
          .child(
            button()
              .test_id("ws-settings-confirm-delete")
              .px_3()
              .py_1()
              .rounded(px(6.0))
              .bg(p.danger)
              .on_press(move || {
                confirm_delete.set(false);
                on_del();
              })
              .child(
                text("确认删除")
                  .text_size(px(12.5))
                  .font_weight(FontWeight::MEDIUM)
                  .text_color(p.on_primary),
              ),
          ),
      )
      .into_element()
  }))
}

// ============================================================================
// 2. OverviewPane (Breadcrumb + Cards / List Mode + Dashed Leader + Empty State)
// ============================================================================

/// Lightweight summary of a folder's first few direct children used to draw the
/// stacked paper preview sheets peeking out of a skeuomorphic folder card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverviewChildPeek {
  pub view_id: Uuid,
  pub name: String,
  pub icon: Option<String>,
  pub is_folder: bool,
  pub preview: Option<mica_client::DocThumbPreview>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverviewItem {
  pub view_id: Uuid,
  pub object_id: Uuid,
  pub name: String,
  pub icon: Option<String>,
  pub is_folder: bool,
  pub child_count: usize,
  pub updated_label: String,
  pub created_label: String,
  pub modified_col_label: String,
  pub visited_label: String,
  pub preview_children: Vec<OverviewChildPeek>,
  pub preview: Option<mica_client::DocThumbPreview>,
}

const FOLDER_OVERVIEW_MODES_PREF_KEY: &str = "folderOverviewModesV1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverviewMode {
  Cards,
  List,
  DbTable,
  DbBoard,
  DbGallery,
}

impl OverviewMode {
  pub fn as_pref_str(self) -> &'static str {
    match self {
      Self::Cards => "cards",
      Self::List => "list",
      Self::DbTable => "db_table",
      Self::DbBoard => "db_board",
      Self::DbGallery => "db_gallery",
    }
  }

  pub fn from_pref_str(raw: &str) -> Self {
    match raw {
      "list" => Self::List,
      "db_table" => Self::DbTable,
      "db_board" => Self::DbBoard,
      "db_gallery" => Self::DbGallery,
      _ => Self::Cards,
    }
  }
}

pub fn load_folder_overview_mode(
  vault: &mica_client::storage::VaultStore,
  folder_id: Option<Uuid>,
) -> OverviewMode {
  let key = folder_id
    .map(|id| id.to_string())
    .unwrap_or_else(|| "__root__".to_string());
  vault
    .get_pref(FOLDER_OVERVIEW_MODES_PREF_KEY)
    .and_then(|raw| serde_json::from_str::<std::collections::HashMap<String, String>>(&raw).ok())
    .and_then(|map| map.get(&key).map(|s| OverviewMode::from_pref_str(s)))
    .unwrap_or(OverviewMode::Cards)
}

pub fn save_folder_overview_mode(
  vault: &mica_client::storage::VaultStore,
  folder_id: Option<Uuid>,
  mode: OverviewMode,
) {
  let key = folder_id
    .map(|id| id.to_string())
    .unwrap_or_else(|| "__root__".to_string());
  let mut map: std::collections::HashMap<String, String> = vault
    .get_pref(FOLDER_OVERVIEW_MODES_PREF_KEY)
    .and_then(|raw| serde_json::from_str(&raw).ok())
    .unwrap_or_default();
  map.insert(key, mode.as_pref_str().to_string());
  if let Ok(json) = serde_json::to_string(&map) {
    let _ = vault.set_pref(FOLDER_OVERVIEW_MODES_PREF_KEY, &json);
  }
}

#[allow(clippy::too_many_arguments)]
pub fn overview_pane_view_with_db(
  breadcrumb: Signal<Vec<(Option<Uuid>, String)>>,
  items: Signal<Vec<OverviewItem>>,
  sort_order: Signal<TreeSortOrder>,
  dark_mode: Signal<bool>,
  on_open_item: Rc<dyn Fn(Uuid, bool)>,
  on_nav_folder: Rc<dyn Fn(Option<Uuid>)>,
  on_new_page: Rc<dyn Fn()>,
  on_reorder_current: Rc<dyn Fn(Vec<Uuid>)>,
  on_move_into_folder: Rc<dyn Fn(Uuid, Uuid)>,
  on_change_sort: Rc<dyn Fn(TreeSortOrder)>,
  sidebar_cb: Rc<SidebarCallbacks>,
  db_cb: Option<crate::database_view::DatabaseViewCallbacks>,
  folder_id: Option<Signal<Option<Uuid>>>,
  vault: Option<Rc<mica_client::storage::VaultStore>>,
) -> impl IntoElement {
  let has_db = db_cb.is_some();
  let initial_mode = match (&vault, folder_id) {
    (Some(v), Some(fid_sig)) => load_folder_overview_mode(v, fid_sig.get_untracked()),
    _ => OverviewMode::Cards,
  };
  let mode = signal(initial_mode);
  if let (Some(v), Some(fid_sig)) = (vault.clone(), folder_id) {
    effect(move || {
      let fid = fid_sig.get();
      let saved = load_folder_overview_mode(&v, fid);
      if mode.get_untracked() != saved {
        mode.set(saved);
      }
    });
  }
  let on_select_mode: Rc<dyn Fn(OverviewMode)> = {
    let v_save = vault;
    Rc::new(move |next: OverviewMode| {
      mode.set(next);
      if let (Some(v), Some(fid_sig)) = (&v_save, folder_id) {
        save_folder_overview_mode(v, fid_sig.get_untracked(), next);
      }
    })
  };
  let pane_width = signal(960.0_f32);
  let content_width = signal(912.0_f32);
  let sort_menu_open = signal(false);
  let item_menu_state: Signal<Option<OverviewItemMenuState>> = signal(None);

  let open_item_menu: Rc<dyn Fn(OverviewItem, f32, f32)> = Rc::new(move |item, page_x, page_y| {
    sort_menu_open.set(false);
    item_menu_state.set(Some(OverviewItemMenuState {
      view_id: item.view_id,
      object_id: item.object_id,
      name: item.name,
      icon: item.icon,
      is_folder: item.is_folder,
      x: page_x,
      y: page_y,
    }));
  });

  let manual_sort_enabled = computed(move || sort_order.get().is_manual());

  let grid_cb = crate::folder_card_grid::OverviewGridCallbacks {
    on_open_item: on_open_item.clone(),
    on_reorder_current,
    on_move_into_folder,
    on_open_item_menu: open_item_menu.clone(),
    manual_sort_enabled,
  };

  let is_empty = computed(move || items.get().is_empty());
  let is_db_mode = computed(move || {
    matches!(
      mode.get(),
      OverviewMode::DbTable | OverviewMode::DbBoard | OverviewMode::DbGallery
    )
  });
  let show_cards = computed(move || !is_empty.get() && mode.get() == OverviewMode::Cards);
  let show_list = computed(move || !is_empty.get() && mode.get() == OverviewMode::List);

  view()
    .test_id("overview-pane")
    .relative()
    .flex_1()
    .min_h(px(0.0))
    .w_full()
    .bg(move || palette(dark_mode.get()).surface_base)
    .on_layout(move |b: &Bounds<Points>| {
      let w = f32::from(b.size.width).max(260.0);
      if (pane_width.get_untracked() - w).abs() > 2.0 {
        pane_width.set(w);
        content_width.set((w - 48.0).max(220.0));
      }
    })
    .child(overview_breadcrumb(
      breadcrumb,
      dark_mode,
      on_nav_folder,
      sidebar_cb.on_rename_view.clone(),
      sidebar_cb.on_copy_path.clone(),
    ))
    .child(
      scroll().flex_1().min_h(px(0.0)).child(
        view()
          .w_full()
          .px(px(24.0))
          .pb(px(24.0))
          .gap(px(18.0))
          .child(overview_header(
            mode,
            has_db,
            sort_order,
            sort_menu_open,
            dark_mode,
            on_select_mode,
            db_cb.as_ref().and_then(|c| c.on_ai_summary.clone()),
          ))
          .child(when(move || is_empty.get() && !is_db_mode.get(), {
            let np = on_new_page.clone();
            move || {
              let p = palette(dark_mode.get());
              overview_empty_state(dark_mode, p, np.clone())
            }
          }))
          .child(when(move || is_db_mode.get(), {
            let db_opt = db_cb.clone();
            move || {
              let Some(cb) = db_opt.clone() else {
                return view().into_element();
              };
              let layout = computed(move || match mode.get() {
                OverviewMode::DbBoard => crate::database_view::DbLayout::Board,
                OverviewMode::DbGallery => crate::database_view::DbLayout::Gallery,
                _ => crate::database_view::DbLayout::Table,
              });
              crate::database_view::database_pane_view(layout, items, dark_mode, cb).into_element()
            }
          }))
          .child(when(move || show_cards.get(), {
            let gcb = grid_cb.clone();
            move || {
              crate::folder_card_grid::overview_card_grid_view(
                items,
                content_width,
                dark_mode,
                gcb.clone(),
              )
            }
          }))
          .child(when(move || show_list.get(), {
            let open_cb = on_open_item.clone();
            let sort_cb = on_change_sort.clone();
            let menu_cb = open_item_menu.clone();
            move || {
              let open_inner = open_cb.clone();
              let sort_inner = sort_cb.clone();
              let menu_inner = menu_cb.clone();
              dynamic(move || {
                let list = items.get();
                let cur_sort = sort_order.get();
                let p = palette(dark_mode.get());
                let content_w = (pane_width.get() - 48.0).max(220.0);
                overview_multi_column_list(
                  list,
                  content_w,
                  cur_sort,
                  dark_mode,
                  p,
                  open_inner.clone(),
                  sort_inner.clone(),
                  menu_inner.clone(),
                )
              })
            }
          })),
      ),
    )
    .child(sort_menu_popover(
      sort_menu_open,
      sort_order,
      dark_mode,
      None,
      Some(24.0),
      84.0,
      on_change_sort,
    ))
    .child(overview_item_menu_overlay(
      item_menu_state,
      dark_mode,
      sidebar_cb,
    ))
}

fn overview_breadcrumb(
  breadcrumb: Signal<Vec<(Option<Uuid>, String)>>,
  dark_mode: Signal<bool>,
  on_nav_folder: Rc<dyn Fn(Option<Uuid>)>,
  on_rename_folder: Rc<dyn Fn(Uuid, String)>,
  on_copy_path: Rc<dyn Fn(Option<Uuid>)>,
) -> impl IntoElement {
  let editing_folder: Signal<Option<Uuid>> = signal(None);
  let draft_sig = signal(String::new());
  let draft_buf: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
  let committed = Rc::new(Cell::new(false));
  let copied_path = signal(false);
  let copied_path_gen = signal(0u64);

  view()
    .test_id("overview-breadcrumb")
    .w_full()
    .px(px(24.0))
    .pt(px(18.0))
    .pb(px(10.0))
    .child(dynamic(move || {
      let p = palette(dark_mode.get());
      let raw = breadcrumb.get();
      let active_edit = editing_folder.get();
      let mut trail: Vec<(Option<Uuid>, String)> = Vec::with_capacity(raw.len() + 1);
      if raw.first().is_none_or(|(id, _)| id.is_some()) {
        trail.push((None, t!(crate::folder_overview::ROOT_LABEL).to_string()));
      }
      trail.extend(raw);

      let current_target_id = trail.last().and_then(|(id, _)| *id);
      let last_idx = trail.len().saturating_sub(1);
      let mut row = view().flex_row().flex_wrap().items_center().gap(px(4.0));
      for (i, (folder_id, label)) in trail.into_iter().enumerate() {
        if i > 0 {
          row = row.child(
            view()
              .px(px(2.0))
              .child(mica_icons::chevron_right(p.text_faint_hex)),
          );
        }
        let is_current = i == last_idx;
        if is_current {
          if let Some(fid) = folder_id {
            if active_edit == Some(fid) {
              let input_ref = element_ref();
              let iref_focus = input_ref;
              let did_focus = Rc::new(Cell::new(false));
              let draft_chg = draft_buf.clone();
              let draft_blur = draft_buf.clone();
              let committed_sub = committed.clone();
              let committed_blur = committed.clone();
              let committed_esc = committed.clone();
              let orig_sub = label.clone();
              let orig_blur = label.clone();
              let ren_sub = on_rename_folder.clone();
              let ren_blur = on_rename_folder.clone();

              row = row.child(
                input()
                  .element_ref(&input_ref)
                  .test_id("overview-breadcrumb-rename-input")
                  .placeholder(ui("文件夹名称"))
                  .submit_behavior(SubmitBehavior::Submit)
                  .w(px(200.0))
                  .h(px(26.0))
                  .px(px(6.0))
                  .rounded(px(5.0))
                  .border_1()
                  .border_color(p.accent)
                  .bg(p.surface_base)
                  .text_size(px(13.0))
                  .font_weight(FontWeight::MEDIUM)
                  .text_color(p.text_primary)
                  .value(move || draft_sig.try_get().unwrap_or_default())
                  .on_layout(move |b: &Bounds<Points>| {
                    if !did_focus.get() && b.size.width.0 > 0.0 && b.size.height.0 > 0.0 {
                      did_focus.set(true);
                      spawn(async move {
                        timer(std::time::Duration::from_millis(0)).await;
                        if editing_folder.try_get() == Some(Some(fid)) {
                          iref_focus.focus();
                          iref_focus.select_all();
                        }
                      });
                    }
                  })
                  .on_change(move |v: &str| {
                    *draft_chg.borrow_mut() = v.to_owned();
                    let _ = draft_sig.try_set(v.to_owned());
                  })
                  .on_submit(move |submitted: &str| {
                    if committed_sub.get() {
                      return;
                    }
                    committed_sub.set(true);
                    let trimmed = submitted.trim();
                    if !trimmed.is_empty() && trimmed != orig_sub {
                      ren_sub(fid, trimmed.to_owned());
                    }
                    let _ = editing_folder.try_set(None);
                  })
                  .on_blur(move || {
                    if committed_blur.get() || editing_folder.try_get() != Some(Some(fid)) {
                      return;
                    }
                    committed_blur.set(true);
                    let draft = draft_blur.borrow().clone();
                    let trimmed = draft.trim();
                    if !trimmed.is_empty() && trimmed != orig_blur {
                      ren_blur(fid, trimmed.to_owned());
                    }
                    let _ = editing_folder.try_set(None);
                  })
                  .on_key_press(move |k: &str| {
                    if k == "Escape" {
                      committed_esc.set(true);
                      let _ = editing_folder.try_set(None);
                    }
                  }),
              );
            } else {
              let start_label = label.clone();
              let draft_start = draft_buf.clone();
              let committed_start = committed.clone();
              row = row.child(crate::tooltip::with_tooltip(
                button()
                  .test_id("overview-breadcrumb-current")
                  .accessibility_label(ui("点击重命名文件夹"))
                  .px_1()
                  .py(px(2.0))
                  .rounded(px(6.0))
                  .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                  .on_press(move || {
                    *draft_start.borrow_mut() = start_label.clone();
                    let _ = draft_sig.try_set(start_label.clone());
                    committed_start.set(false);
                    let _ = editing_folder.try_set(Some(fid));
                  })
                  .child(
                    text(label)
                      .text_size(px(13.0))
                      .font_weight(FontWeight::MEDIUM)
                      .text_color(p.text_primary),
                  ),
                "点击重命名文件夹",
              ));
            }
          } else {
            row = row.child(
              text(label)
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_primary),
            );
          }
        } else {
          let nav = on_nav_folder.clone();
          row = row.child(
            button()
              .test_id(&format!("overview-crumb-{i}"))
              .accessibility_label(tf!("返回 {label}", "Back to {label}"))
              .px_1()
              .py(px(2.0))
              .rounded(px(6.0))
              .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
              .on_press(move || {
                let _ = editing_folder.try_set(None);
                nav(folder_id);
              })
              .child(text(label).text_size(px(13.0)).text_color(p.text_muted)),
          );
        }
      }
      let on_copy_btn = on_copy_path.clone();
      row = row.child(crate::tooltip::with_tooltip(
        button()
          .test_id("overview-copy-path-btn")
          .accessibility_label(ui("复制文件夹路径"))
          .w(px(26.0))
          .h(px(26.0))
          .flex_shrink_0()
          .items_center()
          .justify_center()
          .rounded(px(5.0))
          .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
          .on_press(move || {
            crate::tooltip::hide_tooltip();
            on_copy_btn(current_target_id);
            copied_path.set(true);
            let next_gen = copied_path_gen.get_untracked().wrapping_add(1);
            copied_path_gen.set(next_gen);
            spawn(async move {
              timer(std::time::Duration::from_millis(1600)).await;
              if copied_path_gen.try_get() == Some(next_gen) {
                let _ = copied_path.try_set(false);
              }
            });
          })
          .child(dynamic(move || {
            let pal = palette(dark_mode.get());
            if copied_path.get() {
              mica_icons::check_icon("#16A34A")
            } else {
              mica_icons::copy_icon(pal.text_muted_hex)
            }
          })),
        "复制路径",
      ));
      row
    }))
}

fn overview_header(
  mode: Signal<OverviewMode>,
  has_db: bool,
  sort_order: Signal<TreeSortOrder>,
  sort_menu_open: Signal<bool>,
  dark_mode: Signal<bool>,
  on_select_mode: Rc<dyn Fn(OverviewMode)>,
  on_ai_summary: Option<Rc<dyn Fn()>>,
) -> impl IntoElement {
  let has_summary = on_ai_summary.is_some();
  view()
    .w_full()
    .flex_row()
    .flex_wrap()
    .items_center()
    .justify_between()
    .gap_2()
    .child(
      text("内容")
        .text_size(px(13.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(move || palette(dark_mode.get()).text_muted),
    )
    .child(
      view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(when(
          move || has_summary,
          move || {
            let cb = on_ai_summary.clone();
            button()
              .test_id("overview-ai-summary-btn")
              .px(px(10.0))
              .h(px(28.0))
              .rounded(px(6.0))
              .border_1()
              .border_color(move || palette(dark_mode.get()).border_normal)
              .bg(move || palette(dark_mode.get()).surface_sunken)
              .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
              .items_center()
              .justify_center()
              .on_press(move || {
                if let Some(ref f) = cb {
                  f();
                }
              })
              .child(
                text("✨ AI 总结")
                  .text_size(px(12.0))
                  .font_weight(FontWeight::MEDIUM)
                  .text_color(move || palette(dark_mode.get()).accent),
              )
          },
        ))
        .child(sort_trigger_button(
          "overview-sort-btn",
          sort_order,
          sort_menu_open,
          dark_mode,
        ))
        .child(dynamic(move || {
          let p = palette(dark_mode.get());
          let cur = mode.get();
          let m_cards = on_select_mode.clone();
          let m_list = on_select_mode.clone();
          let m_table = on_select_mode.clone();
          let m_board = on_select_mode.clone();
          let m_gallery = on_select_mode.clone();
          let mut switcher = view()
            .p(px(2.0))
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(p.border_normal)
            .child(mode_toggle_btn(
              "overview-mode-cards",
              "卡片视图",
              cur == OverviewMode::Cards,
              dark_mode,
              p,
              grid_icon(if cur == OverviewMode::Cards {
                p.text_primary_hex
              } else {
                p.text_faint_hex
              }),
              move || m_cards(OverviewMode::Cards),
            ))
            .child(mode_toggle_btn(
              "overview-mode-list",
              "列表视图",
              cur == OverviewMode::List,
              dark_mode,
              p,
              mica_icons::list_bullet(if cur == OverviewMode::List {
                p.text_primary_hex
              } else {
                p.text_faint_hex
              }),
              move || m_list(OverviewMode::List),
            ));
          if has_db {
            switcher = switcher
              .child(db_mode_pill(
                "overview-mode-db-table",
                "表格",
                cur == OverviewMode::DbTable,
                dark_mode,
                p,
                move || m_table(OverviewMode::DbTable),
              ))
              .child(db_mode_pill(
                "overview-mode-db-board",
                "看板",
                cur == OverviewMode::DbBoard,
                dark_mode,
                p,
                move || m_board(OverviewMode::DbBoard),
              ))
              .child(db_mode_pill(
                "overview-mode-db-gallery",
                "画廊",
                cur == OverviewMode::DbGallery,
                dark_mode,
                p,
                move || m_gallery(OverviewMode::DbGallery),
              ));
          }
          switcher
        })),
    )
}

fn db_mode_pill(
  tid: &'static str,
  label: &'static str,
  selected: bool,
  dark_mode: Signal<bool>,
  p: MicaPalette,
  on_press: impl Fn() + 'static,
) -> impl IntoElement {
  button()
    .test_id(tid)
    .accessibility_label(ui(label))
    .px(px(8.0))
    .h(px(28.0))
    .items_center()
    .justify_center()
    .rounded(px(6.0))
    .bg(if selected {
      p.accent_soft
    } else {
      p.surface_base
    })
    .hover(move |s| {
      let pal = palette(dark_mode.get_untracked());
      s.bg(if selected {
        pal.accent_soft
      } else {
        pal.surface_sunken
      })
    })
    .on_press(on_press)
    .child(
      text(label)
        .text_size(px(12.0))
        .font_weight(if selected {
          FontWeight::SEMIBOLD
        } else {
          FontWeight::NORMAL
        })
        .text_color(if selected { p.accent } else { p.text_muted }),
    )
}

#[allow(clippy::too_many_arguments)]
fn mode_toggle_btn(
  tid: &'static str,
  label: &'static str,
  selected: bool,
  dark_mode: Signal<bool>,
  p: MicaPalette,
  icon: Svg,
  on_press: impl Fn() + 'static,
) -> impl IntoElement {
  button()
    .test_id(tid)
    .accessibility_label(ui(label))
    .w(px(32.0))
    .h(px(28.0))
    .items_center()
    .justify_center()
    .rounded(px(6.0))
    .bg(if selected {
      p.surface_hover
    } else {
      p.surface_base
    })
    .hover(move |s| {
      let pal = palette(dark_mode.get_untracked());
      s.bg(if selected {
        pal.surface_hover
      } else {
        pal.surface_sunken
      })
    })
    .on_press(on_press)
    .child(icon)
}

fn overview_empty_state(
  dark_mode: Signal<bool>,
  p: MicaPalette,
  on_new_page: Rc<dyn Fn()>,
) -> impl IntoElement {
  view()
    .test_id("overview-empty")
    .w_full()
    .px(px(26.0))
    .py(px(40.0))
    .items_center()
    .gap(px(10.0))
    .child(
      view()
        .w(px(46.0))
        .h(px(46.0))
        .rounded(px(8.0))
        .bg(p.surface_sunken)
        .items_center()
        .justify_center()
        .child(mica_icons::folder(p.text_faint_hex)),
    )
    .child(
      text("这里还没有内容")
        .text_size(px(14.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.text_primary),
    )
    .child(
      text("新建一篇页面，或从侧栏把已有页面移进来。")
        .text_size(px(13.0))
        .text_color(p.text_faint),
    )
    .child(
      button()
        .test_id("overview-empty-new-page")
        .accessibility_label(ui("新建页面"))
        .mt(px(4.0))
        .px(px(14.0))
        .py(px(7.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(p.border_strong)
        .bg(p.surface_hover)
        .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_sunken))
        .on_press(move || on_new_page())
        .child(
          text("新建页面")
            .text_size(px(13.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.text_primary),
        ),
    )
}

// ============================================================================
// 3. HomeScreen Empty-Tab Start Pane (max_w 440px)
// ============================================================================

/// Centered `max_w(440px)` empty-tab start pane:
/// `新建页面 (Ctrl+N)`, `搜索页面 (Ctrl+Shift+F)`, divider, and `最近编辑` list.
pub fn home_screen_view(
  recent_pages: Signal<Vec<(Uuid, String, String)>>,
  dark_mode: Signal<bool>,
  on_new_page: Rc<dyn Fn()>,
  on_open_search: Rc<dyn Fn()>,
  on_open_page: Rc<dyn Fn(Uuid)>,
) -> impl IntoElement {
  view()
    .test_id("home-screen")
    .flex_1()
    .w_full()
    .h_full()
    .items_center()
    .justify_center()
    .bg(move || palette(dark_mode.get()).surface_base)
    .child(
      scroll().w_full().child(
        view()
          .w_full()
          .items_center()
          .px(px(32.0))
          .py(px(48.0))
          .child(
            view()
              .w_full()
              .max_w(px(440.0))
              .gap(px(4.0))
              .child(home_action_row(
                "home-new-page-btn",
                "新建页面",
                "Ctrl+N",
                dark_mode,
                move |p| mica_icons::plus(p.text_muted_hex),
                on_new_page,
              ))
              .child(home_action_row(
                "home-search-btn",
                "搜索页面",
                "Ctrl+Shift+F",
                dark_mode,
                move |p| mica_icons::search(p.text_muted_hex),
                on_open_search,
              ))
              .child(dynamic(move || {
                let recents = recent_pages.get();
                if recents.is_empty() {
                  return view().into_element();
                }
                let p = palette(dark_mode.get());
                let mut col = view()
                  .w_full()
                  .pt(px(12.0))
                  .gap(px(4.0))
                  .child(view().w_full().h(px(1.0)).bg(p.border_subtle))
                  .child(
                    view().px_3().pt(px(10.0)).pb(px(2.0)).child(
                      text("最近编辑")
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_faint),
                    ),
                  );
                for (i, (doc_id, title, meta)) in recents.into_iter().enumerate() {
                  let open = on_open_page.clone();
                  let display_title = if title.trim().is_empty() {
                    t!("新页面").to_string()
                  } else {
                    title
                  };
                  col = col.child(
                    button()
                      .test_id(&format!("home-recent-{i}"))
                      .accessibility_label(tf!(
                        "打开最近编辑 {display_title}",
                        "Open recently edited {display_title}"
                      ))
                      .w_full()
                      .px_3()
                      .py(px(10.0))
                      .flex_row()
                      .items_center()
                      .gap_3()
                      .rounded(px(8.0))
                      .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                      .on_press(move || open(doc_id))
                      .child(mica_icons::history_icon(p.text_muted_hex))
                      .child(
                        text(display_title)
                          .flex_1()
                          .text_size(px(14.0))
                          .text_color(p.text_primary)
                          .truncate(),
                      )
                      .child(text(meta).text_size(px(12.0)).text_color(p.text_faint)),
                  );
                }
                col.into_element()
              })),
          ),
      ),
    )
}

fn home_action_row(
  tid: &'static str,
  label: &'static str,
  hint: &'static str,
  dark_mode: Signal<bool>,
  icon_fn: impl Fn(MicaPalette) -> Svg + 'static,
  on_press: Rc<dyn Fn()>,
) -> impl IntoElement {
  button()
    .test_id(tid)
    .accessibility_label(ui(label))
    .w_full()
    .px_3()
    .py(px(12.0))
    .flex_row()
    .items_center()
    .gap_3()
    .rounded(px(8.0))
    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
    .on_press(move || on_press())
    .child(dynamic(move || icon_fn(palette(dark_mode.get()))))
    .child(
      text(label)
        .flex_1()
        .text_size(px(14.0))
        .text_color(move || palette(dark_mode.get()).text_primary)
        .truncate(),
    )
    .child(
      text(hint)
        .text_size(px(12.0))
        .text_color(move || palette(dark_mode.get()).text_faint),
    )
}

// ============================================================================
// Inline 1.5px Stroke SVG Helpers
// ============================================================================

fn stroked_svg(size_px: f32, color: &str, body: &str) -> Svg {
  let markup = format!(
    r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20" fill="none" stroke="{color}" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"##
  );
  svg(ImageSrc::svg_markup(&markup))
    .w(px(size_px))
    .h(px(size_px))
}

fn grid_icon(color: &str) -> Svg {
  stroked_svg(
    15.0,
    color,
    r##"<rect x="3.5" y="3.5" width="5.2" height="5.2" rx="1"/><rect x="11.3" y="3.5" width="5.2" height="5.2" rx="1"/><rect x="3.5" y="11.3" width="5.2" height="5.2" rx="1"/><rect x="11.3" y="11.3" width="5.2" height="5.2" rx="1"/>"##,
  )
}

fn users_icon(color: &str) -> Svg {
  stroked_svg(
    16.0,
    color,
    r##"<circle cx="8" cy="7.2" r="2.6"/><path d="M3.2 15.8C3.6 13.1 5.6 11.8 8 11.8C10.4 11.8 12.4 13.1 12.8 15.8"/><circle cx="13.8" cy="7.8" r="2"/><path d="M13.6 12C15.3 12.2 16.6 13.4 17 15.5"/>"##,
  )
}

fn mail_icon(color: &str) -> Svg {
  stroked_svg(
    15.0,
    color,
    r##"<rect x="3" y="5" width="14" height="10" rx="1.6"/><path d="M3.5 5.8L10 10.6L16.5 5.8"/>"##,
  )
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn format_bytes_binary_matches_expected_units() {
    assert_eq!(format_bytes_binary(512), "512 B");
    assert_eq!(format_bytes_binary(1024), "1.0 KiB");
    assert_eq!(format_bytes_binary(5 * 1024 * 1024), "5.0 MiB");
    assert_eq!(format_bytes_binary(2 * 1024 * 1024 * 1024), "2.0 GiB");
  }

  #[test]
  fn folder_overview_mode_persists_independently_per_folder() {
    let vault = mica_client::storage::VaultStore::in_memory();
    let folder_a = Uuid::new_v4();
    let folder_b = Uuid::new_v4();

    assert_eq!(load_folder_overview_mode(&vault, None), OverviewMode::Cards);
    assert_eq!(
      load_folder_overview_mode(&vault, Some(folder_a)),
      OverviewMode::Cards
    );

    save_folder_overview_mode(&vault, Some(folder_a), OverviewMode::DbBoard);
    save_folder_overview_mode(&vault, Some(folder_b), OverviewMode::DbGallery);
    save_folder_overview_mode(&vault, None, OverviewMode::DbTable);

    assert_eq!(
      load_folder_overview_mode(&vault, Some(folder_a)),
      OverviewMode::DbBoard
    );
    assert_eq!(
      load_folder_overview_mode(&vault, Some(folder_b)),
      OverviewMode::DbGallery
    );
    assert_eq!(
      load_folder_overview_mode(&vault, None),
      OverviewMode::DbTable
    );
  }
}
