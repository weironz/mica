//! Responsive editor page header:
//! - Selectable breadcrumb + copy-path button (left)
//! - Toggleable formatting toolbar (inline on wide viewports, clean 2nd row when narrower)
//! - Fixed-width `28×28px` sync/save status icon with dynamic hover tooltip,
//!   share, copy link, favorite star, and more menu.

use crate::i18n::{t, text, tf, ui};
use std::{
  cell::{Cell, RefCell},
  rc::Rc,
};

use crate::{
  editor_bridge::MicaDocumentBridge,
  editor_keys::{close_slash, toggle_block_type, update_slash_anchor},
  editor_overlays::{
    FORMAT_BTN_SIZE, format_bar_btn, image_icon, lock_icon, terminal_icon, toolbar_btn_active,
    toolbar_btn_dim, toolbar_btn_with_ref, toolbar_sep,
  },
  editor_view::SlashMenuSignals,
  mica_icons,
  mica_theme::palette,
};
use mica_editor::EditorCommand;
use nsh_base::{button, input};
use nsh_core::{
  FadingEdge,
  element::{ElementRef, element_ref, set_clipboard_text},
  geometry::{Bounds, Point, Points, px},
  keymap::When,
  prelude::*,
};

/// Width of the four block-type buttons the alignment buttons stand in for.
const BLOCK_GROUP_W: f32 = 4.0 * FORMAT_BTN_SIZE + 3.0 * 2.0;

type AlignButton = (&'static str, &'static str, &'static str, fn(&str) -> Svg);
const TABLE_ALIGN_BUTTONS: [AlignButton; 3] = [
  (
    "ed-table-align-left",
    "列左对齐",
    "left",
    mica_icons::align_left_icon,
  ),
  (
    "ed-table-align-center",
    "列居中对齐",
    "center",
    mica_icons::align_center_icon,
  ),
  (
    "ed-table-align-right",
    "列右对齐",
    "right",
    mica_icons::align_right_icon,
  ),
];

pub struct EditorHeaderProps {
  pub workspace_name: Signal<String>,
  pub folder_name: Signal<String>,
  /// Ordered ancestor folders `(folder_view_id, folder_name)` from root to
  /// immediate parent so each breadcrumb segment is clickable.
  pub ancestor_folders: Signal<Vec<(uuid::Uuid, String)>>,
  /// Navigate to workspace root (`None`) or an ancestor folder (`Some(fid)`)
  /// when clicking a breadcrumb segment.
  pub on_open_folder: Rc<dyn Fn(Option<uuid::Uuid>)>,
  pub page_title: Signal<String>,
  pub page_link_view_id: Signal<Option<uuid::Uuid>>,
  /// The address of a page.
  pub page_address: Rc<dyn Fn(uuid::Uuid) -> String>,
  /// The open page's Markdown for use outside Mica.
  pub markdown_outside: Rc<dyn Fn() -> String>,
  pub is_favorite: Signal<bool>,
  pub right_panel_open: Signal<bool>,
  /// Web-shell only: show `toggle-sidebar-btn` in the page header when the
  /// left sidebar is collapsed or on narrow viewports (since Web omits the 34px top bar).
  pub show_sidebar_toggle: Option<Memo<bool>>,
  pub on_toggle_sidebar: Option<Rc<dyn Fn()>>,
  /// Web-shell only: show `toggle-right-panel-btn` in the page header right cluster.
  pub on_toggle_right_panel: Option<Rc<dyn Fn()>>,
  /// Optional same-window Split View state & toggle callback (`Ctrl+\`).
  pub split_pane_open: Option<Signal<bool>>,
  pub on_toggle_split_pane: Option<Rc<dyn Fn()>>,
  pub on_rename_title: Rc<dyn Fn(String)>,
  pub on_title_focus_change: Option<Rc<dyn Fn(bool)>>,
  pub on_toggle_favorite: Rc<dyn Fn()>,
  pub on_trash_page: Rc<dyn Fn()>,
  pub on_export_markdown: Rc<dyn Fn()>,
  pub on_export_html: Rc<dyn Fn()>,
  pub on_export_word: Rc<dyn Fn()>,
  pub on_save_snapshot: Rc<dyn Fn()>,
  pub on_save_as_template: Rc<dyn Fn()>,
  // ── 1:1 Parity Props ─────────────────────────────────────────────────────
  pub is_cloud_signed_in: Signal<bool>,
  pub sync_phase: Signal<mica_sync::SyncPhase>,
  pub sync_badge: Signal<String>,
  pub presence_users: Signal<Vec<mica_sync::PresenceUser>>,
  pub show_format_bar: Signal<bool>,
  pub show_page_title: Signal<bool>,
  pub show_doc_info: Signal<bool>,
  /// Subtle metadata line rendered beneath the page title when `show_doc_info` is enabled
  /// (e.g. `创建于 2026-12-12 10:00 · 更新于 2026-12-12 14:30`).
  pub doc_info_label: Signal<String>,
  pub show_properties: Signal<bool>,
  pub comments_visible: Signal<bool>,
  pub page_width: Signal<f32>,
  pub ai_enabled: Signal<bool>,
  pub on_toggle_full_width: Rc<dyn Fn()>,
  pub on_share: Rc<dyn Fn()>,
  pub on_toggle_comments: Rc<dyn Fn()>,
  /// 「添加评论」 on the current text selection (opens the composer).
  pub on_add_comment: Rc<dyn Fn()>,
  pub on_toggle_properties: Rc<dyn Fn()>,
  pub on_export_zip: Rc<dyn Fn()>,
  pub on_export_pdf: Rc<dyn Fn()>,
  pub on_import_markdown_picker: Rc<dyn Fn()>,
  pub on_open_version_history: Rc<dyn Fn()>,
  pub on_inline_ai: Rc<dyn Fn(String)>,
  pub on_insert_image: Rc<dyn Fn()>,
  pub image_ctx: crate::image_blocks::ImageContext,
  pub property_panel_slot: Option<Rc<dyn Fn() -> AnyElement>>,
  pub backlinks_panel_slot: Option<Rc<dyn Fn() -> AnyElement>>,
}

pub(crate) struct EditorHeaderRuntime {
  pub dark_mode: Signal<bool>,
  pub header_width: Signal<f32>,
  pub copied_link: Signal<bool>,
  pub page_menu_open: Signal<bool>,
  pub page_more_btn_ref: ElementRef,
  pub link_prompt_open: Signal<bool>,
  pub link_draft: Signal<String>,
  pub slash: SlashMenuSignals,
}

/// Format the human-readable page path from workspace, folder chain (`" > "`-joined),
/// and optionally the trailing page title (`include_title = true` for full path).
pub(crate) fn format_page_path(
  workspace: &str,
  folder: &str,
  title: &str,
  include_title: bool,
) -> String {
  let mut segs: Vec<String> = Vec::new();
  let ws = workspace.trim();
  if !ws.is_empty() {
    segs.push(ws.to_string());
  }
  for part in folder.split(" > ") {
    let p = part.trim();
    if !p.is_empty() {
      segs.push(p.to_string());
    }
  }
  if include_title {
    let t = title.trim();
    if !t.is_empty() {
      segs.push(t.to_string());
    } else if !segs.is_empty() {
      segs.push(t!("新页面").to_string());
    }
  }
  segs.join("/")
}

/// Format the dynamic hover tooltip label for the fixed-width top-right sync/save status icon.
pub(crate) fn format_sync_status_tooltip(sync_badge: &str, last_edited: &str) -> String {
  let badge = sync_badge.trim();
  let edited = crate::i18n::stored_label(last_edited.trim());
  if !badge.is_empty() {
    if edited.is_empty() {
      badge.to_string()
    } else {
      format!("{badge} · {edited}")
    }
  } else if edited.is_empty() {
    t!("本地已保存").to_string()
  } else {
    tf!("本地已保存 · {edited}", "Saved locally · {edited}")
  }
}
pub(crate) fn editor_header_view(
  bridge: Rc<MicaDocumentBridge>,
  header: Rc<EditorHeaderProps>,
  rt: EditorHeaderRuntime,
) -> impl IntoElement {
  let dark_mode = rt.dark_mode;
  let header_width = rt.header_width;
  let header_single_row = computed(move || header_width.get() >= 1160.0);
  let header_compact = computed(move || header_width.get() < 640.0);
  let format_bar_scroll = computed(move || header_width.get() < 720.0);
  let copied_link = rt.copied_link;
  let page_menu_open = rt.page_menu_open;
  let page_more_btn_ref = rt.page_more_btn_ref;
  let link_prompt_open = rt.link_prompt_open;
  let link_draft = rt.link_draft;
  let slash = rt.slash;

  let copied_path = signal(false);
  let copied_path_gen = signal(0u64);
  let copy_path_menu_open = signal(false);
  let copy_path_btn_ref = element_ref();
  let editing_bc_title = signal(false);
  let focus_return = use_context::<crate::focus_return::FocusReturn>();
  if let Some(focus) = focus_return {
    focus.after(move || copy_path_menu_open.get());
    focus.after(move || editing_bc_title.get());
  }
  let bc_title_draft = signal(String::new());
  let bc_title_draft_buf = Rc::new(RefCell::new(String::new()));
  let bc_title_committed = Rc::new(Cell::new(false));
  {
    let committed_esc = bc_title_committed.clone();
    let on_foc_esc = header.on_title_focus_change.clone();
    effect(move || {
      if !editing_bc_title.get() {
        return;
      }
      let committed_esc = committed_esc.clone();
      let on_foc_esc = on_foc_esc.clone();
      on_key_with(
        "escape",
        KeyOptions {
          when: When::Always,
          repeat: false,
          pass_through: true,
          ..KeyOptions::default()
        },
        move |_| {
          if editing_bc_title.get_untracked() {
            committed_esc.set(true);
            if let Some(cb) = &on_foc_esc {
              cb(false);
            }
            editing_bc_title.set(false);
          }
        },
      );
    });
  }
  let active_kind = bridge.active_kind_signal();
  let active_level = bridge.active_level_signal();
  let active_marks = bridge.active_marks_signal();
  let table_align = bridge.table_align_signal();
  let can_undo = bridge.can_undo_signal();
  let can_redo = bridge.can_redo_signal();
  let last_edited = bridge.last_edited_signal();

  let is_fav = header.is_favorite;
  let right_open = header.right_panel_open;
  let show_format_bar = header.show_format_bar;
  let reading_mode = bridge.reading_mode();
  let is_cloud = header.is_cloud_signed_in;
  let sync_phase = header.sync_phase;
  let sync_badge = header.sync_badge;

  let render_format_bar: Rc<dyn Fn() -> AnyElement> = {
    let br = bridge.clone();
    let h_img = header.clone();
    Rc::new(move || {
      let b_undo = br.clone();
      let b_redo = br.clone();
      let b_para = br.clone();
      let b_align = br.clone();
      let b_h1 = br.clone();
      let b_h2 = br.clone();
      let b_h3 = br.clone();
      let b_bold = br.clone();
      let b_italic = br.clone();
      let b_strike = br.clone();
      let b_highlight = br.clone();
      let b_code = br.clone();
      let b_link_btn = br.clone();
      let b_list = br.clone();
      let b_ordered = br.clone();
      let b_todo = br.clone();
      let b_outdent = br.clone();
      let b_indent = br.clone();
      let b_quote = br.clone();
      let b_code_blk = br.clone();
      let b_div = br.clone();
      let b_tbl = br.clone();
      let b_slash_btn = br.clone();
      let h_img = h_img.clone();
      view()
        .focusable(false)
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .child(toolbar_btn_dim(
          "ed-undo",
          "撤销 (Ctrl+Z)",
          dark_mode,
          computed(move || can_undo.get()),
          move || b_undo.undo(),
          mica_icons::undo,
        ))
        .child(toolbar_btn_dim(
          "ed-redo",
          "重做 (Ctrl+Y)",
          dark_mode,
          computed(move || can_redo.get()),
          move || b_redo.redo(),
          mica_icons::redo,
        ))
        .child(toolbar_sep(dark_mode))
        .child(when(
          move || table_align.get().is_none(),
          move || {
            let (b_para, b_h1, b_h2, b_h3) =
              (b_para.clone(), b_h1.clone(), b_h2.clone(), b_h3.clone());
            view()
              .flex_row()
              .gap(px(2.0))
              .child(toolbar_btn_active(
                "ed-para",
                "正文段落",
                dark_mode,
                computed(move || active_kind.get() == "paragraph"),
                move || b_para.set_block_type("paragraph", None),
                mica_icons::align_text,
              ))
              .child(toolbar_btn_active(
                "ed-h1",
                "一级标题",
                dark_mode,
                computed(move || active_kind.get() == "heading" && active_level.get() == 1),
                move || toggle_block_type(&b_h1, "heading", Some(1)),
                |c| mica_icons::heading_box("1", c),
              ))
              .child(toolbar_btn_active(
                "ed-h2",
                "二级标题",
                dark_mode,
                computed(move || active_kind.get() == "heading" && active_level.get() == 2),
                move || toggle_block_type(&b_h2, "heading", Some(2)),
                |c| mica_icons::heading_box("2", c),
              ))
              .child(toolbar_btn_active(
                "ed-h3",
                "三级标题",
                dark_mode,
                computed(move || active_kind.get() == "heading" && active_level.get() == 3),
                move || toggle_block_type(&b_h3, "heading", Some(3)),
                |c| mica_icons::heading_box("3", c),
              ))
          },
        ))
        // A table cell takes no block type, so the group holds column alignment
        // there (#219). Same four slots: the buttons after it stay in place.
        .child(when(
          move || table_align.get().is_some(),
          move || {
            let mut group = view().flex_row().gap(px(2.0)).min_w(px(BLOCK_GROUP_W));
            for (tid, label, align, icon) in TABLE_ALIGN_BUTTONS {
              let b_align = b_align.clone();
              group = group.child(toolbar_btn_active(
                tid,
                label,
                dark_mode,
                computed(move || table_align.get().as_deref() == Some(align)),
                move || b_align.align_table_columns(align),
                icon,
              ));
            }
            group
          },
        ))
        .child(toolbar_sep(dark_mode))
        .child(toolbar_btn_active(
          "ed-bold",
          "加粗 (Ctrl+B)",
          dark_mode,
          computed(move || {
            active_marks
              .get()
              .iter()
              .any(|m| m == "bold" || m == "strong")
          }),
          move || b_bold.toggle_mark("bold"),
          mica_icons::bold_icon,
        ))
        .child(toolbar_btn_active(
          "ed-italic",
          "斜体 (Ctrl+I)",
          dark_mode,
          computed(move || {
            active_marks
              .get()
              .iter()
              .any(|m| m == "italic" || m == "em")
          }),
          move || b_italic.toggle_mark("italic"),
          mica_icons::italic_icon,
        ))
        .child(toolbar_btn_active(
          "ed-strike",
          "删除线 (Ctrl+Shift+S)",
          dark_mode,
          computed(move || active_marks.get().iter().any(|m| m == "strike")),
          move || b_strike.toggle_mark("strike"),
          mica_icons::strikethrough_icon,
        ))
        .child(toolbar_btn_active(
          "ed-highlight",
          "高亮 (Ctrl+Shift+H)",
          dark_mode,
          computed(move || active_marks.get().iter().any(|m| m == "highlight")),
          move || b_highlight.toggle_mark("highlight"),
          mica_icons::highlight_icon,
        ))
        .child(toolbar_btn_active(
          "ed-code",
          "行内代码",
          dark_mode,
          computed(move || active_marks.get().iter().any(|m| m == "code")),
          move || b_code.toggle_mark("code"),
          mica_icons::code_icon,
        ))
        .child(toolbar_btn_active(
          "ed-link",
          "链接 (Ctrl+K)",
          dark_mode,
          computed(move || active_marks.get().iter().any(|m| m == "link")),
          move || {
            link_draft.set(b_link_btn.current_link_href().unwrap_or_default());
            link_prompt_open.set(!link_prompt_open.get_untracked());
          },
          mica_icons::link_icon,
        ))
        .child(toolbar_sep(dark_mode))
        .child(toolbar_btn_active(
          "ed-list",
          "无序列表",
          dark_mode,
          computed(move || matches!(active_kind.get().as_str(), "bulleted_list" | "bulletList")),
          move || toggle_block_type(&b_list, "bulleted_list", None),
          mica_icons::list_bullet,
        ))
        .child(toolbar_btn_active(
          "ed-ordered",
          "有序列表",
          dark_mode,
          computed(move || matches!(active_kind.get().as_str(), "numbered_list" | "orderedList")),
          move || toggle_block_type(&b_ordered, "numbered_list", None),
          mica_icons::list_ordered,
        ))
        .child(toolbar_btn_active(
          "ed-todo",
          "待办清单",
          dark_mode,
          computed(move || matches!(active_kind.get().as_str(), "todo" | "taskItem")),
          move || toggle_block_type(&b_todo, "todo", None),
          mica_icons::todo_box,
        ))
        .child(format_bar_btn(
          "ed-outdent",
          "减少缩进 (Shift+Tab)",
          dark_mode,
          signal(false),
          move || {
            b_outdent.dispatch(EditorCommand::IndentBlocks { delta: -1 });
            b_outdent.request_focus();
          },
          mica_icons::indent_decrease,
        ))
        .child(format_bar_btn(
          "ed-indent",
          "增加缩进 (Tab)",
          dark_mode,
          signal(false),
          move || {
            b_indent.dispatch(EditorCommand::IndentBlocks { delta: 1 });
            b_indent.request_focus();
          },
          mica_icons::indent_increase,
        ))
        .child(toolbar_btn_active(
          "ed-quote",
          "引用块",
          dark_mode,
          computed(move || matches!(active_kind.get().as_str(), "quote" | "blockquote")),
          move || toggle_block_type(&b_quote, "quote", None),
          mica_icons::quote_icon,
        ))
        .child(toolbar_btn_active(
          "ed-code-block",
          "代码块",
          dark_mode,
          computed(move || active_kind.get() == "code_block"),
          move || toggle_block_type(&b_code_blk, "code_block", None),
          terminal_icon,
        ))
        .child(toolbar_sep(dark_mode))
        .child(format_bar_btn(
          "ed-divider",
          "插入分割线",
          dark_mode,
          signal(false),
          move || b_div.insert_divider(),
          mica_icons::divider_icon,
        ))
        .child(format_bar_btn(
          "ed-table-quick",
          "插入表格",
          dark_mode,
          signal(false),
          move || b_tbl.insert_table(2, 2),
          mica_icons::table_icon,
        ))
        .child(format_bar_btn(
          "ed-image",
          "插入图片",
          dark_mode,
          signal(false),
          move || (h_img.on_insert_image)(),
          image_icon,
        ))
        .child(format_bar_btn(
          "ed-slash-open",
          "插入块菜单 (/)",
          dark_mode,
          slash.open,
          move || {
            if slash.open.get_untracked() {
              close_slash(slash);
            } else {
              slash.query.set(String::new());
              slash.index.set(0);
              slash.opened_by_btn.set(true);
              update_slash_anchor(&b_slash_btn, slash);
              slash.open.set(true);
            }
          },
          mica_icons::plus,
        ))
        .into_element()
    })
  };
  let fmt_bar_inline = render_format_bar.clone();
  let fmt_bar_second = render_format_bar;

  let h_copy_id = header.clone();
  let h_share = header.clone();
  let h_copy_link_id = header.clone();
  let h_fav = header.clone();
  let show_sb_toggle = header.show_sidebar_toggle;
  let on_toggle_sb = header.on_toggle_sidebar.clone();
  let on_toggle_rp = header.on_toggle_right_panel.clone();
  let split_open_sig = header.split_pane_open;
  let on_toggle_split = header.on_toggle_split_pane.clone();
  let b_copy_path = bridge.clone();
  let b_copy_link = bridge;

  // Responsive page header (single 44px row on wide viewports; drops format bar to a clean 36px 2nd row when narrower so breadcrumb + copy-path never gets squeezed)
  view()
    .w_full()
    .border_b_1()
    .border_color(move || palette(dark_mode.get()).border_subtle)
    .bg(move || palette(dark_mode.get()).surface_base)
    .child(
      view()
        .w_full()
        .h(px(44.0))
        .px_3()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
          // Left breadcrumb path (shrinkable with tail ellipsis + inline rename on trailing title)
          // + dual-mode copy-path button (click: folder path, Shift+click / right-click: full path)
          view()
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .flex_row()
            .items_center()
            .gap_1()
            .child(when(
              move || show_sb_toggle.is_some_and(|m| m.get()) && on_toggle_sb.is_some(),
              {
                let toggle = header.on_toggle_sidebar.clone();
                move || {
                  let toggle = toggle.clone();
                  crate::tooltip::with_tooltip(
                    button()
                      .test_id("toggle-sidebar-btn")
                      .accessibility_label(ui("展开侧边栏"))
                      .w(px(28.0))
                      .h(px(28.0))
                      .flex_shrink_0()
                      .items_center()
                      .justify_center()
                      .rounded(px(6.0))
                      .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                      .on_press(move || {
                        crate::tooltip::hide_tooltip();
                        if let Some(ref f) = toggle {
                          f();
                        }
                      })
                      .child(dynamic(move || {
                        mica_icons::sidebar_toggle(palette(dark_mode.get()).text_muted_hex)
                      })),
                    "展开侧边栏",
                  )
                }
              },
            ))
            .child(
              view()
                .test_id("ed-breadcrumb-selectable")
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .overflow_hidden()
                .flex_row()
                .items_center()
                .gap_1()
                .on_context_menu(move |_: &ContextMenuEvent| {
                  crate::tooltip::hide_tooltip();
                  copy_path_menu_open.set(true);
                })
                .child(when(move || header_compact.get() || right_open.get(), {
                  let hb = header.clone();
                  move || {
                    let hb_back = hb.clone();
                    let on_open_f = hb.on_open_folder.clone();
                    view()
                      .flex_shrink(1.0)
                      .min_w(px(0.0))
                      .overflow_hidden()
                      .flex_row()
                      .items_center()
                      .gap(px(2.0))
                      .child(
                        button()
                          .test_id("ed-breadcrumb-mobile-back")
                          .accessibility_label(ui("返回上级文件夹"))
                          .flex_shrink(1.0)
                          .min_w(px(26.0))
                          .max_w(px(96.0))
                          .px(px(4.0))
                          .py(px(2.0))
                          .flex_row()
                          .items_center()
                          .gap(px(2.0))
                          .rounded(px(5.0))
                          .bg(nsh_core::Color::TRANSPARENT)
                          .hover(|s| {
                            s.bg(if dark_mode.get() {
                              nsh_core::Color::rgba(255, 255, 255, 18)
                            } else {
                              nsh_core::Color::rgba(0, 0, 0, 12)
                            })
                          })
                          .cursor_pointer()
                          .on_press(move || {
                            crate::tooltip::hide_tooltip();
                            let target = hb_back
                              .ancestor_folders
                              .get_untracked()
                              .last()
                              .map(|(fid, _)| *fid);
                            on_open_f(target);
                          })
                          .child(dynamic(move || {
                            mica_icons::chevron_left(palette(dark_mode.get()).text_muted_hex)
                          }))
                          .child(
                            text({
                              let hb_lbl = hb.clone();
                              move || {
                                if let Some((_, fname)) = hb_lbl.ancestor_folders.get().last() {
                                  fname.clone()
                                } else {
                                  hb_lbl.workspace_name.get()
                                }
                              }
                            })
                            .flex_shrink(1.0)
                            .min_w(px(0.0))
                            .text_size(move || {
                              px((12.5 * crate::mica_theme::ui_scale_factor()).round())
                            })
                            .text_color(move || palette(dark_mode.get()).text_muted)
                            .truncate(),
                          ),
                      )
                      .child(
                        text("/")
                          .flex_shrink_0()
                          .text_size(move || {
                            px((12.0 * crate::mica_theme::ui_scale_factor()).round())
                          })
                          .text_color(move || palette(dark_mode.get()).text_ghost),
                      )
                  }
                }))
                .child(when(move || !header_compact.get() && !right_open.get(), {
                  let hb = header.clone();
                  move || {
                    let hb1 = hb.clone();
                    let hb_root_cb = hb.on_open_folder.clone();
                    let hb2 = hb.clone();
                    view()
                      .selectable(true)
                      .flex_shrink(1.0)
                      .min_w(px(0.0))
                      .overflow_hidden()
                      .flex_row()
                      .items_center()
                      .gap_1()
                      .child(
                        button()
                          .test_id("ed-breadcrumb-root")
                          .flex_shrink(1.0)
                          .min_w(px(24.0))
                          .max_w(px(140.0))
                          .px(px(5.0))
                          .py(px(2.0))
                          .rounded(px(5.0))
                          .bg(nsh_core::Color::TRANSPARENT)
                          .hover(|s| {
                            s.bg(if dark_mode.get() {
                              nsh_core::Color::rgba(255, 255, 255, 18)
                            } else {
                              nsh_core::Color::rgba(0, 0, 0, 12)
                            })
                          })
                          .cursor_pointer()
                          .on_press(move || {
                            crate::tooltip::hide_tooltip();
                            hb_root_cb(None);
                          })
                          .child(
                            text(move || crate::i18n::workspace_label(&hb1.workspace_name.get()))
                              .text_size(move || {
                                px((13.5 * crate::mica_theme::ui_scale_factor()).round())
                              })
                              .text_color(move || palette(dark_mode.get()).text_muted)
                              .truncate(),
                          ),
                      )
                      .child(dynamic({
                        let hb_anc = hb2.clone();
                        move || {
                          let folders = hb_anc.ancestor_folders.get();
                          let mut row = view()
                            .flex_shrink(1.0)
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .flex_row()
                            .items_center()
                            .gap_1();
                          if !folders.is_empty() {
                            for (idx, (fid, fname)) in folders.into_iter().enumerate() {
                              let cb = hb_anc.on_open_folder.clone();
                              row = row
                                .child(
                                  text(">")
                                    .flex_shrink_0()
                                    .text_size(move || {
                                      px((12.5 * crate::mica_theme::ui_scale_factor()).round())
                                    })
                                    .text_color(move || palette(dark_mode.get()).text_ghost),
                                )
                                .child(
                                  button()
                                    .test_id(&format!("ed-breadcrumb-folder-{idx}"))
                                    .flex_shrink(1.0)
                                    .min_w(px(24.0))
                                    .max_w(px(160.0))
                                    .px(px(5.0))
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .bg(nsh_core::Color::TRANSPARENT)
                                    .hover(|s| {
                                      s.bg(if dark_mode.get() {
                                        nsh_core::Color::rgba(255, 255, 255, 18)
                                      } else {
                                        nsh_core::Color::rgba(0, 0, 0, 12)
                                      })
                                    })
                                    .cursor_pointer()
                                    .on_press(move || {
                                      crate::tooltip::hide_tooltip();
                                      cb(Some(fid));
                                    })
                                    .child(
                                      text(fname)
                                        .text_size(move || {
                                          px((13.5 * crate::mica_theme::ui_scale_factor()).round())
                                        })
                                        .text_color(move || palette(dark_mode.get()).text_muted)
                                        .truncate(),
                                    ),
                                );
                            }
                          } else {
                            let fallback = hb_anc.folder_name.get();
                            if !fallback.trim().is_empty() {
                              row = row
                                .child(
                                  text(">")
                                    .flex_shrink_0()
                                    .text_size(move || {
                                      px((12.5 * crate::mica_theme::ui_scale_factor()).round())
                                    })
                                    .text_color(move || palette(dark_mode.get()).text_ghost),
                                )
                                .child(
                                  text(fallback)
                                    .flex_shrink(1.0)
                                    .min_w(px(24.0))
                                    .max_w(px(160.0))
                                    .text_size(move || {
                                      px((13.5 * crate::mica_theme::ui_scale_factor()).round())
                                    })
                                    .text_color(move || palette(dark_mode.get()).text_muted)
                                    .truncate(),
                                );
                            }
                          }
                          row
                        }
                      }))
                      .child(
                        text(">")
                          .flex_shrink_0()
                          .text_size(move || {
                            px((12.5 * crate::mica_theme::ui_scale_factor()).round())
                          })
                          .text_color(move || palette(dark_mode.get()).text_ghost),
                      )
                  }
                }))
                .child({
                  let hb = header.clone();
                  let draft_buf = bc_title_draft_buf.clone();
                  let committed_outer = bc_title_committed.clone();
                  dynamic(move || {
                    let is_reading = reading_mode.get();
                    if editing_bc_title.get() && !is_reading {
                      let p = palette(dark_mode.get());
                      let hb_sub = hb.clone();
                      let hb_blur = hb.clone();
                      let hb_foc = hb.on_title_focus_change.clone();
                      let hb_foc_blur = hb.on_title_focus_change.clone();
                      let hb_foc_esc = hb.on_title_focus_change.clone();
                      let draft_chg = draft_buf.clone();
                      let draft_blur = draft_buf.clone();
                      let committed_sub = committed_outer.clone();
                      let committed_blur = committed_outer.clone();
                      let committed_esc = committed_outer.clone();
                      let input_ref = element_ref();
                      let did_focus = Rc::new(Cell::new(false));
                      let iref_focus = input_ref;
                      return view()
                        .flex_shrink(1.0)
                        .min_w(px(96.0))
                        .w(px(200.0))
                        .max_w(px(280.0))
                        .overflow_hidden()
                        .child(
                          input()
                            .element_ref(&input_ref)
                            .test_id("ed-breadcrumb-title-input")
                            .placeholder(ui(crate::mica_theme::tr("新页面", "New page")))
                            .submit_behavior(SubmitBehavior::Submit)
                            .w_full()
                            .h(px(26.0))
                            .px(px(6.0))
                            .rounded(px(5.0))
                            .border_1()
                            .border_color(p.accent)
                            .bg(p.surface_base)
                            .text_size(px((13.5 * crate::mica_theme::ui_scale_factor()).round()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_primary)
                            .value(move || bc_title_draft.try_get().unwrap_or_default())
                            .on_layout(move |b: &Bounds<Points>| {
                              if !did_focus.get() && b.size.width.0 > 0.0 && b.size.height.0 > 0.0 {
                                did_focus.set(true);
                                spawn(async move {
                                  timer(std::time::Duration::from_millis(0)).await;
                                  if editing_bc_title.try_get() == Some(true) {
                                    iref_focus.focus();
                                    iref_focus.select_all();
                                  }
                                });
                              }
                            })
                            .on_focus(move || {
                              if let Some(cb) = &hb_foc {
                                cb(true);
                              }
                            })
                            .on_change(move |v: &str| {
                              *draft_chg.borrow_mut() = v.to_owned();
                              let _ = bc_title_draft.try_set(v.to_owned());
                            })
                            .on_submit(move |submitted: &str| {
                              if committed_sub.get() {
                                return;
                              }
                              committed_sub.set(true);
                              (hb_sub.on_rename_title)(submitted.to_owned());
                              let _ = editing_bc_title.try_set(false);
                            })
                            .on_blur(move || {
                              if let Some(cb) = &hb_foc_blur {
                                cb(false);
                              }
                              if committed_blur.get() || editing_bc_title.try_get() != Some(true) {
                                return;
                              }
                              committed_blur.set(true);
                              let draft = draft_blur.borrow().clone();
                              (hb_blur.on_rename_title)(draft);
                              let _ = editing_bc_title.try_set(false);
                            })
                            .on_key_press(move |k: &str| {
                              if k == "Escape" {
                                committed_esc.set(true);
                                if let Some(cb) = &hb_foc_esc {
                                  cb(false);
                                }
                                let _ = editing_bc_title.try_set(false);
                              }
                            }),
                        )
                        .into_element();
                    }

                    let hb_txt = hb.clone();
                    let hb_tip = hb.clone();
                    let hb_click = hb.clone();
                    let draft_start = draft_buf.clone();
                    let committed_start = committed_outer.clone();
                    crate::tooltip::with_shrinkable_tooltip(
                      button()
                        .test_id("ed-breadcrumb-title")
                        .accessibility_label(ui("点击重命名页面"))
                        .flex_shrink(1.0)
                        .min_w(px(36.0))
                        .max_w(px(220.0))
                        .overflow_hidden()
                        .h(px(26.0))
                        .px(px(4.0))
                        .rounded(px(5.0))
                        .flex_row()
                        .items_center()
                        .hover(move |s| {
                          if reading_mode.get_untracked() {
                            s
                          } else {
                            s.bg(palette(dark_mode.get_untracked()).surface_hover)
                          }
                        })
                        .on_press(move || {
                          if reading_mode.get_untracked() {
                            return;
                          }
                          crate::tooltip::hide_tooltip();
                          copy_path_menu_open.set(false);
                          let init = crate::editor_view::page_title_input_value(
                            &hb_click.page_title.get_untracked(),
                          );
                          *draft_start.borrow_mut() = init.clone();
                          bc_title_draft.set(init);
                          committed_start.set(false);
                          editing_bc_title.set(true);
                        })
                        .child(
                          text(move || {
                            let t = hb_txt.page_title.get();
                            if t.trim().is_empty() {
                              crate::mica_theme::tr("新页面", "New page").to_string()
                            } else {
                              t
                            }
                          })
                          .flex_shrink(1.0)
                          .min_w(px(0.0))
                          .text_size(move || {
                            px((13.5 * crate::mica_theme::ui_scale_factor()).round())
                          })
                          .font_weight(FontWeight::MEDIUM)
                          .text_color(move || palette(dark_mode.get()).text_primary)
                          .truncate(),
                        ),
                      move || {
                        let raw = hb_tip.page_title.get_untracked();
                        let label = if raw.trim().is_empty() {
                          crate::mica_theme::tr("新页面", "New page").to_string()
                        } else {
                          raw
                        };
                        if reading_mode.get_untracked() {
                          label
                        } else {
                          tf!("点击重命名：{label}", "Click to rename: {label}")
                        }
                      },
                    )
                    .into_element()
                  })
                }),
            )
            .child(when(move || !header_compact.get(), {
              let h_copy_id = h_copy_id.clone();
              let b_copy_path = b_copy_path.clone();
              move || {
                let h_copy_id = h_copy_id.clone();
                let b_copy_path = b_copy_path.clone();
                crate::tooltip::with_tooltip(
                  view()
                    .test_id("ed-copy-path")
                    .role(AccessibilityRole::Button)
                    .label(ui("复制页面路径"))
                    .element_ref(&copy_path_btn_ref)
                    .w(px(28.0))
                    .h(px(28.0))
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.0))
                    .cursor(Cursor::Pointer)
                    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                    .on_context_menu(move |_: &ContextMenuEvent| {
                      crate::tooltip::hide_tooltip();
                      copy_path_menu_open.set(true);
                    })
                    .on_press(move |e: &PressEvent| {
                      crate::tooltip::hide_tooltip();
                      copy_path_menu_open.set(false);
                      let include_title = e.modifiers.shift;
                      let path = format_page_path(
                        &h_copy_id.workspace_name.get_untracked(),
                        &h_copy_id.folder_name.get_untracked(),
                        &h_copy_id.page_title.get_untracked(),
                        include_title,
                      );
                      if !path.is_empty() {
                        drop(set_clipboard_text(path));
                        copied_path.set(true);
                        let next_gen = copied_path_gen.get_untracked().wrapping_add(1);
                        copied_path_gen.set(next_gen);
                        spawn(async move {
                          timer(std::time::Duration::from_millis(1600)).await;
                          if copied_path_gen.get_untracked() == next_gen {
                            copied_path.set(false);
                          }
                        });
                        b_copy_path.set_status_flash(if include_title {
                          t!("已复制完整路径")
                        } else {
                          t!("已复制页面路径")
                        });
                      }
                      if let Some(focus) = focus_return {
                        focus.give_back();
                      }
                    })
                    .child(dynamic(move || {
                      let p = palette(dark_mode.get());
                      if copied_path.get() {
                        mica_icons::check_icon("#16A34A")
                      } else {
                        mica_icons::copy_icon(p.text_muted_hex)
                      }
                    })),
                  "复制路径（Shift+点击 / 右键复制全路径）",
                )
              }
            })),
        )
        .child(when(
          move || !reading_mode.get() && show_format_bar.get() && header_single_row.get(),
          {
            let fb = fmt_bar_inline.clone();
            move || {
              view()
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                  view()
                    .test_id("ed-format-bar-inline")
                    .flex_shrink_0()
                    .h(px(32.0))
                    .px(px(4.0))
                    .flex_row()
                    .items_center()
                    .rounded(px(8.0))
                    .bg(move || palette(dark_mode.get()).surface_sunken)
                    .border_1()
                    .border_color(move || palette(dark_mode.get()).border_subtle)
                    .child(fb()),
                )
                .child(
                  view()
                    .test_id("ed-header-toolbar-sep")
                    .flex_shrink_0()
                    .w(px(1.0))
                    .h(px(20.0))
                    .bg(move || palette(dark_mode.get()).border_normal),
                )
            }
          },
        ))
        .child(
          // Right cluster: fixed status icon + share (cloud) + copy link + favorite + more
          view()
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .child(when(
              move || !header_compact.get(),
              move || {
                crate::tooltip::with_dynamic_tooltip(
                  view()
                    .test_id("ed-sync-status")
                    .w(px(28.0))
                    .h(px(28.0))
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.0))
                    .child(dynamic(move || {
                      let p = palette(dark_mode.get());
                      let badge = sync_badge.get();
                      let (state_tid, icon) = if !badge.trim().is_empty() {
                        match sync_phase.get() {
                          mica_sync::SyncPhase::Syncing => (
                            "ed-sync-status-syncing",
                            mica_icons::refresh_icon(p.accent_hex),
                          ),
                          mica_sync::SyncPhase::Offline => (
                            "ed-sync-status-offline",
                            mica_icons::cloud_off(p.warning_hex),
                          ),
                          mica_sync::SyncPhase::Synced => (
                            "ed-sync-status-synced",
                            mica_icons::cloud_check(p.text_muted_hex),
                          ),
                        }
                      } else {
                        (
                          "ed-sync-status-local",
                          mica_icons::check_icon(p.text_faint_hex),
                        )
                      };
                      let a11y_label = format_sync_status_tooltip(&badge, &last_edited.get());
                      view()
                        .test_id(state_tid)
                        .label(a11y_label)
                        .w_full()
                        .h_full()
                        .items_center()
                        .justify_center()
                        .child(icon)
                    })),
                  move || format_sync_status_tooltip(&sync_badge.get(), &last_edited.get()),
                )
              },
            ))
            .child(dynamic(move || {
              let p = palette(dark_mode.get());
              if reading_mode.get() {
                crate::tooltip::with_tooltip(
                  button()
                    .test_id("exit-reading-mode")
                    .accessibility_label(ui("退出阅读模式"))
                    .h(px(26.0))
                    .px(px(9.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(p.accent)
                    .bg(p.accent_soft)
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .on_press(move || {
                      crate::tooltip::hide_tooltip();
                      reading_mode.set(false);
                    })
                    .child(text("📖").text_size(px(12.0)))
                    .child(
                      text("阅读中 · 退出")
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.accent),
                    ),
                  "退出阅读模式 (Ctrl+Alt+R)",
                )
                .into_element()
              } else {
                crate::tooltip::with_tooltip(
                  button()
                    .test_id("ed-reading-mode-btn")
                    .accessibility_label(ui("进入阅读模式"))
                    .h(px(26.0))
                    .px(px(7.0))
                    .rounded(px(5.0))
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                    .on_press(move || {
                      crate::tooltip::hide_tooltip();
                      reading_mode.set(true);
                    })
                    .child(text("📖").text_size(px(12.0)))
                    .child(when(
                      move || !header_compact.get(),
                      move || {
                        text("阅读")
                          .text_size(px(12.0))
                          .text_color(move || palette(dark_mode.get()).text_muted)
                      },
                    )),
                  "阅读模式 (Ctrl+Alt+R)",
                )
                .into_element()
              }
            }))
            .child(when(move || is_cloud.get(), {
              let hs = h_share.clone();
              move || {
                let hs = hs.clone();
                crate::tooltip::with_tooltip(
                  button()
                    .test_id("ed-share-btn")
                    .accessibility_label(ui("共享页面"))
                    .h(px(26.0))
                    .px_2()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .rounded(px(5.0))
                    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                    .on_press(move || {
                      crate::tooltip::hide_tooltip();
                      (hs.on_share)();
                    })
                    .child(dynamic(move || {
                      lock_icon(palette(dark_mode.get()).text_muted_hex)
                    }))
                    .child(when(
                      move || !header_compact.get(),
                      move || {
                        text("共享")
                          .text_size(px(12.0))
                          .text_color(move || palette(dark_mode.get()).text_primary)
                      },
                    )),
                  "共享页面",
                )
              }
            }))
            .child(when(move || !header_compact.get(), {
              let hl = h_copy_link_id.clone();
              let bl = b_copy_link.clone();
              move || {
                let hl = hl.clone();
                let bl = bl.clone();
                crate::tooltip::with_tooltip(
                  button()
                    .test_id("ed-copy-link")
                    .accessibility_label(ui("复制链接"))
                    .w(px(28.0))
                    .h(px(28.0))
                    .items_center()
                    .justify_center()
                    .rounded(px(5.0))
                    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                    .on_press(move || {
                      crate::tooltip::hide_tooltip();
                      let Some(id) = hl.page_link_view_id.get_untracked() else {
                        return;
                      };
                      drop(set_clipboard_text((hl.page_address)(id)));
                      copied_link.set(true);
                      bl.set_status_flash(t!("已复制链接"));
                      if let Some(focus) = focus_return {
                        focus.give_back();
                      }
                    })
                    .child(dynamic(move || {
                      let p = palette(dark_mode.get());
                      if copied_link.get() {
                        mica_icons::check_icon(p.success_hex)
                      } else {
                        mica_icons::link_icon(p.text_muted_hex)
                      }
                    })),
                  "复制页面链接",
                )
              }
            }))
            .child(crate::tooltip::with_dynamic_tooltip(
              button()
                .test_id("ed-star")
                .accessibility_label(ui("收藏或取消收藏当前页面"))
                .w(px(28.0))
                .h(px(28.0))
                .items_center()
                .justify_center()
                .rounded(px(5.0))
                .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                .on_press(move || {
                  crate::tooltip::hide_tooltip();
                  (h_fav.on_toggle_favorite)();
                  if let Some(focus) = focus_return {
                    focus.give_back();
                  }
                })
                .child(dynamic(move || {
                  let p = palette(dark_mode.get());
                  if is_fav.get() {
                    mica_icons::star_filled(p.favorite_hex)
                  } else {
                    mica_icons::star_icon(p.text_muted_hex)
                  }
                })),
              move || {
                if is_fav.get_untracked() {
                  t!("取消收藏")
                } else {
                  t!("收藏")
                }
              },
            ))
            .child(toolbar_btn_with_ref(
              "ed-more",
              "更多操作",
              &page_more_btn_ref,
              dark_mode,
              page_menu_open,
              move || page_menu_open.set(!page_menu_open.get_untracked()),
              mica_icons::more_dots,
            ))
            .child(when(
              {
                let has_split = on_toggle_split.is_some();
                move || has_split
              },
              move || {
                let toggle = on_toggle_split.clone();
                crate::tooltip::with_dynamic_tooltip(
                  button()
                    .test_id("toggle-split-pane-btn")
                    .accessibility_label(ui("双栏分屏对照"))
                    .w(px(28.0))
                    .h(px(28.0))
                    .items_center()
                    .justify_center()
                    .rounded(px(5.0))
                    .bg(move || {
                      if split_open_sig.is_some_and(|s| s.get()) {
                        palette(dark_mode.get()).surface_hover
                      } else {
                        nsh_core::color::Rgba {
                          r: 0.0,
                          g: 0.0,
                          b: 0.0,
                          a: 0.0,
                        }
                      }
                    })
                    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                    .on_press(move || {
                      crate::tooltip::hide_tooltip();
                      if let Some(ref f) = toggle {
                        f();
                      }
                    })
                    .child(text("◫").text_size(px(14.0)).text_color(move || {
                      let p = palette(dark_mode.get());
                      if split_open_sig.is_some_and(|s| s.get()) {
                        p.accent
                      } else {
                        p.text_muted
                      }
                    })),
                  move || {
                    if split_open_sig.is_some_and(|s| s.get_untracked()) {
                      t!("关闭右侧分屏 (Ctrl+\\)")
                    } else {
                      t!("在右侧分屏打开 (Ctrl+\\)")
                    }
                  },
                )
              },
            ))
            .child(when(
              {
                let has_rp = on_toggle_rp.is_some();
                move || has_rp
              },
              move || {
                let toggle = on_toggle_rp.clone();
                crate::tooltip::with_dynamic_tooltip(
                  button()
                    .test_id("toggle-right-panel-btn")
                    .accessibility_label(ui("页面大纲与信息"))
                    .w(px(28.0))
                    .h(px(28.0))
                    .items_center()
                    .justify_center()
                    .rounded(px(5.0))
                    .bg(move || {
                      if right_open.get() {
                        palette(dark_mode.get()).surface_hover
                      } else {
                        nsh_core::color::Rgba {
                          r: 0.0,
                          g: 0.0,
                          b: 0.0,
                          a: 0.0,
                        }
                      }
                    })
                    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                    .on_press(move || {
                      crate::tooltip::hide_tooltip();
                      if let Some(ref f) = toggle {
                        f();
                      }
                    })
                    .child(dynamic(move || {
                      let p = palette(dark_mode.get());
                      let hex = if right_open.get() {
                        p.text_primary_hex
                      } else {
                        p.text_muted_hex
                      };
                      mica_icons::sidebar_toggle_right(hex)
                    })),
                  move || {
                    if right_open.get_untracked() {
                      t!("折叠右侧边栏")
                    } else {
                      t!("展开右侧边栏")
                    }
                  },
                )
              },
            )),
        ),
    )
    .child(when(
      move || !reading_mode.get() && show_format_bar.get() && !header_single_row.get(),
      {
        let fb = fmt_bar_second.clone();
        move || {
          let fb = fb.clone();
          dynamic(move || {
            let scrollable = format_bar_scroll.get();
            let row = view()
              .w_full()
              .h(px(36.0))
              .px_3()
              .flex_row()
              .items_center()
              .border_t_1()
              .border_color(move || palette(dark_mode.get()).border_subtle);
            if scrollable {
              row.child(
                scroll()
                  .test_id("ed-format-bar-scroll")
                  .horizontal()
                  .scrollbar(false)
                  .fading_edge_length(|| FadingEdge::both(px(16.0)))
                  .flex_1()
                  .min_w(px(0.0))
                  .h_full()
                  .child(view().h_full().flex_row().items_center().child(fb())),
              )
            } else {
              row.justify_center().child(fb())
            }
          })
        }
      },
    ))
    .child(when(move || copy_path_menu_open.get(), {
      let h_menu = header.clone();
      let b_menu = b_copy_path.clone();
      move || {
        let dir_path = format_page_path(
          &h_menu.workspace_name.get_untracked(),
          &h_menu.folder_name.get_untracked(),
          &h_menu.page_title.get_untracked(),
          false,
        );
        let full_path = format_page_path(
          &h_menu.workspace_name.get_untracked(),
          &h_menu.folder_name.get_untracked(),
          &h_menu.page_title.get_untracked(),
          true,
        );
        let dir_val = dir_path.clone();
        let full_val = full_path.clone();
        let b_dir = b_menu.clone();
        let b_full = b_menu.clone();
        let p = palette(dark_mode.get());
        overlay()
          .anchor(&copy_path_btn_ref)
          .placement(Placement::Bottom)
          .align(Align::Start)
          .offset(px(4.0))
          .margin(px(8.0))
          .on_press_outside(move |_: &Point<Points>| copy_path_menu_open.set(false))
          .on_cancel(move || copy_path_menu_open.set(false))
          .child(
            view()
              .test_id("ed-copy-path-menu")
              .w(px(272.0))
              .p_1()
              .gap(px(2.0))
              .rounded(px(8.0))
              .border_1()
              .border_color(p.border_normal)
              .bg(p.surface_overlay)
              .shadow_md()
              .child(
                button()
                  .test_id("ed-copy-path-dir")
                  .w_full()
                  .px(px(10.0))
                  .py(px(6.0))
                  .rounded(px(6.0))
                  .gap(px(2.0))
                  .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                  .on_press(move || {
                    copy_path_menu_open.set(false);
                    if !dir_val.is_empty() {
                      drop(set_clipboard_text(dir_val.clone()));
                      copied_path.set(true);
                      let next_gen = copied_path_gen.get_untracked().wrapping_add(1);
                      copied_path_gen.set(next_gen);
                      spawn(async move {
                        timer(std::time::Duration::from_millis(1600)).await;
                        if copied_path_gen.get_untracked() == next_gen {
                          copied_path.set(false);
                        }
                      });
                      b_dir.set_status_flash(t!("已复制页面路径"));
                    }
                  })
                  .child(
                    view()
                      .w_full()
                      .flex_row()
                      .items_center()
                      .justify_between()
                      .child(
                        text("复制所在路径")
                          .text_size(px(12.5))
                          .font_weight(FontWeight::MEDIUM)
                          .text_color(p.text_primary),
                      )
                      .child(text("单击").text_size(px(11.0)).text_color(p.text_faint)),
                  )
                  .child(
                    text(dir_path)
                      .w_full()
                      .text_size(px(11.5))
                      .text_color(p.text_muted)
                      .truncate(),
                  ),
              )
              .child(
                button()
                  .test_id("ed-copy-path-full")
                  .w_full()
                  .px(px(10.0))
                  .py(px(6.0))
                  .rounded(px(6.0))
                  .gap(px(2.0))
                  .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                  .on_press(move || {
                    copy_path_menu_open.set(false);
                    if !full_val.is_empty() {
                      drop(set_clipboard_text(full_val.clone()));
                      copied_path.set(true);
                      let next_gen = copied_path_gen.get_untracked().wrapping_add(1);
                      copied_path_gen.set(next_gen);
                      spawn(async move {
                        timer(std::time::Duration::from_millis(1600)).await;
                        if copied_path_gen.get_untracked() == next_gen {
                          copied_path.set(false);
                        }
                      });
                      b_full.set_status_flash(t!("已复制完整路径"));
                    }
                  })
                  .child(
                    view()
                      .w_full()
                      .flex_row()
                      .items_center()
                      .justify_between()
                      .child(
                        text("复制完整路径")
                          .text_size(px(12.5))
                          .font_weight(FontWeight::MEDIUM)
                          .text_color(p.text_primary),
                      )
                      .child(
                        text("Shift+单击")
                          .text_size(px(11.0))
                          .text_color(p.text_faint),
                      ),
                  )
                  .child(
                    text(full_path)
                      .w_full()
                      .text_size(px(11.5))
                      .text_color(p.text_muted)
                      .truncate(),
                  ),
              ),
          )
      }
    }))
}

#[cfg(test)]
mod tests {
  use super::{format_page_path, format_sync_status_tooltip};

  #[test]
  fn format_page_path_supports_directory_and_full_paths() {
    assert_eq!(format_page_path("test", "", "项目周报", false), "test");
    assert_eq!(
      format_page_path("test", "", "项目周报", true),
      "test/项目周报"
    );
    assert_eq!(
      format_page_path("test", "研发 > 架构文档", "同步协议", false),
      "test/研发/架构文档"
    );
    assert_eq!(
      format_page_path("test", "研发 > 架构文档", "同步协议", true),
      "test/研发/架构文档/同步协议"
    );
    assert_eq!(
      format_page_path("test", "研发", "  ", true),
      "test/研发/新页面"
    );
  }

  #[test]
  fn sync_status_tooltip_formats_cloud_and_local_states() {
    assert_eq!(
      format_sync_status_tooltip("已实时同步", "上次编辑 刚刚"),
      "已实时同步 · 上次编辑 刚刚"
    );
    assert_eq!(
      format_sync_status_tooltip("正在同步… · 2 人在线", "上次编辑 刚刚"),
      "正在同步… · 2 人在线 · 上次编辑 刚刚"
    );
    assert_eq!(format_sync_status_tooltip("离线缓存", ""), "离线缓存");
    assert_eq!(
      format_sync_status_tooltip("", "上次编辑 刚刚"),
      "本地已保存 · 上次编辑 刚刚"
    );
    assert_eq!(format_sync_status_tooltip("", "  "), "本地已保存");
  }
}
