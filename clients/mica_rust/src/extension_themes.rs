//! Device themes are data-only extensions. The saved choice is a stable contribution
//! id. Theme data is always loaded from the active, verified package on this device.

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
  file: ThemeFile,
  light: MicaPalette,
  dark: MicaPalette,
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
    choices: signal(Vec::new()),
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
  let store = open_store().await?;
  let mut choices = Vec::new();
  let mut errors = Vec::new();
  for pkg in store.list().await?.into_iter().filter(|p| p.enabled) {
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
        choices.push(Rc::new(Choice {
          label: format!("{} · {}", pkg.name, c.id),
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
  for (role, value) in &v.colors {
    let color = rgba(value);
    match role.as_str() {
      "surface" => p.surface_base = color,
      "sidebar" => p.surface_raised = color,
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
    content = content
      .child(text(tr("扩展主题", "Extension themes")).text_color(palette(dm.get()).text_primary));
    for c in choices {
      let key = c.key.clone();
      let label = if preview.as_ref() == Some(&key) {
        format!("{} · {}", c.label, tr("试用中", "Preview"))
      } else if saved == key {
        format!("{} · {}", c.label, tr("已应用", "Applied"))
      } else {
        c.label.clone()
      };
      // IDs stay unique when two packages use the same local contribution ID.
      content = content.child(button_row(
        format!("theme-preview-{key}"),
        label,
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

fn button_row(
  id: String,
  label: String,
  dm: Signal<bool>,
  press: impl Fn() + 'static,
) -> impl IntoElement {
  nsh_base::button()
    .test_id(&id)
    .accessibility_label(label.clone())
    .on_press(press)
    .child(text(label).text_color(move || palette(dm.get()).text_primary))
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
            light: resolve(light_palette(), file.light.as_ref()),
            dark: resolve(dark_palette(), file.dark.as_ref()),
            file,
          })));
        };
        load(include_str!(
          "../../../examples/extensions/paper/themes/paper.json"
        ));
        let dark = crate::preview_render::mermaid_host_theme(true);
        assert_eq!(dark.canvas, "#27241F");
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
}
