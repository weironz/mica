//! 1:1 Floating Workspace Search Dialog (`search_dialog.dart`, `Ctrl+Shift+F`):
//! - Centered `600×440` modal palette (`max_w(92%)`, `max_h(86%)`)
//! - Empty query state: up to 8 other-workspace quick-switch chips (`工作区`) + up to 6 `最近编辑` pages
//! - Active query state:
//!   - Synchronous workspace-name matches (up to 5) above page/folder hits with `切换` hint
//!   - Includes FOLDERS (`文件夹 —— 在侧栏中定位`, clicking reveals folder in sidebar)
//!   - Fixed `82px` 3-line result rows: title / full ancestor path / highlighted snippet (`comment_highlight`)
//! - Wrapping `↑` / `↓` navigation across workspace + page/folder hits
//! - `Enter` opens selected hit, `Ctrl/Cmd+Enter` opens selected page in a new tab

use crate::i18n::{t, text, tf, ui};
use std::{
  cell::{Cell, RefCell},
  collections::{HashMap, HashSet},
  rc::Rc,
  time::Duration,
};

use chrono::Utc;
use mica_client::{PageTreeModel, search_cached_documents};
use mica_md::{ParseMode, parse_body};
use nsh_base::{button, input};
use nsh_core::{
  SubmitBehavior,
  color::rgba,
  element::{ElementRef, KeyOptions, Position, element_ref, on_key_with},
  geometry::{Percentage, px},
  keymap::When,
  prelude::*,
};
use uuid::Uuid;

use crate::{mica_icons, mica_theme::palette, settings_view::format_relative_time};

const MAX_WORKSPACE_CHIPS: usize = 8;
const MAX_WORKSPACE_HITS: usize = 5;
const MAX_RECENT_ITEMS: usize = 6;
const SEARCH_ROW_HEIGHT: f32 = 82.0;
const LOCAL_SEARCH_DEBOUNCE_MS: u64 = 90;
const REMOTE_SEARCH_DEBOUNCE_MS: u64 = 180;
const SEARCH_CACHE_MAX_ENTRIES: usize = 32;

/// Async remote search callback: `(trimmed_query, all_workspaces, on_results)`.
pub type RemoteSearchFn = Rc<dyn Fn(String, bool, Rc<dyn Fn(Result<Vec<RichSearchHit>, String>)>)>;
/// Async supplemental local search callback (e.g. background-thread SQLite vault search):
/// `(trimmed_query, all_workspaces, on_results)`.
pub type AsyncLocalSearchFn = Rc<dyn Fn(String, bool, Rc<dyn Fn(Vec<RichSearchHit>)>)>;
/// Synchronous supplemental search callback (e.g. E2EE in-memory search, WASM, or Enter flush):
/// `(trimmed_query, all_workspaces)`.
pub type SupplementalLocalSearchFn = Rc<dyn Fn(&str, bool) -> Vec<RichSearchHit>>;
/// Cross-workspace page open callback: `(workspace_id, document_id, title, in_new_tab)`.
pub type OpenDocInWorkspaceFn = Rc<dyn Fn(Uuid, Uuid, String, bool)>;
/// Workspace chip / match entry shown in the search dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchWorkspaceChip {
  pub id: Uuid,
  pub name: String,
}

/// Recently edited page entry shown in the empty-query state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchRecentItem {
  pub view_id: Uuid,
  pub document_id: Uuid,
  pub title: String,
  pub icon: Option<String>,
  pub relative_time: String,
}

/// Enriched search hit covering both pages and folders with ancestor path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RichSearchHit {
  pub view_id: Uuid,
  pub document_id: Uuid,
  pub workspace_id: Option<Uuid>,
  pub title: String,
  pub is_folder: bool,
  pub title_match: bool,
  pub snippet: String,
  pub ancestor_path: Vec<String>,
}

/// A highlighted or plain slice of snippet text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightRun {
  pub text: String,
  pub hit: bool,
}

/// Full props for the 1:1 Search modal dialog.
pub struct SearchViewProps {
  pub tree: Rc<RefCell<PageTreeModel>>,
  pub docs: Rc<RefCell<HashMap<Uuid, String>>>,
  pub dark_mode: Signal<bool>,
  pub current_workspace_id: Option<Uuid>,
  pub current_workspace_name: Option<String>,
  pub workspaces: Vec<SearchWorkspaceChip>,
  pub allow_global_scope: bool,
  pub recents: Vec<SearchRecentItem>,
  pub initial_query: Option<String>,
  pub on_open_doc: Rc<dyn Fn(Uuid, String)>,
  pub on_open_doc_new_tab: Option<Rc<dyn Fn(Uuid, String)>>,
  pub on_open_doc_in_workspace: Option<OpenDocInWorkspaceFn>,
  pub on_reveal_folder: Option<Rc<dyn Fn(Uuid)>>,
  pub on_reveal_folder_in_workspace: Option<Rc<dyn Fn(Uuid, Uuid)>>,
  pub on_switch_workspace: Option<Rc<dyn Fn(Uuid)>>,
  pub supplemental_local_search: Option<SupplementalLocalSearchFn>,
  pub async_local_search: Option<AsyncLocalSearchFn>,
  pub remote_search: Option<RemoteSearchFn>,
  pub on_close: Rc<dyn Fn()>,
}

#[derive(Clone)]
struct LocalSearchCacheEntry {
  ws_hits: Vec<SearchWorkspaceChip>,
  live_hits: Vec<RichSearchHit>,
  merged_local_hits: Vec<RichSearchHit>,
}

fn cache_insert<K: Eq + std::hash::Hash, V>(map: &mut HashMap<K, V>, key: K, val: V) {
  if map.len() >= SEARCH_CACHE_MAX_ENTRIES && !map.contains_key(&key) {
    map.clear();
  }
  map.insert(key, val);
}

fn filter_hits_for_scope(
  hits: Vec<RichSearchHit>,
  current_ws_id: Option<Uuid>,
  all_workspaces: bool,
) -> Vec<RichSearchHit> {
  if all_workspaces {
    return hits;
  }
  let Some(cur_ws) = current_ws_id else {
    return hits;
  };
  hits
    .into_iter()
    .filter(|h| h.workspace_id.is_none_or(|w| w == cur_ws))
    .collect()
}

fn set_hits_if_changed(
  hits: Signal<Vec<RichSearchHit>>,
  hits_rev: Signal<u64>,
  next: Vec<RichSearchHit>,
) {
  let same = hits.with_untracked(|cur| *cur == next);
  if !same {
    hits.set(next);
    hits_rev.set(hits_rev.get_untracked().wrapping_add(1));
  }
}

/// Full 1:1 `600×440` Search dialog supporting workspaces, recents, folders, highlights,
/// wrapping keyboard navigation, async cloud search, and `Ctrl/Cmd+Enter` new-tab open.
pub fn search_modal_view_with_props(props: Rc<SearchViewProps>) -> impl IntoElement {
  // Default to current-workspace search; user may opt into global search across all workspaces.
  let search_all_workspaces = signal(false);
  let initial_q = props.initial_query.clone().unwrap_or_default();
  let initial_live_hits = if initial_q.trim().is_empty() {
    Vec::new()
  } else {
    run_rich_workspace_search_in(
      &props.tree.borrow(),
      &props.docs.borrow(),
      props.current_workspace_id,
      props.current_workspace_name.as_deref(),
      &initial_q,
    )
  };
  let initial_hits = if initial_q.trim().is_empty() {
    Vec::new()
  } else if let Some(extra) = &props.supplemental_local_search {
    filter_hits_for_scope(
      merge_search_hits(initial_live_hits.clone(), extra(initial_q.trim(), false)),
      props.current_workspace_id,
      false,
    )
  } else {
    initial_live_hits.clone()
  };
  let initial_ws_hits: Vec<SearchWorkspaceChip> = Vec::new();

  let query = signal(initial_q.clone());
  let executed_query = signal(initial_q.clone());
  let hits: Signal<Vec<RichSearchHit>> = signal(initial_hits.clone());
  let hits_rev: Signal<u64> = signal(0u64);
  let ws_hits: Signal<Vec<SearchWorkspaceChip>> = signal(initial_ws_hits.clone());
  let selected_idx: Signal<usize> = signal(0);
  let local_searching = signal(false);
  let remote_searching = signal(!initial_q.trim().is_empty() && props.remote_search.is_some());
  let remote_error: Signal<Option<String>> = signal(None);
  let req_seq = signal(0u64);
  let remote_settled_seq = Rc::new(Cell::new(u64::MAX));
  let is_composing = Rc::new(Cell::new(false));
  let hit_list_ref = element_ref();
  let alive = Rc::new(Cell::new(true));
  {
    let alive_cleanup = alive.clone();
    cleanup(move || alive_cleanup.set(false));
  }

  type SearchCacheKey = (bool, String);
  let local_cache: Rc<RefCell<HashMap<SearchCacheKey, LocalSearchCacheEntry>>> =
    Rc::new(RefCell::new(HashMap::new()));
  let remote_cache: Rc<RefCell<HashMap<SearchCacheKey, Vec<RichSearchHit>>>> =
    Rc::new(RefCell::new(HashMap::new()));
  if !initial_q.trim().is_empty() {
    local_cache.borrow_mut().insert(
      (false, initial_q.trim().to_lowercase()),
      LocalSearchCacheEntry {
        ws_hits: initial_ws_hits,
        live_hits: initial_live_hits.clone(),
        merged_local_hits: initial_hits,
      },
    );
  }

  let dark_mode = props.dark_mode;
  let reveal_ctl = use_context::<crate::sidebar::SidebarRevealSignal>();
  let tree_q = props.tree.clone();
  let docs_q = props.docs.clone();
  let ws_name_q = props.current_workspace_name.clone();
  let workspaces_q = props.workspaces.clone();
  let current_ws_id = props.current_workspace_id;
  let has_ws_switch = props.on_switch_workspace.is_some();
  let supplemental_q = props.supplemental_local_search.clone();
  let async_local_q = props.async_local_search.clone();
  let remote_q = props.remote_search.clone();
  let alive_q = alive.clone();

  let dispatch_remote_search: Rc<dyn Fn(String, bool, u64, Vec<RichSearchHit>)> = {
    let remote_fn_opt = remote_q.clone();
    let alive_r = alive_q.clone();
    let remote_cache_r = remote_cache.clone();
    let settled_r = remote_settled_seq.clone();
    Rc::new(
      move |trimmed_q: String, all_ws: bool, seq: u64, live_hits: Vec<RichSearchHit>| {
        let Some(remote_fn) = remote_fn_opt.clone() else {
          remote_searching.set(false);
          remote_error.set(None);
          return;
        };
        if trimmed_q.is_empty() {
          remote_searching.set(false);
          remote_error.set(None);
          return;
        }
        let cache_key = (all_ws, trimmed_q.to_lowercase());
        if let Some(cached_remote) = remote_cache_r.borrow().get(&cache_key).cloned() {
          settled_r.set(seq);
          remote_searching.set(false);
          remote_error.set(None);
          let merged = filter_hits_for_scope(
            merge_search_hits(cached_remote, live_hits),
            current_ws_id,
            all_ws,
          );
          let total = ws_hits.get_untracked().len() + merged.len();
          set_hits_if_changed(hits, hits_rev, merged);
          if total == 0 {
            selected_idx.set(0);
          } else if selected_idx.get_untracked() >= total {
            selected_idx.set(total - 1);
          }
          return;
        }
        remote_searching.set(true);
        remote_error.set(None);
        let alive_cb = alive_r.clone();
        let rc_cb = remote_cache_r.clone();
        let settled_cb = settled_r.clone();
        remote_fn(
          trimmed_q,
          all_ws,
          Rc::new(move |res| {
            if !alive_cb.get() || req_seq.get_untracked() != seq {
              return;
            }
            remote_searching.set(false);
            match res {
              Ok(remote_hits) => {
                let scoped_remote = filter_hits_for_scope(remote_hits, current_ws_id, all_ws);
                settled_cb.set(seq);
                cache_insert(
                  &mut rc_cb.borrow_mut(),
                  cache_key.clone(),
                  scoped_remote.clone(),
                );
                remote_error.set(None);
                let merged = filter_hits_for_scope(
                  merge_search_hits(scoped_remote, live_hits.clone()),
                  current_ws_id,
                  all_ws,
                );
                let total = ws_hits.get_untracked().len() + merged.len();
                set_hits_if_changed(hits, hits_rev, merged);
                if total == 0 {
                  selected_idx.set(0);
                } else if selected_idx.get_untracked() >= total {
                  selected_idx.set(total - 1);
                }
              }
              Err(err) => {
                remote_error.set(Some(err));
              }
            }
          }),
        );
      },
    )
  };

  let execute_local_search: Rc<dyn Fn(String, bool, u64, bool) -> Vec<RichSearchHit>> = {
    let tree_e = tree_q.clone();
    let docs_e = docs_q.clone();
    let ws_name_e = ws_name_q.clone();
    let workspaces_e = workspaces_q.clone();
    let supplemental_e = supplemental_q.clone();
    let async_local_e = async_local_q.clone();
    let local_cache_e = local_cache.clone();
    let settled_e = remote_settled_seq.clone();
    let alive_e = alive_q.clone();
    Rc::new(
      move |raw_q: String, all_ws: bool, seq: u64, sync_only: bool| {
        if !alive_e.get() || req_seq.get_untracked() != seq {
          return Vec::new();
        }
        let trimmed = raw_q.trim();
        if trimmed.is_empty() {
          executed_query.set(String::new());
          ws_hits.set(Vec::new());
          set_hits_if_changed(hits, hits_rev, Vec::new());
          selected_idx.set(0);
          local_searching.set(false);
          remote_searching.set(false);
          remote_error.set(None);
          return Vec::new();
        }
        let cache_key = (all_ws, trimmed.to_lowercase());
        if let Some(cached) = local_cache_e.borrow().get(&cache_key).cloned() {
          executed_query.set(raw_q);
          selected_idx.set(0);
          local_searching.set(false);
          ws_hits.set(cached.ws_hits);
          set_hits_if_changed(hits, hits_rev, cached.merged_local_hits);
          return cached.live_hits;
        }

        let w_hits = if all_ws {
          matching_workspaces(&workspaces_e, current_ws_id, &raw_q, has_ws_switch)
        } else {
          Vec::new()
        };
        let live_hits = run_rich_workspace_search_in(
          &tree_e.borrow(),
          &docs_e.borrow(),
          current_ws_id,
          ws_name_e.as_deref(),
          &raw_q,
        );

        if !sync_only && let Some(async_fn) = async_local_e.clone() {
          let trimmed_owned = trimmed.to_owned();
          executed_query.set(raw_q);
          selected_idx.set(0);
          ws_hits.set(w_hits.clone());
          set_hits_if_changed(hits, hits_rev, live_hits.clone());
          local_searching.set(true);
          let live_for_cb = live_hits.clone();
          let ws_for_cb = w_hits;
          let lc_cb = local_cache_e.clone();
          let settled_cb = settled_e.clone();
          let alive_cb = alive_e.clone();
          async_fn(
            trimmed_owned,
            all_ws,
            Rc::new(move |extra_hits| {
              if !alive_cb.get() {
                return;
              }
              let merged = filter_hits_for_scope(
                merge_search_hits(live_for_cb.clone(), extra_hits),
                current_ws_id,
                all_ws,
              );
              cache_insert(
                &mut lc_cb.borrow_mut(),
                cache_key.clone(),
                LocalSearchCacheEntry {
                  ws_hits: ws_for_cb.clone(),
                  live_hits: live_for_cb.clone(),
                  merged_local_hits: merged.clone(),
                },
              );
              if req_seq.get_untracked() != seq {
                return;
              }
              local_searching.set(false);
              if settled_cb.get() == seq {
                return;
              }
              let total = ws_hits.get_untracked().len() + merged.len();
              set_hits_if_changed(hits, hits_rev, merged);
              if total == 0 {
                selected_idx.set(0);
              } else if selected_idx.get_untracked() >= total {
                selected_idx.set(total - 1);
              }
            }),
          );
          return live_hits;
        }

        let sync_hits = if let Some(extra) = &supplemental_e {
          filter_hits_for_scope(
            merge_search_hits(live_hits.clone(), extra(trimmed, all_ws)),
            current_ws_id,
            all_ws,
          )
        } else {
          live_hits.clone()
        };
        cache_insert(
          &mut local_cache_e.borrow_mut(),
          cache_key,
          LocalSearchCacheEntry {
            ws_hits: w_hits.clone(),
            live_hits: live_hits.clone(),
            merged_local_hits: sync_hits.clone(),
          },
        );
        executed_query.set(raw_q);
        selected_idx.set(0);
        local_searching.set(false);
        ws_hits.set(w_hits);
        set_hits_if_changed(hits, hits_rev, sync_hits);
        live_hits
      },
    )
  };

  let schedule_search: Rc<dyn Fn(String, bool)> = {
    let exec_local_s = execute_local_search.clone();
    let dispatch_remote_s = dispatch_remote_search.clone();
    let local_cache_s = local_cache.clone();
    let remote_cache_s = remote_cache.clone();
    let has_remote = remote_q.is_some();
    let alive_s = alive_q.clone();
    let composing_s = is_composing.clone();
    Rc::new(move |raw_q: String, immediate: bool| {
      let all_ws = search_all_workspaces.get_untracked();
      let next_seq = req_seq.get_untracked().wrapping_add(1);
      req_seq.set(next_seq);
      let trimmed = raw_q.trim();
      if trimmed.is_empty() {
        let _ = exec_local_s(raw_q, all_ws, next_seq, true);
        return;
      }
      if composing_s.get() {
        return;
      }
      let cache_key = (all_ws, trimmed.to_lowercase());
      let has_local_cached = local_cache_s.borrow().contains_key(&cache_key);
      let has_remote_cached = remote_cache_s.borrow().contains_key(&cache_key);
      if immediate || has_local_cached {
        let live_hits = exec_local_s(raw_q.clone(), all_ws, next_seq, false);
        if has_remote {
          if immediate || has_remote_cached {
            dispatch_remote_s(trimmed.to_owned(), all_ws, next_seq, live_hits);
          } else {
            let dr_t = dispatch_remote_s.clone();
            let alive_t = alive_s.clone();
            let composing_t = composing_s.clone();
            let trimmed_owned = trimmed.to_owned();
            spawn(async move {
              timer(Duration::from_millis(REMOTE_SEARCH_DEBOUNCE_MS)).await;
              if !alive_t.get() || req_seq.get_untracked() != next_seq || composing_t.get() {
                return;
              }
              dr_t(trimmed_owned, all_ws, next_seq, live_hits);
            });
          }
        }
        return;
      }

      // Two-tier debounce: fast local tier (90ms) + gentler cloud tier (180ms).
      let live_shared: Rc<RefCell<Option<Vec<RichSearchHit>>>> = Rc::new(RefCell::new(None));
      {
        let exec_t = exec_local_s.clone();
        let alive_t = alive_s.clone();
        let composing_t = composing_s.clone();
        let raw_local = raw_q.clone();
        let live_out = live_shared.clone();
        spawn(async move {
          timer(Duration::from_millis(LOCAL_SEARCH_DEBOUNCE_MS)).await;
          if !alive_t.get() || req_seq.get_untracked() != next_seq || composing_t.get() {
            return;
          }
          let live = exec_t(raw_local, all_ws, next_seq, false);
          *live_out.borrow_mut() = Some(live);
        });
      }
      if has_remote {
        let dr_t = dispatch_remote_s.clone();
        let alive_t = alive_s.clone();
        let composing_t = composing_s.clone();
        let trimmed_owned = trimmed.to_owned();
        spawn(async move {
          timer(Duration::from_millis(REMOTE_SEARCH_DEBOUNCE_MS)).await;
          if !alive_t.get() || req_seq.get_untracked() != next_seq || composing_t.get() {
            return;
          }
          let live = live_shared.borrow().clone().unwrap_or_default();
          dr_t(trimmed_owned, all_ws, next_seq, live);
        });
      }
    })
  };

  // If opened with a pre-filled query (e.g. clicking `#tag`), kick off cloud search immediately.
  if !initial_q.trim().is_empty() && props.remote_search.is_some() {
    dispatch_remote_search(initial_q.trim().to_owned(), false, 0, initial_live_hits);
  }
  let recents = if props.recents.is_empty() {
    derive_recents_from_tree(&props.tree.borrow())
  } else {
    props
      .recents
      .iter()
      .take(MAX_RECENT_ITEMS)
      .cloned()
      .collect()
  };

  let other_workspaces: Vec<SearchWorkspaceChip> = if props.on_switch_workspace.is_some() {
    props
      .workspaces
      .iter()
      .filter(|w| Some(w.id) != props.current_workspace_id)
      .take(MAX_WORKSPACE_CHIPS)
      .cloned()
      .collect()
  } else {
    Vec::new()
  };

  // Unified activation helper (works for Enter, Ctrl+Enter, and row click)
  let activate_selected: Rc<dyn Fn(bool)> = {
    let p = props.clone();
    let exec_act = execute_local_search.clone();
    Rc::new(move |in_new_tab: bool| {
      let raw = query.get_untracked();
      if raw.trim() != executed_query.get_untracked().trim() {
        let next_seq = req_seq.get_untracked().wrapping_add(1);
        req_seq.set(next_seq);
        let _ = exec_act(raw, search_all_workspaces.get_untracked(), next_seq, true);
      }
      let cur_ws = ws_hits.get_untracked();
      let cur_hits = hits.get_untracked();
      let total = cur_ws.len() + cur_hits.len();
      if total == 0 {
        return;
      }
      let idx = selected_idx.get_untracked().min(total.saturating_sub(1));
      if idx < cur_ws.len() {
        if let Some(cb) = &p.on_switch_workspace {
          cb(cur_ws[idx].id);
        }
        (p.on_close)();
        return;
      }
      let hit = &cur_hits[idx - cur_ws.len()];
      activate_hit(&p, hit, in_new_tab, reveal_ctl);
    })
  };

  // Bind Ctrl/Cmd+Enter while modal is mounted to open selected page in a new tab
  {
    let act_new_tab = activate_selected.clone();
    on_key("mod+enter", move |_| {
      act_new_tab(true);
    });
  }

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
      move |_| {
        let ws_len = ws_hits.get_untracked().len();
        let count = ws_len + hits.get_untracked().len();
        if let Some(next) = move_selection_wrap(selected_idx.get_untracked(), count, by) {
          selected_idx.set(next);
          if next >= ws_len {
            hit_list_ref.scroll_to_index((next - ws_len) as u32, Percentage(0.5), px(0.0), false);
          }
        }
      },
    );
  }

  let close_bg = props.on_close.clone();
  let close_btn = props.on_close.clone();
  let close_key = props.on_close.clone();
  let act_submit = activate_selected.clone();

  view()
    .test_id("search-modal-backdrop")
    .absolute()
    .inset_0()
    .z_index(40)
    .items_center()
    .pt(px(80.0))
    .bg(move || palette(dark_mode.get()).backdrop)
    .child(
      button()
        .test_id("search-backdrop-dismiss")
        .accessibility_label(ui("关闭搜索弹窗"))
        .absolute()
        .inset_0()
        .on_press(move || close_bg()),
    )
    .child(
      // Centered floating 600×440 search dialog matching Flutter `search_dialog.dart`
      view()
        .test_id("search-panel")
        .w(px(600.0))
        .max_w(relative(0.92))
        .h(px(440.0))
        .max_h(relative(0.86))
        .rounded(px(12.0))
        .border_1()
        .border_color(move || palette(dark_mode.get()).border_normal)
        .bg(move || palette(dark_mode.get()).surface_overlay)
        .overflow_hidden()
        .z_index(41)
        .child(
          // Top search input row
          view()
            .h(px(48.0))
            .px_4()
            .flex_row()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(move || palette(dark_mode.get()).border_subtle)
            .child(dynamic(move || {
              mica_icons::search(palette(dark_mode.get()).text_faint_hex)
            }))
            .child(
              input()
                .test_id("search-query-input")
                .auto_focus(true)
                .submit_behavior(SubmitBehavior::Submit)
                .placeholder(ui("搜索标题和内容…"))
                .flex_1()
                .text_size(px(14.0))
                .text_color(move || palette(dark_mode.get()).text_primary)
                .bg(move || palette(dark_mode.get()).surface_overlay)
                .value(move || query.get())
                .on_change({
                  let sched = schedule_search.clone();
                  move |q: &str| {
                    let owned = q.to_owned();
                    query.set(owned.clone());
                    sched(owned, false);
                  }
                })
                .on_composition_change({
                  let composing_c = is_composing.clone();
                  let sched_c = schedule_search.clone();
                  move |c: &nsh_core::element::Composition| {
                    let was_composing = composing_c.replace(c.composing);
                    if was_composing && !c.composing {
                      sched_c(query.get_untracked(), false);
                    }
                  }
                })
                .on_key_press(move |k: &str| {
                  if k == "Escape" {
                    close_key();
                  }
                })
                .on_submit(move |_: &str| {
                  act_submit(false);
                }),
            )
            .child(key_cap("esc", dark_mode))
            .child(
              button()
                .test_id("search-close-btn")
                .accessibility_label(ui("关闭搜索"))
                .w(px(26.0))
                .h(px(26.0))
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                .on_press(move || close_btn())
                .child(dynamic(move || {
                  mica_icons::close_sm(palette(dark_mode.get()).text_faint_hex)
                })),
            ),
        )
        .child(
          // Status summary bar + optional global workspace scope toggle
          view()
            .px_4()
            .py_2()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .bg(move || palette(dark_mode.get()).surface_raised)
            .border_b_1()
            .border_color(move || palette(dark_mode.get()).border_subtle)
            .child(
              text(move || {
                let raw_q = query.get();
                let exec_q = executed_query.get();
                let count = hits.get().len();
                let searching_local = local_searching.get();
                let searching = remote_searching.get();
                let err = remote_error.get();
                let all_ws = search_all_workspaces.get();
                if raw_q.trim().is_empty() {
                  if all_ws {
                    t!("输入关键词实时检索全部工作区文档").to_string()
                  } else {
                    t!("输入关键词实时检索当前工作区全部文档").to_string()
                  }
                } else if raw_q.trim() != exec_q.trim() || (searching_local && count == 0) {
                  tf!("正在搜索与 \"{}\" 相关的结果…", "Searching for \"{}\"…", raw_q.trim())
                } else if searching && count == 0 {
                  tf!("正在搜索与 \"{exec_q}\" 相关的云端内容…", "Searching the cloud for \"{exec_q}\"…")
                } else if err.is_some() {
                  tf!(
                    "找到 {count} 条与 \"{exec_q}\" 相关的结果（云端搜索暂不可用，仅显示本地缓存）", "{count} results for \"{exec_q}\" (cloud search isn't available, so only the local cache was searched)"
                  )
                } else {
                  tf!("找到 {count} 条与 \"{exec_q}\" 相关的结果", "{count} results for \"{exec_q}\"")
                }
              })
              .flex_1()
              .min_w(px(0.0))
              .truncate()
              .text_size(px(12.0))
              .text_color(move || palette(dark_mode.get()).text_faint),
            )
            .child(when(
              {
                let allow_global = props.allow_global_scope;
                move || allow_global
              },
              {
                let sched_scope = schedule_search.clone();
                move || {
                  let sched_click = sched_scope.clone();
                  button()
                    .test_id("search-scope-global-toggle")
                    .accessibility_label(ui("切换全局所有工作区搜索"))
                    .flex_shrink_0()
                    .h(px(22.0))
                    .px_2()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(move || {
                      let p = palette(dark_mode.get());
                      if search_all_workspaces.get() {
                        p.accent
                      } else {
                        p.border_normal
                      }
                    })
                    .bg(move || {
                      let p = palette(dark_mode.get());
                      if search_all_workspaces.get() {
                        p.accent_soft
                      } else {
                        p.surface_base
                      }
                    })
                    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                    .on_press(move || {
                      let next = !search_all_workspaces.get_untracked();
                      search_all_workspaces.set(next);
                      let cur_q = query.get_untracked();
                      if !cur_q.trim().is_empty() {
                        sched_click(cur_q, true);
                      }
                    })
                    .child(
                      view()
                        .w(px(12.0))
                        .h(px(12.0))
                        .rounded(px(3.0))
                        .border_1()
                        .border_color(move || {
                          let p = palette(dark_mode.get());
                          if search_all_workspaces.get() {
                            p.accent
                          } else {
                            p.text_faint
                          }
                        })
                        .bg(move || {
                          if search_all_workspaces.get() {
                            palette(dark_mode.get()).accent
                          } else {
                            rgba(0x0000_0000)
                          }
                        })
                        .items_center()
                        .justify_center()
                        .child(
                          text(move || {
                            if search_all_workspaces.get() {
                              "✓"
                            } else {
                              ""
                            }
                          })
                          .text_size(px(9.0))
                          .font_weight(FontWeight::BOLD)
                          .text_color(rgba(0xFFFF_FFFF)),
                        ),
                    )
                    .child(
                      text("全局搜索")
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || {
                          let p = palette(dark_mode.get());
                          if search_all_workspaces.get() {
                            p.accent
                          } else {
                            p.text_muted
                          }
                        }),
                    )
                }
              },
            )),
        )
        .child(render_search_body(
          props.clone(),
          query,
          executed_query,
          ws_hits,
          hits,
          hits_rev,
          local_searching,
          remote_searching,
          remote_error,
          selected_idx,
          hit_list_ref,
          other_workspaces,
          recents,
        ))
        .child(
          // Footer keyboard hints matching Flutter `_KeyCap` bar
          view()
            .h(px(36.0))
            .px_4()
            .flex_row()
            .items_center()
            .justify_between()
            .border_t_1()
            .border_color(move || palette(dark_mode.get()).border_subtle)
            .bg(move || palette(dark_mode.get()).surface_raised)
            .child(
              view()
                .flex_row()
                .items_center()
                .gap_3()
                .child(
                  view()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(key_cap("↑", dark_mode))
                    .child(key_cap("↓", dark_mode))
                    .child(
                      text("选择")
                        .text_size(px(11.0))
                        .text_color(move || palette(dark_mode.get()).text_faint),
                    ),
                )
                .child(
                  view()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(key_cap("↵", dark_mode))
                    .child(
                      text("打开")
                        .text_size(px(11.0))
                        .text_color(move || palette(dark_mode.get()).text_faint),
                    ),
                )
                .child(
                  view()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(key_cap("Ctrl+↵", dark_mode))
                    .child(
                      text("新标签页")
                        .text_size(px(11.0))
                        .text_color(move || palette(dark_mode.get()).text_faint),
                    ),
                ),
            )
            .child(
              view()
                .flex_row()
                .items_center()
                .gap_1()
                .child(
                  text("页内查找")
                    .text_size(px(11.0))
                    .text_color(move || palette(dark_mode.get()).text_faint),
                )
                .child(key_cap("Ctrl+F", dark_mode)),
            ),
        ),
    )
}

fn activate_hit(
  props: &SearchViewProps,
  hit: &RichSearchHit,
  in_new_tab: bool,
  reveal_ctl: Option<crate::sidebar::SidebarRevealSignal>,
) {
  let is_other_ws = hit
    .workspace_id
    .is_some_and(|wid| props.current_workspace_id.is_some_and(|cur| cur != wid));
  if is_other_ws && let Some(target_ws) = hit.workspace_id {
    if hit.is_folder {
      if let Some(cb) = &props.on_reveal_folder_in_workspace {
        cb(target_ws, hit.view_id);
      } else if let Some(cb) = &props.on_switch_workspace {
        cb(target_ws);
      }
      if let Some(rev) = reveal_ctl {
        rev.request(hit.view_id);
      }
      (props.on_close)();
      return;
    }
    if let Some(cb) = &props.on_open_doc_in_workspace {
      cb(target_ws, hit.document_id, hit.title.clone(), in_new_tab);
      if let Some(rev) = reveal_ctl {
        rev.request(hit.view_id);
      }
      (props.on_close)();
      return;
    }
  }
  if hit.is_folder {
    props.tree.borrow_mut().reveal(hit.view_id);
    if let Some(cb) = &props.on_reveal_folder {
      cb(hit.view_id);
    }
    if let Some(rev) = reveal_ctl {
      rev.request(hit.view_id);
    }
    (props.on_close)();
    return;
  }
  if in_new_tab && let Some(cb) = &props.on_open_doc_new_tab {
    cb(hit.document_id, hit.title.clone());
    if let Some(rev) = reveal_ctl {
      rev.request(hit.view_id);
    }
    (props.on_close)();
    return;
  }
  (props.on_open_doc)(hit.document_id, hit.title.clone());
  if let Some(rev) = reveal_ctl {
    rev.request(hit.view_id);
  }
  (props.on_close)();
}

fn key_cap(label: &'static str, dark_mode: Signal<bool>) -> impl IntoElement {
  view()
    .px_2()
    .py_1()
    .rounded(px(5.0))
    .bg(move || palette(dark_mode.get()).surface_sunken)
    .child(
      text(label)
        .text_size(px(10.5))
        .font_family("Consolas")
        .text_color(move || palette(dark_mode.get()).text_faint),
    )
}

#[allow(clippy::too_many_arguments)]
fn render_search_body(
  props: Rc<SearchViewProps>,
  query: Signal<String>,
  executed_query: Signal<String>,
  ws_hits: Signal<Vec<SearchWorkspaceChip>>,
  hits: Signal<Vec<RichSearchHit>>,
  hits_rev: Signal<u64>,
  local_searching: Signal<bool>,
  remote_searching: Signal<bool>,
  remote_error: Signal<Option<String>>,
  selected_idx: Signal<usize>,
  hit_list_ref: ElementRef,
  other_workspaces: Vec<SearchWorkspaceChip>,
  recents: Vec<SearchRecentItem>,
) -> impl IntoElement {
  let dark_mode = props.dark_mode;
  let reveal_ctl = use_context::<crate::sidebar::SidebarRevealSignal>();

  let body_mode = computed(move || {
    let raw_empty = query.with(|q| q.trim().is_empty());
    if raw_empty {
      0u8
    } else if executed_query.with(|q| q.trim().is_empty()) {
      1u8
    } else {
      2u8
    }
  });

  view()
    .flex_1()
    .w_full()
    .min_h(px(0.0))
    .overflow_hidden()
    .child(dynamic(move || {
      match body_mode.get() {
        0 => {
          let p = palette(dark_mode.get());
          let mut empty_view = view().w_full().gap_3();

          // Up to 8 other-workspace quick-switch chips
          if !other_workspaces.is_empty() {
            let mut chips = view().flex_row().flex_wrap().gap_2();
            for w in &other_workspaces {
              let wid = w.id;
              let on_ws = props.on_switch_workspace.clone();
              let on_close = props.on_close.clone();
              chips = chips.child(
                button()
                  .test_id(&format!("search-ws-chip-{}", w.id))
                  .accessibility_label(tf!("切换到工作区 {}", "Switch to workspace {}", crate::i18n::workspace_label(&w.name)))
                  .px_3()
                  .py_1()
                  .rounded(px(6.0))
                  .border_1()
                  .border_color(p.border_normal)
                  .bg(p.surface_base)
                  .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                  .on_press(move || {
                    if let Some(cb) = &on_ws {
                      cb(wid);
                    }
                    on_close();
                  })
                  .child(
                    text(crate::i18n::workspace_label(&w.name))
                      .text_size(px(12.5))
                      .text_color(p.text_primary),
                  ),
              );
            }
            empty_view = empty_view.child(
              view()
                .w_full()
                .gap_2()
                .child(text("工作区").text_size(px(11.5)).text_color(p.text_faint))
                .child(chips),
            );
          }

          // Up to 6 recently edited pages
          if !recents.is_empty() {
            let mut rec_col = view().w_full().gap_1().child(
              text("最近编辑")
                .text_size(px(11.5))
                .text_color(p.text_faint),
            );
            for (i, item) in recents.iter().enumerate() {
              let doc_id = item.document_id;
              let title = item.title.clone();
              let open = props.on_open_doc.clone();
              let close = props.on_close.clone();
              rec_col = rec_col.child(
                button()
                  .test_id(&format!("search-recent-{i}"))
                  .accessibility_label(tf!("打开最近编辑 {}", "Open recently edited {}", item.title))
                  .w_full()
                  .h(px(36.0))
                  .px_2()
                  .flex_row()
                  .items_center()
                  .justify_between()
                  .gap_2()
                  .rounded(px(6.0))
                  .bg(p.surface_overlay)
                  .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                  .on_press(move || {
                    open(doc_id, title.clone());
                    close();
                  })
                  .child(
                    view()
                      .flex_1()
                      .flex_row()
                      .items_center()
                      .gap_2()
                      .child(mica_icons::file_doc(p.text_muted_hex))
                      .child(
                        text(item.title.clone())
                          .flex_1()
                          .text_size(px(13.0))
                          .text_color(p.text_primary)
                          .truncate(),
                      ),
                  )
                  .child(
                    text(item.relative_time.clone())
                      .text_size(px(11.5))
                      .text_color(p.text_faint),
                  ),
              );
            }
            empty_view = empty_view.child(rec_col);
          } else if other_workspaces.is_empty() {
            empty_view = empty_view.child(
              view().py_8().items_center().justify_center().gap_1().child(
                text("按标题或内容查找页面。")
                  .text_size(px(13.0))
                  .text_color(p.text_ghost),
              ),
            );
          }
          scroll()
            .flex_1()
            .w_full()
            .p_3()
            .child(empty_view)
            .into_element()
        }
        1 => view()
          .flex_1()
          .w_full()
          .py_8()
          .items_center()
          .justify_center()
          .child(
            text(move || tf!("正在搜索“{}”…", "Searching for “{}”…", query.get().trim()))
              .text_size(px(13.0))
              .text_color(move || palette(dark_mode.get()).text_ghost),
          )
          .into_element(),
        _ => {
          let props_ws = props.clone();
          let props_list = props.clone();
          let transparent = rgba(0x0000_0000);
          view()
            .flex_1()
            .w_full()
            .min_h(px(0.0))
            .px_3()
            .py_2()
            .gap_1()
            // 1. Synchronous workspace matches (max 5 rows; fine-grained selected_idx bg)
            .child(when(
              move || !ws_hits.with(Vec::is_empty),
              move || {
                let props_w = props_ws.clone();
                view()
                  .w_full()
                  .flex_shrink_0()
                  .gap_1()
                  .child(dynamic(move || {
                    let p = palette(dark_mode.get());
                    let current_ws = ws_hits.get();
                    let mut col = view().w_full().gap_1().child(
                      view()
                        .px_1()
                        .pb_1()
                        .child(text("工作区").text_size(px(11.5)).text_color(p.text_faint)),
                    );
                    for (wi, ws) in current_ws.iter().enumerate() {
                      let wid = ws.id;
                      let on_ws = props_w.on_switch_workspace.clone();
                      let on_close = props_w.on_close.clone();
                      col = col.child(
                        button()
                          .test_id(&format!("search-ws-hit-{wi}"))
                          .accessibility_label(tf!("切换到工作区 {}", "Switch to workspace {}", crate::i18n::workspace_label(&ws.name)))
                          .w_full()
                          .h(px(36.0))
                          .px_2()
                          .flex_row()
                          .items_center()
                          .justify_between()
                          .gap_2()
                          .rounded(px(6.0))
                          .bg(move || {
                            let pal = palette(dark_mode.get());
                            if selected_idx.get() == wi {
                              pal.surface_hover
                            } else {
                              pal.surface_overlay
                            }
                          })
                          .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                          .on_press(move || {
                            selected_idx.set(wi);
                            if let Some(cb) = &on_ws {
                              cb(wid);
                            }
                            on_close();
                          })
                          .child(
                            view()
                              .flex_1()
                              .flex_row()
                              .items_center()
                              .gap_2()
                              .child(mica_icons::folder(p.text_muted_hex))
                              .child(
                                text(crate::i18n::workspace_label(&ws.name))
                                  .flex_1()
                                  .text_size(px(13.0))
                                  .font_weight(FontWeight::MEDIUM)
                                  .text_color(p.text_primary)
                                  .truncate(),
                              ),
                          )
                          .child(text("切换").text_size(px(11.5)).text_color(p.text_faint)),
                      );
                    }
                    col
                  }))
              },
            ))
            // 2. Empty / loading message when both workspace and page hits are empty
            .child(when(
              move || ws_hits.with(Vec::is_empty) && hits.with(Vec::is_empty),
              move || {
                view()
                  .flex_1()
                  .w_full()
                  .py_8()
                  .items_center()
                  .justify_center()
                  .gap_1()
                  .child(
                    text(move || {
                      let q = executed_query.get();
                      if local_searching.get() {
                        tf!("正在搜索“{}”…", "Searching for “{}”…", q.trim())
                      } else if remote_searching.get() {
                        tf!("正在云端搜索“{}”…", "Searching the cloud for “{}”…", q.trim())
                      } else if remote_error.get().is_some() {
                        tf!(
                          "云端搜索暂不可用，本地缓存中未找到与“{}”匹配的内容。", "Cloud search isn't available, and nothing in the local cache matches “{}”.",
                          q.trim()
                        )
                      } else {
                        tf!("没有找到与“{}”匹配的内容。", "Nothing matches “{}”.", q.trim())
                      }
                    })
                    .text_size(px(13.0))
                    .text_color(move || palette(dark_mode.get()).text_ghost),
                  )
              },
            ))
            // 3. Virtualized page & folder hit list (mounts only ~5 visible rows,
            //    and `selected_idx` updates only the 2 affected rows in place!)
            .child(when(
              move || !hits.with(Vec::is_empty),
              move || {
                let props_row = props_list.clone();
                list(
                  move || hits.with(Vec::len),
                  move |at: Position| {
                    let idx = at.index();
                    let Some(hit) = hits.with_untracked(|items| items.get(idx).cloned()) else {
                      return view().h(px(SEARCH_ROW_HEIGHT)).into_element();
                    };
                    let q = executed_query.get_untracked();
                    let p = palette(dark_mode.get_untracked());
                    let props_click = props_row.clone();
                    let hit_click = hit.clone();
                    let path_str = hit.ancestor_path.join(" / ");
                    let line3 = render_match_line(&hit, &q, dark_mode);
                    let is_folder = hit.is_folder;

                    view()
                      .w_full()
                      .pb(px(4.0))
                      .child(
                        button()
                          .test_id(&format!("search-hit-{idx}"))
                          .accessibility_label(tf!("打开搜索结果 {}", "Open search result {}", hit.title))
                          .w_full()
                          .h(px(SEARCH_ROW_HEIGHT))
                          .px_2()
                          .py_2()
                          .rounded(px(8.0))
                          .bg(move || {
                            let pal = palette(dark_mode.get());
                            let cidx = ws_hits.with(Vec::len) + idx;
                            if selected_idx.get() == cidx {
                              pal.surface_hover
                            } else {
                              pal.surface_overlay
                            }
                          })
                          .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                          .on_press(move || {
                            let cidx = ws_hits.with_untracked(Vec::len) + idx;
                            selected_idx.set(cidx);
                            activate_hit(&props_click, &hit_click, false, reveal_ctl);
                          })
                          .child(
                            view()
                              .w_full()
                              .h_full()
                              .flex_row()
                              .items_center()
                              .gap_2()
                              .child(view().w(px(3.0)).h(px(44.0)).rounded(px(2.0)).bg(move || {
                                let cidx = ws_hits.with(Vec::len) + idx;
                                if selected_idx.get() == cidx {
                                  palette(dark_mode.get()).accent
                                } else {
                                  transparent
                                }
                              }))
                              .child(dynamic(move || {
                                let pal = palette(dark_mode.get());
                                let cidx = ws_hits.with(Vec::len) + idx;
                                let hex = if selected_idx.get() == cidx {
                                  pal.accent_hex
                                } else {
                                  pal.text_faint_hex
                                };
                                if is_folder {
                                  mica_icons::folder(hex).into_element()
                                } else {
                                  mica_icons::file_doc(hex).into_element()
                                }
                              }))
                              .child(
                                view()
                                  .flex_1()
                                  .justify_center()
                                  .gap_1()
                                  .child(
                                    // Line 1: Title
                                    text(hit.title)
                                      .text_size(px(13.5))
                                      .font_weight(FontWeight::MEDIUM)
                                      .text_color(p.text_primary)
                                      .truncate(),
                                  )
                                  .child(
                                    // Line 2: Full ancestor path (Workspace / Folder A / Folder B)
                                    text(if path_str.is_empty() {
                                      t!("工作区根目录").to_string()
                                    } else {
                                      path_str
                                    })
                                    .text_size(px(11.0))
                                    .text_color(p.text_faint)
                                    .truncate(),
                                  )
                                  .child(
                                    // Line 3: Highlighted snippet / folder match / title match
                                    line3,
                                  ),
                              ),
                          ),
                      )
                      .into_element()
                  },
                )
                .element_ref(&hit_list_ref)
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .estimated_item_size(px(SEARCH_ROW_HEIGHT + 4.0))
                .keys(move || {
                  let rev = hits_rev.get();
                  let dark = dark_mode.get() as u8;
                  hits.with(|items| {
                    items
                      .iter()
                      .enumerate()
                      .map(|(i, h)| format!("{rev}:{dark}:{i}:{}", h.view_id))
                      .collect::<Vec<_>>()
                  })
                })
              },
            ))
            .into_element()
        }
      }
    }))
}

fn render_match_line(hit: &RichSearchHit, query: &str, dark_mode: Signal<bool>) -> View {
  let p = palette(dark_mode.get_untracked());
  if !hit.snippet.is_empty() {
    let runs = highlight_runs(&hit.snippet, query);
    let mut row = view().w_full().flex_row().items_center().overflow_hidden();
    for run in runs {
      if run.hit {
        row = row.child(
          view()
            .px(px(2.0))
            .rounded(px(3.0))
            .bg(p.comment_highlight)
            .child(
              text(run.text)
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_primary),
            ),
        );
      } else {
        row = row.child(text(run.text).text_size(px(12.0)).text_color(p.text_muted));
      }
    }
    return row;
  }

  let fallback = if hit.is_folder {
    t!("文件夹 —— 在侧栏中定位")
  } else if hit.title_match {
    t!("标题匹配")
  } else {
    ""
  };
  view().w_full().child(
    text(fallback)
      .text_size(px(12.0))
      .text_color(p.text_faint)
      .truncate(),
  )
}

// ── Pure Search & Navigation Algorithms (unit-tested) ────────────────────────

/// Split `snippet` into plain and case-insensitive matched runs for `query`.
pub fn highlight_runs(snippet: &str, query: &str) -> Vec<HighlightRun> {
  let q = query.trim();
  if q.is_empty() || snippet.is_empty() {
    return vec![HighlightRun {
      text: snippet.to_string(),
      hit: false,
    }];
  }

  let needle_chars: Vec<char> = q.to_lowercase().chars().collect();
  let hay_chars: Vec<char> = snippet.chars().collect();
  let hay_lower: Vec<char> = hay_chars
    .iter()
    .map(|c| c.to_lowercase().next().unwrap_or(*c))
    .collect();

  if needle_chars.is_empty() || hay_chars.len() < needle_chars.len() {
    return vec![HighlightRun {
      text: snippet.to_string(),
      hit: false,
    }];
  }

  let mut runs = Vec::new();
  let mut i = 0usize;
  let mut plain_start = 0usize;
  let nlen = needle_chars.len();

  while i + nlen <= hay_chars.len() {
    if hay_lower[i..i + nlen] == needle_chars[..] {
      if plain_start < i {
        runs.push(HighlightRun {
          text: hay_chars[plain_start..i].iter().collect(),
          hit: false,
        });
      }
      runs.push(HighlightRun {
        text: hay_chars[i..i + nlen].iter().collect(),
        hit: true,
      });
      i += nlen;
      plain_start = i;
    } else {
      i += 1;
    }
  }

  if plain_start < hay_chars.len() {
    runs.push(HighlightRun {
      text: hay_chars[plain_start..].iter().collect(),
      hit: false,
    });
  }

  if runs.is_empty() {
    runs.push(HighlightRun {
      text: snippet.to_string(),
      hit: false,
    });
  }
  runs
}

/// Wrapping keyboard selection step over `0..count`.
pub fn move_selection_wrap(current: usize, count: usize, delta: isize) -> Option<usize> {
  if count == 0 {
    return None;
  }
  let c = count as isize;
  let cur = (current.min(count - 1)) as isize;
  let next = (cur + delta).rem_euclid(c) as usize;
  Some(next)
}

/// Synchronous case-insensitive workspace name filter (capped at 5).
pub fn matching_workspaces(
  workspaces: &[SearchWorkspaceChip],
  current_workspace_id: Option<Uuid>,
  query: &str,
  enabled: bool,
) -> Vec<SearchWorkspaceChip> {
  if !enabled {
    return Vec::new();
  }
  let q = query.trim().to_lowercase();
  if q.is_empty() {
    return Vec::new();
  }
  workspaces
    .iter()
    .filter(|w| Some(w.id) != current_workspace_id && w.name.to_lowercase().contains(&q))
    .take(MAX_WORKSPACE_HITS)
    .cloned()
    .collect()
}

pub(crate) fn derive_recents_from_tree(tree: &PageTreeModel) -> Vec<SearchRecentItem> {
  let now = Utc::now();
  let mut pages = Vec::new();
  for row in tree.all_live_rows() {
    if row.is_folder {
      continue;
    }
    if let Some(v) = tree.get(row.view_id) {
      pages.push(v);
    }
  }
  pages.sort_by(|a, b| {
    b.updated_at
      .cmp(&a.updated_at)
      .then_with(|| a.name.cmp(&b.name))
  });
  pages
    .into_iter()
    .take(MAX_RECENT_ITEMS)
    .map(|v| SearchRecentItem {
      view_id: v.id,
      document_id: v.object_id,
      title: v.name.clone(),
      icon: v.icon.clone(),
      relative_time: format_relative_time(v.updated_at, now),
    })
    .collect()
}

fn ancestor_segments(
  tree: &PageTreeModel,
  view_id: Uuid,
  workspace_name: Option<&str>,
) -> Vec<String> {
  let mut segs = Vec::new();
  if let Some(ws) = workspace_name
    && !ws.trim().is_empty()
  {
    segs.push(ws.trim().to_string());
  }
  for crumb in tree.breadcrumbs(view_id) {
    if crumb.id != view_id {
      segs.push(crumb.name.clone());
    }
  }
  segs
}

/// Deduplicate and merge `primary` hits (authoritative ordering) with
/// `supplemental` hits (e.g. unsaved local edits or cached vault hits).
pub fn merge_search_hits(
  primary: Vec<RichSearchHit>,
  supplemental: Vec<RichSearchHit>,
) -> Vec<RichSearchHit> {
  let mut seen: HashSet<(Option<Uuid>, Uuid)> = HashSet::with_capacity(primary.len());
  let mut seen_views: HashSet<Uuid> = HashSet::with_capacity(primary.len());
  let mut out = Vec::with_capacity(primary.len() + supplemental.len());
  for hit in primary {
    seen.insert((hit.workspace_id, hit.view_id));
    seen_views.insert(hit.view_id);
    out.push(hit);
  }
  for hit in supplemental {
    if seen.contains(&(hit.workspace_id, hit.view_id)) || seen_views.contains(&hit.view_id) {
      continue;
    }
    seen.insert((hit.workspace_id, hit.view_id));
    seen_views.insert(hit.view_id);
    out.push(hit);
  }
  out
}

/// Fast raw-string prefilter avoiding full Markdown `parse_body` AST allocation
/// on documents that cannot possibly match `q_lower`.
fn raw_document_may_match(title: &str, md: &str, q_lower: &str) -> bool {
  let title_l = title.to_lowercase();
  if title_l.contains(q_lower) {
    return true;
  }
  let md_l = md.to_lowercase();
  if md_l.contains(q_lower) {
    return true;
  }
  // YAML front-matter stores `tags: [dhcp]` without a `#` prefix, while
  // `extract_document_search_text` indexes them as `#dhcp`.
  if let Some(tag_bare) = q_lower.strip_prefix('#')
    && !tag_bare.is_empty()
    && md_l.contains(tag_bare)
  {
    return true;
  }
  // Multi-word queries can span Markdown inline formatting or line breaks
  // (e.g. `**foo** bar`); require every whitespace-delimited token to exist.
  let mut tokens = q_lower.split_whitespace();
  let Some(first) = tokens.next() else {
    return false;
  };
  if tokens.clone().next().is_none() {
    return false;
  }
  std::iter::once(first).chain(tokens).all(|tok| {
    let bare = tok.strip_prefix('#').unwrap_or(tok);
    title_l.contains(tok)
      || md_l.contains(tok)
      || (!bare.is_empty() && bare != tok && md_l.contains(bare))
  })
}

/// Search both FOLDERS (by name) and PAGES (by title + body/table/board/front-matter),
/// returning enriched hits with full ancestor path (`Workspace / Folder`).
pub fn run_rich_workspace_search(
  tree: &PageTreeModel,
  docs: &HashMap<Uuid, String>,
  workspace_name: Option<&str>,
  query: &str,
) -> Vec<RichSearchHit> {
  run_rich_workspace_search_in(tree, docs, None, workspace_name, query)
}

/// Like [`run_rich_workspace_search`], tagging every hit with `workspace_id`.
pub fn run_rich_workspace_search_in(
  tree: &PageTreeModel,
  docs: &HashMap<Uuid, String>,
  workspace_id: Option<Uuid>,
  workspace_name: Option<&str>,
  query: &str,
) -> Vec<RichSearchHit> {
  let q_trimmed = query.trim();
  if q_trimmed.is_empty() {
    return Vec::new();
  }
  let q_lower = q_trimmed.to_lowercase();

  // Traverse ALL live rows including collapsed folders directly.
  let all_rows = tree.all_live_rows();

  let mut out = Vec::new();

  // 1. Folder hits (by name match)
  for row in &all_rows {
    if !row.is_folder {
      continue;
    }
    if row.name.to_lowercase().contains(&q_lower) {
      out.push(RichSearchHit {
        view_id: row.view_id,
        document_id: row.object_id,
        workspace_id,
        title: row.name.clone(),
        is_folder: true,
        title_match: true,
        snippet: String::new(),
        ancestor_path: ancestor_segments(tree, row.view_id, workspace_name),
      });
    }
  }

  // 2. Page hits (title + body + tables + embedded boards + YAML front-matter tags)
  let mut corpus = Vec::new();
  let mut view_by_doc: HashMap<Uuid, Uuid> = HashMap::new();
  for row in &all_rows {
    if row.is_folder {
      continue;
    }
    view_by_doc.insert(row.object_id, row.view_id);
    let md = docs.get(&row.object_id).map(String::as_str).unwrap_or("");
    if !raw_document_may_match(&row.name, md, &q_lower) {
      continue;
    }
    let (front_matter, body_md) = mica_md::compat::split_front_matter(md);
    let md_blocks = parse_body(body_md, ParseMode::Document);
    let mut core_blocks: Vec<mica_core::Block> = Vec::with_capacity(md_blocks.len() + 1);
    if let Some(fm) = front_matter {
      core_blocks.push(mica_core::Block {
        id: "front_matter".to_string(),
        kind: "page".to_string(),
        text: String::new(),
        data: serde_json::json!({ "front_matter": fm }),
        children: Vec::new(),
      });
    }
    core_blocks.extend(md_blocks.into_iter().map(|b| mica_core::Block {
      id: b.id,
      kind: b.kind,
      text: b.text,
      data: b.data,
      children: Vec::new(),
    }));
    corpus.push((row.object_id, row.name.clone(), core_blocks));
  }

  let page_hits = search_cached_documents(&corpus, q_trimmed, 50);
  let mut pages: Vec<RichSearchHit> = Vec::with_capacity(page_hits.len());
  for hit in page_hits {
    let view_id = view_by_doc
      .get(&hit.document_id)
      .copied()
      .unwrap_or(hit.document_id);
    let title_match = hit.title.to_lowercase().contains(&q_lower);
    // Avoid duplicating title-only placeholder snippet if identical to title
    let snippet = if hit.snippet.trim() == hit.title.trim() {
      String::new()
    } else {
      hit.snippet
    };
    pages.push(RichSearchHit {
      view_id,
      document_id: hit.document_id,
      workspace_id,
      title: hit.title,
      is_folder: false,
      title_match,
      snippet,
      ancestor_path: ancestor_segments(tree, view_id, workspace_name),
    });
  }
  pages.sort_by(|a, b| {
    let rank = |h: &RichSearchHit| {
      let tl = h.title.to_lowercase();
      let exact = tl == q_lower;
      let prefix = tl.starts_with(&q_lower);
      (!h.title_match, !exact, !prefix)
    };
    rank(a).cmp(&rank(b)).then_with(|| a.title.cmp(&b.title))
  });
  out.extend(pages);
  out
}

#[cfg(test)]
mod tests {
  use super::*;
  use mica_api_types::View;

  fn mk_view(id: Uuid, obj: Uuid, parent: Option<Uuid>, object_type: &str, name: &str) -> View {
    let now = Utc::now();
    View {
      id,
      workspace_id: Uuid::new_v4(),
      parent_view_id: parent,
      object_id: obj,
      object_type: object_type.to_string(),
      name: name.to_string(),
      icon: None,
      position: "a0".to_string(),
      is_deleted: false,
      created_by: Uuid::new_v4(),
      created_at: now,
      updated_at: now,
      state_bytes: None,
      encrypted_meta: None,
    }
  }

  #[test]
  fn highlight_runs_splits_case_insensitive_matches() {
    let runs = highlight_runs("Hello Mica and MICA world", "mica");
    assert_eq!(
      runs,
      vec![
        HighlightRun {
          text: "Hello ".into(),
          hit: false
        },
        HighlightRun {
          text: "Mica".into(),
          hit: true
        },
        HighlightRun {
          text: " and ".into(),
          hit: false
        },
        HighlightRun {
          text: "MICA".into(),
          hit: true
        },
        HighlightRun {
          text: " world".into(),
          hit: false
        },
      ]
    );
  }

  #[test]
  fn wrapping_selection_navigation_wraps_both_ends() {
    assert_eq!(move_selection_wrap(0, 0, 1), None);
    assert_eq!(move_selection_wrap(0, 3, -1), Some(2));
    assert_eq!(move_selection_wrap(2, 3, 1), Some(0));
    assert_eq!(move_selection_wrap(1, 3, 1), Some(2));
  }

  #[test]
  fn rich_search_finds_folders_and_nested_pages_with_ancestor_paths() {
    let folder_id = Uuid::new_v4();
    let doc_view = Uuid::new_v4();
    let doc_obj = Uuid::new_v4();
    let tree = PageTreeModel::new(vec![
      mk_view(folder_id, folder_id, None, "folder", "架构设计"),
      mk_view(doc_view, doc_obj, Some(folder_id), "page", "纯Rust核心"),
    ]);
    let mut docs = HashMap::new();
    docs.insert(doc_obj, "这是关于纯Rust引擎的架构设计说明。".to_string());

    let hits = run_rich_workspace_search(&tree, &docs, Some("研发工作区"), "架构设计");
    assert_eq!(hits.len(), 2);
    let folder_hit = hits.iter().find(|h| h.is_folder).expect("folder hit");
    assert_eq!(folder_hit.title, "架构设计");
    assert_eq!(folder_hit.ancestor_path, vec!["研发工作区".to_string()]);

    let page_hit = hits.iter().find(|h| !h.is_folder).expect("page hit");
    assert_eq!(page_hit.title, "纯Rust核心");
    assert_eq!(
      page_hit.ancestor_path,
      vec!["研发工作区".to_string(), "架构设计".to_string()]
    );
  }

  #[test]
  fn matching_workspaces_excludes_current_and_caps_at_five() {
    let cur = Uuid::new_v4();
    let mut list = vec![SearchWorkspaceChip {
      id: cur,
      name: "Project Alpha".into(),
    }];
    for i in 0..8 {
      list.push(SearchWorkspaceChip {
        id: Uuid::new_v4(),
        name: format!("Project {i}"),
      });
    }
    let hits = matching_workspaces(&list, Some(cur), "project", true);
    assert_eq!(hits.len(), 5);
    assert!(hits.iter().all(|w| w.id != cur));
  }

  #[test]
  fn rich_search_finds_markdown_table_cells_and_front_matter_tags_and_ranks_title_first() {
    let ws_id = Uuid::new_v4();
    let doc_body_v = Uuid::new_v4();
    let doc_body_o = Uuid::new_v4();
    let doc_title_v = Uuid::new_v4();
    let doc_title_o = Uuid::new_v4();
    let tree = PageTreeModel::new(vec![
      mk_view(doc_body_v, doc_body_o, None, "page", "内网服务清单"),
      mk_view(doc_title_v, doc_title_o, None, "page", "kea"),
    ]);
    let mut docs = HashMap::new();
    docs.insert(
      doc_body_o,
      "---\ntags:\n  - dhcp\n---\n\n| 服务 | 备注 |\n| --- | --- |\n| Kea DHCP | 自动分配 |\n"
        .to_string(),
    );
    docs.insert(doc_title_o, "配置说明".to_string());

    let hits = run_rich_workspace_search_in(&tree, &docs, Some(ws_id), Some("ai"), "kea");
    assert_eq!(hits.len(), 2);
    // Exact title match ranks ahead of table-body match
    assert_eq!(hits[0].view_id, doc_title_v);
    assert!(hits[0].title_match);
    assert_eq!(hits[0].workspace_id, Some(ws_id));
    assert_eq!(hits[1].view_id, doc_body_v);
    assert!(hits[1].snippet.contains("Kea DHCP"), "{:?}", hits[1]);

    // Front-matter `#dhcp` tag is searchable
    let tag_hits = run_rich_workspace_search_in(&tree, &docs, Some(ws_id), Some("ai"), "#dhcp");
    assert_eq!(tag_hits.len(), 1);
    assert_eq!(tag_hits[0].view_id, doc_body_v);
  }

  #[test]
  fn merge_search_hits_keeps_primary_order_and_retains_unsaved_local_hits() {
    let ws_a = Uuid::new_v4();
    let ws_b = Uuid::new_v4();
    let v1 = Uuid::new_v4();
    let v2 = Uuid::new_v4();
    let v_unsaved = Uuid::new_v4();
    let mk = |ws: Uuid, vid: Uuid, title: &str| RichSearchHit {
      view_id: vid,
      document_id: vid,
      workspace_id: Some(ws),
      title: title.to_string(),
      is_folder: false,
      title_match: true,
      snippet: String::new(),
      ancestor_path: vec![],
    };
    let merged = merge_search_hits(
      vec![mk(ws_b, v2, "Remote Exact"), mk(ws_a, v1, "Remote Local")],
      vec![
        mk(ws_a, v1, "Local Dup"),
        mk(ws_a, v_unsaved, "Unsaved Edit"),
      ],
    );
    let titles: Vec<&str> = merged.iter().map(|h| h.title.as_str()).collect();
    assert_eq!(titles, vec!["Remote Exact", "Remote Local", "Unsaved Edit"]);
  }
}
