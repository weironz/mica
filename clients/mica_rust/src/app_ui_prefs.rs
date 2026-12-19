//! Persisted editor/UI preferences & ambient [`UiAppearance`] initialization.
//!
//! Extracted from `lib.rs` so startup preference hydration, reactive
//! `VaultStore` write-back, and viewport-clamped page-width tracking live in
//! one cohesive module.

use std::{cell::Cell, rc::Rc};

use nsh_core::prelude::*;

use crate::{
  extension_themes, mica_theme, page_width, settings_view,
  startup_prefs::{self, DefaultPageChoice, StartupBehavior},
  storage::VaultStore,
  zoom_controller::ZoomController,
};

pub(crate) struct AppUiPrefsInit {
  pub(crate) vault: Rc<VaultStore>,
  pub(crate) init_page_width: f32,
  pub(crate) init_show_format_bar: bool,
  pub(crate) init_show_page_title: bool,
  pub(crate) init_dark: bool,
  pub(crate) init_locale_zh: bool,
  pub(crate) viewport_width: Signal<f32>,
  pub(crate) is_narrow: Memo<bool>,
  pub(crate) sidebar_open: Signal<bool>,
  pub(crate) sidebar_width: Signal<f32>,
  pub(crate) right_panel_open: Signal<bool>,
  pub(crate) right_panel_width: Signal<f32>,
  pub(crate) settings_modal_open: Signal<bool>,
}

pub(crate) struct AppUiPrefs {
  pub(crate) page_width_sig: Signal<f32>,
  pub(crate) page_width_px_sig: Signal<u32>,
  pub(crate) last_non_full_page_width: Rc<Cell<u32>>,
  pub(crate) editor_available_width_px: Signal<u32>,
  pub(crate) show_format_bar: Signal<bool>,
  pub(crate) reading_mode: Signal<bool>,
  pub(crate) show_page_title: Signal<bool>,
  pub(crate) show_doc_info: Signal<bool>,
  pub(crate) show_properties: Signal<bool>,
  pub(crate) ai_enabled: Signal<bool>,
  pub(crate) rehost_images_sig: Signal<bool>,
  pub(crate) startup_behavior_sig: Signal<StartupBehavior>,
  pub(crate) default_page_sig: Signal<DefaultPageChoice>,
  pub(crate) dark_mode: Signal<bool>,
  pub(crate) locale_zh: Signal<bool>,
  pub(crate) follow_system_accent: Signal<bool>,
  pub(crate) ui_font_scale_sig: Signal<settings_view::UiFontScale>,
  pub(crate) editor_font_px_sig: Signal<u32>,
  pub(crate) editor_font_family_sig: Signal<settings_view::EditorFontFamily>,
  pub(crate) editor_line_height_sig: Signal<settings_view::EditorLineHeight>,
  pub(crate) editor_para_spacing_sig: Signal<settings_view::EditorParagraphSpacing>,
  pub(crate) outline_dock_sig: Signal<settings_view::OutlineDockPosition>,
  pub(crate) zoom_ctrl: ZoomController,
}

pub(crate) fn init_app_ui_prefs(init: AppUiPrefsInit) -> AppUiPrefs {
  let AppUiPrefsInit {
    vault,
    init_page_width,
    init_show_format_bar,
    init_show_page_title,
    init_dark,
    init_locale_zh,
    viewport_width,
    is_narrow,
    sidebar_open,
    sidebar_width,
    right_panel_open,
    right_panel_width,
    settings_modal_open,
  } = init;

  let page_width_sig = signal(init_page_width);
  let page_width_px_sig = signal(init_page_width.round() as u32);
  let last_non_full_page_width =
    Rc::new(Cell::new(if page_width::is_full_width(init_page_width) {
      settings_view::PAGE_WIDTH_DEFAULT
    } else {
      (init_page_width.round() as u32).clamp(
        page_width::PAGE_WIDTH_MIN as u32,
        page_width::PAGE_WIDTH_CUSTOM_MAX,
      )
    }));
  let editor_available_width_px = signal(0u32);
  let show_format_bar = signal(init_show_format_bar);
  let reading_mode = signal(vault.bool_pref("readingMode", false));
  let show_page_title = signal(init_show_page_title);
  let show_doc_info = signal(vault.bool_pref("showDocInfo", false));
  let show_properties = signal(false);
  let ai_enabled = signal(vault.bool_pref("aiEnabled", true));
  let rehost_images_sig = signal(vault.bool_pref("rehostImages", true));
  let startup_behavior_sig = signal(startup_prefs::load_startup_behavior(&vault));
  let default_page_sig = signal(startup_prefs::load_default_page(&vault));
  let dark_mode = signal(init_dark);
  let locale_zh = signal(init_locale_zh);
  let follow_system_accent = signal(vault.bool_pref("followSystemAccent", false));
  mica_theme::set_follow_system_accent(follow_system_accent.get_untracked());
  effect(move || {
    mica_theme::set_follow_system_accent(follow_system_accent.get());
  });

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
  let init_editor_line_height =
    settings_view::EditorLineHeight::from_pref(vault.get_pref("editorLineHeight").as_deref());
  let init_editor_para_spacing = settings_view::EditorParagraphSpacing::from_pref(
    vault.get_pref("editorParagraphSpacing").as_deref(),
  );
  let init_outline_dock =
    settings_view::OutlineDockPosition::from_pref(vault.get_pref("outlineDock").as_deref());
  let editor_line_height_sig = signal(init_editor_line_height);
  let editor_line_height_f32_sig = signal(init_editor_line_height.multiplier());
  let editor_para_spacing_sig = signal(init_editor_para_spacing);
  let editor_para_spacing_f32_sig = signal(init_editor_para_spacing.scale());
  let outline_dock_sig = signal(init_outline_dock);

  let zoom_ctrl = ZoomController::new(vault.clone());
  extension_themes::mount(vault.clone(), settings_modal_open);
  provide_context(mica_theme::UiAppearance {
    ui_scale: ui_scale_f32_sig,
    zoom_factor: zoom_ctrl.factor,
    editor_font_px: editor_font_px_sig,
    editor_font_family: editor_font_css_sig,
    editor_line_height: editor_line_height_f32_sig,
    editor_paragraph_spacing: editor_para_spacing_f32_sig,
    locale_zh,
    follow_system_accent,
  });

  {
    let v_lh = vault.clone();
    effect(move || {
      let lh = editor_line_height_sig.get();
      editor_line_height_f32_sig.set(lh.multiplier());
      let _ = v_lh.set_pref("editorLineHeight", lh.pref_key());
    });
  }
  {
    let v_ps = vault.clone();
    effect(move || {
      let ps = editor_para_spacing_sig.get();
      editor_para_spacing_f32_sig.set(ps.scale());
      let _ = v_ps.set_pref("editorParagraphSpacing", ps.pref_key());
    });
  }
  {
    let v_od = vault.clone();
    effect(move || {
      let od = outline_dock_sig.get();
      let _ = v_od.set_pref("outlineDock", od.pref_key());
      match od {
        settings_view::OutlineDockPosition::Off => right_panel_open.set(false),
        settings_view::OutlineDockPosition::Left => right_panel_open.set(true),
        settings_view::OutlineDockPosition::Right => {}
      }
    });
  }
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
  for (key, sig) in [
    ("showFormatBar", show_format_bar),
    ("readingMode", reading_mode),
    ("showPageTitle", show_page_title),
    ("showDocInfo", show_doc_info),
    ("aiEnabled", ai_enabled),
    ("rehostImages", rehost_images_sig),
    ("followSystemAccent", follow_system_accent),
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

  AppUiPrefs {
    page_width_sig,
    page_width_px_sig,
    last_non_full_page_width,
    editor_available_width_px,
    show_format_bar,
    reading_mode,
    show_page_title,
    show_doc_info,
    show_properties,
    ai_enabled,
    rehost_images_sig,
    startup_behavior_sig,
    default_page_sig,
    dark_mode,
    locale_zh,
    follow_system_accent,
    ui_font_scale_sig,
    editor_font_px_sig,
    editor_font_family_sig,
    editor_line_height_sig,
    editor_para_spacing_sig,
    outline_dock_sig,
    zoom_ctrl,
  }
}
