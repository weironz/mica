//! Workspace-Level AI Knowledge Q&A & Multi-Page Summary (RAG + Local Ollama):
//! - Scope switcher: `整个工作区` / `当前文件夹` / custom page selection (folder or `#tag` summary)
//! - Pure-Rust local retrieval engine (`retrieve_relevant_sources` & `collect_custom_sources`)
//!   scoring titles + body paragraphs (CJK bigrams + Latin tokens) to assemble grounded
//!   numbered citations `[1]`, `[2]`, …
//! - Multi-provider routing:
//!   1. **Hard E2EE zero-knowledge boundary**: strictly blocks sending plaintext
//!      to any AI service when the active workspace is `e2ee_v1`.
//!   2. **Desktop Local Ollama / OpenAI-compatible direct LLM** (`localAiConfigV1`):
//!      works completely offline on local vaults or cloud workspaces without sign-in.
//!   3. **Cloud AI** (`CloudConnector::stream_ai_prompt`) when signed in.
//!   4. Graceful local excerpt digest fallback when offline/unconfigured.
//! - One-click multi-page **周报 / 项目复盘** synthesis + **存为新页面**.

use crate::i18n::{t, text, tf, ui};
use std::{
  cell::RefCell,
  collections::{HashMap, HashSet},
  rc::Rc,
};

use mica_api_types::View;
use mica_client::{PageTreeModel, storage::VaultStore};
use mica_md::page_link::page_href;
use nsh_base::{button, input};
use nsh_core::{
  SubmitBehavior,
  geometry::{px, relative},
  prelude::*,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
  e2ee_views::E2eeAppState, mica_theme::palette, net::CloudConnector,
  tags::split_front_matter_and_body,
};

const K_WORKSPACE_QA_SYSTEM: &str = "你是 Mica 知识库问答与多页汇总助手。请严格基于下方提供的编号参考资料回答用户问题或生成结构化周报/复盘，\
并在相关句末使用 [1]、[2] 等编号标注来源。若参考资料未覆盖问题，请如实说明未在知识库中找到相关记录，禁止编造。";

pub const K_WEEKLY_SUMMARY_PROMPT: &str = "请基于当前范围内的全部页面，整理一份结构清晰的「工作周报」（包含：本周核心进展、已完成与进行中事项、风险与待办计划），并标注引用编号。";

pub const K_RETRO_SUMMARY_PROMPT: &str = "请基于当前范围内的全部页面，生成一份「项目复盘总结」（包含：关键成果、做得好的地方、遇到的问题与根因、后续改进行动项），并标注引用编号。";

const LOCAL_AI_CONFIG_PREF_KEY: &str = "localAiConfigV1";

/// Desktop direct local LLM (Ollama / LM Studio / vLLM / OpenAI-compatible) settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalAiConfig {
  pub enabled: bool,
  pub base_url: String,
  pub model: String,
  #[serde(default)]
  pub api_key: String,
}

impl Default for LocalAiConfig {
  fn default() -> Self {
    Self {
      enabled: false,
      base_url: "http://127.0.0.1:11434".to_string(),
      model: "qwen2.5:7b".to_string(),
      api_key: String::new(),
    }
  }
}

pub fn load_local_ai_config(vault: &VaultStore) -> LocalAiConfig {
  vault
    .get_pref(LOCAL_AI_CONFIG_PREF_KEY)
    .and_then(|raw| serde_json::from_str(&raw).ok())
    .unwrap_or_default()
}

pub fn save_local_ai_config(vault: &VaultStore, cfg: &LocalAiConfig) {
  if let Ok(json) = serde_json::to_string(cfg) {
    let _ = vault.set_pref(LOCAL_AI_CONFIG_PREF_KEY, &json);
  }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QaScope {
  Workspace,
  CurrentFolder,
  CustomSet { label: String, doc_ids: Vec<Uuid> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QaCitation {
  pub index: usize,
  pub view_id: Uuid,
  pub doc_id: Uuid,
  pub title: String,
  pub excerpt: String,
  pub score: u32,
}

/// Structured AI tool operation receipt displayed as clickable chips under
/// each AI answer (inspired by EdgeEver tool receipts, kept lean & pure Rust).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiToolReceipt {
  pub action: &'static str,
  pub label: String,
  pub doc_id: Option<Uuid>,
  pub doc_title: Option<String>,
}

/// Build structured operation receipts for a completed Q&A / summary turn.
pub fn build_qa_tool_receipts(
  provider_badge: &str,
  citations: &[QaCitation],
  is_local_fallback: bool,
) -> Vec<AiToolReceipt> {
  let mut out = Vec::with_capacity(citations.len() + 2);
  out.push(AiToolReceipt {
    action: "search",
    label: tf!("检索命中 {} 篇文档", "{} pages found", citations.len()),
    doc_id: None,
    doc_title: None,
  });
  out.push(AiToolReceipt {
    action: "model",
    label: if is_local_fallback {
      tf!(
        "离线摘录 · {provider_badge}",
        "Offline excerpts · {provider_badge}"
      )
    } else {
      tf!(
        "生成回答 · {provider_badge}",
        "Answered by · {provider_badge}"
      )
    },
    doc_id: None,
    doc_title: None,
  });
  for c in citations.iter().take(4) {
    out.push(AiToolReceipt {
      action: "read",
      label: tf!("已读取 《{}》", "Read “{}”", c.title),
      doc_id: Some(c.doc_id),
      doc_title: Some(c.title.clone()),
    });
  }
  out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QaTurn {
  pub question: String,
  pub answer: String,
  pub citations: Vec<QaCitation>,
  pub is_local_fallback: bool,
  pub provider_badge: String,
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

fn summarize_doc_excerpt(md: &str, title: &str, max_chars: usize) -> String {
  let (fm, body) = split_front_matter_and_body(md);
  let mut parts = Vec::new();
  if !fm.trim().is_empty() {
    let compact_fm: Vec<&str> = fm
      .lines()
      .map(str::trim)
      .filter(|l| !l.is_empty())
      .take(4)
      .collect();
    if !compact_fm.is_empty() {
      parts.push(compact_fm.join(" | "));
    }
  }
  let body_clean: String = body
    .lines()
    .map(str::trim)
    .filter(|l| !l.is_empty())
    .collect::<Vec<_>>()
    .join(" ");
  if !body_clean.is_empty() {
    parts.push(body_clean);
  }
  let joined = parts.join(" — ");
  if joined.is_empty() {
    title.to_string()
  } else {
    joined.chars().take(max_chars).collect()
  }
}

/// Gather up to `max_docs` pages explicitly selected (for folder or `#tag` multi-page summaries).
pub fn collect_custom_sources(
  views: &[View],
  docs_map: &HashMap<Uuid, String>,
  doc_ids: &[Uuid],
  max_docs: usize,
) -> Vec<QaCitation> {
  let want: HashSet<Uuid> = doc_ids.iter().copied().collect();
  let mut seen = HashSet::new();
  let mut out = Vec::new();
  for v in views {
    if v.object_type == "folder" || v.is_deleted {
      continue;
    }
    if !want.contains(&v.object_id) || !seen.insert(v.object_id) {
      continue;
    }
    let title = if v.name.trim().is_empty() {
      t!("未命名").to_string()
    } else {
      v.name.clone()
    };
    let md = docs_map.get(&v.object_id).map(String::as_str).unwrap_or("");
    let excerpt = summarize_doc_excerpt(md, &title, 360);
    out.push(QaCitation {
      index: out.len() + 1,
      view_id: v.id,
      doc_id: v.object_id,
      title,
      excerpt,
      score: 100,
    });
    if out.len() >= max_docs {
      break;
    }
  }
  out
}

/// Pure-Rust local RAG retriever selecting Top-K relevant pages & best excerpts.
pub fn retrieve_relevant_sources(
  question: &str,
  views: &[View],
  docs_map: &HashMap<Uuid, String>,
  folder_scope: Option<Uuid>,
  top_k: usize,
) -> Vec<QaCitation> {
  let terms = tokenize_query(question);
  let allowed_folders = folder_scope.map(|fid| collect_folder_descendants(views, fid));

  let mut seen_docs = HashSet::new();
  let mut scored: Vec<(u32, &View, String, String)> = Vec::new();

  for v in views {
    if v.object_type == "folder" || v.is_deleted || !seen_docs.insert(v.object_id) {
      continue;
    }
    if let Some(ref folders) = allowed_folders
      && !v.parent_view_id.is_some_and(|pid| folders.contains(&pid))
    {
      continue;
    }
    let title = if v.name.trim().is_empty() {
      t!("未命名").to_string()
    } else {
      v.name.clone()
    };
    let md = docs_map.get(&v.object_id).map(String::as_str).unwrap_or("");
    let (fm, body) = split_front_matter_and_body(md);
    let title_low = title.to_lowercase();
    let fm_low = fm.to_lowercase();
    let body_low = body.to_lowercase();

    let mut score: u32 = 0;
    if !question.trim().is_empty() {
      let q_low = question.trim().to_lowercase();
      if title_low.contains(&q_low) {
        score += 30;
      }
      if body_low.contains(&q_low) {
        score += 18;
      }
    }
    for term in &terms {
      if title_low.contains(term.as_str()) {
        score += 12;
      }
      if fm_low.contains(term.as_str()) {
        score += 6;
      }
      let hits = body_low.matches(term.as_str()).count().min(6) as u32;
      score += hits * 4;
    }

    if score == 0 {
      continue;
    }

    // Pick the highest-density paragraph from body as grounded excerpt.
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

    scored.push((score, v, title, best_excerpt));
  }

  scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.cmp(&b.2)));
  scored
    .into_iter()
    .take(top_k)
    .enumerate()
    .map(|(i, (score, page, title, excerpt))| QaCitation {
      index: i + 1,
      view_id: page.id,
      doc_id: page.object_id,
      title,
      excerpt,
      score,
    })
    .collect()
}

/// Assemble the grounded RAG prompt sent to Ollama or Cloud AI.
pub fn build_rag_prompt(question: &str, sources: &[QaCitation]) -> String {
  let mut ctx = String::from("以下是从当前知识库检索到的参考资料：\n\n");
  for s in sources {
    ctx.push_str(&tf!(
      "[{}] 《{}》\n{}\n\n",
      "[{}] “{}”\n{}\n\n",
      s.index,
      s.title,
      s.excerpt
    ));
  }
  ctx.push_str(&tf!(
    "用户问题：{question}\n请结合上述资料作答，并标注引用编号。",
    "Question: {question}\nAnswer using the references above, and cite their numbers."
  ));
  ctx
}

fn build_local_fallback_answer(
  question: &str,
  sources: &[QaCitation],
  reason: Option<&str>,
) -> String {
  if sources.is_empty() {
    return tf!(
      "未在当前范围内检索到与「{question}」直接相关的页面内容，可尝试更换关键词或切换至「整个工作区」范围。",
      "Nothing in the current scope is directly related to “{question}”. Try other words, or switch the scope to “Whole workspace”."
    );
  }
  let mut out = String::new();
  if let Some(r) = reason {
    out.push_str(&tf!(
      "（{r}，以下为本地检索汇总的相关依据）\n\n",
      "({r}. These are the relevant passages found by local search)\n\n"
    ));
  }
  for s in sources {
    out.push_str(&tf!(
      "- [{}] **{}**：{}\n",
      "- [{}] **{}**: {}\n",
      s.index,
      s.title,
      s.excerpt
    ));
  }
  out
}

fn asks_for(question: &str, words: &[&str]) -> bool {
  let q = question.to_lowercase();
  words.iter().any(|w| q.contains(w))
}
const WEEKLY_WORDS: &[&str] = &["周报", "weekly report"];
const RETRO_WORDS: &[&str] = &["复盘", "retrospective"];
const SUMMARY_WORDS: &[&str] = &["汇总", "summary", "summarize", "summarise"];

/// Format a Q&A or summary turn as a clean Markdown document ready for "存为新页面".
pub fn format_turn_as_markdown(turn: &QaTurn) -> (String, String) {
  let today = chrono::Local::now().format("%Y-%m-%d").to_string();
  let title = if asks_for(&turn.question, WEEKLY_WORDS) {
    tf!("工作周报 ({today})", "Weekly report ({today})")
  } else if asks_for(&turn.question, RETRO_WORDS) {
    tf!("项目复盘 ({today})", "Retrospective ({today})")
  } else {
    let short: String = turn.question.chars().take(18).collect();
    tf!("AI 汇总：{short}", "AI summary: {short}")
  };
  let mut md = tf!(
    "---\ndate: {today}\ntags:\n  - AI汇总\n---\n\n# {title}\n\n{}\n",
    "---\ndate: {today}\ntags:\n  - ai-summary\n---\n\n# {title}\n\n{}\n",
    turn.answer.trim()
  );
  if !turn.citations.is_empty() {
    md.push_str(t!("\n## 参考来源\n\n"));
    for c in &turn.citations {
      md.push_str(&format!(
        "- [{}] [{}]({})\n",
        c.index,
        c.title,
        page_href(c.view_id)
      ));
    }
  }
  (title, md)
}

/// Reactive state & wiring for the Workspace AI Knowledge Q&A modal.
#[derive(Clone)]
pub struct WorkspaceAiQaState {
  pub open: Signal<bool>,
  pub scope: Signal<QaScope>,
  pub question: Signal<String>,
  pub busy: Signal<bool>,
  pub turns: Signal<Vec<QaTurn>>,
  pub pending_auto_prompt: Signal<Option<String>>,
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
      pending_auto_prompt: signal(None),
    }
  }

  /// Open the Q&A modal scoped to an explicit set of pages (folder or `#tag` filter)
  /// and automatically kick off a multi-page summary (e.g. weekly report / retro).
  pub fn open_summary_for_docs(&self, label: String, doc_ids: Vec<Uuid>, prompt: String) {
    self.scope.set(QaScope::CustomSet { label, doc_ids });
    self.question.set(prompt.clone());
    self.pending_auto_prompt.set(Some(prompt));
    self.open.set(true);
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
  pub on_create_summary_page: Option<Rc<dyn Fn(String, String)>>,
}

/// Centered `720×580` Workspace AI Knowledge Q&A + Local Ollama + Multi-Page Summary modal.
pub fn workspace_ai_qa_modal(props: WorkspaceAiQaProps) -> impl IntoElement {
  let req_gen = signal(0u64);
  let state = props.state;
  let dark_mode = props.dark_mode;
  let local_cfg = signal(load_local_ai_config(&props.vault));
  let local_panel_open = signal(false);
  let local_probe_status = signal(String::new());
  let local_models: Signal<Vec<String>> = signal(Vec::new());
  let allow_local_llm = !cfg!(target_arch = "wasm32");

  when(
    move || state.open.get(),
    move || {
      let p = palette(dark_mode.get());
      let e2_check = props.e2ee_state.clone();
      let e2_submit = props.e2ee_state.clone();
      let tree_ask = props.tree.clone();
      let docs_ask = props.docs_store.clone();
      let vault_ask = props.vault.clone();
      let vault_cfg = props.vault.clone();
      let cc_ask = props.cloud_connector.clone();
      let app_owner = props.app_owner;
      let active_origin = props.active_origin;
      let active_workspace_id = props.active_workspace_id;
      let overview_folder = props.overview_folder;
      let is_cloud_signed_in = props.is_cloud_signed_in;
      let on_open_doc = props.on_open_doc.clone();
      let on_save_page = props.on_create_summary_page.clone();

      let draft_url = signal(local_cfg.get_untracked().base_url);
      let draft_model = signal(local_cfg.get_untracked().model);
      let draft_key = signal(local_cfg.get_untracked().api_key);

      let submit_prompt: Rc<dyn Fn(Option<String>)> = Rc::new(move |override_q: Option<String>| {
        let ws_id = active_workspace_id.get_untracked();
        // Hard zero-knowledge boundary: NEVER send E2EE workspace plaintext to any AI service.
        if e2_submit.is_workspace_encrypted(ws_id) {
          return;
        }
        let q = override_q
          .unwrap_or_else(|| state.question.get_untracked())
          .trim()
          .to_string();
        if q.is_empty() || state.busy.get_untracked() {
          return;
        }
        let orig = active_origin.get_untracked();
        let scope = state.scope.get_untracked();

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

        let is_summary_query = [WEEKLY_WORDS, RETRO_WORDS, SUMMARY_WORDS]
          .iter()
          .any(|words| asks_for(&q, words));
        let citations = match &scope {
          QaScope::CustomSet { doc_ids, .. } => {
            collect_custom_sources(&views, &docs_map, doc_ids, 12)
          }
          QaScope::CurrentFolder => {
            let fid = overview_folder.get_untracked();
            if is_summary_query {
              let allowed = fid.map(|f| collect_folder_descendants(&views, f));
              let ids: Vec<Uuid> = views
                .iter()
                .filter(|v| {
                  v.object_type != "folder"
                    && !v.is_deleted
                    && allowed
                      .as_ref()
                      .is_none_or(|a| v.parent_view_id.is_some_and(|p| a.contains(&p)))
                })
                .map(|v| v.object_id)
                .collect();
              collect_custom_sources(&views, &docs_map, &ids, 12)
            } else {
              retrieve_relevant_sources(&q, &views, &docs_map, fid, 5)
            }
          }
          QaScope::Workspace => {
            if is_summary_query {
              let ids: Vec<Uuid> = views
                .iter()
                .filter(|v| v.object_type != "folder" && !v.is_deleted)
                .map(|v| v.object_id)
                .collect();
              collect_custom_sources(&views, &docs_map, &ids, 12)
            } else {
              retrieve_relevant_sources(&q, &views, &docs_map, None, 5)
            }
          }
        };

        state.question.set(String::new());
        if citations.is_empty() {
          let ans = build_local_fallback_answer(&q, &citations, None);
          state.turns.update(|list| {
            list.push(QaTurn {
              question: q,
              answer: ans,
              citations,
              is_local_fallback: true,
              provider_badge: t!("本地检索").into(),
            });
          });
          return;
        }

        let lcfg = local_cfg.get_untracked();
        let use_local_ollama = allow_local_llm && lcfg.enabled && !lcfg.base_url.trim().is_empty();

        if !use_local_ollama && !is_cloud_signed_in.get_untracked() {
          let hint = if allow_local_llm {
            t!("未登录云端 AI 且未开启本地 Ollama")
          } else {
            t!("未登录云端 AI 服务")
          };
          let ans = build_local_fallback_answer(&q, &citations, Some(hint));
          state.turns.update(|list| {
            list.push(QaTurn {
              question: q,
              answer: ans,
              citations,
              is_local_fallback: true,
              provider_badge: t!("本地摘要").into(),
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
            let (res, badge) = if use_local_ollama {
              let r = mica_client::net::local_openai_chat_completion(
                &lcfg.base_url,
                &lcfg.model,
                Some(&lcfg.api_key),
                t!(K_WORKSPACE_QA_SYSTEM),
                &rag_prompt,
              )
              .await;
              (r, tf!("本地模型 · {}", "Local model · {}", lcfg.model))
            } else {
              let r = conn
                .stream_ai_prompt(t!(K_WORKSPACE_QA_SYSTEM), &rag_prompt)
                .await;
              (r, t!("云端 AI").to_string())
            };
            if req_gen.get_untracked() != epoch
              || active_origin.get_untracked() != orig_snap
              || active_workspace_id.get_untracked() != ws_snap
            {
              return;
            }
            state.busy.set(false);
            let (answer, is_local_fallback, final_badge) = match res {
              Ok(text) if !text.trim().is_empty() => (text, false, badge),
              Ok(_) => (
                build_local_fallback_answer(&q, &citations, Some(t!("AI 返回为空"))),
                true,
                t!("本地摘要").to_string(),
              ),
              Err(err) => (
                build_local_fallback_answer(
                  &q,
                  &citations,
                  Some(&tf!(
                    "{badge} 暂不可用：{err}",
                    "{badge} isn't available: {err}"
                  )),
                ),
                true,
                t!("本地摘要").to_string(),
              ),
            };
            state.turns.update(|list| {
              list.push(QaTurn {
                question: q,
                answer,
                citations,
                is_local_fallback,
                provider_badge: final_badge,
              });
            });
          });
        });
      });

      // Auto-trigger pending multi-page summary when opened from Folder Overview / `#Tag` view.
      {
        let run_auto = submit_prompt.clone();
        effect(move || {
          if let Some(prompt) = state.pending_auto_prompt.get() {
            state.pending_auto_prompt.set(None);
            run_auto(Some(prompt));
          }
        });
      }

      let submit_enter = submit_prompt.clone();
      let submit_click = submit_prompt.clone();
      let submit_weekly = submit_prompt.clone();
      let submit_retro = submit_prompt.clone();

      view()
        .test_id("workspace-ai-qa-modal")
        .absolute()
        .inset_0()
        .z_index(82)
        .bg(p.backdrop)
        .items_center()
        .justify_center()
        .p(px(16.0))
        .child(
          button()
            .test_id("workspace-ai-qa-backdrop")
            .absolute()
            .inset_0()
            .on_press(move || state.open.set(false)),
        )
        .child(
          view()
            .w(px(720.0))
            .max_w(relative(0.95))
            .h(px(600.0))
            .max_h(relative(0.9))
            .rounded(px(12.0))
            .border_1()
            .border_color(p.border_normal)
            .bg(p.surface_overlay)
            .overflow_hidden()
            .flex_col()
            .child(
              // Modal Header
              view()
                .w_full()
                .px(px(16.0))
                .py(px(12.0))
                .border_b_1()
                .border_color(p.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                  view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                      text("🤖 AI 知识库问答与多页汇总")
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary),
                    )
                    .child(dynamic(move || {
                      let p_in = palette(dark_mode.get());
                      let sc = state.scope.get();
                      let mut pills = view().flex_row().items_center().gap(px(4.0));
                      pills = pills
                        .child(
                          button()
                            .test_id("ai-qa-scope-workspace")
                            .px(px(8.0))
                            .h(px(22.0))
                            .rounded(px(999.0))
                            .bg(if matches!(sc, QaScope::Workspace) {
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
                                .text_color(if matches!(sc, QaScope::Workspace) {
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
                            .bg(if matches!(sc, QaScope::CurrentFolder) {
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
                                .text_color(if matches!(sc, QaScope::CurrentFolder) {
                                  p_in.accent
                                } else {
                                  p_in.text_muted
                                }),
                            ),
                        );
                      if let QaScope::CustomSet { ref label, .. } = sc {
                        pills = pills.child(
                          view()
                            .test_id("ai-qa-scope-custom")
                            .px(px(8.0))
                            .h(px(22.0))
                            .rounded(px(999.0))
                            .bg(p_in.accent_soft)
                            .items_center()
                            .justify_center()
                            .child(
                              text(label.clone())
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p_in.accent),
                            ),
                        );
                      }
                      pills
                    })),
                )
                .child(
                  view()
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(when(
                      move || allow_local_llm,
                      move || {
                        dynamic(move || {
                          let p_in = palette(dark_mode.get());
                          let enabled = local_cfg.get().enabled;
                          button()
                            .test_id("ai-qa-local-toggle-btn")
                            .px(px(8.0))
                            .h(px(24.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(if enabled {
                              p_in.accent
                            } else {
                              p_in.border_normal
                            })
                            .bg(if enabled {
                              p_in.accent_soft
                            } else {
                              p_in.surface_sunken
                            })
                            .items_center()
                            .justify_center()
                            .on_press(move || {
                              local_panel_open.set(!local_panel_open.get_untracked());
                            })
                            .child(
                              text(if enabled {
                                "🦙 Ollama 已启用"
                              } else {
                                "🦙 本地模型"
                              })
                              .text_size(px(11.0))
                              .font_weight(FontWeight::MEDIUM)
                              .text_color(if enabled {
                                p_in.accent
                              } else {
                                p_in.text_muted
                              }),
                            )
                        })
                      },
                    ))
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
                        .child(text("✕").text_size(px(12.5)).text_color(p.text_muted)),
                    ),
                ),
            )
            .child(when(
              move || allow_local_llm && local_panel_open.get(),
              {
                let v_save = vault_cfg.clone();
                let v_toggle = vault_cfg;
                move || {
                  let p_in = palette(dark_mode.get());
                  let v_s = v_save.clone();
                  let v_t = v_toggle.clone();
                  view()
                    .test_id("ai-qa-local-config-panel")
                    .w_full()
                    .px(px(16.0))
                    .py(px(10.0))
                    .border_b_1()
                    .border_color(p_in.border_subtle)
                    .bg(p_in.surface_sunken)
                    .gap(px(8.0))
                    .child(
                      view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                          text("桌面端直连本地 Ollama / LM Studio / OpenAI 兼容接口（无需公网登录）")
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p_in.text_primary),
                        )
                        .child(dynamic(move || {
                          let p2 = palette(dark_mode.get());
                          let on = local_cfg.get().enabled;
                          let vt = v_t.clone();
                          button()
                            .test_id("ai-qa-local-enable-btn")
                            .px(px(10.0))
                            .h(px(24.0))
                            .rounded(px(999.0))
                            .bg(if on { p2.accent } else { p2.surface_hover })
                            .items_center()
                            .justify_center()
                            .on_press(move || {
                              let mut c = local_cfg.get_untracked();
                              c.enabled = !c.enabled;
                              c.base_url = draft_url.get_untracked().trim().to_string();
                              c.model = draft_model.get_untracked().trim().to_string();
                              c.api_key = draft_key.get_untracked().trim().to_string();
                              save_local_ai_config(&vt, &c);
                              local_cfg.set(c);
                            })
                            .child(
                              text(if on { "已启用本地模型" } else { "点击启用" })
                                .text_size(px(11.0))
                                .text_color(if on { p2.on_primary } else { p2.text_primary }),
                            )
                        })),
                    )
                    .child(
                      view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                          input()
                            .test_id("ai-qa-local-url-input")
                            .placeholder(ui("服务地址，如 http://127.0.0.1:11434"))
                            .flex_1()
                            .h(px(28.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(p_in.border_normal)
                            .bg(p_in.surface_base)
                            .text_size(px(11.5))
                            .text_color(p_in.text_primary)
                            .value(move || draft_url.get())
                            .on_change(move |v: &str| draft_url.set(v.to_owned())),
                        )
                        .child(
                          input()
                            .test_id("ai-qa-local-model-input")
                            .placeholder(ui("模型名，如 qwen2.5:7b"))
                            .w(px(150.0))
                            .h(px(28.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(p_in.border_normal)
                            .bg(p_in.surface_base)
                            .text_size(px(11.5))
                            .text_color(p_in.text_primary)
                            .value(move || draft_model.get())
                            .on_change(move |v: &str| draft_model.set(v.to_owned())),
                        )
                        .child(
                          input()
                            .test_id("ai-qa-local-key-input")
                            .placeholder(ui("API Key（Ollama 留空）"))
                            .w(px(120.0))
                            .h(px(28.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(p_in.border_normal)
                            .bg(p_in.surface_base)
                            .text_size(px(11.5))
                            .text_color(p_in.text_primary)
                            .value(move || draft_key.get())
                            .on_change(move |v: &str| draft_key.set(v.to_owned())),
                        )
                        .child(
                          button()
                            .test_id("ai-qa-local-probe-btn")
                            .px(px(8.0))
                            .h(px(28.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(p_in.border_normal)
                            .bg(p_in.surface_base)
                            .items_center()
                            .justify_center()
                            .on_press(move || {
                              let url = draft_url.get_untracked();
                              let key = draft_key.get_untracked();
                              local_probe_status.set(t!("正在检测本地模型…").into());
                              app_owner.run(move || {
                                spawn(async move {
                                  match mica_client::net::probe_local_openai_models(&url, Some(&key))
                                    .await
                                  {
                                    Ok(list) if !list.is_empty() => {
                                      let first = list[0].clone();
                                      if draft_model.get_untracked().trim().is_empty() {
                                        draft_model.set(first);
                                      }
                                      let count = list.len();
                                      local_models.set(list);
                                      local_probe_status.set(tf!("连接成功，检测到 {count} 个模型", "Connected. {count} models found"));
                                    }
                                    Ok(_) => {
                                      local_models.set(Vec::new());
                                      local_probe_status
                                        .set(t!("已连通，但未返回模型列表（可手动填写模型名）").into());
                                    }
                                    Err(err) => {
                                      local_models.set(Vec::new());
                                      local_probe_status.set(tf!("连接失败：{err}", "Could not connect: {err}"));
                                    }
                                  }
                                });
                              });
                            })
                            .child(
                              text("检测")
                                .text_size(px(11.5))
                                .text_color(p_in.text_primary),
                            ),
                        )
                        .child(
                          button()
                            .test_id("ai-qa-local-save-btn")
                            .px(px(10.0))
                            .h(px(28.0))
                            .rounded(px(6.0))
                            .bg(p_in.accent)
                            .items_center()
                            .justify_center()
                            .on_press(move || {
                              let c = LocalAiConfig {
                                enabled: true,
                                base_url: draft_url.get_untracked().trim().to_string(),
                                model: draft_model.get_untracked().trim().to_string(),
                                api_key: draft_key.get_untracked().trim().to_string(),
                              };
                              save_local_ai_config(&v_s, &c);
                              local_cfg.set(c);
                              local_probe_status.set(t!("已保存并启用本地模型配置").into());
                            })
                            .child(
                              text("保存")
                                .text_size(px(11.5))
                                .text_color(p_in.on_primary),
                            ),
                        ),
                    )
                    .child(dynamic(move || {
                      let p2 = palette(dark_mode.get());
                      let st = local_probe_status.get();
                      let ms = local_models.get();
                      let mut row = view().w_full().flex_row().flex_wrap().items_center().gap(px(6.0));
                      if !st.is_empty() {
                        row = row.child(
                          text(st)
                            .text_size(px(11.0))
                            .text_color(p2.text_muted),
                        );
                      }
                      for m in ms.into_iter().take(6) {
                        let m_pick = m.clone();
                        row = row.child(
                          button()
                            .px(px(7.0))
                            .h(px(20.0))
                            .rounded(px(999.0))
                            .bg(p2.surface_base)
                            .border_1()
                            .border_color(p2.border_subtle)
                            .items_center()
                            .justify_center()
                            .on_press(move || draft_model.set(m_pick.clone()))
                            .child(text(m).text_size(px(10.5)).text_color(p2.accent)),
                        );
                      }
                      row
                    }))
                }
              },
            ))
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
              scroll()
                .flex_1()
                .min_h(px(0.0))
                .p(px(16.0))
                .child(dynamic(move || {
                  let p_in = palette(dark_mode.get());
                  let turns = state.turns.get();
                  let busy = state.busy.get();
                  let mut col = view().w_full().gap(px(12.0));
                  if turns.is_empty() && !busy {
                    col = col.child(
                      view()
                        .w_full()
                        .py(px(40.0))
                        .items_center()
                        .justify_center()
                        .gap(px(6.0))
                        .child(
                          text("向你的整个知识库提问，或一键多页汇总")
                            .text_size(px(14.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p_in.text_primary),
                        )
                        .child(
                          text("自动检索相关文档片段生成回答，附可点击跳转来源引用，并支持桌面端直连本地 Ollama。")
                            .text_size(px(12.0))
                            .text_color(p_in.text_muted),
                        ),
                    );
                  }
                  for (ti, turn) in turns.into_iter().enumerate() {
                    let mut cites_row = view().w_full().flex_row().flex_wrap().items_center().gap(px(6.0));
                    for (ci, cite) in turn.citations.iter().enumerate() {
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
                    if let Some(ref create_cb) = on_save_page {
                      let cb_c = create_cb.clone();
                      let (page_title, page_md) = format_turn_as_markdown(&turn);
                      cites_row = cites_row.child(
                        button()
                          .test_id(&format!("ai-qa-save-turn-{ti}"))
                          .px(px(8.0))
                          .py(px(4.0))
                          .rounded(px(6.0))
                          .bg(p_in.accent_soft)
                          .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                          .on_press(move || {
                            state.open.set(false);
                            cb_c(page_title.clone(), page_md.clone());
                          })
                          .child(
                            text("💾 存为新页面")
                              .text_size(px(11.5))
                              .font_weight(FontWeight::MEDIUM)
                              .text_color(p_in.accent),
                          ),
                      );
                    }
                    let receipts = build_qa_tool_receipts(
                      &turn.provider_badge,
                      &turn.citations,
                      turn.is_local_fallback,
                    );
                    let mut receipt_strip = view()
                      .test_id(&format!("ai-qa-receipts-{ti}"))
                      .w_full()
                      .flex_row()
                      .flex_wrap()
                      .items_center()
                      .gap(px(5.0));
                    for (ri, rc) in receipts.into_iter().enumerate() {
                      if let (Some(did), Some(dtitle)) = (rc.doc_id, rc.doc_title) {
                        let open_rc = on_open_doc.clone();
                        receipt_strip = receipt_strip.child(
                          button()
                            .test_id(&format!("ai-qa-receipt-{ti}-{ri}"))
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(p_in.surface_base)
                            .border_1()
                            .border_color(p_in.border_subtle)
                            .on_press(move || {
                              state.open.set(false);
                              open_rc(did, dtitle.clone());
                            })
                            .child(
                              text(format!("✓ {}", rc.label))
                                .text_size(px(10.5))
                                .text_color(p_in.text_muted),
                            ),
                        );
                      } else {
                        receipt_strip = receipt_strip.child(
                          view()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(p_in.surface_base)
                            .child(
                              text(format!("● {}", rc.label))
                                .text_size(px(10.5))
                                .text_color(p_in.text_faint),
                            ),
                        );
                      }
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
                          view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                              text(format!("Q: {}", turn.question))
                                .flex_1()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p_in.text_primary),
                            )
                            .child(
                              view()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(4.0))
                                .bg(p_in.surface_base)
                                .child(
                                  text(turn.provider_badge)
                                    .text_size(px(10.0))
                                    .text_color(p_in.text_faint),
                                ),
                            ),
                        )
                        .child(receipt_strip)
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
            // Bottom quick presets + input bar: nothing to ask with in an encrypted workspace.
            .child(when(
              move || !e2_check.is_workspace_encrypted(active_workspace_id.get()),
              move || {
              let p = palette(dark_mode.get());
              let (submit_enter, submit_click) = (submit_enter.clone(), submit_click.clone());
              view()
                .w_full()
                .px(px(12.0))
                .py(px(10.0))
                .border_t_1()
                .border_color(p.border_subtle)
                .gap(px(8.0))
                .child({
                    let p_in = p;
                    let sw = submit_weekly.clone();
                    let sr = submit_retro.clone();
                    view()
                      .w_full()
                      .flex_row()
                      .items_center()
                      .gap(px(6.0))
                      .child(
                        text("快捷汇总:")
                          .text_size(px(11.0))
                          .text_color(p_in.text_faint),
                      )
                      .child(
                        button()
                          .test_id("ai-qa-preset-weekly")
                          .px(px(8.0))
                          .h(px(22.0))
                          .rounded(px(999.0))
                          .border_1()
                          .border_color(p_in.border_subtle)
                          .bg(p_in.surface_sunken)
                          .items_center()
                          .justify_center()
                          .on_press(move || sw(Some(t!(K_WEEKLY_SUMMARY_PROMPT).to_string())))
                          .child(
                            text("📋 生成周报")
                              .text_size(px(11.0))
                              .text_color(p_in.text_primary),
                          ),
                      )
                      .child(
                        button()
                          .test_id("ai-qa-preset-retro")
                          .px(px(8.0))
                          .h(px(22.0))
                          .rounded(px(999.0))
                          .border_1()
                          .border_color(p_in.border_subtle)
                          .bg(p_in.surface_sunken)
                          .items_center()
                          .justify_center()
                          .on_press(move || sr(Some(t!(K_RETRO_SUMMARY_PROMPT).to_string())))
                          .child(
                            text("🔁 项目复盘")
                              .text_size(px(11.0))
                              .text_color(p_in.text_primary),
                          ),
                      )
                })
                .child(
                  view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                      input()
                        .test_id("ai-qa-input")
                        .submit_behavior(SubmitBehavior::Submit)
                        .placeholder(ui("输入问题，例如：Mica 支持哪些核心能力？"))
                        .flex_1()
                        .h(px(34.0))
                        .px(px(10.0))
                        .rounded(px(7.0))
                        .border_1()
                        .border_color(p.border_normal)
                        .bg(p.surface_sunken)
                        .text_size(px(12.5))
                        .text_color(p.text_primary)
                        .value(move || state.question.get())
                        .on_change(move |v: &str| state.question.set(v.to_owned()))
                        .on_submit(move |_: &str| submit_enter(None)),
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
                        .on_press(move || submit_click(None))
                        .child(
                          text("提问")
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.on_primary),
                        ),
                    ),
                )
              },
            )),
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

    let scoped = retrieve_relevant_sources("咖啡豆", &views, &docs, Some(f1), 5);
    assert!(scoped.is_empty());
  }

  #[test]
  fn local_ai_config_persists_and_custom_sources_format_weekly_markdown() {
    let vault = VaultStore::in_memory();
    let def = load_local_ai_config(&vault);
    assert!(!def.enabled);
    assert_eq!(def.base_url, "http://127.0.0.1:11434");

    let custom = LocalAiConfig {
      enabled: true,
      base_url: "http://127.0.0.1:11434/v1".into(),
      model: "llama3.2:latest".into(),
      api_key: String::new(),
    };
    save_local_ai_config(&vault, &custom);
    assert_eq!(load_local_ai_config(&vault), custom);

    let d1 = Uuid::new_v4();
    let views = vec![make_view(d1, None, "版本发布记录", false)];
    let mut docs = HashMap::new();
    docs.insert(d1, "---\nstatus: 已完成\n---\n完成数据库视图二期。".into());
    let cites = collect_custom_sources(&views, &docs, &[d1], 10);
    assert_eq!(cites.len(), 1);
    assert!(cites[0].excerpt.contains("status: 已完成"));

    let turn = QaTurn {
      question: K_WEEKLY_SUMMARY_PROMPT.into(),
      answer: "## 本周进展\n- 完成了数据库视图 [1]".into(),
      citations: cites,
      is_local_fallback: false,
      provider_badge: "本地模型 · llama3.2".into(),
    };
    let (title, md) = format_turn_as_markdown(&turn);
    assert!(title.starts_with("工作周报 ("));
    assert!(md.contains("](/page/"));
    assert!(md.contains("AI汇总"));
  }
}
