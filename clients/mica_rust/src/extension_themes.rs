//! Device themes are data-only extensions. The saved choice is a stable contribution
//! id. Theme data is always loaded from the active, verified package on this device.

use crate::i18n::stored_label;
use crate::i18n::{t, text, ui};
use std::rc::Rc;

use mica_client::{
  extension_packages::current_platform,
  plugins::{
    manifest::ContributionKind,
    wire::{ThemeFile, ThemeVariant},
  },
  storage::VaultStore,
};
use nsh_core::{color::Rgba, prelude::*};

use crate::{
  extension_settings::{action, open_store},
  mica_theme::{MicaPalette, dark_palette, light_palette, palette, tr},
};

#[derive(Clone, PartialEq)]
struct Choice {
  key: String,
  label: String,
  subtitle: String,
  builtin: bool,
  swatch_bg: String,
  swatch_accent: String,
  file: ThemeFile,
  light: MicaPalette,
  dark: MicaPalette,
}

/// Active document theme typography & palette snapshot consumed by Word (`.docx`)
/// and Print/PDF HTML exports so exported files match the user's chosen preset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExportThemeProfile {
  pub bg_hex: String,
  pub text_hex: String,
  pub muted_hex: String,
  pub accent_hex: String,
  pub border_hex: String,
  pub code_bg_hex: String,
  pub quote_hex: String,
  pub table_header_hex: String,
  pub body_font_css: String,
  pub heading_font_css: String,
  pub code_font_css: String,
  pub docx_style: mica_docx::DocxThemeStyle,
}

impl Default for ExportThemeProfile {
  fn default() -> Self {
    Self {
      bg_hex: "#FFFFFF".into(),
      text_hex: "#37352F".into(),
      muted_hex: "#5F5E5B".into(),
      accent_hex: "#2563EB".into(),
      border_hex: "#E9E9E7".into(),
      code_bg_hex: "#F7F6F3".into(),
      quote_hex: "#D3D2CE".into(),
      table_header_hex: "#F4F4F1".into(),
      body_font_css:
        "-apple-system, BlinkMacSystemFont, \"Segoe UI\", \"PingFang SC\", \"Hiragino Sans GB\", \"Microsoft YaHei\", sans-serif"
          .into(),
      heading_font_css:
        "-apple-system, BlinkMacSystemFont, \"Segoe UI\", \"PingFang SC\", \"Hiragino Sans GB\", \"Microsoft YaHei\", sans-serif"
          .into(),
      code_font_css: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace".into(),
      docx_style: mica_docx::DocxThemeStyle::default(),
    }
  }
}

/// Resolve the active theme's export typography & light-mode print palette.
pub(crate) fn export_theme_profile() -> ExportThemeProfile {
  let Some(choice) = current() else {
    return ExportThemeProfile::default();
  };
  let mut prof = ExportThemeProfile::default();
  if let Some(light) = &choice.file.light {
    let get = |k: &str| light.colors.get(k).map(|c| c.as_str().to_string());
    if let Some(v) = get("surface") {
      prof.bg_hex = v;
    }
    if let Some(v) = get("text") {
      prof.text_hex = v.clone();
      prof.docx_style.text_color = v.trim_start_matches('#').to_ascii_uppercase();
    }
    if let Some(v) = get("text_muted") {
      prof.muted_hex = v.clone();
      prof.docx_style.quote_color = v.trim_start_matches('#').to_ascii_uppercase();
    }
    if let Some(v) = get("focus") {
      prof.accent_hex = v.clone();
      prof.docx_style.title_color = v.trim_start_matches('#').to_ascii_uppercase();
      prof.docx_style.heading_color = v.trim_start_matches('#').to_ascii_uppercase();
    }
    if let Some(v) = get("border") {
      prof.border_hex = v.clone();
      prof.docx_style.border_color = v.trim_start_matches('#').to_ascii_uppercase();
    }
    if let Some(v) = get("code_background") {
      prof.code_bg_hex = v.clone();
      prof.docx_style.code_bg = v.trim_start_matches('#').to_ascii_uppercase();
    }
    if let Some(v) = get("sidebar") {
      prof.table_header_hex = v.clone();
      prof.docx_style.table_header_bg = v.trim_start_matches('#').to_ascii_uppercase();
    }
    if let Some(v) = get("quote") {
      prof.quote_hex = v;
    }
  }
  let body_css = font_stack(false);
  if !body_css.is_empty() {
    prof.body_font_css = body_css.clone();
    if body_css.contains("serif") && !body_css.contains("sans-serif") {
      prof.docx_style.body_font_ascii = "Georgia".into();
      prof.docx_style.body_font_east_asia = "SimSun".into();
    } else if body_css.contains("monospace") || body_css.contains("Mono") {
      prof.docx_style.body_font_ascii = "Consolas".into();
      prof.docx_style.body_font_east_asia = "Microsoft YaHei".into();
    }
  }
  let heading_css = font_stack(true);
  if !heading_css.is_empty() {
    prof.heading_font_css = heading_css;
  }
  prof
}

/// 4 curated out-of-the-box reading & writing theme presets bundled directly in Mica.
fn builtin_choices() -> Vec<Rc<Choice>> {
  const PRESETS: &[(&str, &str, &str, &str, &str, &str)] = &[
    (
      "builtin/paper-serif",
      "纸质衬线 · Paper Serif",
      "温润羊皮纸底色 · 衬线长文沉浸阅读",
      "#FAF6EE",
      "#8C4F16",
      r##"{
        "light": {
          "colors": {
            "surface": "#FAF6EE",
            "sidebar": "#F1E9D8",
            "overlay": "#FFFDF7",
            "text": "#2B241D",
            "text_muted": "#665B4F",
            "border": "#D7CBB6",
            "focus": "#8C4F16",
            "selection": "#EED3A1",
            "link": "#2C5E8A",
            "quote": "#A07A48",
            "code_background": "#F2EAD9",
            "success": "#2F6B48",
            "error": "#A33128"
          },
          "syntax": {
            "keyword": "#7C2D57",
            "string": "#2E6A44",
            "comment": "#756757",
            "number": "#8C4F16",
            "function": "#254E7A",
            "punctuation": "#6D573F"
          }
        },
        "dark": {
          "colors": {
            "surface": "#23201B",
            "sidebar": "#2C2822",
            "overlay": "#353028",
            "text": "#F2E9D8",
            "text_muted": "#BFB39E",
            "border": "#5A5042",
            "focus": "#E9B86B",
            "selection": "#5B4A33",
            "link": "#8DC2EE",
            "quote": "#B59C73",
            "code_background": "#2D2821",
            "success": "#96D6A8",
            "error": "#FFA89E"
          },
          "syntax": {
            "keyword": "#EBA4C8",
            "string": "#A3D8A8",
            "comment": "#B8AC97",
            "number": "#E8C384",
            "function": "#9CC8FF",
            "punctuation": "#CDB28C"
          }
        },
        "body_fonts": ["Georgia", "Songti SC", "SimSun", "serif"],
        "heading_fonts": ["Georgia", "Songti SC", "SimSun", "serif"]
      }"##,
    ),
    (
      "builtin/nordic-minimal",
      "极简无衬线 · Nordic Minimal",
      "高对比冷白清透 · 现代产品文档排版",
      "#FFFFFF",
      "#2B5CE6",
      r##"{
        "light": {
          "colors": {
            "surface": "#FFFFFF",
            "sidebar": "#F5F7FA",
            "overlay": "#FFFFFF",
            "text": "#18202C",
            "text_muted": "#5C6878",
            "border": "#E2E8F0",
            "focus": "#2B5CE6",
            "selection": "#DBEAFE",
            "link": "#2B5CE6",
            "quote": "#94A3B8",
            "code_background": "#F4F6FA",
            "success": "#15803D",
            "error": "#DC2626"
          },
          "syntax": {
            "keyword": "#6D28D9",
            "string": "#0F766E",
            "comment": "#64748B",
            "number": "#C2410C",
            "function": "#1D4ED8",
            "punctuation": "#475569"
          }
        },
        "dark": {
          "colors": {
            "surface": "#14171D",
            "sidebar": "#1B1F27",
            "overlay": "#222732",
            "text": "#E6ECF5",
            "text_muted": "#94A3B8",
            "border": "#2E3545",
            "focus": "#6E9CFF",
            "selection": "#263B66",
            "link": "#7CA7FF",
            "quote": "#4B5563",
            "code_background": "#1B2029",
            "success": "#4ADE80",
            "error": "#F87171"
          },
          "syntax": {
            "keyword": "#C4B5FD",
            "string": "#5EEAD4",
            "comment": "#64748B",
            "number": "#FDBA74",
            "function": "#93C5FD",
            "punctuation": "#94A3B8"
          }
        },
        "body_fonts": ["Segoe UI", "PingFang SC", "Microsoft YaHei", "sans-serif"],
        "heading_fonts": ["Segoe UI", "PingFang SC", "Microsoft YaHei", "sans-serif"]
      }"##,
    ),
    (
      "builtin/tech-mono",
      "技术等宽 · Tech Mono",
      "柔和岩灰底色 · RFC 与代码设计文档专用",
      "#F6F8FA",
      "#0969DA",
      r##"{
        "light": {
          "colors": {
            "surface": "#F6F8FA",
            "sidebar": "#EDF1F5",
            "overlay": "#FFFFFF",
            "text": "#1F2328",
            "text_muted": "#59636E",
            "border": "#D0D7DE",
            "focus": "#0969DA",
            "selection": "#CFE4FF",
            "link": "#0969DA",
            "quote": "#6E7781",
            "code_background": "#EAEFF4",
            "success": "#1A7F37",
            "error": "#CF222E"
          },
          "syntax": {
            "keyword": "#CF222E",
            "string": "#0A3069",
            "comment": "#6E7781",
            "number": "#0550AE",
            "function": "#8250DF",
            "punctuation": "#24292F"
          }
        },
        "dark": {
          "colors": {
            "surface": "#0D1117",
            "sidebar": "#161B22",
            "overlay": "#1C2128",
            "text": "#E6EDF3",
            "text_muted": "#8B949E",
            "border": "#30363D",
            "focus": "#58A6FF",
            "selection": "#1F3B5C",
            "link": "#58A6FF",
            "quote": "#484F58",
            "code_background": "#161B22",
            "success": "#3FB950",
            "error": "#F85149"
          },
          "syntax": {
            "keyword": "#FF7B72",
            "string": "#A5D6FF",
            "comment": "#8B949E",
            "number": "#79C0FF",
            "function": "#D2A8FF",
            "punctuation": "#C9D1D9"
          }
        },
        "body_fonts": ["JetBrains Mono", "Cascadia Mono", "Consolas", "Microsoft YaHei", "monospace"],
        "heading_fonts": ["Segoe UI", "PingFang SC", "Microsoft YaHei", "sans-serif"]
      }"##,
    ),
    (
      "builtin/botanical-ink",
      "墨韵青绿 · Botanical Ink",
      "宣纸微青护眼底色 · 清雅沉静笔记风格",
      "#F4F7F5",
      "#236B52",
      r##"{
        "light": {
          "colors": {
            "surface": "#F4F7F5",
            "sidebar": "#E8EFEA",
            "overlay": "#FBFCFB",
            "text": "#1D2A24",
            "text_muted": "#51635B",
            "border": "#CDDAD2",
            "focus": "#236B52",
            "selection": "#C7E6D8",
            "link": "#1F6F5C",
            "quote": "#5F8F7B",
            "code_background": "#E9F0EC",
            "success": "#1E7A56",
            "error": "#B83B3B"
          },
          "syntax": {
            "keyword": "#7A3465",
            "string": "#1E6F50",
            "comment": "#5F7369",
            "number": "#9A5518",
            "function": "#235A8C",
            "punctuation": "#496055"
          }
        },
        "dark": {
          "colors": {
            "surface": "#161E1B",
            "sidebar": "#1D2723",
            "overlay": "#24302B",
            "text": "#E3EFE9",
            "text_muted": "#9BB2A7",
            "border": "#33463E",
            "focus": "#6AD0A6",
            "selection": "#244A3C",
            "link": "#74D9B0",
            "quote": "#4F7566",
            "code_background": "#1E2924",
            "success": "#6AD0A6",
            "error": "#F48A8A"
          },
          "syntax": {
            "keyword": "#E5A3D0",
            "string": "#8CE0B8",
            "comment": "#88A095",
            "number": "#E8BE82",
            "function": "#93C5FD",
            "punctuation": "#B0C7BC"
          }
        },
        "body_fonts": ["Georgia", "PingFang SC", "Microsoft YaHei", "serif"],
        "heading_fonts": ["Segoe UI", "PingFang SC", "Microsoft YaHei", "sans-serif"]
      }"##,
    ),
  ];

  PRESETS
    .iter()
    .map(|(key, label, subtitle, swatch_bg, swatch_accent, json)| {
      let file: ThemeFile = serde_json::from_str(json).expect("valid built-in theme preset JSON");
      Rc::new(Choice {
        key: (*key).to_string(),
        label: (*label).to_string(),
        subtitle: (*subtitle).to_string(),
        builtin: true,
        swatch_bg: (*swatch_bg).to_string(),
        swatch_accent: (*swatch_accent).to_string(),
        light: resolve(light_palette(), file.light.as_ref()),
        dark: resolve(dark_palette(), file.dark.as_ref()),
        file,
      })
    })
    .collect()
}

#[derive(Clone, Copy)]
pub(crate) struct Themes {
  choices: Signal<Vec<Rc<Choice>>>,
  saved: Signal<String>,
  preview: Signal<Option<String>>,
  active: Signal<Option<Rc<Choice>>>,
  errors: Signal<Vec<String>>,
  revision: Signal<u64>,
}

// Also used by pure exports. Each NSH engine owns its own theme signal.
fn current() -> Option<Rc<Choice>> {
  nsh_core::element::try_global::<Option<Rc<Choice>>>()?.get()
}

pub(crate) fn identity() -> Option<String> {
  current().map(|c| c.key.clone())
}

pub(crate) fn active_palette(dark: bool) -> Option<MicaPalette> {
  current().map(|c| if dark { c.dark } else { c.light })
}

pub(crate) fn role(dark: bool, role: &str) -> Option<String> {
  let choice = current()?;
  let variant = if dark {
    &choice.file.dark
  } else {
    &choice.file.light
  };
  variant
    .as_ref()?
    .colors
    .get(role)
    .map(|v| v.as_str().to_owned())
}

pub(crate) fn role_rgba(dark: bool, name: &str) -> Option<Rgba> {
  let choice = current()?;
  let variant = if dark {
    &choice.file.dark
  } else {
    &choice.file.light
  };
  variant.as_ref()?.colors.get(name).map(rgba)
}

pub(crate) fn font_stack(heading: bool) -> String {
  let Some(c) = current() else {
    return String::new();
  };
  let fonts = if heading && !c.file.heading_fonts.is_empty() {
    &c.file.heading_fonts
  } else {
    &c.file.body_fonts
  };
  fonts
    .iter()
    .filter(|f| !f.trim().is_empty() && !f.chars().any(char::is_control))
    .map(|f| match f.as_str() {
      "serif" | "sans-serif" | "monospace" | "system-ui" | "cursive" | "fantasy" => f.clone(),
      _ => format!("\"{}\"", f.replace('\\', "\\\\").replace('"', "\\\"")),
    })
    .collect::<Vec<_>>()
    .join(", ")
}

pub(crate) fn refresh() {
  if let Some(host) = use_context::<Themes>() {
    host.revision.update(|n| *n = n.wrapping_add(1));
  }
}

pub(crate) fn mount(vault: Rc<VaultStore>, settings_open: Signal<bool>) {
  let host = Themes {
    choices: signal(builtin_choices()),
    saved: signal(vault.get_pref("extensionTheme").unwrap_or_default()),
    preview: signal(None),
    active: global::<Option<Rc<Choice>>>(),
    errors: signal(Vec::new()),
    revision: signal(0),
  };
  provide_context(host);
  effect(move || {
    if !settings_open.get() {
      host.preview.set(None);
    }
  });
  let owner = Owner::current();
  effect(move || {
    let key = host.preview.get().unwrap_or_else(|| host.saved.get());
    let choice = host.choices.get().into_iter().find(|c| c.key == key);
    if choice != host.active.get_untracked() {
      crate::mica_theme::apply_extension_tokens(choice.as_ref().map(|c| &c.file));
      host.active.set(choice);
    }
  });
  let prefs = vault.clone();
  effect(move || {
    let key = host.saved.get();
    let _ = prefs.set_pref("extensionTheme", &key);
  });
  effect(move || {
    let revision = host.revision.get();
    owner.run(|| {
      spawn(async move {
        let result = load_choices().await;
        if host.revision.try_get() != Some(revision) {
          return;
        }
        match result {
          Ok((choices, errors)) => {
            let exists = |key: &str| choices.iter().any(|c| c.key == key);
            if host
              .preview
              .get_untracked()
              .is_some_and(|key| !exists(&key))
            {
              host.preview.set(None);
            }
            if !exists(&host.saved.get_untracked()) {
              host.saved.set(String::new());
            }
            host.choices.set(choices);
            host.errors.set(errors);
          }
          Err(error) => host.errors.set(vec![error]),
        }
      })
    });
  });
}

async fn load_choices() -> Result<(Vec<Rc<Choice>>, Vec<String>), String> {
  let mut choices = builtin_choices();
  let mut errors = Vec::new();
  let Ok(store) = open_store().await else {
    return Ok((choices, errors));
  };
  let Ok(pkgs) = store.list().await else {
    return Ok((choices, errors));
  };
  for pkg in pkgs.into_iter().filter(|p| p.enabled) {
    let manifest = match store.active_manifest(&pkg.id).await {
      Ok(manifest) => manifest,
      Err(error) => {
        errors.push(format!("{} · {error}", pkg.id));
        continue;
      }
    };
    for c in manifest.available_on(current_platform()) {
      if let ContributionKind::Theme { path } = &c.kind {
        let key = format!("{}/{}", pkg.id, c.id);
        let file =
          match store.resource(&pkg.id, path).await.and_then(|bytes| {
            serde_json::from_slice::<ThemeFile>(&bytes).map_err(|e| e.to_string())
          }) {
            Ok(file) => file,
            Err(err) => {
              errors.push(format!("{key} · {err}"));
              continue;
            }
          };
        let swatch_bg = file
          .light
          .as_ref()
          .and_then(|l| l.colors.get("surface"))
          .map(|c| c.as_str().to_string())
          .unwrap_or_else(|| "#FFFFFF".into());
        let swatch_accent = file
          .light
          .as_ref()
          .and_then(|l| l.colors.get("focus"))
          .map(|c| c.as_str().to_string())
          .unwrap_or_else(|| "#2563EB".into());
        choices.push(Rc::new(Choice {
          label: format!("{} · {}", pkg.name, c.id),
          subtitle: t!("扩展主题包").to_string(),
          builtin: false,
          swatch_bg,
          swatch_accent,
          key,
          light: resolve(light_palette(), file.light.as_ref()),
          dark: resolve(dark_palette(), file.dark.as_ref()),
          file,
        }));
      }
    }
  }
  Ok((choices, errors))
}

fn rgba(value: &mica_client::plugins::wire::Color) -> Rgba {
  value
    .as_str()
    .parse()
    .expect("protocol-validated sRGB color")
}

fn resolve(mut p: MicaPalette, variant: Option<&ThemeVariant>) -> MicaPalette {
  let Some(v) = variant else { return p };
  let mut surface_overridden = false;
  let mut sidebar_overridden = false;
  for (role, value) in &v.colors {
    let color = rgba(value);
    match role.as_str() {
      "surface" => {
        p.surface_base = color;
        surface_overridden = true;
      }
      "sidebar" => {
        p.surface_raised = color;
        sidebar_overridden = true;
      }
      "overlay" => p.surface_overlay = color,
      "text" => {
        p.text_primary = color;
        p.code_punctuation = color;
      }
      "text_muted" => p.text_muted = color,
      "border" => p.border_normal = color,
      "focus" => p.accent = color,
      "link" => p.link = color,
      "quote" => p.quote_bar = color,
      "code_background" => p.code_bg = color,
      "success" => p.success = color,
      "error" => p.danger = color,
      "selection" => {
        p.selection_bg = color;
        p.selection_hsla = color.into();
      }
      _ => {}
    }
  }
  if sidebar_overridden {
    p.table_header_bg = p.surface_raised;
  }
  if surface_overridden || sidebar_overridden {
    let blend = |a: f32, b: f32| a + (b - a) * 0.45;
    p.table_stripe_bg = Rgba {
      r: blend(p.surface_base.r, p.table_header_bg.r),
      g: blend(p.surface_base.g, p.table_header_bg.g),
      b: blend(p.surface_base.b, p.table_header_bg.b),
      a: 1.0,
    };
  }
  for (role, value) in &v.syntax {
    let color = rgba(value);
    match role.as_str() {
      "keyword" => p.code_keyword = color,
      "string" => p.code_string = color,
      "comment" => p.code_comment = color,
      "number" => p.code_number = color,
      "function" => p.code_function = color,
      "type" => p.code_type = Some(color),
      "punctuation" => p.code_punctuation = color,
      _ => {}
    }
  }
  p
}

pub(crate) fn watch_settings_tab(tab: Signal<u8>) {
  if let Some(host) = use_context::<Themes>() {
    effect(move || {
      if tab.get() != crate::settings_view::TAB_APPEARANCE {
        host.preview.set(None);
      }
    });
  }
}

pub(crate) fn panel(dm: Signal<bool>) -> impl IntoElement {
  let host = use_context::<Themes>();
  dynamic(move || {
    let mut content = view()
      .w_full()
      .flex_col()
      .gap_2()
      .test_id("appearance-extension-themes");
    let Some(host) = host else { return content };
    let saved = host.saved.get();
    let preview = host.preview.get();
    let choices = host.choices.get();
    content = content.child(
      text(tr(
        "文档主题预设与扩展主题",
        "Document theme presets & extensions",
      ))
      .text_color(palette(dm.get()).text_primary),
    );
    for c in choices {
      let key = c.key.clone();
      let is_preview = preview.as_ref() == Some(&key);
      let is_applied = saved == key;
      let label = if is_preview {
        format!("{} · {}", stored_label(&c.label), tr("试用中", "Preview"))
      } else if is_applied {
        format!("{} · {}", stored_label(&c.label), tr("已应用", "Applied"))
      } else {
        stored_label(&c.label)
      };
      // IDs stay unique when two packages use the same local contribution ID.
      content = content.child(theme_preset_row(
        format!("theme-preview-{key}"),
        label,
        stored_label(&c.subtitle),
        c.swatch_bg.clone(),
        c.swatch_accent.clone(),
        is_preview || is_applied,
        dm,
        move || host.preview.set(Some(key.clone())),
      ));
    }
    if let Some(key) = preview {
      content = content
        .child(action(
          "theme-apply",
          tr("应用主题", "Apply theme"),
          dm,
          move || {
            host.saved.set(key.clone());
            host.preview.set(None);
          },
        ))
        .child(action(
          "theme-cancel",
          tr("取消试用", "Cancel preview"),
          dm,
          move || host.preview.set(None),
        ));
    }
    if !saved.is_empty() || host.preview.get().is_some() {
      content = content.child(action(
        "theme-default",
        tr("恢复内置主题", "Restore default"),
        dm,
        move || {
          host.saved.set(String::new());
          host.preview.set(None);
        },
      ));
    }
    for error in host.errors.get() {
      content = content.child(text(error).text_color(palette(dm.get()).danger));
    }
    content
  })
}

#[allow(clippy::too_many_arguments)]
fn theme_preset_row(
  id: String,
  label: String,
  subtitle: String,
  swatch_bg: String,
  swatch_accent: String,
  selected: bool,
  dm: Signal<bool>,
  press: impl Fn() + 'static,
) -> impl IntoElement {
  let bg_rgba: Rgba = swatch_bg.parse().unwrap_or(light_palette().surface_base);
  let accent_rgba: Rgba = swatch_accent.parse().unwrap_or(light_palette().accent);
  nsh_base::button()
    .test_id(&id)
    .accessibility_label(ui(label.clone()))
    .w_full()
    .px(nsh_core::geometry::px(10.0))
    .py(nsh_core::geometry::px(8.0))
    .rounded(nsh_core::geometry::px(8.0))
    .border_1()
    .border_color(move || {
      let p = palette(dm.get());
      if selected { p.accent } else { p.border_subtle }
    })
    .bg(move || {
      let p = palette(dm.get());
      if selected {
        p.accent_soft
      } else {
        p.surface_raised
      }
    })
    .on_press(press)
    .child(
      view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(nsh_core::geometry::px(10.0))
        .child(
          view()
            .w(nsh_core::geometry::px(28.0))
            .h(nsh_core::geometry::px(22.0))
            .rounded(nsh_core::geometry::px(5.0))
            .border_1()
            .border_color(move || palette(dm.get()).border_normal)
            .bg(bg_rgba)
            .items_center()
            .justify_center()
            .child(
              view()
                .w(nsh_core::geometry::px(10.0))
                .h(nsh_core::geometry::px(10.0))
                .rounded(nsh_core::geometry::px(5.0))
                .bg(accent_rgba),
            ),
        )
        .child(
          view()
            .flex_1()
            .flex_col()
            .gap(nsh_core::geometry::px(2.0))
            .child(
              text(label)
                .text_size(nsh_core::geometry::px(13.0))
                .text_color(move || palette(dm.get()).text_primary),
            )
            .child(
              text(subtitle)
                .text_size(nsh_core::geometry::px(11.0))
                .text_color(move || palette(dm.get()).text_muted),
            ),
        ),
    )
}

#[cfg(test)]
mod tests {
  use super::*;
  use nsh_engine::EngineConfig;
  use nsh_testing::{Headless, windowed_root};

  #[test]
  fn incomplete_and_invalid_variants() {
    let partial: ThemeFile =
      serde_json::from_str(r##"{"light":{"colors":{"text":"#112233","future":"#334455"}}}"##)
        .unwrap();
    let p = resolve(light_palette(), partial.light.as_ref());
    assert_eq!(p.text_primary, "#112233".parse().unwrap());
    assert_eq!(p.surface_raised, light_palette().surface_raised);
    assert!(resolve(dark_palette(), partial.dark.as_ref()) == dark_palette());
    assert!(
      serde_json::from_str::<ThemeFile>(r##"{"light":{"colors":{"text":"#wrong"}}}"##).is_err()
    );
  }

  #[test]
  fn same_diagram_repaints_with_theme_and_preserves_board_object_color() {
    struct Probe;
    impl Component for Probe {
      type Props = ();
      type Event = NoEvent;
      fn view(_: (), _: Scope<NoEvent>) -> impl IntoElement {
        let host = global::<Option<Rc<Choice>>>();
        let mut board = mica_board::BoardSnapshot::template_whiteboard();
        board.nodes[0].style.fill = "#C73399".into();
        let json = board.to_compact_json();
        let source = "flowchart TD\n  A --> B";
        let standard =
          crate::preview_render::render_mermaid_cached(source, false).expect("default diagram");
        let load = |src: &str| {
          let file: ThemeFile = serde_json::from_str(src).unwrap();
          host.set(Some(Rc::new(Choice {
            key: "theme".into(),
            label: "test".into(),
            subtitle: "test".into(),
            builtin: false,
            swatch_bg: "#FAF6EE".into(),
            swatch_accent: "#8C4F16".into(),
            light: resolve(light_palette(), file.light.as_ref()),
            dark: resolve(dark_palette(), file.dark.as_ref()),
            file,
          })));
        };
        load(include_str!(
          "../../../examples/extensions/paper/themes/paper.json"
        ));
        let dark = crate::preview_render::mermaid_host_theme(true);
        assert_eq!(dark.canvas, "#312D27"); // the card behind the diagram
        assert_eq!(dark.surface, "#27241F");
        assert_eq!(font_stack(true), "\"Segoe UI\", sans-serif");
        let paper = crate::preview_render::render_mermaid_cached(source, false).unwrap();
        assert_ne!(paper, standard);
        let paper_board = crate::atomic_blocks::board_svg_theme(false);
        let svg = mica_board::render_board_json_svg(&json, Some(&paper_board)).unwrap();
        assert!(svg.contains("#F8F3E7") && svg.contains("#C73399"));
        load(include_str!(
          "../../../examples/extensions/paper/themes/contrast.json"
        ));
        assert_ne!(
          crate::preview_render::render_mermaid_cached(source, false).unwrap(),
          paper
        );
        let p = palette(true);
        assert_ne!(p.accent, p.selection_bg);
        assert_ne!(p.danger, p.surface_base);
        host.set(None);
        assert_eq!(
          crate::preview_render::render_mermaid_cached(source, false).unwrap(),
          standard
        );
        text("theme mapping verified")
      }
    }
    let mut ui = Headless::start(EngineConfig::new(windowed_root::<Probe>())).unwrap();
    ui.wait_for("theme mapping verified").unwrap();
  }

  #[test]
  fn builtin_theme_presets_are_valid_distinct_and_drive_export_profiles() {
    let presets = builtin_choices();
    assert_eq!(presets.len(), 4);
    let keys: Vec<&str> = presets.iter().map(|c| c.key.as_str()).collect();
    assert_eq!(
      keys,
      vec![
        "builtin/paper-serif",
        "builtin/nordic-minimal",
        "builtin/tech-mono",
        "builtin/botanical-ink",
      ]
    );
    for c in &presets {
      assert!(c.builtin);
      assert!(c.file.light.is_some() && c.file.dark.is_some());
      assert_ne!(c.light.surface_base, c.dark.surface_base);
    }
  }
}
