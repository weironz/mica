//! Page Template Library (内置高频模板 + 用户自定义模板持久化与管理):
//! - 4 built-in templates: 会议纪要, 工作周报, 读书笔记, 技术方案 RFC
//! - User custom templates persisted in `VaultStore` preferences (`userPageTemplatesV1`)
//! - Interactive gallery modal with live Markdown preview, category filter,
//!   one-click "使用此模板创建", and custom template deletion
//! - "存为模板" action exposed from page `⋯` menu, sidebar context menu, and
//!   overview card/list `⋯` menu.

use crate::i18n::{t, text, ui};
use crate::mica_theme::tr;
use std::rc::Rc;

use mica_client::storage::VaultStore;
use nsh_base::{button, input};
use nsh_core::{
  element::{KeyOptions, on_key_with},
  geometry::{px, relative},
  keymap::When,
  prelude::*,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::mica_theme::palette;

pub const USER_TEMPLATES_PREF_KEY: &str = "userPageTemplatesV1";

/// Ambient callback to open the Page Template Library modal from menus without
/// prop-drilling through `AppMenuCallbacks` or `AccountMenuState`.
#[derive(Clone)]
pub struct OpenTemplatesAction(pub Rc<dyn Fn(Option<Uuid>)>);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageTemplate {
  pub id: String,
  pub name: String,
  pub category: String,
  pub icon: String,
  pub description: String,
  pub markdown: String,
  #[serde(default)]
  pub builtin: bool,
}

/// Curated out-of-the-box templates ready on first launch.
pub fn builtin_templates() -> Vec<PageTemplate> {
  vec![
    PageTemplate {
      id: "builtin-meeting-notes".into(),
      name: t!("会议纪要").into(),
      category: t!("工作协作").into(),
      icon: "📝".into(),
      description: t!("包含时间、参会人、核心议题与可勾选跟进待办").into(),
      markdown: tr(
        concat!(
          "## 会议信息\n\n",
          "- **时间**：2026-12-13 10:00\n",
          "- **参会人**：@主持人、@参会成员\n",
          "- **会议目标**：明确阶段结论与行动项\n\n",
          "## 议题讨论\n\n",
          "1. 背景与现状同步\n",
          "2. 关键方案权衡与拍板结论\n\n",
          "## 行动项（Action Items）\n\n",
          "- [ ] 整理会议结论并同步相关方\n",
          "- [ ] 跟进核心阻塞项并确认截止时间\n",
          "- [ ] 预约下次复盘评审\n"
        ),
        concat!(
          "## Meeting details\n\n",
          "- **When**: 2026-12-13 10:00\n",
          "- **Attendees**: @host, @attendees\n",
          "- **Goal**: Agree on conclusions and action items\n\n",
          "## Discussion\n\n",
          "1. Background and current state\n",
          "2. Key trade-offs and decisions\n\n",
          "## Action items\n\n",
          "- [ ] Write up the conclusions and share them\n",
          "- [ ] Follow up on the main blocker and confirm a due date\n",
          "- [ ] Schedule the next review\n"
        ),
      )
      .into(),
      builtin: true,
    },
    PageTemplate {
      id: "builtin-weekly-report".into(),
      name: t!("工作周报").into(),
      category: t!("工作协作").into(),
      icon: "📅".into(),
      description: t!("按本周成果、下周计划与风险阻塞结构化沉淀").into(),
      markdown: tr(
        concat!(
          "## 本周核心进展\n\n",
          "- [x] 完成本周核心里程碑交付\n",
          "- [x] 修复关键线上问题并补齐回归验证\n\n",
          "## 下周重点计划\n\n",
          "- [ ] 推进下一阶段核心特性开发\n",
          "- [ ] 组织跨团队接口对齐与压测\n\n",
          "## 风险与需要支持\n\n",
          "> 如有资源、依赖或排期风险，请在此提前标注并明确期望支持人。\n"
        ),
        concat!(
          "## Progress this week\n\n",
          "- [x] Delivered this week's main milestone\n",
          "- [x] Fixed the key production issue and added regression tests\n\n",
          "## Plans for next week\n\n",
          "- [ ] Move the next core feature forward\n",
          "- [ ] Align interfaces across teams and run load tests\n\n",
          "## Risks and support needed\n\n",
          "> Flag resource, dependency or schedule risks early, and say who can help.\n"
        ),
      )
      .into(),
      builtin: true,
    },
    PageTemplate {
      id: "builtin-reading-notes".into(),
      name: t!("读书笔记").into(),
      category: t!("知识沉淀").into(),
      icon: "📚".into(),
      description: t!("记录书目信息、核心观点、金句摘录与个人行动启发").into(),
      markdown: tr(
        concat!(
          "| 属性 | 内容 |\n",
          "| --- | --- |\n",
          "| 书名 / 作者 | 《书名》 · 作者 |\n",
          "| 阅读状态 | 进行中 |\n",
          "| 推荐指数 | ★★★★☆ |\n\n",
          "## 核心观点\n\n",
          "- 观点一：用自己的话提炼作者最关键的论证逻辑\n",
          "- 观点二：与既有认知框架的连接或冲突\n\n",
          "## 金句摘录\n\n",
          "> 在此摘录值得反复回看的原文段落。\n\n",
          "## 行动启发\n\n",
          "- [ ] 将其中一个方法应用到下周的实际工作中\n"
        ),
        concat!(
          "| Property | Value |\n",
          "| --- | --- |\n",
          "| Title / author | Title · Author |\n",
          "| Status | Reading |\n",
          "| Rating | ★★★★☆ |\n\n",
          "## Key ideas\n\n",
          "- Idea 1: the author's central argument, in your own words\n",
          "- Idea 2: how it connects or conflicts with what you already think\n\n",
          "## Quotes\n\n",
          "> Passages worth coming back to.\n\n",
          "## What to do with it\n\n",
          "- [ ] Apply one method from the book at work next week\n"
        ),
      )
      .into(),
      builtin: true,
    },
    PageTemplate {
      id: "builtin-tech-spec".into(),
      name: t!("技术方案 RFC").into(),
      category: t!("工程研发").into(),
      icon: "🧩".into(),
      description: t!("覆盖背景目标、架构设计、接口模型与回滚策略").into(),
      markdown: tr(
        concat!(
          "## 1. 背景与目标\n\n",
          "- **问题陈述**：说明当前痛点与量化指标\n",
          "- **非目标（Non-Goals）**：明确本期不做边界\n\n",
          "## 2. 方案设计\n\n",
          "```text\n",
          "Client -> API Gateway -> Core Service -> Storage\n",
          "```\n\n",
          "### 关键取舍\n\n",
          "- 为什么选择当前方案而非备选方案\n\n",
          "## 3. 验证与回滚计划\n\n",
          "- [ ] 单元与集成回归测试覆盖\n",
          "- [ ] 灰度发布观察指标与一键回滚开关\n"
        ),
        concat!(
          "## 1. Background and goals\n\n",
          "- **Problem**: the pain point today, with numbers\n",
          "- **Non-goals**: what this work leaves out\n\n",
          "## 2. Design\n\n",
          "```text\n",
          "Client -> API Gateway -> Core Service -> Storage\n",
          "```\n\n",
          "### Key trade-offs\n\n",
          "- Why this design over the alternatives\n\n",
          "## 3. Verification and rollback\n\n",
          "- [ ] Unit and integration regression tests\n",
          "- [ ] Metrics to watch during rollout, and a one-step rollback switch\n"
        ),
      )
      .into(),
      builtin: true,
    },
  ]
}

/// Load persisted custom user templates from `VaultStore`.
pub fn load_user_templates(vault: &VaultStore) -> Vec<PageTemplate> {
  let Some(raw) = vault.get_pref(USER_TEMPLATES_PREF_KEY) else {
    return Vec::new();
  };
  let mut list: Vec<PageTemplate> = serde_json::from_str(&raw).unwrap_or_default();
  for t in &mut list {
    t.builtin = false;
  }
  list
}

fn persist_user_templates(vault: &VaultStore, list: &[PageTemplate]) {
  if let Ok(json) = serde_json::to_string(list) {
    let _ = vault.set_pref(USER_TEMPLATES_PREF_KEY, &json);
  }
}

/// Save a page as a custom user template (replaces if an identical custom name
/// already exists so re-saving a refined template stays tidy).
pub fn save_user_template(vault: &VaultStore, title: &str, markdown: &str) -> PageTemplate {
  let clean_name = if title.trim().is_empty() {
    t!("自定义模板").to_string()
  } else {
    title.trim().to_string()
  };
  let preview_desc: String = markdown
    .lines()
    .map(|l| l.trim().trim_start_matches('#').trim())
    .find(|l| !l.is_empty())
    .map(|s| s.chars().take(48).collect())
    .unwrap_or_else(|| t!("用户自定义页面模板").to_string());

  let mut existing = load_user_templates(vault);
  let tpl = PageTemplate {
    id: format!("user-{}", Uuid::new_v4()),
    name: clean_name.clone(),
    category: t!("我的模板").into(),
    icon: "✨".into(),
    description: preview_desc,
    markdown: markdown.to_string(),
    builtin: false,
  };
  if let Some(pos) = existing.iter().position(|t| t.name == clean_name) {
    let prev_id = existing[pos].id.clone();
    let mut updated = tpl.clone();
    updated.id = prev_id;
    existing[pos] = updated.clone();
    persist_user_templates(vault, &existing);
    updated
  } else {
    existing.insert(0, tpl.clone());
    persist_user_templates(vault, &existing);
    tpl
  }
}

/// Remove a custom template by ID. Built-in templates are immutable.
pub fn delete_user_template(vault: &VaultStore, template_id: &str) -> bool {
  let mut existing = load_user_templates(vault);
  let before = existing.len();
  existing.retain(|t| t.id != template_id);
  if existing.len() != before {
    persist_user_templates(vault, &existing);
    true
  } else {
    false
  }
}

/// Combine custom user templates (shown first) with built-in templates.
pub fn all_templates(user_templates: &[PageTemplate]) -> Vec<PageTemplate> {
  let mut out = Vec::with_capacity(user_templates.len() + 4);
  out.extend(user_templates.iter().cloned());
  out.extend(builtin_templates());
  out
}

/// Reactive state controlling the Page Template Library modal.
#[derive(Clone, Copy)]
pub struct TemplateLibraryState {
  pub open: Signal<bool>,
  /// Optional target folder when opened via a folder's "从模板新建子页面".
  pub target_folder: Signal<Option<Uuid>>,
  pub user_templates: Signal<Vec<PageTemplate>>,
  pub selected_id: Signal<String>,
  pub filter_query: Signal<String>,
}

impl TemplateLibraryState {
  pub fn new(vault: &VaultStore) -> Self {
    let users = load_user_templates(vault);
    let initial_id = users
      .first()
      .map(|t| t.id.clone())
      .unwrap_or_else(|| "builtin-meeting-notes".to_string());
    Self {
      open: signal(false),
      target_folder: signal(None),
      user_templates: signal(users),
      selected_id: signal(initial_id),
      filter_query: signal(String::new()),
    }
  }

  pub fn open_gallery(&self, folder_id: Option<Uuid>) {
    self.target_folder.set(folder_id);
    self.filter_query.set(String::new());
    let users = self.user_templates.get_untracked();
    let list = all_templates(&users);
    if !list
      .iter()
      .any(|t| t.id == self.selected_id.get_untracked())
      && let Some(first) = list.first()
    {
      self.selected_id.set(first.id.clone());
    }
    self.open.set(true);
  }

  pub fn save_current_as_template(
    &self,
    vault: &VaultStore,
    title: &str,
    markdown: &str,
  ) -> PageTemplate {
    let saved = save_user_template(vault, title, markdown);
    self.user_templates.set(load_user_templates(vault));
    self.selected_id.set(saved.id.clone());
    saved
  }

  pub fn delete_custom(&self, vault: &VaultStore, id: &str) {
    if delete_user_template(vault, id) {
      let users = load_user_templates(vault);
      let list = all_templates(&users);
      self.user_templates.set(users);
      if self.selected_id.get_untracked() == id
        && let Some(first) = list.first()
      {
        self.selected_id.set(first.id.clone());
      }
    }
  }
}

/// Modal dialog for browsing built-in + custom templates and creating a new page from one.
pub fn template_picker_modal(
  state: TemplateLibraryState,
  vault: Rc<VaultStore>,
  dark_mode: Signal<bool>,
  on_create_from_template: Rc<dyn Fn(String, String, Option<Uuid>)>,
) -> impl IntoElement {
  when(
    move || state.open.get(),
    move || {
      let vault_del = vault.clone();
      let on_create = on_create_from_template.clone();
      on_key_with(
        "escape",
        KeyOptions {
          when: When::Always,
          ..KeyOptions::default()
        },
        move |_| state.open.set(false),
      );
      let p = palette(dark_mode.get());
      view()
        .test_id("template-picker-modal")
        .absolute()
        .inset_0()
        .z_index(80)
        .bg(p.backdrop)
        .items_center()
        .justify_center()
        .p(px(16.0))
        .child(
          view()
            .w(px(760.0))
            .max_w(relative(0.96))
            .h(px(520.0))
            .max_h(relative(0.90))
            .rounded(px(12.0))
            .border_1()
            .border_color(p.border_normal)
            .bg(p.surface_overlay)
            .shadow_lg()
            .overflow_hidden()
            .child(
              // Modal Header
              view()
                .w_full()
                .h(px(48.0))
                .px(px(16.0))
                .border_b_1()
                .border_color(p.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                  view()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                      text("✨ 页面模板库")
                        .text_size(px(14.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary),
                    )
                    .child(
                      text("选择内置或自定义模板快速创建页面")
                        .text_size(px(12.0))
                        .text_color(p.text_muted),
                    ),
                )
                .child(
                  button()
                    .test_id("template-picker-close-btn")
                    .w(px(28.0))
                    .h(px(28.0))
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                    .on_press(move || state.open.set(false))
                    .child(text("×").text_size(px(16.0)).text_color(p.text_muted)),
                ),
            )
            .child(
              // Body: left searchable list + right live preview
              view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .flex_row()
                .child(
                  // Left column
                  view()
                    .w(px(268.0))
                    .h_full()
                    .border_r_1()
                    .border_color(p.border_subtle)
                    .bg(p.surface_sunken)
                    .p(px(10.0))
                    .gap(px(8.0))
                    .child(
                      input()
                        .test_id("template-search-input")
                        .placeholder(ui("搜索模板名称或分类…"))
                        .w_full()
                        .h(px(30.0))
                        .px(px(10.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(p.border_normal)
                        .bg(p.surface_base)
                        .text_size(px(12.0))
                        .text_color(p.text_primary)
                        .value(move || state.filter_query.get())
                        .on_change(move |v: &str| state.filter_query.set(v.to_owned())),
                    )
                    .child(scroll().flex_1().min_h(px(0.0)).w_full().child(dynamic({
                      let v_del = vault_del.clone();
                      move || {
                        let p_in = palette(dark_mode.get());
                        let q = state.filter_query.get().trim().to_lowercase();
                        let users = state.user_templates.get();
                        let sel_id = state.selected_id.get();
                        let items: Vec<PageTemplate> = all_templates(&users)
                          .into_iter()
                          .filter(|t| {
                            q.is_empty()
                              || t.name.to_lowercase().contains(&q)
                              || t.category.to_lowercase().contains(&q)
                              || t.description.to_lowercase().contains(&q)
                          })
                          .collect();
                        let mut col = view().w_full().gap(px(4.0));
                        if items.is_empty() {
                          col = col.child(
                            text("未找到匹配的模板")
                              .text_size(px(12.0))
                              .text_color(p_in.text_muted)
                              .p(px(8.0)),
                          );
                        }
                        for (idx, tpl) in items.into_iter().enumerate() {
                          let is_sel = tpl.id == sel_id;
                          let id_sel = tpl.id.clone();
                          let id_del = tpl.id.clone();
                          let v_del_row = v_del.clone();
                          let mut row = view()
                            .w_full()
                            .px(px(8.0))
                            .py(px(7.0))
                            .rounded(px(7.0))
                            .bg(if is_sel {
                              p_in.surface_base
                            } else {
                              p_in.surface_sunken
                            })
                            .border_1()
                            .border_color(if is_sel {
                              p_in.accent
                            } else {
                              p_in.surface_sunken
                            })
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                              button()
                                .test_id(&format!("template-item-{idx}"))
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .on_press(move || state.selected_id.set(id_sel.clone()))
                                .child(text(tpl.icon.clone()).text_size(px(15.0)))
                                .child(
                                  view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .child(
                                      text(tpl.name.clone())
                                        .text_size(px(12.5))
                                        .font_weight(if is_sel {
                                          FontWeight::SEMIBOLD
                                        } else {
                                          FontWeight::MEDIUM
                                        })
                                        .text_color(p_in.text_primary)
                                        .truncate(),
                                    )
                                    .child(
                                      text(tpl.category.clone())
                                        .text_size(px(10.5))
                                        .text_color(p_in.text_muted)
                                        .truncate(),
                                    ),
                                ),
                            );
                          if !tpl.builtin {
                            row = row.child(
                              button()
                                .test_id(&format!("template-delete-{idx}"))
                                .w(px(22.0))
                                .h(px(22.0))
                                .items_center()
                                .justify_center()
                                .rounded(px(4.0))
                                .hover(move |s| {
                                  s.bg(palette(dark_mode.get_untracked()).surface_hover)
                                })
                                .on_press(move || {
                                  state.delete_custom(&v_del_row, &id_del);
                                })
                                .child(text("×").text_size(px(13.0)).text_color(p_in.danger)),
                            );
                          }
                          col = col.child(row);
                        }
                        col
                      }
                    }))),
                )
                .child(
                  // Right preview & apply pane
                  view()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .p(px(16.0))
                    .gap(px(12.0))
                    .child(dynamic(move || {
                      let p_in = palette(dark_mode.get());
                      let users = state.user_templates.get();
                      let list = all_templates(&users);
                      let sel_id = state.selected_id.get();
                      let active = list
                        .iter()
                        .find(|t| t.id == sel_id)
                        .or_else(|| list.first())
                        .cloned();
                      let Some(tpl) = active else {
                        return view()
                          .flex_1()
                          .items_center()
                          .justify_center()
                          .child(text("暂无模板").text_color(p_in.text_muted))
                          .into_element();
                      };
                      let on_c = on_create.clone();
                      let apply_title = tpl.name.clone();
                      let apply_md = tpl.markdown.clone();
                      view()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .gap(px(10.0))
                        .child(
                          view()
                            .w_full()
                            .gap(px(4.0))
                            .child(
                              view()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(text(tpl.icon.clone()).text_size(px(18.0)))
                                .child(
                                  text(tpl.name.clone())
                                    .test_id("template-preview-title")
                                    .text_size(px(16.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p_in.text_primary),
                                )
                                .child(
                                  view()
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .bg(p_in.surface_sunken)
                                    .child(
                                      text(if tpl.builtin { "内置" } else { "自定义" })
                                        .text_size(px(10.5))
                                        .text_color(p_in.text_muted),
                                    ),
                                ),
                            )
                            .child(
                              text(tpl.description.clone())
                                .text_size(px(12.0))
                                .text_color(p_in.text_muted),
                            ),
                        )
                        .child(
                          scroll()
                            .flex_1()
                            .min_h(px(0.0))
                            .w_full()
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(p_in.border_subtle)
                            .bg(p_in.surface_sunken)
                            .p(px(12.0))
                            .child(
                              text(tpl.markdown.clone())
                                .test_id("template-preview-body")
                                .text_size(px(12.5))
                                .text_color(p_in.text_primary),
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
                                .px(px(12.0))
                                .h(px(32.0))
                                .items_center()
                                .justify_center()
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(p_in.border_normal)
                                .bg(p_in.surface_base)
                                .on_press(move || state.open.set(false))
                                .child(
                                  text("取消")
                                    .text_size(px(12.5))
                                    .text_color(p_in.text_primary),
                                ),
                            )
                            .child(
                              button()
                                .test_id("template-apply-btn")
                                .px(px(14.0))
                                .h(px(32.0))
                                .items_center()
                                .justify_center()
                                .rounded(px(6.0))
                                .bg(p_in.accent)
                                .on_press(move || {
                                  let folder = state.target_folder.get_untracked();
                                  state.open.set(false);
                                  on_c(apply_title.clone(), apply_md.clone(), folder);
                                })
                                .child(
                                  text("使用此模板创建")
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p_in.on_primary),
                                ),
                            ),
                        )
                        .into_element()
                    })),
                ),
            ),
        )
    },
  )
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn builtin_and_custom_templates_persist_replace_and_delete_cleanly() {
    let vault = VaultStore::in_memory();
    assert_eq!(builtin_templates().len(), 4);
    assert!(load_user_templates(&vault).is_empty());

    let t1 = save_user_template(&vault, "项目复盘", "## 背景\n\n- [ ] 复盘总结\n");
    assert!(!t1.builtin);
    assert_eq!(t1.name, "项目复盘");
    assert_eq!(load_user_templates(&vault).len(), 1);

    // Re-saving same custom template name replaces in place without duplicates.
    let t1_v2 = save_user_template(&vault, "项目复盘", "## 更新版复盘\n");
    assert_eq!(t1_v2.id, t1.id);
    assert_eq!(load_user_templates(&vault).len(), 1);
    assert!(
      load_user_templates(&vault)[0]
        .markdown
        .contains("更新版复盘")
    );

    // Combined list shows custom templates first, followed by 4 builtins.
    let combined = all_templates(&load_user_templates(&vault));
    assert_eq!(combined.len(), 5);
    assert_eq!(combined[0].name, "项目复盘");

    assert!(delete_user_template(&vault, &t1.id));
    assert!(load_user_templates(&vault).is_empty());
    assert!(!delete_user_template(&vault, "builtin-meeting-notes"));
  }
}
