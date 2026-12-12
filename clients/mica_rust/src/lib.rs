//! Mica L3 pure-Rust cross-platform client (`clients/mica_rust`).
//!
//! 1:1 parity pure-Rust architecture aligned against `main:clients/mica_flutter`:
//! - Unified 34px frameless hidden system title bar (`TitleBarStyle::Hidden`) with clickable
//!   top-left M Application Menu (`文件`/`视图`/`历史`/`帮助`), About modal, and browser-style
//!   document tabs with per-tab history & keyboard shortcuts.
//! - Resizable left sidebar (`220..=480px`, default `280px`) with 320px Workspace Switcher,
//!   Knowledge Graph (`900×640`), Workspace Settings (`440px`), Favorites, full right-click
//!   context menus, 30/40/30 drag-and-drop reordering & reparenting, multi-select batch drag/menu,
//!   Emoji Picker (`360×420`), Recycle Bin, and stacked-card Account Menu + World Switcher.
//! - Isomorphic flat-block `nsh-base::RichEditor` projected directly against `mica-core::MicaDoc`
//!   CRDT with original borderless hover-only CodeBlock + 240×312 LanguagePicker, draggable
//!   `PageWidthFrame` (`680..=1880px`), `BlockMarquee` selection, caret-anchored 22-item Slash
//!   Menu, `Ctrl+F` in-page find, `PropertyPanel`, `BacklinksPanel`, `980×640` Version History
//!   Diff modal, Share dialog, Comments rail, Global & Inline AI dialogs.
//! - Full-size `1120×840` 8-tab Settings dialog, `600×440` Search dialog, real `mica-interchange`
//!   ZIP/Markdown/Notion/Folder import & export via native OS file dialogs, Cross-Workspace
//!   Transfer dialog, and Feishu-style 1:1 Infinite Whiteboard with 3-way embedded block merge.

pub mod ai_dialog;
#[cfg(any(target_os = "android", all(test, not(target_arch = "wasm32"))))]
mod android;
mod app_chrome;
pub mod app_menu;
mod app_modals;
mod app_overlays;
mod app_state;
mod app_transfer_io;
pub mod atomic_blocks;
mod block_atomic_views;
mod block_code;
pub mod block_marquee;
pub mod block_views;
pub mod board_view;
pub mod clipboard_platform;
pub mod cloud_sync;
pub mod comment_panel;
mod comments;
pub mod doc_sync_session;
pub mod doc_thumb_view;
pub mod e2ee_views;
pub mod editor_bridge;
pub mod editor_header;
mod editor_keys;
mod editor_overlays;
pub mod editor_positioning;
pub mod editor_slash;
pub mod editor_view;
pub mod emoji_picker;
mod extension_access;
mod extension_commands;
mod extension_components;
mod extension_renderers;
mod extension_settings;
mod extension_settings_fields;
mod extension_themes;
mod extension_views;
mod focus_utils;
pub mod folder_card_grid;
mod folder_overview;
pub mod graph_dialog;
pub mod image_blocks;
pub mod mica_icons;
pub mod mica_theme;
pub mod overview_controls;
mod page_title_selection;
pub mod page_width;
mod peer_cursors;
pub mod preview_render;
pub mod property_panel;
pub mod responsive_shell;
pub mod right_sidebar;
pub mod search_view;
mod settings_cloud_ops;
pub mod settings_view;
pub mod share_dialog;
pub mod sidebar;
pub mod sidebar_drag_fx;
pub mod single_instance;
pub mod startup_prefs;
pub mod table_view;
pub mod text_geometry;
pub mod toast;
pub mod tooltip;
pub mod touch_selection;
pub mod transfer;
pub mod transfer_dialog;
pub mod tree_dnd;
pub mod updater;
pub mod usage_stats_view;
pub mod user_avatar;
pub mod version_history;
mod word_export;
pub mod word_graphics;
pub mod workspace_views;
pub mod world_switcher;
pub mod zoom_controller;
// Re-export pure L2 client modules (zero `nsh-*` dependencies, owned by `crates/mica-client`).
pub use mica_client::{net, storage, web_idb, web_runtime, ws_transport};
#[cfg(target_arch = "wasm32")]
pub mod web;

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use chrono::Utc;
use mica_board::BoardSession;
use mica_client::PageTreeModel;
use nsh_core::{
  element::{KeyOptions, on_key_with},
  geometry::{Bounds, Points, px},
  keymap::When,
  prelude::*,
};
use uuid::Uuid;

#[cfg(not(target_arch = "wasm32"))]
use crate::app_modals::record_startup_probe_once;
pub(crate) use crate::app_modals::{
  STARTER_MARKDOWN, collect_all_views, compute_backlinks_for, configure_hidden_title_bar,
  format_version_entries, make_view, resolve_ancestor_folders, resolve_parent_folder_name,
};
use crate::{
  ai_dialog::InlineAiPhase,
  app_chrome::{EmbeddedBoardEdit, TopBarProps},
  app_menu::{AccountMenuState, AppMenuCallbacks},
  app_modals::{
    AiDialogsCtx, ShareModalCtx, WsSwitcherCtx, build_ai_dialog_states, build_share_dialog_state,
    build_ws_switcher_callbacks,
  },
  app_overlays::AppOverlaysProps,
  app_state::{AiSignals, DocSyncSignals, ModalSignals, ShareModalSignals},
  app_transfer_io::{AppTransferContext, AppTransferHandlers},
  block_views::{CodeAiAction, CodeAiCallback, OpenBoardWithBlockCallback, OpenMicaPageCallback},
  editor_bridge::MicaDocumentBridge,
  editor_view::EditorHeaderProps,
  mica_theme::{install_mica_theme, palette},
  net::{CloudConfig, CloudConnector},
  right_sidebar::{BacklinkEntry, RightSidebarExtras, RightSidebarProps, ToolsTab},
  sidebar::{SidebarCallbacks, WorkspaceSwitcherItem},
  storage::{DEFAULT_ORIGIN, VaultStore},
  transfer::{ArchiveExportFormat, ImportedPageSpec},
  version_history::VersionHistoryState,
  workspace_views::WorkspaceSettingsState,
  world_switcher::{LOCAL_ORIGIN, WorldSwitcherState},
};

pub(crate) const MODE_DOC: u8 = 0;
/// Folder / workspace overview pane (`folder_overview`).
const MODE_FOLDER: u8 = 2;
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct OpenTab {
  pub(crate) doc_id: Uuid,
  pub(crate) title: String,
  history: Vec<(Uuid, String)>,
  cursor: usize,
}

impl OpenTab {
  pub(crate) fn single(doc_id: Uuid, title: String) -> Self {
    Self {
      doc_id,
      title: title.clone(),
      history: vec![(doc_id, title)],
      cursor: 0,
    }
  }

  fn navigate(&mut self, doc_id: Uuid, title: String) {
    self.doc_id = doc_id;
    self.title = title.clone();
    if self.history.get(self.cursor).map(|(id, _)| *id) != Some(doc_id) {
      self.history.truncate(self.cursor + 1);
      self.history.push((doc_id, title));
      if self.history.len() > 50 {
        let drop_n = self.history.len() - 50;
        self.history.drain(0..drop_n);
      }
      self.cursor = self.history.len().saturating_sub(1);
    }
  }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct WorkspaceEntry {
  pub(crate) id: Uuid,
  pub(crate) name: String,
  pub(crate) origin: String,
  pub(crate) page_count: Option<usize>,
  pub(crate) can_write_documents: bool,
}

/// Root pure-Rust Mica application component (shared by desktop & Web targets).
pub struct MicaApp;

impl Component for MicaApp {
  type Props = ();
  type Event = NoEvent;

  fn view(_props: Self::Props, _scope: Scope<Self::Event>) -> impl IntoElement {
    install_mica_theme();
    configure_hidden_title_bar();
    #[cfg(target_os = "android")]
    {
      android::system_frame(
        match android::profile_dir().and_then(|dir| android::open_vault(&dir)) {
          Ok(vault) => render_mica_app(vault).into_element(),
          Err(reason) => text(format!("无法打开本地笔记库：{reason}")).into_element(),
        },
      )
    }
    #[cfg(not(target_os = "android"))]
    {
      render_mica_app(VaultStore::open_default())
    }
  }
}

/// Testable entry point backed by an explicit in-memory `VaultStore`.
pub struct MicaAppInMemory;

impl Component for MicaAppInMemory {
  type Props = ();
  type Event = NoEvent;

  fn view(_props: Self::Props, _scope: Scope<Self::Event>) -> impl IntoElement {
    install_mica_theme();
    render_mica_app(VaultStore::in_memory())
  }
}

fn render_mica_app(vault: VaultStore) -> impl IntoElement {
  let vault = Rc::new(vault);
  let allow_local = !web_runtime::is_web();
  let initial_origin = if allow_local {
    DEFAULT_ORIGIN.to_string()
  } else {
    web_runtime::web_origin().unwrap_or_else(|| "http://127.0.0.1:8080".to_string())
  };
  let active_origin = signal(initial_origin.clone());

  let mut views = if allow_local {
    vault.list_views(&initial_origin)
  } else {
    Vec::new()
  };
  let ws_id: Uuid;
  let default_folder_id: Uuid;
  let initial_doc_id: Option<Uuid>;
  let initial_title: String;
  let initial_folder_name: String;
  let mut initial_tabs: Vec<OpenTab> = Vec::new();
  let mut initial_tab_idx: usize = 0;

  if !allow_local {
    ws_id = Uuid::nil();
    default_folder_id = Uuid::nil();
    initial_doc_id = None;
    initial_title = String::new();
    initial_folder_name = String::new();
  } else if views.is_empty() {
    ws_id = Uuid::new_v4();
    let folder_id = Uuid::new_v4();
    let doc_id = Uuid::new_v4();
    let folder_view = make_view(ws_id, folder_id, "知识库", "folder", None, "0000000010");
    let doc_view = make_view(
      ws_id,
      doc_id,
      "欢迎使用 Mica",
      "page",
      Some(folder_id),
      "0000000010",
    );
    let _ = vault.save_view(&initial_origin, &folder_view);
    let _ = vault.save_view(&initial_origin, &doc_view);
    let _ = vault.save_markdown(&initial_origin, doc_id, STARTER_MARKDOWN);
    let _ = vault.create_version_snapshot(&initial_origin, doc_id, Some("初始版本"));
    views = vec![folder_view, doc_view];
    default_folder_id = folder_id;
    initial_doc_id = Some(doc_id);
    initial_title = "欢迎使用 Mica".to_string();
    initial_folder_name = "知识库".to_string();
    initial_tabs = vec![OpenTab::single(doc_id, initial_title.clone())];
  } else {
    let remembered_ws = startup_prefs::load_last_workspace(&vault, &initial_origin)
      .filter(|&id| views.iter().any(|v| v.workspace_id == id && !v.is_deleted));
    ws_id = remembered_ws.unwrap_or(views[0].workspace_id);
    views.retain(|v| v.workspace_id == ws_id);
    let folder = views
      .iter()
      .find(|v| v.object_type == "folder" && !v.is_deleted);
    default_folder_id = folder.map(|v| v.id).unwrap_or_else(Uuid::new_v4);
    let fallback_folder_name = folder.map(|v| v.name.clone()).unwrap_or_default();
    if views
      .iter()
      .any(|v| cloud_sync::is_page_view(v) && !v.is_deleted)
    {
      let plan =
        startup_prefs::resolve_opening_plan(&vault, &initial_origin, ws_id, &views, None, true);
      initial_doc_id = plan.active_doc_id();
      initial_title = plan.active_title();
      initial_tabs = plan.tabs;
      initial_tab_idx = plan.active_idx;
      initial_folder_name = initial_doc_id
        .and_then(|did| {
          views
            .iter()
            .find(|v| cloud_sync::is_page_view(v) && !v.is_deleted && v.object_id == did)
        })
        .and_then(|page| page.parent_view_id)
        .and_then(|pid| {
          views
            .iter()
            .find(|v| v.id == pid && v.object_type == "folder" && !v.is_deleted)
            .map(|v| v.name.clone())
        })
        .unwrap_or_default();
    } else {
      let doc_id = Uuid::new_v4();
      let doc_view = make_view(
        ws_id,
        doc_id,
        "新页面",
        "page",
        Some(default_folder_id),
        "0000000010",
      );
      let _ = vault.save_view(&initial_origin, &doc_view);
      let _ = vault.save_markdown(&initial_origin, doc_id, "");
      views.push(doc_view);
      initial_doc_id = Some(doc_id);
      initial_title = "新页面".to_string();
      initial_folder_name = fallback_folder_name;
      initial_tabs = vec![OpenTab::single(doc_id, initial_title.clone())];
    }
  }

  let mut docs_map: HashMap<Uuid, String> = HashMap::new();
  for v in &views {
    if cloud_sync::is_page_view(v) {
      let md = vault
        .load_markdown(&initial_origin, v.object_id)
        .unwrap_or_default();
      docs_map.insert(v.object_id, md);
    }
  }
  let docs_store = Rc::new(RefCell::new(docs_map));

  // Start every workspace with all sidebar folders collapsed by default,
  // restoring persisted sort preference & visit history without touching manual positions.
  let init_sort_order = vault.tree_sort_order();
  let mut tree_model = PageTreeModel::new(views);
  tree_model.set_sort_order(init_sort_order);
  tree_model.set_last_visited_map(vault.last_visited_map());
  let initial_ancestor_folders = initial_doc_id
    .map(|did| resolve_ancestor_folders(&tree_model, did))
    .unwrap_or_default();
  let (init_live, init_trashed) = collect_all_views(&tree_model);
  let tree = Rc::new(RefCell::new(tree_model));

  let (initial_ws_name, initial_ws_entries) = if allow_local {
    let saved_local_ws = vault.list_workspaces(&initial_origin);
    let ws_name = saved_local_ws
      .iter()
      .find(|(id, _)| *id == ws_id)
      .map(|(_, n)| n.clone())
      .unwrap_or_else(|| "Mica 本地工作区".to_string());
    let mut entries: Vec<WorkspaceEntry> = saved_local_ws
      .into_iter()
      .map(|(id, name)| WorkspaceEntry {
        id,
        name,
        origin: initial_origin.clone(),
        page_count: None,
        can_write_documents: true,
      })
      .collect();
    if !entries.iter().any(|w| w.id == ws_id) {
      #[cfg(not(target_arch = "wasm32"))]
      if let Err(error) = vault.ensure_local_workspace_for_views(ws_id, &ws_name) {
        eprintln!("保存本地工作区 {ws_id} 失败：{error}");
      }
      entries.insert(
        0,
        WorkspaceEntry {
          id: ws_id,
          name: ws_name.clone(),
          origin: initial_origin.clone(),
          page_count: None,
          can_write_documents: true,
        },
      );
    }
    (ws_name, entries)
  } else {
    (String::new(), Vec::new())
  };
  let workspaces = signal(initial_ws_entries);
  let active_workspace_id = signal(ws_id);
  let active_folder_id = signal(default_folder_id);

  // Persisted UI preferences
  let init_page_width = vault
    .page_width()
    .clamp(page_width::PAGE_WIDTH_MIN, page_width::PAGE_WIDTH_MAX);
  let init_sidebar_width = vault
    .sidebar_width()
    .clamp(sidebar::SIDEBAR_MIN_WIDTH, sidebar::SIDEBAR_MAX_WIDTH);
  let init_dark = vault.bool_pref("darkMode", false);
  let init_locale_zh = vault.bool_pref("localeZh", true);
  let init_show_format_bar = vault.bool_pref("showFormatBar", true);
  let init_show_page_title = vault.bool_pref("showPageTitle", true);

  let tree_rev = signal(0u64);
  let tree_sort_order = signal(init_sort_order);
  let active_doc: Signal<Option<Uuid>> = signal(initial_doc_id);
  let initial_focused_nav_id = initial_doc_id.and_then(|did| {
    tree
      .borrow()
      .all_live_rows()
      .into_iter()
      .find(|r| !r.is_folder && r.object_id == did)
      .map(|r| r.view_id)
  });
  let focused_nav_id: Signal<Option<Uuid>> = signal(initial_focused_nav_id);
  let root_focused: Signal<bool> = signal(false);
  let page_link_view_id = signal(initial_focused_nav_id);
  let active_title = signal(initial_title.clone());
  let active_folder_name = signal(initial_folder_name);
  let active_ancestor_folders = signal(initial_ancestor_folders);
  {
    let tree_bc = tree.clone();
    effect(move || {
      tree_rev.get();
      let doc = active_doc.get();
      let ancestors = doc
        .map(|did| resolve_ancestor_folders(&tree_bc.borrow(), did))
        .unwrap_or_default();
      let joined = ancestors
        .iter()
        .map(|(_, n)| n.as_str())
        .collect::<Vec<_>>()
        .join(" > ");
      if active_ancestor_folders.get_untracked() != ancestors {
        active_ancestor_folders.set(ancestors);
      }
      if active_folder_name.get_untracked() != joined {
        active_folder_name.set(joined);
      }
    });
  }
  let workspace_name = signal(initial_ws_name);
  let account_name = signal(
    if allow_local {
      "本地工作区"
    } else {
      "未登录"
    }
    .to_string(),
  );
  let account_email = signal(if allow_local { "这台设备" } else { "" }.to_string());
  let is_cloud_signed_in = signal(false);
  let account_id = signal(String::new());
  let account_avatar_version: Signal<Option<String>> = signal(None);
  let avatar_cache_bust_rev = signal(0u64);
  let account_avatar_url: Signal<Option<String>> = signal(None);
  provide_context(user_avatar::AccountAvatarSignal {
    url: account_avatar_url,
    email: account_email,
  });
  let active_mode = signal(MODE_DOC);
  let sidebar_open = signal(true);
  let sidebar_width = signal(init_sidebar_width);
  let right_panel_open = signal(false);
  let right_panel_width = signal(right_sidebar::RIGHT_SIDEBAR_DEFAULT_WIDTH);
  let right_panel_tab = signal(ToolsTab::Outline);
  let viewport_width = signal(1280.0_f32);
  let tooltip_host = tooltip::install_tooltip_host(viewport_width);
  let toast_host = toast::install_toast_host();
  let is_narrow = computed(move || viewport_width.get() < responsive_shell::NARROW_BREAKPOINT);
  let narrow_tabs_open = signal(false);
  {
    let prev_narrow = signal(false);
    effect(move || {
      let now_narrow = is_narrow.get();
      if now_narrow && !prev_narrow.get_untracked() {
        sidebar_open.set(false);
        right_panel_open.set(false);
      }
      prev_narrow.set(now_narrow);
    });
  }

  // End-to-end encrypted workspace (`e2ee_v1`) state & key manager.
  // Use in-memory keystore + fast KDF inside integration tests or Web; desktop
  // production persists to user-private keystore file with 64 MiB Argon2id.
  let e2ee_fast_kdf = !allow_local && cfg!(test);
  let e2ee_state = e2ee_views::E2eeAppState::new(if cfg!(test) {
    mica_client::E2eeKeyManager::in_memory()
  } else {
    mica_client::E2eeKeyManager::desktop_default()
  });
  let e2ee_state_for_share = e2ee_state.clone();
  let e2ee_state_for_switcher = e2ee_state.clone();
  let e2ee_state_for_open_wizard = e2ee_state.clone();
  let e2ee_state_for_gate = e2ee_state.clone();

  // Overlays & modals
  let modals = ModalSignals::new(allow_local);
  let ModalSignals {
    app_menu_open,
    about_modal_open,
    world_switcher_open,
    world_can_close,
    search_modal_open,
    search_initial_query,
    search_open_in_new_tab,
    settings_modal_open,
    workspace_menu_open,
    workspace_settings_open,
    account_menu_open,
    new_tab_menu_open,
    graph_modal_open,
    graph_data,
    version_modal_open,
    share_modal_open,
    transfer_modal_open,
    transfer_copy_mode,
    transfer_source_ids,
    embedded_board_edit,
    update_status,
    sidebar_rename_open,
    sidebar_rename_view,
    sidebar_rename_initial,
    sidebar_emoji_open,
    sidebar_emoji_view,
    sidebar_emoji_current,
  } = modals;

  // Editor display & preferences signals
  let page_width_sig = signal(init_page_width);
  let page_width_px_sig = signal(init_page_width.round() as u32);
  let last_non_full_page_width = Rc::new(std::cell::Cell::new(
    if page_width::is_full_width(init_page_width) {
      settings_view::PAGE_WIDTH_DEFAULT
    } else {
      (init_page_width.round() as u32).clamp(
        page_width::PAGE_WIDTH_MIN as u32,
        page_width::PAGE_WIDTH_CUSTOM_MAX,
      )
    },
  ));
  let editor_available_width_px = signal(0u32);
  let show_format_bar = signal(init_show_format_bar);
  let reading_mode = signal(vault.bool_pref("readingMode", false));
  let show_page_title = signal(init_show_page_title);
  let show_properties = signal(false);
  let ai_enabled = signal(vault.bool_pref("aiEnabled", true));
  let rehost_images_sig = signal(vault.bool_pref("rehostImages", true));
  let startup_behavior_sig = signal(startup_prefs::load_startup_behavior(&vault));
  let default_page_sig = signal(startup_prefs::load_default_page(&vault));
  let dark_mode = signal(init_dark);
  let locale_zh = signal(init_locale_zh);
  let init_ui_scale = match vault.get_pref("uiFontScale").as_deref() {
    Some("small") => settings_view::UiFontScale::Small,
    Some("large") => settings_view::UiFontScale::Large,
    _ => settings_view::UiFontScale::Standard,
  };
  let init_editor_font_px = vault
    .get_pref("editorFontPx")
    .and_then(|s| s.parse::<u32>().ok())
    .unwrap_or(settings_view::EDITOR_FONT_PX_DEFAULT)
    .clamp(
      settings_view::EDITOR_FONT_PX_MIN,
      settings_view::EDITOR_FONT_PX_MAX,
    );
  let init_editor_font_family = match vault.get_pref("editorFontFamily").as_deref() {
    Some("system") => settings_view::EditorFontFamily::System,
    Some("serif") => settings_view::EditorFontFamily::Serif,
    Some("mono") => settings_view::EditorFontFamily::Mono,
    _ => settings_view::EditorFontFamily::Theme,
  };
  let ui_font_scale_sig = signal(init_ui_scale);
  let ui_scale_f32_sig = signal(match init_ui_scale {
    settings_view::UiFontScale::Small => 0.90_f32,
    settings_view::UiFontScale::Standard => 1.0_f32,
    settings_view::UiFontScale::Large => 1.15_f32,
  });
  let editor_font_px_sig = signal(init_editor_font_px);
  let editor_font_family_sig = signal(init_editor_font_family);
  let editor_font_css_sig: Signal<&'static str> = signal(match init_editor_font_family {
    settings_view::EditorFontFamily::Theme => "theme",
    settings_view::EditorFontFamily::System => "",
    settings_view::EditorFontFamily::Serif => "Georgia, serif",
    settings_view::EditorFontFamily::Mono => "monospace",
  });
  let zoom_ctrl = zoom_controller::ZoomController::new(vault.clone());
  extension_themes::mount(vault.clone(), settings_modal_open);
  provide_context(mica_theme::UiAppearance {
    ui_scale: ui_scale_f32_sig,
    zoom_factor: zoom_ctrl.factor,
    editor_font_px: editor_font_px_sig,
    editor_font_family: editor_font_css_sig,
    locale_zh,
  });
  {
    let v_ui = vault.clone();
    effect(move || {
      let sc = ui_font_scale_sig.get();
      let (f, key) = match sc {
        settings_view::UiFontScale::Small => (0.90_f32, "small"),
        settings_view::UiFontScale::Standard => (1.0_f32, "standard"),
        settings_view::UiFontScale::Large => (1.15_f32, "large"),
      };
      ui_scale_f32_sig.set(f);
      let _ = v_ui.set_pref("uiFontScale", key);
    });
  }
  {
    let v_fp = vault.clone();
    effect(move || {
      let px_v = editor_font_px_sig.get().clamp(13, 22);
      let _ = v_fp.set_pref("editorFontPx", &px_v.to_string());
    });
  }
  {
    let v_ff = vault.clone();
    effect(move || {
      let fam = editor_font_family_sig.get();
      let (css, key) = match fam {
        settings_view::EditorFontFamily::Theme => ("theme", "theme"),
        settings_view::EditorFontFamily::System => ("", "system"),
        settings_view::EditorFontFamily::Serif => ("Georgia, serif", "serif"),
        settings_view::EditorFontFamily::Mono => ("monospace", "mono"),
      };
      editor_font_css_sig.set(css);
      let _ = v_ff.set_pref("editorFontFamily", key);
    });
  }
  let live_views_sig = signal(init_live);
  let trashed_views_sig = signal(init_trashed);

  // Sync page_width_px_sig (Settings) -> page_width_sig (Editor) + persist
  {
    let v_pw = vault.clone();
    let remember_non_full = last_non_full_page_width.clone();
    effect(move || {
      let cur_u32 = page_width_px_sig.get();
      let px_val = cur_u32 as f32;
      if !page_width::is_full_width(px_val) {
        remember_non_full.set(cur_u32.clamp(
          page_width::PAGE_WIDTH_MIN as u32,
          page_width::PAGE_WIDTH_CUSTOM_MAX,
        ));
      }
      if (page_width_sig.get_untracked() - px_val).abs() > 0.5 {
        page_width_sig.set(px_val);
        let _ = v_pw.set_page_width(px_val);
      }
    });
  }
  // Keep Settings informed of the real center editor pane room so clamped widths explain themselves.
  effect(move || {
    let vw = viewport_width.get();
    let left = if !is_narrow.get() && sidebar_open.get() {
      sidebar_width.get() + 7.0
    } else {
      0.0
    };
    let right = if !is_narrow.get() && right_panel_open.get() {
      right_panel_width.get()
    } else {
      0.0
    };
    let avail = (vw - left - right - 24.0).max(320.0).round() as u32;
    if editor_available_width_px.get_untracked() != avail {
      editor_available_width_px.set(avail);
    }
  });
  {
    let v_sw = vault.clone();
    effect(move || {
      let w = sidebar_width.get();
      let _ = v_sw.set_sidebar_width(w);
    });
  }
  // Settings switches that are read at startup must also be written, or they
  // silently reset to their defaults on every launch.
  for (key, sig) in [
    ("showFormatBar", show_format_bar),
    ("readingMode", reading_mode),
    ("showPageTitle", show_page_title),
    ("aiEnabled", ai_enabled),
    ("rehostImages", rehost_images_sig),
  ] {
    let v = vault.clone();
    effect(move || {
      let on = sig.get();
      if v.bool_pref(key, !on) != on {
        let _ = v.set_bool_pref(key, on);
      }
    });
  }

  {
    let v_sb = vault.clone();
    effect(move || {
      startup_prefs::save_startup_behavior(&v_sb, startup_behavior_sig.get());
    });
  }
  {
    let v_dp = vault.clone();
    effect(move || {
      startup_prefs::save_default_page(&v_dp, default_page_sig.get());
    });
  }

  // Root owner for long-lived async tasks (native OS file dialogs, exports, imports,
  // backups, cloud sync) so closing a context menu or popover NEVER cancels them.
  let app_owner = Owner::current();
  preview_render::init_preview_owner(app_owner);

  // Tabs (with per-tab history)
  let open_tabs = signal(initial_tabs);
  let active_tab_idx = signal(initial_tab_idx);
  {
    let v_nav = vault.clone();
    effect(move || {
      let orig = active_origin.get();
      let cur_ws = active_workspace_id.get();
      if !cur_ws.is_nil() {
        startup_prefs::save_last_workspace(&v_nav, &orig, cur_ws);
      }
      if let Some(doc_id) = active_doc.get()
        && !cur_ws.is_nil()
      {
        startup_prefs::save_last_doc(&v_nav, &orig, cur_ws, doc_id);
      }
    });
  }
  {
    let v_tabs = vault.clone();
    effect(move || {
      let tabs = open_tabs.get();
      let idx = active_tab_idx.get();
      let orig = active_origin.get_untracked();
      let cur_ws = active_workspace_id.get_untracked();
      if !cur_ws.is_nil() && !tabs.is_empty() {
        startup_prefs::save_open_tabs(&v_tabs, &orig, cur_ws, &tabs, idx);
      }
    });
  }
  let can_go_back = computed(move || {
    if active_mode.get() == extension_views::MODE {
      return false;
    }
    let tabs = open_tabs.get();
    let idx = active_tab_idx.get().min(tabs.len().saturating_sub(1));
    tabs.get(idx).is_some_and(|t| t.cursor > 0)
  });
  let can_go_forward = computed(move || {
    if active_mode.get() == extension_views::MODE {
      return false;
    }
    let tabs = open_tabs.get();
    let idx = active_tab_idx.get().min(tabs.len().saturating_sub(1));
    tabs
      .get(idx)
      .is_some_and(|t| t.cursor + 1 < t.history.len())
  });
  let can_close_tab = signal(false);
  effect(move || {
    can_close_tab.set(open_tabs.get().len() > 1 || active_mode.get() == extension_views::MODE);
  });

  // Favorites (ordered Vec<Uuid>, persisted per workspace)
  let init_favs = if ws_id.is_nil() {
    Vec::new()
  } else {
    vault.favorites_for(ws_id)
  };
  let favorites: Rc<RefCell<Vec<Uuid>>> = Rc::new(RefCell::new(init_favs));
  let favorite_pages: Signal<Vec<(Uuid, String)>> = signal(Vec::new());
  let active_is_favorite =
    signal(initial_doc_id.is_some_and(|id| favorites.borrow().contains(&id)));

  // Snapshots & Version History dialog state
  let (init_snaps, init_snap_ids, init_ver_items) = initial_doc_id
    .map(|id| format_version_entries(&vault, &initial_origin, id))
    .unwrap_or_default();
  let snapshot_count = signal(init_snaps.len());
  let snapshots_sig = signal(init_snaps);
  let snapshot_id_map: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(init_snap_ids));
  let version_items_sig = signal(init_ver_items);
  let version_selected_id: Signal<Option<String>> = signal(None);
  let version_current_md = signal(String::new());
  let version_prev_md: Signal<Option<String>> = signal(None);

  // Cloud & World switcher state
  let default_servers = if !allow_local {
    vec![initial_origin.clone()]
  } else {
    let saved_servers = vault.known_servers();
    if saved_servers.is_empty() {
      vec!["http://127.0.0.1:8080".to_string()]
    } else {
      saved_servers
    }
  };
  let server_url = signal(default_servers[0].clone());
  let known_servers_sig = signal(default_servers);
  let saved_creds: Vec<(String, String)> = vault
    .saved_server_credentials()
    .into_iter()
    .filter(|(orig, _, tok)| {
      !tok.trim().is_empty()
        || vault
          .saved_server_credential_full(orig)
          .is_some_and(|(_, _, rt)| !rt.trim().is_empty())
    })
    .map(|(orig, email, _)| (orig, email))
    .collect();
  let signed_in_origins_sig = signal(saved_creds);
  let selected_cloud_origin = signal(server_url.get_untracked());
  let world_health_status = signal("checking".to_string());
  let world_busy = signal(false);
  let world_error = signal(String::new());
  let world_info = signal(String::new());
  let world_active_origin = signal(if allow_local {
    LOCAL_ORIGIN.to_string()
  } else {
    initial_origin.clone()
  });
  let cloud_status = signal(
    if allow_local {
      "模式：本地离线 SQLite Vault"
    } else {
      "请登录云端账户"
    }
    .to_string(),
  );
  let export_preview = signal(String::new());
  let cloud_connector = Rc::new(RefCell::new(CloudConnector::new(CloudConfig {
    server_url: server_url.get_untracked(),
    access_token: None,
    email: None,
  })));
  // Every refresh rotation lands in the shared connector and the vault, no
  // matter which task led it or what it did with the result (#195).
  {
    let shared = cloud_connector.clone();
    let vault_rot = vault.clone();
    cloud_sync::set_rotation_sink(Rc::new(move |server, spent, rotated| {
      if let Ok(mut c) = shared.try_borrow_mut() {
        cloud_sync::adopt_rotation(&mut c, server, spent, rotated);
      }
      if allow_local && let Some(spent) = spent {
        cloud_sync::persist_rotation_if_owned(&vault_rot, server, spent, rotated);
      }
    }));
  }
  let auth_gen = signal(0u64);
  let active_auth_epoch = signal(None);
  let probe_gen = signal(0u64);
  let check_gen = signal(0u64);
  let cloud_load_gen = signal(0u64);
  let doc_fetch_gen = signal(0u64);
  let doc_save_gen = signal(0u64);
  let doc_dirty_gen = signal(0u64);
  extension_access::mount(
    move || {
      let server = server_url.get();
      let user = account_id.get();
      extension_access::owner(
        &active_origin.get(),
        is_cloud_signed_in
          .get()
          .then_some((server.as_str(), user.as_str())),
        allow_local,
        auth_gen.get(),
        active_workspace_id.get(),
        active_doc.get(),
        doc_fetch_gen.get(),
      )
    },
    active_folder_id,
  );
  extension_commands::mount(
    vault.clone(),
    workspaces,
    active_origin,
    active_workspace_id,
    active_mode,
    active_doc,
  );
  extension_renderers::mount(active_workspace_id, active_doc);

  // Share & AI dialogs state
  let share_sigs = ShareModalSignals::new();
  let ShareModalSignals {
    loading: share_loading,
    busy: share_busy,
    enabled: share_enabled,
    token: share_token,
    error: share_error,
  } = share_sigs;

  let ai_sigs = AiSignals::new();
  let AiSignals {
    global_open: global_ai_open,
    global_prompt: global_ai_prompt,
    global_target: global_ai_target,
    global_output: global_ai_output,
    global_streaming: global_ai_streaming,
    global_done: global_ai_done,
    global_error: global_ai_error,
    inline_open: inline_ai_open,
    inline_prompt: inline_ai_prompt,
    inline_context: inline_ai_context,
    inline_allow_replace: inline_ai_allow_replace,
    inline_output: inline_ai_output,
    inline_phase: inline_ai_phase,
    inline_error: inline_ai_error,
  } = ai_sigs;

  // Virtualized `mica-editor` <-> `MicaDoc` CRDT Bridge
  let initial_md = initial_doc_id
    .and_then(|id| docs_store.borrow().get(&id).cloned())
    .unwrap_or_default();
  let bridge = MicaDocumentBridge::with_reading_mode(&initial_md, reading_mode);

  // Backlinks signal below editor
  let backlinks_sig: Signal<Vec<BacklinkEntry>> = signal(compute_backlinks_for(
    &tree.borrow(),
    &docs_store.borrow(),
    initial_doc_id,
    &initial_title,
  ));

  // Provide NodeView ambient callbacks (embedded whiteboard 3-way merge + code block AI)
  provide_context(OpenBoardWithBlockCallback(Rc::new(
    move |pos: usize, json: String| {
      let initial = if json.trim().is_empty() {
        mica_board::starter_board_json("whiteboard")
      } else {
        json
      };
      let sess = Rc::new(RefCell::new(BoardSession::from_json(&initial)));
      embedded_board_edit.set(Some(EmbeddedBoardEdit {
        block_pos: pos,
        base_json: initial,
        session: sess,
      }));
    },
  )));
  provide_context(CodeAiCallback(Rc::new(
    move |action: CodeAiAction, _pos: usize, code: String| {
      let prompt = match action {
        CodeAiAction::Explain => "请用中文简明解释下面这段代码的作用与关键逻辑。".to_string(),
        CodeAiAction::Improve => "请优化下面这段代码的可读性与性能，并说明改动点。".to_string(),
        CodeAiAction::Fix => "请排查下面这段代码中可能存在的 Bug 或边界问题。".to_string(),
        CodeAiAction::Custom => String::new(),
      };
      inline_ai_context.set(format!("```\n{code}\n```"));
      inline_ai_prompt.set(prompt);
      inline_ai_allow_replace.set(false);
      inline_ai_output.set(String::new());
      inline_ai_phase.set(InlineAiPhase::Idle);
      inline_ai_error.set(None);
      inline_ai_open.set(true);
    },
  )));

  let doc_sync_sigs = DocSyncSignals::new();
  let DocSyncSignals {
    phase: doc_sync_phase,
    presence_users: doc_presence_users,
    badge: doc_sync_badge,
    loading: doc_loading,
    load_error: doc_load_error,
  } = doc_sync_sigs;
  let doc_sync = doc_sync_session::DocSyncController::new(
    vault.clone(),
    bridge.clone(),
    docs_store.clone(),
    cloud_connector.clone(),
    cloud_status,
    doc_sync_phase,
    doc_presence_users,
    doc_sync_badge,
    doc_loading,
    doc_load_error,
  );
  // Share the local caret with peers in the same document room (their
  // positions arrive in `presence_users`). Only real moves are sent; the
  // server's per-connection presence budget bounds the rate.
  {
    let (ds, br) = (doc_sync.clone(), bridge.clone());
    type Caret = (Option<String>, Option<i64>);
    let last_sent: Rc<RefCell<Option<Caret>>> = Rc::new(RefCell::new(None));
    effect(move || {
      let caret = br.selection_signal().get().map(|sel| {
        let pos = sel.focus_pos();
        (br.block_at(pos.node).map(|b| b.id), i64::from(pos.offset))
      });
      let next = match caret {
        Some((block, offset)) => (block, Some(offset)),
        None => (None, None),
      };
      if last_sent.borrow().as_ref() != Some(&next) {
        *last_sent.borrow_mut() = Some(next.clone());
        ds.send_presence_cursor(next.0, next.1);
      }
    });
  }
  let views_watcher = doc_sync_session::ViewsWsWatcher::new(cloud_connector.clone());
  type CloudExpiredSlot = Rc<RefCell<Option<Rc<dyn Fn(String)>>>>;
  let on_cloud_expired_slot: CloudExpiredSlot = Rc::new(RefCell::new(None));

  {
    let ds_cb = doc_sync.clone();
    bridge.set_on_crdt_diff(Rc::new(move |diff: Vec<u8>| {
      ds_cb.push_local_diff(diff);
    }));
  }

  // Persist editor changes -> docs_store + SQLite Vault (+ debounced cloud PATCH).
  // When real-time `/ws/` CRDT sync owns the active cloud page, edits flow
  // incrementally through `doc_sync` instead of HTTP `PATCH /markdown` (`replace_all`),
  // eliminating concurrent-edit overwrites.
  {
    let vault_p = vault.clone();
    let docs_p = docs_store.clone();
    let tree_p = tree.clone();
    let cc_p = cloud_connector.clone();
    let ds_p = doc_sync.clone();
    let disk_save_seqs: std::sync::Arc<std::sync::Mutex<HashMap<(String, Uuid), u64>>> =
      std::sync::Arc::new(std::sync::Mutex::new(HashMap::new()));

    let schedule_cloud_patch = {
      let cc_c = cc_p.clone();
      let ds_c = ds_p.clone();
      let br_c = bridge.clone();
      Rc::new(move |orig: String, ws_id: Uuid, doc_id: Uuid, md: String| {
        // Never run HTTP `PATCH /markdown` (`replace_all`) whenever `doc_sync`
        // owns this document (even before `Ready` fires: pre-sync edits are
        // replayed through `pre_sync_dirty` + `replay_pending_markdown`).
        // Racing `replace_all` against an active WS room broadcasts fresh block
        // UUIDs back to the editor, yanking the caret to offset 0 and duplicating
        // local blocks.
        if ds_c.is_active_for(&orig, ws_id, doc_id) || br_c.is_crdt_synced() {
          return;
        }
        if cloud_sync::is_cloud_origin(&orig)
          && is_cloud_signed_in.get_untracked()
          && !md.trim().is_empty()
        {
          let epoch = doc_save_gen.get_untracked().wrapping_add(1);
          doc_save_gen.set(epoch);
          let cc_a = cc_c.clone();
          let ds_a = ds_c.clone();
          let br_a = br_c.clone();
          app_owner.run(move || {
            spawn(async move {
              timer(std::time::Duration::from_millis(600)).await;
              if doc_save_gen.get_untracked() != epoch
                || active_origin.get_untracked() != orig
                || active_workspace_id.get_untracked() != ws_id
                || active_doc.get_untracked() != Some(doc_id)
                || ds_a.is_active_for(&orig, ws_id, doc_id)
                || br_a.is_crdt_synced()
              {
                return;
              }
              let mut conn = cc_a.borrow().clone();
              let res = cloud_sync::push_cloud_document(&mut conn, ws_id, doc_id, &md).await;
              if active_origin.get_untracked() != orig {
                return;
              }
              if let Err(err) = res {
                cloud_status.set(format!("云端保存失败：{err}"));
              }
            });
          });
        }
      })
    };

    // Preserve uploaded cloud blob URLs and Desktop CAS URIs whenever Markdown is exported
    // synchronously (flush, save, copy, export) so images never degrade into bare filenames.
    bridge.set_image_asset_resolver(Rc::new(move |blocks: &[mica_editor::EditorBlock]| {
      let ws_id = active_workspace_id.get_untracked();
      let orig = active_origin.get_untracked();
      let cloud_origin = if cloud_sync::is_cloud_origin(&orig) {
        let srv = cloud_sync::canonicalize_cloud_url(&server_url.get_untracked());
        if !srv.is_empty() {
          Some(srv)
        } else {
          mica_client::web_runtime::web_origin()
        }
      } else {
        None
      };
      image_blocks::build_blocks_image_urls(blocks, ws_id, cloud_origin.as_deref())
    }));

    // Synchronous flush path (invoked by `flush_pending_persist` and `set_front_matter`)
    {
      let vault_s = vault_p.clone();
      let docs_s = docs_p.clone();
      let tree_s = tree_p.clone();
      let seqs_s = disk_save_seqs.clone();
      let cloud_s = schedule_cloud_patch.clone();
      bridge.set_on_persist(Rc::new(move |md: String, _crdt: Option<Vec<u8>>| {
        doc_dirty_gen.set(doc_dirty_gen.get_untracked().wrapping_add(1));
        if let Some(doc_id) = active_doc.get_untracked() {
          let orig = active_origin.get_untracked();
          let ws_id = active_workspace_id.get_untracked();
          docs_s.borrow_mut().insert(doc_id, md.clone());
          if let Ok(mut map) = seqs_s.lock() {
            let entry = map.entry((orig.clone(), doc_id)).or_insert(0);
            *entry = entry.wrapping_add(1);
          }
          if !cloud_sync::is_cloud_origin(&orig) {
            let _ = vault_s.save_markdown_tracked(
              &orig,
              ws_id,
              doc_id,
              &md,
              mica_core::ActivitySource::Manual,
            );
          }
          let next_bl = compute_backlinks_for(
            &tree_s.borrow(),
            &docs_s.borrow(),
            Some(doc_id),
            &active_title.get_untracked(),
          );
          if backlinks_sig.get_untracked() != next_bl {
            backlinks_sig.set(next_bl);
          }
          cloud_s(orig, ws_id, doc_id, md);
        }
      }));
    }

    // Debounced background persist path for rapid interactive edits:
    // keep Markdown serialization and SQLite writes off the UI thread so large
    // documents never cause frame-time spikes when the 300 ms debounce fires.
    {
      let br_d = bridge.clone();
      let vault_d = vault_p.clone();
      let docs_d = docs_p.clone();
      let seqs_d = disk_save_seqs.clone();
      let cloud_d = schedule_cloud_patch;
      bridge.set_on_dirty(Rc::new(move || {
        let epoch = doc_dirty_gen.get_untracked().wrapping_add(1);
        doc_dirty_gen.set(epoch);
        let Some(doc_id) = active_doc.get_untracked() else {
          return;
        };
        let orig = active_origin.get_untracked();
        let ws_id = active_workspace_id.get_untracked();
        let br_a = br_d.clone();
        let vault_a = vault_d.clone();
        let docs_a = docs_d.clone();
        let seqs_a = seqs_d.clone();
        let cloud_a = cloud_d.clone();
        app_owner.run(move || {
          spawn(async move {
            timer(std::time::Duration::from_millis(300)).await;
            if doc_dirty_gen.get_untracked() != epoch
              || active_origin.get_untracked() != orig
              || active_doc.get_untracked() != Some(doc_id)
            {
              return;
            }
            let Some(blocks) = br_a.take_pending_export_blocks() else {
              return;
            };
            let write_seq = seqs_a
              .lock()
              .ok()
              .map(|mut map| {
                let entry = map.entry((orig.clone(), doc_id)).or_insert(0);
                *entry = entry.wrapping_add(1);
                *entry
              })
              .unwrap_or(0);
            let v_bg = (*vault_a).clone();
            let orig_bg = orig.clone();
            let seqs_bg = seqs_a.clone();
            let cloud_origin_bg = if cloud_sync::is_cloud_origin(&orig) {
              let srv = cloud_sync::canonicalize_cloud_url(&server_url.get_untracked());
              if !srv.is_empty() {
                Some(srv)
              } else {
                mica_client::web_runtime::web_origin()
              }
            } else {
              None
            };
            let md = net::run_blocking(move || {
              let image_map =
                image_blocks::build_blocks_image_urls(&blocks, ws_id, cloud_origin_bg.as_deref());
              let md = mica_editor::export_blocks_markdown(&blocks, &image_map);
              let still_latest = seqs_bg
                .lock()
                .ok()
                .and_then(|map| map.get(&(orig_bg.clone(), doc_id)).copied())
                .is_none_or(|cur| cur == write_seq);
              if still_latest && !cloud_sync::is_cloud_origin(&orig_bg) {
                let _ = v_bg.save_markdown_tracked(
                  &orig_bg,
                  ws_id,
                  doc_id,
                  &md,
                  mica_core::ActivitySource::Manual,
                );
              }
              md
            })
            .await;
            let still_latest = seqs_a
              .lock()
              .ok()
              .and_then(|map| map.get(&(orig.clone(), doc_id)).copied())
              .is_none_or(|cur| cur == write_seq);
            if still_latest {
              docs_a.borrow_mut().insert(doc_id, md.clone());
              cloud_a(orig, ws_id, doc_id, md);
            }
          });
        });
      }));
    }
  }

  let sync_tree_snapshots: Rc<dyn Fn()> = {
    let tree_ref = tree.clone();
    let docs_ref = docs_store.clone();
    Rc::new(move || {
      let (live, trashed) = collect_all_views(&tree_ref.borrow());
      live_views_sig.set(live);
      trashed_views_sig.set(trashed);
      backlinks_sig.set(compute_backlinks_for(
        &tree_ref.borrow(),
        &docs_ref.borrow(),
        active_doc.get_untracked(),
        &active_title.get_untracked(),
      ));
      tree_rev.set(tree_rev.get_untracked() + 1);
    })
  };

  let refresh_snapshots: Rc<dyn Fn(Uuid)> = {
    let v = vault.clone();
    let id_map = snapshot_id_map.clone();
    Rc::new(move |doc_id: Uuid| {
      let orig = active_origin.get_untracked();
      let (entries, ids, hist_items) = format_version_entries(&v, &orig, doc_id);
      snapshot_count.set(entries.len());
      snapshots_sig.set(entries);
      version_items_sig.set(hist_items);
      *id_map.borrow_mut() = ids;
    })
  };

  let refresh_favorite_pages: Rc<dyn Fn()> = {
    let favs = favorites.clone();
    let tree_ref = tree.clone();
    Rc::new(move || {
      let order = favs.borrow();
      let t = tree_ref.borrow();
      let rows = t.all_live_rows();
      let mut list = Vec::new();
      for fav_id in order.iter() {
        if let Some(r) = rows.iter().find(|r| !r.is_folder && r.object_id == *fav_id) {
          list.push((r.object_id, r.name.clone()));
        }
      }
      favorite_pages.set(list);
    })
  };
  refresh_favorite_pages();

  let close_all_popovers: Rc<dyn Fn()> = Rc::new(move || {
    app_menu_open.set(false);
    workspace_menu_open.set(false);
    account_menu_open.set(false);
    new_tab_menu_open.set(false);
  });

  // Load doc into active tab (or new tab)
  let open_doc_internal: Rc<dyn Fn(Uuid, String, bool, bool)> = {
    let docs = docs_store.clone();
    let br = bridge.clone();
    let tree_ref = tree.clone();
    let v = vault.clone();
    let favs = favorites.clone();
    let ref_snaps = refresh_snapshots.clone();
    let cc = cloud_connector.clone();
    let ds = doc_sync.clone();
    let exp_slot = on_cloud_expired_slot.clone();
    Rc::new(
      move |doc_id: Uuid, title: String, record_history: bool, force_new_tab: bool| {
        br.flush_pending_persist();
        let orig = active_origin.get_untracked();
        let ws_id = active_workspace_id.get_untracked();
        let cached_md = docs
          .borrow()
          .get(&doc_id)
          .cloned()
          .or_else(|| v.load_markdown(&orig, doc_id));
        let is_cloud_orig = cloud_sync::is_cloud_origin(&orig) && !ws_id.is_nil();
        let is_cloud_signed = is_cloud_orig && is_cloud_signed_in.get_untracked();
        let already_synced_here = is_cloud_signed && ds.is_active_for(&orig, ws_id, doc_id);
        let needs_remote_load = is_cloud_signed && !already_synced_here && cached_md.is_none();
        let md = cached_md.clone().unwrap_or_default();
        if !already_synced_here && !needs_remote_load && cached_md.is_some() {
          docs.borrow_mut().insert(doc_id, md.clone());
        }
        doc_loading.set(needs_remote_load);
        if is_cloud_orig && !is_cloud_signed && cached_md.is_none() {
          doc_load_error.set(Some(
            "云端登录已过期，暂无法拉取该页面最新内容（云端数据安全无损），请重新登录后继续。"
              .to_string(),
          ));
        } else {
          doc_load_error.set(None);
        }
        // Never overwrite a live CRDT-synced cloud document with a synthetic `load_markdown`
        // session when re-opening/re-clicking the already active page: doing so destroys the
        // shared CRDT lineage while `ds.open_cloud_doc` returns early, causing causal-gap loss.
        if !already_synced_here {
          br.load_markdown(&md);
        }
        active_doc.set(Some(doc_id));
        let live_page = tree_ref
          .borrow()
          .all_live_rows()
          .into_iter()
          .find(|r| !r.is_folder && r.object_id == doc_id);
        let nav_vid = live_page.as_ref().map(|r| r.view_id);
        // Revisiting an existing tab or history entry may carry a title from before a rename.
        let title = if !record_history && !force_new_tab {
          live_page.map_or(title, |r| r.name)
        } else {
          title
        };
        root_focused.set(false);
        if let Some(vid) = nav_vid {
          focused_nav_id.set(Some(vid));
          let now_ms = Utc::now().timestamp_millis();
          tree_ref.borrow_mut().record_visited(vid, now_ms);
          let _ = v.record_last_visited(vid, now_ms);
        }
        page_link_view_id.set(nav_vid);
        active_title.set(title.clone());
        active_is_favorite.set(favs.borrow().contains(&doc_id));
        ref_snaps(doc_id);
        backlinks_sig.set(compute_backlinks_for(
          &tree_ref.borrow(),
          &docs.borrow(),
          Some(doc_id),
          &title,
        ));

        active_folder_name
          .set(resolve_parent_folder_name(&tree_ref.borrow(), doc_id).unwrap_or_default());

        let mut tabs = open_tabs.get_untracked();
        if force_new_tab {
          // Always open a fresh tab so right-clicking any page (including the active one)
          // and choosing "在新标签页打开" visibly creates and switches to a new tab.
          tabs.push(OpenTab::single(doc_id, title.clone()));
          active_tab_idx.set(tabs.len() - 1);
        } else {
          let cur = active_tab_idx
            .get_untracked()
            .min(tabs.len().saturating_sub(1));
          if tabs.get(cur).is_some_and(|t| t.doc_id == doc_id) {
            tabs[cur].title = title.clone();
          } else if let Some(pos) = tabs.iter().position(|t| t.doc_id == doc_id) {
            tabs[pos].title = title.clone();
            active_tab_idx.set(pos);
          } else if record_history {
            if tabs.is_empty() {
              tabs.push(OpenTab::single(doc_id, title.clone()));
              active_tab_idx.set(0);
            } else {
              tabs[cur].navigate(doc_id, title.clone());
            }
          } else if !tabs.is_empty() {
            tabs[cur].doc_id = doc_id;
            tabs[cur].title = title.clone();
          }
        }
        open_tabs.set(tabs);
        active_mode.set(MODE_DOC);
        if is_narrow.get_untracked() {
          sidebar_open.set(false);
        }

        if already_synced_here {
          // Live CRDT session is already attached to `(orig, ws_id, doc_id)`; no reload needed.
        } else if cloud_sync::is_cloud_origin(&orig)
          && is_cloud_signed_in.get_untracked()
          && !ws_id.is_nil()
        {
          let srv_req = server_url.get_untracked();
          ds.open_cloud_doc(
            srv_req.clone(),
            orig.clone(),
            ws_id,
            doc_id,
            account_name.get_untracked(),
          );
          let auth_epoch = active_auth_epoch.get_untracked();
          let fetch_epoch = doc_fetch_gen.get_untracked().wrapping_add(1);
          doc_fetch_gen.set(fetch_epoch);
          let dirty_snap = doc_dirty_gen.get_untracked();
          let (cc_a, docs_a, br_a, tree_a, ds_a, exp_a) = (
            cc.clone(),
            docs.clone(),
            br.clone(),
            tree_ref.clone(),
            ds.clone(),
            exp_slot.clone(),
          );
          app_owner.run(move || {
          spawn(async move {
            let mut conn = cc_a.borrow().clone();
            let res = cloud_sync::fetch_cloud_document(&mut conn, ws_id, doc_id)
              .await;
            if active_auth_epoch.get_untracked() != auth_epoch
              || doc_fetch_gen.get_untracked() != fetch_epoch
              || active_origin.get_untracked() != orig
              || active_workspace_id.get_untracked() != ws_id
              || active_doc.get_untracked() != Some(doc_id)
            {
              return;
            }
            doc_loading.set(false);
            match res {
              Ok((remote_md, _)) => {
                doc_load_error.set(None);
                docs_a.borrow_mut().insert(doc_id, remote_md.clone());
                if !ds_a.is_ready_for(&orig, ws_id, doc_id)
                  && !br_a.is_crdt_synced()
                  && doc_dirty_gen.get_untracked() == dirty_snap
                  && (needs_remote_load || remote_md != md)
                {
                  br_a.load_markdown(&remote_md);
                }
                backlinks_sig.set(compute_backlinks_for(
                  &tree_a.borrow(),
                  &docs_a.borrow(),
                  Some(doc_id),
                  &title,
                ));
              }
              Err(err) => {
                if cloud_sync::is_session_expired_error(&err) {
                  if let Some(cb) = exp_a.borrow().clone() {
                    cb(srv_req);
                  }
                  if needs_remote_load {
                    doc_load_error.set(Some(
                      "云端登录已过期，暂无法拉取该页面最新内容（云端数据安全无损），请重新登录后继续。"
                        .to_string(),
                    ));
                  }
                } else if needs_remote_load && !ds_a.is_ready_for(&orig, ws_id, doc_id) {
                  doc_load_error.set(Some(format!("无法从云端加载页面：{err}")));
                } else {
                  cloud_status.set(format!("加载云端页面失败：{err}"));
                }
              }
            }
          });
        });
        } else {
          doc_loading.set(false);
          ds.close();
        }
      },
    )
  };

  let on_select_doc: Rc<dyn Fn(Uuid, String)> = {
    let inner = open_doc_internal.clone();
    Rc::new(move |doc_id: Uuid, title: String| inner(doc_id, title, true, false))
  };
  extension_views::mount(
    active_mode,
    active_workspace_id,
    active_origin,
    vault.clone(),
    tree.clone(),
    cloud_connector.clone(),
    on_select_doc.clone(),
  );
  extension_views::mount_creation_replay(tree_rev, doc_sync_badge);
  let on_open_in_new_tab: Rc<dyn Fn(Uuid, String)> = {
    let inner = open_doc_internal.clone();
    Rc::new(move |doc_id: Uuid, title: String| inner(doc_id, title, true, true))
  };

  let on_nav_back: Rc<dyn Fn()> = {
    let inner = open_doc_internal.clone();
    Rc::new(move || {
      if active_mode.get_untracked() == extension_views::MODE {
        return;
      }
      let mut tabs = open_tabs.get_untracked();
      let idx = active_tab_idx
        .get_untracked()
        .min(tabs.len().saturating_sub(1));
      if let Some(tab) = tabs.get_mut(idx)
        && tab.cursor > 0
      {
        tab.cursor -= 1;
        let (doc_id, title) = tab.history[tab.cursor].clone();
        open_tabs.set(tabs);
        inner(doc_id, title, false, false);
      }
    })
  };

  let on_nav_forward: Rc<dyn Fn()> = {
    let inner = open_doc_internal.clone();
    Rc::new(move || {
      if active_mode.get_untracked() == extension_views::MODE {
        return;
      }
      let mut tabs = open_tabs.get_untracked();
      let idx = active_tab_idx
        .get_untracked()
        .min(tabs.len().saturating_sub(1));
      if let Some(tab) = tabs.get_mut(idx)
        && tab.cursor + 1 < tab.history.len()
      {
        tab.cursor += 1;
        let (doc_id, title) = tab.history[tab.cursor].clone();
        open_tabs.set(tabs);
        inner(doc_id, title, false, false);
      }
    })
  };

  let on_close_tab_at: Rc<dyn Fn(usize)> = {
    let inner = open_doc_internal.clone();
    Rc::new(move |closing_idx: usize| {
      let mut cur_tabs = open_tabs.get_untracked();
      if cur_tabs.len() <= 1 || closing_idx >= cur_tabs.len() {
        return;
      }
      let cur_active = active_tab_idx.get_untracked().min(cur_tabs.len() - 1);
      cur_tabs.remove(closing_idx);
      let next_active = if closing_idx == cur_active {
        closing_idx.min(cur_tabs.len() - 1)
      } else if closing_idx < cur_active {
        cur_active - 1
      } else {
        cur_active
      };
      let next_doc = cur_tabs[next_active].clone();
      active_tab_idx.set(next_active);
      open_tabs.set(cur_tabs);
      if closing_idx == cur_active {
        inner(next_doc.doc_id, next_doc.title, false, false);
      }
    })
  };

  {
    let sr = server_url;
    let uid_sig = account_id;
    let av_sig = account_avatar_version;
    let cb_sig = avatar_cache_bust_rev;
    let signed_sig = is_cloud_signed_in;
    effect(move || {
      let next = if signed_sig.get() {
        user_avatar::effective_avatar_url(
          &sr.get(),
          &uid_sig.get(),
          av_sig.get().as_deref(),
          cb_sig.get(),
        )
      } else {
        None
      };
      if account_avatar_url.get_untracked() != next {
        account_avatar_url.set(next);
      }
    });
  }

  let focus_title_rev = signal(0u64);
  provide_context(editor_view::FocusTitleSignal(focus_title_rev));
  let sidebar_inline_rename_ctl = sidebar::SidebarInlineRenameSignal::new();
  let sidebar_inline_rename = sidebar_inline_rename_ctl.active_view;
  provide_context(sidebar_inline_rename_ctl.clone());

  let cloud_session = cloud_sync::CloudSessionHandles {
    app_owner,
    vault: vault.clone(),
    tree: tree.clone(),
    docs_store: docs_store.clone(),
    favorites: favorites.clone(),
    bridge: bridge.clone(),
    cloud_connector: cloud_connector.clone(),
    active_origin,
    active_workspace_id,
    active_folder_id,
    active_folder_name,
    workspace_name,
    workspaces,
    active_doc,
    focused_nav_id,
    root_focused,
    focus_title_rev,
    sidebar_inline_rename,
    page_link_view_id,
    active_title,
    title_input_focused: signal(false),
    active_is_favorite,
    open_tabs,
    active_tab_idx,
    active_mode,
    server_url,
    known_servers_sig,
    signed_in_origins_sig,
    selected_cloud_origin,
    world_active_origin,
    world_switcher_open,
    world_can_close,
    allow_local,
    world_busy,
    world_error,
    world_info,
    account_id,
    account_name,
    account_email,
    account_avatar_version,
    avatar_cache_bust_rev,
    is_cloud_signed_in,
    cloud_status,
    auth_gen,
    active_auth_epoch,
    cloud_load_gen,
    views_refresh_gen: signal(0u64),
    pending_view_ops: Rc::new(RefCell::new(cloud_sync::PendingViewOps::default())),
    doc_fetch_gen,
    doc_save_gen,
    doc_loading,
    doc_load_error,
    doc_sync: doc_sync.clone(),
    views_watcher: views_watcher.clone(),
    refresh_snapshots: refresh_snapshots.clone(),
    refresh_favorite_pages: refresh_favorite_pages.clone(),
    sync_tree_snapshots: sync_tree_snapshots.clone(),
    open_doc_internal: open_doc_internal.clone(),
  };
  let comments_ctl = comments::CommentsController::new(cloud_session.clone());

  {
    let cs_views = cloud_session.clone();
    views_watcher.set_on_views_changed(Rc::new(
      move |srv: String, cache_orig: String, ws_id: Uuid| {
        cs_views.refresh_views_only(srv, cache_orig, ws_id);
      },
    ));
    let cs_exp = cloud_session.clone();
    let on_expired: Rc<dyn Fn(String)> = Rc::new(move |srv: String| {
      cs_exp.mark_cloud_session_expired(&srv, false);
    });
    *on_cloud_expired_slot.borrow_mut() = Some(on_expired.clone());
    doc_sync.set_on_session_expired(on_expired.clone());
    views_watcher.set_on_session_expired(on_expired);
  }

  let create_page_in_parent: Rc<dyn Fn(tree_dnd::CreatePlacement, String, String, bool)> = {
    let tree_ref = tree.clone();
    let docs = docs_store.clone();
    let v = vault.clone();
    let inner = open_doc_internal.clone();
    let sync_t = sync_tree_snapshots.clone();
    let cs = cloud_session.clone();
    Rc::new(
      move |placement: tree_dnd::CreatePlacement,
            name: String,
            markdown: String,
            in_new_tab: bool| {
        let orig = active_origin.get_untracked();
        let cur_ws = active_workspace_id.get_untracked();
        let valid_parent = placement.parent_id.filter(|&pid| {
          tree_ref
            .borrow()
            .get(pid)
            .is_some_and(|row| row.object_type == "folder" && !row.is_deleted)
        });
        let after_view_id = placement.after_view_id;
        if cloud_sync::is_cloud_origin(&orig)
          && is_cloud_signed_in.get_untracked()
          && !cur_ws.is_nil()
        {
          cs.create_cloud_page(
            orig,
            cur_ws,
            valid_parent,
            after_view_id,
            name,
            markdown,
            in_new_tab,
          );
          return;
        }
        let new_doc_id = Uuid::new_v4();
        let pos = tree_dnd::next_sibling_position(&tree_ref.borrow(), valid_parent);
        let view_row = make_view(cur_ws, new_doc_id, &name, "page", valid_parent, &pos);
        let new_view_id = view_row.id;
        let _ = v.save_view(&orig, &view_row);
        let _ = v.save_markdown(&orig, new_doc_id, &markdown);
        v.record_doc_created(
          &orig,
          cur_ws,
          new_doc_id,
          mica_core::ActivitySource::Manual,
          &markdown,
        );
        {
          let mut t = tree_ref.borrow_mut();
          t.upsert_view(view_row);
          t.reveal(new_view_id);
        }
        let reorder_ids = {
          let rows = tree_ref.borrow().all_live_rows();
          match after_view_id {
            Some(anchor_id) => {
              tree_dnd::ordered_siblings_placing_after(&rows, valid_parent, anchor_id, new_view_id)
            }
            None => tree_dnd::ordered_siblings_appending(&rows, valid_parent, new_view_id),
          }
        };
        if let Some(ordered) = reorder_ids
          && v.reorder_views(&orig, valid_parent, &ordered).is_ok()
        {
          cloud_sync::CloudSessionHandles::reload_tree_preserving_expanded(
            &tree_ref,
            &v,
            &orig,
            cur_ws,
            new_view_id,
            false,
          );
        }
        let is_blank = markdown.is_empty();
        root_focused.set(false);
        focused_nav_id.set(Some(new_view_id));
        docs.borrow_mut().insert(new_doc_id, markdown);
        sync_t();
        inner(new_doc_id, name, true, in_new_tab);
        if is_blank {
          focus_title_rev.set(focus_title_rev.get_untracked().wrapping_add(1));
        }
      },
    )
  };

  let create_page_with_content: Rc<dyn Fn(String, String)> = {
    let create = create_page_in_parent.clone();
    let tree_ref = tree.clone();
    Rc::new(move |name: String, markdown: String| {
      let rows = tree_ref.borrow().all_live_rows();
      let p = tree_dnd::placement_for_located(
        &rows,
        focused_nav_id.get_untracked(),
        root_focused.get_untracked(),
        active_doc.get_untracked(),
      );
      create(p, name, markdown, false);
    })
  };

  let on_new_page: Rc<dyn Fn()> = {
    let create = create_page_with_content.clone();
    Rc::new(move || {
      create("新页面".to_string(), String::new());
    })
  };

  let create_folder_in_parent: Rc<dyn Fn(tree_dnd::CreatePlacement, Option<String>) -> Uuid> = {
    let tree_ref = tree.clone();
    let v = vault.clone();
    let sync_t = sync_tree_snapshots.clone();
    let cs = cloud_session.clone();
    Rc::new(
      move |placement: tree_dnd::CreatePlacement, custom_name: Option<String>| {
        let orig = active_origin.get_untracked();
        let cur_ws = active_workspace_id.get_untracked();
        let is_interactive_folder = custom_name.is_none();
        let name = custom_name.unwrap_or_else(|| "新文件夹".to_string());
        let valid_parent = placement.parent_id.filter(|&pid| {
          tree_ref
            .borrow()
            .get(pid)
            .is_some_and(|row| row.object_type == "folder" && !row.is_deleted)
        });
        let after_view_id = placement.after_view_id;
        if cloud_sync::is_cloud_origin(&orig)
          && is_cloud_signed_in.get_untracked()
          && !cur_ws.is_nil()
        {
          cs.create_cloud_folder(orig, cur_ws, valid_parent, after_view_id, name);
          return Uuid::nil();
        }
        let fid = Uuid::new_v4();
        let pos = tree_dnd::next_sibling_position(&tree_ref.borrow(), valid_parent);
        let folder = make_view(cur_ws, fid, &name, "folder", valid_parent, &pos);
        let folder_view_id = folder.id;
        let _ = v.save_view(&orig, &folder);
        {
          let mut t = tree_ref.borrow_mut();
          t.upsert_view(folder);
          t.set_expanded(folder_view_id, true);
          t.reveal(folder_view_id);
        }
        let reorder_ids = {
          let rows = tree_ref.borrow().all_live_rows();
          match after_view_id {
            Some(anchor_id) => tree_dnd::ordered_siblings_placing_after(
              &rows,
              valid_parent,
              anchor_id,
              folder_view_id,
            ),
            None => tree_dnd::ordered_siblings_appending(&rows, valid_parent, folder_view_id),
          }
        };
        if let Some(ordered) = reorder_ids
          && v.reorder_views(&orig, valid_parent, &ordered).is_ok()
        {
          cloud_sync::CloudSessionHandles::reload_tree_preserving_expanded(
            &tree_ref,
            &v,
            &orig,
            cur_ws,
            folder_view_id,
            true,
          );
        }
        root_focused.set(false);
        focused_nav_id.set(Some(folder_view_id));
        sync_t();
        if is_interactive_folder {
          sidebar_inline_rename.set(Some(folder_view_id));
        }
        fid
      },
    )
  };

  let on_new_folder: Rc<dyn Fn()> = {
    let create_f = create_folder_in_parent.clone();
    let tree_ref = tree.clone();
    Rc::new(move || {
      let rows = tree_ref.borrow().all_live_rows();
      let p = tree_dnd::placement_for_located(
        &rows,
        focused_nav_id.get_untracked(),
        root_focused.get_untracked(),
        active_doc.get_untracked(),
      );
      let _ = create_f(p, None);
    })
  };

  // Import batch of ImportedPageSpec into an optional parent folder
  let import_page_specs: Rc<dyn Fn(Option<Uuid>, Vec<ImportedPageSpec>) -> usize> = {
    let tree_ref = tree.clone();
    let docs = docs_store.clone();
    let v = vault.clone();
    let inner = open_doc_internal.clone();
    let sync_t = sync_tree_snapshots.clone();
    let cs = cloud_session.clone();
    Rc::new(
      move |base_parent: Option<Uuid>, specs: Vec<ImportedPageSpec>| {
        if specs.is_empty() {
          return 0;
        }
        let orig = active_origin.get_untracked();
        let cur_ws = active_workspace_id.get_untracked();
        if cloud_sync::is_cloud_origin(&orig)
          && is_cloud_signed_in.get_untracked()
          && !cur_ws.is_nil()
        {
          let count = specs.len();
          cs.import_cloud_pages(orig, cur_ws, base_parent, specs);
          return count;
        }
        let mut folder_cache: HashMap<(Option<Uuid>, String), Uuid> = HashMap::new();
        let mut last_opened: Option<(Uuid, String)> = None;
        let mut imported = 0usize;
        for spec in specs {
          let mut parent = base_parent;
          for seg in spec.folder_path {
            let seg_trim = seg.trim().to_string();
            if seg_trim.is_empty() {
              continue;
            }
            let key = (parent, seg_trim.clone());
            let fid = if let Some(&existing) = folder_cache.get(&key) {
              existing
            } else {
              let fid = Uuid::new_v4();
              let pos = format!("{:010}", (tree_ref.borrow().all_live_rows().len() + 1) * 10);
              let f = make_view(cur_ws, fid, &seg_trim, "folder", parent, &pos);
              let _ = v.save_view(&orig, &f);
              {
                let mut t = tree_ref.borrow_mut();
                t.upsert_view(f);
                t.set_expanded(fid, true);
              }
              folder_cache.insert(key, fid);
              fid
            };
            parent = Some(fid);
          }
          let doc_id = Uuid::new_v4();
          let pos = format!("{:010}", (tree_ref.borrow().all_live_rows().len() + 1) * 10);
          let page = make_view(cur_ws, doc_id, &spec.title, "page", parent, &pos);
          let _ = v.save_view(&orig, &page);
          let _ = v.save_markdown(&orig, doc_id, &spec.markdown);
          v.record_doc_created(
            &orig,
            cur_ws,
            doc_id,
            mica_core::ActivitySource::Import,
            &spec.markdown,
          );
          {
            let mut t = tree_ref.borrow_mut();
            t.upsert_view(page);
            if let Some(pid) = parent {
              t.set_expanded(pid, true);
            }
          }
          docs.borrow_mut().insert(doc_id, spec.markdown);
          last_opened = Some((doc_id, spec.title));
          imported += 1;
        }
        sync_t();
        if let Some((did, title)) = last_opened {
          inner(did, title, true, false);
        }
        imported
      },
    )
  };

  let reload_workspace_tree = {
    let tree_ref = tree.clone();
    let docs = docs_store.clone();
    let v = vault.clone();
    let ref_favs = refresh_favorite_pages.clone();
    let sync_t = sync_tree_snapshots.clone();
    let cs = cloud_session.clone();
    Rc::new(move |after_trash: bool| {
      let orig = active_origin.get_untracked();
      let cur_ws = active_workspace_id.get_untracked();
      let views = v.list_workspace_views(&orig, cur_ws);
      let mut next_docs = docs.borrow().clone();
      for row in &views {
        if cloud_sync::is_page_view(row)
          && !next_docs.contains_key(&row.object_id)
          && let Some(md) = v.load_markdown(&orig, row.object_id)
        {
          next_docs.insert(row.object_id, md);
        }
      }
      *docs.borrow_mut() = next_docs;
      let expanded: Vec<Uuid> = tree_ref
        .borrow()
        .visible_rows()
        .into_iter()
        .filter(|r| r.is_folder && r.expanded)
        .map(|r| r.view_id)
        .collect();
      let live_docs = after_trash.then(|| cloud_sync::live_document_ids(&views));
      let mut next_tree = PageTreeModel::new(views);
      for id in expanded {
        next_tree.set_expanded(id, true);
      }
      *tree_ref.borrow_mut() = next_tree;
      if let Some(live_docs) = live_docs {
        cs.reconcile_open_tabs(&live_docs);
      }
      ref_favs();
      sync_t();
    })
  };

  let reload_tree_from_vault: Rc<dyn Fn()> = {
    let reload = reload_workspace_tree.clone();
    Rc::new(move || reload(false))
  };

  let on_rename_view: Rc<dyn Fn(Uuid, String)> = {
    let tree_ref = tree.clone();
    let v = vault.clone();
    let ref_favs = refresh_favorite_pages.clone();
    let sync_t = sync_tree_snapshots.clone();
    let cs = cloud_session.clone();
    Rc::new(move |vid: Uuid, next_name: String| {
      let orig = active_origin.get_untracked();
      let cur_ws = active_workspace_id.get_untracked();
      let updated = {
        let mut t = tree_ref.borrow_mut();
        t.get(vid).cloned().map(|mut row| {
          row.name = next_name.clone();
          row.updated_at = Utc::now();
          t.upsert_view(row.clone());
          row
        })
      };
      if let Some(row) = updated {
        let _ = v.save_view(&orig, &row);
        cs.rename_cloud_view(&orig, cur_ws, vid, next_name.clone());
        if active_doc.get_untracked() == Some(row.object_id) {
          active_title.set(next_name.clone());
        }
        let mut tabs = open_tabs.get_untracked();
        for tab in &mut tabs {
          if tab.doc_id == row.object_id {
            tab.title = next_name.clone();
          }
        }
        open_tabs.set(tabs);
        ref_favs();
        sync_t();
      }
    })
  };

  let on_trash_view: Rc<dyn Fn(Uuid)> = {
    let v = vault.clone();
    let reload = reload_workspace_tree.clone();
    let cs = cloud_session.clone();
    Rc::new(move |vid| {
      let orig = active_origin.get_untracked();
      let cur_ws = active_workspace_id.get_untracked();
      if let Err(err) = v.trash_view_subtree(&orig, vid) {
        cs.bridge.set_status_flash(format!("移入回收站失败：{err}"));
        return;
      }
      reload(true);
      cs.spawn_cloud_op("云端移入回收站", move |c| async move {
        c.delete_view(cur_ws, vid).await
      });
    })
  };

  let on_restore_view: Rc<dyn Fn(Uuid)> = {
    let v = vault.clone();
    let reload = reload_tree_from_vault.clone();
    let cs = cloud_session.clone();
    Rc::new(move |vid: Uuid| {
      let orig = active_origin.get_untracked();
      let cur_ws = active_workspace_id.get_untracked();
      let _ = v.restore_view_subtree(&orig, vid);
      reload();
      cs.spawn_cloud_op("云端恢复页面", move |c| async move {
        c.restore_view(cur_ws, vid).await
      });
    })
  };

  let on_purge_view: Rc<dyn Fn(Uuid)> = {
    let v = vault.clone();
    let reload = reload_tree_from_vault.clone();
    let cs = cloud_session.clone();
    Rc::new(move |vid: Uuid| {
      let orig = active_origin.get_untracked();
      let cur_ws = active_workspace_id.get_untracked();
      let _ = v.purge_view_subtree(&orig, vid);
      reload();
      cs.spawn_cloud_op("云端永久删除", move |c| async move {
        c.purge_view(cur_ws, vid).await
      });
    })
  };

  let on_purge_all_trash: Rc<dyn Fn() -> usize> = {
    let v = vault.clone();
    let reload = reload_tree_from_vault.clone();
    let cs = cloud_session.clone();
    Rc::new(move || {
      let orig = active_origin.get_untracked();
      let ws = active_workspace_id.get_untracked();
      let n = v.purge_all_trash(&orig, ws).unwrap_or(0);
      reload();
      cs.spawn_cloud_op("云端清空回收站", move |c| async move {
        c.purge_workspace_trash(ws).await
      });
      n
    })
  };

  let on_reorder_views: Rc<dyn Fn(Option<Uuid>, Vec<Uuid>)> = {
    let v = vault.clone();
    let reload = reload_tree_from_vault.clone();
    let cs = cloud_session.clone();
    Rc::new(move |parent_id: Option<Uuid>, ordered_ids: Vec<Uuid>| {
      let orig = active_origin.get_untracked();
      let cur_ws = active_workspace_id.get_untracked();
      if v.reorder_views(&orig, parent_id, &ordered_ids).is_ok() {
        reload();
        cs.spawn_cloud_op("云端排序同步", move |c| {
          let ordered_ids = ordered_ids.clone();
          async move { c.reorder_views(cur_ws, parent_id, &ordered_ids).await }
        });
      }
    })
  };

  let on_move_view: Rc<dyn Fn(Uuid, i32)> = {
    let tree_ref = tree.clone();
    let reorder = on_reorder_views.clone();
    Rc::new(move |vid: Uuid, delta: i32| {
      let rows = tree_ref.borrow().visible_rows();
      let Some(pos_idx) = rows.iter().position(|r| r.view_id == vid) else {
        return;
      };
      let target_parent = rows[pos_idx].parent_view_id;
      let mut siblings: Vec<Uuid> = rows
        .iter()
        .filter(|r| r.parent_view_id == target_parent)
        .map(|r| r.view_id)
        .collect();
      let Some(sib_idx) = siblings.iter().position(|&id| id == vid) else {
        return;
      };
      let next_idx = (sib_idx as isize + delta as isize)
        .clamp(0, siblings.len().saturating_sub(1) as isize) as usize;
      if next_idx == sib_idx {
        return;
      }
      siblings.swap(sib_idx, next_idx);
      reorder(target_parent, siblings);
    })
  };

  let on_set_icon: Rc<dyn Fn(Uuid, Option<String>)> = {
    let v = vault.clone();
    let tree_ref = tree.clone();
    let sync_t = sync_tree_snapshots.clone();
    Rc::new(move |vid: Uuid, icon: Option<String>| {
      let _ = v.set_view_icon(vid, icon.as_deref());
      {
        let mut t = tree_ref.borrow_mut();
        if let Some(mut row) = t.get(vid).cloned() {
          row.icon = icon;
          t.upsert_view(row);
        }
      }
      sync_t();
    })
  };

  let on_duplicate_view: Rc<dyn Fn(Uuid)> = {
    let v = vault.clone();
    let tree_ref = tree.clone();
    let reload = reload_tree_from_vault.clone();
    let cs = cloud_session.clone();
    let b = bridge.clone();
    Rc::new(move |vid: Uuid| {
      let orig = active_origin.get_untracked();
      let cur_ws = active_workspace_id.get_untracked();
      let base_name = tree_ref
        .borrow()
        .get(vid)
        .map(|r| format!("{} (副本)", r.name))
        .unwrap_or_else(|| "未命名副本".to_string());
      if cloud_sync::is_cloud_origin(&orig) {
        cs.clone_cloud_view(orig, cur_ws, vid, base_name);
        return;
      }
      if let Ok(cloned) = v.clone_view(&orig, vid, &base_name) {
        reload();
        tree_ref.borrow_mut().reveal(cloned.id);
        root_focused.set(false);
        focused_nav_id.set(Some(cloned.id));
        b.set_status_flash(format!("已创建副本：{}", cloned.name));
      }
    })
  };

  let on_switch_workspace: Rc<dyn Fn(WorkspaceEntry)> = {
    let v = vault.clone();
    let cs = cloud_session.clone();
    Rc::new(move |entry: WorkspaceEntry| {
      workspace_menu_open.set(false);
      let mut ws_views = v.list_workspace_views(&entry.origin, entry.id);
      if cloud_sync::is_cloud_origin(&entry.origin) {
        if ws_views.is_empty() {
          cs.begin_cloud_workspace_switch(entry.origin.clone(), entry.id, entry.name.clone());
        } else {
          cs.apply_workspace_views(
            entry.origin.clone(),
            entry.id,
            entry.name.clone(),
            ws_views,
            None,
            false,
          );
        }
        cs.refresh_workspace(entry.origin, entry.id, entry.name, None);
        return;
      }

      if ws_views.is_empty() {
        let fid = Uuid::new_v4();
        let did = Uuid::new_v4();
        let f = make_view(entry.id, fid, "知识库", "folder", None, "0000000010");
        let p = make_view(entry.id, did, "工作区首页", "page", Some(fid), "0000000010");
        let _ = v.save_view(&entry.origin, &f);
        let _ = v.save_view(&entry.origin, &p);
        let _ = v.save_markdown(&entry.origin, did, "# 工作区首页\n\n在此开始记录。");
        ws_views = vec![f, p];
      } else if !ws_views
        .iter()
        .any(|r| cloud_sync::is_page_view(r) && !r.is_deleted)
      {
        let fid = ws_views
          .iter()
          .find(|r| r.object_type == "folder" && !r.is_deleted)
          .map(|r| r.id);
        let did = Uuid::new_v4();
        let p = make_view(entry.id, did, "新页面", "page", fid, "0000000010");
        let _ = v.save_view(&entry.origin, &p);
        let _ = v.save_markdown(&entry.origin, did, "");
        ws_views.push(p);
      }
      cs.apply_workspace_views(entry.origin, entry.id, entry.name, ws_views, None, false);
    })
  };

  // Debounced cloud title rename state so rapid typing in the middle of the
  // page title never fires concurrent out-of-order `PATCH /views/{id}` requests
  // or gets clobbered by its own `views_changed` WS echo.
  struct PendingTitleRename {
    origin: String,
    ws_id: Uuid,
    view_id: Uuid,
    name: String,
  }
  let title_rename_gen = signal(0u64);
  let pending_title_rename: Rc<RefCell<Option<PendingTitleRename>>> = Rc::new(RefCell::new(None));

  let flush_pending_title_rename: Rc<dyn Fn()> = {
    let pending = pending_title_rename.clone();
    let cs = cloud_session.clone();
    Rc::new(move || {
      let Some(PendingTitleRename {
        origin: orig,
        ws_id,
        view_id: vid,
        name: next_name,
      }) = pending.borrow_mut().take()
      else {
        return;
      };
      let trimmed = next_name.trim();
      let wire_name = if trimmed.is_empty() {
        "新页面".to_string()
      } else {
        trimmed.to_string()
      };
      cs.rename_cloud_view(&orig, ws_id, vid, wire_name);
    })
  };

  let on_title_focus_change: Rc<dyn Fn(bool)> = {
    let cs = cloud_session.clone();
    let flush = flush_pending_title_rename.clone();
    Rc::new(move |focused: bool| {
      cs.title_input_focused.set(focused);
      if !focused {
        flush();
      }
    })
  };

  let on_rename_active: Rc<dyn Fn(String)> = {
    let tree_ref = tree.clone();
    let v = vault.clone();
    let ref_favs = refresh_favorite_pages.clone();
    let sync_t = sync_tree_snapshots.clone();
    let cs = cloud_session.clone();
    let pending = pending_title_rename.clone();
    let flush = flush_pending_title_rename.clone();
    Rc::new(move |next_name: String| {
      active_title.set(next_name.clone());
      let Some(doc_id) = active_doc.get_untracked() else {
        return;
      };
      let orig = active_origin.get_untracked();
      let cur_ws = active_workspace_id.get_untracked();
      let target_id = tree_ref
        .borrow()
        .all_live_rows()
        .into_iter()
        .find(|r| !r.is_folder && r.object_id == doc_id)
        .map(|r| r.view_id);
      let Some(vid) = target_id else {
        return;
      };
      let persisted_name = if next_name.trim().is_empty() {
        "新页面".to_string()
      } else {
        next_name.clone()
      };
      let updated = {
        let mut t = tree_ref.borrow_mut();
        t.get(vid).cloned().map(|mut row| {
          row.name = persisted_name.clone();
          row.updated_at = Utc::now();
          t.upsert_view(row.clone());
          row
        })
      };
      if let Some(row) = updated {
        let _ = v.save_view(&orig, &row);
        let mut tabs = open_tabs.get_untracked();
        for tab in &mut tabs {
          if tab.doc_id == row.object_id {
            tab.title = persisted_name.clone();
          }
        }
        open_tabs.set(tabs);
        ref_favs();
        sync_t();

        if cloud_sync::is_cloud_origin(&orig)
          && is_cloud_signed_in.get_untracked()
          && !cur_ws.is_nil()
        {
          cs.pending_view_ops
            .borrow_mut()
            .set_pending_title(vid, persisted_name.clone());
          *pending.borrow_mut() = Some(PendingTitleRename {
            origin: orig,
            ws_id: cur_ws,
            view_id: vid,
            name: persisted_name,
          });
          let epoch = title_rename_gen.get_untracked().wrapping_add(1);
          title_rename_gen.set(epoch);
          let flush_t = flush.clone();
          app_owner.run(move || {
            spawn(async move {
              timer(std::time::Duration::from_millis(400)).await;
              if title_rename_gen.get_untracked() == epoch {
                flush_t();
              }
            });
          });
        }
      }
    })
  };

  let on_trash_active: Rc<dyn Fn()> = {
    let tree_ref = tree.clone();
    let trash_v = on_trash_view.clone();
    Rc::new(move || {
      let Some(doc_id) = active_doc.get_untracked() else {
        return;
      };
      let target_id = tree_ref
        .borrow()
        .all_live_rows()
        .into_iter()
        .find(|r| !r.is_folder && r.object_id == doc_id)
        .map(|r| r.view_id);
      if let Some(vid) = target_id {
        trash_v(vid);
      }
    })
  };

  let on_toggle_favorite: Rc<dyn Fn()> = {
    let favs = favorites.clone();
    let v = vault.clone();
    let br = bridge.clone();
    let ref_favs = refresh_favorite_pages.clone();
    Rc::new(move || {
      if let Some(doc_id) = active_doc.get_untracked() {
        let now_fav = {
          let mut vec = favs.borrow_mut();
          if let Some(pos) = vec.iter().position(|&id| id == doc_id) {
            vec.remove(pos);
            false
          } else {
            vec.push(doc_id);
            true
          }
        };
        let _ = v.set_favorites_for(active_workspace_id.get_untracked(), &favs.borrow());
        active_is_favorite.set(now_fav);
        ref_favs();
        br.set_status_flash(if now_fav {
          "已加入收藏"
        } else {
          "已取消收藏"
        });
      }
    })
  };

  let on_remove_favorite: Rc<dyn Fn(Uuid)> = {
    let favs = favorites.clone();
    let v = vault.clone();
    let ref_favs = refresh_favorite_pages.clone();
    Rc::new(move |doc_id: Uuid| {
      favs.borrow_mut().retain(|&id| id != doc_id);
      let _ = v.set_favorites_for(active_workspace_id.get_untracked(), &favs.borrow());
      if active_doc.get_untracked() == Some(doc_id) {
        active_is_favorite.set(false);
      }
      ref_favs();
    })
  };

  // Real Export & Import callbacks (`app_transfer_io` + `transfer.rs` + `mica-interchange`).
  let AppTransferHandlers {
    on_export_page_markdown,
    on_export_page_html,
    on_export_markdown,
    on_export_html,
    on_export_bundle,
    export_workspace_zip,
    export_folder_zip,
    on_import_markdown,
    on_import_zip_picker,
    on_import_files_picker,
    on_import_folder_picker,
  } = app_transfer_io::build_transfer_handlers(AppTransferContext {
    app_owner,
    vault: vault.clone(),
    bridge: bridge.clone(),
    tree: tree.clone(),
    docs_store: docs_store.clone(),
    active_doc,
    active_origin,
    active_title,
    active_workspace_id,
    workspace_name,
    workspaces,
    export_preview,
    create_page_with_content: create_page_with_content.clone(),
    import_page_specs: import_page_specs.clone(),
  });

  // Snapshots & 980×640 Version History Diff callbacks
  let load_version_diff_preview: Rc<dyn Fn(String)> = {
    let v = vault.clone();
    let id_map = snapshot_id_map.clone();
    Rc::new(move |ver_id: String| {
      version_selected_id.set(Some(ver_id.clone()));
      let Some(doc_id) = active_doc.get_untracked() else {
        return;
      };
      let orig = active_origin.get_untracked();
      if let Ok(curr_md) = v.load_version_markdown(&orig, doc_id, &ver_id) {
        version_current_md.set(curr_md);
      }
      let ids = id_map.borrow();
      let prev = ids
        .iter()
        .position(|x| x == &ver_id)
        .and_then(|pos| ids.get(pos + 1))
        .and_then(|prev_id| v.load_version_markdown(&orig, doc_id, prev_id).ok());
      version_prev_md.set(prev);
    })
  };

  let on_open_version_history: Rc<dyn Fn()> = {
    let ref_snaps = refresh_snapshots.clone();
    let load_prev = load_version_diff_preview.clone();
    let id_map = snapshot_id_map.clone();
    Rc::new(move || {
      if let Some(doc_id) = active_doc.get_untracked() {
        ref_snaps(doc_id);
        let first_id = id_map.borrow().first().cloned();
        if let Some(first_id) = first_id {
          load_prev(first_id);
        }
      }
      version_modal_open.set(true);
    })
  };

  let on_save_snapshot: Rc<dyn Fn()> = {
    let v = vault.clone();
    let br = bridge.clone();
    let ref_snaps = refresh_snapshots.clone();
    Rc::new(move || {
      br.flush_pending_persist();
      if let Some(doc_id) = active_doc.get_untracked() {
        let orig = active_origin.get_untracked();
        match v.create_version_snapshot(&orig, doc_id, Some("手动快照")) {
          Ok(()) => {
            ref_snaps(doc_id);
            let count = snapshot_count.get_untracked();
            export_preview.set(format!("版本快照已保存（共 {count} 个）"));
            br.set_status_flash(format!("已保存快照 #{count}"));
          }
          Err(e) => export_preview.set(format!("保存快照失败：{e}")),
        }
      }
    })
  };

  let on_restore_version_by_id: Rc<dyn Fn(String)> = {
    let v = vault.clone();
    let br = bridge.clone();
    let docs = docs_store.clone();
    let ref_snaps = refresh_snapshots.clone();
    Rc::new(move |ver_id: String| {
      if reading_mode.get_untracked() {
        br.set_status_flash("请先退出阅读模式再恢复版本");
        return;
      }
      let Some(doc_id) = active_doc.get_untracked() else {
        return;
      };
      let orig = active_origin.get_untracked();
      match v.restore_version_markdown(&orig, doc_id, &ver_id) {
        Ok(md) => {
          docs.borrow_mut().insert(doc_id, md.clone());
          br.load_markdown(&md);
          ref_snaps(doc_id);
          version_modal_open.set(false);
          br.set_status_flash("已恢复历史版本");
        }
        Err(e) => br.set_status_flash(format!("恢复失败：{e}")),
      }
    })
  };

  let on_restore_snapshot: Rc<dyn Fn(i64)> = {
    let id_map = snapshot_id_map.clone();
    let restore_id = on_restore_version_by_id.clone();
    Rc::new(move |idx: i64| {
      let ver_id = id_map.borrow().get(idx as usize).cloned();
      if let Some(ver_id) = ver_id {
        restore_id(ver_id);
      }
    })
  };

  let on_open_graph: Rc<dyn Fn()> = {
    let tree_ref = tree.clone();
    let docs = docs_store.clone();
    Rc::new(move || {
      let (live, _) = collect_all_views(&tree_ref.borrow());
      graph_data.set(graph_dialog::build_local_page_graph(&live, &docs.borrow()));
      graph_modal_open.set(true);
    })
  };

  let on_toggle_theme: Rc<dyn Fn()> = {
    let v = vault.clone();
    Rc::new(move || {
      let next = !dark_mode.get_untracked();
      dark_mode.set(next);
      let _ = v.set_bool_pref("darkMode", next);
      set_color_scheme(if next {
        Appearance::Dark
      } else {
        Appearance::Light
      });
    })
  };

  let on_open_search_with: Rc<dyn Fn(Option<String>, bool)> = {
    let close_p = close_all_popovers.clone();
    let br_s = bridge.clone();
    Rc::new(move |query: Option<String>, in_new_tab: bool| {
      br_s.flush_pending_persist();
      close_p();
      settings_modal_open.set(false);
      search_initial_query.set(query);
      search_open_in_new_tab.set(in_new_tab);
      search_modal_open.set(true);
    })
  };

  let on_open_search: Rc<dyn Fn()> = {
    let open_s = on_open_search_with.clone();
    Rc::new(move || open_s(None, false))
  };
  // Folder overview pane: which folder (None = workspace root) and its data + preview cache.
  let overview_folder: Signal<Option<Uuid>> = signal(None);
  let overview_items: Signal<Vec<workspace_views::OverviewItem>> = signal(Vec::new());
  let overview_crumbs: Signal<Vec<(Option<Uuid>, String)>> = signal(Vec::new());
  let overview_preview_cache = Rc::new(RefCell::new(mica_client::DocPreviewCache::new()));
  {
    let tree_o = tree.clone();
    let vault_o = vault.clone();
    let cache_o = overview_preview_cache.clone();
    effect(move || {
      tree_rev.get();
      let folder = overview_folder.get();
      let orig = active_origin.get();
      if active_mode.get() != MODE_FOLDER {
        return;
      }
      if let Some(fid) = folder {
        let now_ms = Utc::now().timestamp_millis();
        tree_o.borrow_mut().record_visited(fid, now_ms);
        let _ = vault_o.record_last_visited(fid, now_ms);
      }
      let mut cache = cache_o.borrow_mut();
      if let Some(cur_doc) = active_doc.get_untracked() {
        cache.invalidate(&orig, cur_doc);
      }
      let t = tree_o.borrow();
      overview_items.set(folder_overview::overview_items_with_previews(
        &t, folder, &orig, &vault_o, &mut cache,
      ));
      overview_crumbs.set(folder_overview::breadcrumb(&t, folder));
    });
  }
  // Empty-tab start pane (`home_screen_view`): recently edited pages.
  let home_recents: Signal<Vec<(Uuid, String, String)>> = signal(Vec::new());
  {
    let tree_h = tree.clone();
    effect(move || {
      tree_rev.get();
      let items = search_view::derive_recents_from_tree(&tree_h.borrow())
        .into_iter()
        .map(|r| (r.document_id, r.title, r.relative_time))
        .collect();
      home_recents.set(items);
    });
  }

  let on_open_settings: Rc<dyn Fn()> = {
    let close_p = close_all_popovers.clone();
    Rc::new(move || {
      close_p();
      search_modal_open.set(false);
      version_modal_open.set(false);
      graph_modal_open.set(false);
      workspace_settings_open.set(false);
      share_modal_open.set(false);
      about_modal_open.set(false);
      settings_modal_open.set(true);
    })
  };

  // Global App-Level Keyboard Shortcuts (1:1 Flutter `_appShortcuts` + `tab_shortcuts.dart`)
  {
    let open_s = on_open_search.clone();
    on_key_with(
      "shift+mod+f",
      KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
      },
      move |_| {
        if search_modal_open.get_untracked() {
          search_modal_open.set(false);
        } else {
          open_s();
        }
      },
    );
  }
  {
    let open_set = on_open_settings.clone();
    on_key_with(
      "mod+,",
      KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
      },
      move |_| {
        if settings_modal_open.get_untracked() {
          settings_modal_open.set(false);
        } else {
          open_set();
        }
      },
    );
  }
  {
    let new_p = on_new_page.clone();
    on_key_with(
      "mod+n",
      KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
      },
      move |_| {
        new_p();
      },
    );
  }
  {
    let open_s = on_open_search_with.clone();
    on_key_with(
      "mod+t",
      KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
      },
      move |_| {
        open_s(None, true);
      },
    );
  }
  {
    let close_tab = on_close_tab_at.clone();
    let plugin_tabs = use_context::<extension_views::Views>();
    on_key_with(
      "mod+w",
      KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
      },
      move |_| {
        if !extension_views::close_current(plugin_tabs.as_ref()) {
          close_tab(active_tab_idx.get_untracked());
        }
      },
    );
  }
  {
    let inner = open_doc_internal.clone();
    let plugin_tabs = use_context::<extension_views::Views>();
    on_key_with(
      "ctrl+tab",
      KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
      },
      move |_| {
        let tabs = open_tabs.get_untracked();
        if let Some(next) = extension_views::cycle(
          plugin_tabs.as_ref(),
          tabs.len(),
          active_tab_idx.get_untracked(),
          false,
        ) {
          active_tab_idx.set(next);
          inner(tabs[next].doc_id, tabs[next].title.clone(), false, false);
        }
      },
    );
  }
  {
    let inner = open_doc_internal.clone();
    let plugin_tabs = use_context::<extension_views::Views>();
    on_key_with(
      "shift+ctrl+tab",
      KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
      },
      move |_| {
        let tabs = open_tabs.get_untracked();
        if let Some(next) = extension_views::cycle(
          plugin_tabs.as_ref(),
          tabs.len(),
          active_tab_idx.get_untracked(),
          true,
        ) {
          active_tab_idx.set(next);
          inner(tabs[next].doc_id, tabs[next].title.clone(), false, false);
        }
      },
    );
  }
  for (stroke, delta) in [
    ("mod+=", 1),
    ("shift+mod+=", 1),
    ("mod+-", -1),
    ("mod+0", 0),
  ] {
    let zc = zoom_ctrl.clone();
    on_key_with(
      stroke,
      KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
      },
      move |_| {
        if delta == 0 {
          zc.reset();
        } else {
          zc.step_by(delta);
        }
      },
    );
  }
  {
    let close_p = close_all_popovers.clone();
    let any_app_overlay_open = computed(move || {
      settings_modal_open.get()
        || search_modal_open.get()
        || about_modal_open.get()
        || workspace_settings_open.get()
        || graph_modal_open.get()
        || version_modal_open.get()
        || share_modal_open.get()
        || transfer_modal_open.get()
        || global_ai_open.get()
        || inline_ai_open.get()
        || world_switcher_open.get()
        || app_menu_open.get()
        || workspace_menu_open.get()
        || account_menu_open.get()
        || new_tab_menu_open.get()
    });
    if let Some(registry) = use_context::<extension_commands::Registry>() {
      effect(move || registry.modal_open.set(any_app_overlay_open.get()));
    }
    effect(move || {
      if !any_app_overlay_open.get() {
        return;
      }
      let close_p = close_p.clone();
      on_key_with(
        "escape",
        KeyOptions {
          when: When::Always,
          repeat: false,
          pass_through: true,
          ..KeyOptions::default()
        },
        move |_| {
          if about_modal_open.get_untracked() {
            about_modal_open.set(false);
            return;
          }
          if app_menu_open.get_untracked()
            || workspace_menu_open.get_untracked()
            || account_menu_open.get_untracked()
            || new_tab_menu_open.get_untracked()
          {
            close_p();
            return;
          }
          search_modal_open.set(false);
          settings_modal_open.set(false);
          workspace_settings_open.set(false);
          graph_modal_open.set(false);
          version_modal_open.set(false);
          share_modal_open.set(false);
          transfer_modal_open.set(false);
          global_ai_open.set(false);
          inline_ai_open.set(false);
          world_switcher_open.set(false);
        },
      );
    });
  }

  // Sidebar callbacks (full 1:1 right-click + DnD + multi-select + Emoji + folder import/export)
  let sidebar_cb = Rc::new(SidebarCallbacks {
    on_select_doc: on_select_doc.clone(),
    on_new_page: on_new_page.clone(),
    on_new_folder,
    on_rename_view: on_rename_view.clone(),
    on_trash_view: on_trash_view.clone(),
    on_move_view,
    on_open_folder_overview: Rc::new(move |fid: Uuid| {
      overview_folder.set(Some(fid));
      active_mode.set(MODE_FOLDER);
    }),
    on_open_search: on_open_search.clone(),
    on_open_settings: on_open_settings.clone(),
    on_toggle_workspace_menu: Rc::new(move || {
      account_menu_open.set(false);
      app_menu_open.set(false);
      new_tab_menu_open.set(false);
      workspace_menu_open.set(!workspace_menu_open.get_untracked());
    }),
    on_toggle_account_menu: Rc::new(move || {
      workspace_menu_open.set(false);
      app_menu_open.set(false);
      new_tab_menu_open.set(false);
      account_menu_open.set(!account_menu_open.get_untracked());
    }),
    on_open_graph: on_open_graph.clone(),
    on_open_workspace_settings: Rc::new(move || workspace_settings_open.set(true)),
    on_remove_favorite,
    on_open_in_new_tab: on_open_in_new_tab.clone(),
    on_new_child_page: {
      let create = create_page_in_parent.clone();
      let tree_ref = tree.clone();
      Rc::new(move |folder_id: Uuid| {
        let rows = tree_ref.borrow().all_live_rows();
        let p = tree_dnd::placement_in_folder(
          &rows,
          folder_id,
          focused_nav_id.get_untracked(),
          root_focused.get_untracked(),
          active_doc.get_untracked(),
        );
        create(p, "新页面".to_string(), String::new(), false);
      })
    },
    on_new_child_folder: {
      let create_f = create_folder_in_parent.clone();
      let tree_ref = tree.clone();
      Rc::new(move |folder_id: Uuid| {
        let rows = tree_ref.borrow().all_live_rows();
        let p = tree_dnd::placement_in_folder(
          &rows,
          folder_id,
          focused_nav_id.get_untracked(),
          root_focused.get_untracked(),
          active_doc.get_untracked(),
        );
        let _ = create_f(p, None);
      })
    },
    on_set_icon: on_set_icon.clone(),
    on_duplicate_view,
    on_export_folder_backup: {
      let exp = export_folder_zip.clone();
      Rc::new(move |fid: Uuid| exp(fid, ArchiveExportFormat::BackupMicaZip))
    },
    on_export_folder_markdown: {
      let exp = export_folder_zip.clone();
      Rc::new(move |fid: Uuid| exp(fid, ArchiveExportFormat::MarkdownZip))
    },
    on_export_page_markdown: on_export_page_markdown.clone(),
    on_export_page_html: on_export_page_html.clone(),
    on_import_files_into_folder: {
      let imp = on_import_files_picker.clone();
      Rc::new(move |fid: Uuid| imp(Some(fid)))
    },
    on_import_folder_into_folder: {
      let imp = on_import_folder_picker.clone();
      Rc::new(move |fid: Uuid| imp(Some(fid)))
    },
    on_open_rename_modal: Some(Rc::new(move |vid: Uuid, cur_name: String| {
      sidebar_rename_view.set(Some(vid));
      sidebar_rename_initial.set(cur_name);
      sidebar_rename_open.set(true);
    })),
    on_open_emoji_modal: Some(Rc::new(move |vid: Uuid, cur_icon: Option<String>| {
      sidebar_emoji_view.set(Some(vid));
      sidebar_emoji_current.set(cur_icon);
      sidebar_emoji_open.set(true);
    })),
    on_transfer_move: Rc::new(move |ids: Vec<Uuid>| {
      transfer_source_ids.set(ids);
      transfer_copy_mode.set(false);
      transfer_modal_open.set(true);
    }),
    on_transfer_copy: Rc::new(move |ids: Vec<Uuid>| {
      transfer_source_ids.set(ids);
      transfer_copy_mode.set(true);
      transfer_modal_open.set(true);
    }),
    on_batch_trash: {
      let v = vault.clone();
      let reload = reload_workspace_tree.clone();
      let cs = cloud_session.clone();
      Rc::new(move |ids: Vec<Uuid>| {
        let unique_ids = cloud_sync::dedup_view_ids(ids);
        if unique_ids.is_empty() {
          return;
        }
        let orig = active_origin.get_untracked();
        let cur_ws = active_workspace_id.get_untracked();
        for &id in &unique_ids {
          if let Err(err) = v.trash_view_subtree(&orig, id) {
            cs.bridge.set_status_flash(format!("移入回收站失败：{err}"));
          }
        }
        reload(true);
        cs.spawn_cloud_op("云端批量移入回收站", move |c| {
          let ids = unique_ids.clone();
          async move { c.batch_trash_views(cur_ws, &ids).await }
        });
      })
    },
    on_reorder_views: on_reorder_views.clone(),
    sort_order: Some(tree_sort_order),
    on_change_sort: {
      let tree_s = tree.clone();
      let vault_s = vault.clone();
      Rc::new(move |next: mica_client::TreeSortOrder| {
        tree_s.borrow_mut().set_sort_order(next);
        tree_sort_order.set(next);
        let _ = vault_s.set_tree_sort_order(next);
        tree_rev.set(tree_rev.get_untracked() + 1);
      })
    },
    on_toggle_sidebar: (!allow_local)
      .then(|| Rc::new(move || sidebar_open.set(!sidebar_open.get_untracked())) as Rc<dyn Fn()>),
  });

  // Editor header props (1:1 with PropertyPanel + BacklinksPanel + PageWidthFrame + VersionHistory + Share + Inline AI)
  let prop_panel_slot: Rc<dyn Fn() -> AnyElement> = {
    let br_fm = bridge.clone();
    let fm_sig = bridge.front_matter_signal();
    let open_s = on_open_search_with.clone();
    Rc::new(move || {
      let br_c = br_fm.clone();
      let open_c = open_s.clone();
      property_panel::property_panel_view(
        show_properties,
        fm_sig,
        dark_mode,
        Rc::new(move |yaml: String| br_c.set_front_matter(&yaml)),
        Rc::new(move |tag: String| open_c(Some(format!("#{tag}")), false)),
      )
      .into_element()
    })
  };

  let backlinks_slot: Rc<dyn Fn() -> AnyElement> = {
    let sel = on_select_doc.clone();
    let tree_ref = tree.clone();
    Rc::new(move || {
      let sel_c = sel.clone();
      let t_c = tree_ref.clone();
      right_sidebar::backlinks_below_editor_view(
        backlinks_sig,
        dark_mode,
        Rc::new(move |doc_id: Uuid| {
          let title = t_c
            .borrow()
            .all_live_rows()
            .into_iter()
            .find(|r| !r.is_folder && r.object_id == doc_id)
            .map(|r| r.name)
            .unwrap_or_else(|| "新页面".to_string());
          sel_c(doc_id, title);
        }),
      )
      .into_element()
    })
  };
  {
    let sel = on_select_doc.clone();
    let tree_ref = tree.clone();
    provide_context(OpenMicaPageCallback(Rc::new(move |link_id: Uuid| {
      let target = tree_ref
        .borrow()
        .resolve_page_link(active_workspace_id.get_untracked(), link_id)
        .map(|v| (v.object_id, v.name.clone()));
      if let Some((doc_id, title)) = target {
        sel(doc_id, title);
      } else {
        toast_host.show("当前工作区中找不到链接的页面");
      }
    })));
  }

  let image_ctx = image_blocks::ImageContext::new(
    is_cloud_signed_in,
    server_url,
    active_workspace_id,
    active_doc,
    cloud_connector.clone(),
    rehost_images_sig,
  );

  let editor_header = Rc::new(EditorHeaderProps {
    on_export_word: word_export::action(
      app_owner,
      bridge.clone(),
      cloud_connector.clone(),
      active_origin,
      active_workspace_id,
      active_doc,
      active_title,
    ),
    workspace_name,
    folder_name: active_folder_name,
    ancestor_folders: active_ancestor_folders,
    on_open_folder: Rc::new(move |fid: Option<Uuid>| {
      overview_folder.set(fid);
      active_mode.set(MODE_FOLDER);
    }),
    page_title: active_title,
    page_link_view_id,
    is_favorite: active_is_favorite,
    right_panel_open,
    show_sidebar_toggle: (!allow_local)
      .then(|| computed(move || is_narrow.get() || !sidebar_open.get())),
    on_toggle_sidebar: (!allow_local)
      .then(|| Rc::new(move || sidebar_open.set(!sidebar_open.get_untracked())) as Rc<dyn Fn()>),
    on_toggle_right_panel: (!allow_local).then(|| {
      Rc::new(move || right_panel_open.set(!right_panel_open.get_untracked())) as Rc<dyn Fn()>
    }),
    is_cloud_signed_in,
    sync_phase: doc_sync_phase,
    sync_badge: doc_sync_badge,
    presence_users: doc_presence_users,
    show_format_bar,
    show_page_title,
    show_properties,
    comments_visible: right_panel_open,
    page_width: page_width_sig,
    ai_enabled,
    on_toggle_full_width: {
      let remember = last_non_full_page_width.clone();
      Rc::new(move || {
        if page_width::is_full_width(page_width_px_sig.get_untracked() as f32) {
          page_width_px_sig.set(remember.get());
        } else {
          page_width_px_sig.set(settings_view::PAGE_WIDTH_FULL);
        }
      })
    },
    on_rename_title: on_rename_active,
    on_title_focus_change: Some(on_title_focus_change),
    on_toggle_favorite,
    on_trash_page: on_trash_active,
    on_export_markdown: on_export_markdown.clone(),
    on_export_html: on_export_html.clone(),
    on_save_snapshot: on_save_snapshot.clone(),
    on_share: {
      let cc = cloud_connector.clone();
      let e2_share = e2ee_state_for_share.clone();
      let share_fetch_gen = signal(0u64);
      Rc::new(move || {
        share_error.set(None);
        share_busy.set(false);
        share_enabled.set(false);
        share_token.set(None);
        share_modal_open.set(true);
        if e2_share.is_workspace_encrypted(active_workspace_id.get_untracked()) {
          share_loading.set(false);
          share_error.set(Some(
            "端到端加密工作区（一期）不支持公开分享，以保护您的数据隐私。".to_string(),
          ));
          return;
        }
        let orig = active_origin.get_untracked();
        if !cloud_sync::is_cloud_origin(&orig) || !is_cloud_signed_in.get_untracked() {
          share_loading.set(false);
          share_error.set(Some(
            "公开分享仅支持云端工作区，请先登录云端账号。".to_string(),
          ));
          return;
        }
        if let Some(doc_id) = active_doc.get_untracked() {
          let ws_id = active_workspace_id.get_untracked();
          let cc_a = cc.clone();
          let epoch = share_fetch_gen.get_untracked().wrapping_add(1);
          share_fetch_gen.set(epoch);
          share_loading.set(true);
          app_owner.run(move || {
            spawn(async move {
              let mut conn = cc_a.borrow().clone();
              let res = cloud_sync::with_auto_refresh(&mut conn, move |c| async move {
                c.get_share(ws_id, doc_id).await
              })
              .await;
              if share_fetch_gen.get_untracked() != epoch {
                return;
              }
              share_loading.set(false);
              if active_origin.get_untracked() != orig || active_doc.get_untracked() != Some(doc_id)
              {
                return;
              }
              match res {
                Ok((st, _)) => {
                  share_enabled.set(st.shared);
                  share_token.set(st.token);
                  share_error.set(None);
                }
                Err(e) => share_error.set(Some(e)),
              }
            });
          });
        }
      })
    },
    on_toggle_comments: Rc::new(move || {
      right_panel_tab.set(ToolsTab::Comments);
      right_panel_open.set(!right_panel_open.get_untracked());
    }),
    on_add_comment: {
      let ctl = comments_ctl.clone();
      Rc::new(move || ctl.begin_add())
    },
    on_toggle_properties: Rc::new(move || {
      show_properties.set(!show_properties.get_untracked());
    }),
    on_export_zip: {
      let exp = export_folder_zip.clone();
      Rc::new(move || {
        if let Some(doc_id) = active_doc.get_untracked() {
          exp(doc_id, ArchiveExportFormat::MarkdownZip);
        }
      })
    },
    on_export_pdf: {
      let exp_html = on_export_html.clone();
      let br = bridge.clone();
      Rc::new(move || {
        exp_html();
        br.set_status_flash("已导出可打印 HTML/PDF 版本");
      })
    },
    on_import_markdown_picker: {
      let imp = on_import_files_picker.clone();
      Rc::new(move || imp(Some(active_folder_id.get_untracked())))
    },
    on_open_version_history: on_open_version_history.clone(),
    on_inline_ai: Rc::new(move |selection_text: String| {
      inline_ai_context.set(selection_text.clone());
      inline_ai_prompt.set(String::new());
      inline_ai_allow_replace.set(!selection_text.is_empty());
      inline_ai_output.set(String::new());
      inline_ai_phase.set(InlineAiPhase::Idle);
      inline_ai_error.set(None);
      inline_ai_open.set(true);
    }),
    on_insert_image: {
      let br = bridge.clone();
      let ctx = image_ctx.clone();
      Rc::new(move || {
        let br_c = br.clone();
        let ctx_c = ctx.clone();
        app_owner.run(move || {
          image_blocks::pick_and_insert_image(br_c, ctx_c);
        });
      })
    },
    image_ctx: image_ctx.clone(),
    property_panel_slot: Some(prop_panel_slot),
    backlinks_panel_slot: Some(backlinks_slot),
  });

  // Right sidebar props + extras
  let right_props = Rc::new(RightSidebarProps {
    dark_mode,
    page_title: active_title,
    active_doc,
    outline_items: bridge.outline_signal(),
    word_count_text: bridge.word_count_signal(),
    block_count: bridge.block_count_signal(),
    snapshot_count,
    snapshots: snapshots_sig,
    tree: tree.clone(),
    docs: docs_store.clone(),
    tree_rev,
    on_jump_pos: {
      let br = bridge.clone();
      Rc::new(move |pos: usize| {
        active_mode.set(MODE_DOC);
        br.focus_pos(pos);
      })
    },
    on_open_doc: on_select_doc.clone(),
    on_save_snapshot: on_save_snapshot.clone(),
    on_restore_snapshot,
    on_close: Rc::new(move || right_panel_open.set(false)),
  });
  let right_extras = Rc::new(RightSidebarExtras {
    width: right_panel_width,
    active_tab: right_panel_tab,
    on_open_version_history: Some(on_open_version_history.clone()),
    comments: comments_ctl.threads,
    on_focus_thread: Some({
      let ctl = comments_ctl.clone();
      Rc::new(move |tid: String| ctl.focus(&tid))
    }),
    on_reply_comment: Some({
      let ctl = comments_ctl.clone();
      Rc::new(move |tid: String, body: String| ctl.reply(tid, body))
    }),
    on_set_comment_resolved: Some({
      let ctl = comments_ctl.clone();
      Rc::new(move |tid: String, resolved: bool| ctl.set_resolved(tid, resolved))
    }),
    on_delete_comment: Some({
      let ctl = comments_ctl.clone();
      Rc::new(move |tid: String| ctl.delete(tid))
    }),
  });

  // Cloud auth handlers shared between Settings and World Switcher
  let do_cloud_login: Rc<dyn Fn(String, String, String)> = {
    let cs = cloud_session.clone();
    Rc::new(move |url: String, email: String, password: String| {
      let cs_run = cs.clone();
      app_owner.run(move || cs_run.login(url, email, password));
    })
  };

  let do_cloud_logout: Rc<dyn Fn()> = {
    let cs = cloud_session.clone();
    Rc::new(move || {
      settings_modal_open.set(false);
      account_menu_open.set(false);
      let cs_run = cs.clone();
      app_owner.run(move || cs_run.logout_to_local());
    })
  };

  // Settings 1120×840 & Usage Stats Props (delegated to `settings_cloud_ops`)
  let settings_cloud_ops::SettingsCloudBundle {
    settings_props,
    on_open_usage_stats,
  } = settings_cloud_ops::build_settings_cloud_bundle(settings_cloud_ops::SettingsCloudOpsCtx {
    app_owner,
    allow_local,
    vault: vault.clone(),
    cloud_connector: cloud_connector.clone(),
    cloud_session: cloud_session.clone(),
    dark_mode,
    locale_zh,
    page_width_px: page_width_px_sig,
    editor_available_width_px,
    ui_font_scale: ui_font_scale_sig,
    editor_font_px: editor_font_px_sig,
    editor_font_family: editor_font_family_sig,
    show_format_bar,
    show_page_title,
    ai_enabled,
    rehost_images: rehost_images_sig,
    startup_behavior: startup_behavior_sig,
    default_page: default_page_sig,
    active_origin,
    active_folder_id,
    server_url,
    cloud_status,
    export_preview,
    account_email,
    account_name,
    account_avatar_version,
    avatar_cache_bust_rev,
    account_avatar_url,
    is_cloud_signed_in,
    trashed_views: trashed_views_sig,
    live_views: live_views_sig,
    check_gen,
    settings_modal_open,
    account_menu_open,
    about_modal_open,
    on_toggle_theme: on_toggle_theme.clone(),
    on_cloud_login: do_cloud_login.clone(),
    on_cloud_logout: do_cloud_logout.clone(),
    on_export_markdown: on_export_markdown.clone(),
    on_export_html: on_export_html.clone(),
    on_export_bundle: on_export_bundle.clone(),
    export_workspace_zip: export_workspace_zip.clone(),
    on_import_markdown: on_import_markdown.clone(),
    on_import_zip_picker: on_import_zip_picker.clone(),
    on_import_folder_picker: on_import_folder_picker.clone(),
    on_import_files_picker: on_import_files_picker.clone(),
    on_save_snapshot: on_save_snapshot.clone(),
    on_restore_view: on_restore_view.clone(),
    on_purge_view: on_purge_view.clone(),
    on_purge_all_trash: on_purge_all_trash.clone(),
    on_refresh_trash: reload_tree_from_vault.clone(),
  });

  // Desktop auto-updater state + callbacks (Web reports server-managed updates)
  let updater_bundle =
    app_overlays::init_desktop_updater(app_owner, allow_local, modals, bridge.clone());
  let run_check_update = updater_bundle.run_check_update.clone();

  // App Menu, Account Menu, World Switcher, Version History, Share, AI & Workspace Settings states
  let app_menu_cb = AppMenuCallbacks {
    on_new_page: on_new_page.clone(),
    on_new_tab: {
      let open_s = on_open_search_with.clone();
      Rc::new(move || open_s(None, true))
    },
    on_close_tab: {
      let close_t = on_close_tab_at.clone();
      let plugin_tabs = use_context::<extension_views::Views>();
      Rc::new(move || {
        if !extension_views::close_current(plugin_tabs.as_ref()) {
          close_t(active_tab_idx.get_untracked());
        }
      })
    },
    can_close_tab,
    on_open_settings: on_open_settings.clone(),
    sidebar_open,
    on_toggle_sidebar: Rc::new(move || sidebar_open.set(!sidebar_open.get_untracked())),
    right_panel_open,
    on_toggle_right_panel: Rc::new(move || right_panel_open.set(!right_panel_open.get_untracked())),
    can_go_back: signal(false),
    can_go_forward: signal(false),
    on_go_back: on_nav_back.clone(),
    on_go_forward: on_nav_forward.clone(),
    on_open_about: Rc::new(move || about_modal_open.set(true)),
    show_check_update: allow_local,
    on_check_update: {
      let chk = run_check_update.clone();
      Rc::new(move || chk(true))
    },
  };
  {
    let back_sig = app_menu_cb.can_go_back;
    let fwd_sig = app_menu_cb.can_go_forward;
    effect(move || {
      back_sig.set(can_go_back.get());
      fwd_sig.set(can_go_forward.get());
    });
  }

  let world_start_in_auth = signal(false);

  let on_enter_local_world: Rc<dyn Fn()> = {
    let logout = do_cloud_logout.clone();
    Rc::new(move || {
      logout();
      world_start_in_auth.set(false);
      world_switcher_open.set(false);
    })
  };

  let on_enter_signed_in_world: Rc<dyn Fn(String)> = {
    let cs = cloud_session.clone();
    Rc::new(move |origin: String| {
      let cs_run = cs.clone();
      app_owner.run(move || cs_run.enter_origin(origin, true));
    })
  };

  let account_menu_state = AccountMenuState {
    allow_local,
    is_local: signal(allow_local),
    is_signed_in: is_cloud_signed_in,
    show_cloud_signin: signal(true),
    display_name: account_name,
    email: account_email,
    avatar_url: account_avatar_url,
    active_origin: world_active_origin,
    signed_in_origins: signed_in_origins_sig,
    app_version: APP_VERSION,
    update_status,
    on_open_settings: on_open_settings.clone(),
    on_open_usage_stats: Some(on_open_usage_stats.clone()),
    on_enter_local: on_enter_local_world.clone(),
    on_enter_signed_in: on_enter_signed_in_world.clone(),
    on_switch_world: Rc::new(move || {
      account_menu_open.set(false);
      world_error.set(String::new());
      world_info.set(String::new());
      world_start_in_auth.set(false);
      world_switcher_open.set(true);
    }),
    on_check_update: {
      let chk = run_check_update.clone();
      Rc::new(move || chk(true))
    },
    on_sign_out: do_cloud_logout.clone(),
    on_sign_in: Rc::new(move || {
      account_menu_open.set(false);
      world_start_in_auth.set(true);
      world_switcher_open.set(true);
    }),
  };
  {
    let is_loc = account_menu_state.is_local;
    effect(move || {
      is_loc.set(allow_local && !is_cloud_signed_in.get());
    });
  }

  let on_probe_server: Rc<dyn Fn(String)> = Rc::new(move |origin: String| {
    let epoch = probe_gen.get_untracked().wrapping_add(1);
    probe_gen.set(epoch);
    world_health_status.set("checking".to_string());
    let origin_req = origin.clone();
    app_owner.run(move || {
      spawn(async move {
        let conn = CloudConnector::new(CloudConfig {
          server_url: origin_req,
          access_token: None,
          email: None,
        });
        let ok = conn.check_health().await.is_ok();
        if probe_gen.get_untracked() != epoch {
          return;
        }
        world_health_status.set(if ok { "reachable" } else { "unreachable" }.to_string());
      });
    });
  });
  {
    let probe = on_probe_server.clone();
    effect(move || {
      if world_switcher_open.get() {
        let sel = selected_cloud_origin.get_untracked();
        let origin = if !sel.trim().is_empty() {
          sel
        } else {
          known_servers_sig
            .get_untracked()
            .first()
            .cloned()
            .unwrap_or_default()
        };
        if !origin.trim().is_empty() {
          probe(origin);
        }
      }
    });
  }

  let world_state = WorldSwitcherState {
    open: world_switcher_open,
    can_close: world_can_close,
    allow_local,
    initial_auth_view: world_start_in_auth,
    dark_mode,
    app_version: APP_VERSION,
    active_origin: world_active_origin,
    servers: known_servers_sig,
    signed_in_origins: signed_in_origins_sig,
    selected_cloud_origin,
    health_status: world_health_status,
    busy: world_busy,
    error_msg: world_error,
    info_msg: world_info,
    on_close: Rc::new(move || {
      world_start_in_auth.set(false);
      world_switcher_open.set(false);
    }),
    on_enter_local: on_enter_local_world,
    on_select_server: Rc::new(move |origin: String| {
      selected_cloud_origin.set(origin.clone());
      server_url.set(origin);
    }),
    on_probe_server: on_probe_server.clone(),
    on_add_server: {
      let v = vault.clone();
      Rc::new(move |url: String| {
        let mut list = known_servers_sig.get_untracked();
        if list.iter().any(|s| s == &url) {
          return Err("这台服务器已经在列表里了".to_string());
        }
        list.push(url);
        let _ = v.set_known_servers(&list);
        known_servers_sig.set(list);
        Ok(())
      })
    },
    on_remove_server: {
      let v = vault.clone();
      Rc::new(move |url: String| {
        let mut list = known_servers_sig.get_untracked();
        list.retain(|s| s != &url);
        let _ = v.set_known_servers(&list);
        let _ = v.clear_server_credential(&url);
        known_servers_sig.set(list);
        let mut creds = signed_in_origins_sig.get_untracked();
        creds.retain(|(o, _)| o != &url);
        signed_in_origins_sig.set(creds);
      })
    },
    on_enter_signed_in: on_enter_signed_in_world,
    on_login: do_cloud_login,
    on_register: {
      let cs = cloud_session.clone();
      Rc::new(
        move |url: String, email: String, display_name: String, password: String| {
          let cs_run = cs.clone();
          app_owner.run(move || cs_run.register(url, email, display_name, password));
        },
      )
    },
    on_forgot_password: Rc::new(move |url: String, email: String| {
      let epoch = auth_gen.get_untracked().wrapping_add(1);
      auth_gen.set(epoch);
      world_busy.set(true);
      world_error.set(String::new());
      world_info.set(String::new());
      app_owner.run(move || {
        spawn(async move {
          let conn = CloudConnector::new(CloudConfig {
            server_url: url,
            access_token: None,
            email: None,
          });
          let outcome = conn.forgot_password(&email).await;
          if auth_gen.get_untracked() != epoch {
            return;
          }
          match outcome {
            Ok(()) => world_info.set("重置密码邮件已发送，请检查收件箱。".to_string()),
            Err(e) => world_error.set(e),
          }
          world_busy.set(false);
        });
      });
    }),
  };

  let version_history_state = VersionHistoryState {
    open: version_modal_open,
    items: version_items_sig,
    selected_id: version_selected_id,
    current_md: version_current_md,
    prev_md: version_prev_md,
    loading: signal(false),
    preview_loading: signal(false),
    error: signal(None),
    on_select: load_version_diff_preview,
    on_create_checkpoint: {
      let v = vault.clone();
      let ref_snaps = refresh_snapshots.clone();
      let br = bridge.clone();
      Rc::new(move |name: String| {
        br.flush_pending_persist();
        if let Some(doc_id) = active_doc.get_untracked() {
          let orig = active_origin.get_untracked();
          let label = if name.trim().is_empty() {
            "检查点"
          } else {
            name.trim()
          };
          if v
            .create_version_snapshot(&orig, doc_id, Some(label))
            .is_ok()
          {
            ref_snaps(doc_id);
            br.set_status_flash("已保存检查点");
          }
        }
      })
    },
    on_restore: on_restore_version_by_id,
    on_close: Rc::new(move || version_modal_open.set(false)),
  };

  let share_state = build_share_dialog_state(ShareModalCtx {
    app_owner,
    cloud_connector: cloud_connector.clone(),
    active_origin,
    active_workspace_id,
    active_doc,
    is_cloud_signed_in,
    server_url,
    open: share_modal_open,
    loading: share_loading,
    busy: share_busy,
    shared: share_enabled,
    token: share_token,
    error: share_error,
  });

  let (global_ai_state, inline_ai_state) = build_ai_dialog_states(AiDialogsCtx {
    app_owner,
    cloud_connector: cloud_connector.clone(),
    bridge: bridge.clone(),
    create_page_with_content: create_page_with_content.clone(),
    global_ai_open,
    global_ai_prompt,
    global_ai_target,
    global_ai_output,
    global_ai_streaming,
    global_ai_done,
    global_ai_error,
    inline_ai_open,
    inline_ai_prompt,
    inline_ai_context,
    inline_ai_allow_replace,
    inline_ai_output,
    inline_ai_phase,
    inline_ai_error,
  });

  let ws_settings_id_sig = signal(ws_id.to_string());
  let ws_settings_gen = signal(0u64);
  let ws_storage_usage = signal(None);
  let ws_members = signal(Vec::new());
  let ws_pending_invitations = signal(Vec::new());
  let ws_invite_status: Signal<Option<(String, bool)>> = signal(None);
  {
    let cs = cloud_session.clone();
    effect(move || {
      let cur = active_workspace_id.get();
      ws_settings_id_sig.set(cur.to_string());
      if workspace_settings_open.get() {
        ws_invite_status.set(None);
        cs.load_workspace_settings(
          ws_settings_gen,
          ws_storage_usage,
          ws_members,
          ws_pending_invitations,
        );
      }
    });
  }
  let e2ee_callbacks = e2ee_views::build_e2ee_app_callbacks(
    e2ee_state.clone(),
    app_owner,
    vault.clone(),
    cloud_session.clone(),
    active_origin,
    active_workspace_id,
    workspaces,
    is_cloud_signed_in,
    workspace_settings_open,
    on_switch_workspace.clone(),
    toast_host,
    e2ee_fast_kdf,
  );
  let e2ee_on_unlock_recovery = e2ee_callbacks.on_unlock_recovery.clone();
  let e2ee_on_start_pairing = e2ee_callbacks.on_start_pairing.clone();

  let ws_settings_state = WorkspaceSettingsState {
    open: workspace_settings_open,
    workspace_id: ws_settings_id_sig,
    workspace_name,
    role: signal("owner".to_string()),
    is_cloud: is_cloud_signed_in,
    can_manage: signal(true),
    storage_usage: ws_storage_usage,
    members: ws_members,
    pending_invitations: ws_pending_invitations,
    invite_status: ws_invite_status,
    on_rename: {
      let v = vault.clone();
      let cs = cloud_session.clone();
      Rc::new(move |next_name: String| {
        let cur_ws = active_workspace_id.get_untracked();
        let orig = active_origin.get_untracked();
        let _ = v.save_workspace_name(&orig, cur_ws, &next_name);
        let name_req = next_name.clone();
        cs.spawn_cloud_op("云端重命名工作区", move |c| {
          let name_req = name_req.clone();
          async move { c.update_workspace(cur_ws, &name_req).await }
        });
        workspace_name.set(next_name.clone());
        let mut all = workspaces.get_untracked();
        for w in &mut all {
          if w.id == cur_ws {
            w.name = next_name.clone();
          }
        }
        workspaces.set(all);
      })
    },
    on_invite: {
      let cs = cloud_session.clone();
      Rc::new(move |email: String, role: String| {
        let cur_ws = active_workspace_id.get_untracked();
        let orig = active_origin.get_untracked();
        if !cloud_sync::is_cloud_origin(&orig) || !is_cloud_signed_in.get_untracked() {
          return;
        }
        let mut conn = cs.cloud_connector.borrow().clone();
        let cs_done = cs.clone();
        app_owner.run(move || {
          spawn(async move {
            let res = cloud_sync::with_auto_refresh(&mut conn, move |c| {
              let (email, role) = (email.clone(), role.clone());
              async move { c.invite_member(cur_ws, &email, &role).await }
            })
            .await;
            if active_origin.get_untracked() != orig
              || active_workspace_id.get_untracked() != cur_ws
            {
              return;
            }
            match res {
              Ok(_) => {
                ws_invite_status.set(Some(("邀请已发送".to_string(), false)));
                cs_done.load_workspace_settings(
                  ws_settings_gen,
                  ws_storage_usage,
                  ws_members,
                  ws_pending_invitations,
                );
              }
              Err(e) => ws_invite_status.set(Some((format!("邀请失败：{e}"), true))),
            }
          });
        });
      })
    },
    on_revoke_invitation: {
      let cs = cloud_session.clone();
      Rc::new(move |inv_id: String| {
        let cur_ws = active_workspace_id.get_untracked();
        let inv_req = inv_id.clone();
        cs.spawn_cloud_op("撤回邀请", move |c| {
          let inv_req = inv_req.clone();
          async move { c.revoke_invitation(cur_ws, &inv_req).await }
        });
        ws_pending_invitations.update(|list| list.retain(|i| i.id != inv_id));
      })
    },
    on_change_member_role: {
      let cs = cloud_session.clone();
      Rc::new(move |uid: String, role: String| {
        let cur_ws = active_workspace_id.get_untracked();
        let (uid_req, role_req) = (uid.clone(), role.clone());
        cs.spawn_cloud_op("修改成员角色", move |c| {
          let (uid_req, role_req) = (uid_req.clone(), role_req.clone());
          async move { c.update_member_role(cur_ws, &uid_req, &role_req).await }
        });
        ws_members.update(|list| {
          for m in list.iter_mut() {
            if m.user_id == uid {
              m.role = role.clone();
            }
          }
        });
      })
    },
    on_remove_member: {
      let cs = cloud_session.clone();
      Rc::new(move |uid: String| {
        let cur_ws = active_workspace_id.get_untracked();
        let uid_req = uid.clone();
        cs.spawn_cloud_op("移除成员", move |c| {
          let uid_req = uid_req.clone();
          async move { c.remove_member(cur_ws, &uid_req).await }
        });
        ws_members.update(|list| list.retain(|m| m.user_id != uid));
      })
    },
    on_delete_workspace: {
      let v = vault.clone();
      let sw = on_switch_workspace.clone();
      let cs = cloud_session.clone();
      Rc::new(move || {
        let cur = active_workspace_id.get_untracked();
        let mut all = workspaces.get_untracked();
        if all.len() <= 1 {
          return;
        }
        let orig = active_origin.get_untracked();
        let _ = v.delete_workspace(&orig, cur);
        cs.spawn_cloud_op("云端删除工作区", move |c| async move {
          c.delete_workspace(cur).await
        });
        all.retain(|w| w.id != cur);
        let next = all[0].clone();
        workspaces.set(all);
        workspace_settings_open.set(false);
        sw(next);
      })
    },
    on_close: Rc::new(move || workspace_settings_open.set(false)),
    e2ee_hooks: Some(e2ee_callbacks.settings_hooks.clone()),
  };

  // Workspace switcher 320px popover items & callbacks
  let ws_switcher_items: Signal<Vec<WorkspaceSwitcherItem>> = signal(Vec::new());
  {
    let tree_ref = tree.clone();
    let e2_sw = e2ee_state_for_switcher.clone();
    effect(move || {
      let _rev = tree_rev.get();
      let _e2_rev = e2_sw.unlock_rev.get();
      let list = workspaces.get();
      let cur_id = active_workspace_id.get();
      let cur_pages = tree_ref.borrow().count_live_pages();
      ws_switcher_items.set(
        list
          .into_iter()
          .map(|w| {
            let is_encrypted = e2_sw.is_workspace_encrypted(w.id);
            let is_locked = e2_sw.is_workspace_locked(&w.origin, w.id);
            WorkspaceSwitcherItem {
              id: w.id,
              name: w.name,
              is_local: !cloud_sync::is_cloud_origin(&w.origin),
              page_count: if w.id == cur_id {
                cur_pages
              } else {
                w.page_count.unwrap_or(0)
              },
              is_encrypted,
              is_locked,
            }
          })
          .collect(),
      );
    });
  }
  let ws_switcher_cb = build_ws_switcher_callbacks(WsSwitcherCtx {
    vault: vault.clone(),
    cloud_session: Rc::new(cloud_session.clone()),
    workspaces,
    active_origin,
    active_workspace_id,
    workspace_name,
    workspace_menu_open,
    is_cloud_signed_in,
    on_switch_workspace: on_switch_workspace.clone(),
    on_open_create_e2ee: {
      let e2 = e2ee_state_for_open_wizard.clone();
      Rc::new(move |name: String| e2.open_create_wizard_with_name(name))
    },
    export_workspace_zip: export_workspace_zip.clone(),
    on_import_files_picker: on_import_files_picker.clone(),
    on_import_folder_picker: on_import_folder_picker.clone(),
    on_import_zip_picker: on_import_zip_picker.clone(),
  });

  // Clones for UI tree
  let sel_for_tabs = on_select_doc.clone();
  let close_tab_ui = on_close_tab_at.clone();
  let (narrow_tab_count, narrow_tab_entries) =
    app_overlays::bind_narrow_tab_signals(open_tabs, active_tab_idx);

  cloud_session.restore_startup_session();

  let zoom_wheel = zoom_ctrl.clone();
  let inline_rename_up = sidebar_inline_rename_ctl.clone();
  let root = view()
    .flex_1()
    .relative()
    .bg(move || palette(dark_mode.get()).surface_base)
    .on_mouse_up(move |_: &nsh_core::MouseEvent| {
      if inline_rename_up.hit_inside.replace(false) {
        return;
      }
      inline_rename_up.request_commit();
    })
    .on_wheel(move |ev: &nsh_core::WheelEvent| {
      if embedded_board_edit.get_untracked().is_some() {
        return;
      }
      zoom_wheel.handle_wheel(ev);
    })
    .on_pinch_start(|_: &GestureEvent| {})
    .on_layout(move |b: &Bounds<Points>| {
      let w = b.size.width.0;
      #[cfg(not(target_arch = "wasm32"))]
      if w > 0.0 && b.size.height.0 > 0.0 {
        record_startup_probe_once();
      }
      if w > 0.0 && (viewport_width.get_untracked() - w).abs() > 2.0 {
        spawn(async move {
          if (viewport_width.get_untracked() - w).abs() > 2.0 {
            viewport_width.set(w);
          }
        });
      }
    })
    .child(when(move || allow_local, {
      let on_nav_back = on_nav_back.clone();
      let on_nav_forward = on_nav_forward.clone();
      let sel_for_tabs = sel_for_tabs.clone();
      let close_tab_ui = close_tab_ui.clone();
      move || {
        app_chrome::render_top_bar(TopBarProps {
          dark_mode,
          is_narrow,
          sidebar_open,
          sidebar_width,
          right_panel_open,
          app_menu_open,
          workspace_menu_open,
          account_menu_open,
          new_tab_menu_open,
          active_title,
          narrow_tab_count,
          narrow_tabs_open,
          open_tabs,
          active_tab_idx,
          active_mode,
          can_go_back,
          can_go_forward,
          on_nav_back: on_nav_back.clone(),
          on_nav_forward: on_nav_forward.clone(),
          on_select_tab: sel_for_tabs.clone(),
          on_close_tab: close_tab_ui.clone(),
        })
      }
    }))
    .child(
      // 2. Main workspace body: Resizable Left Sidebar + Editor/Board + Resizable Right Sidebar
      //    On narrow viewports (< 768px), sidebars float as overlay drawers so the editor keeps full width.
      view()
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .flex_row()
        .child(when(move || !is_narrow.get() && sidebar_open.get(), {
          let t = tree.clone();
          let cb = sidebar_cb.clone();
          move || {
            sidebar::sidebar_view(
              t.clone(),
              tree_rev,
              active_doc,
              focused_nav_id,
              root_focused,
              favorite_pages,
              sidebar_width,
              workspace_name,
              account_name,
              dark_mode,
              cb.clone(),
            )
          }
        }))
        .child(
          view()
            .flex_1()
            .flex_col()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .h_full()
            .overflow_hidden()
            .bg(move || palette(dark_mode.get()).surface_base)
            .child(when(
              move || {
                cloud_sync::is_cloud_origin(&active_origin.get()) && !is_cloud_signed_in.get()
              },
              move || {
                app_chrome::render_cloud_relogin_banner(
                  dark_mode,
                  Rc::new(move || {
                    let srv = server_url.get_untracked();
                    if cloud_sync::is_cloud_origin(&srv) {
                      selected_cloud_origin.set(srv);
                    }
                    world_start_in_auth.set(true);
                    world_switcher_open.set(true);
                  }),
                )
              },
            ))
            .child(
              view()
                .flex_1()
                .relative()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .w_full()
                .overflow_hidden()
                .child(extension_views::body(dark_mode))
                .child(when(
                  move || {
                    !allow_local
                      && (is_narrow.get() || !sidebar_open.get())
                      && (active_mode.get() != MODE_DOC || active_doc.get().is_none())
                  },
                  move || {
                    view()
                      .absolute()
                      .top(px(8.0))
                      .left(px(10.0))
                      .z_index(12)
                      .child(tooltip::with_tooltip(
                        nsh_base::button()
                          .test_id("toggle-sidebar-btn")
                          .accessibility_label("展开侧边栏")
                          .w(px(30.0))
                          .h(px(30.0))
                          .items_center()
                          .justify_center()
                          .rounded(px(6.0))
                          .bg(move || palette(dark_mode.get()).surface_overlay)
                          .border_1()
                          .border_color(move || palette(dark_mode.get()).border_subtle)
                          .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                          .on_press(move || {
                            tooltip::hide_tooltip();
                            sidebar_open.set(!sidebar_open.get_untracked());
                          })
                          .child(dynamic(move || {
                            mica_icons::sidebar_toggle(palette(dark_mode.get()).text_muted_hex)
                          })),
                        "展开侧边栏",
                      ))
                  },
                ))
                .child(when(
                  {
                    let e2 = e2ee_state_for_gate.clone();
                    move || e2.is_workspace_locked(&active_origin.get(), active_workspace_id.get())
                  },
                  {
                    let e2 = e2ee_state_for_gate.clone();
                    let on_unlock = e2ee_on_unlock_recovery.clone();
                    let on_pair = e2ee_on_start_pairing.clone();
                    move || {
                      let ws_id = active_workspace_id.get_untracked();
                      view().absolute().inset_0().z_index(12).child(
                        e2ee_views::e2ee_locked_gate_pane(
                          e2.clone(),
                          ws_id,
                          dark_mode,
                          on_unlock.clone(),
                          on_pair.clone(),
                        ),
                      )
                    }
                  },
                ))
                .child(when(
                  move || active_mode.get() == MODE_DOC && active_doc.get().is_some(),
                  {
                    let br = bridge.clone();
                    let hdr = editor_header.clone();
                    move || editor_view::editor_view(br.clone(), hdr.clone(), dark_mode)
                  },
                ))
                .child(when(
                  move || {
                    active_mode.get() == MODE_DOC
                      && active_doc.get().is_none()
                      && !doc_loading.get()
                      && doc_load_error.get().is_none()
                  },
                  {
                    let (np, os, sel, tree_o) = (
                      on_new_page.clone(),
                      on_open_search.clone(),
                      on_select_doc.clone(),
                      tree.clone(),
                    );
                    move || {
                      let (sel, tree_o) = (sel.clone(), tree_o.clone());
                      view().absolute().inset_0().z_index(5).child(
                        workspace_views::home_screen_view(
                          home_recents,
                          dark_mode,
                          np.clone(),
                          os.clone(),
                          Rc::new(move |doc_id: Uuid| {
                            let title = tree_o
                              .borrow()
                              .all_live_rows()
                              .into_iter()
                              .find(|r| r.object_id == doc_id)
                              .map(|r| r.name)
                              .unwrap_or_default();
                            sel(doc_id, title);
                          }),
                        ),
                      )
                    }
                  },
                ))
                .child(when(
                  move || active_mode.get() == MODE_DOC && doc_loading.get(),
                  move || app_chrome::render_doc_loading_skeleton(active_title, dark_mode),
                ))
                .child(when(
                  move || {
                    active_mode.get() == MODE_DOC
                      && !doc_loading.get()
                      && doc_load_error.get().is_some()
                  },
                  {
                    let retry_open = open_doc_internal.clone();
                    let retry_cs = cloud_session.clone();
                    move || {
                      let retry_open = retry_open.clone();
                      let retry_cs = retry_cs.clone();
                      app_chrome::render_doc_load_error_overlay(
                        active_title,
                        doc_load_error,
                        is_cloud_signed_in,
                        dark_mode,
                        Rc::new(move || {
                          let srv = server_url.get_untracked();
                          if cloud_sync::is_cloud_origin(&srv) {
                            selected_cloud_origin.set(srv);
                          }
                          world_start_in_auth.set(true);
                          world_switcher_open.set(true);
                        }),
                        Rc::new(move || {
                          if let Some(did) = active_doc.get_untracked() {
                            retry_open(did, active_title.get_untracked(), false, false);
                          } else {
                            let origin = active_origin.get_untracked();
                            let ws_id = active_workspace_id.get_untracked();
                            let ws_name = workspace_name.get_untracked();
                            if cloud_sync::is_cloud_origin(&origin) && !ws_id.is_nil() {
                              retry_cs.begin_cloud_workspace_switch(
                                origin.clone(),
                                ws_id,
                                ws_name.clone(),
                              );
                              retry_cs.refresh_workspace(origin, ws_id, ws_name, None);
                            }
                          }
                        }),
                      )
                    }
                  },
                ))
                .child(when(move || active_mode.get() == MODE_FOLDER, {
                  let (sel, np, reorder, ov_sidebar_cb) = (
                    on_select_doc.clone(),
                    on_new_page.clone(),
                    on_reorder_views.clone(),
                    sidebar_cb.clone(),
                  );
                  let tree_f = tree.clone();
                  move || {
                    let (sel, tree_f, reorder_cur, reorder_into, scb) = (
                      sel.clone(),
                      tree_f.clone(),
                      reorder.clone(),
                      reorder.clone(),
                      ov_sidebar_cb.clone(),
                    );
                    let tree_into = tree_f.clone();
                    let on_sort = scb.on_change_sort.clone();
                    workspace_views::overview_pane_view(
                      overview_crumbs,
                      overview_items,
                      tree_sort_order,
                      dark_mode,
                      Rc::new(move |id: Uuid, is_folder: bool| {
                        if is_folder {
                          overview_folder.set(Some(id));
                        } else {
                          let title = tree_f
                            .borrow()
                            .all_live_rows()
                            .into_iter()
                            .find(|r| r.object_id == id)
                            .map(|r| r.name)
                            .unwrap_or_default();
                          active_mode.set(MODE_DOC);
                          sel(id, title);
                        }
                      }),
                      Rc::new(move |f: Option<Uuid>| overview_folder.set(f)),
                      {
                        let np = np.clone();
                        Rc::new(move || {
                          active_mode.set(MODE_DOC);
                          np();
                        })
                      },
                      Rc::new(move |ordered_ids: Vec<Uuid>| {
                        reorder_cur(overview_folder.get_untracked(), ordered_ids);
                      }),
                      Rc::new(move |dragged_id: Uuid, folder_id: Uuid| {
                        let all_rows = tree_into.borrow().all_live_rows();
                        if !folder_card_grid::can_move_into_folder(dragged_id, folder_id, &all_rows)
                        {
                          return;
                        }
                        let existing: Vec<Uuid> = all_rows
                          .iter()
                          .filter(|r| r.parent_view_id == Some(folder_id))
                          .map(|r| r.view_id)
                          .collect();
                        let ordered =
                          tree_dnd::TreeDropPlanner::root_drop_order(&existing, &[dragged_id]);
                        reorder_into(Some(folder_id), ordered);
                      }),
                      on_sort,
                      scb,
                    )
                  }
                })),
            ),
        )
        .child(when(move || !is_narrow.get() && right_panel_open.get(), {
          let rp = right_props.clone();
          let re = right_extras.clone();
          move || right_sidebar::right_sidebar_view_with_extras(rp.clone(), re.clone())
        })),
    )
    // 2b. Narrow-viewport (< 768px) overlay drawers & compact tab dropdown
    .child(when(move || is_narrow.get() && sidebar_open.get(), {
      let t = tree.clone();
      let cb = sidebar_cb.clone();
      move || {
        responsive_shell::mobile_drawer_overlay(
          "mobile-left-drawer",
          false,
          sidebar_open,
          dark_mode,
          sidebar::sidebar_view(
            t.clone(),
            tree_rev,
            active_doc,
            focused_nav_id,
            root_focused,
            favorite_pages,
            sidebar_width,
            workspace_name,
            account_name,
            dark_mode,
            cb.clone(),
          ),
        )
      }
    }))
    .child(when(move || is_narrow.get() && right_panel_open.get(), {
      let rp = right_props.clone();
      let re = right_extras.clone();
      move || {
        responsive_shell::mobile_drawer_overlay(
          "mobile-right-drawer",
          true,
          right_panel_open,
          dark_mode,
          right_sidebar::right_sidebar_view_with_extras(rp.clone(), re.clone()),
        )
      }
    }))
    .child(responsive_shell::narrow_tab_popover_view(
      narrow_tabs_open,
      narrow_tab_entries,
      dark_mode,
      {
        let sel = on_select_doc.clone();
        Rc::new(move |idx: usize, doc_id: Uuid, title: String| {
          active_tab_idx.set(idx);
          sel(doc_id, title);
        })
      },
      on_close_tab_at.clone(),
      on_new_page.clone(),
    ))
    .child({
      let (submit, close) = (comments_ctl.clone(), comments_ctl.clone());
      comment_panel::add_comment_modal(
        comments_ctl.composer_open,
        comments_ctl.composer_quote,
        dark_mode,
        Rc::new(move |body: String| submit.submit(body)),
        Rc::new(move || close.close_composer()),
      )
    });

  app_overlays::mount_app_overlays(
    root,
    AppOverlaysProps {
      app_owner,
      allow_local,
      dark_mode,
      vault,
      tree,
      docs_store,
      bridge,
      cloud_connector,
      cloud_session,
      modals,
      is_cloud_signed_in,
      server_url,
      active_origin,
      active_workspace_id,
      workspace_name,
      workspaces,
      active_doc,
      tree_rev,
      ws_switcher_items,
      ws_switcher_cb,
      app_menu_cb,
      account_menu_state,
      world_state,
      ws_settings_state,
      version_history_state,
      share_state,
      global_ai_state,
      inline_ai_state,
      settings_props,
      updater: updater_bundle,
      tooltip_host,
      toast_host,
      zoom_ctrl,
      reload_tree_from_vault,
      on_new_page,
      on_open_search_with,
      on_select_doc,
      on_open_in_new_tab,
      on_switch_workspace,
      on_rename_view,
      on_set_icon,
      e2ee_state,
      e2ee_fast_kdf,
      on_commit_create_e2ee: e2ee_callbacks.on_commit_create,
      on_approve_e2ee_pairing: e2ee_callbacks.on_approve_pairing,
    },
  )
}
