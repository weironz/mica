//! Global Command Palette (`Ctrl+K` / `⌘+K`):
//! Unified keyboard-first fuzzy launcher combining:
//! 1. Core workspace commands (New Page, Templates, Split View, New Window,
//!    Knowledge Graph, Global `#Tags`, Database/Overview, AI Knowledge Q&A,
//!    Theme Toggle, Settings, Full-Text Search)
//! 2. Instant fuzzy jump to any live page in the active workspace
//! 3. Installed extension palette commands (`extension_commands::Commands`)

use crate::i18n::{t, text, tf, ui};
use std::{cell::RefCell, rc::Rc};

use mica_client::PageTreeModel;
use nsh_base::{button, input};
use nsh_core::{
  SubmitBehavior,
  element::{KeyOptions, element_ref, on_key_with},
  geometry::{Bounds, Points, px, relative},
  keymap::When,
  prelude::*,
};
use uuid::Uuid;

use crate::{editor_bridge::MicaDocumentBridge, mica_theme::palette};

/// Pure fuzzy matcher supporting Chinese + English prefix, substring, and
/// subsequence matching. Returns higher scores for tighter matches.
pub fn score_fuzzy_match(query: &str, haystack: &str) -> Option<i32> {
  let q = query.trim().to_lowercase();
  if q.is_empty() {
    return Some(0);
  }
  let h = haystack.to_lowercase();
  if h == q {
    return Some(1000);
  }
  if h.starts_with(&q) {
    return Some(800 - (h.len().saturating_sub(q.len()) as i32).min(200));
  }
  if let Some(pos) = h.find(&q) {
    return Some(500 - (pos as i32).min(200));
  }
  // Subsequence match (e.g. "kbg" or "模板创建")
  let mut h_chars = h.chars();
  let mut gaps = 0i32;
  for qc in q.chars() {
    let mut found = false;
    for hc in h_chars.by_ref() {
      if hc == qc {
        found = true;
        break;
      }
      gaps += 1;
    }
    if !found {
      return None;
    }
  }
  Some((250 - gaps * 3).max(1))
}

#[derive(Clone)]
pub struct PaletteAction {
  pub id: String,
  pub group: &'static str,
  pub icon: &'static str,
  pub title: String,
  pub subtitle: String,
  pub shortcut: &'static str,
  pub run: Rc<dyn Fn()>,
}

/// All root callbacks exposed to the Global Command Palette.
#[derive(Clone)]
pub struct CommandPaletteCallbacks {
  pub on_new_page: Rc<dyn Fn()>,
  pub on_open_templates: Rc<dyn Fn()>,
  pub on_toggle_split: Rc<dyn Fn()>,
  pub on_open_current_new_window: Rc<dyn Fn()>,
  pub on_open_graph: Rc<dyn Fn()>,
  pub on_open_tags: Rc<dyn Fn()>,
  pub on_open_overview: Rc<dyn Fn()>,
  pub on_open_ai_qa: Rc<dyn Fn()>,
  pub on_toggle_theme: Rc<dyn Fn()>,
  pub on_open_settings: Rc<dyn Fn()>,
  pub on_open_search: Rc<dyn Fn()>,
  pub on_select_doc: Rc<dyn Fn(Uuid, String)>,
}

/// Helper building [`CommandPaletteCallbacks`] outside `lib.rs` to keep the root
/// shell file compact.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_callbacks(
  on_new_page: Rc<dyn Fn()>,
  on_open_templates_in: Rc<dyn Fn(Option<Uuid>)>,
  on_toggle_split: Rc<dyn Fn()>,
  on_open_in_new_window: Rc<dyn Fn(Uuid, String)>,
  active_doc: Signal<Option<Uuid>>,
  active_title: Signal<String>,
  on_open_graph: Rc<dyn Fn()>,
  selected_tag_filters: Signal<Vec<String>>,
  overview_folder: Signal<Option<Uuid>>,
  active_mode: Signal<u8>,
  qa_open: Signal<bool>,
  on_toggle_theme: Rc<dyn Fn()>,
  on_open_settings: Rc<dyn Fn()>,
  on_open_search: Rc<dyn Fn()>,
  on_select_doc: Rc<dyn Fn(Uuid, String)>,
) -> CommandPaletteCallbacks {
  CommandPaletteCallbacks {
    on_new_page,
    on_open_templates: Rc::new(move || on_open_templates_in(None)),
    on_toggle_split,
    on_open_current_new_window: Rc::new(move || {
      if let Some(did) = active_doc.get_untracked() {
        on_open_in_new_window(did, active_title.get_untracked());
      }
    }),
    on_open_graph,
    on_open_tags: Rc::new(move || {
      selected_tag_filters.set(Vec::new());
      active_mode.set(crate::MODE_TAG);
    }),
    on_open_overview: Rc::new(move || {
      overview_folder.set(None);
      active_mode.set(crate::MODE_FOLDER);
    }),
    on_open_ai_qa: Rc::new(move || qa_open.set(true)),
    on_toggle_theme,
    on_open_settings,
    on_open_search,
    on_select_doc,
  }
}

/// Filter and rank static commands + live pages against `query`.
pub(crate) fn build_palette_entries(
  query: &str,
  tree: &PageTreeModel,
  cb: &CommandPaletteCallbacks,
  bridge: &Rc<MicaDocumentBridge>,
  ext_commands: Option<&crate::extension_commands::Commands>,
) -> Vec<PaletteAction> {
  let mut candidates: Vec<(i32, PaletteAction)> = Vec::new();

  let builtins: Vec<PaletteAction> = vec![
    PaletteAction {
      id: "cmd-new-page".into(),
      group: "命令",
      icon: "➕",
      title: t!("新建页面").into(),
      subtitle: t!("在当前工作区创建一篇空白页面").into(),
      shortcut: "Ctrl+N",
      run: cb.on_new_page.clone(),
    },
    PaletteAction {
      id: "cmd-templates".into(),
      group: "命令",
      icon: "✨",
      title: t!("打开页面模板库").into(),
      subtitle: t!("从会议纪要 / 周报 / 读书笔记 / RFC 或自定义模板新建").into(),
      shortcut: "",
      run: cb.on_open_templates.clone(),
    },
    PaletteAction {
      id: "cmd-split-view".into(),
      group: "命令",
      icon: "◫",
      title: t!("开关双栏分屏（Split View）").into(),
      subtitle: t!("同窗口双栏对照 / 右栏完整富文本块编辑").into(),
      shortcut: "Ctrl+\\",
      run: cb.on_toggle_split.clone(),
    },
    PaletteAction {
      id: "cmd-reading-mode".into(),
      group: "命令",
      icon: "📖",
      title: t!("切换阅读模式（专注只读浏览）").into(),
      subtitle: t!("锁定页面防止误触编辑，隐藏编辑工具栏").into(),
      shortcut: "Ctrl+Alt+R",
      run: {
        let reading_ctx = use_context::<crate::editor_view::ReadingModeSignal>();
        Rc::new(move || {
          if let Some(crate::editor_view::ReadingModeSignal(sig)) = reading_ctx {
            sig.update(|locked| *locked = !*locked);
          }
        })
      },
    },
    PaletteAction {
      id: "cmd-new-window".into(),
      group: "命令",
      icon: "↗",
      title: t!("在新窗口中打开当前页面").into(),
      subtitle: t!("独立操作系统窗口实时同步编辑").into(),
      shortcut: "",
      run: cb.on_open_current_new_window.clone(),
    },
    PaletteAction {
      id: "cmd-ai-qa".into(),
      group: "命令",
      icon: "🤖",
      title: t!("AI 知识库问答（RAG 溯源）").into(),
      subtitle: t!("基于当前工作区或文件夹检索问答并附来源引用").into(),
      shortcut: "",
      run: cb.on_open_ai_qa.clone(),
    },
    PaletteAction {
      id: "cmd-acp-agent".into(),
      group: "命令",
      icon: "🤖",
      title: t!("本地 ACP Agent 助手（Claude / Codex / OpenCode）").into(),
      subtitle: t!("直连本机 CLI Agent 并通过单轮临时 MCP 代理操作工作区").into(),
      shortcut: "",
      run: Rc::new(move || {
        if let Some(ctl) = use_context::<crate::acp_panel::AcpPanelController>() {
          ctl.open_panel();
        }
      }),
    },
    PaletteAction {
      id: "cmd-database".into(),
      group: "命令",
      icon: "🗂",
      title: t!("打开全部页面 / 结构化数据库视图").into(),
      subtitle: t!("表格 / 看板 / 画廊多维筛选管理页面").into(),
      shortcut: "",
      run: cb.on_open_overview.clone(),
    },
    PaletteAction {
      id: "cmd-tags".into(),
      group: "命令",
      icon: "#",
      title: t!("打开全局 #标签 聚合视图").into(),
      subtitle: t!("按正文 #tag 与 YAML 标签多维交集筛选页面").into(),
      shortcut: "",
      run: cb.on_open_tags.clone(),
    },
    PaletteAction {
      id: "cmd-graph".into(),
      group: "命令",
      icon: "🕸",
      title: t!("打开知识关系图").into(),
      subtitle: t!("力导向双链图谱 · 支持按标签着色与筛选子图").into(),
      shortcut: "",
      run: cb.on_open_graph.clone(),
    },
    PaletteAction {
      id: "cmd-toggle-theme".into(),
      group: "命令",
      icon: "🌓",
      title: t!("切换浅色 / 深色主题").into(),
      subtitle: t!("实时切换界面与文档配色方案").into(),
      shortcut: "",
      run: cb.on_toggle_theme.clone(),
    },
    PaletteAction {
      id: "cmd-search".into(),
      group: "命令",
      icon: "🔍",
      title: t!("全局全文搜索").into(),
      subtitle: t!("跨工作区检索页面标题与正文内容").into(),
      shortcut: "Ctrl+Shift+F",
      run: cb.on_open_search.clone(),
    },
    PaletteAction {
      id: "cmd-settings".into(),
      group: "命令",
      icon: "⚙",
      title: t!("打开设置中心").into(),
      subtitle: t!("外观、快捷键、E2EE 安全、AI 服务商与扩展").into(),
      shortcut: "Ctrl+,",
      run: cb.on_open_settings.clone(),
    },
  ];

  for (idx, act) in builtins.into_iter().enumerate() {
    let hay = format!("{} {} {}", act.title, act.subtitle, act.id);
    if let Some(sc) = score_fuzzy_match(query, &hay) {
      // Slight tie-breaker preserving curated order when query is empty.
      candidates.push((sc + (50 - idx as i32).max(0), act));
    }
  }

  // Installed extension commands
  if let Some(cmds) = ext_commands {
    let matched = cmds.matching(
      mica_client::plugins::manifest::Entrypoint::Palette,
      query,
      bridge,
    );
    for cmd in matched.into_iter().take(6) {
      let cmds_c = *cmds;
      let br_run = bridge.clone();
      let cmd_key = cmd.key();
      let title = cmd.label().to_string();
      let subtitle = tf!("扩展命令 · {}", "Extension command · {}", cmd.package());
      let cmd_run = cmd;
      candidates.push((
        400,
        PaletteAction {
          id: format!("ext-{cmd_key}"),
          group: "插件",
          icon: "🔌",
          title,
          subtitle,
          shortcut: "",
          run: Rc::new(move || {
            cmds_c.start(&br_run, cmd_run.clone(), None);
          }),
        },
      ));
    }
  }

  // Live workspace pages (instant jump)
  for row in tree.all_live_rows() {
    if row.is_folder {
      continue;
    }
    let name = if row.name.trim().is_empty() {
      t!("未命名").to_string()
    } else {
      row.name.clone()
    };
    if let Some(sc) = score_fuzzy_match(query, &name) {
      let sel = cb.on_select_doc.clone();
      let did = row.object_id;
      let title_c = name.clone();
      candidates.push((
        if query.trim().is_empty() {
          sc - 10
        } else {
          sc + 20
        },
        PaletteAction {
          id: format!("page-{did}"),
          group: "页面",
          icon: "📄",
          title: name,
          subtitle: t!("跳转到此页面").into(),
          shortcut: "",
          run: Rc::new(move || sel(did, title_c.clone())),
        },
      ));
    }
  }

  candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.cmp(&b.1.title)));
  candidates.into_iter().take(18).map(|(_, a)| a).collect()
}

/// Distance from the top of the window to the palette.
const PALETTE_TOP: f32 = 84.0;
/// Padding around the result rows.
const PALETTE_PAD: f32 = 8.0;

/// The scroll offset that shows row `idx` of `count` equal rows, moving the list no
/// further than needed.
fn offset_showing_row(idx: usize, count: usize, rows_h: f32, view_h: f32, offset: f32) -> f32 {
  let pitch = rows_h / count.max(1) as f32;
  let top = pitch * idx as f32;
  let bottom = top + pitch + 2.0 * PALETTE_PAD;
  if bottom - offset > view_h {
    bottom - view_h
  } else {
    offset.min(top)
  }
}

/// Global centered `580px` Command Palette modal (`Ctrl+K` / `⌘+K`).
pub fn command_palette_modal(
  open: Signal<bool>,
  tree: Rc<RefCell<PageTreeModel>>,
  bridge: Rc<MicaDocumentBridge>,
  dark_mode: Signal<bool>,
  cb: CommandPaletteCallbacks,
) -> impl IntoElement {
  when(
    move || open.get(),
    move || {
      let query = signal(String::new());
      let active_idx = signal(0usize);
      let input_ref = element_ref();
      let list_ref = element_ref();
      let (list_h, rows_h, list_y) = (signal(0.0_f32), signal(0.0_f32), signal(0.0_f32));
      let item_count = signal(0usize);
      let move_selection = move |by: isize| {
        let count = item_count.get_untracked();
        let last = count.saturating_sub(1);
        let next = active_idx
          .get_untracked()
          .min(last)
          .saturating_add_signed(by)
          .min(last);
        active_idx.set(next);
        let (from, view_h) = (list_y.get_untracked(), list_h.get_untracked());
        let to = offset_showing_row(next, count, rows_h.get_untracked(), view_h, from);
        if view_h > 0.0 && to != from {
          list_y.set(to);
          list_ref.scroll_to_offset(px(to), false);
        }
      };
      // Bound as shortcuts: an input keeps the arrow keys and does not report them.
      for (stroke, by) in [("down", 1), ("up", -1)] {
        on_key_with(
          stroke,
          KeyOptions {
            when: When::Always,
            repeat: true,
            for_focus: true,
            ..KeyOptions::default()
          },
          move |_| move_selection(by),
        );
      }
      let did_focus = Rc::new(std::cell::Cell::new(false));
      let tree_list = tree.clone();
      let tree_enter = tree.clone();
      let br_list = bridge.clone();
      let br_enter = bridge.clone();
      let cb_list = cb.clone();
      let cb_enter = cb.clone();
      let ext_cmds = use_context::<crate::extension_commands::Commands>();

      let run_selected = {
        let tree_r = tree_enter;
        let br_r = br_enter;
        let cb_r = cb_enter;
        Rc::new(move || {
          let q = query.get_untracked();
          let items = build_palette_entries(&q, &tree_r.borrow(), &cb_r, &br_r, ext_cmds.as_ref());
          let idx = active_idx
            .get_untracked()
            .min(items.len().saturating_sub(1));
          open.set(false);
          if let Some(item) = items.get(idx) {
            (item.run)();
          }
        })
      };
      let run_enter = run_selected.clone();
      let p = palette(dark_mode.get());

      view()
        .test_id("command-palette-modal")
        .absolute()
        .inset_0()
        .z_index(85)
        .bg(p.backdrop)
        .items_center()
        .justify_start()
        .pt(px(PALETTE_TOP))
        .px(px(16.0))
        .child(
          button()
            .test_id("command-palette-backdrop")
            .absolute()
            .inset_0()
            .on_press(move || open.set(false)),
        )
        .child(
          view()
            .w(px(580.0))
            .max_w(relative(0.95))
            .max_h(move || px((window().height.0 - PALETTE_TOP - 16.0).clamp(120.0, 480.0)))
            .rounded(px(12.0))
            .border_1()
            .border_color(p.border_normal)
            .bg(p.surface_overlay)
            .shadow_lg()
            .overflow_hidden()
            .z_index(86)
            .child(
              view()
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .border_b_1()
                .border_color(p.border_subtle)
                .flex_row()
                .items_center()
                .gap_2()
                .child(text("⌘").text_size(px(14.0)).text_color(p.text_faint))
                .child(
                  input()
                    .element_ref(&input_ref)
                    .test_id("command-palette-input")
                    .submit_behavior(SubmitBehavior::Submit)
                    .placeholder(ui("输入命令或页面名称…（↑↓ 选择，Enter 执行，Esc 关闭）"))
                    .flex_1()
                    .h(px(32.0))
                    .bg(p.surface_overlay)
                    .text_size(px(13.5))
                    .text_color(p.text_primary)
                    .value(move || query.get())
                    .on_layout(move |b: &Bounds<Points>| {
                      if !did_focus.get() && b.size.width.0 > 0.0 && b.size.height.0 > 0.0 {
                        did_focus.set(true);
                        input_ref.focus();
                      }
                    })
                    .on_change(move |v: &str| {
                      query.set(v.to_owned());
                      active_idx.set(0);
                      list_y.set(0.0);
                      list_ref.scroll_to_offset(px(0.0), false);
                    })
                    .on_submit(move |_: &str| run_enter()),
                )
                .child(
                  button()
                    .test_id("command-palette-close")
                    .px(px(6.0))
                    .h(px(22.0))
                    .rounded(px(4.0))
                    .bg(p.surface_sunken)
                    .items_center()
                    .justify_center()
                    .on_press(move || open.set(false))
                    .child(text("ESC").text_size(px(10.5)).text_color(p.text_muted)),
                ),
            )
            .child(
              // Content-sized and shrinking: `flex_1()` has no height to fill in a panel
              // that only has a `max_h`, and collapses the results to nothing.
              scroll()
                .element_ref(&list_ref)
                .test_id("command-palette-list")
                .w_full()
                .min_h(px(0.0))
                .flex_shrink(1.0)
                .p(px(PALETTE_PAD))
                .on_layout(move |b: &Bounds<Points>| list_h.set(b.size.height.0))
                .on_scroll(move |e: &ScrollEvent| list_y.set(e.offset.y.0))
                .child(dynamic(move || {
                  let p_in = palette(dark_mode.get());
                  let q = query.get();
                  let items = build_palette_entries(
                    &q,
                    &tree_list.borrow(),
                    &cb_list,
                    &br_list,
                    ext_cmds.as_ref(),
                  );
                  item_count.set(items.len());
                  let sel = active_idx.get().min(items.len().saturating_sub(1));
                  let mut col = view()
                    .w_full()
                    .gap(px(2.0))
                    .on_layout(move |b: &Bounds<Points>| rows_h.set(b.size.height.0));
                  if items.is_empty() {
                    col = col.child(
                      view()
                        .w_full()
                        .py(px(28.0))
                        .items_center()
                        .justify_center()
                        .child(
                          text("未找到匹配的页面或命令")
                            .text_size(px(12.5))
                            .text_color(p_in.text_muted),
                        ),
                    );
                    return col;
                  }
                  for (i, item) in items.into_iter().enumerate() {
                    let is_sel = i == sel;
                    let run_cb = item.run.clone();
                    let tid = format!("cmd-palette-item-{}", item.id);
                    col = col.child(
                      button()
                        .test_id(&tid)
                        .w_full()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(7.0))
                        .bg(if is_sel {
                          p_in.accent_soft
                        } else {
                          p_in.surface_overlay
                        })
                        .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .on_press(move || {
                          open.set(false);
                          run_cb();
                        })
                        .child(
                          view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .child(text(item.icon).text_size(px(14.0)))
                            .child(
                              view()
                                .flex_1()
                                .min_w(px(0.0))
                                .child(
                                  text(item.title)
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if is_sel {
                                      p_in.accent
                                    } else {
                                      p_in.text_primary
                                    })
                                    .truncate(),
                                )
                                .child(
                                  text(item.subtitle)
                                    .text_size(px(11.0))
                                    .text_color(p_in.text_muted)
                                    .truncate(),
                                ),
                            ),
                        )
                        .child(
                          view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .flex_shrink_0()
                            .child(
                              view()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(4.0))
                                .bg(p_in.surface_sunken)
                                .child(
                                  text(item.group)
                                    .text_size(px(10.0))
                                    .text_color(p_in.text_faint),
                                ),
                            )
                            .child(when(
                              move || !item.shortcut.is_empty(),
                              move || {
                                text(item.shortcut)
                                  .text_size(px(10.5))
                                  .text_color(p_in.text_muted)
                              },
                            )),
                        ),
                    );
                  }
                  col
                })),
            ),
        )
    },
  )
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn keyboard_selection_scrolls_only_as_far_as_the_row_needs() {
    // Ten 40pt rows in a 136pt view (120pt of rows and its padding).
    let show = |idx, offset| offset_showing_row(idx, 10, 400.0, 136.0, offset);
    assert_eq!(show(2, 0.0), 0.0);
    assert_eq!(show(3, 0.0), 40.0);
    assert_eq!(show(9, 40.0), 280.0);
    assert_eq!(show(8, 280.0), 280.0);
    assert_eq!(show(1, 280.0), 40.0);
    assert_eq!(show(0, 40.0), 0.0);
  }

  #[test]
  fn fuzzy_match_ranks_exact_prefix_substring_and_subsequence_cleanly() {
    let s_exact = score_fuzzy_match("关系图", "关系图").unwrap();
    let s_prefix = score_fuzzy_match("关系", "关系图谱").unwrap();
    let s_sub = score_fuzzy_match("关系", "打开知识关系图").unwrap();
    let s_seq = score_fuzzy_match("开图", "打开知识关系图").unwrap();
    assert!(s_exact > s_prefix);
    assert!(s_prefix > s_sub);
    assert!(s_sub > s_seq);
    assert!(score_fuzzy_match("不存在的词", "打开知识关系图").is_none());
  }
}
