//! Floating sidebar context menu overlay (page, folder, batch, favorite).

use super::*;

// ── Floating Context Menu Overlay ─────────────────────────────────────────────

pub(super) fn open_tree_context_menu(ctx: &TreeRowContext, row: TreeRow, x: f32, y: f32) {
  let sel = ctx.selection.get_untracked();
  let target = if sel.acts_on_selection(row.view_id) {
    let visible = ctx.tree.borrow().visible_rows();
    ContextMenuTarget::Batch {
      ids: independent_selection(&sel.ids, &visible),
    }
  } else {
    ContextMenuTarget::TreeRow {
      view_id: row.view_id,
      object_id: row.object_id,
      name: row.name,
      icon: row.icon,
      is_folder: row.is_folder,
      expanded: row.expanded,
    }
  };
  ctx
    .context_menu
    .set(Some(ContextMenuState { target, x, y }));
}

pub(super) fn context_menu_overlay(ctx: Rc<TreeRowContext>) -> impl IntoElement {
  let dark_mode = ctx.dark_mode;
  let context_menu = ctx.context_menu;

  when(move || context_menu.get().is_some(), {
    let ctx_outer = ctx.clone();
    move || {
      let ctx_in = ctx_outer.clone();
      let Some(menu) = context_menu.get_untracked() else {
        return view().into_element();
      };
      let p = palette(dark_mode.get());
      let mut panel = view()
        .test_id("sidebar-context-menu")
        .w(px(220.0))
        .py_1()
        .rounded(px(8.0))
        .border_1()
        .border_color(p.border_normal)
        .bg(p.surface_overlay);

      match menu.target {
        ContextMenuTarget::Favorite { doc_id } => {
          let cb_rm = ctx_in.cb.clone();
          let cb_tab = ctx_in.cb.clone();
          let fav_title = ctx_in
            .tree
            .borrow()
            .visible_rows()
            .into_iter()
            .find(|r| !r.is_folder && (r.object_id == doc_id || r.view_id == doc_id))
            .map(|r| r.name)
            .unwrap_or_else(|| "新页面".to_string());
          let cb_split = ctx_in.cb.clone();
          let cb_win = ctx_in.cb.clone();
          let fav_title_split = fav_title.clone();
          let fav_title_win = fav_title.clone();
          panel = panel
            .child(menu_item_row(
              "ctx-favorite-open-new-tab",
              "在新标签页打开",
              dark_mode,
              false,
              move || {
                context_menu.set(None);
                (cb_tab.on_open_in_new_tab)(doc_id, fav_title.clone());
              },
            ))
            .child(menu_item_row(
              "ctx-favorite-open-split-pane",
              "在右侧打开",
              dark_mode,
              false,
              move || {
                context_menu.set(None);
                (cb_split.on_open_in_split_pane)(doc_id, fav_title_split.clone());
              },
            ))
            .child(menu_item_row(
              "ctx-favorite-open-new-window",
              "在新窗口中打开",
              dark_mode,
              false,
              move || {
                context_menu.set(None);
                (cb_win.on_open_in_new_window)(doc_id, fav_title_win.clone());
              },
            ))
            .child(menu_divider(dark_mode))
            .child(menu_item_row(
              "ctx-favorite-remove",
              "取消收藏",
              dark_mode,
              false,
              move || {
                context_menu.set(None);
                (cb_rm.on_remove_favorite)(doc_id);
              },
            ));
        }
        ContextMenuTarget::Batch { ids } => {
          let n = ids.len();
          let (cb_mv, cb_cp, cb_del) = (ctx_in.cb.clone(), ctx_in.cb.clone(), ctx_in.cb.clone());
          let (ids_mv, ids_cp, ids_del) = (ids.clone(), ids.clone(), ids);
          let sel_sig = ctx_in.selection;
          panel = panel
            .child(menu_item_row(
              "ctx-batch-move",
              format!("移动 {n} 项到工作区…"),
              dark_mode,
              false,
              move || {
                context_menu.set(None);
                (cb_mv.on_transfer_move)(ids_mv.clone());
              },
            ))
            .child(menu_item_row(
              "ctx-batch-copy",
              format!("复制 {n} 项到工作区…"),
              dark_mode,
              false,
              move || {
                context_menu.set(None);
                (cb_cp.on_transfer_copy)(ids_cp.clone());
              },
            ))
            .child(menu_divider(dark_mode))
            .child(menu_item_row(
              "ctx-batch-delete",
              format!("删除 {n} 项"),
              dark_mode,
              true,
              move || {
                context_menu.set(None);
                (cb_del.on_batch_trash)(ids_del.clone());
                let mut s = sel_sig.get_untracked();
                if s.clear() {
                  sel_sig.set(s);
                }
              },
            ));
        }
        ContextMenuTarget::TreeRow {
          view_id,
          object_id,
          name,
          icon,
          is_folder,
          expanded,
        } => {
          let (r_open, r_view, r_init) = (
            ctx_in.rename_modal_open,
            ctx_in.rename_modal_view,
            ctx_in.rename_modal_initial,
          );
          let (e_open, e_view, e_cur) = (
            ctx_in.emoji_modal_open,
            ctx_in.emoji_modal_view,
            ctx_in.emoji_modal_current,
          );
          let rename_name = name.clone();
          let cb_rename_host = ctx_in.cb.on_open_rename_modal.clone();
          let cb_emoji_host = ctx_in.cb.on_open_emoji_modal.clone();
          let (cb_dup, cb_mv, cb_cp, cb_del) = (
            ctx_in.cb.clone(),
            ctx_in.cb.clone(),
            ctx_in.cb.clone(),
            ctx_in.cb.clone(),
          );

          if !is_folder {
            let cb_tab = ctx_in.cb.clone();
            let cb_split = ctx_in.cb.clone();
            let cb_win = ctx_in.cb.clone();
            let cb_tpl = ctx_in.cb.clone();
            let name_split = name.clone();
            let name_win = name.clone();
            let name_tpl = name.clone();
            panel = panel
              .child(menu_item_row(
                "ctx-open-new-tab",
                "在新标签页打开",
                dark_mode,
                false,
                move || {
                  context_menu.set(None);
                  (cb_tab.on_open_in_new_tab)(object_id, name.clone());
                },
              ))
              .child(menu_item_row(
                "ctx-open-split-pane",
                "在右侧打开",
                dark_mode,
                false,
                move || {
                  context_menu.set(None);
                  (cb_split.on_open_in_split_pane)(object_id, name_split.clone());
                },
              ))
              .child(menu_item_row(
                "ctx-open-new-window",
                "在新窗口中打开",
                dark_mode,
                false,
                move || {
                  context_menu.set(None);
                  (cb_win.on_open_in_new_window)(object_id, name_win.clone());
                },
              ))
              .child(menu_item_row(
                "ctx-save-template",
                "存为模板",
                dark_mode,
                false,
                move || {
                  context_menu.set(None);
                  (cb_tpl.on_save_as_template)(object_id, name_tpl.clone());
                },
              ));
          } else {
            let (cb_np, cb_nf, cb_ntpl) = (ctx_in.cb.clone(), ctx_in.cb.clone(), ctx_in.cb.clone());
            panel = panel
              .child(menu_item_row(
                "ctx-new-child-page",
                "新建子页面",
                dark_mode,
                false,
                move || {
                  context_menu.set(None);
                  (cb_np.on_new_child_page)(view_id);
                },
              ))
              .child(menu_item_row(
                "ctx-new-child-from-template",
                "从模板新建子页面…",
                dark_mode,
                false,
                move || {
                  context_menu.set(None);
                  (cb_ntpl.on_open_templates)(Some(view_id));
                },
              ))
              .child(menu_item_row(
                "ctx-new-child-folder",
                "新建子文件夹",
                dark_mode,
                false,
                move || {
                  context_menu.set(None);
                  (cb_nf.on_new_child_folder)(view_id);
                },
              ));
            if let Some(share_fn) = ctx_in.cb.on_share_folder.clone() {
              panel = panel.child(menu_item_row(
                "ctx-share-folder",
                "公开分享文件夹…",
                dark_mode,
                false,
                move || {
                  context_menu.set(None);
                  share_fn(view_id);
                },
              ));
            }
          }

          let cb_copy_path = ctx_in.cb.on_copy_path.clone();
          panel = panel
            .child(menu_item_row(
              "ctx-copy-path",
              "复制路径",
              dark_mode,
              false,
              move || {
                context_menu.set(None);
                cb_copy_path(Some(view_id));
              },
            ))
            .child(menu_item_row(
              "ctx-rename",
              "重命名",
              dark_mode,
              false,
              move || {
                context_menu.set(None);
                if let Some(open_r) = &cb_rename_host {
                  open_r(view_id, rename_name.clone());
                } else {
                  r_view.set(Some(view_id));
                  r_init.set(rename_name.clone());
                  r_open.set(true);
                }
              },
            ))
            .child(menu_item_row(
              "ctx-set-icon",
              "设置图标",
              dark_mode,
              false,
              move || {
                context_menu.set(None);
                if let Some(open_e) = &cb_emoji_host {
                  open_e(view_id, icon.clone());
                } else {
                  e_view.set(Some(view_id));
                  e_cur.set(icon.clone());
                  e_open.set(true);
                }
              },
            ))
            .child(menu_item_row(
              "ctx-duplicate",
              "创建副本",
              dark_mode,
              false,
              move || {
                context_menu.set(None);
                (cb_dup.on_duplicate_view)(view_id);
              },
            ))
            .child(menu_item_row("ctx-move-up", "上移", dark_mode, false, {
              let mv = ctx_in.cb.on_move_view.clone();
              move || {
                context_menu.set(None);
                mv(view_id, -1);
              }
            }))
            .child(menu_item_row("ctx-move-down", "下移", dark_mode, false, {
              let mv = ctx_in.cb.on_move_view.clone();
              move || {
                context_menu.set(None);
                mv(view_id, 1);
              }
            }));

          if is_folder {
            let (tree_tog, rev_tog) = (ctx_in.tree.clone(), ctx_in.tree_rev);
            let (cb_bk, cb_md, cb_if, cb_id) = (
              ctx_in.cb.clone(),
              ctx_in.cb.clone(),
              ctx_in.cb.clone(),
              ctx_in.cb.clone(),
            );
            panel = panel
              .child(menu_item_row(
                "ctx-toggle-children",
                if expanded {
                  "收起子项"
                } else {
                  "展开子项"
                },
                dark_mode,
                false,
                move || {
                  context_menu.set(None);
                  tree_tog.borrow_mut().toggle_expanded(view_id);
                  rev_tog.set(rev_tog.get_untracked() + 1);
                },
              ))
              .child(menu_divider(dark_mode))
              .child(menu_item_row(
                "ctx-export-backup",
                "备份(Mica 格式)",
                dark_mode,
                false,
                move || {
                  context_menu.set(None);
                  (cb_bk.on_export_folder_backup)(view_id);
                },
              ))
              .child(menu_item_row(
                "ctx-export-markdown",
                "导出为 Markdown",
                dark_mode,
                false,
                move || {
                  context_menu.set(None);
                  (cb_md.on_export_folder_markdown)(view_id);
                },
              ))
              .child(menu_item_row(
                "ctx-import-files",
                "导入文件(.md/.zip)",
                dark_mode,
                false,
                move || {
                  context_menu.set(None);
                  (cb_if.on_import_files_into_folder)(view_id);
                },
              ))
              .child(menu_item_row(
                "ctx-import-folder",
                "导入文件夹",
                dark_mode,
                false,
                move || {
                  context_menu.set(None);
                  (cb_id.on_import_folder_into_folder)(view_id);
                },
              ));
          } else {
            let (cb_pmd, cb_phtml) = (ctx_in.cb.clone(), ctx_in.cb.clone());
            panel = panel
              .child(menu_divider(dark_mode))
              .child(menu_item_row(
                "ctx-export-page-md",
                "导出为 Markdown",
                dark_mode,
                false,
                move || {
                  context_menu.set(None);
                  (cb_pmd.on_export_page_markdown)(object_id);
                },
              ))
              .child(menu_item_row(
                "ctx-export-page-html",
                "导出为 HTML",
                dark_mode,
                false,
                move || {
                  context_menu.set(None);
                  (cb_phtml.on_export_page_html)(object_id);
                },
              ));
          }

          panel = panel
            .child(menu_divider(dark_mode))
            .child(menu_item_row(
              "ctx-transfer-move",
              "移动到工作区",
              dark_mode,
              false,
              move || {
                context_menu.set(None);
                (cb_mv.on_transfer_move)(vec![view_id]);
              },
            ))
            .child(menu_item_row(
              "ctx-transfer-copy",
              "复制到工作区",
              dark_mode,
              false,
              move || {
                context_menu.set(None);
                (cb_cp.on_transfer_copy)(vec![view_id]);
              },
            ))
            .child(menu_divider(dark_mode))
            .child(menu_item_row(
              "ctx-delete",
              "删除",
              dark_mode,
              true,
              move || {
                context_menu.set(None);
                (cb_del.on_trash_view)(view_id);
              },
            ));
        }
      }

      overlay()
        .anchor_point(move || point(px(menu.x), px(menu.y)))
        .placement(Placement::Bottom)
        .align(Align::Start)
        .offset(px(2.0))
        .margin(px(8.0))
        .on_press_outside(move |_: &Point<Points>| context_menu.set(None))
        .on_cancel(move || context_menu.set(None))
        .child(panel)
        .into_element()
    }
  })
}

pub(super) fn menu_item_row(
  tid: &'static str,
  label: impl Into<String>,
  dark_mode: Signal<bool>,
  danger: bool,
  on_press: impl Fn() + 'static,
) -> impl IntoElement {
  let label_str = label.into();
  button()
    .test_id(tid)
    .accessibility_label(label_str.clone())
    .w_full()
    .h(px(TREE_ROW_HEIGHT))
    .px_3()
    .flex_row()
    .items_center()
    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
    .on_press(on_press)
    .child(
      text(label_str)
        .text_size(px(13.0))
        .text_color(move || {
          let p = palette(dark_mode.get());
          if danger { p.danger } else { p.text_primary }
        })
        .truncate(),
    )
}

pub(super) fn menu_divider(dark_mode: Signal<bool>) -> impl IntoElement {
  view().w_full().py_1().child(
    view()
      .w_full()
      .h(px(1.0))
      .bg(move || palette(dark_mode.get()).border_subtle),
  )
}
