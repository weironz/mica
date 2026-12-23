//! Main workspace shell layout tree extracted from `lib.rs` to keep the root
//! entry point concise and well below the per-file line budget.

use std::{cell::RefCell, rc::Rc};

use mica_client::PageTreeModel;
use nsh_core::{
  geometry::{Bounds, Points, px},
  prelude::*,
};
use uuid::Uuid;

#[cfg(not(target_arch = "wasm32"))]
use crate::app_modals::record_startup_probe_once;
use crate::{
  MODE_DOC, MODE_FOLDER, MODE_TAG, OpenTab, app_chrome,
  app_chrome::{EmbeddedBoardEdit, TopBarProps},
  cloud_sync, comment_panel, comments, database_view, e2ee_views,
  editor_bridge::MicaDocumentBridge,
  editor_view,
  editor_view::EditorHeaderProps,
  extension_views, folder_overview, image_blocks,
  mica_theme::palette,
  responsive_shell, right_sidebar,
  right_sidebar::{RightSidebarExtras, RightSidebarProps},
  settings_view, sidebar,
  sidebar::SidebarCallbacks,
  split_view,
  storage::VaultStore,
  tags, workspace_ai_qa, workspace_views, zoom_controller,
};

pub(crate) struct MainShellRootProps {
  pub(crate) allow_local: bool,
  pub(crate) dark_mode: Signal<bool>,
  pub(crate) is_narrow: Memo<bool>,
  pub(crate) viewport_width: Signal<f32>,
  pub(crate) sidebar_open: Signal<bool>,
  pub(crate) sidebar_width: Signal<f32>,
  pub(crate) right_panel_open: Signal<bool>,
  pub(crate) outline_dock_sig: Signal<settings_view::OutlineDockPosition>,
  pub(crate) app_menu_open: Signal<bool>,
  pub(crate) workspace_menu_open: Signal<bool>,
  pub(crate) account_menu_open: Signal<bool>,
  pub(crate) new_tab_menu_open: Signal<bool>,
  pub(crate) world_switcher_open: Signal<bool>,
  pub(crate) world_start_in_auth: Signal<bool>,
  pub(crate) workspace_settings_open: Signal<bool>,
  pub(crate) selected_cloud_origin: Signal<String>,
  pub(crate) server_url: Signal<String>,
  pub(crate) active_origin: Signal<String>,
  pub(crate) active_workspace_id: Signal<Uuid>,
  pub(crate) workspace_name: Signal<String>,
  pub(crate) account_name: Signal<String>,
  pub(crate) is_cloud_signed_in: Signal<bool>,
  pub(crate) active_doc: Signal<Option<Uuid>>,
  pub(crate) active_title: Signal<String>,
  pub(crate) active_mode: Signal<u8>,
  pub(crate) doc_loading: Signal<bool>,
  pub(crate) doc_load_error: Signal<Option<String>>,
  pub(crate) tree: Rc<RefCell<PageTreeModel>>,
  pub(crate) vault: Rc<VaultStore>,
  pub(crate) tree_rev: Signal<u64>,
  pub(crate) focused_nav_id: Signal<Option<Uuid>>,
  pub(crate) root_focused: Signal<bool>,
  pub(crate) favorite_pages: Signal<Vec<(Uuid, String)>>,
  pub(crate) open_tabs: Signal<Vec<OpenTab>>,
  pub(crate) active_tab_idx: Signal<usize>,
  pub(crate) narrow_tab_count: Signal<usize>,
  pub(crate) narrow_tabs_open: Signal<bool>,
  pub(crate) narrow_tab_entries: Signal<Vec<responsive_shell::NarrowTabEntry>>,
  pub(crate) can_go_back: Memo<bool>,
  pub(crate) can_go_forward: Memo<bool>,
  pub(crate) embedded_board_edit: Signal<Option<EmbeddedBoardEdit>>,
  pub(crate) split_pane: split_view::SplitPaneState,
  pub(crate) split_handlers: split_view::SplitHandlers,
  pub(crate) image_ctx: image_blocks::ImageContext,
  pub(crate) bridge: Rc<MicaDocumentBridge>,
  pub(crate) editor_header: Rc<EditorHeaderProps>,
  pub(crate) sidebar_cb: Rc<SidebarCallbacks>,
  pub(crate) right_props: Rc<RightSidebarProps>,
  pub(crate) right_extras: Rc<RightSidebarExtras>,
  pub(crate) comments_ctl: comments::CommentsController,
  pub(crate) zoom_ctrl: zoom_controller::ZoomController,
  pub(crate) sidebar_inline_rename_ctl: sidebar::SidebarInlineRenameSignal,
  pub(crate) cloud_session: cloud_sync::CloudSessionHandles,
  pub(crate) e2ee_state: e2ee_views::E2eeAppState,
  pub(crate) e2ee_on_rotate_epoch: Rc<dyn Fn(Uuid, Option<Uuid>)>,
  pub(crate) e2ee_on_unlock_recovery: Rc<dyn Fn(Uuid, String)>,
  pub(crate) e2ee_on_start_pairing: Rc<dyn Fn(Uuid)>,
  pub(crate) home_recents: Signal<Vec<(Uuid, String, String)>>,
  pub(crate) overview_crumbs: Signal<Vec<(Option<Uuid>, String)>>,
  pub(crate) overview_items: Signal<Vec<workspace_views::OverviewItem>>,
  pub(crate) overview_folder: Signal<Option<Uuid>>,
  pub(crate) tree_sort_order: Signal<mica_client::TreeSortOrder>,
  pub(crate) global_tag_index: Signal<tags::GlobalTagIndex>,
  pub(crate) selected_tag_filters: Signal<Vec<String>>,
  pub(crate) workspace_ai_qa: workspace_ai_qa::WorkspaceAiQaState,
  pub(crate) on_nav_back: Rc<dyn Fn()>,
  pub(crate) on_nav_forward: Rc<dyn Fn()>,
  pub(crate) on_select_doc: Rc<dyn Fn(Uuid, String)>,
  pub(crate) on_close_tab_at: Rc<dyn Fn(usize)>,
  pub(crate) on_new_page: Rc<dyn Fn()>,
  pub(crate) on_open_search: Rc<dyn Fn()>,
  pub(crate) on_reorder_views: Rc<dyn Fn(Option<Uuid>, Vec<Uuid>)>,
  pub(crate) on_open_graph_with_tag: Rc<dyn Fn(Option<String>)>,
  pub(crate) open_doc_internal: Rc<dyn Fn(Uuid, String, bool, bool)>,
  pub(crate) create_page_in_parent:
    Rc<dyn Fn(crate::tree_dnd::CreatePlacement, String, String, bool)>,
}

pub(crate) fn render_main_shell_root(p: MainShellRootProps) -> View {
  let MainShellRootProps {
    allow_local,
    dark_mode,
    is_narrow,
    viewport_width,
    sidebar_open,
    sidebar_width,
    right_panel_open,
    outline_dock_sig,
    app_menu_open,
    workspace_menu_open,
    account_menu_open,
    new_tab_menu_open,
    world_switcher_open,
    world_start_in_auth,
    workspace_settings_open,
    selected_cloud_origin,
    server_url,
    active_origin,
    active_workspace_id,
    workspace_name,
    account_name,
    is_cloud_signed_in,
    active_doc,
    active_title,
    active_mode,
    doc_loading,
    doc_load_error,
    tree,
    vault,
    tree_rev,
    focused_nav_id,
    root_focused,
    favorite_pages,
    open_tabs,
    active_tab_idx,
    narrow_tab_count,
    narrow_tabs_open,
    narrow_tab_entries,
    can_go_back,
    can_go_forward,
    embedded_board_edit,
    split_pane,
    split_handlers,
    image_ctx,
    bridge,
    editor_header,
    sidebar_cb,
    right_props,
    right_extras,
    comments_ctl,
    zoom_ctrl,
    sidebar_inline_rename_ctl,
    cloud_session,
    e2ee_state,
    e2ee_on_rotate_epoch,
    e2ee_on_unlock_recovery,
    e2ee_on_start_pairing,
    home_recents,
    overview_crumbs,
    overview_items,
    overview_folder,
    tree_sort_order,
    global_tag_index,
    selected_tag_filters,
    workspace_ai_qa,
    on_nav_back,
    on_nav_forward,
    on_select_doc,
    on_close_tab_at,
    on_new_page,
    on_open_search,
    on_reorder_views,
    on_open_graph_with_tag,
    open_doc_internal,
    create_page_in_parent,
  } = p;

  let sel_for_tabs = on_select_doc.clone();
  let close_tab_ui = on_close_tab_at.clone();
  let zoom_wheel = zoom_ctrl;
  let inline_rename_up = sidebar_inline_rename_ctl;
  let nav_back_aux = on_nav_back.clone();
  let nav_fwd_aux = on_nav_forward.clone();
  let e2ee_state_for_rot_banner = e2ee_state.clone();
  let e2ee_state_for_gate = e2ee_state.clone();
  let e2ee_state_for_toggle = e2ee_state_for_gate.clone();

  view()
    .flex_1()
    .relative()
    .bg(move || palette(dark_mode.get()).surface_base)
    .on_aux_click(move |e: &AuxClickEvent| match e.button {
      AuxClickButton::Back => nav_back_aux(),
      AuxClickButton::Forward => nav_fwd_aux(),
      _ => {}
    })
    .on_mouse_up(move |_: &nsh_core::MouseEvent| {
      if inline_rename_up.hit_inside.replace(false) {
        return;
      }
      inline_rename_up.request_commit();
    })
    .on_wheel(move |ev: &nsh_core::WheelEvent| {
      if embedded_board_edit.get_untracked().is_some() {
        return;
      }
      zoom_wheel.handle_wheel(ev);
    })
    .on_pinch_start(|_: &GestureEvent| {})
    .on_layout(move |b: &Bounds<Points>| {
      let w = b.size.width.0;
      #[cfg(not(target_arch = "wasm32"))]
      if w > 0.0 && b.size.height.0 > 0.0 {
        record_startup_probe_once();
      }
      if w > 0.0 && (viewport_width.get_untracked() - w).abs() > 2.0 {
        spawn(async move {
          if (viewport_width.get_untracked() - w).abs() > 2.0 {
            viewport_width.set(w);
          }
        });
      }
    })
    .child(when(move || allow_local, {
      let on_nav_back = on_nav_back.clone();
      let on_nav_forward = on_nav_forward.clone();
      let sel_for_tabs = sel_for_tabs.clone();
      let close_tab_ui = close_tab_ui.clone();
      let on_split_tab = split_handlers.on_open_in_split.clone();
      let on_win_tab = split_handlers.on_open_in_new_window.clone();
      move || {
        app_chrome::render_top_bar(TopBarProps {
          dark_mode,
          is_narrow,
          sidebar_open,
          sidebar_width,
          right_panel_open,
          app_menu_open,
          workspace_menu_open,
          account_menu_open,
          new_tab_menu_open,
          active_title,
          narrow_tab_count,
          narrow_tabs_open,
          open_tabs,
          active_tab_idx,
          active_mode,
          can_go_back,
          can_go_forward,
          on_nav_back: on_nav_back.clone(),
          on_nav_forward: on_nav_forward.clone(),
          on_select_tab: sel_for_tabs.clone(),
          on_close_tab: close_tab_ui.clone(),
          on_open_in_split: on_split_tab.clone(),
          on_open_in_new_window: on_win_tab.clone(),
        })
      }
    }))
    .child(
      // Main workspace body: Resizable Left Sidebar + Editor/Board + Resizable Right Sidebar
      view()
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .flex_row()
        .child(when(move || !is_narrow.get() && sidebar_open.get(), {
          let t = tree.clone();
          let cb = sidebar_cb.clone();
          move || {
            sidebar::sidebar_view(
              t.clone(),
              tree_rev,
              active_doc,
              focused_nav_id,
              root_focused,
              favorite_pages,
              sidebar_width,
              workspace_name,
              account_name,
              dark_mode,
              cb.clone(),
            )
          }
        }))
        .child(when(
          move || {
            !is_narrow.get()
              && right_panel_open.get()
              && outline_dock_sig.get() == settings_view::OutlineDockPosition::Left
          },
          {
            let rp = right_props.clone();
            let re = right_extras.clone();
            move || {
              view()
                .test_id("outline-left-dock")
                .h_full()
                .border_r_1()
                .border_color(move || palette(dark_mode.get()).border_subtle)
                .child(right_sidebar::right_sidebar_view_with_extras(
                  rp.clone(),
                  re.clone(),
                ))
            }
          },
        ))
        .child(
          view()
            .flex_1()
            .flex_col()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .h_full()
            .overflow_hidden()
            .bg(move || palette(dark_mode.get()).surface_base)
            .child(when(
              move || {
                cloud_sync::is_cloud_origin(&active_origin.get()) && !is_cloud_signed_in.get()
              },
              move || {
                app_chrome::render_cloud_relogin_banner(
                  dark_mode,
                  Rc::new(move || {
                    let srv = server_url.get_untracked();
                    if cloud_sync::is_cloud_origin(&srv) {
                      selected_cloud_origin.set(srv);
                    }
                    world_start_in_auth.set(true);
                    world_switcher_open.set(true);
                  }),
                )
              },
            ))
            .child(e2ee_views::e2ee_workspace_rotation_banner(
              e2ee_state_for_rot_banner,
              active_origin,
              active_workspace_id,
              dark_mode,
              e2ee_on_rotate_epoch,
              Rc::new(move || workspace_settings_open.set(true)),
            ))
            .child(split_view::render_split_container(
              split_pane,
              is_narrow,
              active_doc,
              dark_mode,
              vault.clone(),
              image_ctx,
              split_handlers.on_open_in_split.clone(),
              split_handlers.on_swap_to_main.clone(),
              split_handlers.on_open_in_new_window.clone(),
              split_handlers.on_save_right_md.clone(),
              view()
                .flex_1()
                .relative()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .w_full()
                .overflow_hidden()
                .child(extension_views::body(dark_mode))
                .child(when(
                  {
                    let e2 = e2ee_state_for_gate.clone();
                    move || e2.is_workspace_locked(&active_origin.get(), active_workspace_id.get())
                  },
                  {
                    let e2 = e2ee_state_for_gate;
                    let on_unlock = e2ee_on_unlock_recovery;
                    let on_pair = e2ee_on_start_pairing;
                    move || {
                      let ws_id = active_workspace_id.get_untracked();
                      view().absolute().inset_0().z_index(12).child(
                        e2ee_views::e2ee_locked_gate_pane(
                          e2.clone(),
                          ws_id,
                          dark_mode,
                          on_unlock.clone(),
                          on_pair.clone(),
                        ),
                      )
                    }
                  },
                ))
                // Over the locked page, which hides the page header and its button.
                .child(when(
                  move || {
                    !allow_local
                      && (is_narrow.get() || !sidebar_open.get())
                      && (active_mode.get() != MODE_DOC
                        || active_doc.get().is_none()
                        || e2ee_state_for_toggle
                          .is_workspace_locked(&active_origin.get(), active_workspace_id.get()))
                  },
                  move || app_chrome::render_web_sidebar_toggle(sidebar_open, dark_mode),
                ))
                .child(when(
                  move || active_mode.get() == MODE_DOC && active_doc.get().is_some(),
                  {
                    let br = bridge;
                    let hdr = editor_header;
                    move || editor_view::editor_view(br.clone(), hdr.clone(), dark_mode)
                  },
                ))
                .child(when(
                  move || {
                    active_mode.get() == MODE_DOC
                      && active_doc.get().is_none()
                      && !doc_loading.get()
                      && doc_load_error.get().is_none()
                  },
                  {
                    let (np, os, sel, tree_o) = (
                      on_new_page.clone(),
                      on_open_search,
                      on_select_doc.clone(),
                      tree.clone(),
                    );
                    move || {
                      let (sel, tree_o) = (sel.clone(), tree_o.clone());
                      view().absolute().inset_0().z_index(5).child(
                        workspace_views::home_screen_view(
                          home_recents,
                          dark_mode,
                          np.clone(),
                          os.clone(),
                          Rc::new(move |doc_id: Uuid| {
                            let title = tree_o
                              .borrow()
                              .all_live_rows()
                              .into_iter()
                              .find(|r| r.object_id == doc_id)
                              .map(|r| r.name)
                              .unwrap_or_default();
                            sel(doc_id, title);
                          }),
                        ),
                      )
                    }
                  },
                ))
                .child(when(
                  move || active_mode.get() == MODE_DOC && doc_loading.get(),
                  move || app_chrome::render_doc_loading_skeleton(active_title, dark_mode),
                ))
                .child(when(
                  move || {
                    active_mode.get() == MODE_DOC
                      && !doc_loading.get()
                      && doc_load_error.get().is_some()
                  },
                  {
                    let retry_open = open_doc_internal;
                    let retry_cs = cloud_session.clone();
                    move || {
                      let retry_open = retry_open.clone();
                      let retry_cs = retry_cs.clone();
                      app_chrome::render_doc_load_error_overlay(
                        active_title,
                        doc_load_error,
                        is_cloud_signed_in,
                        dark_mode,
                        Rc::new(move || {
                          let srv = server_url.get_untracked();
                          if cloud_sync::is_cloud_origin(&srv) {
                            selected_cloud_origin.set(srv);
                          }
                          world_start_in_auth.set(true);
                          world_switcher_open.set(true);
                        }),
                        Rc::new(move || {
                          if let Some(did) = active_doc.get_untracked() {
                            retry_open(did, active_title.get_untracked(), false, false);
                          } else {
                            let origin = active_origin.get_untracked();
                            let ws_id = active_workspace_id.get_untracked();
                            let ws_name = workspace_name.get_untracked();
                            if cloud_sync::is_cloud_origin(&origin) && !ws_id.is_nil() {
                              retry_cs.begin_cloud_workspace_switch(
                                origin.clone(),
                                ws_id,
                                ws_name.clone(),
                              );
                              retry_cs.refresh_workspace(origin, ws_id, ws_name, None);
                            }
                          }
                        }),
                      )
                    }
                  },
                ))
                .child(when(move || active_mode.get() == MODE_FOLDER, {
                  let (sel, np, reorder, ov_sidebar_cb, tree_f) = (
                    on_select_doc.clone(),
                    on_new_page.clone(),
                    on_reorder_views,
                    sidebar_cb.clone(),
                    tree.clone(),
                  );
                  let (db_cs, db_vault, db_e2ee, db_save, db_create, db_sel, db_qa) = (
                    cloud_session,
                    vault,
                    e2ee_state,
                    split_handlers.on_set_doc_property.clone(),
                    create_page_in_parent,
                    on_select_doc.clone(),
                    workspace_ai_qa.clone(),
                  );
                  move || {
                    let db_cb = database_view::build_database_callbacks(
                      tree_f.clone(),
                      db_cs.clone(),
                      db_vault.clone(),
                      db_e2ee.clone(),
                      active_origin,
                      active_workspace_id,
                      overview_folder,
                      active_mode,
                      db_qa.clone(),
                      db_sel.clone(),
                      db_save.clone(),
                      db_create.clone(),
                    );
                    folder_overview::render_overview_pane(folder_overview::OverviewPaneWiring {
                      tree: tree_f.clone(),
                      overview_crumbs,
                      overview_items,
                      overview_folder,
                      active_mode,
                      tree_sort_order,
                      dark_mode,
                      on_select_doc: sel.clone(),
                      on_new_page: np.clone(),
                      on_reorder_views: reorder.clone(),
                      sidebar_cb: ov_sidebar_cb.clone(),
                      db_cb: Some(db_cb),
                      vault: db_vault.clone(),
                    })
                  }
                }))
                .child(when(move || active_mode.get() == MODE_TAG, {
                  let (sel_tg, og_tg, qa_tg) = (
                    on_select_doc.clone(),
                    on_open_graph_with_tag,
                    workspace_ai_qa,
                  );
                  move || {
                    let (sel_c, qa_c) = (sel_tg.clone(), qa_tg.clone());
                    tags::tag_aggregate_view(
                      global_tag_index,
                      selected_tag_filters,
                      dark_mode,
                      Rc::new(move |did, title| {
                        active_mode.set(MODE_DOC);
                        sel_c(did, title);
                      }),
                      og_tg.clone(),
                      Some(Rc::new(move |label, ids| {
                        qa_c.open_summary_for_docs(
                          label,
                          ids,
                          workspace_ai_qa::K_WEEKLY_SUMMARY_PROMPT.into(),
                        );
                      })),
                    )
                  }
                })),
            )),
        )
        .child(when(
          move || {
            !is_narrow.get()
              && right_panel_open.get()
              && outline_dock_sig.get() == settings_view::OutlineDockPosition::Right
          },
          {
            let rp = right_props.clone();
            let re = right_extras.clone();
            move || right_sidebar::right_sidebar_view_with_extras(rp.clone(), re.clone())
          },
        )),
    )
    // Narrow-viewport (< 768px) overlay drawers & compact tab dropdown
    .child(when(move || is_narrow.get() && sidebar_open.get(), {
      let t = tree;
      let cb = sidebar_cb;
      move || {
        responsive_shell::mobile_drawer_overlay(
          "mobile-left-drawer",
          false,
          sidebar_open,
          dark_mode,
          sidebar::sidebar_view(
            t.clone(),
            tree_rev,
            active_doc,
            focused_nav_id,
            root_focused,
            favorite_pages,
            sidebar_width,
            workspace_name,
            account_name,
            dark_mode,
            cb.clone(),
          ),
        )
      }
    }))
    .child(when(move || is_narrow.get() && right_panel_open.get(), {
      let rp = right_props;
      let re = right_extras;
      move || {
        responsive_shell::mobile_drawer_overlay(
          "mobile-right-drawer",
          true,
          right_panel_open,
          dark_mode,
          right_sidebar::right_sidebar_view_with_extras(rp.clone(), re.clone()),
        )
      }
    }))
    .child(responsive_shell::narrow_tab_popover_view(
      narrow_tabs_open,
      narrow_tab_entries,
      dark_mode,
      {
        let sel = on_select_doc;
        Rc::new(move |idx: usize, doc_id: Uuid, title: String| {
          active_tab_idx.set(idx);
          sel(doc_id, title);
        })
      },
      on_close_tab_at,
      on_new_page,
    ))
    .child({
      let (submit, close) = (comments_ctl.clone(), comments_ctl);
      comment_panel::add_comment_modal(
        submit.composer_open,
        submit.composer_quote,
        dark_mode,
        Rc::new(move |body: String| submit.submit(body)),
        Rc::new(move || close.close_composer()),
      )
    })
}
