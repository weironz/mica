//! The synced document replaces the cached copy of a page shortly after it opens. With the
//! same content, the user keeps writing where they were (CAP-05-10). The real timing is
//! covered in a throttled browser: `e2e/input_keys.mjs`.

use std::rc::Rc;

use mica_rust::{editor_bridge::MicaDocumentBridge, editor_view::EditorHeaderProps};
use nsh_core::{
  geometry::{px, size},
  keymap::When,
  prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, windowed_root};

const CACHED: &str = "before\n\n\
  | a | b |\n| --- | --- |\n| abcdefgh | second |\n\n\
  ```rust\nfn main() {}\n```\n\n\
  $$\na\n$$\n\n```mermaid\ngraph LR\n```\n";

fn header() -> Rc<EditorHeaderProps> {
  let nothing: Rc<dyn Fn()> = Rc::new(|| {});
  Rc::new(EditorHeaderProps {
    workspace_name: signal(String::new()),
    folder_name: signal(String::new()),
    ancestor_folders: signal(Vec::new()),
    on_open_folder: Rc::new(|_| {}),
    page_title: signal("Synced".to_owned()),
    page_link_view_id: signal(None),
    page_address: Rc::new(|id| format!("/page/{id}")),
    markdown_outside: Rc::new(String::new),
    is_favorite: signal(false),
    right_panel_open: signal(false),
    show_sidebar_toggle: None,
    on_toggle_sidebar: None,
    on_toggle_right_panel: None,
    split_pane_open: None,
    on_toggle_split_pane: None,
    on_rename_title: Rc::new(|_| {}),
    on_title_focus_change: None,
    on_toggle_favorite: nothing.clone(),
    on_trash_page: nothing.clone(),
    on_export_markdown: nothing.clone(),
    on_export_html: nothing.clone(),
    on_export_word: nothing.clone(),
    on_save_snapshot: nothing.clone(),
    on_save_as_template: nothing.clone(),
    is_cloud_signed_in: signal(false),
    sync_phase: signal(mica_sync::SyncPhase::Offline),
    sync_badge: signal(String::new()),
    presence_users: signal(Vec::new()),
    show_format_bar: signal(true),
    show_page_title: signal(true),
    show_doc_info: signal(false),
    doc_info_label: signal(String::new()),
    show_properties: signal(false),
    comments_visible: signal(false),
    page_width: signal(880.0),
    ai_enabled: signal(false),
    on_toggle_full_width: nothing.clone(),
    on_share: nothing.clone(),
    on_toggle_comments: nothing.clone(),
    on_add_comment: nothing.clone(),
    on_toggle_properties: nothing.clone(),
    on_export_zip: nothing.clone(),
    on_export_pdf: nothing.clone(),
    on_import_markdown_picker: nothing.clone(),
    on_open_version_history: nothing.clone(),
    on_inline_ai: Rc::new(|_| {}),
    on_insert_image: nothing,
    image_ctx: mica_rust::image_blocks::ImageContext::offline_default(),
    property_panel_slot: None,
    backlinks_panel_slot: None,
  })
}

/// Shows the cached page. `f9` stands for the synced document arriving with the same
/// content, `f8` for one where another device changed the table.
#[component]
fn SyncedPageHarness() -> impl IntoElement {
  mica_rust::preview_render::init_preview_owner(Owner::current());
  let bridge = MicaDocumentBridge::from_markdown(CACHED);
  for (key, synced) in [
    ("f9", CACHED.to_owned()),
    ("f8", CACHED.replace("abcdefgh", "changed")),
  ] {
    let bridge = bridge.clone();
    on_key_with(
      key,
      KeyOptions {
        when: When::Always,
        for_focus: true,
        ..KeyOptions::default()
      },
      move |_| {
        let state = mica_editor::EditorSession::from_markdown(&synced)
          .doc()
          .encode_state();
        let before = bridge.block_ids();
        bridge.load_crdt_doc(&state, Some(7)).unwrap();
        assert!(before.iter().all(|id| !bridge.block_ids().contains(id)));
      },
    );
  }
  mica_rust::editor_view::editor_view(bridge, header(), signal(false))
}

fn start() -> Headless {
  let mut config = EngineConfig::new(windowed_root::<SyncedPageHarness>());
  config.viewport = size(px(1280.0), px(1400.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:table-cell-1-1-0").unwrap();
  app.settle();
  app
}

fn shows(app: &Headless, selector: &str) -> bool {
  app.screen().matches(selector).unwrap()
}

fn press(app: &mut Headless, keys: &[&str]) {
  for key in keys {
    app.press_key(key).unwrap();
    app.settle();
  }
}

#[test]
fn regression_table_cell_keeps_the_caret_when_the_synced_document_arrives() {
  for (keys, typed) in [
    // A plain caret at the start; a cell opened anew has it at the end.
    (&["home"][..], "#abcdefgh"),
    // "cdefgh" is selected, and typing replaces it.
    (&["end", "shift+home", "shift+right", "shift+right"], "ab#"),
  ] {
    let mut app = start();
    let input = "id:table-cell-input-1-1-0";
    app.press("id:table-cell-1-1-0").unwrap();
    app.wait_for(input).unwrap();
    press(&mut app, keys);
    press(&mut app, &["f9"]);
    assert!(shows(&app, input), "the cell is still being edited");
    app.type_text(input, "#").unwrap();
    app.settle();
    app.wait_for(typed).unwrap();
  }
}

#[test]
fn regression_selected_table_cells_stay_selected_when_the_synced_document_arrives() {
  let mut app = start();
  app.press("id:table-cell-1-1-0").unwrap();
  app.wait_for("id:table-cell-input-1-1-0").unwrap();
  // Cell text, then the whole table.
  press(&mut app, &["ctrl+a", "ctrl+a", "f9", "ctrl+c"]);
  let copied = app.screen().clipboard().expect("table copied").to_owned();
  assert!(
    copied.contains("abcdefgh") && copied.contains("second"),
    "{copied}"
  );
  assert!(!copied.contains("before"), "{copied}");
}

/// A cell whose text another device changed is no longer the one being edited.
#[test]
fn a_changed_table_cell_is_left_when_the_synced_document_arrives() {
  let mut app = start();
  app.press("id:table-cell-1-1-0").unwrap();
  app.wait_for("id:table-cell-input-1-1-0").unwrap();
  press(&mut app, &["f8"]);
  app.wait_for("changed").unwrap();
  assert!(!shows(&app, "id:table-cell-input-1-1-0"));
}

/// The text of a code block is written through the page's own caret.
#[test]
fn code_block_keeps_the_caret_when_the_synced_document_arrives() {
  let mut app = start();
  app.press("id:code-block-editor").unwrap();
  app.wait_for("id:mica-active-caret").unwrap();
  press(&mut app, &["home", "right", "right", "f9"]);
  app.wait_for("id:mica-active-caret").unwrap();
  app.type_text("id:mica-editor-ime-sink", "Z").unwrap();
  app.settle();
  app.wait_for("fnZ main() {}").unwrap();
}

/// Formulas and diagrams have their own input, drawn below the picture. That it keeps the
/// focus as well is covered in the browser.
#[test]
fn regression_open_sources_stay_open_when_the_synced_document_arrives() {
  let mut app = start();
  app.press("id:math-preview-btn").unwrap();
  press(&mut app, &["f9"]);
  assert!(shows(&app, "id:math-latex-input"));
  app.press("id:math-preview-btn").unwrap();
  press(&mut app, &["f9"]);
  assert!(!shows(&app, "id:math-latex-input"), "closed by the user");
}
