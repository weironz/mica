//! Workspace-Level AI Knowledge Q&A (RAG with Clickable Source Citations):
//! - Scope switcher: `整个工作区` vs `当前文件夹`
//! - Pure-Rust local retrieval engine (`retrieve_relevant_sources`) scoring
//!   titles + body paragraphs (CJK bigrams + Latin tokens) to assemble grounded
//!   numbered citations `[1]`, `[2]`, …
//! - Calls configured Cloud AI (`CloudConnector::stream_ai_prompt`) when signed
//!   in, with graceful local excerpt summary fallback when offline/unconfigured
//! - **Hard E2EE zero-knowledge boundary**: strictly blocks sending plaintext
//!   to any cloud/third-party AI service when the active workspace is `e2ee_v1`.

use std::{
  cell::RefCell,
  collections::{HashMap, HashSet},
  rc::Rc,
};

use mica_api_types::View;
use mica_client::{PageTreeModel, storage::VaultStore};
use nsh_base::{button, input};
use nsh_core::{
  SubmitBehavior,
  geometry::{px, relative},
  prelude::*,
};
use uuid::Uuid;

use crate::{
  e2ee_views::E2eeAppState, mica_theme::palette, net::CloudConnector,
  tags::split_front_matter_and_body,
};

const K_WORKSPACE_QA_SYSTEM: &str = "你是 Mica 知识库问答助手。请严格基于下方提供的编号参考资料回答用户问题，\
并在相关句末使用 [1]、[2] 等编号标注来源。若参考资料未覆盖问题，请如实说明未在知识库中找到相关记录，禁止编造。";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QaScope {
  Workspace,
  CurrentFolder,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QaCitation {
  pub index: usize,
  pub doc_id: Uuid,
  pub title: String,
  pub excerpt: String,
  pub score: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QaTurn {
  pub question: String,
  pub answer: String,
  pub citations: Vec<QaCitation>,
  pub is_local_fallback: bool,
}

/// Tokenize a query into normalized Latin words + CJK character/bigram terms.
pub fn tokenize_query(raw: &str) -> Vec<String> {
  let mut terms: Vec<String> = Vec::new();
  let mut seen: HashSet<String> = HashSet::new();
  let mut latin_buf = String::new();
  let mut cjk_chars: Vec<char> = Vec::new();

  let flush_latin = |buf: &mut String, terms: &mut Vec<String>, seen: &mut HashSet<String>| {
    if buf.len() >= 2 {
      let low = buf.to_lowercase();
      if seen.insert(low.clone()) {
        terms.push(low);
      }
    }
    buf.clear();
  };
  let flush_cjk = |chars: &mut Vec<char>, terms: &mut Vec<String>, seen: &mut HashSet<String>| {
    if chars.len() == 1 {
      let s: String = chars.iter().collect();
      if seen.insert(s.clone()) {
        terms.push(s);
      }
    } else if chars.len() >= 2 {
      for win in chars.windows(2) {
        let s: String = win.iter().collect();
        if seen.insert(s.clone()) {
          terms.push(s);
        }
      }
    }
    chars.clear();
  };

  for ch in raw.chars() {
    if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
      flush_cjk(&mut cjk_chars, &mut terms, &mut seen);
      latin_buf.push(ch);
    } else if ('\u{4E00}'..='\u{9FFF}').contains(&ch) {
      flush_latin(&mut latin_buf, &mut terms, &mut seen);
      cjk_chars.push(ch);
    } else {
      flush_latin(&mut latin_buf, &mut terms, &mut seen);
      flush_cjk(&mut cjk_chars, &mut terms, &mut seen);
    }
  }
  flush_latin(&mut latin_buf, &mut terms, &mut seen);
  flush_cjk(&mut cjk_chars, &mut terms, &mut seen);
  terms
}

fn collect_folder_descendants(views: &[View], folder_id: Uuid) -> HashSet<Uuid> {
  let mut allowed = HashSet::new();
  allowed.insert(folder_id);
  let mut changed = true;
  while changed {
    changed = false;
    for v in views {
      if !v.is_deleted
        && let Some(pid) = v.parent_view_id
        && allowed.contains(&pid)
        && allowed.insert(v.id)
      {
        changed = true;
      }
    }
  }
  allowed
}

/// Pure-Rust local RAG retriever selecting Top-K relevant pages & best excerpts.
pub fn retrieve_relevant_sources(
  question: &str,
  views: &[View],
  docs: &HashMap<Uuid, String>,
  folder_filter: Option<Uuid>,
  limit: usize,
) -> Vec<QaCitation> {
  let terms = tokenize_query(question);
  if terms.is_empty() {
    return Vec::new();
  }
  let folder_views = folder_filter.map(|fid| collect_folder_descendants(views, fid));
  let mut seen_docs: HashSet<Uuid> = HashSet::new();
  let mut scored: Vec<(u32, Uuid, String, String)> = Vec::new();

  for v in views {
    if v.object_type == "folder" || v.is_deleted || !seen_docs.insert(v.object_id) {
      continue;
    }
    if let Some(ref allowed) = folder_views
      && !allowed.contains(&v.id)
    {
      continue;
    }
    let title = if v.name.trim().is_empty() {
      "未命名".to_string()
    } else {
      v.name.clone()
    };
    let md = docs.get(&v.object_id).map(String::as_str).unwrap_or("");
    let (_, body) = split_front_matter_and_body(md);
    let title_l = title.to_lowercase();
    let body_l = body.to_lowercase();

    let mut score = 0u32;
    for t in &terms {
      if title_l.contains(t) {
        score += 30;
      }
      let hits = body_l.matches(t.as_str()).count().min(6) as u32;
      score += hits * 6;
    }
    if score == 0 {
      continue;
    }

    // Pick the paragraph/line with highest term overlap as the grounded excerpt.
    let best_excerpt = body
      .split("\n\n")
      .map(str::trim)
      .filter(|p| !p.is_empty())
      .max_by_key(|para| {
        let pl = para.to_lowercase();
        terms
          .iter()
          .map(|t| pl.matches(t.as_str()).count())
          .sum::<usize>()
      })
      .map(|p| p.replace('\n', " ").chars().take(220).collect::<String>())
      .unwrap_or_else(|| title.clone());

    scored.push((score, v.object_id, title, best_excerpt));
  }

  scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.cmp(&b.2)));
  scored
    .into_iter()
    .take(limit)
    .enumerate()
    .map(|(i, (score, doc_id, title, excerpt))| QaCitation {
      index: i + 1,
      doc_id,
      title,
      excerpt,
      score,
    })
    .collect()
}

/// Build the grounded user prompt with numbered source excerpts.
pub fn build_rag_prompt(question: &str, sources: &[QaCitation]) -> String {
  let mut ctx = String::from("以下是从当前知识库检索到的参考资料：\n\n");
  for s in sources {
    ctx.push_str(&format!("[{}] 《{}》\n{}\n\n", s.index, s.title, s.excerpt));
  }
  ctx.push_str(&format!(
    "用户问题：{question}\n请结合上述资料作答，并标注引用编号。"
  ));
  ctx
}

fn build_local_fallback_answer(
  question: &str,
  sources: &[QaCitation],
  reason: Option<&str>,
) -> String {
  if sources.is_empty() {
    return format!(
      "未在当前范围内检索到与「{question}」直接相关的页面内容，可尝试更换关键词或切换至「整个工作区」范围。"
    );
  }
  let mut out = String::new();
  if let Some(r) = reason {
    out.push_str(&format!("（{r}，以下为本地检索命中的相关依据）\n\n"));
  }
  for s in sources {
    out.push_str(&format!("[{}] 《{}》：{}\n", s.index, s.title, s.excerpt));
  }
  out
}

/// Reactive state & wiring for the Workspace AI Knowledge Q&A modal.
#[derive(Clone)]
pub struct WorkspaceAiQaState {
  pub open: Signal<bool>,
  pub scope: Signal<QaScope>,
  pub question: Signal<String>,
  pub busy: Signal<bool>,
  pub turns: Signal<Vec<QaTurn>>,
}

impl Default for WorkspaceAiQaState {
  fn default() -> Self {
    Self::new()
  }
}

impl WorkspaceAiQaState {
  pub fn new() -> Self {
    Self {
      open: signal(false),
      scope: signal(QaScope::Workspace),
      question: signal(String::new()),
      busy: signal(false),
      turns: signal(Vec::new()),
    }
  }
}

pub struct WorkspaceAiQaProps {
  pub state: WorkspaceAiQaState,
  pub app_owner: Owner,
  pub tree: Rc<RefCell<PageTreeModel>>,
  pub docs_store: Rc<RefCell<HashMap<Uuid, String>>>,
  pub vault: Rc<VaultStore>,
  pub cloud_connector: Rc<RefCell<CloudConnector>>,
  pub e2ee_state: E2eeAppState,
  pub active_origin: Signal<String>,
  pub active_workspace_id: Signal<Uuid>,
  pub overview_folder: Signal<Option<Uuid>>,
  pub is_cloud_signed_in: Signal<bool>,
  pub dark_mode: Signal<bool>,
  pub on_open_doc: Rc<dyn Fn(Uuid, String)>,
}

/// Centered `680×560` Workspace AI Knowledge Q&A modal (`AI 知识库问答`).
pub fn workspace_ai_qa_modal(props: WorkspaceAiQaProps) -> impl IntoElement {
  let req_gen = signal(0u64);
  let state = props.state;
  let dark_mode = props.dark_mode;

  when(
    move || state.open.get(),
    move || {
      let p = palette(dark_mode.get());
      let e2_check = props.e2ee_state.clone();
      let e2_submit = props.e2ee_state.clone();
      let tree_ask = props.tree.clone();
      let docs_ask = props.docs_store.clone();
      let vault_ask = props.vault.clone();
      let cc_ask = props.cloud_connector.clone();
      let app_owner = props.app_owner;
      let active_origin = props.active_origin;
      let active_workspace_id = props.active_workspace_id;
      let overview_folder = props.overview_folder;
      let is_cloud_signed_in = props.is_cloud_signed_in;
      let on_open_doc = props.on_open_doc.clone();

      let submit_question: Rc<dyn Fn()> = Rc::new(move || {
        let ws_id = active_workspace_id.get_untracked();
        // Hard zero-knowledge boundary: NEVER send E2EE workspace plaintext to remote AI.
        if e2_submit.is_workspace_encrypted(ws_id) {
          return;
        }
        let q = state.question.get_untracked().trim().to_string();
        if q.is_empty() || state.busy.get_untracked() {
          return;
        }
        let orig = active_origin.get_untracked();
        let scope = state.scope.get_untracked();
        let folder_id = if scope == QaScope::CurrentFolder {
          overview_folder.get_untracked()
        } else {
          None
        };

        let views: Vec<View> = tree_ask
          .borrow()
          .all_live_rows()
          .into_iter()
          .filter_map(|r| tree_ask.borrow().get(r.view_id).cloned())
          .collect();
        let mut docs_map = docs_ask.borrow().clone();
        for v in &views {
          if v.object_type != "folder"
            && !docs_map.contains_key(&v.object_id)
            && let Some(md) = vault_ask.load_markdown(&orig, v.object_id)
          {
            docs_map.insert(v.object_id, md);
          }
        }

        let citations = retrieve_relevant_sources(&q, &views, &docs_map, folder_id, 5);
        state.question.set(String::new());

        if !is_cloud_signed_in.get_untracked() {
          let ans = build_local_fallback_answer(&q, &citations, Some("未登录云端 AI 服务"));
          state.turns.update(|list| {
            list.push(QaTurn {
              question: q,
              answer: ans,
              citations,
              is_local_fallback: true,
            });
          });
          return;
        }

        if citations.is_empty() {
          let ans = build_local_fallback_answer(&q, &citations, None);
          state.turns.update(|list| {
            list.push(QaTurn {
              question: q,
              answer: ans,
              citations,
              is_local_fallback: true,
            });
          });
          return;
        }

        let epoch = req_gen.get_untracked().wrapping_add(1);
        req_gen.set(epoch);
        state.busy.set(true);
        let rag_prompt = build_rag_prompt(&q, &citations);
        let conn = cc_ask.borrow().clone();
        let orig_snap = orig;
        let ws_snap = ws_id;
        app_owner.run(move || {
          spawn(async move {
            let res = conn
              .stream_ai_prompt(K_WORKSPACE_QA_SYSTEM, &rag_prompt)
              .await;
            if req_gen.get_untracked() != epoch
              || active_origin.get_untracked() != orig_snap
              || active_workspace_id.get_untracked() != ws_snap
            {
              return;
            }
            state.busy.set(false);
            let (answer, is_local_fallback) = match res {
              Ok(text) if !text.trim().is_empty() => (text, false),
              Ok(_) => (
                build_local_fallback_answer(&q, &citations, Some("AI 返回为空")),
                true,
              ),
              Err(err) => (
                build_local_fallback_answer(
                  &q,
                  &citations,
                  Some(&format!("云端 AI 暂不可用：{err}")),
                ),
                true,
              ),
            };
            state.turns.update(|list| {
              list.push(QaTurn {
                question: q,
                answer,
                citations,
                is_local_fallback,
              });
            });
          });
        });
      });
      let submit_enter = submit_question.clone();

      view()
        .test_id("workspace-ai-qa-modal")
        .absolute()
        .inset_0()
        .z_index(82)
        .bg(p.backdrop)
        .items_center()
        .justify_center()
        .p(px(16.0))
        .on_key_down(move |e: &KeyEvent| {
          if e.key == "Escape" {
            state.open.set(false);
          }
        })
        .child(
          view()
            .w(px(680.0))
            .max_w(relative(0.96))
            .h(px(560.0))
            .max_h(relative(0.90))
            .rounded(px(12.0))
            .border_1()
            .border_color(p.border_normal)
            .bg(p.surface_overlay)
            .shadow_lg()
            .overflow_hidden()
            .child(
              // Header
              view()
                .w_full()
                .h(px(48.0))
                .px(px(16.0))
                .border_b_1()
                .border_color(p.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                  view()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                      text("🤖 AI 知识库问答")
                        .text_size(px(14.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary),
                    )
                    .child(dynamic(move || {
                      let p_in = palette(dark_mode.get());
                      let sc = state.scope.get();
                      view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                          button()
                            .test_id("ai-qa-scope-workspace")
                            .px(px(8.0))
                            .h(px(22.0))
                            .rounded(px(999.0))
                            .bg(if sc == QaScope::Workspace {
                              p_in.accent_soft
                            } else {
                              p_in.surface_sunken
                            })
                            .items_center()
                            .justify_center()
                            .on_press(move || state.scope.set(QaScope::Workspace))
                            .child(
                              text("整个工作区")
                                .text_size(px(11.0))
                                .text_color(if sc == QaScope::Workspace {
                                  p_in.accent
                                } else {
                                  p_in.text_muted
                                }),
                            ),
                        )
                        .child(
                          button()
                            .test_id("ai-qa-scope-folder")
                            .px(px(8.0))
                            .h(px(22.0))
                            .rounded(px(999.0))
                            .bg(if sc == QaScope::CurrentFolder {
                              p_in.accent_soft
                            } else {
                              p_in.surface_sunken
                            })
                            .items_center()
                            .justify_center()
                            .on_press(move || state.scope.set(QaScope::CurrentFolder))
                            .child(
                              text("当前文件夹")
                                .text_size(px(11.0))
                                .text_color(if sc == QaScope::CurrentFolder {
                                  p_in.accent
                                } else {
                                  p_in.text_muted
                                }),
                            ),
                        )
                    })),
                )
                .child(
                  button()
                    .test_id("ai-qa-close-btn")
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
            .child(when(
              {
                let e2 = e2_check.clone();
                move || e2.is_workspace_encrypted(active_workspace_id.get())
              },
              move || {
                let p_in = palette(dark_mode.get());
                view()
                  .test_id("ai-qa-e2ee-blocked-banner")
                  .w_full()
                  .p(px(16.0))
                  .bg(p_in.surface_sunken)
                  .border_b_1()
                  .border_color(p_in.danger)
                  .gap(px(4.0))
                  .child(
                    text("🔒 端到端加密工作区已禁用云端 AI 问答")
                      .text_size(px(13.0))
                      .font_weight(FontWeight::SEMIBOLD)
                      .text_color(p_in.danger),
                  )
                  .child(
                    text("为严格守住 e2ee_v1 零知识隐私边界，本工作区内的解密明文禁止发送给任何云端或第三方 AI 服务商。你可以继续使用本地离线搜索与全局 #标签 聚合。")
                      .text_size(px(12.0))
                      .text_color(p_in.text_muted),
                  )
              },
            ))
            .child(
              // Conversation thread
              scroll().flex_1().min_h(px(0.0)).p(px(16.0)).child(dynamic(move || {
                let p_in = palette(dark_mode.get());
                let turns = state.turns.get();
                let busy = state.busy.get();
                let mut col = view().w_full().gap(px(12.0));
                if turns.is_empty() && !busy {
                  col = col.child(
                    view()
                      .w_full()
                      .py(px(48.0))
                      .items_center()
                      .justify_center()
                      .gap(px(6.0))
                      .child(
                        text("向你的整个知识库提问")
                          .text_size(px(14.0))
                          .font_weight(FontWeight::MEDIUM)
                          .text_color(p_in.text_primary),
                      )
                      .child(
                        text("自动检索相关文档片段生成回答，并附带可点击跳转的来源引用卡片。")
                          .text_size(px(12.0))
                          .text_color(p_in.text_muted),
                      ),
                  );
                }
                for (ti, turn) in turns.into_iter().enumerate() {
                  let mut cites_row = view().w_full().flex_row().flex_wrap().gap(px(6.0));
                  for (ci, cite) in turn.citations.into_iter().enumerate() {
                    let open_cb = on_open_doc.clone();
                    let did = cite.doc_id;
                    let title_c = cite.title.clone();
                    cites_row = cites_row.child(
                      button()
                        .test_id(&format!("ai-qa-source-{ti}-{ci}"))
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(p_in.border_normal)
                        .bg(p_in.surface_base)
                        .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                        .on_press(move || {
                          state.open.set(false);
                          open_cb(did, title_c.clone());
                        })
                        .child(
                          text(format!("[{}] {}", cite.index, cite.title))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p_in.accent),
                        ),
                    );
                  }
                  col = col.child(
                    view()
                      .test_id(&format!("ai-qa-turn-{ti}"))
                      .w_full()
                      .p(px(12.0))
                      .rounded(px(10.0))
                      .border_1()
                      .border_color(p_in.border_subtle)
                      .bg(p_in.surface_sunken)
                      .gap(px(8.0))
                      .child(
                        text(format!("Q: {}", turn.question))
                          .text_size(px(13.0))
                          .font_weight(FontWeight::SEMIBOLD)
                          .text_color(p_in.text_primary),
                      )
                      .child(
                        text(turn.answer)
                          .text_size(px(12.5))
                          .text_color(p_in.text_primary),
                      )
                      .child(cites_row),
                  );
                }
                if busy {
                  col = col.child(
                    text("正在检索知识库并生成带来源引用的回答…")
                      .text_size(px(12.0))
                      .text_color(p_in.accent),
                  );
                }
                col
              })),
            )
            .child(
              // Bottom input bar
              view()
                .w_full()
                .p(px(12.0))
                .border_t_1()
                .border_color(p.border_subtle)
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                  input()
                    .test_id("ai-qa-input")
                    .submit_behavior(SubmitBehavior::Submit)
                    .placeholder("输入问题，例如：Mica 支持哪些核心能力？")
                    .flex_1()
                    .h(px(34.0))
                    .px(px(10.0))
                    .rounded(px(7.0))
                    .border_1()
                    .border_color(p.border_normal)
                    .bg(p.surface_sunken)
                    .text_size(px(12.5))
                    .text_color(p.text_primary)
                    .disabled(move || e2_check.is_workspace_encrypted(active_workspace_id.get()))
                    .value(move || state.question.get())
                    .on_change(move |v: &str| state.question.set(v.to_owned()))
                    .on_submit(move |_: &str| submit_enter()),
                )
                .child(
                  button()
                    .test_id("ai-qa-submit-btn")
                    .px(px(14.0))
                    .h(px(34.0))
                    .items_center()
                    .justify_center()
                    .rounded(px(7.0))
                    .bg(p.accent)
                    .on_press(move || submit_question())
                    .child(
                      text("提问")
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.on_primary),
                    ),
                ),
            ),
        )
    },
  )
}

#[cfg(test)]
mod tests {
  use super::*;

  fn make_view(id: Uuid, parent: Option<Uuid>, name: &str, is_folder: bool) -> View {
    View {
      id,
      workspace_id: Uuid::nil(),
      parent_view_id: parent,
      object_id: id,
      object_type: if is_folder { "folder" } else { "page" }.to_string(),
      name: name.to_string(),
      icon: None,
      position: "a0".to_string(),
      is_deleted: false,
      created_by: Uuid::nil(),
      created_at: chrono::Utc::now(),
      updated_at: chrono::Utc::now(),
      state_bytes: None,
      encrypted_meta: None,
    }
  }

  #[test]
  fn retrieve_relevant_sources_ranks_title_and_body_and_respects_folder_scope() {
    let f1 = Uuid::new_v4();
    let d1 = Uuid::new_v4();
    let d2 = Uuid::new_v4();
    let views = vec![
      make_view(f1, None, "研发", true),
      make_view(d1, Some(f1), "CRDT 同步架构", false),
      make_view(d2, None, "日常采购清单", false),
    ];
    let mut docs = HashMap::new();
    docs.insert(
      d1,
      "Mica 采用 yrs CRDT 实现离线优先实时同步，支持断线重连合并。".to_string(),
    );
    docs.insert(d2, "牛奶、面包、咖啡豆。".to_string());

    let res = retrieve_relevant_sources("CRDT 同步是怎么实现的", &views, &docs, None, 5);
    assert_eq!(res.len(), 1);
    assert_eq!(res[0].doc_id, d1);
    assert_eq!(res[0].index, 1);
    assert!(res[0].excerpt.contains("yrs CRDT"));

    // Folder scope excludes root docs outside `f1`.
    let scoped = retrieve_relevant_sources("咖啡豆", &views, &docs, Some(f1), 5);
    assert!(scoped.is_empty());
  }
}
