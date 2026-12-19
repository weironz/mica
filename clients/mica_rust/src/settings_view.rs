//! 1:1 Settings Modal Dialog (`settings_shell.dart` + the settings tabs):
//! - Responsive `1120×840` shell (`max_w(94%)`, `max_h(92%)`)
//! - Full-width top header (`设置` + close `×`) spanning both panes
//! - Left `200px` warm-gray nav rail with 4 groups (`通用` / `账户` / `工作区` / `其他`)
//!   + tabs + pinned bottom `关于` footer behind a `1px` divider
//! - Right scrollable detail pane (`28px` padding, `24px w600` title, `13px` subtitle)
//! - [`SettingsViewProps`] + [`settings_modal_view_with_props`] entrypoint; legacy
//!   [`SettingsCallbacks`] wrap into props via [`SettingsViewProps::from_legacy`].

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use chrono::{DateTime, Utc};
use mica_api_types::View as MicaView;
use nsh_base::{button, input};
use nsh_core::{
  FadingEdge, SubmitBehavior,
  element::{KeyOptions, LinkedSignal, linked_signal, on_key_with},
  geometry::{Bounds, Points, px},
  keymap::When,
  prelude::*,
};
use uuid::Uuid;

use crate::{
  mica_icons,
  mica_theme::palette,
  startup_prefs::{DefaultPageChoice, StartupBehavior},
  transfer,
};

// ── Tab IDs (stable across releases) ─────────────────────────────────────────

pub const TAB_APPEARANCE: u8 = 0;
const TAB_SHORTCUTS: u8 = 1;
const TAB_ACCOUNT: u8 = 2;
const TAB_TOKENS: u8 = 3;
const TAB_DATA: u8 = 4;
const TAB_TRASH: u8 = 5;
const TAB_AI: u8 = 6;
const TAB_DIAGNOSTICS: u8 = 7;
pub const TAB_USAGE_STATS: u8 = 8;
const TAB_EXTENSIONS: u8 = 9;

/// 4 semantic page-width presets (Compact / Standard / Wide / Full) + arbitrary custom px (`560..=1800`).
pub const PAGE_WIDTH_DEFAULT: u32 = crate::page_width::PAGE_WIDTH_STANDARD;
pub const PAGE_WIDTH_FULL: u32 = crate::page_width::PAGE_WIDTH_MAX as u32;
pub const EDITOR_FONT_PX_MIN: u32 = 13;
pub const EDITOR_FONT_PX_DEFAULT: u32 = 16;
pub const EDITOR_FONT_PX_MAX: u32 = 22;

const AI_PRESETS: &[(&str, &str, &str, &str)] = &[
  ("deepseek", "DeepSeek", "openai", "https://api.deepseek.com"),
  (
    "zhipu",
    "智谱 GLM",
    "openai",
    "https://open.bigmodel.cn/api/coding/paas/v4",
  ),
  (
    "kimi",
    "月之暗面 Kimi",
    "openai",
    "https://api.moonshot.cn/v1",
  ),
  ("openai", "OpenAI", "openai", "https://api.openai.com/v1"),
  (
    "anthropic",
    "Anthropic (Claude)",
    "anthropic",
    "https://api.anthropic.com",
  ),
  (
    "custom",
    "Local / Custom",
    "openai",
    "http://localhost:11434/v1",
  ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeChoice {
  System,
  Light,
  Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanguageChoice {
  System,
  Chinese,
  English,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiFontScale {
  Small,
  Standard,
  Large,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorFontFamily {
  Theme,
  System,
  Serif,
  Mono,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorLineHeight {
  Compact,
  Standard,
  Relaxed,
}

impl EditorLineHeight {
  pub fn multiplier(self) -> f32 {
    match self {
      Self::Compact => 1.45,
      Self::Standard => 1.65,
      Self::Relaxed => 1.85,
    }
  }

  pub fn pref_key(self) -> &'static str {
    match self {
      Self::Compact => "compact",
      Self::Standard => "standard",
      Self::Relaxed => "relaxed",
    }
  }

  pub fn from_pref(s: Option<&str>) -> Self {
    match s {
      Some("compact") => Self::Compact,
      Some("relaxed") => Self::Relaxed,
      _ => Self::Standard,
    }
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorParagraphSpacing {
  Compact,
  Standard,
  Relaxed,
}

impl EditorParagraphSpacing {
  pub fn scale(self) -> f32 {
    match self {
      Self::Compact => 0.65,
      Self::Standard => 1.0,
      Self::Relaxed => 1.45,
    }
  }

  pub fn pref_key(self) -> &'static str {
    match self {
      Self::Compact => "compact",
      Self::Standard => "standard",
      Self::Relaxed => "relaxed",
    }
  }

  pub fn from_pref(s: Option<&str>) -> Self {
    match s {
      Some("compact") => Self::Compact,
      Some("relaxed") => Self::Relaxed,
      _ => Self::Standard,
    }
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutlineDockPosition {
  Left,
  Right,
  Off,
}

impl OutlineDockPosition {
  pub fn pref_key(self) -> &'static str {
    match self {
      Self::Left => "left",
      Self::Right => "right",
      Self::Off => "off",
    }
  }

  pub fn from_pref(s: Option<&str>) -> Self {
    match s {
      Some("left") => Self::Left,
      Some("off") => Self::Off,
      _ => Self::Right,
    }
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowCloseBehavior {
  Quit,
  MinimizeToTray,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiTokenItem {
  pub id: String,
  pub name: String,
  pub can_write: bool,
  pub last_used_label: String,
  pub expires_label: String,
  pub expired: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiProviderEntry {
  pub id: String,
  pub protocol: String,
  pub base_url: String,
  pub model: String,
  pub has_key: bool,
  pub key_hint: String,
  pub active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LocalCacheStatsView {
  pub local_only_pages: usize,
  pub local_only_bytes: u64,
  pub mirrored_pages: usize,
  pub mirrored_bytes: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrashRootEntry {
  pub view: MicaView,
  pub original_path: String,
  pub child_folders: usize,
  pub child_pages: usize,
  pub relative_deleted: String,
}

/// Legacy callback bundle preserved 100% compatible with existing `lib.rs`.
pub struct SettingsCallbacks {
  pub dark_mode: Signal<bool>,
  pub locale_zh: Signal<bool>,
  pub server_url: Signal<String>,
  pub cloud_status: Signal<String>,
  pub export_preview: Signal<String>,
  pub account_email: Signal<String>,
  pub is_cloud_signed_in: Signal<bool>,
  pub on_toggle_theme: Rc<dyn Fn()>,
  pub on_toggle_locale: Rc<dyn Fn()>,
  pub on_check_server: Rc<dyn Fn(String)>,
  pub on_cloud_login: Rc<dyn Fn(String, String, String)>,
  pub on_cloud_logout: Rc<dyn Fn()>,
  pub on_sync_now: Rc<dyn Fn()>,
  pub on_export_markdown: Rc<dyn Fn()>,
  pub on_export_html: Rc<dyn Fn()>,
  pub on_export_bundle: Rc<dyn Fn()>,
  pub on_import_markdown: Rc<dyn Fn(String)>,
  pub on_save_snapshot: Rc<dyn Fn()>,
  pub on_close: Rc<dyn Fn()>,
}

pub type SettingsResultCb = Rc<dyn Fn(Result<(), String>)>;
pub type SettingsStringCb = Rc<dyn Fn(Result<String, String>)>;
pub type SettingsModelsCb = Rc<dyn Fn(Result<Vec<String>, String>)>;

#[derive(Clone, Copy)]
struct SettingsCompact(Memo<bool>);

/// Full 1:1 Settings props covering the settings tabs + pinned About footer.
#[allow(clippy::type_complexity)]
pub struct SettingsViewProps {
  pub allow_local: bool,
  pub dark_mode: Signal<bool>,
  pub locale_zh: Signal<bool>,
  pub follow_system_accent: Signal<bool>,
  pub page_width_px: Signal<u32>,
  pub editor_available_width_px: Signal<u32>,
  pub editor_font_px: Signal<u32>,
  pub editor_font_family: Signal<EditorFontFamily>,
  pub editor_line_height: Signal<EditorLineHeight>,
  pub editor_paragraph_spacing: Signal<EditorParagraphSpacing>,
  pub outline_dock: Signal<OutlineDockPosition>,
  pub ui_font_scale: Signal<UiFontScale>,
  pub show_format_bar: Signal<bool>,
  pub show_page_title: Signal<bool>,
  pub show_doc_info: Signal<bool>,
  pub rehost_images: Signal<bool>,
  pub startup_behavior: Signal<StartupBehavior>,
  pub default_page: Signal<DefaultPageChoice>,
  pub close_behavior: Signal<WindowCloseBehavior>,
  pub on_toggle_theme: Rc<dyn Fn()>,
  pub on_toggle_locale: Rc<dyn Fn()>,
  pub on_set_dark_mode: Rc<dyn Fn(bool)>,
  pub on_set_locale_zh: Rc<dyn Fn(bool)>,

  pub server_url: Signal<String>,
  pub cloud_status: Signal<String>,
  pub account_email: Signal<String>,
  pub account_name: Signal<String>,
  pub avatar_url: Signal<Option<String>>,
  pub avatar_busy: Signal<bool>,
  pub is_cloud_signed_in: Signal<bool>,
  pub on_check_server: Rc<dyn Fn(String)>,
  pub on_cloud_login: Rc<dyn Fn(String, String, String)>,
  pub on_cloud_logout: Rc<dyn Fn()>,
  pub on_sync_now: Rc<dyn Fn()>,
  pub on_upload_avatar: Option<Rc<dyn Fn(SettingsResultCb)>>,
  pub on_delete_avatar: Option<Rc<dyn Fn(SettingsResultCb)>>,
  pub on_update_profile: Option<Rc<dyn Fn(String, SettingsResultCb)>>,
  pub on_change_password: Option<Rc<dyn Fn(String, String, SettingsResultCb)>>,
  pub on_delete_account: Option<Rc<dyn Fn(String, SettingsResultCb)>>,

  pub tokens: Signal<Vec<ApiTokenItem>>,
  pub on_create_token: Option<Rc<dyn Fn(String, bool, Option<u32>, SettingsStringCb)>>,
  pub on_revoke_token: Option<Rc<dyn Fn(String, SettingsResultCb)>>,

  pub export_preview: Signal<String>,
  pub cache_stats: Signal<LocalCacheStatsView>,
  pub on_export_markdown: Rc<dyn Fn()>,
  pub on_export_html: Rc<dyn Fn()>,
  pub on_export_bundle: Rc<dyn Fn()>,
  pub on_export_mica_zip: Option<Rc<dyn Fn()>>,
  pub on_export_markdown_zip: Option<Rc<dyn Fn()>>,
  pub on_import_markdown: Rc<dyn Fn(String)>,
  pub on_import_markdown_web: Option<Rc<dyn Fn()>>,
  pub on_import_zip: Option<Rc<dyn Fn(bool)>>,
  pub on_import_folder: Option<Rc<dyn Fn()>>,
  pub on_save_snapshot: Rc<dyn Fn()>,
  pub on_clear_mirror_cache: Option<Rc<dyn Fn() -> Result<String, String>>>,

  pub trashed_views: Signal<Vec<MicaView>>,
  pub live_views: Signal<Vec<MicaView>>,
  pub on_restore_view: Option<Rc<dyn Fn(Uuid)>>,
  pub on_purge_view: Option<Rc<dyn Fn(Uuid)>>,
  pub on_purge_all_trash: Option<Rc<dyn Fn() -> usize>>,
  pub on_refresh_trash: Option<Rc<dyn Fn()>>,

  pub ai_enabled: Signal<bool>,
  pub ai_providers: Signal<Vec<AiProviderEntry>>,
  pub on_save_ai_provider: Option<Rc<dyn Fn(AiProviderEntry, Option<String>, SettingsResultCb)>>,
  pub on_delete_ai_provider: Option<Rc<dyn Fn(String, SettingsResultCb)>>,
  pub on_fetch_ai_models:
    Option<Rc<dyn Fn(String, String, String, Option<String>, SettingsModelsCb)>>,

  pub diagnostics_enabled: Signal<bool>,
  pub diagnostics_dir: String,
  pub diagnostics_dropped: Option<String>,
  pub on_open_diagnostics_folder: Option<Rc<dyn Fn()>>,
  pub on_open_about: Option<Rc<dyn Fn()>>,
  pub active_tab: Option<Signal<u8>>,
  pub usage_stats: Option<crate::usage_stats_view::UsageStatsProps>,
  pub on_close: Rc<dyn Fn()>,
}

impl SettingsViewProps {
  /// Wrap a legacy [`SettingsCallbacks`] into a full [`SettingsViewProps`].
  pub fn from_legacy(cb: Rc<SettingsCallbacks>) -> Self {
    let dark_mode = cb.dark_mode;
    let locale_zh = cb.locale_zh;
    let on_toggle_theme = cb.on_toggle_theme.clone();
    let on_toggle_locale = cb.on_toggle_locale.clone();
    let default_providers = vec![
      AiProviderEntry {
        id: "deepseek".into(),
        protocol: "openai".into(),
        base_url: "https://api.deepseek.com".into(),
        model: String::new(),
        has_key: false,
        key_hint: String::new(),
        active: true,
      },
      AiProviderEntry {
        id: "openai".into(),
        protocol: "openai".into(),
        base_url: "https://api.openai.com/v1".into(),
        model: String::new(),
        has_key: false,
        key_hint: String::new(),
        active: false,
      },
    ];
    let initial_name = cb.account_email.get_untracked();
    Self {
      allow_local: !crate::web_runtime::is_web(),
      dark_mode,
      locale_zh,
      follow_system_accent: signal(false),
      page_width_px: signal(PAGE_WIDTH_DEFAULT),
      editor_available_width_px: signal(0),
      editor_font_px: signal(EDITOR_FONT_PX_DEFAULT),
      editor_font_family: signal(EditorFontFamily::System),
      editor_line_height: signal(EditorLineHeight::Standard),
      editor_paragraph_spacing: signal(EditorParagraphSpacing::Standard),
      outline_dock: signal(OutlineDockPosition::Right),
      ui_font_scale: signal(UiFontScale::Standard),
      show_format_bar: signal(true),
      show_page_title: signal(true),
      show_doc_info: signal(false),
      rehost_images: signal(true),
      startup_behavior: signal(StartupBehavior::ContinuePrevious),
      default_page: signal(DefaultPageChoice::LastVisited),
      close_behavior: signal(WindowCloseBehavior::Quit),
      on_toggle_theme: on_toggle_theme.clone(),
      on_toggle_locale: on_toggle_locale.clone(),
      on_set_dark_mode: Rc::new(move |want_dark| {
        if dark_mode.get_untracked() != want_dark {
          on_toggle_theme();
        }
      }),
      on_set_locale_zh: Rc::new(move |want_zh| {
        if locale_zh.get_untracked() != want_zh {
          on_toggle_locale();
        }
      }),
      server_url: cb.server_url,
      cloud_status: cb.cloud_status,
      account_email: cb.account_email,
      account_name: signal(initial_name),
      avatar_url: signal(None),
      avatar_busy: signal(false),
      is_cloud_signed_in: cb.is_cloud_signed_in,
      on_check_server: cb.on_check_server.clone(),
      on_cloud_login: cb.on_cloud_login.clone(),
      on_cloud_logout: cb.on_cloud_logout.clone(),
      on_sync_now: cb.on_sync_now.clone(),
      on_upload_avatar: None,
      on_delete_avatar: None,
      on_update_profile: None,
      on_change_password: None,
      on_delete_account: None,
      tokens: signal(Vec::new()),
      on_create_token: None,
      on_revoke_token: None,
      export_preview: cb.export_preview,
      cache_stats: signal(LocalCacheStatsView::default()),
      on_export_markdown: cb.on_export_markdown.clone(),
      on_export_html: cb.on_export_html.clone(),
      on_export_bundle: cb.on_export_bundle.clone(),
      on_export_mica_zip: None,
      on_export_markdown_zip: None,
      on_import_markdown: cb.on_import_markdown.clone(),
      on_import_markdown_web: None,
      on_import_zip: None,
      on_import_folder: None,
      on_save_snapshot: cb.on_save_snapshot.clone(),
      on_clear_mirror_cache: None,
      trashed_views: signal(Vec::new()),
      live_views: signal(Vec::new()),
      on_restore_view: None,
      on_purge_view: None,
      on_purge_all_trash: None,
      on_refresh_trash: None,
      ai_enabled: signal(true),
      ai_providers: signal(default_providers),
      on_save_ai_provider: None,
      on_delete_ai_provider: None,
      on_fetch_ai_models: None,
      diagnostics_enabled: signal(false),
      diagnostics_dir: default_diagnostics_dir(),
      diagnostics_dropped: None,
      on_open_diagnostics_folder: None,
      on_open_about: None,
      active_tab: None,
      usage_stats: None,
      on_close: cb.on_close.clone(),
    }
  }
}

fn default_diagnostics_dir() -> String {
  #[cfg(target_os = "android")]
  {
    crate::android::profile_dir()
      .map(|dir| dir.join("diagnostics").display().to_string())
      .unwrap_or_else(|err| err)
  }
  #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
  {
    dirs_next::data_local_dir()
      .or_else(dirs_next::cache_dir)
      .unwrap_or_else(std::env::temp_dir)
      .join("mica")
      .join("diagnostics")
      .display()
      .to_string()
  }
  #[cfg(target_arch = "wasm32")]
  {
    "browser://mica/diagnostics".to_string()
  }
}

// ── Pure Logic Helpers ───────────────────────────────────────────────────────

pub fn format_page_width_label(width_px: u32) -> String {
  crate::page_width::format_page_width_label(width_px)
}

pub fn format_editor_font_size_label(font_px: u32) -> String {
  match font_px {
    14 => "14 px · 紧凑".to_string(),
    EDITOR_FONT_PX_DEFAULT => format!("{EDITOR_FONT_PX_DEFAULT} px · 标准"),
    18 => "18 px · 大".to_string(),
    other => format!("{other} px"),
  }
}
pub fn is_valid_ai_provider_id(id: &str) -> bool {
  let mut chars = id.chars();
  let Some(first) = chars.next() else {
    return false;
  };
  if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
    return false;
  }
  chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
}

pub fn format_bytes_human(bytes: u64) -> String {
  const KB: f64 = 1024.0;
  const MB: f64 = KB * 1024.0;
  const GB: f64 = MB * 1024.0;
  let b = bytes as f64;
  if b >= GB {
    format!("{:.1} GB", b / GB)
  } else if b >= MB {
    format!("{:.1} MB", b / MB)
  } else if b >= KB {
    format!("{:.1} KB", b / KB)
  } else {
    format!("{bytes} B")
  }
}

pub fn format_relative_time(ts: DateTime<Utc>, now: DateTime<Utc>) -> String {
  let secs = (now - ts).num_seconds().max(0);
  if secs < 60 {
    "刚刚".to_string()
  } else if secs < 3600 {
    format!("{} 分钟前", secs / 60)
  } else if secs < 86_400 {
    format!("{} 小时前", secs / 3600)
  } else {
    format!("{} 天前", secs / 86_400)
  }
}

pub fn build_trash_root_entries(
  deleted: &[MicaView],
  live: &[MicaView],
  now: DateTime<Utc>,
) -> Vec<TrashRootEntry> {
  let deleted_ids: HashSet<Uuid> = deleted.iter().map(|v| v.id).collect();
  let live_by_id: HashMap<Uuid, &MicaView> = live.iter().map(|v| (v.id, v)).collect();
  let mut children_by_parent: HashMap<Uuid, Vec<&MicaView>> = HashMap::new();
  for v in deleted {
    if let Some(pid) = v.parent_view_id
      && deleted_ids.contains(&pid)
    {
      children_by_parent.entry(pid).or_default().push(v);
    }
  }
  let mut roots: Vec<&MicaView> = deleted
    .iter()
    .filter(|v| {
      v.parent_view_id
        .is_none_or(|pid| !deleted_ids.contains(&pid))
    })
    .collect();
  roots.sort_by(|a, b| {
    b.updated_at
      .cmp(&a.updated_at)
      .then_with(|| a.name.cmp(&b.name))
  });

  roots
    .into_iter()
    .map(|root| {
      let (mut child_folders, mut child_pages) = (0usize, 0usize);
      let mut stack = vec![root.id];
      let mut visited = HashSet::from([root.id]);
      while let Some(curr) = stack.pop() {
        if let Some(kids) = children_by_parent.get(&curr) {
          for &kid in kids {
            if visited.insert(kid.id) {
              if kid.object_type == "folder" {
                child_folders += 1;
              } else {
                child_pages += 1;
              }
              stack.push(kid.id);
            }
          }
        }
      }
      let mut path_parts = Vec::new();
      let mut cursor = root.parent_view_id;
      let mut guard = HashSet::new();
      while let Some(pid) = cursor {
        if !guard.insert(pid) {
          break;
        }
        if let Some(pv) = live_by_id.get(&pid) {
          path_parts.push(pv.name.clone());
          cursor = pv.parent_view_id;
        } else {
          break;
        }
      }
      path_parts.reverse();
      TrashRootEntry {
        view: root.clone(),
        original_path: path_parts.join(" / "),
        child_folders,
        child_pages,
        relative_deleted: format_relative_time(root.updated_at, now),
      }
    })
    .collect()
}

fn ai_preset_label(id: &str) -> String {
  AI_PRESETS
    .iter()
    .find(|&&(pid, _, _, _)| pid != "custom" && pid == id)
    .map(|&(_, label, _, _)| label.to_string())
    .unwrap_or_else(|| id.to_string())
}

// ── Public Entrypoints ───────────────────────────────────────────────────────

/// Full 1:1 `1120×840` Settings modal dialog with the settings tabs and pinned About footer.
pub fn settings_modal_view_with_props(props: Rc<SettingsViewProps>) -> impl IntoElement {
  let active_tab = props.active_tab.unwrap_or_else(|| signal(TAB_APPEARANCE));
  crate::extension_themes::watch_settings_tab(active_tab);
  let about_open = signal(false);
  let theme_choice = signal(if props.dark_mode.get_untracked() {
    ThemeChoice::Dark
  } else {
    ThemeChoice::Light
  });
  let lang_choice = signal(if props.locale_zh.get_untracked() {
    LanguageChoice::Chinese
  } else {
    LanguageChoice::English
  });

  // Tab-local signals (linked drafts auto-resync when cloud account state updates)
  let email_draft = linked_signal({
    let account_email = props.account_email;
    move || account_email.get()
  });
  let password_draft = signal(String::new());
  let display_name_draft = linked_signal({
    let account_name = props.account_name;
    move || account_name.get()
  });
  let cur_pass_draft = signal(String::new());
  let new_pass_draft = signal(String::new());
  let account_msg = signal(String::new());
  let account_msg_err = signal(false);
  let delete_confirm_open = signal(false);
  let delete_pass_draft = signal(String::new());

  let token_name_draft = signal(String::new());
  let token_write_draft = signal(false);
  let token_expiry_days: Signal<Option<u32>> = signal(Some(90));
  let token_error = signal(String::new());
  let created_secret: Signal<Option<String>> = signal(None);
  let confirm_revoke_id: Signal<Option<String>> = signal(None);

  let import_path_draft = signal(String::new());
  let cache_msg = signal(String::new());
  let confirm_clear_cache = signal(false);

  let confirm_purge_id: Signal<Option<Uuid>> = signal(None);
  let confirm_empty_trash = signal(false);
  let trash_notice = signal(String::new());

  let initial_ai_id = props
    .ai_providers
    .get_untracked()
    .into_iter()
    .find(|p| p.active)
    .map(|p| p.id)
    .unwrap_or_else(|| "deepseek".into());
  let ai_selected_id = signal(initial_ai_id);
  let ai_adding = signal(false);
  let ai_add_preset = signal("zhipu".to_string());
  let ai_add_custom_name = signal(String::new());
  let ai_add_base_url = signal("https://open.bigmodel.cn/api/coding/paas/v4".to_string());
  let ai_add_err = signal(String::new());
  let ai_api_key_draft = signal(String::new());
  let ai_fetched_models: Signal<Vec<String>> = signal(Vec::new());
  let ai_status_msg = signal(String::new());
  let ai_status_err = signal(false);

  let dm = props.dark_mode;
  let allow_local = props.allow_local;
  if !allow_local && active_tab.get_untracked() == TAB_DIAGNOSTICS {
    active_tab.set(TAB_APPEARANCE);
  }
  let panel_width = signal(1120.0_f32);
  let compact = computed(move || panel_width.get() < 720.0);
  provide_context(SettingsCompact(compact));
  let close_esc = props.on_close.clone();
  on_key_with(
    "escape",
    KeyOptions {
      when: When::Always,
      repeat: false,
      pass_through: true,
      ..KeyOptions::default()
    },
    move |_| {
      if about_open.get_untracked() {
        about_open.set(false);
      } else {
        close_esc();
      }
    },
  );
  let close_bg = props.on_close.clone();
  let close_btn = props.on_close.clone();
  let on_about = props.on_open_about.clone();
  let p_body = props.clone();

  view()
    .test_id("settings-modal-backdrop")
    .absolute()
    .inset_0()
    .z_index(50)
    .items_center()
    .justify_center()
    .bg(move || palette(dm.get()).backdrop)
    .child(
      button()
        .test_id("settings-backdrop-dismiss")
        .accessibility_label("关闭设置弹窗")
        .absolute()
        .inset_0()
        .on_press(move || close_bg()),
    )
    .child(
      // Responsive 1120×840 shell matching Flutter `MicaSettingsShell`
      view()
        .test_id("settings-panel")
        .w(px(1120.0))
        .max_w(relative(0.94))
        .h(px(840.0))
        .max_h(relative(0.92))
        .rounded(px(12.0))
        .border_1()
        .border_color(move || palette(dm.get()).border_normal)
        .bg(move || palette(dm.get()).surface_overlay)
        .overflow_hidden()
        .z_index(51)
        .on_layout(move |bounds: &Bounds<Points>| {
          let w = f32::from(bounds.size.width);
          if w > 1.0 && (w - panel_width.get_untracked()).abs() > 1.0 {
            panel_width.set(w);
          }
        })
        .child(
          // Full-width top header spanning BOTH nav rail and detail pane
          view()
            .w_full()
            .h(px(52.0))
            .px_4()
            .flex_row()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(move || palette(dm.get()).border_subtle)
            .child(
              view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(dynamic(move || {
                  mica_icons::settings_gear(palette(dm.get()).text_muted_hex)
                }))
                .child(
                  text(move || crate::mica_theme::tr("设置", "Settings"))
                    .text_size(move || px((16.0 * crate::mica_theme::ui_scale_factor()).round()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || palette(dm.get()).text_primary),
                ),
            )
            .child(
              button()
                .test_id("settings-close-btn")
                .accessibility_label("关闭设置")
                .w(px(30.0))
                .h(px(30.0))
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .hover(move |s| s.bg(palette(dm.get_untracked()).surface_hover))
                .on_press(move || close_btn())
                .child(dynamic(move || {
                  mica_icons::close_sm(palette(dm.get()).text_faint_hex)
                })),
            ),
        )
        .child(dynamic({
          let p_body = p_body.clone();
          let on_about = on_about.clone();
          move || {
            let is_compact = compact.get();
            let stats_ref = p_body.usage_stats.as_ref().map(|u| u.on_refresh.clone());
            let mut body = view().flex_1().w_full().min_h(px(0.0)).overflow_hidden();
            body = if is_compact {
              body.flex_col()
            } else {
              body.flex_row()
            };
            body = body.child(if is_compact {
              mobile_nav_tabs(
                active_tab,
                about_open,
                dm,
                allow_local,
                on_about.clone(),
                stats_ref,
              )
              .into_element()
            } else {
              left_nav_rail(
                active_tab,
                about_open,
                dm,
                allow_local,
                on_about.clone(),
                stats_ref,
              )
              .into_element()
            });
            let pad = if is_compact { 16.0 } else { 28.0 };
            body.child(
              scroll()
                .test_id("settings-detail-scroll")
                .flex_1()
                .min_w(px(0.0))
                .w_full()
                .h_full()
                .bg(move || palette(dm.get()).surface_base)
                .p(px(pad))
                .child(
                  view()
                    .w_full()
                    .child(
                      text(move || tab_title(active_tab.get()))
                        .text_size(px(24.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || palette(dm.get()).text_primary),
                    )
                    .child(
                      view()
                        .pt_2()
                        .pb(px(if is_compact { 18.0 } else { 28.0 }))
                        .child(
                          text(move || tab_description(active_tab.get()))
                            .text_size(px(13.0))
                            .text_color(move || palette(dm.get()).text_muted),
                        ),
                    )
                    .child(when(
                      move || about_open.get(),
                      move || about_inline_card(dm, about_open),
                    ))
                    .child(when(move || active_tab.get() == TAB_APPEARANCE, {
                      let p = p_body.clone();
                      move || appearance_tab(p.clone(), theme_choice, lang_choice)
                    }))
                    .child(when(
                      move || active_tab.get() == TAB_EXTENSIONS,
                      move || crate::extension_settings::panel(dm, allow_local),
                    ))
                    .child(when(
                      move || active_tab.get() == TAB_SHORTCUTS,
                      move || shortcuts_tab(dm, allow_local),
                    ))
                    .child(when(move || active_tab.get() == TAB_ACCOUNT, {
                      let p = p_body.clone();
                      move || {
                        account_tab(
                          p.clone(),
                          email_draft,
                          password_draft,
                          display_name_draft,
                          cur_pass_draft,
                          new_pass_draft,
                          account_msg,
                          account_msg_err,
                          delete_confirm_open,
                          delete_pass_draft,
                        )
                      }
                    }))
                    .child(when(move || active_tab.get() == TAB_TOKENS, {
                      let p = p_body.clone();
                      move || {
                        tokens_tab(
                          p.clone(),
                          token_name_draft,
                          token_write_draft,
                          token_expiry_days,
                          token_error,
                          created_secret,
                          confirm_revoke_id,
                        )
                      }
                    }))
                    .child(when(move || active_tab.get() == TAB_DATA, {
                      let p = p_body.clone();
                      move || data_tab(p.clone(), import_path_draft, cache_msg, confirm_clear_cache)
                    }))
                    .child(when(move || active_tab.get() == TAB_TRASH, {
                      let p = p_body.clone();
                      move || {
                        trash_tab(
                          p.clone(),
                          confirm_purge_id,
                          confirm_empty_trash,
                          trash_notice,
                        )
                      }
                    }))
                    .child(when(move || active_tab.get() == TAB_AI, {
                      let p = p_body.clone();
                      move || {
                        ai_tab(
                          p.clone(),
                          ai_selected_id,
                          ai_adding,
                          ai_add_preset,
                          ai_add_custom_name,
                          ai_add_base_url,
                          ai_add_err,
                          ai_api_key_draft,
                          ai_fetched_models,
                          ai_status_msg,
                          ai_status_err,
                        )
                      }
                    }))
                    .child(when(
                      move || allow_local && active_tab.get() == TAB_DIAGNOSTICS,
                      {
                        let p = p_body.clone();
                        move || diagnostics_tab(p.clone())
                      },
                    ))
                    .child(when(move || active_tab.get() == TAB_USAGE_STATS, {
                      let p = p_body.clone();
                      move || {
                        let stats_props = p.usage_stats.clone().unwrap_or_else(|| {
                          crate::usage_stats_view::UsageStatsProps::empty(p.dark_mode)
                        });
                        crate::usage_stats_view::usage_stats_panel(stats_props)
                      }
                    })),
                ),
            )
          }
        })),
    )
}

fn mobile_nav_tabs(
  active_tab: Signal<u8>,
  about_open: Signal<bool>,
  dm: Signal<bool>,
  allow_local: bool,
  on_about: Option<Rc<dyn Fn()>>,
  on_refresh_stats: Option<Rc<dyn Fn()>>,
) -> impl IntoElement {
  let tabs: &[(&'static str, &'static str, &'static str, u8)] = if allow_local {
    &[
      (
        "settings-tab-appearance",
        "外观",
        "Appearance",
        TAB_APPEARANCE,
      ),
      ("settings-tab-about", "快捷键", "Shortcuts", TAB_SHORTCUTS),
      (
        "settings-tab-extensions",
        "扩展",
        "Extensions",
        TAB_EXTENSIONS,
      ),
      ("settings-tab-account", "账户", "Account", TAB_ACCOUNT),
      ("settings-tab-tokens", "API 令牌", "Tokens", TAB_TOKENS),
      ("settings-tab-data", "数据", "Data", TAB_DATA),
      (
        "settings-tab-usage-stats",
        "使用统计",
        "Stats",
        TAB_USAGE_STATS,
      ),
      ("settings-tab-trash", "回收站", "Trash", TAB_TRASH),
      ("settings-tab-ai", "AI 服务商", "AI", TAB_AI),
      (
        "settings-tab-diagnostics",
        "诊断",
        "Diagnostics",
        TAB_DIAGNOSTICS,
      ),
    ]
  } else {
    &[
      (
        "settings-tab-appearance",
        "外观",
        "Appearance",
        TAB_APPEARANCE,
      ),
      ("settings-tab-about", "快捷键", "Shortcuts", TAB_SHORTCUTS),
      (
        "settings-tab-extensions",
        "扩展",
        "Extensions",
        TAB_EXTENSIONS,
      ),
      ("settings-tab-account", "账户", "Account", TAB_ACCOUNT),
      ("settings-tab-tokens", "API 令牌", "Tokens", TAB_TOKENS),
      ("settings-tab-data", "数据", "Data", TAB_DATA),
      (
        "settings-tab-usage-stats",
        "使用统计",
        "Stats",
        TAB_USAGE_STATS,
      ),
      ("settings-tab-trash", "回收站", "Trash", TAB_TRASH),
      ("settings-tab-ai", "AI 服务商", "AI", TAB_AI),
    ]
  };
  let mut strip = view().flex_row().items_center().gap_1();
  for &(tid, zh, en, tab_id) in tabs {
    let on_ref = on_refresh_stats.clone();
    strip = strip.child(
      button()
        .test_id(tid)
        .accessibility_label(zh)
        .px_3()
        .py_1()
        .rounded(px(999.0))
        .bg(move || {
          if active_tab.get() == tab_id {
            palette(dm.get()).surface_hover
          } else {
            palette(dm.get()).surface_raised
          }
        })
        .on_press(move || {
          active_tab.set(tab_id);
          if tab_id == TAB_USAGE_STATS
            && let Some(ref cb) = on_ref
          {
            cb();
          }
        })
        .child(
          text(move || crate::mica_theme::tr(zh, en))
            .text_size(px(12.5))
            .font_weight(if active_tab.get_untracked() == tab_id {
              FontWeight::SEMIBOLD
            } else {
              FontWeight::NORMAL
            })
            .text_color(move || {
              if active_tab.get() == tab_id {
                palette(dm.get()).text_primary
              } else {
                palette(dm.get()).text_muted
              }
            }),
        ),
    );
  }
  strip = strip.child(
    button()
      .test_id("settings-about-footer")
      .accessibility_label("关于 Mica")
      .px_3()
      .py_1()
      .rounded(px(999.0))
      .bg(move || palette(dm.get()).surface_raised)
      .on_press(move || {
        if let Some(cb) = &on_about {
          cb();
        } else {
          about_open.set(!about_open.get_untracked());
        }
      })
      .child(
        text(move || crate::mica_theme::tr("关于", "About"))
          .text_size(px(12.5))
          .text_color(move || palette(dm.get()).text_muted),
      ),
  );
  view()
    .test_id("settings-mobile-nav")
    .w_full()
    .flex_shrink_0()
    .px_3()
    .py_2()
    .border_b_1()
    .border_color(move || palette(dm.get()).border_subtle)
    .bg(move || palette(dm.get()).surface_raised)
    .child(
      scroll()
        .horizontal()
        .scrollbar(false)
        .fading_edge_length(|| FadingEdge::both(px(16.0)))
        .w_full()
        .child(strip),
    )
}

fn left_nav_rail(
  active_tab: Signal<u8>,
  about_open: Signal<bool>,
  dm: Signal<bool>,
  allow_local: bool,
  on_about: Option<Rc<dyn Fn()>>,
  on_refresh_stats: Option<Rc<dyn Fn()>>,
) -> impl IntoElement {
  view()
    .w(px(200.0))
    .h_full()
    .flex_shrink_0()
    .border_r_1()
    .border_color(move || palette(dm.get()).border_subtle)
    .bg(move || palette(dm.get()).surface_raised)
    .child(
      scroll().flex_1().p_3().child(
        view()
          .w_full()
          .gap_1()
          .child(nav_group("通用", "General", true, dm))
          .child(nav_item(
            "settings-tab-appearance",
            "外观",
            "Appearance",
            TAB_APPEARANCE,
            active_tab,
            dm,
            mica_icons::sun_icon,
          ))
          .child(nav_item(
            "settings-tab-about",
            "快捷键",
            "Shortcuts",
            TAB_SHORTCUTS,
            active_tab,
            dm,
            mica_icons::keyboard_icon,
          ))
          .child(nav_item(
            "settings-tab-extensions",
            "扩展",
            "Extensions",
            TAB_EXTENSIONS,
            active_tab,
            dm,
            mica_icons::settings_gear,
          ))
          .child(nav_group("账户", "Account", false, dm))
          .child(nav_item(
            "settings-tab-account",
            "账户",
            "Account",
            TAB_ACCOUNT,
            active_tab,
            dm,
            mica_icons::cloud,
          ))
          .child(nav_item(
            "settings-tab-tokens",
            "API 令牌",
            "API Tokens",
            TAB_TOKENS,
            active_tab,
            dm,
            mica_icons::link_icon,
          ))
          .child(nav_group("工作区", "Workspace", false, dm))
          .child(nav_item(
            "settings-tab-data",
            "数据",
            "Data",
            TAB_DATA,
            active_tab,
            dm,
            mica_icons::database_icon,
          ))
          .child({
            let on_ref = on_refresh_stats.clone();
            button()
              .test_id("settings-tab-usage-stats")
              .accessibility_label("使用统计")
              .w_full()
              .h(px(34.0))
              .px_2()
              .flex_row()
              .items_center()
              .gap_2()
              .rounded(px(6.0))
              .bg(move || {
                if active_tab.get() == TAB_USAGE_STATS {
                  palette(dm.get()).surface_hover
                } else {
                  nsh_core::color::rgba(0x0000_0000)
                }
              })
              .hover(move |s| s.bg(palette(dm.get_untracked()).surface_hover))
              .on_press(move || {
                active_tab.set(TAB_USAGE_STATS);
                if let Some(ref cb) = on_ref {
                  cb();
                }
              })
              .child(dynamic(move || {
                let color = if active_tab.get() == TAB_USAGE_STATS {
                  palette(dm.get()).text_primary_hex
                } else {
                  palette(dm.get()).text_muted_hex
                };
                mica_icons::bar_chart_icon(color)
              }))
              .child(
                text(move || crate::mica_theme::tr("使用统计", "Usage Statistics"))
                  .text_size(move || px((13.0 * crate::mica_theme::ui_scale_factor()).round()))
                  .font_weight(FontWeight::MEDIUM)
                  .text_color(move || {
                    if active_tab.get() == TAB_USAGE_STATS {
                      palette(dm.get()).text_primary
                    } else {
                      palette(dm.get()).text_muted
                    }
                  }),
              )
          })
          .child(nav_item(
            "settings-tab-trash",
            "回收站",
            "Recycle Bin",
            TAB_TRASH,
            active_tab,
            dm,
            mica_icons::trash_icon,
          ))
          .child(nav_group("其他", "Other", false, dm))
          .child(nav_item(
            "settings-tab-ai",
            "AI 服务商",
            "AI Providers",
            TAB_AI,
            active_tab,
            dm,
            mica_icons::sparkles_icon,
          ))
          .child(when(
            move || allow_local,
            move || {
              nav_item(
                "settings-tab-diagnostics",
                "诊断",
                "Diagnostics",
                TAB_DIAGNOSTICS,
                active_tab,
                dm,
                mica_icons::outline_icon,
              )
            },
          )),
      ),
    )
    .child(
      view()
        .w_full()
        .border_t_1()
        .border_color(move || palette(dm.get()).border_subtle)
        .px_3()
        .py_2()
        .child(
          button()
            .test_id("settings-about-footer")
            .accessibility_label("关于 Mica")
            .w_full()
            .h(px(34.0))
            .px_2()
            .flex_row()
            .items_center()
            .justify_between()
            .rounded(px(6.0))
            .hover(move |s| s.bg(palette(dm.get_untracked()).surface_hover))
            .on_press(move || {
              if let Some(cb) = &on_about {
                cb();
              } else {
                about_open.set(!about_open.get_untracked());
              }
            })
            .child(
              view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(dynamic(move || {
                  mica_icons::info_icon(palette(dm.get()).text_faint_hex)
                }))
                .child(
                  text(move || crate::mica_theme::tr("关于", "About"))
                    .text_size(move || px((13.0 * crate::mica_theme::ui_scale_factor()).round()))
                    .text_color(move || palette(dm.get()).text_muted),
                ),
            )
            .child(
              text(format!("v{}", env!("CARGO_PKG_VERSION")))
                .text_size(px(11.5))
                .text_color(move || palette(dm.get()).text_faint),
            ),
        ),
    )
}

fn tab_title(tab: u8) -> &'static str {
  let zh = crate::mica_theme::is_locale_zh();
  match (tab, zh) {
    (TAB_EXTENSIONS, true) => "扩展",
    (TAB_EXTENSIONS, false) => "Extensions",
    (TAB_APPEARANCE, true) => "外观",
    (TAB_APPEARANCE, false) => "Appearance",
    (TAB_SHORTCUTS, true) => "快捷键",
    (TAB_SHORTCUTS, false) => "Shortcuts",
    (TAB_ACCOUNT, true) => "账户",
    (TAB_ACCOUNT, false) => "Account",
    (TAB_TOKENS, true) => "API 令牌",
    (TAB_TOKENS, false) => "API Tokens",
    (TAB_DATA, true) => "数据",
    (TAB_DATA, false) => "Data",
    (TAB_TRASH, true) => "回收站",
    (TAB_TRASH, false) => "Recycle Bin",
    (TAB_AI, true) => "AI 服务商",
    (TAB_AI, false) => "AI Providers",
    (TAB_DIAGNOSTICS, true) => "诊断",
    (TAB_DIAGNOSTICS, false) => "Diagnostics",
    (TAB_USAGE_STATS, true) => "使用统计",
    (TAB_USAGE_STATS, false) => "Usage Statistics",
    (_, true) => "外观",
    (_, false) => "Appearance",
  }
}

fn tab_description(tab: u8) -> &'static str {
  let zh = crate::mica_theme::is_locale_zh();
  match (tab, zh) {
    (TAB_EXTENSIONS, true) => "管理安装在此设备上的扩展包。",
    (TAB_EXTENSIONS, false) => "Manage extension packages installed on this device.",
    (TAB_APPEARANCE, true) => "调整外观与语言、界面与正文阅读体验，修改会立即生效。",
    (TAB_APPEARANCE, false) => {
      "Customize theme, language, UI scale, and editor typography. Changes apply immediately."
    }
    (TAB_SHORTCUTS, true) => "查看编辑、导航和格式操作的快捷键。",
    (TAB_SHORTCUTS, false) => "Keyboard shortcuts for editing, navigation, and formatting.",
    (TAB_ACCOUNT, true) => "管理你的云端账户、头像与登录信息。",
    (TAB_ACCOUNT, false) => "Manage your cloud account, avatar, and credentials.",
    (TAB_TOKENS, true) => "管理脚本与外部工具访问当前账户的 API 令牌。",
    (TAB_TOKENS, false) => "Manage Personal Access Tokens for CLI, MCP, and scripts.",
    (TAB_DATA, true) => "导入、导出与管理本机缓存。可用操作取决于当前模式。",
    (TAB_DATA, false) => "Import, export, and manage local workspace storage.",
    (TAB_TRASH, true) => "查看已删除的页面，并在需要时恢复或永久删除。",
    (TAB_TRASH, false) => "Review deleted items, restore them, or purge permanently.",
    (TAB_AI, true) => "个人 AI 开关与当前服务器的服务商配置。服务商配置仅管理员可修改。",
    (TAB_AI, false) => "Personal AI toggle and server AI provider settings.",
    (TAB_DIAGNOSTICS, true) => "本机诊断选项，用于定位问题与收集排查信息。",
    (TAB_DIAGNOSTICS, false) => "Local diagnostics and log directory tools.",
    (TAB_USAGE_STATS, true) => "查看工作区、页面、字数、存储与写作活跃趋势，支持本地与云端统计。",
    (TAB_USAGE_STATS, false) => {
      "Workspace scale, word counts, storage, knowledge health, and writing trends."
    }
    _ => "",
  }
}

fn nav_group(
  zh: &'static str,
  en: &'static str,
  first: bool,
  dm: Signal<bool>,
) -> impl IntoElement {
  view()
    .pt(px(if first { 2.0 } else { 14.0 }))
    .pb_1()
    .px_2()
    .child(
      text(move || crate::mica_theme::tr(zh, en))
        .text_size(move || px((12.0 * crate::mica_theme::ui_scale_factor()).round()))
        .font_weight(FontWeight::MEDIUM)
        .text_color(move || palette(dm.get()).text_muted),
    )
}

fn nav_item<F, I>(
  tid: &'static str,
  zh: &'static str,
  en: &'static str,
  tab: u8,
  active_tab: Signal<u8>,
  dm: Signal<bool>,
  icon_fn: F,
) -> impl IntoElement
where
  F: Fn(&'static str) -> I + 'static,
  I: IntoElement + 'static,
{
  button()
    .test_id(tid)
    .accessibility_label(zh)
    .w_full()
    .h(px(34.0))
    .px_2()
    .flex_row()
    .items_center()
    .gap_2()
    .rounded(px(6.0))
    .bg(move || {
      let p = palette(dm.get());
      if active_tab.get() == tab {
        p.surface_hover
      } else {
        p.surface_raised
      }
    })
    .hover(move |s| s.bg(palette(dm.get_untracked()).surface_hover))
    .on_press(move || active_tab.set(tab))
    .child(dynamic(move || {
      let p = palette(dm.get());
      icon_fn(if active_tab.get() == tab {
        p.text_primary_hex
      } else {
        p.text_faint_hex
      })
    }))
    .child(
      text(move || crate::mica_theme::tr(zh, en))
        .text_size(move || px((13.0 * crate::mica_theme::ui_scale_factor()).round()))
        .font_weight(FontWeight::MEDIUM)
        .text_color(move || {
          let p = palette(dm.get());
          if active_tab.get() == tab {
            p.text_primary
          } else {
            p.text_muted
          }
        }),
    )
}

fn about_inline_card(dm: Signal<bool>, open: Signal<bool>) -> impl IntoElement {
  setting_card(dm)
    .mb_4()
    .flex_row()
    .items_center()
    .justify_between()
    .gap_3()
    .child(
      view()
        .flex_row()
        .items_center()
        .gap_3()
        .child(mica_icons::mica_logo())
        .child(
          view()
            .gap_1()
            .child(
              text(format!("Mica v{}", env!("CARGO_PKG_VERSION")))
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || palette(dm.get()).text_primary),
            )
            .child(
              text("100% 全栈纯 Rust 笔记与白板（mica-core + mica-board + nsh 原生壳）")
                .text_size(px(12.0))
                .text_color(move || palette(dm.get()).text_muted),
            ),
        ),
    )
    .child(action_pill("about-inline-close", "收起", dm, move || {
      open.set(false)
    }))
}

// ── Tab 0: 外观 ──────────────────────────────────────────────────────────────

fn appearance_tab(
  props: Rc<SettingsViewProps>,
  theme_choice: Signal<ThemeChoice>,
  lang_choice: Signal<LanguageChoice>,
) -> impl IntoElement {
  let dm = props.dark_mode;
  let locale_zh = props.locale_zh;
  let page_width = props.page_width_px;
  let font_px = props.editor_font_px;
  let font_family = props.editor_font_family;
  let ui_scale = props.ui_font_scale;
  let on_toggle_theme = props.on_toggle_theme.clone();
  let on_toggle_locale = props.on_toggle_locale.clone();
  let (set_dark_s, set_dark_l, set_dark_d) = (
    props.on_set_dark_mode.clone(),
    props.on_set_dark_mode.clone(),
    props.on_set_dark_mode.clone(),
  );
  let (set_zh_s, set_zh_c, set_zh_e) = (
    props.on_set_locale_zh.clone(),
    props.on_set_locale_zh.clone(),
    props.on_set_locale_zh.clone(),
  );

  #[allow(unused_mut)]
  let mut col = view()
    .w_full()
    .gap_4()
    .child(crate::extension_themes::panel(dm))
    .child(pref_group_heading("界面", dm))
    .child(pref_row(
      "语言",
      dm,
      view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(
          segment_group(dm)
            .child(segment_btn(
              "lang-system",
              "跟随系统",
              move || lang_choice.get() == LanguageChoice::System,
              dm,
              move || {
                lang_choice.set(LanguageChoice::System);
                set_zh_s(true);
              },
            ))
            .child(segment_btn(
              "lang-zh",
              "中文",
              move || lang_choice.get() == LanguageChoice::Chinese && locale_zh.get(),
              dm,
              move || {
                lang_choice.set(LanguageChoice::Chinese);
                set_zh_c(true);
              },
            ))
            .child(segment_btn(
              "lang-en",
              "English",
              move || lang_choice.get() == LanguageChoice::English || !locale_zh.get(),
              dm,
              move || {
                lang_choice.set(LanguageChoice::English);
                set_zh_e(false);
              },
            )),
        )
        .child(
          button()
            .test_id("settings-toggle-locale")
            .accessibility_label("切换界面语言")
            .px_3()
            .py_1()
            .rounded(px(6.0))
            .border_1()
            .border_color(move || palette(dm.get()).border_normal)
            .bg(move || palette(dm.get()).surface_sunken)
            .hover(move |s| s.bg(palette(dm.get_untracked()).surface_hover))
            .on_press(move || {
              on_toggle_locale();
              lang_choice.set(if locale_zh.get_untracked() {
                LanguageChoice::Chinese
              } else {
                LanguageChoice::English
              });
            })
            .child(
              text(move || {
                if locale_zh.get() {
                  "语言：简体中文"
                } else {
                  "Language: English"
                }
              })
              .text_size(px(12.0))
              .text_color(move || palette(dm.get()).text_primary),
            ),
        ),
    ))
    .child(pref_row(
      "主题",
      dm,
      view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(
          segment_group(dm)
            .child(segment_btn(
              "theme-system",
              "跟随系统",
              move || theme_choice.get() == ThemeChoice::System,
              dm,
              move || {
                theme_choice.set(ThemeChoice::System);
                set_dark_s(false);
              },
            ))
            .child(segment_btn(
              "theme-light",
              "浅色",
              move || theme_choice.get() == ThemeChoice::Light && !dm.get(),
              dm,
              move || {
                theme_choice.set(ThemeChoice::Light);
                set_dark_l(false);
              },
            ))
            .child(segment_btn(
              "theme-dark",
              "深色",
              move || theme_choice.get() == ThemeChoice::Dark || dm.get(),
              dm,
              move || {
                theme_choice.set(ThemeChoice::Dark);
                set_dark_d(true);
              },
            )),
        )
        .child(
          button()
            .test_id("settings-toggle-theme")
            .accessibility_label("切换浅色或深色主题")
            .px_3()
            .py_1()
            .rounded(px(6.0))
            .border_1()
            .border_color(move || palette(dm.get()).border_normal)
            .bg(move || palette(dm.get()).surface_sunken)
            .hover(move |s| s.bg(palette(dm.get_untracked()).surface_hover))
            .on_press(move || {
              on_toggle_theme();
              theme_choice.set(if dm.get_untracked() {
                ThemeChoice::Dark
              } else {
                ThemeChoice::Light
              });
            })
            .child(
              text(move || {
                if dm.get() {
                  "当前：深色模式"
                } else {
                  "当前：浅色模式"
                }
              })
              .text_size(px(12.0))
              .text_color(move || palette(dm.get()).text_primary),
            ),
        ),
    ))
    .child(switch_row(
      "settings-switch-system-accent",
      "跟随系统强调色",
      "启用后自动同步操作系统强调色；关闭时使用 Mica 默认强调色。",
      props.follow_system_accent,
      dm,
    ))
    .child(pref_row(
      "界面字号",
      dm,
      segment_group(dm)
        .child(segment_btn(
          "ui-font-small",
          "小",
          move || ui_scale.get() == UiFontScale::Small,
          dm,
          move || ui_scale.set(UiFontScale::Small),
        ))
        .child(segment_btn(
          "ui-font-standard",
          "标准",
          move || ui_scale.get() == UiFontScale::Standard,
          dm,
          move || ui_scale.set(UiFontScale::Standard),
        ))
        .child(segment_btn(
          "ui-font-large",
          "大",
          move || ui_scale.get() == UiFontScale::Large,
          dm,
          move || ui_scale.set(UiFontScale::Large),
        )),
    ))
    .child(pref_group_heading("正文编辑", dm))
    .child(page_width_control_row(
      page_width,
      props.editor_available_width_px,
      dm,
    ))
    .child(editor_font_size_row(font_px, dm))
    .child(pref_row(
      "字体",
      dm,
      segment_group(dm)
        .child(segment_btn(
          "font-family-system",
          "系统",
          move || font_family.get() == EditorFontFamily::System,
          dm,
          move || font_family.set(EditorFontFamily::System),
        ))
        .child(segment_btn(
          "font-family-theme",
          "随主题",
          move || font_family.get() == EditorFontFamily::Theme,
          dm,
          move || font_family.set(EditorFontFamily::Theme),
        ))
        .child(segment_btn(
          "font-family-serif",
          "Serif",
          move || font_family.get() == EditorFontFamily::Serif,
          dm,
          move || font_family.set(EditorFontFamily::Serif),
        ))
        .child(segment_btn(
          "font-family-mono",
          "Mono",
          move || font_family.get() == EditorFontFamily::Mono,
          dm,
          move || font_family.set(EditorFontFamily::Mono),
        )),
    ))
    .child(pref_row("行高", dm, {
      let lh = props.editor_line_height;
      segment_group(dm)
        .child(segment_btn(
          "settings-line-height-compact",
          "紧凑",
          move || lh.get() == EditorLineHeight::Compact,
          dm,
          move || lh.set(EditorLineHeight::Compact),
        ))
        .child(segment_btn(
          "settings-line-height-standard",
          "标准",
          move || lh.get() == EditorLineHeight::Standard,
          dm,
          move || lh.set(EditorLineHeight::Standard),
        ))
        .child(segment_btn(
          "settings-line-height-relaxed",
          "宽松",
          move || lh.get() == EditorLineHeight::Relaxed,
          dm,
          move || lh.set(EditorLineHeight::Relaxed),
        ))
    }))
    .child(pref_row("段间距", dm, {
      let ps = props.editor_paragraph_spacing;
      segment_group(dm)
        .child(segment_btn(
          "settings-para-spacing-compact",
          "紧凑",
          move || ps.get() == EditorParagraphSpacing::Compact,
          dm,
          move || ps.set(EditorParagraphSpacing::Compact),
        ))
        .child(segment_btn(
          "settings-para-spacing-standard",
          "标准",
          move || ps.get() == EditorParagraphSpacing::Standard,
          dm,
          move || ps.set(EditorParagraphSpacing::Standard),
        ))
        .child(segment_btn(
          "settings-para-spacing-relaxed",
          "宽松",
          move || ps.get() == EditorParagraphSpacing::Relaxed,
          dm,
          move || ps.set(EditorParagraphSpacing::Relaxed),
        ))
    }))
    .child(pref_row("文档大纲", dm, {
      let od = props.outline_dock;
      segment_group(dm)
        .child(segment_btn(
          "settings-outline-dock-left",
          "左侧",
          move || od.get() == OutlineDockPosition::Left,
          dm,
          move || od.set(OutlineDockPosition::Left),
        ))
        .child(segment_btn(
          "settings-outline-dock-right",
          "右侧",
          move || od.get() == OutlineDockPosition::Right,
          dm,
          move || od.set(OutlineDockPosition::Right),
        ))
        .child(segment_btn(
          "settings-outline-dock-off",
          "关闭",
          move || od.get() == OutlineDockPosition::Off,
          dm,
          move || od.set(OutlineDockPosition::Off),
        ))
    }))
    .child(switch_row(
      "settings-switch-format-bar",
      "格式工具栏",
      "在页面上方显示常用 Markdown 操作的工具栏。",
      props.show_format_bar,
      dm,
    ))
    .child(switch_row(
      "settings-switch-page-title",
      "页面标题",
      "在页面顶部显示页面标题。隐藏后，页面直接从第一行开始。",
      props.show_page_title,
      dm,
    ))
    .child(switch_row(
      "settings-switch-doc-info",
      "文档信息",
      "在标题下方显示文档的创建时间与最近修改时间。",
      props.show_doc_info,
      dm,
    ))
    .child(appearance_preview_card(
      page_width,
      font_px,
      font_family,
      dm,
    ))
    .child(pref_group_heading("粘贴与图片", dm))
    .child(switch_row(
      "settings-switch-rehost-images",
      "转存网络图片",
      "粘贴的图片链接会被保存到 Mica 存储中。关闭时：保留为标准的外部 Markdown 链接。",
      props.rehost_images,
      dm,
    ))
    .child(pref_group_heading("启动时", dm))
    .child({
      let sb = props.startup_behavior;
      view()
        .w_full()
        .gap_2()
        .child(radio_row(
          "settings-startup-continue",
          "继续之前的操作",
          "启动 Mica 时自动恢复上次打开的工作区、标签页与页面",
          move || sb.get() == StartupBehavior::ContinuePrevious,
          dm,
          move || sb.set(StartupBehavior::ContinuePrevious),
        ))
        .child(radio_row(
          "settings-startup-default-page",
          "我的默认页面",
          "启动时不恢复旧标签页，按下方默认页面设置打开",
          move || sb.get() == StartupBehavior::DefaultPage,
          dm,
          move || sb.set(StartupBehavior::DefaultPage),
        ))
    })
    .child(pref_group_heading("默认页面", dm))
    .child({
      let dp = props.default_page;
      view()
        .w_full()
        .gap_2()
        .child(radio_row(
          "settings-default-page-last",
          "上次访问的页面",
          "切换工作区或按默认页面启动时，打开上次访问的页面",
          move || dp.get() == DefaultPageChoice::LastVisited,
          dm,
          move || dp.set(DefaultPageChoice::LastVisited),
        ))
        .child(radio_row(
          "settings-default-page-first",
          "侧边栏中的第一页",
          "始终定位到侧边栏目录中的第一个页面",
          move || dp.get() == DefaultPageChoice::FirstInSidebar,
          dm,
          move || dp.set(DefaultPageChoice::FirstInSidebar),
        ))
        .child(radio_row(
          "settings-default-page-home",
          "工作区首页",
          "打开工作区欢迎首页，不自动定位到具体页面",
          move || dp.get() == DefaultPageChoice::WorkspaceHome,
          dm,
          move || dp.set(DefaultPageChoice::WorkspaceHome),
        ))
    });

  if props.allow_local {
    let cb = props.close_behavior;
    col = col.child(pref_group_heading("关闭窗口时", dm)).child(
      view()
        .w_full()
        .gap_2()
        .child(radio_row(
          "close-behavior-quit",
          "退出 Mica",
          "关闭主窗口时直接退出应用",
          move || cb.get() == WindowCloseBehavior::Quit,
          dm,
          move || cb.set(WindowCloseBehavior::Quit),
        ))
        .child(radio_row(
          "close-behavior-tray",
          "最小化到系统托盘",
          "关闭主窗口时隐藏到系统托盘，保持后台同步",
          move || cb.get() == WindowCloseBehavior::MinimizeToTray,
          dm,
          move || cb.set(WindowCloseBehavior::MinimizeToTray),
        )),
    );
  }
  col
}

fn page_width_control_row(
  page_width: Signal<u32>,
  editor_avail_px: Signal<u32>,
  dm: Signal<bool>,
) -> impl IntoElement {
  use crate::page_width::{
    PAGE_WIDTH_COMPACT, PAGE_WIDTH_CUSTOM_MAX, PAGE_WIDTH_MIN, PAGE_WIDTH_STANDARD,
    PAGE_WIDTH_WIDE, PageWidthPreset, page_width_clamp_hint, parse_custom_page_width,
  };
  let min_px = PAGE_WIDTH_MIN as u32;
  let custom_open = signal(matches!(
    PageWidthPreset::from_px(page_width.get_untracked()),
    PageWidthPreset::Custom(_)
  ));
  let custom_draft = signal({
    let cur = page_width.get_untracked();
    if crate::page_width::is_full_width(cur as f32) {
      "960".to_string()
    } else {
      cur.to_string()
    }
  });

  let is_custom_active = computed(move || {
    custom_open.get()
      || matches!(
        PageWidthPreset::from_px(page_width.get()),
        PageWidthPreset::Custom(_)
      )
  });

  let commit_custom = move |raw: &str| {
    if let Some(parsed) = parse_custom_page_width(raw) {
      page_width.set(parsed);
      custom_draft.set(parsed.to_string());
      custom_open.set(matches!(
        PageWidthPreset::from_px(parsed),
        PageWidthPreset::Custom(_)
      ));
    } else {
      let cur = page_width.get_untracked();
      if !crate::page_width::is_full_width(cur as f32) {
        custom_draft.set(cur.to_string());
      }
    }
  };

  let step_custom = move |delta: i32| {
    let cur = page_width.get_untracked();
    let base = if crate::page_width::is_full_width(cur as f32) {
      PAGE_WIDTH_WIDE
    } else {
      cur
    };
    let next = (base as i32 + delta).clamp(min_px as i32, PAGE_WIDTH_CUSTOM_MAX as i32) as u32;
    page_width.set(next);
    custom_draft.set(next.to_string());
    custom_open.set(true);
  };

  let presets = segment_group(dm)
    .child(segment_btn(
      "settings-page-width-compact",
      "紧凑",
      move || {
        !custom_open.get() && PageWidthPreset::from_px(page_width.get()) == PageWidthPreset::Compact
      },
      dm,
      move || {
        custom_open.set(false);
        page_width.set(PAGE_WIDTH_COMPACT);
        custom_draft.set(PAGE_WIDTH_COMPACT.to_string());
      },
    ))
    .child(segment_btn(
      "settings-page-width-standard",
      "标准",
      move || {
        !custom_open.get()
          && PageWidthPreset::from_px(page_width.get()) == PageWidthPreset::Standard
      },
      dm,
      move || {
        custom_open.set(false);
        page_width.set(PAGE_WIDTH_STANDARD);
        custom_draft.set(PAGE_WIDTH_STANDARD.to_string());
      },
    ))
    .child(segment_btn(
      "settings-page-width-wide",
      "宽",
      move || {
        !custom_open.get() && PageWidthPreset::from_px(page_width.get()) == PageWidthPreset::Wide
      },
      dm,
      move || {
        custom_open.set(false);
        page_width.set(PAGE_WIDTH_WIDE);
        custom_draft.set(PAGE_WIDTH_WIDE.to_string());
      },
    ))
    .child(segment_btn(
      "settings-page-width-full",
      "全宽",
      move || {
        !custom_open.get() && PageWidthPreset::from_px(page_width.get()) == PageWidthPreset::Full
      },
      dm,
      move || {
        custom_open.set(false);
        page_width.set(PAGE_WIDTH_FULL);
      },
    ))
    .child(segment_btn(
      "settings-page-width-custom",
      "自定义",
      move || is_custom_active.get(),
      dm,
      move || {
        let cur = page_width.get_untracked();
        let seed = if crate::page_width::is_full_width(cur as f32) {
          960
        } else {
          cur
        };
        custom_draft.set(seed.to_string());
        custom_open.set(true);
      },
    ));

  pref_row(
    "页面宽度",
    dm,
    view()
      .w_full()
      .gap_2()
      .child(
        view()
          .w_full()
          .flex_row()
          .flex_wrap()
          .items_center()
          .gap_2()
          .child(presets)
          .child(
            text(move || format_page_width_label(page_width.get()))
              .test_id("settings-page-width-label")
              .text_size(px(12.0))
              .text_color(move || palette(dm.get()).text_muted),
          ),
      )
      .child(when(
        move || is_custom_active.get(),
        move || {
          view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(step_btn(
              "settings-page-width-dec",
              "−",
              "减小自定义页面宽度",
              dm,
              move || step_custom(-40),
            ))
            .child(
              input()
                .test_id("settings-page-width-custom-input")
                .submit_behavior(SubmitBehavior::Submit)
                .w(px(76.0))
                .h(px(28.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(move || palette(dm.get()).border_normal)
                .bg(move || palette(dm.get()).surface_base)
                .text_size(px(12.5))
                .text_color(move || palette(dm.get()).text_primary)
                .placeholder("800")
                .value(move || custom_draft.get())
                .on_change(move |v: &str| {
                  custom_draft.set(v.to_owned());
                })
                .on_submit(move |v: &str| {
                  commit_custom(v);
                })
                .on_blur(move || {
                  let draft = custom_draft.get_untracked();
                  commit_custom(&draft);
                }),
            )
            .child(
              text("px")
                .text_size(px(12.0))
                .text_color(move || palette(dm.get()).text_muted),
            )
            .child(step_btn(
              "settings-page-width-inc",
              "+",
              "增大自定义页面宽度",
              dm,
              move || step_custom(40),
            ))
            .child(
              text(format!("{min_px} – {PAGE_WIDTH_CUSTOM_MAX} px"))
                .text_size(px(11.5))
                .text_color(move || palette(dm.get()).text_faint),
            )
            .child(action_pill(
              "settings-page-width-reset",
              "重置",
              dm,
              move || {
                custom_open.set(false);
                page_width.set(PAGE_WIDTH_DEFAULT);
                custom_draft.set(PAGE_WIDTH_DEFAULT.to_string());
              },
            ))
        },
      ))
      .child(dynamic(move || {
        let stored = page_width.get();
        let avail = editor_avail_px.get();
        let p = palette(dm.get());
        if let Some(hint) = page_width_clamp_hint(stored, avail) {
          text(hint)
            .test_id("settings-page-width-clamp-hint")
            .text_size(px(11.5))
            .text_color(p.warning)
            .into_element()
        } else if avail > 0 {
          let caption = if crate::page_width::is_full_width(stored as f32) {
            format!("当前编辑区可用约 {avail} px · 已全宽铺满")
          } else {
            format!("当前编辑区可用约 {avail} px")
          };
          text(caption)
            .test_id("settings-page-width-avail-info")
            .text_size(px(11.5))
            .text_color(p.text_faint)
            .into_element()
        } else {
          view().into_element()
        }
      })),
  )
}

fn editor_font_size_row(font_px: Signal<u32>, dm: Signal<bool>) -> impl IntoElement {
  let mut track = view().flex_1().flex_row().items_center().gap_1();
  for sz in EDITOR_FONT_PX_MIN..=EDITOR_FONT_PX_MAX {
    let is_default_stop = sz == EDITOR_FONT_PX_DEFAULT;
    track = track.child(
      button()
        .test_id(&format!("settings-font-px-{sz}"))
        .accessibility_label(if is_default_stop {
          format!("正文字号 {sz} px（标准）")
        } else {
          format!("正文字号 {sz} px")
        })
        .flex_1()
        .h(px(22.0))
        .items_center()
        .justify_center()
        .on_press(move || font_px.set(sz))
        .child(
          view()
            .w_full()
            .h(px(if is_default_stop { 9.0 } else { 6.0 }))
            .rounded(px(3.0))
            .bg(move || {
              let p = palette(dm.get());
              if font_px.get() >= sz {
                p.accent
              } else {
                p.border_normal
              }
            }),
        ),
    );
  }
  pref_row(
    "字号",
    dm,
    view()
      .w_full()
      .gap_1()
      .child(
        view()
          .w_full()
          .flex_row()
          .items_center()
          .gap_2()
          .child(step_btn(
            "settings-font-px-dec",
            "−",
            "减小正文字号",
            dm,
            move || {
              let cur = font_px.get_untracked();
              if cur > EDITOR_FONT_PX_MIN {
                font_px.set(cur - 1);
              }
            },
          ))
          .child(track)
          .child(step_btn(
            "settings-font-px-inc",
            "+",
            "增大正文字号",
            dm,
            move || {
              let cur = font_px.get_untracked();
              if cur < EDITOR_FONT_PX_MAX {
                font_px.set(cur + 1);
              }
            },
          ))
          .child(
            view().min_w(px(74.0)).items_end().child(
              text(move || format_editor_font_size_label(font_px.get()))
                .test_id("settings-font-px-label")
                .text_size(px(12.5))
                .text_color(move || palette(dm.get()).text_muted),
            ),
          )
          .child(action_pill(
            "settings-font-px-reset",
            "重置",
            dm,
            move || {
              font_px.set(EDITOR_FONT_PX_DEFAULT);
            },
          )),
      )
      .child(
        text("默认标准 16 px（紧凑 14 px · 标准 16 px · 大 18 px）")
          .text_size(px(11.5))
          .text_color(move || palette(dm.get()).text_faint),
      ),
  )
}

fn appearance_preview_card(
  page_width: Signal<u32>,
  font_px: Signal<u32>,
  font_family: Signal<EditorFontFamily>,
  dm: Signal<bool>,
) -> impl IntoElement {
  view()
    .test_id("settings-appearance-preview")
    .w_full()
    .p_4()
    .rounded(px(8.0))
    .border_1()
    .border_color(move || palette(dm.get()).border_normal)
    .bg(move || palette(dm.get()).surface_base)
    .gap_4()
    .child(
      text(move || {
        format!("排版预览 · {} · {} px", format_page_width_label(page_width.get()), font_px.get())
      })
      .text_size(px(12.0))
      .text_color(move || palette(dm.get()).text_muted),
    )
    .child(view().w_full().items_center().child(dynamic(move || {
      let p = palette(dm.get());
      let base = font_px.get() as f32;
      let frac = crate::page_width::preview_width_fraction(page_width.get());
      let family = |heading| match font_family.get() {
        EditorFontFamily::Theme => {
          let stack = crate::extension_themes::font_stack(heading);
          if stack.is_empty() { "system-ui".to_owned() } else { stack }
        }
        EditorFontFamily::System => "system-ui".to_owned(),
        EditorFontFamily::Serif => "Georgia".to_owned(),
        EditorFontFamily::Mono => "Consolas".to_owned(),
      };
      view()
        .w(relative(frac))
        .gap_3()
        .child(
          text("让想法自然展开")
            .text_size(px((base * 1.45).round()))
            .font_weight(FontWeight::SEMIBOLD)
            .font_family(family(true))
            .text_color(p.text_primary),
        )
        .child(
          text("清晰的文字与从容的留白，让阅读和记录更轻松。Keep your ideas clear, one paragraph at a time.")
            .text_size(px(base))
            .font_family(family(false))
            .text_color(p.text_primary),
        )
        .child(
          view().w_full().p_3().rounded(px(8.0)).bg(p.code_bg).child(
            text("")
              .child(text("const ").text_color(p.code_keyword))
              .child(text("idea = ").text_color(p.text_primary))
              .child(text(r#""Hello, Mica""#).text_color(p.code_string))
              .child(text(";").text_color(p.code_punctuation))
              .text_size(px((base - 1.5).max(11.5)))
              .font_family("Consolas")
              .text_color(p.text_primary),
          ),
        )
        .child(view().flex_row().flex_wrap().items_center().gap_3()
          .child(text(crate::mica_theme::tr("选区", "Selection")).px_2().bg(p.selection_bg).text_color(p.text_primary))
          .child(text(crate::mica_theme::tr("键盘焦点", "Keyboard focus")).px_2().border_1().border_color(p.accent).text_color(p.text_primary))
          .child(text(crate::mica_theme::tr("错误提示", "Error")).text_color(p.danger)))
    })))
}

// ── Tab 1: 快捷键 (25 rows in 3 groups) ──────────────────────────────────────

fn shortcuts_tab(dm: Signal<bool>, allow_local: bool) -> impl IntoElement {
  const APP_ROWS_DESKTOP: &[(&str, &str)] = &[
    (
      "Ctrl + K / Ctrl + Shift + K",
      "全局命令面板（模糊跳转页面与快捷命令）",
    ),
    ("Ctrl + N", "新建页面"),
    ("Ctrl + \\", "打开 / 关闭同窗口右侧双栏分屏"),
    ("Ctrl + Alt + R", "切换阅读模式（专注只读浏览）"),
    ("Ctrl + F", "页内查找"),
    ("Ctrl + Shift + P", "插件命令面板"),
    ("Ctrl + Alt + Shift + 1…9", "已绑定的插件命令"),
    ("F3 / Shift + F3", "查找下一个 / 上一个（在查找栏内）"),
    ("Ctrl + Shift + F", "搜索工作区"),
    ("Ctrl + ,", "打开设置"),
    ("F2", "重命名选中的页面/文件夹"),
    ("Ctrl + T", "在新标签页打开页面"),
    ("Ctrl + W", "关闭当前标签页"),
    ("Ctrl + Tab / Ctrl + Shift + Tab", "下一个 / 上一个标签页"),
    ("Ctrl + Click", "侧栏：把这一行加进多选／取出"),
    ("Shift + Click", "侧栏：选中同一父级下的一段连续行"),
    ("Esc", "侧栏：清空多选（点侧栏外任意处同样清空）"),
    ("Ctrl + 滚轮 / Ctrl + = / - / 0", "缩放界面 / 重置缩放"),
  ];
  const APP_ROWS_WEB: &[(&str, &str)] = &[
    (
      "Ctrl + K / Ctrl + Shift + K",
      "全局命令面板（模糊跳转页面与快捷命令）",
    ),
    ("Ctrl + \\", "打开 / 关闭同窗口右侧双栏分屏"),
    ("Ctrl + Alt + R", "切换阅读模式（专注只读浏览）"),
    ("Ctrl + F", "页内查找"),
    ("Ctrl + Shift + P", "插件命令面板"),
    ("Ctrl + Alt + Shift + 1…9", "已绑定的插件命令"),
    ("F3 / Shift + F3", "查找下一个 / 上一个（在查找栏内）"),
    ("Ctrl + Shift + F", "搜索工作区"),
    ("Ctrl + ,", "打开设置"),
    ("F2", "重命名选中的页面/文件夹"),
    ("Ctrl + Click", "侧栏：把这一行加进多选／取出"),
    ("Shift + Click", "侧栏：选中同一父级下的一段连续行"),
    ("Esc", "侧栏：清空多选（点侧栏外任意处同样清空）"),
    ("Ctrl + 滚轮 / Ctrl + = / - / 0", "缩放界面 / 重置缩放"),
  ];
  const FMT_ROWS: &[(&str, &str)] = &[
    ("Ctrl + B", "加粗"),
    ("Ctrl + I", "斜体"),
    ("Ctrl + Shift + S", "删除线"),
    ("Ctrl + Shift + H", "高亮"),
    ("Ctrl + E", "行内代码"),
    ("Ctrl + K", "选中文本时插入链接"),
    ("Ctrl + Alt + 1…6", "一至六级标题"),
    ("Ctrl + Alt + 0", "转为正文（段落）"),
    ("Tab / Shift + Tab", "增加 / 减少列表或代码缩进"),
  ];
  const EDIT_ROWS: &[(&str, &str)] = &[
    ("Ctrl + Z", "撤销"),
    ("Ctrl + Shift + Z", "重做"),
    ("Ctrl + A", "全选"),
    ("Ctrl + C / X / V", "复制 / 剪切 / 粘贴"),
    ("Ctrl + Shift + V", "粘贴为纯文本"),
    ("/", "斜杠命令菜单"),
  ];

  let app_rows = if allow_local {
    APP_ROWS_DESKTOP
  } else {
    APP_ROWS_WEB
  };
  let footer_note = if allow_local {
    "在 macOS 上用 ⌘ 代替 Ctrl。标题快捷键遵循 Notion/Word 约定（Ctrl+Alt+N）。\n注意：Ctrl+, 可能被中文输入法吞掉（标点切换）；若无响应，请切换到英文输入。"
  } else {
    "在 macOS 上用 ⌘ 代替 Ctrl。标题快捷键遵循 Notion/Word 约定（Ctrl+Alt+N）—— 浏览器会拦截 Ctrl+N/T/W/Tab。\n注意：Ctrl+, 可能被中文输入法吞掉（标点切换）；若无响应，请切换到英文输入。"
  };

  view()
    .w_full()
    .gap_4()
    .child(
      text("常用快捷键")
        .text_size(px(13.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(move || palette(dm.get()).text_primary),
    )
    .child(shortcut_group("应用", app_rows, dm))
    .child(shortcut_group("编辑器 —— 格式", FMT_ROWS, dm))
    .child(shortcut_group("编辑器 —— 编辑", EDIT_ROWS, dm))
    .child(
      text(footer_note)
        .text_size(px(12.0))
        .text_color(move || palette(dm.get()).text_faint),
    )
}

fn shortcut_group(
  title: &'static str,
  rows: &[(&'static str, &'static str)],
  dm: Signal<bool>,
) -> impl IntoElement {
  let mut col = setting_card(dm).gap_2().child(
    text(title)
      .text_size(px(12.5))
      .font_weight(FontWeight::MEDIUM)
      .text_color(move || palette(dm.get()).text_muted),
  );
  for &(keys, desc) in rows {
    col = col.child(
      view()
        .w_full()
        .py_1()
        .flex_row()
        .items_center()
        .gap_4()
        .child(
          view()
            .px_2()
            .py_1()
            .rounded(px(6.0))
            .bg(move || palette(dm.get()).surface_sunken)
            .border_1()
            .border_color(move || palette(dm.get()).border_strong)
            .child(
              text(keys)
                .text_size(px(11.5))
                .font_family("Consolas")
                .text_color(move || palette(dm.get()).text_primary),
            ),
        )
        .child(
          text(desc)
            .flex_1()
            .text_size(px(13.0))
            .text_color(move || palette(dm.get()).text_primary),
        ),
    );
  }
  col
}

// ── Tab 2: 账户 ──────────────────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
fn account_tab(
  props: Rc<SettingsViewProps>,
  email_draft: LinkedSignal<String>,
  password_draft: Signal<String>,
  display_name_draft: LinkedSignal<String>,
  cur_pass_draft: Signal<String>,
  new_pass_draft: Signal<String>,
  account_msg: Signal<String>,
  account_msg_err: Signal<bool>,
  delete_confirm_open: Signal<bool>,
  delete_pass_draft: Signal<String>,
) -> impl IntoElement {
  let signed = props.is_cloud_signed_in;
  let (p1, p2) = (props.clone(), props);
  view()
    .w_full()
    .gap_4()
    .child(when(
      move || !signed.get(),
      move || cloud_login_card(p1.clone(), email_draft, password_draft),
    ))
    .child(when(
      move || signed.get(),
      move || {
        cloud_signed_in_section(
          p2.clone(),
          password_draft,
          display_name_draft,
          cur_pass_draft,
          new_pass_draft,
          account_msg,
          account_msg_err,
          delete_confirm_open,
          delete_pass_draft,
        )
      },
    ))
}

fn cloud_login_card(
  props: Rc<SettingsViewProps>,
  email_draft: LinkedSignal<String>,
  password_draft: Signal<String>,
) -> impl IntoElement {
  let dm = props.dark_mode;
  let server_url = props.server_url;
  let cloud_status = props.cloud_status;
  let on_check = props.on_check_server.clone();
  let on_login_btn = props.on_cloud_login.clone();
  let on_login_sub = props.on_cloud_login.clone();

  setting_card(dm)
    .gap_3()
    .child(
      view()
        .gap_1()
        .child(
          text("登录 Mica 云端账号")
            .text_size(px(14.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || palette(dm.get()).text_primary),
        )
        .child(
          text("连接自托管或官方 Mica 同步服务，在多设备间实时同步 CRDT 文档")
            .text_size(px(12.0))
            .text_color(move || palette(dm.get()).text_muted),
        ),
    )
    .child(labeled_box(
      "服务器地址",
      dm,
      view()
        .flex_row()
        .items_center()
        .gap_2()
        .child(if props.allow_local {
          styled_input(dm)
            .test_id("settings-server-url")
            .placeholder("https://your-mica-server.example.com")
            .flex_1()
            .value(move || server_url.get())
            .on_change(move |v: &str| server_url.set(v.to_owned()))
            .into_element()
        } else {
          view()
            .test_id("settings-server-url-readonly")
            .flex_1()
            .px_3()
            .py_2()
            .rounded(px(6.0))
            .border_1()
            .border_color(move || palette(dm.get()).border_subtle)
            .bg(move || palette(dm.get()).surface_sunken)
            .child(
              text(move || server_url.get())
                .text_size(px(12.5))
                .text_color(move || palette(dm.get()).text_muted)
                .truncate(),
            )
            .into_element()
        })
        .child(action_pill(
          "settings-check-server",
          "检测连接",
          dm,
          move || {
            on_check(server_url.get_untracked());
          },
        )),
    ))
    .child(labeled_box(
      "账号邮箱",
      dm,
      styled_input(dm)
        .test_id("settings-email-input")
        .placeholder("you@example.com")
        .w_full()
        .value(move || email_draft.get())
        .on_change(move |v: &str| email_draft.set(v.to_owned())),
    ))
    .child(labeled_box(
      "登录密码",
      dm,
      styled_input(dm)
        .test_id("settings-password-input")
        .placeholder("输入账号密码")
        .masked(true)
        .submit_behavior(SubmitBehavior::Submit)
        .w_full()
        .value(move || password_draft.get())
        .on_change(move |v: &str| password_draft.set(v.to_owned()))
        .on_submit(move |_: &str| {
          on_login_sub(
            server_url.get_untracked(),
            email_draft.get_untracked(),
            password_draft.get_untracked(),
          );
        }),
    ))
    .child(
      view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_3()
        .child(primary_btn(
          "settings-login-btn",
          "登录并启用同步",
          dm,
          move || {
            on_login_btn(
              server_url.get_untracked(),
              email_draft.get_untracked(),
              password_draft.get_untracked(),
            );
          },
        ))
        .child(
          text(move || cloud_status.get())
            .flex_1()
            .text_size(px(12.0))
            .text_color(move || palette(dm.get()).text_muted)
            .truncate(),
        ),
    )
}

#[allow(clippy::too_many_arguments)]
fn cloud_signed_in_section(
  props: Rc<SettingsViewProps>,
  password_draft: Signal<String>,
  display_name_draft: LinkedSignal<String>,
  cur_pass_draft: Signal<String>,
  new_pass_draft: Signal<String>,
  account_msg: Signal<String>,
  account_msg_err: Signal<bool>,
  delete_confirm_open: Signal<bool>,
  delete_pass_draft: Signal<String>,
) -> impl IntoElement {
  let dm = props.dark_mode;
  let email = props.account_email;
  let name = props.account_name;
  let avatar_url = props.avatar_url;
  let avatar_busy = props.avatar_busy;
  let server_url = props.server_url;
  let cloud_status = props.cloud_status;
  let on_sync = props.on_sync_now.clone();
  let on_logout = props.on_cloud_logout.clone();
  let on_up_av = props.on_upload_avatar.clone();
  let on_del_av = props.on_delete_avatar.clone();
  let on_prof = props.on_update_profile.clone();
  let on_pass = props.on_change_password.clone();
  let on_del = props.on_delete_account.clone();

  view()
    .w_full()
    .gap_4()
    .child(
      setting_card(dm)
        .gap_3()
        .child(
          view()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
              view()
                .flex_row()
                .items_center()
                .gap_3()
                .child(crate::user_avatar::user_avatar(
                  dm,
                  avatar_url,
                  name,
                  email,
                  44.0,
                  18.0,
                  Some(palette(dm.get_untracked()).accent_soft),
                ))
                .child(
                  view()
                    .gap_1()
                    .child(
                      text(move || {
                        let e = email.get();
                        if e.trim().is_empty() {
                          "已登录云端账号".into()
                        } else {
                          e
                        }
                      })
                      .text_size(px(14.0))
                      .font_weight(FontWeight::SEMIBOLD)
                      .text_color(move || palette(dm.get()).text_primary),
                    )
                    .child(
                      text(move || format!("服务器：{}", server_url.get()))
                        .text_size(px(12.0))
                        .text_color(move || palette(dm.get()).text_muted),
                    ),
                ),
            )
            .child(
              view()
                .px_2()
                .py_1()
                .rounded(px(6.0))
                .bg(move || palette(dm.get()).success_wash)
                .child(
                  text("云端已连接")
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || palette(dm.get()).success),
                ),
            ),
        )
        .child(
          view()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(action_pill(
              "settings-change-avatar-btn",
              "更换头像",
              dm,
              move || {
                if avatar_busy.get_untracked() {
                  return;
                }
                if let Some(cb) = &on_up_av {
                  cb(Rc::new(move |res| match res {
                    Ok(()) => {
                      account_msg.set("头像已更新".into());
                      account_msg_err.set(false);
                    }
                    Err(e) => {
                      account_msg.set(e);
                      account_msg_err.set(true);
                    }
                  }));
                } else {
                  account_msg.set("当前环境不支持修改头像".into());
                  account_msg_err.set(true);
                }
              },
            ))
            .child(when(move || avatar_url.get().is_some(), {
              let del_cb = on_del_av.clone();
              move || {
                let dcb = del_cb.clone();
                danger_outline_btn(
                  "settings-remove-avatar-btn",
                  "移除头像",
                  dm,
                  move || {
                    if avatar_busy.get_untracked() {
                      return;
                    }
                    if let Some(cb) = &dcb {
                      cb(Rc::new(move |res| match res {
                        Ok(()) => {
                          account_msg.set("头像已移除".into());
                          account_msg_err.set(false);
                        }
                        Err(e) => {
                          account_msg.set(e);
                          account_msg_err.set(true);
                        }
                      }));
                    }
                  },
                )
              }
            }))
            .child(when(
              move || avatar_busy.get(),
              move || {
                text("正在上传头像…")
                  .text_size(px(12.0))
                  .text_color(move || palette(dm.get()).text_muted)
              },
            )),
        )
        .child(
          view()
            .px_3()
            .py_2()
            .rounded(px(6.0))
            .bg(move || palette(dm.get()).surface_base)
            .border_1()
            .border_color(move || palette(dm.get()).border_subtle)
            .child(
              text(move || cloud_status.get())
                .text_size(px(12.0))
                .text_color(move || palette(dm.get()).text_muted),
            ),
        )
        .child(
          view()
            .flex_row()
            .items_center()
            .gap_2()
            .child(primary_btn(
              "settings-sync-now-btn",
              "立即同步",
              dm,
              move || on_sync(),
            ))
            .child(danger_outline_btn(
              "settings-logout-btn",
              "退出登录",
              dm,
              move || {
                password_draft.set(String::new());
                on_logout();
              },
            )),
        ),
    )
    .child(
      setting_card(dm)
        .gap_3()
        .child(labeled_box(
          "显示名称",
          dm,
          view()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
              styled_input(dm)
                .test_id("settings-display-name-input")
                .placeholder("输入显示名称")
                .flex_1()
                .value(move || display_name_draft.get())
                .on_change(move |v: &str| display_name_draft.set(v.to_owned())),
            )
            .child(action_pill(
              "settings-save-profile-btn",
              "保存名称",
              dm,
              move || {
                let next = display_name_draft.get_untracked().trim().to_string();
                if next.is_empty() {
                  account_msg.set("显示名称不能为空".into());
                  account_msg_err.set(true);
                  return;
                }
                if let Some(cb) = &on_prof {
                  cb(
                    next,
                    Rc::new(move |res| match res {
                      Ok(()) => {
                        account_msg.set("已保存".into());
                        account_msg_err.set(false);
                      }
                      Err(e) => {
                        account_msg.set(e);
                        account_msg_err.set(true);
                      }
                    }),
                  );
                } else {
                  account_msg.set("需要连接云端账号后才能修改个人资料".into());
                  account_msg_err.set(true);
                }
              },
            )),
        ))
        .child(
          view()
            .gap_2()
            .pt_2()
            .border_t_1()
            .border_color(move || palette(dm.get()).border_subtle)
            .child(
              text("修改密码")
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || palette(dm.get()).text_primary),
            )
            .child(
              styled_input(dm)
                .test_id("settings-cur-password-input")
                .placeholder("当前密码")
                .masked(true)
                .w_full()
                .value(move || cur_pass_draft.get())
                .on_change(move |v: &str| cur_pass_draft.set(v.to_owned())),
            )
            .child(
              styled_input(dm)
                .test_id("settings-new-password-input")
                .placeholder("新密码（至少 8 位）")
                .masked(true)
                .w_full()
                .value(move || new_pass_draft.get())
                .on_change(move |v: &str| new_pass_draft.set(v.to_owned())),
            )
            .child(action_pill(
              "settings-change-password-btn",
              "修改密码",
              dm,
              move || {
                let np = new_pass_draft.get_untracked();
                if np.len() < 8 {
                  account_msg.set("新密码至少需要 8 个字符".into());
                  account_msg_err.set(true);
                  return;
                }
                if let Some(cb) = &on_pass {
                  cb(
                    cur_pass_draft.get_untracked(),
                    np,
                    Rc::new(move |res| match res {
                      Ok(()) => {
                        cur_pass_draft.set(String::new());
                        new_pass_draft.set(String::new());
                        account_msg.set("密码已修改，请重新登录所有设备".into());
                        account_msg_err.set(false);
                      }
                      Err(e) => {
                        account_msg.set(e);
                        account_msg_err.set(true);
                      }
                    }),
                  );
                } else {
                  account_msg.set("需要连接云端账号后才能修改密码".into());
                  account_msg_err.set(true);
                }
              },
            )),
        )
        .child(when(
          move || !account_msg.get().is_empty(),
          move || {
            text(move || account_msg.get())
              .text_size(px(12.0))
              .text_color(move || {
                let p = palette(dm.get());
                if account_msg_err.get() {
                  p.danger
                } else {
                  p.success
                }
              })
          },
        )),
    )
    .child(
      setting_card(dm)
        .gap_2()
        .child(
          view()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
              text("危险操作")
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || palette(dm.get()).danger),
            )
            .child(danger_outline_btn(
              "settings-delete-account-btn",
              "注销账号",
              dm,
              move || {
                delete_confirm_open.set(!delete_confirm_open.get_untracked());
              },
            )),
        )
        .child(when(
          move || delete_confirm_open.get(),
          move || {
            let del_cb = on_del.clone();
            view()
              .p_3()
              .rounded(px(6.0))
              .bg(move || palette(dm.get()).danger_wash)
              .gap_2()
              .child(
                text("此操作不可撤销，请输入当前密码确认永久注销账号：")
                  .text_size(px(12.0))
                  .text_color(move || palette(dm.get()).danger),
              )
              .child(
                view()
                  .flex_row()
                  .items_center()
                  .gap_2()
                  .child(
                    styled_input(dm)
                      .test_id("settings-delete-account-pass")
                      .placeholder("输入当前密码确认")
                      .masked(true)
                      .flex_1()
                      .value(move || delete_pass_draft.get())
                      .on_change(move |v: &str| delete_pass_draft.set(v.to_owned())),
                  )
                  .child(danger_solid_btn(
                    "settings-delete-account-confirm",
                    "确认注销",
                    dm,
                    move || {
                      if let Some(cb) = &del_cb {
                        cb(
                          delete_pass_draft.get_untracked(),
                          Rc::new(move |res| match res {
                            Ok(()) => {
                              delete_pass_draft.set(String::new());
                              delete_confirm_open.set(false);
                            }
                            Err(e) => {
                              account_msg.set(e);
                              account_msg_err.set(true);
                            }
                          }),
                        );
                      } else {
                        account_msg.set("需要连接云端账号后才能执行注销操作".into());
                        account_msg_err.set(true);
                      }
                    },
                  )),
              )
          },
        )),
    )
}

// ── Tab 3: API 令牌 ──────────────────────────────────────────────────────────

fn tokens_tab(
  props: Rc<SettingsViewProps>,
  name_draft: Signal<String>,
  write_draft: Signal<bool>,
  expiry_days: Signal<Option<u32>>,
  token_err: Signal<String>,
  created_secret: Signal<Option<String>>,
  confirm_revoke_id: Signal<Option<String>>,
) -> impl IntoElement {
  let dm = props.dark_mode;
  let tokens = props.tokens;
  let on_create = props.on_create_token.clone();
  let on_revoke = props.on_revoke_token.clone();

  view()
    .w_full()
    .gap_4()
    .child(
      text("用于 API、CLI 和定时备份的长期令牌。密钥只显示一次 —— 请当场复制。默认只读。")
        .text_size(px(12.5))
        .text_color(move || palette(dm.get()).text_muted),
    )
    .child(
      setting_card(dm)
        .gap_3()
        .child(labeled_box(
          "名称",
          dm,
          styled_input(dm)
            .test_id("settings-token-name-input")
            .placeholder("例如 backup")
            .w_full()
            .value(move || name_draft.get())
            .on_change(move |v: &str| name_draft.set(v.to_owned())),
        ))
        .child(
          view()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
              view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                  text("权限")
                    .text_size(px(12.5))
                    .text_color(move || palette(dm.get()).text_muted),
                )
                .child(
                  segment_group(dm)
                    .child(segment_btn(
                      "token-scope-read",
                      "只读",
                      move || !write_draft.get(),
                      dm,
                      move || write_draft.set(false),
                    ))
                    .child(segment_btn(
                      "token-scope-write",
                      "读写",
                      move || write_draft.get(),
                      dm,
                      move || write_draft.set(true),
                    )),
                ),
            )
            .child(
              view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                  text("有效期")
                    .text_size(px(12.5))
                    .text_color(move || palette(dm.get()).text_muted),
                )
                .child(
                  segment_group(dm)
                    .child(segment_btn(
                      "token-exp-never",
                      "永不",
                      move || expiry_days.get().is_none(),
                      dm,
                      move || expiry_days.set(None),
                    ))
                    .child(segment_btn(
                      "token-exp-30",
                      "30 天",
                      move || expiry_days.get() == Some(30),
                      dm,
                      move || expiry_days.set(Some(30)),
                    ))
                    .child(segment_btn(
                      "token-exp-90",
                      "90 天",
                      move || expiry_days.get() == Some(90),
                      dm,
                      move || expiry_days.set(Some(90)),
                    ))
                    .child(segment_btn(
                      "token-exp-365",
                      "365 天",
                      move || expiry_days.get() == Some(365),
                      dm,
                      move || expiry_days.set(Some(365)),
                    )),
                ),
            ),
        )
        .child(primary_btn(
          "settings-token-create-btn",
          "创建令牌",
          dm,
          move || {
            let name = name_draft.get_untracked().trim().to_string();
            if name.is_empty() {
              token_err.set("名称不能为空".into());
              return;
            }
            token_err.set(String::new());
            let (w, exp) = (write_draft.get_untracked(), expiry_days.get_untracked());
            if let Some(cb) = &on_create {
              cb(
                name,
                w,
                exp,
                Rc::new(move |res| match res {
                  Ok(sec) => {
                    name_draft.set(String::new());
                    write_draft.set(false);
                    created_secret.set(Some(sec));
                  }
                  Err(e) => token_err.set(e),
                }),
              );
            } else {
              token_err.set("请先登录云端账号后创建 API 令牌".into());
            }
          },
        ))
        .child(when(
          move || !token_err.get().is_empty(),
          move || {
            text(move || token_err.get())
              .text_size(px(12.0))
              .text_color(move || palette(dm.get()).danger)
          },
        )),
    )
    .child(when(
      move || created_secret.get().is_some(),
      move || {
        view()
          .test_id("settings-token-secret-box")
          .w_full()
          .p_4()
          .rounded(px(8.0))
          .bg(move || palette(dm.get()).success_wash)
          .border_1()
          .border_color(move || palette(dm.get()).success)
          .gap_2()
          .child(
            text("令牌已创建 · 立即复制 —— 密钥不会再次显示。")
              .text_size(px(12.5))
              .font_weight(FontWeight::MEDIUM)
              .text_color(move || palette(dm.get()).success),
          )
          .child(
            view()
              .w_full()
              .px_3()
              .py_2()
              .rounded(px(6.0))
              .bg(move || palette(dm.get()).surface_base)
              .border_1()
              .border_color(move || palette(dm.get()).border_normal)
              .child(
                text(move || created_secret.get().unwrap_or_default())
                  .text_size(px(12.5))
                  .font_family("Consolas")
                  .text_color(move || palette(dm.get()).text_primary),
              ),
          )
          .child(
            view()
              .flex_row()
              .gap_2()
              .child(action_pill(
                "settings-token-copy",
                "复制密钥",
                dm,
                move || {
                  if let Some(sec) = created_secret.get_untracked() {
                    drop(set_clipboard_text(sec));
                  }
                },
              ))
              .child(action_pill(
                "settings-token-done",
                "完成",
                dm,
                move || created_secret.set(None),
              )),
          )
      },
    ))
    .child(dynamic(move || {
      let list = tokens.get();
      let p = palette(dm.get());
      let confirming = confirm_revoke_id.get();
      if list.is_empty() {
        return setting_card(dm)
          .items_center()
          .py_6()
          .gap_1()
          .child(
            text("还没有令牌。")
              .text_size(px(13.5))
              .font_weight(FontWeight::MEDIUM)
              .text_color(p.text_primary),
          )
          .child(
            text("创建一个只读令牌，就能用 CLI 定时备份这个云端工作区的全部内容。")
              .text_size(px(12.0))
              .text_color(p.text_muted),
          );
      }
      let mut col = setting_card(dm).gap_2();
      for tok in list {
        let tid = tok.id.clone();
        let is_conf = confirming.as_deref() == Some(tid.as_str());
        let (tid_ask, tid_do, rcb) = (tid.clone(), tid.clone(), on_revoke.clone());
        col = col.child(
          view()
            .w_full()
            .py_2()
            .border_b_1()
            .border_color(p.border_subtle)
            .gap_2()
            .child(
              view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                  view()
                    .flex_1()
                    .gap_1()
                    .child(
                      view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                          text(if tok.name.is_empty() {
                            "(未命名)".into()
                          } else {
                            tok.name.clone()
                          })
                          .text_size(px(13.0))
                          .font_weight(FontWeight::MEDIUM)
                          .text_color(if tok.expired {
                            p.text_faint
                          } else {
                            p.text_primary
                          }),
                        )
                        .child(
                          view()
                            .px_2()
                            .py_1()
                            .rounded(px(6.0))
                            .bg(if tok.can_write {
                              p.warning_wash
                            } else {
                              p.surface_hover
                            })
                            .child(
                              text(if tok.can_write { "读写" } else { "只读" })
                                .text_size(px(11.0))
                                .text_color(if tok.can_write {
                                  p.warning
                                } else {
                                  p.text_muted
                                }),
                            ),
                        ),
                    )
                    .child(
                      text(format!(
                        "最近使用 {}  ·  过期 {}",
                        tok.last_used_label, tok.expires_label
                      ))
                      .text_size(px(11.5))
                      .text_color(p.text_faint),
                    ),
                )
                .child(danger_outline_btn(
                  "settings-token-revoke",
                  "吊销",
                  dm,
                  move || {
                    confirm_revoke_id.set(Some(tid_ask.clone()));
                  },
                )),
            )
            .child(when(
              move || is_conf,
              move || {
                let (rcb2, tdo2) = (rcb.clone(), tid_do.clone());
                inline_danger_confirm(
                  "使用这个令牌的脚本会立刻开始失败（401），不可撤销。",
                  "确认吊销",
                  dm,
                  move || confirm_revoke_id.set(None),
                  move || {
                    if let Some(cb) = &rcb2 {
                      cb(
                        tdo2.clone(),
                        Rc::new(move |res| {
                          if let Err(e) = res {
                            token_err.set(e);
                          }
                        }),
                      );
                    } else {
                      let mut next = tokens.get_untracked();
                      next.retain(|x| x.id != tdo2);
                      tokens.set(next);
                    }
                    confirm_revoke_id.set(None);
                  },
                )
              },
            )),
        );
      }
      col
    }))
}

mod primitives;
mod tabs_workspace;
use primitives::*;
use tabs_workspace::*;

#[cfg(test)]
mod tests;
