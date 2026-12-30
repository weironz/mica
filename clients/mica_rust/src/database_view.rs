//! Structured Database Views (表格 Table / 看板 Board / 画廊 Gallery) for any
//! folder or workspace overview, backed 100% by each page's YAML Front-Matter
//! (`mica_md::properties`) and inline `#tags` so Markdown round-trip remains an
//! exact invariant.

use crate::i18n::{t, text, tf, ui};
use std::{
  cell::{Cell, RefCell},
  collections::{HashMap, HashSet},
  rc::Rc,
};

use chrono::Local;
use mica_md::properties::{PropertyValue, infer_value, parse_properties, upsert_property};
use nsh_base::{button, input};
use nsh_core::{
  PointerEvents, SubmitBehavior,
  color::Rgba,
  element::{ResponderEvent, TouchClaim},
  geometry::{Bounds, Points, px},
  prelude::*,
};
use uuid::Uuid;

use crate::{
  mica_theme::{MicaPalette, palette},
  tags::{extract_tags_from_markdown, normalize_tag, split_front_matter_and_body, tag_color_rgba},
  workspace_views::OverviewItem,
};

pub const CANONICAL_STATUSES: [&str; 4] = ["待办", "进行中", "已完成", "已归档"];
pub const UNCLASSIFIED_STATUS: &str = "未分类";
pub const CANONICAL_PRIORITIES: [&str; 3] = ["高", "中", "低"];

/// How a stored status or priority is shown: our own values in the interface
/// language, the user's own as written.
pub(crate) fn value_label(value: &str) -> String {
  let ours = value == UNCLASSIFIED_STATUS
    || CANONICAL_STATUSES.contains(&value)
    || CANONICAL_PRIORITIES.contains(&value);
  if ours {
    crate::i18n::stored_label(value)
  } else {
    value.to_string()
  }
}

/// Which structured database layout is active inside Folder Overview.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbLayout {
  Table,
  Board,
  Gallery,
}

/// Sort dimension for structured database records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbSortField {
  Title,
  Status,
  Priority,
  Date,
}

/// Live query/filter/sort state for a folder's database view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatabaseFilter {
  pub query: String,
  pub status: Option<String>,
  pub priority: Option<String>,
  pub tag: Option<String>,
  pub sort_field: DbSortField,
  pub sort_asc: bool,
}

impl Default for DatabaseFilter {
  fn default() -> Self {
    Self {
      query: String::new(),
      status: None,
      priority: None,
      tag: None,
      sort_field: DbSortField::Title,
      sort_asc: true,
    }
  }
}

impl DatabaseFilter {
  pub fn is_filtered(&self) -> bool {
    !self.query.trim().is_empty()
      || self.status.is_some()
      || self.priority.is_some()
      || self.tag.is_some()
  }
}

/// One structured page row projected from an `OverviewItem` + its Markdown source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatabaseRecord {
  pub view_id: Uuid,
  pub doc_id: Uuid,
  pub title: String,
  pub icon: Option<String>,
  pub status: String,
  pub priority: String,
  pub date: String,
  pub tags: Vec<String>,
  pub custom_fields: Vec<(String, String)>,
  pub preview_text: String,
  pub updated_label: String,
}

fn prop_val_to_string(v: &PropertyValue) -> String {
  match v {
    PropertyValue::Text(s) => s.trim().to_string(),
    PropertyValue::Date(d) => d.trim().to_string(),
    PropertyValue::Number(n) => crate::property_panel::format_property_number(*n),
    PropertyValue::Checkbox(b) => if *b { t!("是") } else { t!("否") }.to_string(),
    PropertyValue::List(items) => items.join(", "),
  }
}

/// Project one page `OverviewItem` + raw Markdown into a [`DatabaseRecord`].
pub fn extract_database_record(item: &OverviewItem, md: &str) -> DatabaseRecord {
  let (fm, body) = split_front_matter_and_body(md);
  let mut status = String::new();
  let mut priority = String::new();
  let mut date = String::new();
  let mut custom_fields: Vec<(String, String)> = Vec::new();

  if !fm.trim().is_empty() {
    for prop in parse_properties(&fm) {
      let key_l = prop.key.trim().to_lowercase();
      let val_s = prop_val_to_string(&prop.value);
      match key_l.as_str() {
        "status" | "状态" => {
          if status.is_empty() {
            status = val_s;
          }
        }
        "priority" | "优先级" => {
          if priority.is_empty() {
            priority = val_s;
          }
        }
        "date" | "due" | "日期" | "截止日期" => {
          if date.is_empty() {
            date = val_s;
          }
        }
        "tags" | "tag" | "标签" => {}
        _ => {
          if !val_s.is_empty() {
            custom_fields.push((prop.key.clone(), val_s));
          }
        }
      }
    }
  }
  if status.is_empty() {
    status = UNCLASSIFIED_STATUS.to_string();
  }
  let tags = extract_tags_from_markdown(md);
  let preview_text: String = body
    .lines()
    .map(|l| {
      l.trim()
        .trim_start_matches(['#', '-', '*', '>', ' '])
        .trim()
    })
    .filter(|l| !l.is_empty() && !l.starts_with("```"))
    .take(3)
    .collect::<Vec<_>>()
    .join(" · ")
    .chars()
    .take(120)
    .collect();

  DatabaseRecord {
    view_id: item.view_id,
    doc_id: item.object_id,
    title: if item.name.trim().is_empty() {
      t!("未命名").to_string()
    } else {
      item.name.clone()
    },
    icon: item.icon.clone(),
    status,
    priority,
    date,
    tags,
    custom_fields,
    preview_text,
    updated_label: item.modified_col_label.clone(),
  }
}

/// Update (or insert) a single YAML front-matter property inside a full Markdown
/// document, preserving all untouched front-matter lines and Markdown body bytes.
pub fn update_page_property_in_markdown(md: &str, key: &str, value: PropertyValue) -> String {
  let (fm, body) = split_front_matter_and_body(md);
  let next_fm = upsert_property(&fm, key, &value);
  let fm_trimmed = next_fm.trim_end_matches(['\r', '\n']);
  let body_clean = body
    .strip_prefix("\r\n")
    .or_else(|| body.strip_prefix('\n'))
    .unwrap_or(body);
  if body_clean.is_empty() {
    format!("---\n{fm_trimmed}\n---\n")
  } else {
    format!("---\n{fm_trimmed}\n---\n\n{body_clean}")
  }
}

/// Build starter Markdown with YAML front-matter for a brand-new database record.
pub fn new_database_record_markdown(initial_status: &str) -> String {
  let today = Local::now().format("%Y-%m-%d").to_string();
  let status = if initial_status.trim().is_empty() || initial_status == UNCLASSIFIED_STATUS {
    "待办"
  } else {
    initial_status.trim()
  };
  // The property values are data and stay the canonical ones in every language.
  let body = t!("## 概要\n\n- [ ] 待办事项\n");
  format!("---\nstatus: {status}\npriority: 中\ndate: {today}\ntags:\n  - 任务\n---\n\n{body}")
}

pub fn next_status_value(current: &str) -> &'static str {
  match current.trim() {
    "待办" => "进行中",
    "进行中" => "已完成",
    "已完成" => "已归档",
    _ => "待办",
  }
}

pub fn next_priority_value(current: &str) -> &'static str {
  match current.trim() {
    "高" => "中",
    "中" => "低",
    "低" => "高",
    _ => "高",
  }
}

fn priority_rank(p: &str) -> u8 {
  match p.trim().to_lowercase().as_str() {
    "高" | "high" | "p0" | "p1" => 0,
    "中" | "medium" | "p2" => 1,
    "低" | "low" | "p3" => 2,
    _ => 3,
  }
}

fn status_rank(s: &str) -> usize {
  CANONICAL_STATUSES
    .iter()
    .position(|c| *c == s.trim())
    .unwrap_or(CANONICAL_STATUSES.len())
}

/// Apply multi-field filters and sorting to a folder's database records.
pub fn filter_and_sort_records(
  records: &[DatabaseRecord],
  filter: &DatabaseFilter,
) -> Vec<DatabaseRecord> {
  let q = filter.query.trim().to_lowercase();
  let mut out: Vec<DatabaseRecord> = records
    .iter()
    .filter(|r| {
      if let Some(st) = filter.status.as_deref()
        && r.status != st
      {
        return false;
      }
      if let Some(pr) = filter.priority.as_deref()
        && r.priority != pr
      {
        return false;
      }
      if let Some(tg) = filter.tag.as_deref()
        && !r.tags.iter().any(|t| t.eq_ignore_ascii_case(tg))
      {
        return false;
      }
      if !q.is_empty() {
        let hit = r.title.to_lowercase().contains(&q)
          || r.status.to_lowercase().contains(&q)
          || r.priority.to_lowercase().contains(&q)
          || r.date.to_lowercase().contains(&q)
          || r.preview_text.to_lowercase().contains(&q)
          || r.tags.iter().any(|t| t.to_lowercase().contains(&q))
          || r
            .custom_fields
            .iter()
            .any(|(k, v)| k.to_lowercase().contains(&q) || v.to_lowercase().contains(&q));
        if !hit {
          return false;
        }
      }
      true
    })
    .cloned()
    .collect();

  out.sort_by(|a, b| {
    let ord = match filter.sort_field {
      DbSortField::Title => a.title.cmp(&b.title),
      DbSortField::Status => status_rank(&a.status)
        .cmp(&status_rank(&b.status))
        .then_with(|| a.status.cmp(&b.status)),
      DbSortField::Priority => priority_rank(&a.priority).cmp(&priority_rank(&b.priority)),
      DbSortField::Date => {
        let da = if a.date.is_empty() {
          "9999-99-99"
        } else {
          &a.date
        };
        let db = if b.date.is_empty() {
          "9999-99-99"
        } else {
          &b.date
        };
        da.cmp(db)
      }
    };
    if filter.sort_asc {
      ord.then_with(|| a.title.cmp(&b.title))
    } else {
      ord.reverse().then_with(|| a.title.cmp(&b.title))
    }
  });
  out
}

/// Group records into ordered Kanban columns (`待办`, `进行中`, `已完成`,
/// plus `未分类` / custom statuses when present).
pub fn group_records_by_status(records: &[DatabaseRecord]) -> Vec<(String, Vec<DatabaseRecord>)> {
  let mut col_names: Vec<String> = vec![
    "待办".to_string(),
    "进行中".to_string(),
    "已完成".to_string(),
  ];
  let mut seen: HashSet<String> = col_names.iter().cloned().collect();
  for r in records {
    if seen.insert(r.status.clone()) {
      col_names.push(r.status.clone());
    }
  }
  col_names
    .into_iter()
    .map(|col| {
      let cards: Vec<DatabaseRecord> = records
        .iter()
        .filter(|r| r.status == col)
        .cloned()
        .collect();
      (col, cards)
    })
    .collect()
}

pub(crate) fn status_badge_colors(status: &str, dark: bool) -> (Rgba, Rgba) {
  let (r, g, b): (u8, u8, u8) = match status.trim() {
    "待办" => (100, 116, 139),
    "进行中" => (37, 99, 235),
    "已完成" => (5, 150, 105),
    "已归档" => (124, 58, 237),
    _ => (148, 163, 184),
  };
  let fg = if dark {
    Rgba {
      r: (r as f32 / 255.0 * 0.7 + 0.3).min(1.0),
      g: (g as f32 / 255.0 * 0.7 + 0.3).min(1.0),
      b: (b as f32 / 255.0 * 0.7 + 0.3).min(1.0),
      a: 1.0,
    }
  } else {
    Rgba {
      r: r as f32 / 255.0,
      g: g as f32 / 255.0,
      b: b as f32 / 255.0,
      a: 1.0,
    }
  };
  let bg = Rgba {
    r: fg.r,
    g: fg.g,
    b: fg.b,
    a: 0.14,
  };
  (fg, bg)
}

fn priority_badge_colors(priority: &str, dark: bool) -> (Rgba, Rgba) {
  let (r, g, b): (u8, u8, u8) = match priority.trim() {
    "高" => (225, 29, 72),
    "中" => (217, 119, 6),
    "低" => (8, 145, 178),
    _ => (148, 163, 184),
  };
  let fg = if dark {
    Rgba {
      r: (r as f32 / 255.0 * 0.75 + 0.25).min(1.0),
      g: (g as f32 / 255.0 * 0.75 + 0.25).min(1.0),
      b: (b as f32 / 255.0 * 0.75 + 0.25).min(1.0),
      a: 1.0,
    }
  } else {
    Rgba {
      r: r as f32 / 255.0,
      g: g as f32 / 255.0,
      b: b as f32 / 255.0,
      a: 1.0,
    }
  };
  let bg = Rgba {
    r: fg.r,
    g: fg.g,
    b: fg.b,
    a: 0.14,
  };
  (fg, bg)
}

/// Callbacks wired into [`database_pane_view`] from Folder Overview.
#[derive(Clone)]
pub struct DatabaseViewCallbacks {
  pub load_doc_markdown: Rc<dyn Fn(Uuid) -> String>,
  /// Called with the listed pages: fetches content this device lacks or holds an
  /// old copy of, then moves `contents_rev`.
  pub on_show_docs: Rc<dyn Fn(Vec<Uuid>)>,
  pub contents_rev: Signal<u64>,
  pub on_open_doc: Rc<dyn Fn(Uuid, String)>,
  pub on_update_doc_property: Rc<dyn Fn(Uuid, String, PropertyValue)>,
  pub on_create_record_with_status: Rc<dyn Fn(String)>,
  pub on_ai_summary: Option<Rc<dyn Fn()>>,
}

/// Helper building [`DatabaseViewCallbacks`] cleanly outside `lib.rs`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_database_callbacks(
  tree: Rc<RefCell<mica_client::PageTreeModel>>,
  cloud_session: crate::cloud_sync::CloudSessionHandles,
  vault: Rc<mica_client::storage::VaultStore>,
  e2ee_state: crate::e2ee_views::E2eeAppState,
  active_origin: Signal<String>,
  active_workspace_id: Signal<Uuid>,
  overview_folder: Signal<Option<Uuid>>,
  active_mode: Signal<u8>,
  workspace_ai_qa: crate::workspace_ai_qa::WorkspaceAiQaState,
  on_select_doc: Rc<dyn Fn(Uuid, String)>,
  on_update_doc_property: Rc<dyn Fn(Uuid, String, PropertyValue)>,
  create_page_in_parent: Rc<dyn Fn(crate::tree_dnd::CreatePlacement, String, String, bool)>,
) -> DatabaseViewCallbacks {
  let load_md: Rc<dyn Fn(Uuid) -> String> = {
    let (cs, v, e2) = (cloud_session.clone(), vault, e2ee_state);
    Rc::new(move |did: Uuid| {
      cs.page_markdown(did).unwrap_or_else(|| {
        crate::e2ee_runtime::load_local_doc_for_workspace(
          &v,
          &e2,
          &active_origin.get_untracked(),
          active_workspace_id.get_untracked(),
          did,
        )
        .unwrap_or_default()
      })
    })
  };
  DatabaseViewCallbacks {
    load_doc_markdown: load_md,
    contents_rev: cloud_session.page_copies.rev,
    on_show_docs: Rc::new(move |ids| cloud_session.load_page_copies(ids)),
    on_open_doc: Rc::new(move |did, title| {
      active_mode.set(crate::MODE_DOC);
      on_select_doc(did, title);
    }),
    on_update_doc_property,
    on_create_record_with_status: Rc::new(move |st| {
      create_page_in_parent(
        crate::tree_dnd::CreatePlacement {
          parent_id: overview_folder.get_untracked(),
          after_view_id: None,
        },
        t!("新记录").to_string(),
        new_database_record_markdown(&st),
        false,
      );
    }),
    on_ai_summary: Some(Rc::new(move || {
      let fid = overview_folder.get_untracked();
      let t = tree.borrow();
      let mut allowed = HashSet::new();
      if let Some(f) = fid {
        allowed.insert(f);
        let mut changed = true;
        while changed {
          changed = false;
          for r in t.all_live_rows() {
            if let Some(pid) = r.parent_view_id
              && allowed.contains(&pid)
              && allowed.insert(r.view_id)
            {
              changed = true;
            }
          }
        }
      }
      let doc_ids: Vec<Uuid> = t
        .all_live_rows()
        .into_iter()
        .filter(|r| {
          !r.is_folder
            && (fid.is_none() || r.parent_view_id.is_some_and(|pid| allowed.contains(&pid)))
        })
        .map(|r| r.object_id)
        .collect();
      let folder_label = fid
        .and_then(|f| t.get(f).map(|v| v.name.clone()))
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| t!("全部页面").to_string());
      drop(t);
      workspace_ai_qa.open_summary_for_docs(
        tf!(
          "{folder_label} ({} 篇)",
          "{folder_label} ({} pages)",
          doc_ids.len()
        ),
        doc_ids,
        t!(crate::workspace_ai_qa::K_WEEKLY_SUMMARY_PROMPT).to_string(),
      );
    })),
  }
}

/// Convert raw inline-edited cell input into the canonical YAML `PropertyValue`.
pub fn parse_inline_property_input(key: &str, raw: &str) -> PropertyValue {
  let trimmed = raw.trim();
  match key {
    "tags" => {
      let mut out = Vec::new();
      let mut seen = HashSet::new();
      for tok in trimmed.split([',', '，', '、', ' ', '\t', '\n', ';', '；']) {
        if let Some(tag) = normalize_tag(tok) {
          let low = tag.to_lowercase();
          if seen.insert(low) {
            out.push(tag);
          }
        }
      }
      PropertyValue::List(out)
    }
    "date" => {
      if trimmed.len() == 10 && trimmed.as_bytes()[4] == b'-' && trimmed.as_bytes()[7] == b'-' {
        PropertyValue::Date(trimmed.to_string())
      } else {
        PropertyValue::Text(trimmed.to_string())
      }
    }
    _ => infer_value(trimmed),
  }
}

/// Pure hit-test resolving which Kanban column `(status_name)` contains `page_x`.
pub fn hit_test_board_column(
  col_rects: &HashMap<String, (f32, f32, f32, f32)>,
  local_x: f32,
  local_y: f32,
) -> Option<String> {
  // Primary: exact `(x, y)` containment; fallback: nearest horizontal column band.
  for (status, &(l, t, r, b)) in col_rects {
    if local_x >= l && local_x <= r && local_y >= t - 24.0 && local_y <= b + 80.0 {
      return Some(status.clone());
    }
  }
  col_rects
    .iter()
    .find(|&(_, &(l, _, r, _))| local_x >= l && local_x <= r)
    .map(|(st, _)| st.clone())
}

type BoardColRects = Rc<RefCell<HashMap<String, (f32, f32, f32, f32)>>>;

#[derive(Clone, Copy)]
struct BoardDragState {
  dragging: Signal<Option<(Uuid, String, String)>>,
  hover_col: Signal<Option<String>>,
  pointer_local: Signal<(f32, f32)>,
  board_origin: Signal<(f32, f32)>,
}

/// Renders the shared filter/sort bar + Table / Board / Gallery structured view.
pub fn database_pane_view(
  layout: Memo<DbLayout>,
  items: Signal<Vec<OverviewItem>>,
  dark_mode: Signal<bool>,
  cb: DatabaseViewCallbacks,
) -> impl IntoElement {
  let filter = signal(DatabaseFilter::default());
  let mutation_rev = signal(0u64);
  let editing_cell: Signal<Option<(Uuid, String)>> = signal(None);
  let edit_draft = signal(String::new());
  let board_drag = BoardDragState {
    dragging: signal(None),
    hover_col: signal(None),
    pointer_local: signal((0.0, 0.0)),
    board_origin: signal((0.0, 0.0)),
  };
  let col_rects: BoardColRects = Rc::new(RefCell::new(HashMap::new()));

  view()
    .test_id("database-view-root")
    .w_full()
    .gap(px(14.0))
    .child(dynamic(move || {
      let _ = mutation_rev.get();
      // Redrawing would take the focus from a cell being typed in; closing the
      // cell redraws anyway.
      if editing_cell.get().is_none() {
        let _ = cb.contents_rev.get();
      }
      let col_rects_in = col_rects.clone();
      let dark = dark_mode.get();
      let p = palette(dark);
      let raw_items = items.get();
      let cur_filter = filter.get();
      let loader = cb.load_doc_markdown.clone();
      let listed = raw_items.iter().filter(|it| !it.is_folder);
      (cb.on_show_docs)(listed.map(|it| it.object_id).collect());

      let all_records: Vec<DatabaseRecord> = raw_items
        .iter()
        .filter(|it| !it.is_folder)
        .map(|it| {
          let md = loader(it.object_id);
          extract_database_record(it, &md)
        })
        .collect();

      let mut distinct_statuses: Vec<String> = Vec::new();
      let mut distinct_tags: Vec<String> = Vec::new();
      let mut custom_cols: Vec<String> = Vec::new();
      for r in &all_records {
        if !distinct_statuses.contains(&r.status) {
          distinct_statuses.push(r.status.clone());
        }
        for t in &r.tags {
          if !distinct_tags.iter().any(|x| x.eq_ignore_ascii_case(t)) {
            distinct_tags.push(t.clone());
          }
        }
        for (k, _) in &r.custom_fields {
          if custom_cols.len() < 2 && !custom_cols.contains(k) {
            custom_cols.push(k.clone());
          }
        }
      }

      let filtered = filter_and_sort_records(&all_records, &cur_filter);
      let total_count = all_records.len();
      let shown_count = filtered.len();

      let on_prop_wrap: Rc<dyn Fn(Uuid, String, PropertyValue)> = {
        let orig_cb = cb.on_update_doc_property.clone();
        Rc::new(move |did, k, v| {
          orig_cb(did, k, v);
          mutation_rev.update(|n| *n = n.wrapping_add(1));
        })
      };

      let on_create = cb.on_create_record_with_status.clone();

      // 1. Toolbar: search + status/priority/tag filter pills + sort + `+ 新建记录`
      let mut status_row = view().flex_row().flex_wrap().items_center().gap(px(5.0));
      status_row = status_row.child(filter_chip(
        "db-filter-status-all",
        t!("全部状态"),
        cur_filter.status.is_none(),
        p,
        dark_mode,
        move || {
          filter.update(|f| f.status = None);
        },
      ));
      for (i, st) in distinct_statuses.iter().take(6).enumerate() {
        let active = cur_filter.status.as_deref() == Some(st.as_str());
        let st_c = st.clone();
        status_row = status_row.child(filter_chip(
          &format!("db-filter-status-{i}"),
          &value_label(st),
          active,
          p,
          dark_mode,
          move || {
            filter.update(|f| {
              if f.status.as_deref() == Some(st_c.as_str()) {
                f.status = None;
              } else {
                f.status = Some(st_c.clone());
              }
            });
          },
        ));
      }
      for pr in CANONICAL_PRIORITIES {
        let active = cur_filter.priority.as_deref() == Some(pr);
        status_row = status_row.child(filter_chip(
          &format!("db-filter-priority-{pr}"),
          &tf!("优先级:{}", "Priority: {}", value_label(pr)),
          active,
          p,
          dark_mode,
          move || {
            filter.update(|f| {
              if f.priority.as_deref() == Some(pr) {
                f.priority = None;
              } else {
                f.priority = Some(pr.to_string());
              }
            });
          },
        ));
      }
      for (i, tg) in distinct_tags.iter().take(6).enumerate() {
        let active = cur_filter
          .tag
          .as_deref()
          .is_some_and(|t| t.eq_ignore_ascii_case(tg));
        let tg_c = tg.clone();
        status_row = status_row.child(filter_chip(
          &format!("db-filter-tag-{i}"),
          &format!("#{tg}"),
          active,
          p,
          dark_mode,
          move || {
            filter.update(|f| {
              if f
                .tag
                .as_deref()
                .is_some_and(|t| t.eq_ignore_ascii_case(&tg_c))
              {
                f.tag = None;
              } else {
                f.tag = Some(tg_c.clone());
              }
            });
          },
        ));
      }

      let toolbar = view()
        .test_id("db-toolbar")
        .w_full()
        .p(px(12.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.surface_sunken)
        .gap(px(8.0))
        .child(
          view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
              view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                  input()
                    .test_id("db-search-input")
                    .placeholder(ui("筛选标题、状态、标签或自定义字段…"))
                    .w(px(240.0))
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(p.border_normal)
                    .bg(p.surface_base)
                    .text_size(px(12.0))
                    .text_color(p.text_primary)
                    .value(move || filter.get().query)
                    .on_change(move |v: &str| {
                      let next = v.to_owned();
                      filter.update(|f| f.query = next.clone());
                    }),
                )
                .child(
                  text(tf!(
                    "显示 {shown_count} / {total_count} 条",
                    "Showing {shown_count} of {total_count}"
                  ))
                  .test_id("db-record-count")
                  .text_size(px(11.5))
                  .text_color(p.text_muted),
                )
                .child(when(
                  {
                    let is_f = cur_filter.is_filtered();
                    move || is_f
                  },
                  move || {
                    button()
                      .test_id("db-filter-clear")
                      .px(px(8.0))
                      .h(px(24.0))
                      .items_center()
                      .justify_center()
                      .rounded(px(5.0))
                      .border_1()
                      .border_color(p.border_normal)
                      .bg(p.surface_base)
                      .on_press(move || filter.set(DatabaseFilter::default()))
                      .child(
                        text("清空筛选")
                          .text_size(px(11.0))
                          .text_color(p.text_muted),
                      )
                  },
                )),
            )
            .child(
              view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(sort_pill(
                  "db-sort-title",
                  t!("标题"),
                  DbSortField::Title,
                  &cur_filter,
                  filter,
                  p,
                ))
                .child(sort_pill(
                  "db-sort-status",
                  t!("状态"),
                  DbSortField::Status,
                  &cur_filter,
                  filter,
                  p,
                ))
                .child(sort_pill(
                  "db-sort-priority",
                  t!("优先级"),
                  DbSortField::Priority,
                  &cur_filter,
                  filter,
                  p,
                ))
                .child(sort_pill(
                  "db-sort-date",
                  t!("日期"),
                  DbSortField::Date,
                  &cur_filter,
                  filter,
                  p,
                ))
                .child(
                  button()
                    .test_id("db-new-record-btn")
                    .px(px(10.0))
                    .h(px(28.0))
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .bg(p.accent)
                    .on_press(move || {
                      let st = filter
                        .get_untracked()
                        .status
                        .unwrap_or_else(|| "待办".to_string());
                      on_create(st);
                    })
                    .child(
                      text("+ 新建记录")
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.on_primary),
                    ),
                ),
            ),
        )
        .child(status_row);

      let body = match layout.get() {
        DbLayout::Table => render_table_view(
          &filtered,
          &custom_cols,
          dark,
          p,
          dark_mode,
          editing_cell,
          edit_draft,
          cb.on_open_doc.clone(),
          on_prop_wrap,
        ),
        DbLayout::Board => render_board_view(
          &filtered,
          dark,
          p,
          dark_mode,
          board_drag,
          col_rects_in,
          cb.on_open_doc.clone(),
          on_prop_wrap,
          cb.on_create_record_with_status.clone(),
        ),
        DbLayout::Gallery => render_gallery_view(
          &filtered,
          dark,
          p,
          dark_mode,
          cb.on_open_doc.clone(),
          on_prop_wrap,
        ),
      };

      view().w_full().gap(px(12.0)).child(toolbar).child(body)
    }))
}

fn filter_chip(
  tid: &str,
  label: &str,
  active: bool,
  p: MicaPalette,
  dark_mode: Signal<bool>,
  on_click: impl Fn() + 'static,
) -> AnyElement {
  button()
    .test_id(tid)
    .px(px(8.0))
    .h(px(22.0))
    .rounded(px(999.0))
    .border_1()
    .border_color(if active { p.accent } else { p.border_subtle })
    .bg(if active {
      p.accent_soft
    } else {
      p.surface_base
    })
    .items_center()
    .justify_center()
    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
    .on_press(on_click)
    .child(
      text(label.to_string())
        .text_size(px(11.0))
        .font_weight(if active {
          FontWeight::SEMIBOLD
        } else {
          FontWeight::NORMAL
        })
        .text_color(if active { p.accent } else { p.text_muted }),
    )
    .into_element()
}

fn sort_pill(
  tid: &str,
  label: &str,
  field: DbSortField,
  cur: &DatabaseFilter,
  filter: Signal<DatabaseFilter>,
  p: MicaPalette,
) -> AnyElement {
  let active = cur.sort_field == field;
  let suffix = if active {
    if cur.sort_asc { " ↑" } else { " ↓" }
  } else {
    ""
  };
  button()
    .test_id(tid)
    .px(px(7.0))
    .h(px(24.0))
    .rounded(px(5.0))
    .border_1()
    .border_color(if active { p.accent } else { p.border_subtle })
    .bg(if active {
      p.accent_soft
    } else {
      p.surface_base
    })
    .items_center()
    .justify_center()
    .on_press(move || {
      filter.update(|f| {
        if f.sort_field == field {
          f.sort_asc = !f.sort_asc;
        } else {
          f.sort_field = field;
          f.sort_asc = true;
        }
      });
    })
    .child(
      text(format!("{label}{suffix}"))
        .text_size(px(11.0))
        .text_color(if active { p.accent } else { p.text_muted }),
    )
    .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_table_view(
  records: &[DatabaseRecord],
  custom_cols: &[String],
  dark: bool,
  p: MicaPalette,
  dark_mode: Signal<bool>,
  editing_cell: Signal<Option<(Uuid, String)>>,
  edit_draft: Signal<String>,
  on_open: Rc<dyn Fn(Uuid, String)>,
  on_prop: Rc<dyn Fn(Uuid, String, PropertyValue)>,
) -> AnyElement {
  let mut header = view()
    .w_full()
    .h(px(34.0))
    .px(px(12.0))
    .border_b_1()
    .border_color(p.border_normal)
    .bg(p.surface_sunken)
    .flex_row()
    .items_center()
    .gap(px(10.0))
    .child(
      text("标题")
        .flex_1()
        .min_w(px(140.0))
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_muted),
    )
    .child(
      text("状态")
        .w(px(88.0))
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_muted),
    )
    .child(
      text("优先级")
        .w(px(68.0))
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_muted),
    )
    .child(
      text("日期")
        .w(px(96.0))
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_muted),
    )
    .child(
      text("标签")
        .w(px(150.0))
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_muted),
    );
  for c in custom_cols {
    header = header.child(
      text(c.clone())
        .w(px(96.0))
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_muted)
        .truncate(),
    );
  }
  header = header
    .child(
      text("关联 / 汇总")
        .w(px(148.0))
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_muted),
    )
    .child(
      text("修改时间")
        .w(px(108.0))
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_muted),
    );

  let rel_ctx = use_context::<crate::embedded_db::EmbeddedDbContext>();
  let rel_map = rel_ctx
    .as_ref()
    .map(|c| {
      let tree = c.tree.borrow();
      let rows = tree.all_live_rows();
      let doc_of_view = rows.iter().map(|r| (r.view_id, r.object_id)).collect();
      let all_docs: Vec<(Uuid, String, String)> = rows
        .into_iter()
        .filter(|r| !r.is_folder)
        .map(|r| {
          let md = c.cloud_session.page_markdown(r.object_id);
          (r.object_id, r.name, md.unwrap_or_default())
        })
        .collect();
      let rel_map = crate::embedded_db::compute_relations_and_rollups(&all_docs, &doc_of_view);
      c.load_relation_targets(&rel_map, records.iter().map(|r| r.doc_id));
      rel_map
    })
    .unwrap_or_default();

  let mut table = view()
    .test_id("db-table-view")
    .w_full()
    .rounded(px(10.0))
    .border_1()
    .border_color(p.border_subtle)
    .overflow_hidden()
    .child(header);

  if records.is_empty() {
    table = table.child(
      view()
        .w_full()
        .py(px(28.0))
        .items_center()
        .justify_center()
        .child(
          text("当前筛选下无匹配记录，点击右上角「+ 新建记录」即可创建带结构化属性的页面。")
            .text_size(px(12.5))
            .text_color(p.text_muted),
        ),
    );
    return table.into_element();
  }

  for (i, rec) in records.iter().enumerate() {
    let open_cb = on_open.clone();
    let prop_st = on_prop.clone();
    let prop_pr = on_prop.clone();
    let did = rec.doc_id;
    let title_open = rec.title.clone();
    let cur_st = rec.status.clone();
    let cur_pr = rec.priority.clone();
    let (st_fg, st_bg) = status_badge_colors(&rec.status, dark);
    let (pr_fg, pr_bg) = priority_badge_colors(&rec.priority, dark);

    let cur_editing = editing_cell.get_untracked();
    let is_editing_date = cur_editing
      .as_ref()
      .is_some_and(|(id, k)| *id == did && k == "date");
    let is_editing_tags = cur_editing
      .as_ref()
      .is_some_and(|(id, k)| *id == did && k == "tags");

    let date_cell: AnyElement = if is_editing_date {
      let prop_sub = on_prop.clone();
      let prop_blur = on_prop.clone();
      input()
        .test_id("db-inline-cell-input")
        .auto_focus(true)
        .submit_behavior(SubmitBehavior::Submit)
        .placeholder("YYYY-MM-DD")
        .w(px(96.0))
        .h(px(24.0))
        .px(px(6.0))
        .rounded(px(5.0))
        .border_1()
        .border_color(p.accent)
        .bg(p.surface_sunken)
        .text_size(px(11.5))
        .text_color(p.text_primary)
        .value(move || edit_draft.get())
        .on_change(move |v: &str| edit_draft.set(v.to_owned()))
        .on_key_press(move |k: &str| {
          if k == "Escape" {
            editing_cell.set(None);
          }
        })
        .on_submit(move |v: &str| {
          editing_cell.set(None);
          prop_sub(
            did,
            "date".to_string(),
            parse_inline_property_input("date", v),
          );
        })
        .on_blur(move || {
          if editing_cell.get_untracked() == Some((did, "date".to_string())) {
            let v = edit_draft.get_untracked();
            editing_cell.set(None);
            prop_blur(
              did,
              "date".to_string(),
              parse_inline_property_input("date", &v),
            );
          }
        })
        .into_element()
    } else {
      let date_init = rec.date.clone();
      button()
        .test_id(&format!("db-row-date-{i}"))
        .w(px(96.0))
        .h(px(24.0))
        .px(px(4.0))
        .rounded(px(5.0))
        .items_center()
        .justify_start()
        .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
        .on_press(move || {
          edit_draft.set(date_init.clone());
          editing_cell.set(Some((did, "date".to_string())));
        })
        .child(
          text(if rec.date.is_empty() {
            "—".to_string()
          } else {
            rec.date.clone()
          })
          .text_size(px(11.5))
          .text_color(p.text_muted),
        )
        .into_element()
    };

    let tags_cell_el: AnyElement = if is_editing_tags {
      let prop_sub = on_prop.clone();
      let prop_blur = on_prop.clone();
      input()
        .test_id("db-inline-cell-input")
        .auto_focus(true)
        .submit_behavior(SubmitBehavior::Submit)
        .placeholder(ui("标签1, 标签2"))
        .w(px(150.0))
        .h(px(24.0))
        .px(px(6.0))
        .rounded(px(5.0))
        .border_1()
        .border_color(p.accent)
        .bg(p.surface_sunken)
        .text_size(px(11.5))
        .text_color(p.text_primary)
        .value(move || edit_draft.get())
        .on_change(move |v: &str| edit_draft.set(v.to_owned()))
        .on_key_press(move |k: &str| {
          if k == "Escape" {
            editing_cell.set(None);
          }
        })
        .on_submit(move |v: &str| {
          editing_cell.set(None);
          prop_sub(
            did,
            "tags".to_string(),
            parse_inline_property_input("tags", v),
          );
        })
        .on_blur(move || {
          if editing_cell.get_untracked() == Some((did, "tags".to_string())) {
            let v = edit_draft.get_untracked();
            editing_cell.set(None);
            prop_blur(
              did,
              "tags".to_string(),
              parse_inline_property_input("tags", &v),
            );
          }
        })
        .into_element()
    } else {
      let tags_init = rec.tags.join(", ");
      let mut tags_inner = view()
        .w(px(150.0))
        .min_h(px(24.0))
        .px(px(4.0))
        .rounded(px(5.0))
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(4.0));
      if rec.tags.is_empty() {
        tags_inner = tags_inner.child(text("+ 标签").text_size(px(10.5)).text_color(p.text_faint));
      } else {
        for t in rec.tags.iter().take(3) {
          let fg = tag_color_rgba(t, dark, 1.0);
          let bg = tag_color_rgba(t, dark, 0.12);
          tags_inner = tags_inner.child(
            view()
              .px(px(6.0))
              .py(px(1.5))
              .rounded(px(999.0))
              .bg(bg)
              .child(text(format!("#{t}")).text_size(px(10.5)).text_color(fg)),
          );
        }
      }
      button()
        .test_id(&format!("db-row-tags-{i}"))
        .rounded(px(5.0))
        .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
        .on_press(move || {
          edit_draft.set(tags_init.clone());
          editing_cell.set(Some((did, "tags".to_string())));
        })
        .child(tags_inner)
        .into_element()
    };

    let mut row = view()
      .w_full()
      .min_h(px(38.0))
      .px(px(12.0))
      .py(px(6.0))
      .border_b_1()
      .border_color(p.border_subtle)
      .bg(p.surface_base)
      .flex_row()
      .items_center()
      .gap(px(10.0))
      .child(
        button()
          .test_id(&format!("db-row-open-{i}"))
          .flex_1()
          .min_w(px(140.0))
          .flex_row()
          .items_center()
          .gap(px(6.0))
          .on_press(move || open_cb(did, title_open.clone()))
          .child(text(rec.icon.clone().unwrap_or_else(|| "📄".to_string())).text_size(px(13.0)))
          .child(
            text(rec.title.clone())
              .text_size(px(13.0))
              .font_weight(FontWeight::MEDIUM)
              .text_color(p.text_primary)
              .truncate(),
          ),
      )
      .child(
        view().w(px(88.0)).flex_row().items_center().child(
          button()
            .test_id(&format!("db-row-status-{i}"))
            .px(px(8.0))
            .h(px(22.0))
            .rounded(px(999.0))
            .bg(st_bg)
            .items_center()
            .justify_center()
            .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
            .on_press(move || {
              let next = next_status_value(&cur_st);
              prop_st(
                did,
                "status".to_string(),
                PropertyValue::Text(next.to_string()),
              );
            })
            .child(
              text(value_label(&rec.status))
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(st_fg),
            ),
        ),
      )
      .child(
        view().w(px(68.0)).flex_row().items_center().child(
          button()
            .test_id(&format!("db-row-priority-{i}"))
            .px(px(8.0))
            .h(px(22.0))
            .rounded(px(5.0))
            .bg(if rec.priority.is_empty() {
              p.surface_sunken
            } else {
              pr_bg
            })
            .items_center()
            .justify_center()
            .on_press(move || {
              let next = next_priority_value(&cur_pr);
              prop_pr(
                did,
                "priority".to_string(),
                PropertyValue::Text(next.to_string()),
              );
            })
            .child(
              text(if rec.priority.is_empty() {
                "—".to_string()
              } else {
                value_label(&rec.priority)
              })
              .text_size(px(11.0))
              .font_weight(FontWeight::MEDIUM)
              .text_color(if rec.priority.is_empty() {
                p.text_faint
              } else {
                pr_fg
              }),
            ),
        ),
      )
      .child(date_cell)
      .child(tags_cell_el);

    for (col_idx, col_key) in custom_cols.iter().enumerate() {
      let val = rec
        .custom_fields
        .iter()
        .find(|(k, _)| k == col_key)
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
      let is_editing_custom = cur_editing
        .as_ref()
        .is_some_and(|(id, k)| *id == did && k == col_key);
      if is_editing_custom {
        let key_sub = col_key.clone();
        let key_blur = col_key.clone();
        let key_chk = col_key.clone();
        let prop_sub = on_prop.clone();
        let prop_blur = on_prop.clone();
        row = row.child(
          input()
            .test_id("db-inline-cell-input")
            .auto_focus(true)
            .submit_behavior(SubmitBehavior::Submit)
            .w(px(96.0))
            .h(px(24.0))
            .px(px(6.0))
            .rounded(px(5.0))
            .border_1()
            .border_color(p.accent)
            .bg(p.surface_sunken)
            .text_size(px(11.5))
            .text_color(p.text_primary)
            .value(move || edit_draft.get())
            .on_change(move |v: &str| edit_draft.set(v.to_owned()))
            .on_key_press(move |k: &str| {
              if k == "Escape" {
                editing_cell.set(None);
              }
            })
            .on_submit(move |v: &str| {
              editing_cell.set(None);
              prop_sub(
                did,
                key_sub.clone(),
                parse_inline_property_input(&key_sub, v),
              );
            })
            .on_blur(move || {
              if editing_cell.get_untracked() == Some((did, key_chk.clone())) {
                let v = edit_draft.get_untracked();
                editing_cell.set(None);
                prop_blur(
                  did,
                  key_blur.clone(),
                  parse_inline_property_input(&key_blur, &v),
                );
              }
            }),
        );
      } else {
        let val_init = val.clone();
        let key_open = col_key.clone();
        row = row.child(
          button()
            .test_id(&format!("db-row-custom-{i}-{col_idx}"))
            .w(px(96.0))
            .h(px(24.0))
            .px(px(4.0))
            .rounded(px(5.0))
            .items_center()
            .justify_start()
            .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
            .on_press(move || {
              edit_draft.set(val_init.clone());
              editing_cell.set(Some((did, key_open.clone())));
            })
            .child(
              text(if val.is_empty() {
                "—".to_string()
              } else {
                val
              })
              .text_size(px(11.5))
              .text_color(p.text_muted)
              .truncate(),
            ),
        );
      }
    }

    let rel_summary = rel_map.get(&did).cloned().unwrap_or_default();
    let rel_badge = rel_summary.format_badge("done_percent");
    let mut rel_cell = view()
      .test_id(&format!("db-row-relation-{i}"))
      .w(px(148.0))
      .flex_row()
      .items_center()
      .gap(px(4.0))
      .flex_wrap();
    if rel_summary.targets.is_empty() {
      rel_cell = rel_cell.child(text("—").text_size(px(11.0)).text_color(p.text_faint));
    } else {
      for target in rel_summary.targets.iter().take(1) {
        let tid_doc = target.doc_id;
        let t_title = target.title.clone();
        let open_rel = on_open.clone();
        rel_cell = rel_cell.child(
          button()
            .px(px(5.0))
            .h(px(20.0))
            .rounded(px(4.0))
            .bg(p.surface_sunken)
            .border_1()
            .border_color(p.border_subtle)
            .items_center()
            .justify_center()
            .on_press(move || open_rel(tid_doc, t_title.clone()))
            .child(
              text(format!("↗ {}", target.title))
                .text_size(px(10.5))
                .text_color(p.text_primary)
                .truncate(),
            ),
        );
      }
      if !rel_badge.is_empty() {
        rel_cell = rel_cell.child(
          text(rel_badge)
            .text_size(px(10.5))
            .text_color(p.accent)
            .truncate(),
        );
      }
    }

    row = row.child(rel_cell).child(
      text(rec.updated_label.clone())
        .w(px(108.0))
        .text_size(px(11.5))
        .text_color(p.text_faint),
    );
    table = table.child(row);
  }
  table.into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_board_view(
  records: &[DatabaseRecord],
  dark: bool,
  p: MicaPalette,
  dark_mode: Signal<bool>,
  board_drag: BoardDragState,
  col_rects: BoardColRects,
  on_open: Rc<dyn Fn(Uuid, String)>,
  on_prop: Rc<dyn Fn(Uuid, String, PropertyValue)>,
  on_create_in_col: Rc<dyn Fn(String)>,
) -> AnyElement {
  let groups = group_records_by_status(records);
  let col_names: Vec<String> = groups.iter().map(|(c, _)| c.clone()).collect();
  let mut board = view()
    .test_id("db-board-view")
    .relative()
    .w_full()
    .flex_row()
    .flex_wrap()
    .items_start()
    .gap(px(12.0))
    .on_layout(move |b: &Bounds<Points>| {
      board_drag.board_origin.set((b.origin.x.0, b.origin.y.0));
    });

  for (col_idx, (col_status, cards)) in groups.into_iter().enumerate() {
    let (st_fg, st_bg) = status_badge_colors(&col_status, dark);
    let add_cb = on_create_in_col.clone();
    let col_st_add = col_status.clone();
    let col_st_layout = col_status.clone();
    let col_st_hover = col_status.clone();
    let col_st_hint = col_status.clone();
    let rects_layout = col_rects.clone();
    let prev_status = col_idx
      .checked_sub(1)
      .and_then(|i| col_names.get(i))
      .cloned();
    let next_status = col_names.get(col_idx + 1).cloned();

    let mut col_el = view()
      .test_id(&format!("db-board-col-{col_idx}"))
      .w(px(264.0))
      .p(px(10.0))
      .rounded(px(10.0))
      .border_1()
      .border_color(move || {
        let hovered = board_drag.hover_col.get().as_deref() == Some(col_st_hover.as_str());
        let p_in = palette(dark_mode.get());
        if hovered {
          p_in.accent
        } else {
          p_in.border_subtle
        }
      })
      .bg(p.surface_sunken)
      .gap(px(8.0))
      .on_layout(move |b: &Bounds<Points>| {
        rects_layout.borrow_mut().insert(
          col_st_layout.clone(),
          (
            b.origin.x.0,
            b.origin.y.0,
            b.origin.x.0 + b.size.width.0,
            b.origin.y.0 + b.size.height.0,
          ),
        );
      })
      .child(
        view()
          .w_full()
          .flex_row()
          .items_center()
          .justify_between()
          .child(
            view()
              .flex_row()
              .items_center()
              .gap(px(6.0))
              .child(
                view()
                  .px(px(8.0))
                  .py(px(2.0))
                  .rounded(px(999.0))
                  .bg(st_bg)
                  .child(
                    text(value_label(&col_status))
                      .text_size(px(12.0))
                      .font_weight(FontWeight::SEMIBOLD)
                      .text_color(st_fg),
                  ),
              )
              .child(
                text(cards.len().to_string())
                  .text_size(px(11.5))
                  .text_color(p.text_faint),
              ),
          )
          .child(
            button()
              .test_id(&format!("db-board-add-{col_idx}"))
              .px(px(6.0))
              .h(px(22.0))
              .rounded(px(5.0))
              .items_center()
              .justify_center()
              .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
              .on_press(move || add_cb(col_st_add.clone()))
              .child(text("+ 新建").text_size(px(11.0)).text_color(p.text_muted)),
          ),
      )
      .child(when(
        {
          let cst = col_st_hint.clone();
          move || {
            board_drag.hover_col.get().as_deref() == Some(cst.as_str())
              && board_drag
                .dragging
                .get()
                .is_some_and(|(_, src, _)| src != cst)
          }
        },
        {
          let cst = col_st_hint;
          move || {
            let p_in = palette(dark_mode.get());
            view()
              .test_id(&format!("db-board-drop-hint-{col_idx}"))
              .w_full()
              .py(px(6.0))
              .rounded(px(6.0))
              .border_1()
              .border_color(p_in.accent)
              .bg(p_in.accent_soft)
              .items_center()
              .justify_center()
              .child(
                text(tf!(
                  "松手移入「{cst}」",
                  "Drop to move to “{cst}”",
                  cst = value_label(&cst)
                ))
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p_in.accent),
              )
          }
        },
      ));

    for (card_idx, rec) in cards.into_iter().enumerate() {
      let open_cb = on_open.clone();
      let did = rec.doc_id;
      let title_open = rec.title.clone();
      let (pr_fg, pr_bg) = priority_badge_colors(&rec.priority, dark);

      let mut meta_row = view().flex_row().flex_wrap().items_center().gap(px(4.0));
      if !rec.priority.is_empty() {
        meta_row = meta_row.child(
          view()
            .px(px(6.0))
            .py(px(1.5))
            .rounded(px(4.0))
            .bg(pr_bg)
            .child(
              text(tf!("优先级:{}", "Priority: {}", value_label(&rec.priority)))
                .text_size(px(10.5))
                .text_color(pr_fg),
            ),
        );
      }
      if !rec.date.is_empty() {
        meta_row = meta_row.child(
          text(rec.date.clone())
            .text_size(px(10.5))
            .text_color(p.text_faint),
        );
      }
      for t in rec.tags.iter().take(3) {
        let fg = tag_color_rgba(t, dark, 1.0);
        let bg = tag_color_rgba(t, dark, 0.12);
        meta_row = meta_row.child(
          view()
            .px(px(5.0))
            .py(px(1.5))
            .rounded(px(999.0))
            .bg(bg)
            .child(text(format!("#{t}")).text_size(px(10.0)).text_color(fg)),
        );
      }

      let mut move_bar = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_end()
        .gap(px(4.0));
      if let Some(prev_st) = prev_status.clone() {
        let prop_prev = on_prop.clone();
        move_bar = move_bar.child(
          button()
            .test_id(&format!("db-board-move-prev-{col_idx}-{card_idx}"))
            .px(px(6.0))
            .h(px(20.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(p.border_subtle)
            .items_center()
            .justify_center()
            .on_press(move || {
              prop_prev(
                did,
                "status".to_string(),
                PropertyValue::Text(prev_st.clone()),
              );
            })
            .child(text("←").text_size(px(10.5)).text_color(p.text_muted)),
        );
      }
      if let Some(next_st) = next_status.clone() {
        let prop_next = on_prop.clone();
        move_bar = move_bar.child(
          button()
            .test_id(&format!("db-board-move-next-{col_idx}-{card_idx}"))
            .px(px(6.0))
            .h(px(20.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(p.border_subtle)
            .items_center()
            .justify_center()
            .on_press(move || {
              prop_next(
                did,
                "status".to_string(),
                PropertyValue::Text(next_st.clone()),
              );
            })
            .child(text("→").text_size(px(10.5)).text_color(p.text_muted)),
        );
      }

      let drag_start = Rc::new(Cell::new((0.0_f32, 0.0_f32)));
      let drag_active = Rc::new(Cell::new(false));
      let ds_grant = drag_start.clone();
      let da_grant = drag_active.clone();
      let ds_move = drag_start;
      let da_move = drag_active.clone();
      let da_rel = drag_active.clone();
      let da_term = drag_active;
      let rects_move = col_rects.clone();
      let src_status_drag = col_status.clone();
      let src_status_rel = col_status.clone();
      let title_drag = rec.title.clone();
      let prop_drop = on_prop.clone();

      col_el = col_el.child(
        view()
          .w_full()
          .p(px(10.0))
          .rounded(px(8.0))
          .border_1()
          .border_color(p.border_subtle)
          .bg(p.surface_base)
          .opacity(move || {
            if board_drag
              .dragging
              .get()
              .is_some_and(|(id, _, _)| id == did)
            {
              0.45_f32
            } else {
              1.0_f32
            }
          })
          .gap(px(6.0))
          .claim_touches(TouchClaim::on_move().block_native(true))
          .keep_touches(true)
          .on_responder_grant(move |e: &ResponderEvent| {
            ds_grant.set((e.page.x.0, e.page.y.0));
            da_grant.set(false);
          })
          .on_responder_move(move |e: &ResponderEvent| {
            let (sx, sy) = ds_move.get();
            if !da_move.get() && (e.page.x.0 - sx).hypot(e.page.y.0 - sy) >= 10.0 {
              da_move.set(true);
              board_drag
                .dragging
                .set(Some((did, src_status_drag.clone(), title_drag.clone())));
            }
            if da_move.get() {
              let (ox, oy) = board_drag.board_origin.get_untracked();
              let lx = e.page.x.0 - ox;
              let ly = e.page.y.0 - oy;
              board_drag.pointer_local.set((lx, ly));
              let target = hit_test_board_column(&rects_move.borrow(), lx, ly);
              if board_drag.hover_col.get_untracked() != target {
                board_drag.hover_col.set(target);
              }
            }
          })
          .on_responder_release(move |_: &ResponderEvent| {
            if da_rel.replace(false) {
              let target = board_drag.hover_col.get_untracked();
              board_drag.dragging.set(None);
              board_drag.hover_col.set(None);
              if let Some(next_st) = target
                && next_st != src_status_rel
              {
                prop_drop(did, "status".to_string(), PropertyValue::Text(next_st));
              }
            }
          })
          .on_responder_terminate(move |_: &ResponderEvent| {
            if da_term.replace(false) {
              board_drag.dragging.set(None);
              board_drag.hover_col.set(None);
            }
          })
          .child(
            button()
              .test_id(&format!("db-board-card-{col_idx}-{card_idx}"))
              .w_full()
              .flex_row()
              .items_center()
              .gap(px(6.0))
              .on_press(move || open_cb(did, title_open.clone()))
              .child(text(rec.icon.clone().unwrap_or_else(|| "📄".to_string())).text_size(px(13.0)))
              .child(
                text(rec.title)
                  .text_size(px(13.0))
                  .font_weight(FontWeight::MEDIUM)
                  .text_color(p.text_primary)
                  .truncate(),
              ),
          )
          .child(when(
            {
              let has = !rec.preview_text.is_empty();
              move || has
            },
            move || {
              text(rec.preview_text.clone())
                .text_size(px(11.5))
                .text_color(p.text_muted)
                .truncate()
            },
          ))
          .child(meta_row)
          .child(move_bar),
      );
    }

    board = board.child(col_el);
  }
  board = board.child(when(
    move || board_drag.dragging.get().is_some(),
    move || {
      let title = board_drag
        .dragging
        .get()
        .map(|(_, _, t)| t)
        .unwrap_or_default();
      let p_in = palette(dark_mode.get());
      view()
        .test_id("db-board-drag-ghost")
        .absolute()
        .left(move || px((board_drag.pointer_local.get().0 - 60.0).max(0.0)))
        .top(move || px((board_drag.pointer_local.get().1 - 16.0).max(0.0)))
        .pointer_events(PointerEvents::None)
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(p_in.accent)
        .bg(p_in.surface_overlay)
        .shadow_lg()
        .z_index(40)
        .child(
          text(format!("⇄ {title}"))
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p_in.text_primary),
        )
    },
  ));
  board.into_element()
}

fn render_gallery_view(
  records: &[DatabaseRecord],
  dark: bool,
  p: MicaPalette,
  dark_mode: Signal<bool>,
  on_open: Rc<dyn Fn(Uuid, String)>,
  on_prop: Rc<dyn Fn(Uuid, String, PropertyValue)>,
) -> AnyElement {
  let mut grid = view()
    .test_id("db-gallery-view")
    .w_full()
    .flex_row()
    .flex_wrap()
    .gap(px(14.0));

  if records.is_empty() {
    return grid
      .child(
        text("当前筛选下暂无画廊卡片。")
          .text_size(px(12.5))
          .text_color(p.text_muted),
      )
      .into_element();
  }

  for (i, rec) in records.iter().enumerate() {
    let open_cb = on_open.clone();
    let prop_st = on_prop.clone();
    let did = rec.doc_id;
    let title_open = rec.title.clone();
    let cur_st = rec.status.clone();
    let (st_fg, st_bg) = status_badge_colors(&rec.status, dark);
    let (pr_fg, pr_bg) = priority_badge_colors(&rec.priority, dark);

    let mut tags_row = view().flex_row().flex_wrap().gap(px(4.0));
    for t in rec.tags.iter().take(4) {
      let fg = tag_color_rgba(t, dark, 1.0);
      let bg = tag_color_rgba(t, dark, 0.12);
      tags_row = tags_row.child(
        view()
          .px(px(6.0))
          .py(px(1.5))
          .rounded(px(999.0))
          .bg(bg)
          .child(text(format!("#{t}")).text_size(px(10.5)).text_color(fg)),
      );
    }

    grid = grid.child(
      view()
        .test_id(&format!("db-gallery-card-{i}"))
        .w(px(268.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.surface_raised)
        .overflow_hidden()
        .child(
          // Mini preview header strip
          view()
            .w_full()
            .h(px(76.0))
            .p(px(12.0))
            .bg(p.surface_sunken)
            .border_b_1()
            .border_color(p.border_subtle)
            .child(
              text(if rec.preview_text.is_empty() {
                t!("暂无正文摘要").to_string()
              } else {
                rec.preview_text.clone()
              })
              .text_size(px(11.5))
              .text_color(p.text_muted),
            ),
        )
        .child(
          view()
            .w_full()
            .p(px(12.0))
            .gap(px(8.0))
            .child(
              button()
                .test_id(&format!("db-gallery-open-{i}"))
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                .on_press(move || open_cb(did, title_open.clone()))
                .child(
                  text(rec.icon.clone().unwrap_or_else(|| "📄".to_string())).text_size(px(14.0)),
                )
                .child(
                  text(rec.title.clone())
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_primary)
                    .truncate(),
                ),
            )
            .child({
              let pr_text = value_label(&rec.priority);
              let date_text = rec.date.clone();
              let st_text = value_label(&rec.status);
              let has_pr = !pr_text.is_empty();
              let has_date = !date_text.is_empty();
              view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0))
                .child(
                  button()
                    .test_id(&format!("db-gallery-status-{i}"))
                    .px(px(7.0))
                    .h(px(21.0))
                    .rounded(px(999.0))
                    .bg(st_bg)
                    .items_center()
                    .justify_center()
                    .on_press(move || {
                      let next = next_status_value(&cur_st);
                      prop_st(
                        did,
                        "status".to_string(),
                        PropertyValue::Text(next.to_string()),
                      );
                    })
                    .child(
                      text(st_text)
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(st_fg),
                    ),
                )
                .child(when(
                  move || has_pr,
                  move || {
                    view()
                      .px(px(6.0))
                      .py(px(1.5))
                      .rounded(px(4.0))
                      .bg(pr_bg)
                      .child(
                        text(tf!("优先级:{pr_text}", "Priority: {pr_text}"))
                          .text_size(px(10.5))
                          .text_color(pr_fg),
                      )
                  },
                ))
                .child(when(
                  move || has_date,
                  move || {
                    text(date_text.clone())
                      .text_size(px(10.5))
                      .text_color(p.text_faint)
                  },
                ))
            })
            .child(tags_row),
        ),
    );
  }
  grid.into_element()
}

#[cfg(test)]
mod tests {
  use super::*;

  fn dummy_item(name: &str) -> OverviewItem {
    let id = Uuid::new_v4();
    OverviewItem {
      view_id: id,
      object_id: id,
      name: name.to_string(),
      icon: None,
      is_folder: false,
      child_count: 0,
      updated_label: "刚刚".to_string(),
      created_label: "今天 10:00".to_string(),
      modified_col_label: "今天 10:00".to_string(),
      visited_label: "—".to_string(),
      preview_children: Vec::new(),
      preview: None,
    }
  }

  #[test]
  fn update_page_property_preserves_body_and_other_front_matter_keys() {
    let raw = "---\nstatus: 待办\nowner: Alice\n---\n\n# 方案正文\n\n保持原样。\n";
    let updated =
      update_page_property_in_markdown(raw, "status", PropertyValue::Text("进行中".into()));
    let rec = extract_database_record(&dummy_item("方案"), &updated);
    assert_eq!(rec.status, "进行中");
    assert!(
      rec
        .custom_fields
        .iter()
        .any(|(k, v)| k == "owner" && v == "Alice")
    );
    assert!(updated.contains("# 方案正文"));
    assert!(updated.contains("保持原样。"));

    // Updating a plain page without front-matter creates valid YAML front-matter cleanly.
    let plain = "纯正文 #rust\n";
    let with_fm =
      update_page_property_in_markdown(plain, "priority", PropertyValue::Text("高".into()));
    let rec2 = extract_database_record(&dummy_item("纯正文"), &with_fm);
    assert_eq!(rec2.priority, "高");
    assert_eq!(rec2.tags, vec!["rust"]);
    assert!(with_fm.contains("纯正文 #rust"));
  }

  #[test]
  fn filter_sort_and_kanban_group_handle_multi_field_queries() {
    let r1 = extract_database_record(
      &dummy_item("接口联调"),
      "---\nstatus: 进行中\npriority: 高\ndate: 2026-12-20\ntags:\n  - 后端\n---\n正文 #rust",
    );
    let r2 = extract_database_record(
      &dummy_item("视觉打磨"),
      "---\nstatus: 待办\npriority: 低\ndate: 2026-12-15\n---\n正文 #UI",
    );
    let r3 = extract_database_record(
      &dummy_item("文档归档"),
      "---\nstatus: 已完成\npriority: 中\ndate: 2026-12-10\n---\n完成 #rust",
    );
    let all = vec![r1.clone(), r2.clone(), r3.clone()];

    // Filter by tag `#rust` + sort by priority asc (`高` -> `中`).
    let f = DatabaseFilter {
      tag: Some("rust".into()),
      sort_field: DbSortField::Priority,
      sort_asc: true,
      ..Default::default()
    };
    let res = filter_and_sort_records(&all, &f);
    assert_eq!(res.len(), 2);
    assert_eq!(res[0].title, "接口联调");
    assert_eq!(res[1].title, "文档归档");

    // Kanban grouping always builds `待办`, `进行中`, `已完成` columns with matching cards.
    let cols = group_records_by_status(&all);
    assert_eq!(cols[0].0, "待办");
    assert_eq!(cols[0].1.len(), 1);
    assert_eq!(cols[1].0, "进行中");
    assert_eq!(cols[1].1.len(), 1);
    assert_eq!(cols[2].0, "已完成");
    assert_eq!(cols[2].1.len(), 1);
  }

  #[test]
  fn inline_property_parser_and_board_column_hit_test_work() {
    // Tags split across commas / Chinese commas / whitespace and strip leading `#`.
    assert_eq!(
      parse_inline_property_input("tags", "#rust, 架构、前端  #rust "),
      PropertyValue::List(vec!["rust".into(), "架构".into(), "前端".into()])
    );
    assert_eq!(
      parse_inline_property_input("date", " 2026-08-15 "),
      PropertyValue::Date("2026-08-15".into())
    );
    assert_eq!(
      parse_inline_property_input("owner", "  Alice  "),
      PropertyValue::Text("Alice".into())
    );

    let cols = HashMap::from([
      ("待办".to_string(), (0.0, 0.0, 260.0, 400.0)),
      ("进行中".to_string(), (272.0, 0.0, 532.0, 400.0)),
      ("已完成".to_string(), (544.0, 0.0, 804.0, 400.0)),
    ]);
    assert_eq!(
      hit_test_board_column(&cols, 300.0, 120.0).as_deref(),
      Some("进行中")
    );
    // Horizontal column band fallback even when dragged slightly below column bottom.
    assert_eq!(
      hit_test_board_column(&cols, 600.0, 520.0).as_deref(),
      Some("已完成")
    );
    assert_eq!(hit_test_board_column(&cols, 900.0, 120.0), None);
  }
}
