//! Global `#tag` extraction, workspace-wide tag indexing, deterministic tag
//! color palette (shared with Knowledge Graph & Database Views), and the
//! center-pane Tag Aggregation View (`MODE_TAG`).
//!
//! Tag sources:
//! 1. YAML Front-Matter `tags` / `tag` property (via L1 `mica_md::properties`).
//! 2. Inline body `#tag` tokens (CJK + Latin + digits + `_`/`-`/`/`), strictly
//!    ignoring fenced code blocks, inline code spans, Markdown `# Headings`,
//!    URL fragments (`https://...#anchor`, `](url#sec)`), and hex colors
//!    (`#fff`, `#3B82F6`, `#11223344`).

use std::{
  collections::{HashMap, HashSet},
  rc::Rc,
};

use mica_api_types::View;
use mica_client::storage::VaultStore;
use mica_md::properties::{PropertyValue, parse_properties};
use nsh_base::{button, input};
use nsh_core::{color::Rgba, geometry::px, prelude::*};
use uuid::Uuid;

use crate::{e2ee_runtime, e2ee_views::E2eeAppState, mica_theme::palette};

/// Split raw Markdown into `(front_matter_inner, body_slice)`.
/// Recognizes standard `---\n...\n---` YAML front-matter at byte 0.
pub fn split_front_matter_and_body(md: &str) -> (String, &str) {
  let normalized = md.strip_prefix('\u{feff}').unwrap_or(md);
  let rest = if let Some(r) = normalized.strip_prefix("---\r\n") {
    r
  } else if let Some(r) = normalized.strip_prefix("---\n") {
    r
  } else {
    return (String::new(), normalized);
  };
  let mut offset = 0usize;
  for line in rest.split_inclusive('\n') {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    if trimmed == "---" || trimmed == "..." {
      let fm = rest[..offset].to_string();
      let body = &rest[offset + line.len()..];
      return (fm, body);
    }
    offset += line.len();
  }
  (String::new(), normalized)
}

fn is_hex_color_literal(tok: &str) -> bool {
  matches!(tok.len(), 3 | 4 | 6 | 8) && tok.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_tag_char(c: char) -> bool {
  c.is_alphanumeric() || matches!(c, '_' | '-' | '/')
}

fn is_tag_boundary_before(prev: Option<char>) -> bool {
  match prev {
    None => true,
    Some(c) => {
      c.is_whitespace()
        || matches!(
          c,
          '(' | '[' | '{' | '（' | '【' | '「' | ',' | '，' | ';' | '；' | ':' | '：' | '、'
        )
    }
  }
}

/// Normalize a raw tag token (trim leading `#`, whitespace, trailing `/`).
pub fn normalize_tag(raw: &str) -> Option<String> {
  let clean = raw.trim().trim_start_matches('#').trim_matches('/').trim();
  if clean.is_empty() || clean.len() > 64 {
    return None;
  }
  if is_hex_color_literal(clean) || clean.chars().all(|c| c.is_ascii_digit()) {
    return None;
  }
  if !clean.chars().all(is_tag_char) {
    return None;
  }
  Some(clean.to_string())
}

/// Extract all deduplicated tags from a Markdown document (YAML `tags`/`tag`
/// front-matter + inline body `#tag` tokens).
pub fn extract_tags_from_markdown(md: &str) -> Vec<String> {
  let mut out: Vec<String> = Vec::new();
  let mut seen_lower: HashSet<String> = HashSet::new();
  let mut push_tag = |raw: &str| {
    if let Some(tag) = normalize_tag(raw) {
      let key = tag.to_lowercase();
      if seen_lower.insert(key) {
        out.push(tag);
      }
    }
  };

  let (fm, body) = split_front_matter_and_body(md);
  if !fm.trim().is_empty() {
    for prop in parse_properties(&fm) {
      let k = prop.key.trim().to_lowercase();
      if k == "tags" || k == "tag" || k == "标签" {
        match prop.value {
          PropertyValue::List(items) => {
            for item in items {
              for part in item.split([',', '，']) {
                push_tag(part);
              }
            }
          }
          PropertyValue::Text(s) => {
            for part in s.split([',', '，', ' ']) {
              push_tag(part);
            }
          }
          _ => {}
        }
      }
    }
  }

  let mut in_fence: Option<char> = None;
  for line in body.lines() {
    let trimmed = line.trim_start();
    if let Some(fence_ch) = in_fence {
      if trimmed.starts_with(fence_ch)
        && trimmed.chars().take_while(|&c| c == fence_ch).count() >= 3
      {
        in_fence = None;
      }
      continue;
    }
    if trimmed.starts_with("```") {
      in_fence = Some('`');
      continue;
    }
    if trimmed.starts_with("~~~") {
      in_fence = Some('~');
      continue;
    }

    // Scan inline line while skipping inline `code` spans and Markdown link URLs `](...)`.
    let chars: Vec<char> = line.chars().collect();
    let n = chars.len();
    let mut i = 0usize;
    let mut in_inline_code = false;
    let mut in_link_dest = false;
    while i < n {
      let c = chars[i];
      if c == '`' {
        in_inline_code = !in_inline_code;
        i += 1;
        continue;
      }
      if in_inline_code {
        i += 1;
        continue;
      }
      if c == ']' && i + 1 < n && chars[i + 1] == '(' {
        in_link_dest = true;
        i += 2;
        continue;
      }
      if in_link_dest {
        if c == ')' || c.is_whitespace() {
          in_link_dest = false;
        }
        i += 1;
        continue;
      }
      if c == '#' {
        let prev = if i == 0 { None } else { Some(chars[i - 1]) };
        if is_tag_boundary_before(prev) {
          let mut j = i + 1;
          while j < n && is_tag_char(chars[j]) {
            j += 1;
          }
          // Skip Markdown headings (`# Title`, `## Heading`), empty `#`, and
          // issue/PR-style digit-prefixed references (`#2仍草稿`, `#209`).
          if j > i + 1 && chars[i + 1] != '#' && !chars[i + 1].is_ascii_digit() {
            let candidate: String = chars[i + 1..j].iter().collect();
            push_tag(&candidate);
            i = j;
            continue;
          }
        }
      }
      i += 1;
    }
  }
  out
}

/// Deterministic 8-hue color palette for `#tags` (used across Sidebar, Tag View,
/// Database View, and Knowledge Graph coloring).
pub fn tag_color_rgb(tag: &str, dark: bool) -> (f32, f32, f32) {
  let mut h: u32 = 2166136261;
  for b in tag.to_lowercase().bytes() {
    h ^= b as u32;
    h = h.wrapping_mul(16777619);
  }
  let light_palette: [(u8, u8, u8); 8] = [
    (37, 99, 235),  // Blue
    (124, 58, 237), // Violet
    (5, 150, 105),  // Emerald
    (217, 119, 6),  // Amber
    (225, 29, 72),  // Rose
    (8, 145, 178),  // Cyan
    (79, 70, 229),  // Indigo
    (234, 88, 12),  // Orange
  ];
  let dark_palette: [(u8, u8, u8); 8] = [
    (96, 165, 250),  // Blue
    (167, 139, 250), // Violet
    (52, 211, 153),  // Emerald
    (251, 191, 36),  // Amber
    (251, 113, 133), // Rose
    (34, 211, 238),  // Cyan
    (129, 140, 248), // Indigo
    (251, 146, 60),  // Orange
  ];
  let pal = if dark { &dark_palette } else { &light_palette };
  let (r, g, b) = pal[(h as usize) % pal.len()];
  (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0)
}

pub fn tag_color_rgba(tag: &str, dark: bool, alpha: f32) -> Rgba {
  let (r, g, b) = tag_color_rgb(tag, dark);
  Rgba { r, g, b, a: alpha }
}

/// Summary row for one `#tag` across the active workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagSummary {
  pub name: String,
  pub count: usize,
  pub doc_ids: Vec<Uuid>,
}

/// One page record inside the Tag Aggregation view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaggedDocItem {
  pub doc_id: Uuid,
  pub view_id: Uuid,
  pub title: String,
  pub folder_path: String,
  pub tags: Vec<String>,
  pub snippet: String,
}

/// Complete global tag index for the active workspace.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GlobalTagIndex {
  pub tags: Vec<TagSummary>,
  pub docs: Vec<TaggedDocItem>,
  pub doc_tags: HashMap<Uuid, Vec<String>>,
}

impl GlobalTagIndex {
  /// Filter documents matching ALL selected tags (AND intersection) plus optional keyword.
  pub fn filter_docs(&self, selected_tags: &[String], query: &str) -> Vec<TaggedDocItem> {
    let q = query.trim().to_lowercase();
    let req_lower: Vec<String> = selected_tags.iter().map(|t| t.to_lowercase()).collect();
    self
      .docs
      .iter()
      .filter(|doc| {
        let tags_match = req_lower
          .iter()
          .all(|req| doc.tags.iter().any(|dt| dt.to_lowercase() == *req));
        if !tags_match {
          return false;
        }
        if q.is_empty() {
          return true;
        }
        doc.title.to_lowercase().contains(&q)
          || doc.snippet.to_lowercase().contains(&q)
          || doc.tags.iter().any(|t| t.to_lowercase().contains(&q))
      })
      .cloned()
      .collect()
  }
}

fn build_folder_path(view_id: Uuid, views_by_id: &HashMap<Uuid, &View>) -> String {
  let mut parts = Vec::new();
  let mut cur = views_by_id.get(&view_id).and_then(|v| v.parent_view_id);
  let mut depth = 0usize;
  while let Some(pid) = cur {
    if depth > 32 {
      break;
    }
    depth += 1;
    if let Some(parent) = views_by_id.get(&pid) {
      parts.push(parent.name.clone());
      cur = parent.parent_view_id;
    } else {
      break;
    }
  }
  parts.reverse();
  if parts.is_empty() {
    "根目录".to_string()
  } else {
    parts.join(" / ")
  }
}

fn extract_body_snippet(md: &str) -> String {
  let (_, body) = split_front_matter_and_body(md);
  body
    .lines()
    .map(|l| {
      l.trim()
        .trim_start_matches(['#', '-', '*', '>', ' '])
        .trim()
    })
    .find(|l| !l.is_empty() && !l.starts_with("```"))
    .map(|s| s.chars().take(100).collect())
    .unwrap_or_default()
}

/// Build the workspace-wide [`GlobalTagIndex`] from live views, in-memory `docs_store`,
/// and (when not yet loaded in memory) local/E2EE `VaultStore`.
pub fn build_global_tag_index(
  views: &[View],
  docs_store: &HashMap<Uuid, String>,
  vault: &VaultStore,
  origin: &str,
  e2ee: &E2eeAppState,
  workspace_id: Uuid,
) -> GlobalTagIndex {
  let views_by_id: HashMap<Uuid, &View> = views.iter().map(|v| (v.id, v)).collect();
  let mut tag_map: HashMap<String, (String, Vec<Uuid>)> = HashMap::new();
  let mut docs: Vec<TaggedDocItem> = Vec::new();
  let mut doc_tags: HashMap<Uuid, Vec<String>> = HashMap::new();
  let mut seen_docs: HashSet<Uuid> = HashSet::new();

  for v in views {
    if v.object_type == "folder" || v.is_deleted || !seen_docs.insert(v.object_id) {
      continue;
    }
    let md = docs_store.get(&v.object_id).cloned().unwrap_or_else(|| {
      e2ee_runtime::load_local_doc_for_workspace(vault, e2ee, origin, workspace_id, v.object_id)
        .unwrap_or_default()
    });
    let tags = extract_tags_from_markdown(&md);
    if tags.is_empty() {
      continue;
    }
    for t in &tags {
      let key = t.to_lowercase();
      let entry = tag_map
        .entry(key)
        .or_insert_with(|| (t.clone(), Vec::new()));
      entry.1.push(v.object_id);
    }
    doc_tags.insert(v.object_id, tags.clone());
    docs.push(TaggedDocItem {
      doc_id: v.object_id,
      view_id: v.id,
      title: if v.name.trim().is_empty() {
        "未命名".to_string()
      } else {
        v.name.clone()
      },
      folder_path: build_folder_path(v.id, &views_by_id),
      tags,
      snippet: extract_body_snippet(&md),
    });
  }

  let mut tags: Vec<TagSummary> = tag_map
    .into_values()
    .map(|(name, doc_ids)| TagSummary {
      count: doc_ids.len(),
      name,
      doc_ids,
    })
    .collect();
  tags.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
  docs.sort_by(|a, b| a.title.cmp(&b.title));

  GlobalTagIndex {
    tags,
    docs,
    doc_tags,
  }
}

/// Callback to open Workspace AI Q&A summary over a custom set of tagged docs.
pub type TagAiSummaryCallback = Rc<dyn Fn(String, Vec<Uuid>)>;

/// Center-pane Global Tag Aggregation View (`MODE_TAG`).
pub fn tag_aggregate_view(
  index: Signal<GlobalTagIndex>,
  selected_tags: Signal<Vec<String>>,
  dark_mode: Signal<bool>,
  on_open_doc: Rc<dyn Fn(Uuid, String)>,
  on_open_graph_with_tag: Rc<dyn Fn(Option<String>)>,
  on_ai_summary: Option<TagAiSummaryCallback>,
) -> impl IntoElement {
  let query = signal(String::new());

  view()
    .test_id("tag-aggregate-pane")
    .flex_1()
    .w_full()
    .h_full()
    .min_h(px(0.0))
    .bg(move || palette(dark_mode.get()).surface_base)
    .child(
      // Header
      view()
        .w_full()
        .px(px(24.0))
        .py(px(14.0))
        .border_b_1()
        .border_color(move || palette(dark_mode.get()).border_subtle)
        .flex_row()
        .items_center()
        .justify_between()
        .gap_3()
        .child(dynamic(move || {
          let p = palette(dark_mode.get());
          let sel = selected_tags.get();
          let heading = if sel.is_empty() {
            "# 全部标签".to_string()
          } else {
            sel
              .iter()
              .map(|t| format!("#{t}"))
              .collect::<Vec<_>>()
              .join("  ∩  ")
          };
          view()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
              text(heading)
                .test_id("tag-aggregate-heading")
                .text_size(px(17.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_primary),
            )
            .child(when(
              move || !selected_tags.get().is_empty(),
              move || {
                button()
                  .test_id("tag-filter-clear-btn")
                  .px(px(8.0))
                  .h(px(24.0))
                  .items_center()
                  .justify_center()
                  .rounded(px(5.0))
                  .border_1()
                  .border_color(p.border_normal)
                  .on_press(move || selected_tags.set(Vec::new()))
                  .child(text("清空筛选").text_size(px(11.5)).text_color(p.text_muted))
              },
            ))
        }))
        .child(
          view()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
              input()
                .test_id("tag-search-input")
                .placeholder("过滤标题或摘要…")
                .w(px(200.0))
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(move || palette(dark_mode.get()).border_normal)
                .bg(move || palette(dark_mode.get()).surface_sunken)
                .text_size(px(12.0))
                .text_color(move || palette(dark_mode.get()).text_primary)
                .value(move || query.get())
                .on_change(move |v: &str| query.set(v.to_owned())),
            )
            .child({
              let open_g = on_open_graph_with_tag.clone();
              button()
                .test_id("tag-open-graph-btn")
                .px(px(10.0))
                .h(px(30.0))
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .bg(move || palette(dark_mode.get()).accent)
                .on_press(move || {
                  let first = selected_tags.get_untracked().first().cloned();
                  open_g(first);
                })
                .child(
                  text("在关系图中查看")
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || palette(dark_mode.get()).on_primary),
                )
            })
            .child(when(
              {
                let has = on_ai_summary.is_some();
                move || has
              },
              move || {
                let sum_cb = on_ai_summary.clone();
                button()
                  .test_id("tag-ai-summary-btn")
                  .px(px(10.0))
                  .h(px(30.0))
                  .items_center()
                  .justify_center()
                  .rounded(px(6.0))
                  .border_1()
                  .border_color(move || palette(dark_mode.get()).border_normal)
                  .bg(move || palette(dark_mode.get()).surface_sunken)
                  .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                  .on_press(move || {
                    if let Some(ref cb) = sum_cb {
                      let idx = index.get_untracked();
                      let sel = selected_tags.get_untracked();
                      let q = query.get_untracked();
                      let filtered = idx.filter_docs(&sel, &q);
                      let doc_ids: Vec<Uuid> = filtered.iter().map(|d| d.doc_id).collect();
                      let label = if sel.is_empty() {
                        format!("全部标签 ({} 篇)", doc_ids.len())
                      } else {
                        let tags_txt = sel
                          .iter()
                          .map(|t| format!("#{t}"))
                          .collect::<Vec<_>>()
                          .join(" + ");
                        format!("{tags_txt} ({} 篇)", doc_ids.len())
                      };
                      cb(label, doc_ids);
                    }
                  })
                  .child(
                    text("✨ AI 总结周报")
                      .text_size(px(12.0))
                      .font_weight(FontWeight::MEDIUM)
                      .text_color(move || palette(dark_mode.get()).accent),
                  )
              },
            )),
        ),
    )
    .child(
      // Multi-tag intersection pill bar + matching document list
      scroll().flex_1().min_h(px(0.0)).child(
        view()
          .w_full()
          .px(px(24.0))
          .py(px(16.0))
          .gap(px(16.0))
          .child(dynamic(move || {
            let dark = dark_mode.get();
            let p = palette(dark);
            let idx = index.get();
            let sel = selected_tags.get();
            let mut wrap = view().w_full().flex_row().flex_wrap().gap(px(6.0));
            for (i, ts) in idx.tags.iter().enumerate() {
              let is_active = sel.iter().any(|s| s.eq_ignore_ascii_case(&ts.name));
              let tag_name = ts.name.clone();
              let fg = tag_color_rgba(&ts.name, dark, 1.0);
              let bg = tag_color_rgba(&ts.name, dark, if is_active { 0.22 } else { 0.10 });
              wrap = wrap.child(
                button()
                  .test_id(&format!("tag-filter-chip-{i}"))
                  .px(px(10.0))
                  .h(px(26.0))
                  .rounded(px(999.0))
                  .border_1()
                  .border_color(if is_active { fg } else { p.border_subtle })
                  .bg(bg)
                  .flex_row()
                  .items_center()
                  .gap(px(5.0))
                  .on_press(move || {
                    selected_tags.update(|list| {
                      if let Some(pos) = list
                        .iter()
                        .position(|s| s.eq_ignore_ascii_case(&tag_name))
                      {
                        list.remove(pos);
                      } else {
                        list.push(tag_name.clone());
                      }
                    });
                  })
                  .child(
                    text(format!("#{}", ts.name))
                      .text_size(px(12.0))
                      .font_weight(if is_active {
                        FontWeight::SEMIBOLD
                      } else {
                        FontWeight::MEDIUM
                      })
                      .text_color(fg),
                  )
                  .child(
                    text(ts.count.to_string())
                      .text_size(px(11.0))
                      .text_color(p.text_muted),
                  ),
              );
            }
            wrap
          }))
          .child(dynamic({
            let on_open = on_open_doc;
            move || {
              let dark = dark_mode.get();
              let p = palette(dark);
              let idx = index.get();
              let sel = selected_tags.get();
              let q = query.get();
              let matched = idx.filter_docs(&sel, &q);
              let mut col = view().w_full().gap(px(8.0));
              if matched.is_empty() {
                col = col.child(
                  view()
                    .w_full()
                    .py(px(36.0))
                    .items_center()
                    .justify_center()
                    .child(
                      text("暂无匹配此标签组合的页面。在正文中输入 #标签 或在页面属性中添加 tags 即可自动聚合。")
                        .text_size(px(13.0))
                        .text_color(p.text_muted),
                    ),
                );
                return col;
              }
              col = col.child(
                text(format!("共 {} 篇匹配页面", matched.len()))
                  .text_size(px(12.0))
                  .text_color(p.text_faint),
              );
              for (i, doc) in matched.into_iter().enumerate() {
                let open_cb = on_open.clone();
                let did = doc.doc_id;
                let title_c = doc.title.clone();
                let mut pills = view().flex_row().flex_wrap().gap(px(4.0));
                for t in doc.tags.iter().take(6) {
                  let fg = tag_color_rgba(t, dark, 1.0);
                  let bg = tag_color_rgba(t, dark, 0.12);
                  pills = pills.child(
                    view()
                      .px(px(6.0))
                      .py(px(2.0))
                      .rounded(px(999.0))
                      .bg(bg)
                      .child(text(format!("#{t}")).text_size(px(11.0)).text_color(fg)),
                  );
                }
                col = col.child(
                  button()
                    .test_id(&format!("tag-doc-row-{i}"))
                    .w_full()
                    .p(px(12.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(p.border_subtle)
                    .bg(p.surface_raised)
                    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                    .on_press(move || open_cb(did, title_c.clone()))
                    .child(
                      view()
                        .w_full()
                        .gap(px(5.0))
                        .child(
                          view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                              text(doc.title)
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_primary)
                                .truncate(),
                            )
                            .child(
                              text(doc.folder_path)
                                .text_size(px(11.5))
                                .text_color(p.text_faint),
                            ),
                        )
                        .child(when(
                          {
                            let has = !doc.snippet.is_empty();
                            move || has
                          },
                          move || {
                            text(doc.snippet.clone())
                              .text_size(px(12.5))
                              .text_color(p.text_muted)
                              .truncate()
                          },
                        ))
                        .child(pills),
                    ),
                );
              }
              col
            }
          })),
      ),
    )
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn extract_tags_merges_yaml_and_inline_and_skips_code_headings_urls_and_hex() {
    let md = concat!(
      "---\n",
      "status: 进行中\n",
      "tags:\n",
      "  - Rust\n",
      "  - 架构/存储\n",
      "---\n\n",
      "# 一级标题不是标签\n\n",
      "正文里提到了 #rust（重复大小写应去重）、#性能优化 和 #AI_Agent。\n\n",
      "不要误伤行内代码 `#not_a_tag`、颜色 #3B82F6 / #fff、编号 #2仍草稿 / #209、以及链接 [文档](https://mica.dev/docs#section)。\n\n",
      "```rust\n",
      "// 代码块里的 #code_tag 必须忽略\n",
      "```\n"
    );
    let tags = extract_tags_from_markdown(md);
    assert_eq!(tags, vec!["Rust", "架构/存储", "性能优化", "AI_Agent"]);
  }

  #[test]
  fn global_tag_index_supports_multi_tag_intersection_and_keyword_filter() {
    let d1 = Uuid::new_v4();
    let d2 = Uuid::new_v4();
    let idx = GlobalTagIndex {
      tags: vec![
        TagSummary {
          name: "rust".into(),
          count: 2,
          doc_ids: vec![d1, d2],
        },
        TagSummary {
          name: "架构".into(),
          count: 1,
          doc_ids: vec![d1],
        },
      ],
      docs: vec![
        TaggedDocItem {
          doc_id: d1,
          view_id: d1,
          title: "引擎设计".into(),
          folder_path: "根目录".into(),
          tags: vec!["rust".into(), "架构".into()],
          snippet: "纯 Rust 核心架构".into(),
        },
        TaggedDocItem {
          doc_id: d2,
          view_id: d2,
          title: "工具链说明".into(),
          folder_path: "根目录".into(),
          tags: vec!["rust".into()],
          snippet: "Cargo 配置".into(),
        },
      ],
      doc_tags: HashMap::new(),
    };
    assert_eq!(idx.filter_docs(&["rust".into()], "").len(), 2);
    let both = idx.filter_docs(&["rust".into(), "架构".into()], "");
    assert_eq!(both.len(), 1);
    assert_eq!(both[0].doc_id, d1);
    assert_eq!(idx.filter_docs(&["rust".into()], "Cargo").len(), 1);
  }
}
