//! Menus and palettes keep every row reachable when the window is short, and open
//! where they were asked for.

use nsh_core::geometry::{Bounds, Points, px, size};
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, windowed_root};

fn start(height: f32) -> Headless {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(height));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:sidebar-row-0").unwrap();
  app
}

fn bounds(app: &Headless, id: &str) -> Bounds<Points> {
  let nodes = app.screen().layout_nodes();
  let node = nodes.iter().find(|n| n.test_id.as_deref() == Some(id));
  node.unwrap_or_else(|| panic!("{id} laid out")).bounds
}

fn bottom(b: &Bounds<Points>) -> f32 {
  b.origin.y.0 + b.size.height.0
}

fn assert_inside_window(app: &Headless, id: &str, height: f32) {
  let b = bounds(app, id);
  assert!(
    b.origin.y.0 >= 0.0 && bottom(&b) <= height && b.size.height.0 > 100.0,
    "{id} leaves a {height}pt window: {b:?}"
  );
}

#[test]
fn regression_command_palette_shows_its_results() {
  for height in [360.0, 820.0] {
    let mut app = start(height);
    app.press_key("shift+mod+k").unwrap();
    app.wait_for("id:command-palette-list").unwrap();
    app.settle();
    let list = bounds(&app, "command-palette-list");
    assert!(
      list.size.height.0 > 150.0 && bottom(&list) <= height,
      "results are not visible in a {height}pt window: {list:?}"
    );
  }
}

#[test]
fn regression_command_palette_arrow_keys_choose_the_command() {
  let mut app = start(820.0);
  app.press_key("shift+mod+k").unwrap();
  app.wait_for("id:command-palette-input").unwrap();
  // The second command opens the template library.
  for key in ["down", "down", "up"] {
    app.press_key(key).unwrap();
  }
  app.submit("id:command-palette-input").unwrap();
  app.wait_for("id:template-picker-modal").unwrap();
}

#[test]
fn regression_context_menus_fit_a_short_window() {
  for height in [360.0, 620.0] {
    let mut app = start(height);
    // A folder's menu, the longest of the sidebar's.
    app.right_click("id:sidebar-row-0").unwrap();
    app.wait_for("id:sidebar-context-menu").unwrap();
    app.settle();
    assert_inside_window(&app, "sidebar-context-menu", height);
    app.press_key("escape").unwrap();
    app.settle();
    assert!(!app.screen().matches("id:sidebar-context-menu").unwrap());

    app.press("id:ed-breadcrumb-folder-0").unwrap();
    app.wait_for("id:overview-card-menu-0").unwrap();
    app.right_click("id:overview-card-0").unwrap();
    app.wait_for("id:overview-item-menu").unwrap();
    app.settle();
    assert_inside_window(&app, "overview-item-menu", height);
    // The last row still works, and a press beside the menu closes it.
    app.press("id:ov-ctx-delete").unwrap();
    app.settle();
    assert!(!app.screen().matches("id:overview-item-menu").unwrap());
    assert!(!app.screen().matches("id:overview-card-0").unwrap());
  }
}

#[test]
fn regression_workspace_row_menu_opens_beside_its_row() {
  let mut app = start(820.0);
  app.press("id:workspace-switcher-btn").unwrap();
  app.wait_for("id:ws-row-menu-0").unwrap();
  app.press("id:ws-row-menu-0").unwrap();
  app.wait_for("id:ws-row-action-menu").unwrap();
  app.settle();
  let button = bounds(&app, "ws-row-menu-0");
  let menu = bounds(&app, "ws-row-action-menu");
  assert!(
    (menu.origin.y.0 - bottom(&button)).abs() <= 8.0
      && (menu.origin.x.0 + menu.size.width.0 - button.origin.x.0 - button.size.width.0).abs()
        <= 8.0,
    "menu {menu:?} is away from its button {button:?}"
  );
  // Its own button closes it again.
  app.press("id:ws-row-menu-0").unwrap();
  app.settle();
  assert!(!app.screen().matches("id:ws-row-action-menu").unwrap());
}

#[test]
fn regression_workspace_switcher_keeps_its_actions_in_a_short_window() {
  let height = 420.0;
  let mut app = start(height);
  for i in 0..9 {
    app.press("id:workspace-switcher-btn").unwrap();
    app.wait_for("id:ws-create-trigger").unwrap();
    app.press("id:ws-create-trigger").unwrap();
    app.wait_for("id:ws-create-input").unwrap();
    app
      .type_text("id:ws-create-input", &format!("工作区 {i}"))
      .unwrap();
    app.press("id:ws-create-confirm").unwrap();
    app.settle();
  }
  app.press("id:workspace-switcher-btn").unwrap();
  app.wait_for("id:ws-create-trigger").unwrap();
  app.press("id:ws-import-toggle").unwrap();
  app.press("id:ws-create-trigger").unwrap();
  app.wait_for("id:ws-create-input").unwrap();
  app.settle();
  let popover = bounds(&app, "workspace-switcher-popover");
  for id in ["ws-create-confirm", "ws-import-zip", "ws-import-notion"] {
    let b = bounds(&app, id);
    assert!(
      bottom(&b) <= bottom(&popover) && bottom(&popover) <= height,
      "{id} {b:?} is cut off by the popover {popover:?}"
    );
  }
}

#[test]
fn regression_image_menu_fits_a_short_window() {
  let height = 420.0;
  let mut app = start(height);
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  let mut image = nsh_core::PasteEvent::default();
  image.text = "http://127.0.0.1:9/picture.png".to_string();
  app.paste("id:mica-editor-ime-sink", &image).unwrap();
  app.wait_for("id:image-card").unwrap();
  app.right_click("id:image-card").unwrap();
  app.wait_for("id:image-context-menu").unwrap();
  app.settle();
  assert_inside_window(&app, "image-context-menu", height);
  app.press("id:img-menu-delete").unwrap();
  app.settle();
  assert!(!app.screen().matches("id:image-card").unwrap());
}
