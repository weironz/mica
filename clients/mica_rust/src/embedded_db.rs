//! Custom Relation & Rollup evaluator + Embedded In-Page Database Block
//! (` ```mica-db `) renderer.
//!
//! Architectural guarantees:
//! - Stored as a canonical fenced code block (`language = "mica-db"`) so
//!   CommonMark/GFM round-trip, CRDT sync, and HTML/PDF export remain lossless.
//! - Dispatched strictly through `atomic_blocks::render_atomic_block`
//!   (`AGENTS.md` 「渲染扩展走机制」).
//! - Relation (`related:` / `关联:` YAML property + `[[WikiLink]]`) and Rollup
//!   (`count` / `done_percent` / numeric `sum`) calculations live here once and
//!   power both embedded `mica-db` blocks and folder-level `database_view.rs`.

use crate::i18n::{t, text, tf};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

use mica_client::PageTreeModel;
use mica_editor::EditorBlock;
use mica_md::properties::{PropertyValue, parse_properties};
use nsh_base::button;
use nsh_core::{element::Position, geometry::px, prelude::*};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
  block_views::BlockRenderEnv,
  database_view::{
    CANONICAL_STATUSES, DatabaseRecord, extract_database_record, next_status_value,
    status_badge_colors, value_label,
  },
  mica_theme::palette,
  tags::split_front_matter_and_body,
  workspace_views::OverviewItem,
};

/// Ambient workspace context provided via `provide_context` so embedded
/// `mica-db` blocks and folder `database_view` share live pages, relations, and
/// persistence without prop-drilling through `BlockRenderEnv`.
#[derive(Clone)]
pub struct EmbeddedDbContext {
  pub tree: Rc<RefCell<PageTreeModel>>,
  pub(crate) cloud_session: crate::cloud_sync::CloudSessionHandles,
  pub tree_rev: Signal<u64>,
  pub active_doc: Signal<Option<Uuid>>,
  pub docs_saved_gen: Signal<u64>,
  pub active_folder_id: Signal<Uuid>,
  pub on_open_doc: Rc<dyn Fn(Uuid, String)>,
  pub on_set_doc_property: Rc<dyn Fn(Uuid, String, PropertyValue)>,
}

impl EmbeddedDbContext {
  /// Relation chips show the status and numbers of pages outside the table.
  pub(crate) fn load_relation_targets(
    &self,
    relations: &HashMap<Uuid, RelationRollupSummary>,
    shown: impl Iterator<Item = Uuid>,
  ) {
    let targets = shown
      .filter_map(|id| relations.get(&id))
      .flat_map(|summary| summary.targets.iter().map(|target| target.doc_id));
    self.cloud_session.load_page_copies(targets);
  }
}

/// One resolved page targeted by a Relation property.
#[derive(Clone, Debug, PartialEq)]
pub struct RelationTarget {
  pub doc_id: Uuid,
  pub title: String,
  pub status: String,
  pub numeric_fields: HashMap<String, f64>,
}

/// Aggregated Relation targets and Rollup statistics for a single page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RelationRollupSummary {
  pub targets: Vec<RelationTarget>,
  pub done_count: usize,
  pub numeric_sums: HashMap<String, f64>,
}

impl RelationRollupSummary {
  pub fn total_count(&self) -> usize {
    self.targets.len()
  }

  pub fn done_percent(&self) -> u8 {
    if self.targets.is_empty() {
      0
    } else {
      ((self.done_count as f64 / self.targets.len() as f64) * 100.0)
        .round()
        .clamp(0.0, 100.0) as u8
    }
  }

  /// Format a compact Rollup badge label according to `rollup_spec`
  /// (`"done_percent"`, `"count"`, `"sum"`, or `"sum:<field>"`).
  pub fn format_badge(&self, rollup_spec: &str) -> String {
    if self.targets.is_empty() {
      return String::new();
    }
    let spec = rollup_spec.trim();
    if spec.eq_ignore_ascii_case("count") {
      return tf!("{} 关联", "{} related", self.targets.len());
    }
    if let Some(field) = spec
      .strip_prefix("sum:")
      .or_else(|| spec.strip_prefix("SUM:"))
    {
      let key = field.trim();
      if let Some(v) = self
        .numeric_sums
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| *v)
      {
        return format!(
          "{key} Σ{}",
          crate::property_panel::format_property_number(v)
        );
      }
      return format!("{key} Σ0");
    }
    if spec.eq_ignore_ascii_case("sum") {
      let mut keys: Vec<&String> = self.numeric_sums.keys().collect();
      keys.sort();
      if let Some(first_k) = keys.first()
        && let Some(v) = self.numeric_sums.get(*first_k)
      {
        return format!(
          "{first_k} Σ{}",
          crate::property_panel::format_property_number(*v)
        );
      }
      return tf!("{} 关联", "{} related", self.targets.len());
    }
    tf!(
      "{}/{} 完成 ({}%)",
      "{}/{} done ({}%)",
      self.done_count,
      self.targets.len(),
      self.done_percent()
    )
  }
}

/// Whether a page status counts as completed in Rollup percentage metrics.
pub fn is_done_status(status: &str) -> bool {
  let s = status.trim().to_lowercase();
  matches!(
    s.as_str(),
    "已完成" | "完成" | "已归档" | "done" | "completed" | "finished" | "closed"
  )
}

/// Extract raw relation target identifiers (page titles or UUIDs) from YAML
/// front-matter (`related` / `关联` / `relation` / `relations`) and inline
/// `[[WikiLink]]` tokens in body prose.
pub fn extract_relation_refs(md: &str) -> Vec<String> {
  let (fm, body) = split_front_matter_and_body(md);
  let mut out: Vec<String> = Vec::new();
  let mut push_clean = |raw: &str| {
    let mut s = raw.trim();
    if let Some(inner) = s.strip_prefix("[[").and_then(|x| x.strip_suffix("]]")) {
      s = inner.split('|').next().unwrap_or(inner).trim();
    }
    if !s.is_empty() && !out.iter().any(|x| x.eq_ignore_ascii_case(s)) {
      out.push(s.to_string());
    }
  };

  if !fm.trim().is_empty() {
    for prop in parse_properties(&fm) {
      let key_l = prop.key.trim().to_lowercase();
      if matches!(
        key_l.as_str(),
        "related" | "relation" | "relations" | "关联" | "关联页面"
      ) {
        match prop.value {
          PropertyValue::List(items) => {
            for item in items {
              push_clean(&item);
            }
          }
          PropertyValue::Text(s) => {
            for seg in s.split([',', '，', ';', '；']) {
              push_clean(seg);
            }
          }
          _ => {}
        }
      }
    }
  }

  // Also capture body `[[Page Title]]` wiki-links (including CommonMark-escaped
  // `\[\[Page Title\]\]` produced by `serialize_markdown`) and `mica://page/<uuid>`
  // links, skipping image `![[...]]` & code fences.
  let mut in_fence = false;
  for raw_line in body.lines() {
    let trimmed = raw_line.trim_start();
    if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
      in_fence = !in_fence;
      continue;
    }
    if in_fence {
      continue;
    }
    let normalized = raw_line.replace("\\[", "[").replace("\\]", "]");
    let line = normalized.as_str();
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i + 1 < bytes.len() {
      if bytes[i] == b'[' && bytes[i + 1] == b'[' {
        let is_embed = i > 0 && bytes[i - 1] == b'!';
        if !is_embed && let Some(end) = line[i + 2..].find("]]") {
          let inner = &line[i + 2..i + 2 + end];
          push_clean(inner.split('|').next().unwrap_or(inner));
          i += 2 + end + 2;
          continue;
        }
      }
      i += 1;
    }
    // Extract `mica://page/<uuid>` internal links.
    let mut rest = line;
    while let Some(pos) = rest.find("mica://page/") {
      let after = &rest[pos + "mica://page/".len()..];
      let id_len = after
        .bytes()
        .take_while(|b| b.is_ascii_hexdigit() || *b == b'-')
        .count();
      if id_len >= 32 {
        push_clean(&after[..id_len]);
      }
      rest = &after[id_len..];
    }
  }

  out
}

fn extract_status_and_numbers(md: &str) -> (String, HashMap<String, f64>) {
  let (fm, _) = split_front_matter_and_body(md);
  let mut status = String::new();
  let mut nums = HashMap::new();
  if !fm.trim().is_empty() {
    for prop in parse_properties(&fm) {
      let key_trim = prop.key.trim();
      let key_l = key_trim.to_lowercase();
      match prop.value {
        PropertyValue::Text(s) if matches!(key_l.as_str(), "status" | "状态") => {
          if status.is_empty() {
            status = s.trim().to_string();
          }
        }
        PropertyValue::Number(n) if n.is_finite() => {
          nums.insert(key_trim.to_string(), n);
        }
        _ => {}
      }
    }
  }
  (status, nums)
}

/// Resolve all Relation links & Rollup aggregations across a workspace snapshot
/// of `(doc_id, title, markdown)`.
pub fn compute_relations_and_rollups(
  docs: &[(Uuid, String, String)],
) -> HashMap<Uuid, RelationRollupSummary> {
  let mut by_id: HashMap<Uuid, RelationTarget> = HashMap::with_capacity(docs.len());
  let mut id_by_title_lower: HashMap<String, Uuid> = HashMap::with_capacity(docs.len());

  for (doc_id, title, md) in docs {
    let (status, numeric_fields) = extract_status_and_numbers(md);
    let clean_title = title.trim().to_string();
    if !clean_title.is_empty() {
      id_by_title_lower
        .entry(clean_title.to_lowercase())
        .or_insert(*doc_id);
    }
    by_id.insert(
      *doc_id,
      RelationTarget {
        doc_id: *doc_id,
        title: if clean_title.is_empty() {
          t!("未命名").to_string()
        } else {
          clean_title
        },
        status,
        numeric_fields,
      },
    );
  }

  let mut out: HashMap<Uuid, RelationRollupSummary> = HashMap::with_capacity(docs.len());
  for (doc_id, _, md) in docs {
    let refs = extract_relation_refs(md);
    let mut summary = RelationRollupSummary::default();
    for r in refs {
      let resolved_id = Uuid::parse_str(r.trim())
        .ok()
        .filter(|id| by_id.contains_key(id))
        .or_else(|| id_by_title_lower.get(&r.trim().to_lowercase()).copied());
      let Some(target_id) = resolved_id else {
        continue;
      };
      if target_id == *doc_id || summary.targets.iter().any(|t| t.doc_id == target_id) {
        continue;
      }
      if let Some(target) = by_id.get(&target_id) {
        if is_done_status(&target.status) {
          summary.done_count += 1;
        }
        for (k, v) in &target.numeric_fields {
          *summary.numeric_sums.entry(k.clone()).or_insert(0.0) += *v;
        }
        summary.targets.push(target.clone());
      }
    }
    out.insert(*doc_id, summary);
  }
  out
}

/// Persisted JSON configuration stored inside a ` ```mica-db ` fenced code block.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbeddedDbConfig {
  #[serde(default = "default_db_title")]
  pub title: String,
  /// `"table"` | `"board"` | `"gallery"`
  #[serde(default = "default_db_view")]
  pub view: String,
  /// `"workspace"` | `"folder"` | `"tag:<name>"`
  #[serde(default = "default_db_source")]
  pub source: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub status: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub tag: Option<String>,
  /// `"done_percent"` | `"count"` | `"sum"` | `"sum:<field>"`
  #[serde(default = "default_db_rollup")]
  pub rollup: String,
}

fn default_db_title() -> String {
  t!("内嵌数据库").to_string()
}

fn default_db_view() -> String {
  "table".to_string()
}

fn default_db_source() -> String {
  "workspace".to_string()
}

fn default_db_rollup() -> String {
  "done_percent".to_string()
}

impl Default for EmbeddedDbConfig {
  fn default() -> Self {
    Self {
      title: default_db_title(),
      view: default_db_view(),
      source: default_db_source(),
      status: None,
      tag: None,
      rollup: default_db_rollup(),
    }
  }
}

impl EmbeddedDbConfig {
  pub fn parse_json(src: &str) -> Self {
    serde_json::from_str::<Self>(src.trim()).unwrap_or_default()
  }

  pub fn to_pretty_json(&self) -> String {
    serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string())
  }
}

/// Starter JSON placed inside a new ` ```mica-db ` block from the `/` slash menu.
pub fn starter_embedded_db_json() -> String {
  EmbeddedDbConfig::default().to_pretty_json()
}

fn collect_embedded_records(
  ctx: &EmbeddedDbContext,
  cfg: &EmbeddedDbConfig,
  live_active_md: Option<&str>,
) -> (Vec<DatabaseRecord>, HashMap<Uuid, RelationRollupSummary>) {
  let tree = ctx.tree.borrow();
  let cur_doc_id = ctx.active_doc.get_untracked();
  let rows = tree.all_live_rows();

  let resolve_md = |object_id: Uuid| -> String {
    if cur_doc_id == Some(object_id)
      && let Some(live) = live_active_md
    {
      return live.to_string();
    }
    ctx
      .cloud_session
      .page_markdown(object_id)
      .unwrap_or_default()
  };

  let all_docs: Vec<(Uuid, String, String)> = rows
    .iter()
    .filter(|r| !r.is_folder)
    .map(|r| (r.object_id, r.name.clone(), resolve_md(r.object_id)))
    .collect();
  let rel_map = compute_relations_and_rollups(&all_docs);

  let want_folder = if cfg.source.eq_ignore_ascii_case("folder") {
    let cur = ctx.active_folder_id.get_untracked();
    (!cur.is_nil()).then_some(cur)
  } else {
    cfg
      .source
      .strip_prefix("folder:")
      .and_then(|s| Uuid::parse_str(s.trim()).ok())
  };
  let want_source_tag = cfg
    .source
    .strip_prefix("tag:")
    .map(|s| s.trim().trim_start_matches('#').to_lowercase())
    .filter(|s| !s.is_empty());

  // Status and tag filters need the content of every candidate page.
  let candidates = rows
    .iter()
    .filter(|r| !r.is_folder && want_folder.is_none_or(|fid| r.parent_view_id == Some(fid)));
  ctx
    .cloud_session
    .load_page_copies(candidates.map(|r| r.object_id));

  let mut out: Vec<DatabaseRecord> = Vec::new();
  for r in &rows {
    if r.is_folder {
      continue;
    }
    if let Some(fid) = want_folder
      && r.parent_view_id != Some(fid)
    {
      continue;
    }
    let md = resolve_md(r.object_id);
    let item = OverviewItem {
      view_id: r.view_id,
      object_id: r.object_id,
      name: r.name.clone(),
      icon: r.icon.clone(),
      is_folder: false,
      child_count: 0,
      updated_label: String::new(),
      created_label: String::new(),
      modified_col_label: String::new(),
      visited_label: String::new(),
      preview_children: Vec::new(),
      preview: None,
    };
    let rec = extract_database_record(&item, &md);
    if let Some(ref st) = cfg.status
      && !st.trim().is_empty()
      && !rec.status.eq_ignore_ascii_case(st.trim())
    {
      continue;
    }
    if let Some(ref tg) = cfg.tag
      && !tg.trim().is_empty()
      && !rec.tags.iter().any(|t| t.eq_ignore_ascii_case(tg.trim()))
    {
      continue;
    }
    if let Some(ref stg) = want_source_tag
      && !rec.tags.iter().any(|t| t.eq_ignore_ascii_case(stg))
    {
      continue;
    }
    out.push(rec);
  }
  out.sort_by_key(|a| a.title.to_lowercase());
  ctx.load_relation_targets(&rel_map, out.iter().map(|r| r.doc_id));
  (out, rel_map)
}

/// Interactive in-page Embedded Database Block renderer registered in `atomic_blocks.rs`.
pub(crate) fn render_embedded_db_block_view(
  env: &BlockRenderEnv,
  at: Position,
  block: EditorBlock,
) -> impl IntoElement {
  let dark_mode = env.dark_mode;
  let bridge = env.bridge.clone();
  let block_id = block.id.clone();
  let rev_sig = bridge.block_rev_signal(&block_id);
  let db_ctx = use_context::<EmbeddedDbContext>();

  let persist_cfg = {
    let br = bridge.clone();
    let bid = block_id.clone();
    Rc::new(move |next_cfg: EmbeddedDbConfig| {
      if br.reading_mode().get_untracked() {
        return;
      }
      let idx = (0..br.block_len())
        .find(|&i| br.block_id_at(i).as_deref() == Some(bid.as_str()))
        .unwrap_or_else(|| at.index());
      br.update_block_source_at(idx, &next_cfg.to_pretty_json());
    })
  };

  dynamic(move || {
    let _ = rev_sig.get();
    let _ = bridge.structure_rev_signal().get();
    if let Some(ref c) = db_ctx {
      let _ = c.tree_rev.get();
      let _ = c.docs_saved_gen.get();
      let _ = c.cloud_session.page_copies.rev.get();
    }
    let dark = dark_mode.get();
    let p = palette(dark);
    let reading = bridge.reading_mode().get();
    let live_src = bridge
      .block_by_id(&block_id)
      .map(|b| b.text)
      .unwrap_or_else(|| block.text.clone());
    let cfg = EmbeddedDbConfig::parse_json(&live_src);
    let live_active_md = bridge.export_markdown();
    let (records, rel_map) = match &db_ctx {
      Some(c) => collect_embedded_records(c, &cfg, Some(&live_active_md)),
      None => (Vec::new(), HashMap::new()),
    };

    let mode_btn = |tid: &'static str, label: &'static str, want: &'static str| {
      let active = cfg.view.eq_ignore_ascii_case(want);
      let mut next_cfg = cfg.clone();
      next_cfg.view = want.to_string();
      let save = persist_cfg.clone();
      button()
        .test_id(tid)
        .px(px(8.0))
        .h(px(22.0))
        .rounded(px(5.0))
        .bg(if active {
          p.accent_soft
        } else {
          p.surface_base
        })
        .items_center()
        .justify_center()
        .on_press(move || save(next_cfg.clone()))
        .child(
          text(label)
            .text_size(px(11.0))
            .font_weight(if active {
              FontWeight::MEDIUM
            } else {
              FontWeight::NORMAL
            })
            .text_color(if active { p.accent } else { p.text_muted }),
        )
    };

    let scope_label = if cfg.source.eq_ignore_ascii_case("folder") {
      t!("当前文件夹")
    } else {
      cfg.source.strip_prefix("tag:").unwrap_or(t!("整个工作区"))
    };
    let next_scope_cfg = {
      let mut c = cfg.clone();
      c.source = if cfg.source.eq_ignore_ascii_case("folder") {
        "workspace".to_string()
      } else {
        "folder".to_string()
      };
      c
    };

    let rollup_label = match cfg.rollup.to_lowercase().as_str() {
      "count" => t!("汇总: 关联数"),
      "sum" => t!("汇总: 数值和"),
      _ => t!("汇总: 完成率"),
    };
    let next_rollup_cfg = {
      let mut c = cfg.clone();
      c.rollup = match cfg.rollup.to_lowercase().as_str() {
        "done_percent" => "count".to_string(),
        "count" => "sum".to_string(),
        _ => "done_percent".to_string(),
      };
      c
    };

    let save_scope = persist_cfg.clone();
    let save_rollup = persist_cfg.clone();

    let header = view()
      .w_full()
      .px(px(12.0))
      .py(px(8.0))
      .border_b_1()
      .border_color(p.border_subtle)
      .bg(p.surface_sunken)
      .flex_row()
      .items_center()
      .justify_between()
      .gap_2()
      .flex_wrap()
      .child(
        view()
          .flex_row()
          .items_center()
          .gap(px(6.0))
          .child(text("🗂").text_size(px(13.0)))
          .child(
            text(cfg.title.clone())
              .test_id("embedded-db-title")
              .text_size(px(13.0))
              .font_weight(FontWeight::SEMIBOLD)
              .text_color(p.text_primary),
          )
          .child(
            view()
              .px(px(6.0))
              .h(px(18.0))
              .rounded(px(999.0))
              .bg(p.surface_base)
              .items_center()
              .justify_center()
              .child(
                text(tf!("{} 条", "{} items", records.len()))
                  .text_size(px(10.5))
                  .text_color(p.text_muted),
              ),
          ),
      )
      .child(
        view()
          .flex_row()
          .items_center()
          .gap(px(5.0))
          .flex_wrap()
          .child(mode_btn("embedded-db-mode-table", t!("表格"), "table"))
          .child(mode_btn("embedded-db-mode-board", t!("看板"), "board"))
          .child(mode_btn("embedded-db-mode-gallery", t!("画廊"), "gallery"))
          .child(
            button()
              .test_id("embedded-db-scope-btn")
              .px(px(8.0))
              .h(px(22.0))
              .rounded(px(5.0))
              .border_1()
              .border_color(p.border_subtle)
              .bg(p.surface_base)
              .items_center()
              .justify_center()
              .on_press(move || save_scope(next_scope_cfg.clone()))
              .child(
                text(tf!("范围: {scope_label}", "Scope: {scope_label}"))
                  .text_size(px(10.5))
                  .text_color(p.text_muted),
              ),
          )
          .child(
            button()
              .test_id("embedded-db-rollup-btn")
              .px(px(8.0))
              .h(px(22.0))
              .rounded(px(5.0))
              .border_1()
              .border_color(p.border_subtle)
              .bg(p.surface_base)
              .items_center()
              .justify_center()
              .on_press(move || save_rollup(next_rollup_cfg.clone()))
              .child(
                text(rollup_label)
                  .text_size(px(10.5))
                  .text_color(p.text_muted),
              ),
          ),
      );

    let body: AnyElement = if records.is_empty() {
      view()
        .w_full()
        .py(px(18.0))
        .items_center()
        .justify_center()
        .child(
          text("暂无匹配页面。为页面添加 YAML 属性（status / related / tags）后将自动聚合显示。")
            .text_size(px(12.0))
            .text_color(p.text_muted),
        )
        .into_element()
    } else if cfg.view.eq_ignore_ascii_case("board") {
      let mut cols = view()
        .test_id("embedded-db-board")
        .w_full()
        .p(px(10.0))
        .flex_row()
        .items_start()
        .gap(px(8.0))
        .flex_wrap();
      for st_name in CANONICAL_STATUSES.iter().take(3) {
        let mut col = view()
          .flex_1()
          .min_w(px(160.0))
          .p(px(8.0))
          .rounded(px(8.0))
          .bg(p.surface_sunken)
          .gap(px(6.0))
          .child(
            text(value_label(st_name))
              .text_size(px(11.5))
              .font_weight(FontWeight::SEMIBOLD)
              .text_color(p.text_primary),
          );
        for rec in records.iter().filter(|r| r.status == *st_name) {
          let open_cb = db_ctx.as_ref().map(|c| c.on_open_doc.clone());
          let did = rec.doc_id;
          let title = rec.title.clone();
          let badge = rel_map
            .get(&did)
            .map(|s| s.format_badge(&cfg.rollup))
            .unwrap_or_default();
          col = col.child(
            button()
              .w_full()
              .p(px(8.0))
              .rounded(px(6.0))
              .border_1()
              .border_color(p.border_subtle)
              .bg(p.surface_base)
              .on_press(move || {
                if let Some(cb) = &open_cb {
                  cb(did, title.clone());
                }
              })
              .child(
                view()
                  .w_full()
                  .gap(px(3.0))
                  .child(
                    text(rec.title.clone())
                      .text_size(px(12.0))
                      .font_weight(FontWeight::MEDIUM)
                      .text_color(p.text_primary)
                      .truncate(),
                  )
                  .child(when(
                    {
                      let has_b = !badge.is_empty();
                      move || has_b
                    },
                    {
                      let b = badge.clone();
                      move || text(b.clone()).text_size(px(10.5)).text_color(p.accent)
                    },
                  )),
              ),
          );
        }
        cols = cols.child(col);
      }
      cols.into_element()
    } else if cfg.view.eq_ignore_ascii_case("gallery") {
      let mut grid = view()
        .test_id("embedded-db-gallery")
        .w_full()
        .p(px(10.0))
        .flex_row()
        .flex_wrap()
        .gap(px(8.0));
      for rec in records.iter().take(12) {
        let open_cb = db_ctx.as_ref().map(|c| c.on_open_doc.clone());
        let did = rec.doc_id;
        let title = rec.title.clone();
        let (st_fg, st_bg) = status_badge_colors(&rec.status, dark);
        let badge = rel_map
          .get(&did)
          .map(|s| s.format_badge(&cfg.rollup))
          .unwrap_or_default();
        grid = grid.child(
          button()
            .w(px(190.0))
            .p(px(10.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(p.border_subtle)
            .bg(p.surface_sunken)
            .on_press(move || {
              if let Some(cb) = &open_cb {
                cb(did, title.clone());
              }
            })
            .child(
              view()
                .w_full()
                .gap(px(5.0))
                .child(
                  text(rec.title.clone())
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_primary)
                    .truncate(),
                )
                .child(
                  view()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .flex_wrap()
                    .child(
                      view()
                        .px(px(6.0))
                        .h(px(18.0))
                        .rounded(px(999.0))
                        .bg(st_bg)
                        .items_center()
                        .justify_center()
                        .child(
                          text(if rec.status.is_empty() {
                            t!("未分类").to_string()
                          } else {
                            value_label(&rec.status)
                          })
                          .text_size(px(10.5))
                          .text_color(st_fg),
                        ),
                    )
                    .child(when(
                      {
                        let has_b = !badge.is_empty();
                        move || has_b
                      },
                      {
                        let b = badge.clone();
                        move || text(b.clone()).text_size(px(10.5)).text_color(p.accent)
                      },
                    )),
                ),
            ),
        );
      }
      grid.into_element()
    } else {
      // Compact Table view with Status, Relation chips, and Rollup badge.
      let mut tbl = view().test_id("embedded-db-table").w_full().child(
        view()
          .w_full()
          .h(px(28.0))
          .px(px(12.0))
          .border_b_1()
          .border_color(p.border_subtle)
          .flex_row()
          .items_center()
          .gap(px(8.0))
          .child(
            text("页面")
              .flex_1()
              .text_size(px(11.0))
              .font_weight(FontWeight::SEMIBOLD)
              .text_color(p.text_faint),
          )
          .child(
            text("状态")
              .w(px(76.0))
              .text_size(px(11.0))
              .font_weight(FontWeight::SEMIBOLD)
              .text_color(p.text_faint),
          )
          .child(
            text("关联 (Relation)")
              .w(px(160.0))
              .text_size(px(11.0))
              .font_weight(FontWeight::SEMIBOLD)
              .text_color(p.text_faint),
          )
          .child(
            text("汇总 (Rollup)")
              .w(px(118.0))
              .text_size(px(11.0))
              .font_weight(FontWeight::SEMIBOLD)
              .text_color(p.text_faint),
          ),
      );

      for (ri, rec) in records.iter().take(50).enumerate() {
        let did = rec.doc_id;
        let title_open = rec.title.clone();
        let cur_st = rec.status.clone();
        let (st_fg, st_bg) = status_badge_colors(&rec.status, dark);
        let open_cb = db_ctx.as_ref().map(|c| c.on_open_doc.clone());
        let ctx_st = db_ctx.clone();
        let summary = rel_map.get(&did).cloned().unwrap_or_default();
        let rollup_text = summary.format_badge(&cfg.rollup);

        let mut rel_chips = view()
          .w(px(160.0))
          .flex_row()
          .items_center()
          .gap(px(4.0))
          .flex_wrap();
        if summary.targets.is_empty() {
          rel_chips = rel_chips.child(text("—").text_size(px(11.0)).text_color(p.text_faint));
        } else {
          for (ti, target) in summary.targets.iter().take(2).enumerate() {
            let tid_doc = target.doc_id;
            let t_title = target.title.clone();
            let open_rel = db_ctx.as_ref().map(|c| c.on_open_doc.clone());
            rel_chips = rel_chips.child(
              button()
                .test_id(&format!("embedded-db-rel-{ri}-{ti}"))
                .px(px(6.0))
                .h(px(20.0))
                .rounded(px(4.0))
                .bg(p.surface_sunken)
                .border_1()
                .border_color(p.border_subtle)
                .items_center()
                .justify_center()
                .on_press(move || {
                  if let Some(cb) = &open_rel {
                    cb(tid_doc, t_title.clone());
                  }
                })
                .child(
                  text(format!("↗ {}", target.title))
                    .text_size(px(10.5))
                    .text_color(p.text_primary)
                    .truncate(),
                ),
            );
          }
          if summary.targets.len() > 2 {
            rel_chips = rel_chips.child(
              text(format!("+{}", summary.targets.len() - 2))
                .text_size(px(10.5))
                .text_color(p.text_faint),
            );
          }
        }

        tbl = tbl.child(
          view()
            .test_id(&format!("embedded-db-row-{ri}"))
            .w_full()
            .min_h(px(34.0))
            .px(px(12.0))
            .py(px(4.0))
            .border_b_1()
            .border_color(p.border_subtle)
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(
              button()
                .flex_1()
                .min_w(px(0.0))
                .items_start()
                .on_press(move || {
                  if let Some(cb) = &open_cb {
                    cb(did, title_open.clone());
                  }
                })
                .child(
                  text(rec.title.clone())
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_primary)
                    .truncate(),
                ),
            )
            .child(
              button()
                .test_id(&format!("embedded-db-status-{ri}"))
                .w(px(76.0))
                .h(px(22.0))
                .px(px(6.0))
                .rounded(px(999.0))
                .bg(st_bg)
                .items_center()
                .justify_center()
                .on_press(move || {
                  if reading {
                    return;
                  }
                  if let Some(ref c) = ctx_st {
                    (c.on_set_doc_property)(
                      did,
                      "status".to_string(),
                      PropertyValue::Text(next_status_value(&cur_st).to_string()),
                    );
                  }
                })
                .child(
                  text(if rec.status.is_empty() {
                    t!("未分类").to_string()
                  } else {
                    value_label(&rec.status)
                  })
                  .text_size(px(11.0))
                  .text_color(st_fg)
                  .truncate(),
                ),
            )
            .child(rel_chips)
            .child(
              view()
                .test_id(&format!("embedded-db-rollup-{ri}"))
                .w(px(118.0))
                .child(
                  text(if rollup_text.is_empty() {
                    "—".to_string()
                  } else {
                    rollup_text
                  })
                  .text_size(px(11.0))
                  .text_color(if summary.targets.is_empty() {
                    p.text_faint
                  } else {
                    p.accent
                  })
                  .truncate(),
                ),
            ),
        );
      }
      tbl.into_element()
    };

    view()
      .test_id("embedded-db-block")
      .w_full()
      .my(px(8.0))
      .rounded(px(10.0))
      .border_1()
      .border_color(p.border_normal)
      .bg(p.surface_base)
      .overflow_hidden()
      .child(header)
      .child(body)
      .into_element()
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn relation_and_rollup_engine_resolves_yaml_and_wikilinks_and_aggregates_metrics() {
    let id_epic = Uuid::new_v4();
    let id_t1 = Uuid::new_v4();
    let id_t2 = Uuid::new_v4();

    let docs = vec![
      (
        id_epic,
        "Q4 里程碑".to_string(),
        format!(
          "---\nstatus: 进行中\nrelated:\n  - 后端接口\n  - \"[[{id_t2}]]\"\n---\n\n详见 [[前端联调]]。\n"
        ),
      ),
      (
        id_t1,
        "后端接口".to_string(),
        "---\nstatus: 已完成\n工时: 6\n---\n\n完成。\n".to_string(),
      ),
      (
        id_t2,
        "前端联调".to_string(),
        "---\nstatus: 进行中\n工时: 4.5\n---\n\n进行中。\n".to_string(),
      ),
    ];

    let map = compute_relations_and_rollups(&docs);
    let epic = map.get(&id_epic).expect("epic summary");
    assert_eq!(epic.total_count(), 2);
    assert_eq!(epic.done_count, 1);
    assert_eq!(epic.done_percent(), 50);
    assert_eq!(epic.format_badge("done_percent"), "1/2 完成 (50%)");
    assert_eq!(epic.format_badge("count"), "2 关联");
    assert_eq!(epic.format_badge("sum:工时"), "工时 Σ10.5");

    let cfg = EmbeddedDbConfig::parse_json(&starter_embedded_db_json());
    assert_eq!(cfg.view, "table");
    assert_eq!(cfg.rollup, "done_percent");
  }
}
