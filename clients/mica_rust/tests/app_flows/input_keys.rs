//! Keys a native input uses itself (arrows, Home/End, Delete, Escape, `Ctrl+B`…) never reach
//! `on_key_down`; every surface that reacts to them binds shortcuts or uses `on_key_press`.
//! Search, the template library and table cells are covered in a real browser, where the
//! field withholds keys this harness reports: `e2e/input_keys.mjs`.

use nsh_core::geometry::{px, size};
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, windowed_root};

fn start() -> Headless {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:new-page-btn").unwrap();
  app
}

fn press(app: &mut Headless, keys: &[&str]) {
  for key in keys {
    app.press_key(key).unwrap();
  }
  app.settle();
}

#[test]
fn regression_split_pane_editor_answers_navigation_and_editing_keys() {
  let mut app = start();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  let mut paste = nsh_core::PasteEvent::default();
  paste.text = "alpha\n\nbravo\n\ncharlie".into();
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app.wait_for("charlie").unwrap();
  app.press("id:toggle-split-pane-btn").unwrap();
  app.press("id:split-pane-rich-toggle-btn").unwrap();
  app.wait_for("id:split-ed-root >> text:charlie").unwrap();

  // Focusing the sink puts the caret at the start of the page.
  let typed = |app: &mut Headless, text: &str| {
    app.type_text("id:split-ed-ime-sink", text).unwrap();
    app.settle();
  };
  let shows = |app: &mut Headless, text: &str| {
    app
      .wait_for(&format!("id:split-ed-root >> text:{text}"))
      .unwrap();
  };
  typed(&mut app, "1");
  shows(&mut app, "1alpha");
  press(&mut app, &["end"]);
  typed(&mut app, "2");
  shows(&mut app, "1alpha2");
  press(&mut app, &["home", "delete", "right"]);
  typed(&mut app, "3");
  shows(&mut app, "a3lpha2");
  press(&mut app, &["ctrl+z"]);
  assert!(
    !app
      .screen()
      .matches("id:split-ed-root >> text:a3lpha2")
      .unwrap(),
    "undo"
  );
  press(&mut app, &["ctrl+y"]);
  shows(&mut app, "a3lpha2");
  press(&mut app, &["ctrl+a"]);
  typed(&mut app, "4");
  shows(&mut app, "4");
  assert!(
    !app
      .screen()
      .matches("id:split-ed-root >> text:bravo")
      .unwrap(),
    "select all covers the page"
  );
}

#[test]
fn regression_split_pane_editor_keeps_the_structure_of_a_paste() {
  let mut app = start();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  app.press("id:toggle-split-pane-btn").unwrap();
  app.press("id:split-pane-rich-toggle-btn").unwrap();
  app.wait_for("id:split-ed-ime-sink").unwrap();

  let mut paste = nsh_core::PasteEvent::default();
  paste.text = "alpha\n\n- bravo\n- charlie\n\n| c1 | c2 |\n| --- | --- |\n| v1 | v2 |".into();
  app.paste("id:split-ed-ime-sink", &paste).unwrap();
  // Both panes show the page: the paste keeps its blocks and reaches the main editor.
  for block in ["alpha", "bravo", "charlie"] {
    app
      .wait_for(&format!("id:split-ed-root >> text:{block}"))
      .unwrap();
  }
  app
    .wait_for("id:split-ed-root >> id:node-view-table")
    .unwrap();
  app
    .wait_for("id:split-left-pane >> id:node-view-table")
    .unwrap();
}

/// Real platforms take the focus off a field in more ways than this harness does:
/// `e2e/focus_return.mjs` covers those.
#[test]
fn regression_the_caret_comes_back_after_a_dialog_closes() {
  let mut app = start();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  app.type_text("id:mica-editor-ime-sink", "ab").unwrap();
  app.wait_for("id:mica-active-caret").unwrap();
  for (open, dialog) in [
    ("ctrl+shift+f", "id:search-modal-backdrop"),
    ("ctrl+k", "id:command-palette-modal"),
  ] {
    press(&mut app, &[open]);
    app.wait_for(dialog).unwrap();
    press(&mut app, &["escape"]);
    assert!(!app.shows(dialog));
    // Shown only while the page's text has the focus.
    app.wait_for("id:mica-active-caret").unwrap();
  }
}
