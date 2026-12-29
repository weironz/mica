//! 1:1 Settings Modal Dialog (`settings_shell.dart` + the settings tabs):
//! - Responsive `1120×840` shell (`max_w(94%)`, `max_h(92%)`)
//! - Full-width top header (`设置` + close `×`) spanning both panes
//! - Left `200px` warm-gray nav rail with 4 groups (`通用` / `账户` / `工作区` / `其他`)
//!   + tabs + pinned bottom `关于` footer behind a `1px` divider
//! - Right scrollable detail pane (`28px` padding, `24px w600` title, `13px` subtitle)
//! - [`SettingsViewProps`] + [`settings_modal_view_with_props`] entrypoint; legacy
//!   [`SettingsCallbacks`] wrap into props via [`SettingsViewProps::from_legacy`].

use crate::i18n::{t, text, tf, ui};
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
  pub workspace_ids: Option<Vec<String>>,
  pub workspace_scope_label: String,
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

  /// Account security hardening: TOTP 2FA & active signed-in device sessions.
  pub totp_status: Signal<crate::net::TotpStatus>,
  pub totp_setup: Signal<Option<crate::net::TotpSetup>>,
  pub active_sessions: Signal<Vec<crate::net::ActiveSession>>,
  pub on_start_totp_setup: Option<Rc<dyn Fn(SettingsResultCb)>>,
  pub on_verify_totp: Option<Rc<dyn Fn(String, SettingsResultCb)>>,
  pub on_disable_totp: Option<Rc<dyn Fn(String, String, SettingsResultCb)>>,
  pub on_revoke_session: Option<Rc<dyn Fn(String, SettingsResultCb)>>,
  pub on_refresh_sessions: Option<Rc<dyn Fn()>>,

  pub tokens: Signal<Vec<ApiTokenItem>>,
  /// Available cloud workspaces `(id, name)` for optional workspace-scoped PATs.
  pub token_workspaces: Signal<Vec<(String, String)>>,
  #[allow(clippy::type_complexity)]
  pub on_create_token:
    Option<Rc<dyn Fn(String, bool, Option<u32>, Option<Vec<String>>, SettingsStringCb)>>,
  #[allow(clippy::type_complexity)]
  pub on_update_token:
    Option<Rc<dyn Fn(String, String, bool, Option<Vec<String>>, SettingsResultCb)>>,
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
      totp_status: signal(crate::net::TotpStatus::default()),
      totp_setup: signal(None),
      active_sessions: signal(Vec::new()),
      on_start_totp_setup: None,
      on_verify_totp: None,
      on_disable_totp: None,
      on_revoke_session: None,
      on_refresh_sessions: None,
      tokens: signal(Vec::new()),
      token_workspaces: signal(Vec::new()),
      on_create_token: None,
      on_update_token: None,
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
    14 => t!("14 px · 紧凑").to_string(),
    EDITOR_FONT_PX_DEFAULT => tf!(
      "{EDITOR_FONT_PX_DEFAULT} px · 标准",
      "{EDITOR_FONT_PX_DEFAULT} px · Standard"
    ),
    18 => t!("18 px · 大").to_string(),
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
    t!("刚刚").to_string()
  } else if secs < 3600 {
    tf!("{} 分钟前", "{} min ago", secs / 60)
  } else if secs < 86_400 {
    tf!("{} 小时前", "{} h ago", secs / 3600)
  } else {
    tf!("{} 天前", "{} days ago", secs / 86_400)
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
  let token_scope_restricted = signal(false);
  let token_selected_workspaces: Signal<Vec<String>> = signal(Vec::new());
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
        .accessibility_label(ui("关闭设置弹窗"))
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
                .accessibility_label(ui("关闭设置"))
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
                          token_scope_restricted,
                          token_selected_workspaces,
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
        .accessibility_label(ui(zh))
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
      .accessibility_label(ui("关于 Mica"))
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
              .accessibility_label(ui("使用统计"))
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
            .accessibility_label(ui("关于 Mica"))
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
  let zh = crate::i18n::is_zh();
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
  let zh = crate::i18n::is_zh();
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
    .accessibility_label(ui(zh))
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

mod primitives;
mod tab_appearance;
mod tabs_account;
mod tabs_workspace;
use primitives::*;
use tab_appearance::*;
use tabs_account::*;
use tabs_workspace::*;

#[cfg(test)]
mod tests;
