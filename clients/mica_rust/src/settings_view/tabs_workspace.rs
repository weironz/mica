//! Data, Trash, AI Provider, and Diagnostics Settings Tabs.

use super::*;
use crate::i18n::{t, text, tf, ui};

// ── Tab 4: 数据 ──────────────────────────────────────────────────────────────

pub(super) fn data_tab(
  props: Rc<SettingsViewProps>,
  import_path_draft: Signal<String>,
  cache_msg: Signal<String>,
  confirm_clear_cache: Signal<bool>,
) -> impl IntoElement {
  let dm = props.dark_mode;
  let export_preview = props.export_preview;
  let cache_stats = props.cache_stats;
  let (on_md, on_html, on_bundle, on_snap) = (
    props.on_export_markdown.clone(),
    props.on_export_html.clone(),
    props.on_export_bundle.clone(),
    props.on_save_snapshot.clone(),
  );
  let (on_mica_zip, on_md_zip) = (
    props.on_export_mica_zip.clone(),
    props.on_export_markdown_zip.clone(),
  );
  let (on_imp_btn, on_imp_sub, on_imp_pick) = (
    props.on_import_markdown.clone(),
    props.on_import_markdown.clone(),
    props.on_import_markdown.clone(),
  );
  let (on_imp_zip, on_imp_notion, on_imp_folder) = (
    props.on_import_zip.clone(),
    props.on_import_zip.clone(),
    props.on_import_folder.clone(),
  );
  let on_clear_cache = props.on_clear_mirror_cache.clone();

  let allow_local = props.allow_local;
  let on_imp_web = props.on_import_markdown_web.clone();
  let mut col = view()
    .w_full()
    .gap_4()
    .child(text("从 ZIP 导入工作区 —— Mica 导出或 Notion「Markdown & CSV」导出。页面树、排序和图片都会被重建。").text_size(px(12.5)).text_color(move || palette(dm.get()).text_muted))
    .child(
      button()
        .test_id("settings-import-zip-zone")
        .accessibility_label(ui("导入工作区(ZIP)"))
        .w_full()
        .p_5()
        .rounded(px(10.0))
        .border_1()
        .border_dashed()
        .border_color(move || palette(dm.get()).border_strong)
        .bg(move || palette(dm.get()).surface_raised)
        .hover(move |s| s.bg(palette(dm.get_untracked()).surface_hover))
        .items_center()
        .justify_center()
        .gap_2()
        .on_press(move || {
          if let Some(cb) = &on_imp_zip {
            cb(false);
          } else {
            spawn_zip_import_preview(false, export_preview);
          }
        })
        .child(dynamic(move || mica_icons::folder_plus(palette(dm.get()).accent_hex)))
        .child(text("导入工作区(ZIP)").text_size(px(14.0)).font_weight(FontWeight::MEDIUM).text_color(move || palette(dm.get()).text_primary))
        .child(text("选择 Mica 导出的 ZIP，或 Notion 的「Markdown & CSV」导出包").text_size(px(12.0)).text_color(move || palette(dm.get()).text_muted)),
    )
    .child({
      let mut row = view().flex_row().flex_wrap().gap_2()
        .child(action_pill("settings-import-notion-btn", "从 Notion 导入 (Markdown & CSV ZIP)", dm, move || {
          if let Some(cb) = &on_imp_notion { cb(true); } else { spawn_zip_import_preview(true, export_preview); }
        }));
      if allow_local {
        row = row.child(action_pill("settings-import-folder-btn", "导入本地 Markdown 文件夹", dm, move || {
          if let Some(cb) = &on_imp_folder { cb(); } else {
            spawn(async move {
              match transfer::pick_import_folder().await {
                Ok(Some(dir)) => match transfer::import_folder_from_disk(&dir, true) {
                  Ok(pages) => export_preview.set(tf!("已扫描文件夹：共 {} 篇 Markdown 页面", "Folder scanned: {} Markdown pages", pages.len())),
                  Err(e) => export_preview.set(e),
                },
                Ok(None) => {}
                Err(e) => export_preview.set(e),
              }
            });
          }
        }));
      }
      row
    })
    .child(
      setting_card(dm)
        .gap_3()
        .child(text("文档导出与工作区备份（单一 Rust 引擎）").text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(move || palette(dm.get()).text_primary))
        .child(
          view().flex_row().flex_wrap().gap_2()
            .child(action_pill("settings-export-mica-zip", "备份工作区 (.mica.zip)", dm, {
              let fb = on_bundle.clone();
              move || if let Some(cb) = &on_mica_zip { cb(); } else { fb(); }
            }))
            .child(action_pill("settings-export-md-zip", "导出工作区 (Markdown ZIP)", dm, {
              let fb = on_bundle.clone();
              move || if let Some(cb) = &on_md_zip { cb(); } else { fb(); }
            }))
            .child(action_pill("settings-export-md", "导出 Markdown", dm, move || on_md()))
            .child(action_pill("settings-export-html", "导出 HTML", dm, move || on_html()))
            .child(action_pill("settings-export-bundle", "导出工作区备份 (.mica.json)", dm, move || on_bundle()))
            .child(action_pill("settings-save-snapshot", "保存版本快照", dm, move || on_snap())),
        )
        .child(
          text(move || {
            let p = export_preview.get();
            if p.is_empty() {
              if allow_local {
                t!("本地数据以 SQLite Vault 实时落盘，离线可用。").into()
              } else {
                t!("数据实时同步至当前 Mica 云端工作区。").into()
              }
            } else {
              p
            }
          })
          .text_size(px(12.0))
          .text_color(move || palette(dm.get()).text_muted),
        ),
    );
  col = col.child(if allow_local {
    setting_card(dm)
      .gap_2()
      .child(
        text("导入本地 Markdown 文件")
          .text_size(px(13.5))
          .font_weight(FontWeight::MEDIUM)
          .text_color(move || palette(dm.get()).text_primary),
      )
      .child(
        text("选择或输入本地 .md 文件路径，导入为当前工作区的新页面")
          .text_size(px(12.0))
          .text_color(move || palette(dm.get()).text_muted),
      )
      .child(
        view()
          .flex_row()
          .flex_wrap()
          .items_center()
          .gap_2()
          .child(
            styled_input(dm)
              .test_id("settings-import-path-input")
              .placeholder(ui("输入本地 .md 文件路径，例如 C:\\notes\\demo.md"))
              .submit_behavior(SubmitBehavior::Submit)
              .flex_1()
              .min_w(px(180.0))
              .value(move || import_path_draft.get())
              .on_change(move |v: &str| import_path_draft.set(v.to_owned()))
              .on_submit(move |_: &str| on_imp_sub(import_path_draft.get_untracked())),
          )
          .child(action_pill(
            "settings-pick-md-btn",
            "选择文件…",
            dm,
            move || {
              let imp = on_imp_pick.clone();
              spawn(async move {
                match transfer::pick_import_files("Markdown", &["md", "markdown"], false).await {
                  Ok(paths) if !paths.is_empty() => {
                    let s = paths[0].display().to_string();
                    import_path_draft.set(s.clone());
                    imp(s);
                  }
                  Ok(_) => {}
                  Err(e) => export_preview.set(e),
                }
              });
            },
          ))
          .child(primary_btn(
            "settings-import-md-btn",
            "导入 Markdown",
            dm,
            move || {
              on_imp_btn(import_path_draft.get_untracked());
            },
          )),
      )
      .into_element()
  } else {
    setting_card(dm)
      .gap_2()
      .child(
        text("导入 Markdown 文件")
          .text_size(px(13.5))
          .font_weight(FontWeight::MEDIUM)
          .text_color(move || palette(dm.get()).text_primary),
      )
      .child(
        text("从浏览器选择本地 .md 文件上传并导入到当前云端工作区。")
          .text_size(px(12.0))
          .text_color(move || palette(dm.get()).text_muted),
      )
      .child(view().flex_row().items_center().child(primary_btn(
        "settings-upload-md-web-btn",
        "上传 Markdown 文件 (.md)",
        dm,
        move || {
          if let Some(cb) = &on_imp_web {
            cb();
          } else {
            export_preview.set(t!("请从工作区左侧栏选择导入目标位置").into());
          }
        },
      )))
      .into_element()
  });
  if allow_local {
    col = col.child(
      setting_card(dm)
        .gap_2()
        .child(
          text("本机存储与镜像缓存")
            .text_size(px(13.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || palette(dm.get()).text_primary),
        )
        .child(dynamic(move || {
          let st = cache_stats.get();
          let p = palette(dm.get());
          let clear_cb = on_clear_cache.clone();
          let mut block = view().w_full().gap_2().child(
            text(tf!(
              "本地独有：{} 篇页面 · {}",
              "Only on this device: {} pages · {}",
              st.local_only_pages,
              format_bytes_human(st.local_only_bytes)
            ))
            .text_size(px(12.0))
            .text_color(p.text_muted),
          );
          if st.mirrored_pages > 0 || st.mirrored_bytes > 0 || clear_cb.is_some() {
            block = block.child(
              view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                  text(tf!(
                    "云端离线镜像：{} 篇页面 · {}",
                    "Copies of cloud pages: {} pages · {}",
                    st.mirrored_pages,
                    format_bytes_human(st.mirrored_bytes)
                  ))
                  .text_size(px(12.0))
                  .text_color(p.text_muted),
                )
                .child(action_pill(
                  "settings-clear-cache-btn",
                  "清理镜像缓存",
                  dm,
                  move || confirm_clear_cache.set(true),
                )),
            );
          }
          if confirm_clear_cache.get() {
            block = block.child(inline_danger_confirm(
              t!("仅清理可从云端重新拉取的镜像，本地独有页面与未同步离线编辑不受影响。"),
              "确认清理",
              dm,
              move || confirm_clear_cache.set(false),
              move || {
                if let Some(cb) = &clear_cb {
                  match cb() {
                    Ok(m) | Err(m) => cache_msg.set(m),
                  }
                } else {
                  cache_msg.set(t!("已清理 0 B 镜像缓存").into());
                }
                confirm_clear_cache.set(false);
              },
            ));
          }
          let msg = cache_msg.get();
          if !msg.is_empty() {
            block = block.child(text(msg).text_size(px(12.0)).text_color(p.text_muted));
          }
          block
        })),
    );
    col = col.child(crate::local_clipper_runtime::settings_card(dm));
  }
  col.child(
    view()
      .flex_row()
      .items_center()
      .gap_2()
      .child(dynamic(move || {
        mica_icons::info_icon(palette(dm.get()).text_faint_hex)
      }))
      .child(
        text("提示：可从页面菜单（▾）导出单个页面，或从工作区的 ⋯ 菜单导出整个工作区。")
          .flex_1()
          .text_size(px(12.0))
          .text_color(move || palette(dm.get()).text_faint),
      ),
  )
}

pub(super) fn spawn_zip_import_preview(notion_mode: bool, preview: Signal<String>) {
  spawn(async move {
    let label = if notion_mode {
      "Notion ZIP"
    } else {
      "Mica / Markdown ZIP"
    };
    match transfer::pick_import_file_bytes(label, &["zip"], false).await {
      Ok(files) if !files.is_empty() => {
        match transfer::parse_zip_archive_to_pages(&files[0].bytes, notion_mode) {
          Ok(pages) => preview.set(tf!(
            "已解析归档：共 {} 篇页面",
            "Archive read: {} pages",
            pages.len()
          )),
          Err(e) => preview.set(e),
        }
      }
      Ok(_) => {}
      Err(e) => preview.set(e),
    }
  });
}

// ── Tab 5: 回收站 ────────────────────────────────────────────────────────────

pub(super) fn trash_tab(
  props: Rc<SettingsViewProps>,
  confirm_purge_id: Signal<Option<Uuid>>,
  confirm_empty_trash: Signal<bool>,
  trash_notice: Signal<String>,
) -> impl IntoElement {
  let dm = props.dark_mode;
  let (trashed, live) = (props.trashed_views, props.live_views);
  let (on_restore, on_purge, on_purge_all, on_refresh) = (
    props.on_restore_view.clone(),
    props.on_purge_view.clone(),
    props.on_purge_all_trash.clone(),
    props.on_refresh_trash.clone(),
  );

  view()
    .w_full()
    .gap_3()
    .child(
      view().w_full().flex_row().items_center().justify_between()
        .child(
          text(move || {
            let roots = build_trash_root_entries(&trashed.get(), &live.get(), Utc::now());
            tf!("共 {} 项已删除内容", "{} deleted items", roots.len())
          })
          .text_size(px(12.5))
          .text_color(move || palette(dm.get()).text_muted),
        )
        .child(
          view().flex_row().items_center().gap_2()
            .child(action_pill("settings-trash-refresh", "刷新", dm, move || {
              if let Some(cb) = &on_refresh { cb(); }
            }))
            .child(when(move || !trashed.get().is_empty(), move || {
              danger_outline_btn("settings-trash-empty-all", "清空回收站", dm, move || {
                confirm_empty_trash.set(true);
              })
            })),
        ),
    )
    .child(when(move || confirm_empty_trash.get(), move || {
      let pa = on_purge_all.clone();
      inline_danger_confirm(
        t!("永久删除回收站里的全部项目？所有子页面、版本历史与评论都将无法恢复。"),
        "清空回收站",
        dm,
        move || confirm_empty_trash.set(false),
        move || {
          let n = if let Some(cb) = &pa { cb() } else {
            let count = trashed.get_untracked().len();
            trashed.set(Vec::new());
            count
          };
          trash_notice.set(tf!("已永久删除 {n} 项", "{n} items deleted permanently"));
          confirm_empty_trash.set(false);
        },
      )
    }))
    .child(when(move || !trash_notice.get().is_empty(), move || {
      text(move || trash_notice.get()).text_size(px(12.0)).text_color(move || palette(dm.get()).text_muted)
    }))
    .child(dynamic(move || {
      let entries = build_trash_root_entries(&trashed.get(), &live.get(), Utc::now());
      let p = palette(dm.get());
      let confirming_id = confirm_purge_id.get();
      if entries.is_empty() {
        return setting_card(dm).items_center().py_8().gap_1()
          .child(mica_icons::trash_icon(p.text_faint_hex))
          .child(text("回收站是空的").text_size(px(14.0)).font_weight(FontWeight::MEDIUM).text_color(p.text_primary))
          .child(text("删除的页面会出现在这里，可以恢复。").text_size(px(12.0)).text_color(p.text_muted));
      }
      let mut list = setting_card(dm).gap_2();
      for entry in entries {
        let vid = entry.view.id;
        let is_folder = entry.view.object_type == "folder";
        let name = entry.view.name.clone();
        let is_conf = confirming_id == Some(vid);
        let mut meta = Vec::new();
        if !entry.original_path.is_empty() { meta.push(entry.original_path.clone()); }
        let mut counts = Vec::new();
        if entry.child_folders > 0 { counts.push(tf!("{} 个文件夹", "{} folders", entry.child_folders)); }
        if entry.child_pages > 0 { counts.push(tf!("{} 篇笔记", "{} notes", entry.child_pages)); }
        if !counts.is_empty() { meta.push(tf!("含 {}", "contains {}", counts.join(t!("、")))); }
        meta.push(entry.relative_deleted.clone());
        let (rcb, pcb) = (on_restore.clone(), on_purge.clone());

        list = list.child(
          view().w_full().py_2().border_b_1().border_color(p.border_subtle).gap_2()
            .child(
              view().w_full().flex_row().items_center().justify_between().gap_3()
                .child(
                  view().flex_1().flex_row().items_center().gap_2()
                    .child(if is_folder { mica_icons::folder(p.text_muted_hex) } else { mica_icons::file_doc(p.text_muted_hex) })
                    .child(
                      view().flex_1().gap_1()
                        .child(text(name.clone()).text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(p.text_primary).truncate())
                        .child(text(meta.join("  ·  ")).text_size(px(11.5)).text_color(p.text_faint).truncate()),
                    ),
                )
                .child(
                  view().flex_row().items_center().gap_2()
                    .child(action_pill("trash-restore-btn", "恢复", dm, move || {
                      if let Some(cb) = &rcb { cb(vid); } else {
                        let mut next = trashed.get_untracked();
                        next.retain(|v| v.id != vid);
                        trashed.set(next);
                      }
                    }))
                    .child(danger_outline_btn("trash-purge-ask", "永久删除", dm, move || {
                      confirm_purge_id.set(Some(vid));
                    })),
                ),
            )
            .child(when(move || is_conf, {
              let cname = name.clone();
              move || {
                let pcb2 = pcb.clone();
                inline_danger_confirm(
                  tf!("永久删除「{cname}」？它和它的所有子页面、版本历史、评论都会被立即删除，无法恢复。", "Delete “{cname}” permanently? The item and all its subpages, version history and comments will be deleted right away and can't be recovered."),
                  "永久删除",
                  dm,
                  move || confirm_purge_id.set(None),
                  move || {
                    if let Some(cb) = &pcb2 { cb(vid); } else {
                      let mut next = trashed.get_untracked();
                      next.retain(|v| v.id != vid);
                      trashed.set(next);
                    }
                    confirm_purge_id.set(None);
                  },
                )
              }
            })),
        );
      }
      list
    }))
}

// ── Tab 6: AI 服务商 ─────────────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
pub(super) fn ai_tab(
  props: Rc<SettingsViewProps>,
  selected_id: Signal<String>,
  adding: Signal<bool>,
  add_preset: Signal<String>,
  add_custom_name: Signal<String>,
  add_base_url: Signal<String>,
  add_err: Signal<String>,
  api_key_draft: Signal<String>,
  fetched_models: Signal<Vec<String>>,
  status_msg: Signal<String>,
  status_err: Signal<bool>,
) -> impl IntoElement {
  let dm = props.dark_mode;
  let allow_local = props.allow_local;
  let providers = props.ai_providers;
  let is_compact = use_context::<SettingsCompact>().is_some_and(|c| c.0.get_untracked());
  let (on_save, on_del, on_fetch) = (
    props.on_save_ai_provider.clone(),
    props.on_delete_ai_provider.clone(),
    props.on_fetch_ai_models.clone(),
  );

  let mut layout = view().w_full().items_start().gap_4();
  layout = if is_compact {
    layout.flex_col().items_stretch()
  } else {
    layout.flex_row()
  };
  let left_list = {
    let mut box_v = view().gap_2();
    box_v = if is_compact {
      box_v.w_full()
    } else {
      box_v.w(px(172.0)).flex_shrink_0()
    };
    box_v
      .child(
        text("服务商")
          .text_size(px(11.5))
          .font_weight(FontWeight::MEDIUM)
          .text_color(move || palette(dm.get()).text_faint),
      )
      .child(dynamic(move || {
        let list = providers.get();
        let cur = selected_id.get();
        let is_add = adding.get();
        let p = palette(dm.get());
        #[allow(unused_mut)]
        let mut col = view().w_full().gap_1();
        if list.is_empty() {
          col = col.child(
            text("还没有配置任何一家。")
              .text_size(px(12.0))
              .text_color(p.text_muted),
          );
        }
        for row in list {
          let rid = row.id.clone();
          let is_sel = !is_add && cur == rid;
          let host = row
            .base_url
            .strip_prefix("https://")
            .or_else(|| row.base_url.strip_prefix("http://"))
            .unwrap_or(&row.base_url)
            .split('/')
            .next()
            .unwrap_or(&row.base_url)
            .to_string();
          let rid_c = rid.clone();
          col = col.child(
            button()
              .test_id(&format!("ai-provider-row-{rid}"))
              .accessibility_label(ui(ai_preset_label(&rid)))
              .w_full()
              .px_2()
              .py_2()
              .rounded(px(6.0))
              .bg(if is_sel {
                p.surface_hover
              } else {
                p.surface_base
              })
              .hover(move |s| s.bg(palette(dm.get_untracked()).surface_hover))
              .on_press(move || {
                adding.set(false);
                selected_id.set(rid_c.clone());
                api_key_draft.set(String::new());
                fetched_models.set(Vec::new());
                status_msg.set(String::new());
                let mut next = providers.get_untracked();
                for it in &mut next {
                  it.active = it.id == rid_c;
                }
                providers.set(next);
              })
              .child(
                view()
                  .w_full()
                  .gap_1()
                  .child(
                    view()
                      .w_full()
                      .flex_row()
                      .items_center()
                      .justify_between()
                      .child(
                        text(ai_preset_label(&rid))
                          .flex_1()
                          .text_size(px(12.5))
                          .font_weight(if is_sel {
                            FontWeight::MEDIUM
                          } else {
                            FontWeight::NORMAL
                          })
                          .text_color(p.text_primary)
                          .truncate(),
                      )
                      .child(when(
                        move || row.active,
                        move || {
                          view()
                            .px_1()
                            .rounded(px(4.0))
                            .bg(p.success_wash)
                            .child(text("在用").text_size(px(10.5)).text_color(p.success))
                        },
                      )),
                  )
                  .child(
                    text(host)
                      .text_size(px(11.0))
                      .text_color(p.text_faint)
                      .truncate(),
                  ),
              ),
          );
        }
        col
      }))
      .child(action_pill(
        "ai-add-provider-open",
        "+ 添加供应商",
        dm,
        move || {
          adding.set(true);
          add_err.set(String::new());
        },
      ))
  };

  let mut right_pane = view().min_w(px(0.0));
  right_pane = if is_compact {
    right_pane.w_full()
  } else {
    right_pane.flex_1()
  };
  let right_pane = right_pane
    .child(when(
      move || adding.get(),
      move || {
        ai_add_provider_form(
          dm,
          providers,
          selected_id,
          adding,
          add_preset,
          add_custom_name,
          add_base_url,
          add_err,
        )
      },
    ))
    .child(when(
      move || !adding.get(),
      move || {
        ai_provider_detail_form(
          dm,
          allow_local,
          providers,
          selected_id,
          api_key_draft,
          fetched_models,
          status_msg,
          status_err,
          on_save.clone(),
          on_del.clone(),
          on_fetch.clone(),
        )
      },
    ));

  view()
    .w_full()
    .gap_4()
    .child(switch_row(
      "settings-ai-enable-switch",
      "启用 AI 功能",
      "显示「Ask AI」按钮和 /ai 命令。仅当开启此项且下方配置了服务商时才会出现。",
      props.ai_enabled,
      dm,
    ))
    .child(layout.child(left_list).child(right_pane))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn ai_add_provider_form(
  dm: Signal<bool>,
  providers: Signal<Vec<AiProviderEntry>>,
  selected_id: Signal<String>,
  adding: Signal<bool>,
  add_preset: Signal<String>,
  add_custom_name: Signal<String>,
  add_base_url: Signal<String>,
  add_err: Signal<String>,
) -> impl IntoElement {
  let mut chips = view().flex_row().flex_wrap().gap_1();
  for &(pid, label, _, url) in AI_PRESETS {
    chips = chips.child(
      button()
        .test_id(&format!("ai-add-preset-{pid}"))
        .accessibility_label(ui(label))
        .px_2()
        .py_1()
        .rounded(px(6.0))
        .border_1()
        .border_color(move || palette(dm.get()).border_normal)
        .bg(move || {
          let p = palette(dm.get());
          if add_preset.get() == pid {
            p.surface_hover
          } else {
            p.surface_base
          }
        })
        .on_press(move || {
          add_preset.set(pid.to_string());
          add_base_url.set(url.to_string());
          add_err.set(String::new());
        })
        .child(
          text(label)
            .text_size(px(12.0))
            .text_color(move || palette(dm.get()).text_primary),
        ),
    );
  }
  setting_card(dm)
    .gap_3()
    .child(
      text("添加供应商")
        .text_size(px(14.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(move || palette(dm.get()).text_primary),
    )
    .child(chips)
    .child(when(
      move || add_preset.get() == "custom",
      move || {
        labeled_box(
          "名称（小写字母、数字及 - _ .）",
          dm,
          styled_input(dm)
            .test_id("ai-add-custom-name")
            .placeholder("ollama")
            .w_full()
            .value(move || add_custom_name.get())
            .on_change(move |v: &str| add_custom_name.set(v.to_owned())),
        )
      },
    ))
    .child(labeled_box(
      "API 基础 URL",
      dm,
      styled_input(dm)
        .test_id("ai-add-base-url")
        .placeholder("https://api.example.com/v1")
        .w_full()
        .value(move || add_base_url.get())
        .on_change(move |v: &str| add_base_url.set(v.to_owned())),
    ))
    .child(when(
      move || !add_err.get().is_empty(),
      move || {
        text(move || add_err.get())
          .text_size(px(12.0))
          .text_color(move || palette(dm.get()).danger)
      },
    ))
    .child(
      view()
        .flex_row()
        .gap_2()
        .child(primary_btn(
          "ai-add-confirm-btn",
          "添加供应商",
          dm,
          move || {
            let preset = add_preset.get_untracked();
            let id = if preset == "custom" {
              add_custom_name.get_untracked().trim().to_lowercase()
            } else {
              preset.clone()
            };
            if !is_valid_ai_provider_id(&id) {
              add_err.set(t!("请填名称：以小写字母或数字开头，其余可用字母、数字和 - _ .").into());
              return;
            }
            let base = add_base_url.get_untracked().trim().to_string();
            if base.is_empty() {
              add_err.set(t!("必须填写 API 基础 URL。").into());
              return;
            }
            let mut list = providers.get_untracked();
            if list.iter().any(|p| p.id == id) {
              add_err.set(tf!(
                "{} 已经配置过了 —— 在左边列表里选中它即可修改。",
                "{} is already set up. Select it in the list on the left to change it.",
                ai_preset_label(&id)
              ));
              return;
            }
            for it in &mut list {
              it.active = false;
            }
            list.push(AiProviderEntry {
              id: id.clone(),
              protocol: if preset == "anthropic" {
                "anthropic".into()
              } else {
                "openai".into()
              },
              base_url: base,
              model: String::new(),
              has_key: false,
              key_hint: String::new(),
              active: true,
            });
            providers.set(list);
            selected_id.set(id);
            add_custom_name.set(String::new());
            adding.set(false);
          },
        ))
        .child(action_pill("ai-add-cancel-btn", "取消", dm, move || {
          adding.set(false)
        })),
    )
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn ai_provider_detail_form(
  dm: Signal<bool>,
  allow_local: bool,
  providers: Signal<Vec<AiProviderEntry>>,
  selected_id: Signal<String>,
  api_key_draft: Signal<String>,
  fetched_models: Signal<Vec<String>>,
  status_msg: Signal<String>,
  status_err: Signal<bool>,
  on_save: Option<Rc<dyn Fn(AiProviderEntry, Option<String>, SettingsResultCb)>>,
  on_delete: Option<Rc<dyn Fn(String, SettingsResultCb)>>,
  on_fetch: Option<Rc<dyn Fn(String, String, String, Option<String>, SettingsModelsCb)>>,
) -> impl IntoElement {
  dynamic(move || {
    let cur = selected_id.get();
    let p = palette(dm.get());
    let Some(entry) = providers.get().into_iter().find(|x| x.id == cur) else {
      return setting_card(dm).child(
        text("本实例还没有配置 AI 服务商。点击左侧「添加供应商」后「问 AI」才会出现。")
          .text_size(px(12.5))
          .text_color(p.text_muted),
      );
    };
    let base_url = signal(entry.base_url.clone());
    let model = signal(entry.model.clone());
    let proto = signal(entry.protocol.clone());
    let (id_s, id_f, id_d) = (entry.id.clone(), entry.id.clone(), entry.id.clone());
    let (has_key, key_hint) = (entry.has_key, entry.key_hint.clone());
    let (sv, ft, dl) = (on_save.clone(), on_fetch.clone(), on_delete.clone());

    setting_card(dm)
      .gap_3()
      .child(
        view()
          .gap_1()
          .child(
            text(ai_preset_label(&entry.id))
              .text_size(px(16.0))
              .font_weight(FontWeight::SEMIBOLD)
              .text_color(p.text_primary),
          )
          .child(
            text(entry.id.clone())
              .text_size(px(11.5))
              .font_family("Consolas")
              .text_color(p.text_faint),
          ),
      )
      .child(labeled_box(
        "API 基础 URL",
        dm,
        styled_input(dm)
          .test_id("ai-base-url-input")
          .placeholder("https://api.example.com/v1")
          .w_full()
          .value(move || base_url.get())
          .on_change(move |v: &str| base_url.set(v.to_owned())),
      ))
      .child(labeled_box(
        "协议",
        dm,
        segment_group(dm)
          .child(segment_btn(
            "ai-proto-openai",
            "Chat Completions (OpenAI 兼容)",
            move || proto.get() != "anthropic",
            dm,
            move || proto.set("openai".into()),
          ))
          .child(segment_btn(
            "ai-proto-anthropic",
            "Anthropic Messages",
            move || proto.get() == "anthropic",
            dm,
            move || proto.set("anthropic".into()),
          )),
      ))
      .child(
        view()
          .gap_1()
          .child(
            text(if has_key {
              if key_hint.is_empty() {
                t!("✓ 已配置 API 密钥").into()
              } else {
                tf!(
                  "✓ 已配置 API 密钥（尾号 {key_hint}）",
                  "✓ API key set (ends in {key_hint})"
                )
              }
            } else {
              t!("尚未配置 API 密钥").into()
            })
            .text_size(px(12.0))
            .text_color(if has_key { p.success } else { p.text_muted }),
          )
          .child(
            styled_input(dm)
              .test_id("ai-api-key-input")
              .placeholder(ui(if has_key {
                "••••••••••••••••••••（留空保持不变）"
              } else {
                "sk-..."
              }))
              .masked(true)
              .w_full()
              .value(move || api_key_draft.get())
              .on_change(move |v: &str| api_key_draft.set(v.to_owned())),
          ),
      )
      .child(
        view()
          .gap_1()
          .child(text("模型").text_size(px(12.0)).text_color(p.text_muted))
          .child(
            view()
              .flex_row()
              .items_center()
              .gap_2()
              .child(
                styled_input(dm)
                  .test_id("ai-model-input")
                  .placeholder(ui("点右侧拉取列表，或直接填模型 id"))
                  .flex_1()
                  .value(move || model.get())
                  .on_change(move |v: &str| model.set(v.to_owned())),
              )
              .child(action_pill(
                "ai-fetch-models-btn",
                "拉取模型",
                dm,
                move || {
                  if let Some(cb) = &ft {
                    let k = api_key_draft.get_untracked().trim().to_string();
                    status_msg.set(t!("正在拉取模型列表…").into());
                    status_err.set(false);
                    cb(
                      proto.get_untracked(),
                      id_f.clone(),
                      base_url.get_untracked().trim().into(),
                      (!k.is_empty()).then_some(k),
                      Rc::new(move |res| match res {
                        Ok(ms) => {
                          status_err.set(ms.is_empty());
                          status_msg.set(if ms.is_empty() {
                            t!("服务商没有返回任何模型。").into()
                          } else {
                            tf!("已拉取 {} 个可用模型", "{} models available", ms.len())
                          });
                          fetched_models.set(ms);
                        }
                        Err(e) => {
                          status_msg.set(e);
                          status_err.set(true);
                        }
                      }),
                    );
                  } else {
                    status_msg.set(t!("请先连接云端服务或手动输入模型 ID").into());
                    status_err.set(false);
                  }
                },
              )),
          )
          .child(dynamic(move || {
            let ms = fetched_models.get();
            if ms.is_empty() {
              return view();
            }
            let mut chips = view().flex_row().flex_wrap().gap_1().pt_1();
            for m in ms {
              let mc = m.clone();
              let sel = model.get() == m;
              chips = chips.child(
                button()
                  .accessibility_label(tf!("选择模型 {m}", "Choose model {m}"))
                  .px_2()
                  .py_1()
                  .rounded(px(6.0))
                  .border_1()
                  .border_color(if sel { p.accent } else { p.border_normal })
                  .bg(if sel { p.accent_soft } else { p.surface_base })
                  .on_press(move || model.set(mc.clone()))
                  .child(text(m).text_size(px(11.5)).text_color(p.text_primary)),
              );
            }
            chips
          })),
      )
      .child(
        view()
          .flex_row()
          .items_center()
          .gap_2()
          .pt_1()
          .child(primary_btn("ai-save-btn", "保存配置", dm, move || {
            let k = api_key_draft.get_untracked().trim().to_string();
            let tail = if k.len() >= 4 {
              k[k.len() - 4..].to_string()
            } else {
              key_hint.clone()
            };
            let upd = AiProviderEntry {
              id: id_s.clone(),
              protocol: proto.get_untracked(),
              base_url: base_url.get_untracked().trim().into(),
              model: model.get_untracked().trim().into(),
              has_key: has_key || !k.is_empty(),
              key_hint: tail,
              active: true,
            };
            if let Some(cb) = &sv {
              let upd_done = upd.clone();
              status_msg.set(t!("正在保存配置…").into());
              status_err.set(false);
              cb(
                upd,
                (!k.is_empty()).then_some(k),
                Rc::new(move |res| match res {
                  Ok(()) => {
                    let mut list = providers.get_untracked();
                    for it in &mut list {
                      if it.id == upd_done.id {
                        *it = upd_done.clone();
                      } else {
                        it.active = false;
                      }
                    }
                    providers.set(list);
                    api_key_draft.set(String::new());
                    status_msg.set(tf!(
                      "已保存 {} 配置（{}）",
                      "{} saved ({})",
                      upd_done.id,
                      upd_done.base_url
                    ));
                    status_err.set(false);
                  }
                  Err(e) => {
                    status_msg.set(e);
                    status_err.set(true);
                  }
                }),
              );
            } else {
              let mut list = providers.get_untracked();
              for it in &mut list {
                if it.id == upd.id {
                  *it = upd.clone();
                } else {
                  it.active = false;
                }
              }
              providers.set(list);
              api_key_draft.set(String::new());
              status_msg.set(tf!(
                "已保存 {} 配置（{}）",
                "{} saved ({})",
                upd.id,
                upd.base_url
              ));
              status_err.set(false);
            }
          }))
          .child(danger_outline_btn(
            "ai-delete-provider-btn",
            "删除供应商",
            dm,
            move || {
              if let Some(cb) = &dl {
                let id_done = id_d.clone();
                cb(
                  id_d.clone(),
                  Rc::new(move |res| match res {
                    Ok(()) => {
                      let mut list = providers.get_untracked();
                      list.retain(|x| x.id != id_done);
                      selected_id.set(list.first().map(|x| x.id.clone()).unwrap_or_default());
                      providers.set(list);
                      status_msg.set(t!("已删除供应商").into());
                      status_err.set(false);
                    }
                    Err(e) => {
                      status_msg.set(e);
                      status_err.set(true);
                    }
                  }),
                );
              } else {
                let mut list = providers.get_untracked();
                list.retain(|x| x.id != id_d);
                selected_id.set(list.first().map(|x| x.id.clone()).unwrap_or_default());
                providers.set(list);
                status_msg.set(t!("已删除供应商").into());
                status_err.set(false);
              }
            },
          )),
      )
      .child(when(
        move || !status_msg.get().is_empty(),
        move || {
          text(move || status_msg.get())
            .text_size(px(12.0))
            .text_color(move || {
              let pal = palette(dm.get());
              if status_err.get() {
                pal.danger
              } else {
                pal.text_muted
              }
            })
        },
      ))
      .child(when(
        move || allow_local,
        move || {
          text(
            "本地模型（Ollama、LM Studio）通常无需密钥。每家服务商各自保存自己的地址、密钥和模型。",
          )
          .text_size(px(11.5))
          .text_color(palette(dm.get()).text_faint)
        },
      ))
  })
}

// ── Tab 7: 诊断 ──────────────────────────────────────────────────────────────

pub(super) fn diagnostics_tab(props: Rc<SettingsViewProps>) -> impl IntoElement {
  let dm = props.dark_mode;
  let (dir, dir_open, on_open) = (
    props.diagnostics_dir.clone(),
    props.diagnostics_dir.clone(),
    props.on_open_diagnostics_folder.clone(),
  );
  #[allow(unused_mut)]
  let mut col = view()
    .w_full()
    .gap_4()
    .child(switch_row(
      "settings-diagnostics-switch",
      "记录问题复现",
      "默认关闭。打开后复现一次问题，把下面的文件夹发来即可——它记录 app 实际收到了什么（例如粘贴时的原始剪贴板内容），那通常正是缺的那块。",
      props.diagnostics_enabled,
      dm,
    ))
    .child(
      setting_card(dm)
        .flex_row()
        .items_center()
        .gap_3()
        .child(action_pill("settings-diagnostics-open-folder", "打开文件夹", dm, move || {
          if let Some(cb) = &on_open { cb(); } else {
            let d = dir_open.clone();
            spawn(async move { let _ = open_path(d).await; });
          }
        }))
        .child(text(dir).flex_1().text_size(px(12.0)).font_family("Consolas").text_color(move || palette(dm.get()).text_muted).truncate()),
    );
  if let Some(dropped) = props.diagnostics_dropped.clone() {
    col = col.child(
      setting_card(dm).child(
        text(tf!(
          "本次运行被有意丢弃的错误：{dropped}",
          "Errors deliberately ignored in this run: {dropped}"
        ))
        .text_size(px(12.0))
        .text_color(move || palette(dm.get()).text_muted),
      ),
    );
  }
  col.child(
    text("记录内容包含你粘贴或打开的正文。只保留最近 20 条，可随时删除该文件夹。")
      .text_size(px(12.0))
      .text_color(move || palette(dm.get()).text_faint),
  )
}
