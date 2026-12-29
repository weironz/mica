//! 320px Workspace Switcher Popover & Rename Dialog Modal.

use super::*;
use crate::floating_menu::MENU_EDGE;
use crate::i18n::{t, text, tf, ui};

/// Where the popover starts, below the switcher button.
const SWITCHER_TOP: f32 = 78.0;

// ── Exported 320px Workspace Switcher Popover ─────────────────────────────────

/// 320px Workspace Switcher Popover.
pub fn workspace_switcher_popover(
  open: Signal<bool>,
  items: Signal<Vec<WorkspaceSwitcherItem>>,
  active_workspace_id: Signal<Uuid>,
  dark_mode: Signal<bool>,
  cb: Rc<WorkspaceSwitcherCallbacks>,
) -> impl IntoElement {
  let filter_query = signal(String::new());
  let expanded_ws_menu: Signal<Option<(Uuid, String, ElementRef)>> = signal(None);
  // A refreshed list has new rows, so a menu anchored to an old one closes.
  effect(move || {
    items.get();
    expanded_ws_menu.set(None);
  });
  let creating_new = signal(false);
  let new_ws_name = signal(String::new());
  let create_e2ee = signal(false);
  let import_expanded = signal(false);
  let rename_ws_open = signal(false);
  let rename_ws_id: Signal<Option<Uuid>> = signal(None);
  let rename_ws_initial = signal(String::new());

  effect(move || {
    if !open.get() {
      return;
    }
    filter_query.set(String::new());
    expanded_ws_menu.set(None);
    creating_new.set(false);
    new_ws_name.set(String::new());
    create_e2ee.set(false);
    import_expanded.set(false);
  });

  let cb_rename_commit = cb.clone();

  when(move || open.get() || rename_ws_open.get(), {
    let cb_outer = cb.clone();
    let cb_rename_outer = cb_rename_commit.clone();
    move || {
      let cb_dismiss = cb_outer.clone();
      let cb_close_btn = cb_outer.clone();
      let cb_filter_submit = cb_outer.clone();
      let cb_list = cb_outer.clone();
      let cb_create_submit = cb_outer.clone();
      let cb_create_btn = cb_outer.clone();
      let cb_imp_zip = cb_outer.clone();
      let cb_imp_notion = cb_outer.clone();
      let cb_row_outer = cb_outer.clone();
      let cb_ren = cb_rename_outer.clone();

      view()
        .absolute()
        .inset_0()
        .z_index(44)
        .child(when(
          move || open.get(),
          move || {
            let cb_dismiss = cb_dismiss.clone();
            let cb_close_btn = cb_close_btn.clone();
            let cb_filter_submit = cb_filter_submit.clone();
            let cb_list = cb_list.clone();
            let cb_create_submit = cb_create_submit.clone();
            let cb_create_btn = cb_create_btn.clone();
            let cb_imp_zip = cb_imp_zip.clone();
            let cb_imp_notion = cb_imp_notion.clone();
            let cb_row_inner = cb_row_outer.clone();

            view()
              .absolute()
              .inset_0()
              .z_index(44)
              .child(
                button()
                  .test_id("workspace-switcher-backdrop")
                  .accessibility_label(ui("关闭工作区切换菜单"))
                  .absolute()
                  .inset_0()
                  .on_press(move || (cb_dismiss.on_close)()),
              )
              .child(
                view()
                  .test_id("workspace-switcher-popover")
                  .absolute()
                  .top(px(SWITCHER_TOP))
                  .left(px(10.0))
                  .w(px(320.0))
                  .max_h(move || px((window().height.0 - SWITCHER_TOP - MENU_EDGE).max(120.0)))
                  .py(px(6.0))
                  .rounded(px(8.0))
                  .border_1()
                  .border_color(move || palette(dark_mode.get()).border_normal)
                  .bg(move || palette(dark_mode.get()).surface_overlay)
                  .z_index(45)
                  .child(
                    view()
                      .px_3()
                      .pb(px(4.0))
                      .flex_row()
                      .items_center()
                      .justify_between()
                      .child(
                        text("切换工作区")
                          .text_size(px(12.0))
                          .font_weight(FontWeight::MEDIUM)
                          .text_color(move || palette(dark_mode.get()).text_faint),
                      )
                      .child(
                        button()
                          .test_id("workspace-menu-close")
                          .accessibility_label(ui("关闭工作区菜单"))
                          .w(px(22.0))
                          .h(px(22.0))
                          .items_center()
                          .justify_center()
                          .rounded(px(4.0))
                          .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                          .on_press(move || (cb_close_btn.on_close)())
                          .child(dynamic(move || {
                            mica_icons::close_sm(palette(dark_mode.get()).text_faint_hex)
                          })),
                      ),
                  )
                  .child(when(move || items.get().len() > WS_FILTER_THRESHOLD, {
                    let cb_sub = cb_filter_submit.clone();
                    move || {
                      let cb_s = cb_sub.clone();
                      view().px_3().pb_2().child(
                        view()
                          .h(px(32.0))
                          .px_2()
                          .flex_row()
                          .items_center()
                          .gap_2()
                          .rounded(px(6.0))
                          .border_1()
                          .border_color(move || palette(dark_mode.get()).border_normal)
                          .bg(move || palette(dark_mode.get()).surface_sunken)
                          .child(dynamic(move || {
                            mica_icons::search(palette(dark_mode.get()).text_faint_hex)
                          }))
                          .child(
                            input()
                              .test_id("workspace-filter-input")
                              .auto_focus(true)
                              .submit_behavior(SubmitBehavior::Submit)
                              .placeholder(ui("筛选工作区…"))
                              .flex_1()
                              .min_w(px(0.0))
                              .text_size(px(13.0))
                              .text_color(move || palette(dark_mode.get()).text_primary)
                              .bg(move || palette(dark_mode.get()).surface_sunken)
                              .value(move || filter_query.get())
                              .on_change(move |v: &str| filter_query.set(v.to_owned()))
                              .on_submit(move |q: &str| {
                                let needle = q.trim().to_lowercase();
                                let first = items.get_untracked().into_iter().find(|w| {
                                  needle.is_empty() || w.name.to_lowercase().contains(&needle)
                                });
                                if let Some(ws) = first {
                                  (cb_s.on_select)(ws.id);
                                  (cb_s.on_close)();
                                }
                              }),
                          ),
                      )
                    }
                  }))
                  // In a short window the list gives way, not the actions below it.
                  .child(
                    scroll()
                      .w_full()
                      .max_h(px(320.0))
                      .min_h(px(0.0))
                      .flex_shrink(1.0)
                      .child(dynamic(move || {
                        let all = items.get();
                        let q = filter_query.get().trim().to_lowercase();
                        let filtered: Vec<WorkspaceSwitcherItem> =
                          if all.len() > WS_FILTER_THRESHOLD && !q.is_empty() {
                            all
                              .into_iter()
                              .filter(|w| w.name.to_lowercase().contains(&q))
                              .collect()
                          } else {
                            all
                          };
                        let cur_id = active_workspace_id.get();
                        let p = palette(dark_mode.get());
                        if filtered.is_empty() {
                          return view().w_full().px_3().py_2().child(
                            text("没有匹配的工作区")
                              .text_size(px(12.0))
                              .text_color(p.text_faint),
                          );
                        }
                        let mut col = view().w_full();
                        for (idx, ws) in filtered.into_iter().enumerate() {
                          let ws_id = ws.id;
                          let ws_name = crate::i18n::workspace_label(&ws.name);
                          let is_cur = ws_id == cur_id;
                          let cb_sel = cb_list.clone();
                          let cb_close_sel = cb_list.clone();
                          let menu_btn_ref = element_ref();
                          let wn_menu = ws_name.clone();
                          let row_view = view()
                            .w_full()
                            .px_2()
                            .flex_row()
                            .items_center()
                            .child(
                              button()
                                .test_id(&format!("workspace-item-{idx}"))
                                .accessibility_label(tf!(
                                  "切换到工作区 {ws_name}",
                                  "Switch to workspace {ws_name}"
                                ))
                                .flex_1()
                                .min_w(px(0.0))
                                .px_2()
                                .py_2()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .rounded(px(6.0))
                                .bg(if is_cur {
                                  p.surface_hover
                                } else {
                                  p.surface_overlay
                                })
                                .hover(move |s| {
                                  s.bg(palette(dark_mode.get_untracked()).surface_hover)
                                })
                                .on_press(move || {
                                  expanded_ws_menu.set(None);
                                  (cb_sel.on_select)(ws_id);
                                  (cb_close_sel.on_close)();
                                })
                                .child(if is_cur {
                                  mica_icons::check_icon(p.text_primary_hex)
                                } else {
                                  mica_icons::cloud(p.text_faint_hex)
                                })
                                .child(
                                  view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .child(
                                      text(if ws.is_encrypted {
                                        format!("🔒 {ws_name}")
                                      } else {
                                        ws_name.clone()
                                      })
                                      .text_size(px(14.0))
                                      .font_weight(if is_cur {
                                        FontWeight::MEDIUM
                                      } else {
                                        FontWeight::NORMAL
                                      })
                                      .text_color(p.text_primary)
                                      .truncate(),
                                    )
                                    .child(if ws.page_count > 0 {
                                      view().pt(px(2.0)).child(
                                        text(tf!("{} 个页面", "{} pages", ws.page_count))
                                          .text_size(px(12.0))
                                          .text_color(p.text_faint),
                                      )
                                    } else {
                                      view()
                                    }),
                                ),
                            )
                            .child(
                              button()
                                .element_ref(&menu_btn_ref)
                                .test_id(&format!("ws-row-menu-{idx}"))
                                .accessibility_label(tf!(
                                  "工作区 {ws_name} 菜单",
                                  "Workspace menu for {ws_name}"
                                ))
                                .w(px(28.0))
                                .h(px(28.0))
                                .flex_shrink_0()
                                .items_center()
                                .justify_center()
                                .rounded(px(6.0))
                                // Read here, not in the list: rebuilding the rows would
                                // drop the button the menu is anchored to.
                                .bg(move || {
                                  let p = palette(dark_mode.get());
                                  if expanded_ws_menu.get().is_some_and(|x| x.0 == ws_id) {
                                    p.surface_hover
                                  } else {
                                    p.surface_overlay
                                  }
                                })
                                .hover(move |s| {
                                  s.bg(palette(dark_mode.get_untracked()).surface_hover)
                                })
                                .on_press(move || {
                                  let cur_open = expanded_ws_menu.get_untracked().map(|x| x.0);
                                  if cur_open == Some(ws_id) {
                                    expanded_ws_menu.set(None);
                                  } else {
                                    expanded_ws_menu.set(Some((
                                      ws_id,
                                      wn_menu.clone(),
                                      menu_btn_ref,
                                    )));
                                  }
                                })
                                .child(mica_icons::more_dots(p.text_muted_hex)),
                            );
                          col = col.child(row_view);
                        }
                        col
                      })),
                  )
                  .child(when(move || expanded_ws_menu.get().is_some(), {
                    let cb_row = cb_row_inner.clone();
                    move || {
                      let Some((ws_id, rename_init, anchor_ref)) = expanded_ws_menu.get() else {
                        return view().into_element();
                      };
                      let (cb_bk, cb_md, cb_if, cb_id, cb_del) = (
                        cb_row.clone(),
                        cb_row.clone(),
                        cb_row.clone(),
                        cb_row.clone(),
                        cb_row.clone(),
                      );
                      let mut menu = view()
                        .test_id("ws-row-action-menu")
                        .w(px(210.0))
                        .py_1()
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(move || palette(dark_mode.get()).border_normal)
                        .bg(move || palette(dark_mode.get()).surface_overlay)
                        .shadow_md()
                        .child(menu_item_row(
                          "ws-action-rename",
                          t!("重命名"),
                          dark_mode,
                          false,
                          move || {
                            expanded_ws_menu.set(None);
                            rename_ws_id.set(Some(ws_id));
                            rename_ws_initial.set(rename_init.clone());
                            rename_ws_open.set(true);
                          },
                        ))
                        .child(menu_item_row(
                          "ws-action-export-backup",
                          t!("导出：备份(Mica 格式)"),
                          dark_mode,
                          false,
                          move || {
                            expanded_ws_menu.set(None);
                            (cb_bk.on_close)();
                            (cb_bk.on_export_backup)(ws_id);
                          },
                        ))
                        .child(menu_item_row(
                          "ws-action-export-md",
                          t!("导出：Markdown"),
                          dark_mode,
                          false,
                          move || {
                            expanded_ws_menu.set(None);
                            (cb_md.on_close)();
                            (cb_md.on_export_markdown)(ws_id);
                          },
                        ))
                        .child(menu_item_row(
                          "ws-action-import-files",
                          t!("导入：文件(.md/.zip)"),
                          dark_mode,
                          false,
                          move || {
                            expanded_ws_menu.set(None);
                            (cb_if.on_close)();
                            (cb_if.on_import_files)(ws_id);
                          },
                        ));
                      if !crate::web_runtime::is_web() {
                        menu = menu.child(menu_item_row(
                          "ws-action-import-folder",
                          t!("导入：文件夹"),
                          dark_mode,
                          false,
                          move || {
                            expanded_ws_menu.set(None);
                            (cb_id.on_close)();
                            (cb_id.on_import_folder)(ws_id);
                          },
                        ));
                      }
                      menu = menu.child(menu_divider(dark_mode)).child(menu_item_row(
                        "ws-action-delete",
                        t!("删除"),
                        dark_mode,
                        true,
                        move || {
                          expanded_ws_menu.set(None);
                          (cb_del.on_close)();
                          (cb_del.on_delete)(ws_id);
                        },
                      ));

                      overlay()
                        .anchor(&anchor_ref)
                        .placement(Placement::Bottom)
                        .align(Align::End)
                        .offset(px(4.0))
                        .margin(px(8.0))
                        .on_press_outside(move |_: &Point<Points>| expanded_ws_menu.set(None))
                        .on_cancel(move || expanded_ws_menu.set(None))
                        .child(menu)
                        .into_element()
                    }
                  }))
                  .child(menu_divider(dark_mode))
                  .child(when(
                    move || !creating_new.get(),
                    move || {
                      button()
                        .test_id("ws-create-trigger")
                        .accessibility_label(ui("新建工作区"))
                        .w_full()
                        .h(px(36.0))
                        .px_3()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                        .on_press(move || {
                          new_ws_name.set(String::new());
                          create_e2ee.set(false);
                          creating_new.set(true);
                        })
                        .child(dynamic(move || {
                          mica_icons::plus(palette(dark_mode.get()).text_primary_hex)
                        }))
                        .child(
                          text("新建工作区")
                            .text_size(px(14.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || palette(dark_mode.get()).text_primary),
                        )
                    },
                  ))
                  .child(when(move || creating_new.get(), {
                    let cb_sub = cb_create_submit.clone();
                    let cb_btn = cb_create_btn.clone();
                    move || {
                      let cb_s = cb_sub.clone();
                      let cb_b = cb_btn.clone();
                      view()
                        .w_full()
                        .px_3()
                        .py_1()
                        .gap(px(6.0))
                        .child(
                          view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                              input()
                                .test_id("ws-create-input")
                                .auto_focus(true)
                                .submit_behavior(SubmitBehavior::Submit)
                                .placeholder(ui("新工作区名称…"))
                                .flex_1()
                                .min_w(px(0.0))
                                .h(px(30.0))
                                .px_2()
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(move || palette(dark_mode.get()).accent)
                                .bg(move || palette(dark_mode.get()).surface_base)
                                .text_size(px(13.0))
                                .text_color(move || palette(dark_mode.get()).text_primary)
                                .value(move || new_ws_name.get())
                                .on_change(move |v: &str| new_ws_name.set(v.to_owned()))
                                .on_submit(move |v: &str| {
                                  let name = v.trim();
                                  if create_e2ee.get_untracked() {
                                    creating_new.set(false);
                                    (cb_s.on_close)();
                                    (cb_s.on_open_create_e2ee)(name.to_string());
                                  } else if !name.is_empty() {
                                    (cb_s.on_create)(name.to_string());
                                    creating_new.set(false);
                                    (cb_s.on_close)();
                                  }
                                }),
                            )
                            .child(
                              button()
                                .test_id("ws-create-confirm")
                                .accessibility_label(ui("确认新建工作区"))
                                .px_2()
                                .h(px(30.0))
                                .items_center()
                                .justify_center()
                                .rounded(px(6.0))
                                .bg(move || palette(dark_mode.get()).accent)
                                .on_press(move || {
                                  let raw = new_ws_name.get_untracked();
                                  let name = raw.trim();
                                  if create_e2ee.get_untracked() {
                                    creating_new.set(false);
                                    (cb_b.on_close)();
                                    (cb_b.on_open_create_e2ee)(name.to_string());
                                  } else if !name.is_empty() {
                                    (cb_b.on_create)(name.to_string());
                                    creating_new.set(false);
                                    (cb_b.on_close)();
                                  }
                                })
                                .child(
                                  text(move || {
                                    if create_e2ee.get() {
                                      "下一步"
                                    } else {
                                      "创建"
                                    }
                                  })
                                  .text_size(px(12.0))
                                  .font_weight(FontWeight::MEDIUM)
                                  .text_color(move || palette(dark_mode.get()).on_primary),
                                ),
                            ),
                        )
                        .child(
                          button()
                            .test_id("ws-create-e2ee-toggle")
                            .accessibility_label(ui("启用端到端加密"))
                            .w_full()
                            .py(px(4.0))
                            .px(px(2.0))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .rounded(px(5.0))
                            .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                            .on_press(move || create_e2ee.set(!create_e2ee.get_untracked()))
                            .child(
                              view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                  view()
                                    .w(px(14.0))
                                    .h(px(14.0))
                                    .rounded(px(3.5))
                                    .border_1()
                                    .border_color(move || {
                                      let p = palette(dark_mode.get());
                                      if create_e2ee.get() {
                                        p.accent
                                      } else {
                                        p.border_strong
                                      }
                                    })
                                    .bg(move || {
                                      let p = palette(dark_mode.get());
                                      if create_e2ee.get() {
                                        p.accent
                                      } else {
                                        p.surface_base
                                      }
                                    })
                                    .items_center()
                                    .justify_center()
                                    .child(
                                      text(move || if create_e2ee.get() { "✓" } else { "" })
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(move || palette(dark_mode.get()).on_primary),
                                    ),
                                )
                                .child(text("启用端到端加密").text_size(px(12.5)).text_color(
                                  move || {
                                    let p = palette(dark_mode.get());
                                    if create_e2ee.get() {
                                      p.accent
                                    } else {
                                      p.text_muted
                                    }
                                  },
                                )),
                            )
                            .child(
                              text("零知识密钥")
                                .text_size(px(11.0))
                                .text_color(move || palette(dark_mode.get()).text_faint),
                            ),
                        )
                    }
                  }))
                  .child(
                    view()
                      .w_full()
                      .child(
                        button()
                          .test_id("ws-import-toggle")
                          .accessibility_label(ui("导入工作区"))
                          .w_full()
                          .h(px(36.0))
                          .px_3()
                          .flex_row()
                          .items_center()
                          .justify_between()
                          .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                          .on_press(move || import_expanded.set(!import_expanded.get_untracked()))
                          .child(
                            view()
                              .flex_row()
                              .items_center()
                              .gap_2()
                              .child(dynamic(move || {
                                mica_icons::import_icon(palette(dark_mode.get()).text_primary_hex)
                              }))
                              .child(
                                text("导入工作区")
                                  .text_size(px(14.0))
                                  .font_weight(FontWeight::MEDIUM)
                                  .text_color(move || palette(dark_mode.get()).text_primary),
                              ),
                          )
                          .child(dynamic(move || {
                            let hex = palette(dark_mode.get()).text_faint_hex;
                            if import_expanded.get() {
                              mica_icons::chevron_down(hex)
                            } else {
                              mica_icons::chevron_right(hex)
                            }
                          })),
                      )
                      .child(when(move || import_expanded.get(), {
                        let cb_z = cb_imp_zip.clone();
                        let cb_n = cb_imp_notion.clone();
                        move || {
                          let cb_z2 = cb_z.clone();
                          let cb_n2 = cb_n.clone();
                          view()
                            .w_full()
                            .px_2()
                            .pb_1()
                            .gap(px(2.0))
                            .child(workspace_import_option_row(
                              "ws-import-zip",
                              "从 ZIP 导入",
                              "Mica / Markdown",
                              true,
                              dark_mode,
                              move || {
                                import_expanded.set(false);
                                (cb_z2.on_close)();
                                (cb_z2.on_import_workspace_zip)();
                              },
                            ))
                            .child(workspace_import_option_row(
                              "ws-import-notion",
                              "从 Notion 导入",
                              "Markdown & CSV",
                              false,
                              dark_mode,
                              move || {
                                import_expanded.set(false);
                                (cb_n2.on_close)();
                                (cb_n2.on_import_workspace_notion)();
                              },
                            ))
                        }
                      })),
                  ),
              )
          },
        ))
        .child(rename_dialog_modal(
          rename_ws_open,
          rename_ws_initial,
          "重命名工作区",
          dark_mode,
          Rc::new(move |new_name: String| {
            if let Some(id) = rename_ws_id.get_untracked() {
              (cb_ren.on_rename)(id, new_name);
            }
            rename_ws_open.set(false);
            rename_ws_id.set(None);
          }),
          Rc::new(move || {
            rename_ws_open.set(false);
            rename_ws_id.set(None);
          }),
        ))
    }
  })
}

fn workspace_import_option_row(
  test_id: &'static str,
  label: &'static str,
  format_tag: &'static str,
  is_zip: bool,
  dark_mode: Signal<bool>,
  on_press: impl Fn() + 'static,
) -> impl IntoElement {
  button()
    .test_id(test_id)
    .accessibility_label(ui(label))
    .w_full()
    .h(px(32.0))
    .pl(px(28.0))
    .pr_2()
    .rounded(px(6.0))
    .flex_row()
    .items_center()
    .justify_between()
    .gap_2()
    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
    .on_press(on_press)
    .child(
      view()
        .flex_row()
        .items_center()
        .gap_2()
        .child(dynamic(move || {
          let hex = palette(dark_mode.get()).text_muted_hex;
          if is_zip {
            mica_icons::folder(hex)
          } else {
            mica_icons::file_doc(hex)
          }
        }))
        .child(
          text(label)
            .text_size(px(13.0))
            .text_color(move || palette(dark_mode.get()).text_primary),
        ),
    )
    .child(
      text(format_tag)
        .text_size(px(11.5))
        .text_color(move || palette(dark_mode.get()).text_faint),
    )
}

// ── Exported 400px Centered Rename Dialog Modal ───────────────────────────────

/// 400px centered Rename Dialog modal (1:1 parity with Flutter `RenameDialog`).
pub fn rename_dialog_modal(
  open: Signal<bool>,
  initial_name: Signal<String>,
  title: &'static str,
  dark_mode: Signal<bool>,
  on_submit: Rc<dyn Fn(String)>,
  on_close: Rc<dyn Fn()>,
) -> impl IntoElement {
  let draft = signal(String::new());

  let close_esc = on_close.clone();
  effect(move || {
    if !open.get() {
      return;
    }
    draft.set(initial_name.get_untracked());
    let close_key = close_esc.clone();
    on_key_with(
      "escape",
      KeyOptions {
        when: When::Always,
        repeat: false,
        pass_through: true,
        ..KeyOptions::default()
      },
      move |_| close_key(),
    );
  });

  when(move || open.get(), {
    let submit_outer = on_submit.clone();
    let close_outer = on_close.clone();
    move || {
      let submit_enter = submit_outer.clone();
      let close_enter = close_outer.clone();
      let submit_btn = submit_outer.clone();
      let close_btn = close_outer.clone();
      let close_cancel = close_outer.clone();
      let close_bg = close_outer.clone();
      let close_key = close_outer.clone();

      view()
        .test_id("rename-dialog-backdrop")
        .absolute()
        .inset_0()
        .z_index(60)
        .items_center()
        .justify_center()
        .bg(move || palette(dark_mode.get()).backdrop)
        .child(
          button()
            .test_id("rename-dialog-dismiss")
            .accessibility_label(ui("关闭重命名弹窗"))
            .absolute()
            .inset_0()
            .on_press(move || close_bg()),
        )
        .child(
          view()
            .test_id("rename-dialog-modal")
            .w(px(400.0))
            .max_w(relative(0.92))
            .p(px(20.0))
            .gap(px(14.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(move || palette(dark_mode.get()).border_normal)
            .bg(move || palette(dark_mode.get()).surface_overlay)
            .z_index(61)
            .child(
              text(title)
                .text_size(px(16.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || palette(dark_mode.get()).text_primary),
            )
            .child(
              view()
                .w_full()
                .gap(px(6.0))
                .child(
                  text("名称")
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || palette(dark_mode.get()).text_faint),
                )
                .child(
                  input()
                    .test_id("rename-dialog-input")
                    .auto_focus(true)
                    .submit_behavior(SubmitBehavior::Submit)
                    .placeholder(ui("输入名称…"))
                    .w_full()
                    .h(px(36.0))
                    .px_3()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(move || palette(dark_mode.get()).border_normal)
                    .bg(move || palette(dark_mode.get()).surface_base)
                    .text_size(px(14.0))
                    .text_color(move || palette(dark_mode.get()).text_primary)
                    .value(move || draft.get())
                    .on_change(move |v: &str| draft.set(v.to_owned()))
                    .on_submit(move |submitted: &str| {
                      let cur = initial_name.get_untracked();
                      if let Some(next) = renamed_to(submitted, &cur) {
                        submit_enter(next);
                      } else {
                        close_enter();
                      }
                    })
                    .on_key_press(move |k: &str| {
                      if k == "Escape" {
                        close_key();
                      }
                    }),
                ),
            )
            .child(
              view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_end()
                .gap_2()
                .child(
                  button()
                    .test_id("rename-dialog-cancel")
                    .accessibility_label(ui("取消"))
                    .h(px(32.0))
                    .px_3()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                    .on_press(move || close_cancel())
                    .child(
                      text("取消")
                        .text_size(px(13.0))
                        .text_color(move || palette(dark_mode.get()).text_muted),
                    ),
                )
                .child(
                  button()
                    .test_id("rename-dialog-save")
                    .accessibility_label(ui("保存"))
                    .h(px(32.0))
                    .px_4()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .bg(move || palette(dark_mode.get()).accent)
                    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).accent_hover))
                    .on_press(move || {
                      let cur = initial_name.get_untracked();
                      let val = draft.get_untracked();
                      if let Some(next) = renamed_to(&val, &cur) {
                        submit_btn(next);
                      } else {
                        close_btn();
                      }
                    })
                    .child(
                      text("保存")
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || palette(dark_mode.get()).on_primary),
                    ),
                ),
            ),
        )
    }
  })
}
