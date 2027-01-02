use nsh_core::geometry::{px, size};
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, windowed_root};

#[test]
fn rich_editor_keyboard_enter_ctrl_a_and_editable_code_block() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  // Create a clean blank page so we test real typing from scratch
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();

  // 1. Real typing + Enter key splits into a new block and continues typing
  app.type_text("id:mica-rich-editor", "First line").unwrap();
  app.wait_for("First line").unwrap();
  app.press_key("enter").unwrap();
  app.type_text("id:mica-rich-editor", "Second line").unwrap();
  app.wait_for("Second line").unwrap();
  assert!(
    app
      .screen()
      .texts()
      .iter()
      .any(|t| t.contains("First line")),
    "First line must still exist after Enter: {:?}",
    app.screen().texts()
  );

  // 2. Real Ctrl+A selects all blocks across the document; typing replaces everything
  app.press_key("ctrl+a").unwrap();
  app
    .type_text("id:mica-rich-editor", "Replaced body")
    .unwrap();
  app.wait_for("Replaced body").unwrap();
  assert!(
    !app
      .screen()
      .texts()
      .iter()
      .any(|t| t.contains("First line")),
    "Ctrl+A + typing must replace previous lines: {:?}",
    app.screen().texts()
  );

  // 3. Insert an editable code block: unified native mica-editor pipeline receives
  //    multi-line code + Enter directly via `mica-editor-ime-sink` with zero extra click!
  app.press("id:ed-slash-open").unwrap();
  app.wait_for("id:slash-code").unwrap();
  app.press("id:slash-code").unwrap();
  app.wait_for("输入代码...").unwrap();
  app
    .type_text("id:mica-editor-ime-sink", "let x = 42;")
    .unwrap();
  app.wait_for("let x = 42;").unwrap();
  app.press_key("enter").unwrap();
  app
    .type_text("id:mica-editor-ime-sink", "let y = 99;")
    .unwrap();
  app.wait_for("let x = 42;\nlet y = 99;").unwrap();

  // 4. Right sidebar version history: save snapshot, then click Restore
  app.press("id:open-settings-btn").unwrap();
  app.press("id:settings-tab-data").unwrap();
  app.press("id:settings-save-snapshot").unwrap();
  app.wait_for("版本快照已保存（共 2 个）").unwrap();
  app.press("id:settings-close-btn").unwrap();

  app.press("id:toggle-right-panel-btn").unwrap();
  app.wait_for("id:restore-snapshot-0").unwrap();
  app.press("id:restore-snapshot-0").unwrap();
  app.wait_for("Replaced body").unwrap();
}

#[test]
fn virtualized_editor_code_overlay_mermaid_lightbox_and_page_switch() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  // 1. Switch to a brand-new page and verify zero stale blocks leak from previous page.
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  app
    .type_text("id:mica-rich-editor", "Single layer quote text")
    .unwrap();
  app.wait_for("Single layer quote text").unwrap();
  app.press("id:ed-quote").unwrap();

  // 2. Insert a code block, type Mermaid syntax, switch language via top-level `overlay()`
  //    picker (`code-lang-btn` -> `code-lang-picker` -> `code-lang-mermaid`), then click
  //    the rendered Mermaid diagram to open the fullscreen zoom Lightbox modal!
  app.press("id:ed-slash-open").unwrap();
  app.wait_for("id:slash-code").unwrap();
  app.press("id:slash-code").unwrap();
  app.wait_for("输入代码...").unwrap();
  app
    .type_text("id:mica-editor-ime-sink", "graph LR\n  A[Start] --> B[End]")
    .unwrap();
  app.wait_for("id:code-lang-btn").unwrap();
  {
    let nodes = app.screen().layout_nodes();
    let tb = nodes
      .iter()
      .find(|n| n.test_id.as_deref() == Some("code-block-toolbar"))
      .expect("code-block-toolbar visible while editing")
      .bounds;
    let card = nodes
      .iter()
      .find(|n| n.test_id.as_deref() == Some("code-block-card"))
      .expect("code-block-card laid out")
      .bounds;
    let scroll = nodes
      .iter()
      .find(|n| n.test_id.as_deref() == Some("code-block-scroll"))
      .expect("code-block-scroll laid out")
      .bounds;
    assert!(
      tb.origin.y.0 + tb.size.height.0 <= card.origin.y.0 + 0.5,
      "code-block-toolbar must sit outside above the shaded code card (toolbar={tb:?}, card={card:?})"
    );
    assert!(
      tb.origin.y.0 + tb.size.height.0 <= scroll.origin.y.0,
      "code-block-toolbar must not overlap code-block-scroll (toolbar={tb:?}, scroll={scroll:?})"
    );
    let tb_right = tb.origin.x.0 + tb.size.width.0;
    let card_right = card.origin.x.0 + card.size.width.0;
    assert!(
      (tb_right - card_right).abs() <= 1.5,
      "code-block-toolbar right edge should align flush with code card right edge (tb_right={tb_right}, card_right={card_right})"
    );
  }
  app.press("id:code-lang-btn").unwrap();
  app.wait_for("id:code-lang-picker").unwrap();
  app.type_text("id:code-lang-search", "mermaid").unwrap();
  app.wait_for("id:code-lang-mermaid").unwrap();
  app.press("id:code-lang-mermaid").unwrap();

  // Mermaid preview renders and clicking it opens floating zoom/pan Lightbox dialog
  app.wait_for("id:mermaid-preview-btn").unwrap();
  app.press("id:mermaid-preview-btn").unwrap();
  app.wait_for("id:mica-lightbox-modal").unwrap();
  app.wait_for("id:lightbox-pan-stage").unwrap();
  app.wait_for("id:lightbox-close-btn").unwrap();
  app.wait_for("100%").unwrap();
  app.press("id:lightbox-zoom-in").unwrap();
  app.wait_for("125%").unwrap();
  app.press("id:lightbox-zoom-reset").unwrap();
  app.wait_for("100%").unwrap();
  app.press("id:lightbox-close-btn").unwrap();
  app
    .wait_for_gone(
      "id:mica-lightbox-modal",
      std::time::Duration::from_millis(500),
    )
    .unwrap();
}

/// Every change rebuilt the block, which closed the editor being typed in.
#[test]
fn regression_formula_and_mermaid_source_editors_stay_open_while_typing() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  app.press("id:ed-slash-open").unwrap();
  app.press("id:slash-math").unwrap();
  app.press("id:math-preview-btn").unwrap();
  app.type_text("id:math-latex-input", "x^2+y").unwrap();
  app.settle();
  app
    .wait_for("text:E = mc^2x^2+y")
    .expect("the formula editor keeps every key");

  app.press("id:new-page-btn").unwrap();
  app.press("id:ed-slash-open").unwrap();
  app.press("id:slash-code").unwrap();
  app
    .type_text("id:mica-editor-ime-sink", "graph LR")
    .unwrap();
  app.press("id:code-lang-btn").unwrap();
  app.type_text("id:code-lang-search", "mermaid").unwrap();
  app.press("id:code-lang-mermaid").unwrap();
  app.hover("id:node-view-mermaid").unwrap();
  app.press("id:mermaid-toggle-edit").unwrap();
  app
    .type_text("id:mermaid-source-editor", "; A --> B")
    .unwrap();
  app.settle();
  app
    .wait_for("text:graph LR; A --> B")
    .expect("the Mermaid editor keeps every key");
}

#[test]
fn regression_a_formula_can_be_selected_and_deleted() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();
  let shows = |app: &Headless, id: &str| app.screen().matches(id).unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  for key in ["Backspace", "Delete"] {
    app.press("id:ed-slash-open").unwrap();
    app.press("id:slash-math").unwrap();
    app.wait_for("id:node-view-math").unwrap();
    app.press("id:math-preview-btn").unwrap();
    app.wait_for("id:block-selection-overlay").unwrap();
    app.press_key(key).unwrap();
    app.settle();
    assert!(!shows(&app, "id:node-view-math"), "{key}");
    app.press_key("Ctrl+z").unwrap();
    app.wait_for("id:node-view-math").unwrap();
    app.press("id:math-delete-btn").unwrap();
    app.settle();
    assert!(!shows(&app, "id:node-view-math"));
  }

  // Backspace in the source box edits the source only.
  app.press("id:ed-slash-open").unwrap();
  app.press("id:slash-math").unwrap();
  app.press("id:math-preview-btn").unwrap();
  app.type_text("id:math-latex-input", "x").unwrap();
  app.press_key("Backspace").unwrap();
  app.settle();
  assert!(shows(&app, "id:node-view-math"));
}

#[test]
fn formula_preview_retains_inline_edit_and_zooms_the_rendered_graphic_on_a_phone() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  app.press("id:ed-slash-open").unwrap();
  app.press("id:slash-math").unwrap();
  app.press("id:math-preview-btn").unwrap();
  app.wait_for("id:math-latex-input").unwrap();
  app.press("id:math-preview-btn").unwrap();
  app.set_viewport(size(px(390.0), px(844.0))).unwrap();
  app.press("id:math-zoom-btn").unwrap();
  app.wait_for("id:lightbox-graphic-image").unwrap();
  let graphic_width = |app: &Headless| {
    app
      .screen()
      .layout_nodes()
      .iter()
      .find(|node| node.test_id.as_deref() == Some("lightbox-graphic-image"))
      .unwrap()
      .bounds
      .size
      .width
      .0
  };
  let fitted = graphic_width(&app);
  assert!(fitted > 1.0 && fitted <= 390.0);
  app.press("id:lightbox-zoom-in").unwrap();
  app.wait_for("125%").unwrap();
  assert!((graphic_width(&app) - fitted * 1.25).abs() < 2.0);
  app.press("id:lightbox-zoom-reset").unwrap();
  app.wait_for("100%").unwrap();
  assert!((graphic_width(&app) - fitted).abs() < 2.0);
  app.press("id:lightbox-close-btn").unwrap();
  app
    .wait_for_gone(
      "id:mica-lightbox-modal",
      std::time::Duration::from_millis(500),
    )
    .unwrap();
}

#[test]
fn regression_typing_backtick_caret_focus_and_code_block_backspace() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  // 1. Fresh page: type "t", "e", "s", "t" one character at a time via IME sink.
  //    Must produce exact "test" (NEVER doubled "ttest"!) and show focused caret.
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  for ch in ["t", "e", "s", "t"] {
    app.type_text("id:mica-editor-ime-sink", ch).unwrap();
  }
  app.wait_for("test").unwrap();
  app.wait_for("id:mica-active-caret").unwrap();

  // 2. Typing backtick `` ` `` must NOT be swallowed by sink clearing.
  app.type_text("id:mica-editor-ime-sink", " `bar").unwrap();
  app.wait_for("test `bar").unwrap();
  assert!(
    !app.shows("ttest"),
    "continuous typing must not duplicate characters into 'ttest'"
  );

  // 3. Insert a code block and verify:
  //    a) Unified native caret stays visible right inside the code block (zero renderer swap).
  //    b) Typing + Backspace inside the code block genuinely deletes code chars!
  app.press("id:ed-slash-open").unwrap();
  app.wait_for("id:slash-code").unwrap();
  app.press("id:slash-code").unwrap();
  app.wait_for("输入代码...").unwrap();
  app
    .type_text("id:mica-editor-ime-sink", "hello_world")
    .unwrap();
  app.wait_for("hello_world").unwrap();
  app.wait_for("id:mica-active-caret").unwrap();
  // Press Backspace 6 times to delete "_world" -> "hello"
  for _ in 0..6 {
    app.press_key("backspace").unwrap();
  }
  app.wait_for("hello").unwrap();
  assert!(
    !app.shows("hello_world"),
    "Backspace inside code-block-editor must actually delete characters"
  );

  // 4. Typing triple backticks ```` ``` ```` in a fresh paragraph auto-converts to a
  //    code block AND keeps focus seamlessly in the unified IME sink so typing + Backspace work immediately!
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  for ch in ["`", "`", "`"] {
    app.type_text("id:mica-editor-ime-sink", ch).unwrap();
  }
  app.wait_for("id:code-block-editor").unwrap();
  app.type_text("id:mica-editor-ime-sink", "fn_xyz").unwrap();
  app.wait_for("fn_xyz").unwrap();
  for _ in 0..4 {
    app.press_key("backspace").unwrap();
  }
  app.wait_for("fn").unwrap();
  assert!(
    !app.shows("fn_xyz"),
    "Backspace must work inside a code block created via triple backticks"
  );

  // 5. Cross-block selection spanning a GFM table renders `block-selection-overlay` over the table!
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  let mut paste_ev = nsh_core::PasteEvent::default();
  paste_ev.text =
    "## Section 3\n\n| ColA | ColB |\n| --- | --- |\n| ISP-01 | 10G |\n\n## Section 4".into();
  app.paste("id:mica-editor-ime-sink", &paste_ev).unwrap();
  app.wait_for("Section 3").unwrap();
  app.wait_for("ISP-01").unwrap();
  app.wait_for("Section 4").unwrap();
  // Mod+A selects across Section 3 -> Table -> Section 4, painting selection highlight on the table.
  app.press_key("mod+a").unwrap();
  app.wait_for("id:block-selection-overlay").unwrap();
}

#[test]
fn regression_fifteen_editor_ux_fixes() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  // 1. Fresh empty page must NOT show the removed "输入正文，或输入 / 唤出命令..." placeholder.
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  assert!(
    !app.shows("输入正文，或输入 / 唤出命令..."),
    "empty document must not display the removed placeholder prompt"
  );

  // 2. Adaptive proportional vertical scrollbar is mounted on the right edge.
  app.wait_for("id:editor-vertical-scrollbar").unwrap();

  // 3. Pasting v0.14.11 Flutter Windows CF_HTML preserves headings, bold, quotes, and tables!
  let v14_frag = "<h1>泰国算力交付</h1><blockquote><p><strong>核心原则</strong>：按表执行</p></blockquote><table><thead><tr><th>项</th><th>值</th></tr></thead><tbody><tr><td>版本</td><td>Ubuntu 24.04 / CUDA 13.0</td></tr></tbody></table>";
  let v14_cf_html = nsh_core::platform::clipboard::cf_html(v14_frag);
  let mut v14_paste = nsh_core::PasteEvent::default();
  v14_paste.text = "泰国算力交付\n核心原则：按表执行\n项 值\n版本 Ubuntu 24.04 / CUDA 13.0".into();
  v14_paste.html = v14_cf_html;
  app.paste("id:mica-editor-ime-sink", &v14_paste).unwrap();
  app.wait_for("泰国算力交付").unwrap();
  app.wait_for("id:node-view-quote").unwrap();
  app.wait_for("id:node-view-table").unwrap();
  app.wait_for("Ubuntu 24.04 / CUDA 13.0").unwrap();

  // 4. Pasting a clipboard PNG image inserts an image block cleanly.
  // Minimal valid 1x1 PNG bytes.
  let png_1x1: Vec<u8> = vec![
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
  ];
  let mut img_paste = nsh_core::PasteEvent::default();
  img_paste.files.push(nsh_core::PastedFile::image(png_1x1));
  app.paste("id:mica-editor-ime-sink", &img_paste).unwrap();
  app.wait_for("id:node-view-image").unwrap();

  // 5. Same-page copy/paste round-trip via Markdown keeps headings, quotes, and code blocks.
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  let mut md_paste = nsh_core::PasteEvent::default();
  md_paste.text = "# 主标题\n\n> 引用段落\n\n```rust\nfn ok() {}\n```".into();
  app.paste("id:mica-editor-ime-sink", &md_paste).unwrap();
  app.wait_for("主标题").unwrap();
  app.wait_for("id:node-view-quote").unwrap();
  app.wait_for("id:node-view-code-block").unwrap();

  // 6. Clicking the bottom empty zone appends a new trailing line and focuses prose.
  app.press("id:editor-bottom-append-zone").unwrap();
  app
    .type_text("id:mica-editor-ime-sink", "appended_bottom_line")
    .unwrap();
  app.wait_for("appended_bottom_line").unwrap();

  // 7. Code block at caret (0, 0): pressing Backspace removes the code block cleanly!
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  for ch in ["`", "`", "`"] {
    app.type_text("id:mica-editor-ime-sink", ch).unwrap();
  }
  app.wait_for("id:node-view-code-block").unwrap();
  app.press_key("backspace").unwrap();
  app
    .wait_for_gone(
      "id:node-view-code-block",
      std::time::Duration::from_millis(800),
    )
    .unwrap();
}

#[test]
fn regression_code_block_backspace_and_delete_after_live_focus() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  // Case 1: Empty code block created via toolbar (`ed-code-block`), genuinely focused
  // inside `nsh_base::editor()` (so its own LIFO `backspace`/`delete` bindings are active!)
  // -> type "ab", Backspace x2 deletes text inside editor, 3rd Backspace deletes the block!
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  app.press("id:ed-code-block").unwrap();
  app.wait_for("输入代码...").unwrap();
  app.type_text("id:mica-editor-ime-sink", "xy").unwrap();
  app.wait_for("xy").unwrap();
  // First 2 Backspaces delete 'y' and 'x' -> placeholder returns!
  app.press_key("backspace").unwrap();
  app.press_key("backspace").unwrap();
  app.wait_for("输入代码...").unwrap();
  // 3rd Backspace on the now-empty focused code block MUST delete the code block itself!
  app.press_key("backspace").unwrap();
  app
    .wait_for_gone(
      "id:node-view-code-block",
      std::time::Duration::from_millis(800),
    )
    .unwrap();

  // Case 2: Empty code block -> pressing `Delete` MUST ALSO delete the code block!
  app.press("id:ed-code-block").unwrap();
  app.wait_for("输入代码...").unwrap();
  app.type_text("id:mica-editor-ime-sink", "q").unwrap();
  app.wait_for("q").unwrap();
  app.press_key("backspace").unwrap();
  app.wait_for("输入代码...").unwrap();
  app.press_key("delete").unwrap();
  app
    .wait_for_gone(
      "id:node-view-code-block",
      std::time::Duration::from_millis(800),
    )
    .unwrap();

  // Case 3: Brand-new empty code block (never typed into — exact user screenshot scenario!)
  // created via toolbar (`ed-code-block`) -> `Delete` immediately removes the code block!
  app.press("id:ed-code-block").unwrap();
  app.wait_for("输入代码...").unwrap();
  app.press_key("delete").unwrap();
  app
    .wait_for_gone(
      "id:node-view-code-block",
      std::time::Duration::from_millis(800),
    )
    .unwrap();

  // Case 4: Code block inserted via slash menu stays focused in the unified editor
  // (no extra click required!) -> Enter grows cleanly, Ctrl+A + Backspace clears, next Backspace deletes block!
  app.press("id:ed-slash-open").unwrap();
  app.wait_for("id:slash-code").unwrap();
  app.press("id:slash-code").unwrap();
  app.wait_for("输入代码...").unwrap();
  // Case 5: Pressing Enter inside the code block grows cleanly without scrolling line 0 out of view.
  app.type_text("id:mica-editor-ime-sink", "line1").unwrap();
  app.press_key("enter").unwrap();
  app.type_text("id:mica-editor-ime-sink", "line2").unwrap();
  app.wait_for("line1\nline2").unwrap();
  // Clear all lines back to empty and delete the code block with Backspace.
  app.press_key("mod+a").unwrap();
  app.press_key("backspace").unwrap();
  app.wait_for("输入代码...").unwrap();
  app.press_key("backspace").unwrap();
  app
    .wait_for_gone(
      "id:node-view-code-block",
      std::time::Duration::from_millis(800),
    )
    .unwrap();
}

#[test]
fn regression_code_block_progressive_ctrl_a_expands_to_page() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();

  // Type an outer paragraph, then create a code block below it.
  app
    .type_text("id:mica-editor-ime-sink", "OuterKeepLine")
    .unwrap();
  app.wait_for("OuterKeepLine").unwrap();
  app.press_key("enter").unwrap();
  app.press("id:ed-slash-open").unwrap();
  app.wait_for("id:slash-code").unwrap();
  app.press("id:slash-code").unwrap();
  app.wait_for("输入代码...").unwrap();

  app
    .type_text("id:mica-editor-ime-sink", "alpha_code")
    .unwrap();
  app.press_key("enter").unwrap();
  app
    .type_text("id:mica-editor-ime-sink", "beta_code")
    .unwrap();
  app.wait_for("alpha_code\nbeta_code").unwrap();

  // 1st Ctrl+A inside code block selects ALL code inside the block ONLY:
  // Backspace clears the code block while leaving `OuterKeepLine` intact!
  app.press_key("mod+a").unwrap();
  app.press_key("backspace").unwrap();
  app.wait_for("输入代码...").unwrap();
  assert!(
    app.shows("OuterKeepLine"),
    "1st Ctrl+A + Backspace inside a non-empty code block must NOT delete outer prose"
  );

  // Type code again, then press Ctrl+A twice (Ctrl+AA) -> expands to the ENTIRE page!
  // Backspace now deletes BOTH the code block AND `OuterKeepLine`.
  app
    .type_text("id:mica-editor-ime-sink", "gamma_code")
    .unwrap();
  app.wait_for("gamma_code").unwrap();
  app.press_key("mod+a").unwrap();
  app.press_key("mod+a").unwrap();
  app.press_key("backspace").unwrap();
  app
    .wait_for_gone(
      "id:node-view-code-block",
      std::time::Duration::from_millis(800),
    )
    .unwrap();
  assert!(
    !app.shows("OuterKeepLine"),
    "Backspace after Ctrl+AA whole-page selection must delete outer prose as well"
  );
}

#[nsh_core::prelude::component]
fn MissingTextLayoutSelectionHarness() -> impl nsh_core::prelude::IntoElement {
  use nsh_core::prelude::*;
  use std::{cell::RefCell, rc::Rc};

  let md = "\
cloud镜像选择：\n\n\
- jammy-server-cloudimg-amd64.img\n\
- jammy-server-cloudimg-amd64-disk-kvm.img\n\n\
cloud-disk image和cloud image区别\n\n\
- cloudimg-amd64-disk-kvm.img 用于虚拟环境的精简内核`linux-image-kvm 5.8.0.1018.20`，它可能会丢失一些模块/配置，但更轻一些\n\
- cloudimg-amd64.img 在任何地方都可以使用的通用内核`linux-image-5.8.0-43-generic`。您可以使用这些映像来部署一个新的裸机系统，或者在 `linux-kvm` 代表您不想要的限制的任何其他地方。\n\n\
cloudinit文件\n";
  let bridge = mica_rust::editor_bridge::MicaDocumentBridge::from_markdown(md);
  let layouts = Rc::new(RefCell::new(
    mica_rust::text_geometry::VisibleLayoutCache::default(),
  ));
  let dark_mode = signal(false);
  let page_width = signal(820.0_f32);
  let presence_users = signal(Vec::new());
  let env = mica_rust::block_views::BlockRenderEnv {
    title_drag_anchor: signal(None),
    presence_users,
    bridge: bridge.clone(),
    dark_mode,
    page_width,
    layouts: layouts.clone(),
    drag_anchor: signal(None),
    last_click: signal((0, 0, 0.0, 0)),
    lightbox: signal(None),
    image_ctx: mica_rust::image_blocks::ImageContext::offline_default(),
    focused_code_block: signal(None),
    focused_table_cell: signal(None),
    table_selection: signal(None),
    table_drag_anchor: signal(None),
    marquee_selected: signal(None),
    paper_page_top: signal(0.0_f32),
    body_blank_marquee_ready: signal(false),
    marquee_origin_page: signal(None),
    editor_focused: signal(true),
    caret_blink_on: signal(true),
    sink_clear_rev: signal(0),
    inline_math_edit: signal(None),
    inner_drag_hit: Rc::new(std::cell::Cell::new(None)),
    last_pointer_is_touch: signal(false),
    touch_selection_active: signal(false),
    touch_tap_tracker: Rc::new(RefCell::new(
      mica_rust::touch_selection::TouchTapTracker::default(),
    )),
    touch_long_press_drag: Default::default(),
  };
  let structure_rev = bridge.structure_rev_signal();
  let br_count = bridge.clone();
  let br_keys = bridge.clone();
  let br_sel = bridge.clone();
  let layouts_wipe = layouts.clone();
  let peer_blocks = bridge.block_ids();
  let next_peer_update = signal(0u32);

  view()
    .flex_1()
    .w_full()
    .h_full()
    .child(
      nsh_base::button()
        .test_id("peer-update")
        .child(text("peer"))
        .on_press(move || {
          let step = next_peer_update.get_untracked();
          let peers = if step < 3 {
            vec![mica_sync::PresenceUser {
              connection_id: "bob".into(),
              user_id: "bob".into(),
              name: "Bob".into(),
              cursor_block_id: Some(peer_blocks[usize::from(step == 2)].clone()),
              cursor_offset: Some(if step == 1 { 5 } else { 0 }),
            }]
          } else {
            Vec::new()
          };
          presence_users.set(peers);
          next_peer_update.set(step + 1);
        }),
    )
    .child(
      nsh_base::button()
        .test_id("wipe-lines-and-select-all")
        .on_press(move || {
          // Simulate blocks whose `EventKind::TextLayout` has not delivered
          // (empty `lines`, while `text_frame` is populated by `on_layout`).
          for entry in layouts_wipe.borrow_mut().blocks.values_mut() {
            entry.lines.clear();
          }
          let last = br_sel.block_len().saturating_sub(1);
          let last_len = br_sel
            .block_at(last)
            .map(|b| mica_editor::utf16::utf16_len(&b.text))
            .unwrap_or(0);
          br_sel.set_selection(mica_editor::DocSelection::from_positions(
            mica_editor::DocPosition::new(0, 0),
            mica_editor::DocPosition::new(last, last_len),
          ));
        })
        .child(text("select")),
    )
    .child(
      list(
        move || {
          structure_rev.get();
          br_count.block_len()
        },
        move |at| mica_rust::block_views::render_virtual_block_row(env.clone(), at),
      )
      .test_id("selection-fallback-vlist")
      .keys(move || {
        structure_rev.get();
        br_keys.block_ids()
      })
      .estimated_item_size(px(36.0))
      .flex_1()
      .w_full()
      .h_full(),
    )
}

#[test]
fn regression_cross_block_selection_never_collapses_to_8px_stub_when_text_layout_missing() {
  let mut config = EngineConfig::new(windowed_root::<MissingTextLayoutSelectionHarness>());
  config.viewport = size(px(1024.0), px(720.0));
  let mut app = Headless::start(config).unwrap();

  app.wait_for("cloudinit文件").unwrap();
  app.press("id:wipe-lines-and-select-all").unwrap();

  // Wait for selection highlight nodes to mount; verify ZERO 8px fallback stubs
  // exist and all 7 prose blocks received full-width synthesized selection rects.
  let has_wide_rects = || {
    app
      .screen()
      .layout_nodes()
      .into_iter()
      .filter(|n| {
        n.bounds.size.width.0 > 60.0
          && n.bounds.size.height.0 >= 14.0
          && n.bounds.size.height.0 <= 28.0
          && n.test_id.is_none()
      })
      .count()
  };
  let start = std::time::Instant::now();
  while has_wide_rects() < 7 && start.elapsed() < std::time::Duration::from_secs(2) {
    std::thread::sleep(std::time::Duration::from_millis(20));
  }
  let stub_8px: Vec<_> = app
    .screen()
    .layout_nodes()
    .into_iter()
    .filter(|n| {
      (n.bounds.size.width.0 - 8.0).abs() < 0.5
        && n.bounds.size.height.0 >= 14.0
        && n.bounds.size.height.0 <= 28.0
        && n.test_id.is_none()
    })
    .collect();
  assert!(
    stub_8px.is_empty(),
    "selection must never degrade to 8px first-character stubs when TextLayout is missing: {stub_8px:?}"
  );
  assert!(
    has_wide_rects() >= 7,
    "expected >=7 full-width selection rects across all 7 blocks, got {}",
    has_wide_rects()
  );
}

#[nsh_core::prelude::component]
fn EditorLinkClickHarness() -> impl nsh_core::prelude::IntoElement {
  use nsh_core::prelude::*;
  use std::{cell::RefCell, rc::Rc};

  let target_page_id = uuid::Uuid::parse_str("11111111-2222-3333-4444-555555555555").unwrap();
  let md = format!(
    "- **DGX OS 7 Release Notes**:\\\n  https://docs.nvidia.com/dgx/dgx-os-7-user-guide/release_notes.html\n\n\
     [内部文档](/page/{target_page_id})\n\n\
     | 项目 | 官方文档 |\n\
     | --- | --- |\n\
     | DGX OS | [NVIDIA Docs](https://docs.nvidia.com/dgx/) |\n"
  );
  let bridge = mica_rust::editor_bridge::MicaDocumentBridge::from_markdown(&md);
  let layouts = Rc::new(RefCell::new(
    mica_rust::text_geometry::VisibleLayoutCache::default(),
  ));
  let dark_mode = signal(false);
  let page_width = signal(880.0_f32);
  let last_internal_nav = signal(String::new());
  provide_context(mica_rust::block_views::OpenMicaPageCallback(Rc::new(
    move |href: &str| {
      let page = href.strip_prefix("/page/");
      page
        .inspect(|id| last_internal_nav.set(id.to_string()))
        .is_some()
    },
  )));
  let env = mica_rust::block_views::BlockRenderEnv {
    title_drag_anchor: signal(None),
    presence_users: signal(Vec::new()),
    bridge: bridge.clone(),
    dark_mode,
    page_width,
    layouts,
    drag_anchor: signal(None),
    last_click: signal((0, 0, 0.0, 0)),
    lightbox: signal(None),
    image_ctx: mica_rust::image_blocks::ImageContext::offline_default(),
    focused_code_block: signal(None),
    focused_table_cell: signal(None),
    table_selection: signal(None),
    table_drag_anchor: signal(None),
    marquee_selected: signal(None),
    paper_page_top: signal(0.0_f32),
    body_blank_marquee_ready: signal(false),
    marquee_origin_page: signal(None),
    editor_focused: signal(false),
    caret_blink_on: signal(true),
    sink_clear_rev: signal(0),
    inline_math_edit: signal(None),
    inner_drag_hit: Rc::new(std::cell::Cell::new(None)),
    last_pointer_is_touch: signal(false),
    touch_selection_active: signal(false),
    touch_tap_tracker: Rc::new(RefCell::new(
      mica_rust::touch_selection::TouchTapTracker::default(),
    )),
    touch_long_press_drag: Default::default(),
  };
  let structure_rev = bridge.structure_rev_signal();
  let br_count = bridge.clone();
  let br_keys = bridge.clone();

  view()
    .flex_1()
    .w_full()
    .h_full()
    .flex_col()
    .child(text(move || format!("nav:{}", last_internal_nav.get())).test_id("link-nav-status"))
    .child(
      list(
        move || {
          structure_rev.get();
          br_count.block_len()
        },
        move |at| mica_rust::block_views::render_virtual_block_row(env.clone(), at),
      )
      .keys(move || {
        structure_rev.get();
        br_keys.block_ids()
      })
      .estimated_item_size(px(56.0))
      .flex_1()
      .w_full()
      .h_full(),
    )
}

#[test]
fn regression_editor_and_table_links_open_on_click_without_breaking_drag_or_alt_click() {
  use nsh_core::{
    EventKind, EventPayload, MouseButton, MouseEvent, PressEvent, geometry::point,
    keymap::Modifiers,
  };

  let mut config = EngineConfig::new(windowed_root::<EditorLinkClickHarness>());
  config.viewport = size(px(1100.0), px(720.0));
  let mut app = Headless::start(config).unwrap();

  app.wait_for("id:block-text-0").unwrap();
  app.wait_for("id:block-text-1").unwrap();
  app.wait_for("id:table-cell-2-1-1").unwrap();

  // 1. Clicking directly on line 2 of the bullet item (the external URL) opens it!
  app
    .press_at("id:block-text-0", point(px(64.0), px(34.0)))
    .unwrap();
  assert_eq!(
    app.screen().opened_urls(),
    &["https://docs.nvidia.com/dgx/dgx-os-7-user-guide/release_notes.html"],
    "clicking an external link in a bullet item must open the URL"
  );

  // 2. Clicking in the blank whitespace far to the right of the link on line 2
  //    must NOT open the URL (places caret at end of line for typing).
  app
    .press_at("id:block-text-0", point(px(760.0), px(34.0)))
    .unwrap();
  assert_eq!(
    app.screen().opened_urls().len(),
    1,
    "clicking trailing blank space past a link must not trigger navigation"
  );

  // 3. Alt+Click on the link places caret for editing without opening the URL.
  let b0 = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|n| n.test_id.as_deref() == Some("block-text-0"))
    .expect("block-text-0 must exist");
  let alt_local = point(px(64.0), px(34.0));
  let alt_page = point(
    b0.bounds.origin.x + alt_local.x,
    b0.bounds.origin.y + alt_local.y,
  );
  let control = app.engine().control();
  control.dispatch_event(
    b0.id,
    EventKind::PressDown,
    EventPayload::Press(PressEvent {
      position: alt_local,
      page_position: alt_page,
      modifiers: Modifiers {
        alt: true,
        ..Modifiers::default()
      },
      clicks: 1,
    }),
  );
  control.dispatch_event(b0.id, EventKind::Press, EventPayload::None);
  app.settle();
  assert_eq!(
    app.screen().opened_urls().len(),
    1,
    "Alt+Click on a link must place caret without opening the URL"
  );

  // 4. Dragging across the link selects text without opening the URL.
  let drag_end_local = point(px(180.0), px(34.0));
  let drag_end_page = point(
    b0.bounds.origin.x + drag_end_local.x,
    b0.bounds.origin.y + drag_end_local.y,
  );
  control.dispatch_event(
    b0.id,
    EventKind::PressDown,
    EventPayload::Press(PressEvent {
      position: alt_local,
      page_position: alt_page,
      modifiers: Modifiers::default(),
      clicks: 1,
    }),
  );
  control.dispatch_event(
    b0.id,
    EventKind::MouseMove,
    EventPayload::Mouse(MouseEvent::new(
      drag_end_local,
      drag_end_page,
      Modifiers::default(),
      Some(MouseButton::Left),
    )),
  );
  control.dispatch_event(
    b0.id,
    EventKind::MouseUp,
    EventPayload::Mouse(MouseEvent::released(
      drag_end_local,
      drag_end_page,
      Modifiers::default(),
      MouseButton::Left,
    )),
  );
  control.dispatch_event(b0.id, EventKind::Press, EventPayload::None);
  app.settle();
  assert_eq!(
    app.screen().opened_urls().len(),
    1,
    "dragging across a link to select text must not open the URL"
  );

  // 5. Clicking an internal `/page/<uuid>` link invokes OpenMicaPageCallback.
  app
    .press_at("id:block-text-1", point(px(24.0), px(12.0)))
    .unwrap();
  app
    .wait_for("text:nav:11111111-2222-3333-4444-555555555555")
    .unwrap();

  // 6. Clicking an external link inside a table cell also opens the URL.
  app
    .press_at("id:table-cell-2-1-1", point(px(36.0), px(16.0)))
    .unwrap();
  assert_eq!(
    app.screen().opened_urls(),
    &[
      "https://docs.nvidia.com/dgx/dgx-os-7-user-guide/release_notes.html",
      "https://docs.nvidia.com/dgx/",
    ],
    "clicking a link inside a table cell must open its URL"
  );
}

#[test]
fn regression_code_auto_lang_fast_backspace_image_caret_and_indent_buttons() {
  use nsh_core::{EventKind, EventPayload, PressEvent, geometry::point, keymap::Modifiers};

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();

  // 1. Background auto language detection in code block: inserting an empty code
  //    block falls back to `纯文本 ▾` (never showing `自动识别`), the language picker
  //    omits `自动识别`, and typing/pasting a shell pipeline immediately switches
  //    the badge to `Bash ▾`.
  app.press("id:ed-code-block").unwrap();
  app.wait_for("id:code-block-editor").unwrap();
  app.wait_for("纯文本 ▾").unwrap();
  assert!(
    !app.shows("自动识别 ▾"),
    "unrecognized/empty code block must fall back to '纯文本 ▾' instead of '自动识别 ▾'"
  );
  app.press("id:code-lang-btn").unwrap();
  app.wait_for("id:code-lang-picker").unwrap();
  assert!(
    !app.shows("自动识别"),
    "language dropdown must not expose '自动识别' as a selectable option"
  );
  app.press("id:code-lang-btn").unwrap();
  app
    .wait_for_gone("id:code-lang-picker", std::time::Duration::from_millis(800))
    .unwrap();
  app.press("id:code-block-editor").unwrap();
  app.settle();
  let cmd = "ping -D 8.8.8.8 | tee -a /tmp/out.log";
  app.type_text("id:mica-editor-ime-sink", cmd).unwrap();
  app.wait_for("Bash ▾").unwrap();
  assert!(
    !app.shows("自动识别 ▾"),
    "recognized code language must display detected language instead of '自动识别'"
  );

  // 1b. Pasting rich HTML with `<pre lang="shell">` preserves `Shell ▾`, and pasting
  //     an untagged shell fence immediately materializes `Bash ▾` on paste.
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  let mut html_paste = nsh_core::PasteEvent::default();
  html_paste.html =
    r#"<pre class="md-fences" lang="shell"><span>containerlab version</span></pre>"#.into();
  html_paste.text = "```shell\ncontainerlab version\n```".into();
  app.paste("id:mica-editor-ime-sink", &html_paste).unwrap();
  app.wait_for("containerlab version").unwrap();
  app.press("id:code-block-editor").unwrap();
  app.wait_for("Shell ▾").unwrap();

  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  let mut untagged_paste = nsh_core::PasteEvent::default();
  untagged_paste.text = "```\ncurl -fsSL https://get.docker.com | sh\n```".into();
  app
    .paste("id:mica-editor-ime-sink", &untagged_paste)
    .unwrap();
  app
    .wait_for("curl -fsSL https://get.docker.com | sh")
    .unwrap();
  app.press("id:code-block-editor").unwrap();
  app.wait_for("Bash ▾").unwrap();

  // Re-open fresh empty code block for Step 2 (rapid Backspace test below).
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  app.press("id:ed-code-block").unwrap();
  app.wait_for("id:code-block-editor").unwrap();
  app.type_text("id:mica-editor-ime-sink", cmd).unwrap();
  app.wait_for("Bash ▾").unwrap();

  // 2. Rapid Backspace inside the stably-mounted code block deletes characters smoothly
  //    without dropping focus or stalling.
  for _ in 0..8 {
    app.press_key("backspace").unwrap();
  }
  app.wait_for("ping -D 8.8.8.8 | tee -a /tmp").unwrap();
  assert!(
    !app.shows("/tmp/out.log"),
    "repeated Backspace inside code block must delete trailing chars cleanly"
  );

  // 3. Clicking the right side of an image block shows the trailing caret and pressing Enter
  //    inserts a fresh paragraph below the image!
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  let mut img_paste = nsh_core::PasteEvent::default();
  img_paste.text = "![示例图](https://example.com/demo.png)".into();
  app.paste("id:mica-editor-ime-sink", &img_paste).unwrap();
  app.wait_for("id:node-view-image").unwrap();

  let img_row = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|n| n.test_id.as_deref() == Some("node-view-image"))
    .expect("node-view-image must be laid out");
  let right_local = point(
    px((img_row.bounds.size.width.0 - 12.0).max(10.0)),
    px(img_row.bounds.size.height.0 * 0.5),
  );
  let right_page = point(
    img_row.bounds.origin.x + right_local.x,
    img_row.bounds.origin.y + right_local.y,
  );
  app.engine().control().dispatch_event(
    img_row.id,
    EventKind::PressDown,
    EventPayload::Press(PressEvent {
      position: right_local,
      page_position: right_page,
      modifiers: Modifiers::default(),
      clicks: 1,
    }),
  );
  app.settle();
  app.wait_for("id:image-trailing-caret").unwrap();

  app.press_key("enter").unwrap();
  app
    .type_text("id:mica-editor-ime-sink", "图片下方新行")
    .unwrap();
  app.wait_for("图片下方新行").unwrap();
  app.wait_for("id:node-view-image").unwrap();

  // 4. Toolbar & floating selection bubble menu both expose increase/decrease indent buttons.
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  let mut list_paste = nsh_core::PasteEvent::default();
  list_paste.text = "- 第一项\n- 第二项".into();
  app.paste("id:mica-editor-ime-sink", &list_paste).unwrap();
  app.wait_for("第二项").unwrap();

  // Top toolbar indent/outdent buttons move the second bullet item right then back left.
  let item2_x = |app: &Headless| -> f32 {
    app
      .screen()
      .layout_nodes()
      .into_iter()
      .find(|n| n.test_id.as_deref() == Some("block-text-1"))
      .expect("second list item must exist")
      .bounds
      .origin
      .x
      .0
  };
  let x_base = item2_x(&app);
  app.press("id:ed-indent").unwrap();
  app.settle();
  let x_indented = item2_x(&app);
  assert!(
    x_indented > x_base + 12.0,
    "toolbar ed-indent must indent second list item: {x_base} -> {x_indented}"
  );
  app.press("id:ed-outdent").unwrap();
  app.settle();
  let x_outdented = item2_x(&app);
  assert!(
    (x_outdented - x_base).abs() <= 2.0,
    "toolbar ed-outdent must restore second list item indent: {x_base} vs {x_outdented}"
  );

  // Select text in the second list item via Shift+Left to reveal the floating bubble
  // menu and test `bubble-indent` + `bubble-outdent`.
  app.press_key("shift+left").unwrap();
  app.press_key("shift+left").unwrap();
  app.settle();
  app.wait_for("id:editor-bubble-menu").unwrap();
  app.wait_for("id:bubble-indent").unwrap();
  app.wait_for("id:bubble-outdent").unwrap();
  app.press("id:bubble-indent").unwrap();
  app.settle();
  let x_bubble_indented = item2_x(&app);
  assert!(
    x_bubble_indented > x_base + 12.0,
    "floating bubble-indent must indent selected list item: {x_base} -> {x_bubble_indented}"
  );
  app.press("id:bubble-outdent").unwrap();
  app.settle();
  let x_bubble_outdented = item2_x(&app);
  assert!(
    (x_bubble_outdented - x_base).abs() <= 2.0,
    "floating bubble-outdent must outdent selected list item: {x_base} vs {x_bubble_outdented}"
  );
}

/// gh#214: the indent buttons took spaces out of a fully selected code block
/// instead of moving the block.
#[test]
fn regression_indent_buttons_move_a_fully_selected_code_block() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:new-page-btn").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  let mut paste = nsh_core::PasteEvent::default();
  paste.text = "- 网卡\n\n  ```text\n  iface bond0\n      mtu 9000\n  ```".into();
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app.wait_for("id:code-block-editor").unwrap();
  let code_x = |app: &Headless| {
    let nodes = app.screen().layout_nodes();
    let code = nodes
      .into_iter()
      .find(|n| n.test_id.as_deref() == Some("code-block-editor"));
    code.unwrap().bounds.origin.x.0
  };
  let code_intact = |app: &Headless| {
    let texts = app.screen().texts();
    texts.iter().any(|t| t.contains("bond0\n    mtu 9000"))
  };
  let attached = code_x(&app);
  app.press("id:code-block-editor").unwrap();
  app.press_key("mod+a").unwrap();

  // Pressing once more than the block can move must not reach the code either.
  for _ in 0..2 {
    app.press("id:ed-outdent").unwrap();
    app.settle();
    let detached = code_x(&app);
    assert!(detached < attached - 12.0, "{attached} -> {detached}");
    assert!(code_intact(&app));
  }
  app.wait_for("id:bubble-indent").unwrap();
  app.press("id:bubble-indent").unwrap();
  app.settle();
  assert!((code_x(&app) - attached).abs() <= 2.0);
  app.press_key("shift+tab").unwrap();
  app.settle();
  assert!(code_x(&app) < attached - 12.0);
  assert!(code_intact(&app));
}

#[test]
fn regression_list_tab_code_paste_and_backspace() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();

  // Create a 2-item bullet list and select both items before pressing Tab.
  app.type_text("id:mica-rich-editor", "- ListHead").unwrap();
  app.wait_for("ListHead").unwrap();
  app.press_key("enter").unwrap();
  app.type_text("id:mica-rich-editor", "ListTail").unwrap();
  app.wait_for("ListTail").unwrap();

  app.press_key("ctrl+a").unwrap();
  app.press_key("tab").unwrap();
  app.settle();
  app.wait_for("ListHead").unwrap();
  app.wait_for("ListTail").unwrap();

  // Verify the indented list rows sit at an indented x-coordinate (deeper than indent 0),
  // meaning the first item (`ListHead`) shifted right alongside `ListTail`.
  let row_x = |app: &mut Headless, tid: &str| -> f32 {
    app
      .screen()
      .layout_nodes()
      .into_iter()
      .find(|n| n.test_id.as_deref() == Some(tid))
      .map(|n| n.bounds.origin.x.0)
      .expect("missing block text row")
  };
  let x_head = row_x(&mut app, "block-text-0");
  let x_tail = row_x(&mut app, "block-text-1");
  assert!(
    (x_head - x_tail).abs() <= 1.0,
    "first list item and second item must share identical indented column after Tab ({x_head} vs {x_tail})"
  );

  // Start a clean page to create an empty code block, type an indented line,
  // press Enter (which auto-indents), paste, and verify paste replaces the
  // auto-indent rather than leaving extra leading spaces, plus repeated Backspace works cleanly.
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  app.press("id:ed-code-block").unwrap();
  app.wait_for("id:code-block-editor").unwrap();
  app
    .type_text("id:mica-editor-ime-sink", "  line_one")
    .unwrap();
  app.wait_for("  line_one").unwrap();
  app.press_key("enter").unwrap();
  let mut paste = nsh_core::PasteEvent::default();
  paste.text = "line_pasted".into();
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app.wait_for("  line_one\nline_pasted").unwrap();
  app.press_key("backspace").unwrap();
  app.press_key("backspace").unwrap();
  app.settle();
  app.wait_for("  line_one\nline_past").unwrap();
}

/// Regression (2026-11-28):
/// 1. New pages show the gray `"新页面"` placeholder in `page-title-input` instead of
///    pre-filled solid `"未命名页面"`, so typing immediately replaces the title.
/// 2. Creating a new page creates strictly one page with no numeric suffix.
/// 3. Renaming a folder via context menu -> modal updates the tree cleanly and does not revert.
/// 4. Shift-range selecting a page and folder, deleting them, and then creating a new folder
///    never resurrects the deleted items.

#[test]
fn regression_ime_sink_single_line_width_and_title_enter_no_extra_blank_line() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  // #4: Hidden IME sink uses adequate single-line width (`>= 200px`) instead of `1px` wrapping box.
  let sink_w = app
    .screen()
    .layout_nodes()
    .iter()
    .find(|n| n.test_id.as_deref() == Some("mica-editor-ime-sink"))
    .expect("mica-editor-ime-sink missing")
    .bounds
    .size
    .width
    .0;
  assert!(
    sink_w >= 200.0,
    "IME sink width too narrow (causes MS Pinyin vertical wrapping): {sink_w}"
  );

  // #6: Create a fresh blank page, submit title with Enter, and immediately press Enter;
  // body must remain a single paragraph (`block-row-0`), NEVER gaining a spurious `block-row-1`.
  app.press("id:sidebar-root-drop-zone").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("id:page-title-input").unwrap();
  app
    .type_text("id:page-title-input", "标题回车测试")
    .unwrap();
  app.press_key("enter").unwrap();
  app.settle();

  let nodes = app.screen().layout_nodes();
  assert!(
    nodes
      .iter()
      .any(|n| n.test_id.as_deref() == Some("block-row-0")),
    "expected initial paragraph block-row-0"
  );
  assert!(
    !nodes
      .iter()
      .any(|n| n.test_id.as_deref() == Some("block-row-1")),
    "submitting page title must not leave an extra blank line (block-row-1)"
  );
}

#[test]
fn regression_ime_preedit_flows_inline_without_ghosting_over_existing_prose() {
  use nsh_core::{EventKind, EventPayload, PayloadValue, ViewKind};

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:sidebar-root-drop-zone").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("id:page-title-input").unwrap();
  app
    .type_text("id:page-title-input", "重影回归测试")
    .unwrap();
  app.press_key("enter").unwrap();
  app.settle();

  // Type existing prose into block 0, then move caret between "网络" and "实施方".
  app
    .type_text("id:mica-editor-ime-sink", "网络实施方")
    .unwrap();
  app.settle();
  for _ in 0..3 {
    app.press_key("left").unwrap();
  }
  app.settle();

  let sink_id = app
    .screen()
    .layout_nodes()
    .iter()
    .find(|n| n.test_id.as_deref() == Some("mica-editor-ime-sink"))
    .expect("mica-editor-ime-sink missing")
    .id;

  // Start IME composition mid-line (before pressing Enter/Space to commit).
  app.engine().control().dispatch_event(
    sink_id,
    EventKind::CompositionChange,
    EventPayload::Map(vec![
      ("composing", PayloadValue::Bool(true)),
      ("text", PayloadValue::Str("wangl".to_owned())),
    ]),
  );
  app.settle();

  let nodes = app.screen().layout_nodes();
  assert!(
    !nodes
      .iter()
      .any(|n| n.test_id.as_deref() == Some("mica-ime-preedit") && n.kind == ViewKind::View),
    "IME preedit must NOT render as a floating absolute View overlay"
  );

  // The visible block text must flow as a single inline run "网络wangl实施方"
  // (pushing "实施方" right) rather than painting an overlay over "网络实施方".
  let texts = app.screen().texts();
  assert!(
    texts.contains(&"网络wangl实施方"),
    "expected single inline text '网络wangl实施方' in rendered texts, got: {texts:?}"
  );
  assert!(
    !nodes
      .iter()
      .any(|n| n.test_id.as_deref() == Some("mica-active-caret")),
    "blinking caret must stay hidden while inline IME preedit is active"
  );

  // End composition cleanly -> preedit disappears and caret returns.
  app.engine().control().dispatch_event(
    sink_id,
    EventKind::CompositionChange,
    EventPayload::Map(vec![
      ("composing", PayloadValue::Bool(false)),
      ("text", PayloadValue::Str(String::new())),
    ]),
  );
  app.settle();

  let after = app.screen().layout_nodes();
  let after_texts = app.screen().texts();
  assert!(
    after_texts.contains(&"网络实施方"),
    "expected original prose '网络实施方' after composition ends, got: {after_texts:?}"
  );
  assert!(
    after
      .iter()
      .any(|n| n.test_id.as_deref() == Some("mica-active-caret")),
    "active caret must return after composition ends"
  );
}

#[test]
fn regression_editor_body_context_menu_opens_and_selects_all() {
  use nsh_core::{EventKind, EventPayload, PointerType, geometry::point, keymap::Modifiers};

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  let editor_node = app
    .screen()
    .layout_nodes()
    .iter()
    .find(|n| n.test_id.as_deref() == Some("mica-rich-editor"))
    .cloned()
    .expect("mica-rich-editor missing");
  let pos = point(px(120.0), px(120.0));
  let page = point(
    editor_node.bounds.origin.x + pos.x,
    editor_node.bounds.origin.y + pos.y,
  );
  app.engine().control().dispatch_event(
    editor_node.id,
    EventKind::ContextMenu,
    EventPayload::ContextMenu(nsh_core::ContextMenuEvent::new(
      pos,
      page,
      Modifiers::default(),
      Some(PointerType::Mouse),
    )),
  );
  app.settle();

  app.wait_for("id:editor-context-menu").unwrap();
  app.wait_for("id:ed-ctx-copy").unwrap();
  app.wait_for("id:ed-ctx-paste").unwrap();
  app.wait_for("id:ed-ctx-select-all").unwrap();

  // Clicking outside the body context menu must dismiss it automatically.
  app.press("id:editor-bottom-append-zone").unwrap();
  app
    .wait_for_gone(
      "id:editor-context-menu",
      std::time::Duration::from_millis(600),
    )
    .unwrap();

  // Re-open the context menu and invoke `全选`.
  app.engine().control().dispatch_event(
    editor_node.id,
    EventKind::ContextMenu,
    EventPayload::ContextMenu(nsh_core::ContextMenuEvent::new(
      pos,
      page,
      Modifiers::default(),
      Some(PointerType::Mouse),
    )),
  );
  app.settle();
  app.wait_for("id:editor-context-menu").unwrap();

  app.press("id:ed-ctx-select-all").unwrap();
  app
    .wait_for_gone(
      "id:editor-context-menu",
      std::time::Duration::from_millis(600),
    )
    .unwrap();
}

// The context-menu 剪切 runs the same CutSelection as Ctrl+X: the text leaves
// in one step and a single undo brings it back (it used to be copy +
// DeleteBackward, a different command with its own clipboard flavour).
#[test]
fn regression_context_menu_cut_matches_keyboard_cut_and_undoes_in_one_step() {
  use nsh_core::{EventKind, EventPayload, PointerType, geometry::point, keymap::Modifiers};

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  app
    .type_text("id:mica-rich-editor", "Cut me please")
    .unwrap();
  app.wait_for("Cut me please").unwrap();
  app.press_key("ctrl+a").unwrap();

  let editor_node = app
    .screen()
    .layout_nodes()
    .iter()
    .find(|n| n.test_id.as_deref() == Some("mica-rich-editor"))
    .cloned()
    .expect("mica-rich-editor missing");
  let pos = point(px(120.0), px(60.0));
  let page = point(
    editor_node.bounds.origin.x + pos.x,
    editor_node.bounds.origin.y + pos.y,
  );
  app.engine().control().dispatch_event(
    editor_node.id,
    EventKind::ContextMenu,
    EventPayload::ContextMenu(nsh_core::ContextMenuEvent::new(
      pos,
      page,
      Modifiers::default(),
      Some(PointerType::Mouse),
    )),
  );
  app.settle();
  app.wait_for("id:ed-ctx-cut").unwrap();
  // Headless can retain focus when pressing a menu item. Verify the focus
  // command that the Windows host needs before the next keyboard shortcut.
  let ime_sink = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|node| node.test_id.as_deref() == Some("mica-editor-ime-sink"))
    .expect("editor IME sink missing");
  app.clear_commands();
  app.press("id:ed-ctx-cut").unwrap();
  app
    .wait_for_gone("Cut me please", std::time::Duration::from_millis(800))
    .unwrap();
  assert!(
    app
      .screen()
      .commands()
      .contains(&(ime_sink.id, nsh_core::Command::Focus)),
    "context-menu Cut must return native keyboard focus to the editor IME sink"
  );

  app.press_key("ctrl+z").unwrap();
  app.wait_for("Cut me please").unwrap();
}

#[test]
fn regression_divider_click_selects_without_scroll_jump_and_deletes() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("id:page-title-input").unwrap();

  // Build a multi-paragraph document with a divider positioned well below the top
  // of the viewport so any unwanted `ScrollMode::Jump` (`Percentage(0.2)`) would
  // visibly move the divider's Y coordinate.
  let mut md = String::new();
  for i in 1..=10 {
    md.push_str(&format!("段落上方第 {i} 行内容\n\n"));
  }
  md.push_str("---\n\n");
  for i in 1..=14 {
    md.push_str(&format!("段落下方第 {i} 行内容\n\n"));
  }
  let mut paste = nsh_core::PasteEvent::default();
  paste.text = md;
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app.wait_for("id:node-view-divider").unwrap();
  app.wait_for("段落上方第 1 行内容").unwrap();

  let divider_y_before = app
    .screen()
    .layout_nodes()
    .iter()
    .find(|n| n.test_id.as_deref() == Some("node-view-divider"))
    .expect("divider node missing before click")
    .bounds
    .origin
    .y
    .0;

  // Clicking the divider must select it atomically without jumping the page.
  app.press("id:node-view-divider").unwrap();
  app.wait_for("id:divider-selected-indicator").unwrap();

  let divider_y_after = app
    .screen()
    .layout_nodes()
    .iter()
    .find(|n| n.test_id.as_deref() == Some("node-view-divider"))
    .expect("divider node missing after click")
    .bounds
    .origin
    .y
    .0;
  assert!(
    (divider_y_after - divider_y_before).abs() < 2.0,
    "clicking a divider must not jump the viewport (before y={divider_y_before}, after y={divider_y_after})"
  );

  // Pressing Backspace while the divider is selected deletes it while keeping neighbors intact.
  app.press_key("backspace").unwrap();
  app
    .wait_for_gone(
      "id:node-view-divider",
      std::time::Duration::from_millis(800),
    )
    .unwrap();
  app.wait_for("段落上方第 10 行内容").unwrap();
  app.wait_for("段落下方第 1 行内容").unwrap();
}

#[test]
fn regression_header_sync_status_fixed_width_and_floating_toast() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  // Wide enough for `header_single_row` (>= 1240px inside the editor panel).
  config.viewport = size(px(1600.0), px(900.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.wait_for("id:ed-sync-status").unwrap();
  app.wait_for("id:ed-bold").unwrap();
  // Let `.on_layout` settle `header_width` into `header_single_row` mode.
  app.settle();

  let node_rect = |app: &Headless, tid: &str| {
    let b = app
      .screen()
      .layout_nodes()
      .iter()
      .find(|n| n.test_id.as_deref() == Some(tid))
      .unwrap_or_else(|| panic!("missing node id:{tid}"))
      .bounds;
    (b.origin.x.0, b.origin.y.0, b.size.width.0)
  };

  let (status_x_before, status_y_before, status_w_before) = node_rect(&app, "ed-sync-status");
  assert!(
    (status_w_before - 28.0).abs() < 1.0,
    "ed-sync-status must have fixed 28px width, got {status_w_before}"
  );
  let (bold_x_before, bold_y_before, _) = node_rect(&app, "ed-bold");
  let (sep_x, _, sep_w) = node_rect(&app, "ed-header-toolbar-sep");
  assert!(
    (bold_y_before - status_y_before).abs() < 8.0,
    "ed-bold must be inlined on the single-row header before testing (bold_y={bold_y_before}, status_y={status_y_before})"
  );
  assert!(
    sep_w > 0.0 && bold_x_before < sep_x && sep_x < status_x_before,
    "visual separator must sit between inline format bar and right page actions (bold_x={bold_x_before}, sep_x={sep_x}, status_x={status_x_before})"
  );
  // Every button inside the inline format pill must share an identical 26px square
  // geometry and uniform 2px intra-group gap (28px center-to-center pitch).
  let format_groups: &[&[&str]] = &[
    &["ed-undo", "ed-redo"],
    &["ed-para", "ed-h1", "ed-h2", "ed-h3"],
    &[
      "ed-bold",
      "ed-italic",
      "ed-strike",
      "ed-highlight",
      "ed-code",
      "ed-link",
    ],
    &[
      "ed-list",
      "ed-ordered",
      "ed-todo",
      "ed-outdent",
      "ed-indent",
      "ed-quote",
      "ed-code-block",
    ],
    &["ed-divider", "ed-table-quick", "ed-image", "ed-slash-open"],
  ];
  for group in format_groups {
    let mut prev_right: Option<f32> = None;
    for &tid in *group {
      let (x, _, w) = node_rect(&app, tid);
      assert!(
        (w - 26.0).abs() < 0.5,
        "format button {tid} must have uniform 26px width, got {w}"
      );
      if let Some(pr) = prev_right {
        let gap = x - pr;
        assert!(
          (gap - 2.0).abs() < 0.5,
          "gap before {tid} must be uniform 2px, got {gap}"
        );
      }
      prev_right = Some(x + w);
    }
  }
  // Trigger a transient status flash; it must surface as a floating toast without
  // shifting the fixed-width sync icon or horizontal format toolbar position.
  app.press("id:ed-copy-path").unwrap();
  app.wait_for("id:app-toast").unwrap();
  app.wait_for("已复制页面路径").unwrap();

  let (status_x_after, _, status_w_after) = node_rect(&app, "ed-sync-status");
  let (bold_x_after, _, _) = node_rect(&app, "ed-bold");
  assert!(
    (status_w_after - 28.0).abs() < 1.0,
    "ed-sync-status width changed to {status_w_after}"
  );
  assert!(
    (status_x_after - status_x_before).abs() < 0.5,
    "ed-sync-status drifted horizontally: {status_x_before} -> {status_x_after}"
  );
  assert!(
    (bold_x_after - bold_x_before).abs() < 0.5,
    "inline format toolbar jumped horizontally: {bold_x_before} -> {bold_x_after}"
  );
}

#[test]
fn remote_cursor_moves_between_prose_blocks_and_leaves() {
  let mut config = EngineConfig::new(windowed_root::<MissingTextLayoutSelectionHarness>());
  config.viewport = size(px(1024.0), px(720.0));
  let mut app = Headless::start(config).unwrap();
  app.wait_for("cloudinit文件").unwrap();
  let marker = |app: &mut Headless| {
    let nodes = app.screen().layout_nodes();
    let mut markers = nodes
      .iter()
      .filter(|n| n.test_id.as_deref() == Some("peer-caret-bob"));
    let pos = markers.next().map(|n| n.bounds.origin);
    assert!(
      markers.next().is_none(),
      "old row kept a duplicate peer caret"
    );
    pos
  };
  assert!(marker(&mut app).is_none());
  app.press("id:peer-update").unwrap();
  app.wait_for("Bob").unwrap();
  let start = marker(&mut app).unwrap();
  app.press("id:peer-update").unwrap();
  app.settle();
  let moved = marker(&mut app).unwrap();
  assert!(moved.x > start.x && moved.y == start.y);
  app.press("id:peer-update").unwrap();
  app.settle();
  assert!(marker(&mut app).unwrap().y > start.y);
  app.press("id:peer-update").unwrap();
  app.settle();
  assert!(marker(&mut app).is_none());
  assert!(!app.shows("Bob"));
}

#[test]
fn regression_editor_vertical_scrollbar_stays_in_sync_with_scroll_and_drag() {
  use nsh_core::geometry::point;
  use nsh_testing::DragOptions;

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();

  let mut paste = nsh_core::PasteEvent::default();
  paste.text = (0..90)
    .map(|i| format!("滚动同步测试段落 {i:02}：用于验证右侧滚动条与页面翻动实时同步。"))
    .collect::<Vec<_>>()
    .join("\n\n");
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app
    .wait_for("滚动同步测试段落 30：用于验证右侧滚动条与页面翻动实时同步。")
    .unwrap();
  app.wait_for("id:editor-vertical-scrollbar-thumb").unwrap();
  app.settle();

  let bounds_of = |app: &Headless, tid: &str| {
    app
      .screen()
      .layout_nodes()
      .into_iter()
      .find(|n| n.test_id.as_deref() == Some(tid))
      .unwrap_or_else(|| panic!("{tid} must exist"))
      .bounds
  };

  let track = bounds_of(&app, "editor-vertical-scrollbar");
  let thumb_init = bounds_of(&app, "editor-vertical-scrollbar-thumb");
  assert!(
    thumb_init.size.height.0 >= 55.0 && thumb_init.size.height.0 < track.size.height.0 * 0.6,
    "thumb height must be proportional and >= min_thumb: track={track:?}, thumb={thumb_init:?}"
  );
  // 1. Dragging the scrollbar thumb upward must scroll back to paragraph 00.
  app
    .drag(
      "id:editor-vertical-scrollbar-thumb",
      point(px(0.0), px(-460.0)),
      DragOptions::default(),
    )
    .unwrap();
  app.settle();
  app
    .wait_for("滚动同步测试段落 00：用于验证右侧滚动条与页面翻动实时同步。")
    .unwrap();

  // 2. Dragging back downward must scroll paragraph 00 offscreen and reveal later blocks.
  app
    .drag(
      "id:editor-vertical-scrollbar-thumb",
      point(px(0.0), px(240.0)),
      DragOptions::default(),
    )
    .unwrap();
  app.settle();
  assert!(
    !app.shows("滚动同步测试段落 00：用于验证右侧滚动条与页面翻动实时同步。"),
    "dragging thumb downward must scroll paragraph 00 offscreen"
  );
  assert!(
    app
      .screen()
      .texts()
      .iter()
      .any(|t| t.contains("滚动同步测试段落 3")
        || t.contains("滚动同步测试段落 4")
        || t.contains("滚动同步测试段落 5")),
    "dragging thumb downward must advance into middle/lower paragraphs: {:?}",
    app.screen().texts()
  );
}

#[test]
fn regression_long_title_tab_truncates_copy_path_dual_mode_and_breadcrumb_rename() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  // Plan B wide single-row header (`header_width >= 1240px`).
  config.viewport = size(px(1600.0), px(900.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.wait_for("id:ed-breadcrumb-title").unwrap();
  app.wait_for("id:ed-copy-path").unwrap();
  app.wait_for("id:ed-undo").unwrap();
  app.settle();

  let node_bounds = |app: &Headless, tid: &str| {
    app
      .screen()
      .layout_nodes()
      .iter()
      .find(|n| n.test_id.as_deref() == Some(tid))
      .unwrap_or_else(|| panic!("missing node id:{tid}"))
      .bounds
  };

  // 1. Click trailing breadcrumb title -> inline rename to a very long title.
  let long_suffix = "testsdfdssdddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
  let expected_title = format!("欢迎使用 Mica{long_suffix}");
  app.press("id:ed-breadcrumb-title").unwrap();
  app.wait_for("id:ed-breadcrumb-title-input").unwrap();
  app
    .type_text("id:ed-breadcrumb-title-input", long_suffix)
    .unwrap();
  app.press_key("enter").unwrap();
  app.settle();

  assert!(
    !app
      .screen()
      .matches("id:ed-breadcrumb-title-input")
      .unwrap(),
    "submitting breadcrumb inline rename with Enter must exit edit mode"
  );
  app.wait_for("id:ed-breadcrumb-title").unwrap();
  app
    .wait_for(&format!("id:ed-breadcrumb-title >> text:{expected_title}"))
    .unwrap();
  app
    .wait_for(&format!("id:doc-tab-0 >> text:{expected_title}"))
    .unwrap();
  // 2. Top tab must stay clamped to max_w 200px and never overflow over `+`.
  let tab_b = node_bounds(&app, "doc-tab-0");
  let new_tab_b = node_bounds(&app, "tab-new-page-btn");
  assert!(
    tab_b.size.width.0 <= 201.0,
    "long title tab must clamp within 200px, got width={}",
    tab_b.size.width.0
  );
  assert!(
    tab_b.origin.x.0 + tab_b.size.width.0 <= new_tab_b.origin.x.0 + 1.0,
    "long title tab must never overflow over `+` button: tab_right={}, plus_left={}",
    tab_b.origin.x.0 + tab_b.size.width.0,
    new_tab_b.origin.x.0
  );

  // 3. Copy-path button must remain fully visible and never covered by the format toolbar.
  let copy_b = node_bounds(&app, "ed-copy-path");
  let undo_b = node_bounds(&app, "ed-undo");
  assert!(
    (copy_b.size.width.0 - 28.0).abs() < 1.5,
    "ed-copy-path must keep its full 28px width, got {}",
    copy_b.size.width.0
  );
  assert!(
    copy_b.origin.x.0 + copy_b.size.width.0 <= undo_b.origin.x.0 + 1.0,
    "ed-copy-path must not be pushed under or covered by format bar: copy_right={}, undo_left={}",
    copy_b.origin.x.0 + copy_b.size.width.0,
    undo_b.origin.x.0
  );

  // 4. Right-clicking copy-path opens dual-mode menu (directory path & full path).
  app.right_click("id:ed-copy-path").unwrap();
  app.wait_for("id:ed-copy-path-menu").unwrap();
  app.wait_for("id:ed-copy-path-dir").unwrap();
  app.wait_for("id:ed-copy-path-full").unwrap();
  app.press("id:ed-copy-path-full").unwrap();
  app.wait_for("已复制完整路径").unwrap();

  // 5. Clicking breadcrumb title again and pressing Escape cancels without renaming.
  app.press("id:ed-breadcrumb-title").unwrap();
  app.wait_for("id:ed-breadcrumb-title-input").unwrap();
  app.type_text("id:ed-breadcrumb-title-input", "").unwrap();
  app
    .type_text("id:ed-breadcrumb-title-input", "不该生效的草稿")
    .unwrap();
  app.press_key("escape").unwrap();
  app
    .wait_for_gone(
      "id:ed-breadcrumb-title-input",
      std::time::Duration::from_millis(800),
    )
    .unwrap();
  assert!(
    !app.shows("不该生效的草稿"),
    "pressing Escape in breadcrumb inline rename must discard draft"
  );
  app
    .wait_for(&format!("id:ed-breadcrumb-title >> text:{expected_title}"))
    .unwrap();
  app
    .wait_for(&format!("id:doc-tab-0 >> text:{expected_title}"))
    .unwrap();
}

#[test]
fn regression_page_width_presets_custom_clamp_hint_and_page_menu_full_width() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  // 1440px window with left sidebar (240px) + right panel (300px) leaves ~869px available room.
  config.viewport = size(px(1440.0), px(900.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  // Open right sidebar so both sidebars are open (~869px available center room).
  app.press("id:toggle-right-panel-btn").unwrap();
  app.settle();

  // Open Settings -> Appearance and verify 4 presets + custom + clamp hint.
  app.press("id:open-settings-btn").unwrap();
  app.wait_for("id:settings-page-width-wide").unwrap();
  app.wait_for("标准 · 800 px").unwrap();

  // Picking Wide (1040px) when center pane is ~869px must show the live clamp hint!
  app.press("id:settings-page-width-wide").unwrap();
  app.wait_for("宽 · 1040 px").unwrap();
  app.wait_for("id:settings-page-width-clamp-hint").unwrap();

  // Picking Compact (680px <= avail) clears the clamp hint.
  app.press("id:settings-page-width-compact").unwrap();
  app.wait_for("紧凑 · 680 px").unwrap();
  assert!(
    !app
      .screen()
      .matches("id:settings-page-width-clamp-hint")
      .unwrap(),
    "compact 680px fits inside ~869px room and must not show clamp warning"
  );

  // Clicking Custom opens the custom pixel input; stepping +40 from 680 persists Custom 720 px.
  app.press("id:settings-page-width-custom").unwrap();
  app.wait_for("id:settings-page-width-custom-input").unwrap();
  app.press("id:settings-page-width-inc").unwrap();
  app.wait_for("自定义 · 720 px").unwrap();

  // Close Settings and toggle Full Width directly from the page `⋯` menu.
  app.press_key("escape").unwrap();
  app.press("id:ed-more").unwrap();
  app.wait_for("id:page-menu-full-width").unwrap();
  app.press("id:page-menu-full-width").unwrap();
  app.settle();

  // Re-opening `⋯` shows `✓ 全宽页面`; toggling it off restores our previous custom 720 px.
  app.press("id:ed-more").unwrap();
  app
    .wait_for("id:page-menu-full-width >> text:✓ 全宽页面")
    .unwrap();
  app.press("id:page-menu-full-width").unwrap();
  app.settle();
  app.press("id:open-settings-btn").unwrap();
  app.wait_for("自定义 · 720 px").unwrap();

  // Font size shows `16 px · 标准` by default, adjusts to 19 px, and resets back to 16 px · 标准.
  app.wait_for("16 px · 标准").unwrap();
  app.press("id:settings-font-px-19").unwrap();
  app.wait_for("19 px").unwrap();
  app.press("id:settings-font-px-reset").unwrap();
  app.wait_for("16 px · 标准").unwrap();
}

#[test]
fn regression_editor_surfaces_keep_ime_sink_focus_across_presses() {
  use std::collections::HashMap;
  use std::sync::{Arc, Mutex};

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  let focusable_by_id: Arc<Mutex<HashMap<nsh_core::NodeId, Option<bool>>>> =
    Arc::new(Mutex::new(HashMap::new()));
  let focusable_sink = focusable_by_id.clone();
  app.observe(move |_label, batch| {
    let mut map = focusable_sink.lock().unwrap();
    for item in &batch.items {
      if let nsh_core::MountItem::ViewProps { id, props } = item {
        map.insert(*id, props.focusable);
      }
    }
  });

  app.wait_for("欢迎使用 Mica").unwrap();

  // Create a fresh page, submit title with Enter, and click block-text-0 + format bar.
  app.press("id:new-page-btn").unwrap();
  app.wait_for("id:page-title-input").unwrap();
  app
    .type_text("id:page-title-input", "FocusGuardPage")
    .unwrap();
  app.press_key("enter").unwrap();
  app.settle();

  // NSH #3846 blurs active `.nsh-field` on primary mousedown (after `pointerdown`'s
  // `on_press_down` has already focused `mica-editor-ime-sink`) unless the clicked
  // editor surface or an ancestor explicitly sets `focusable(false)`.
  let block_text_id = app.screen().id("id:block-text-0").unwrap();
  assert_eq!(
    focusable_by_id.lock().unwrap().get(&block_text_id).copied(),
    Some(Some(false)),
    "block-text-0 must set focusable(false) so Web mousedown does not blur mica-editor-ime-sink"
  );
  let append_zone_id = app.screen().id("id:editor-bottom-append-zone").unwrap();
  assert_eq!(
    focusable_by_id
      .lock()
      .unwrap()
      .get(&append_zone_id)
      .copied(),
    Some(Some(false)),
    "editor-bottom-append-zone must set focusable(false)"
  );

  // Clicking `block-text-0` then typing into the IME sink and pressing a format
  // toolbar button (`ed-bold`) must NOT blur `mica-editor-ime-sink` — subsequent
  // Backspace still deletes the last character!
  app.press("id:block-text-0").unwrap();
  app
    .type_text("id:mica-editor-ime-sink", "FocusOKZ")
    .unwrap();
  app.wait_for("FocusOKZ").unwrap();
  app.press("id:ed-bold").unwrap();
  app.press_key("backspace").unwrap();
  app.settle();
  assert!(
    app
      .screen()
      .texts()
      .iter()
      .any(|t| t.contains("FocusOK") && !t.contains("FocusOKZ")),
    "pressing format toolbar button must keep mica-editor-ime-sink focused for subsequent Backspace; texts={:?}",
    app.screen().texts()
  );
}

#[test]
fn regression_keycap_and_vs16_emoji_receive_color_emoji_font_span() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();

  let mut paste = nsh_core::PasteEvent::default();
  paste.text = "### 1️⃣ 低时延（Latency）\n\n### 2️⃣ 高带宽 ⚠️".to_owned();
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app.wait_for("1️⃣ 低时延（Latency）").unwrap();
  app.wait_for("2️⃣ 高带宽 ⚠️").unwrap();

  let keycap_style = app
    .screen()
    .span_style("id:block-text-0 >> text:1️⃣")
    .expect("1️⃣ span style must resolve");
  assert_eq!(
    keycap_style.font_family.map(|f| f.name().to_string()),
    Some(mica_rust::mica_theme::EMOJI_FONT_FAMILY.to_owned()),
    "keycap emoji span must explicitly use EMOJI_FONT_FAMILY"
  );
  assert_eq!(
    keycap_style.font_weight, 400,
    "keycap emoji span must use Normal weight so DirectWrite does not distort color emoji"
  );

  let heading_style = app
    .screen()
    .span_style("id:block-text-0 >> text:低时延")
    .expect("heading text span style must resolve");
  assert_eq!(
    heading_style.font_weight, 600,
    "adjacent heading text must retain SemiBold weight"
  );
  assert_ne!(
    heading_style.font_family.map(|f| f.name().to_string()),
    Some(mica_rust::mica_theme::EMOJI_FONT_FAMILY.to_owned()),
    "adjacent heading text must not inherit EMOJI_FONT_FAMILY"
  );

  let warn_style = app
    .screen()
    .span_style("id:block-text-1 >> text:⚠️")
    .expect("⚠️ span style must resolve");
  assert_eq!(
    warn_style.font_family.map(|f| f.name().to_string()),
    Some(mica_rust::mica_theme::EMOJI_FONT_FAMILY.to_owned()),
    "VS16 BMP emoji span must explicitly use EMOJI_FONT_FAMILY"
  );
}

#[test]
fn regression_document_typography_line_height_spacing_doc_info_and_outline_dock() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  // Document info bar is hidden by default.
  assert!(!app.screen().matches("id:editor-doc-info-bar").unwrap());
  assert!(!app.screen().matches("id:outline-left-dock").unwrap());

  // Open Settings -> Appearance tab and toggle line height, paragraph spacing, doc info, and left outline dock.
  app.press("id:open-settings-btn").unwrap();
  app.wait_for("id:settings-tab-appearance").unwrap();
  app.press("id:settings-tab-appearance").unwrap();
  app.wait_for("id:settings-line-height-relaxed").unwrap();
  app.press("id:settings-line-height-relaxed").unwrap();
  app.press("id:settings-para-spacing-relaxed").unwrap();
  app.press("id:settings-switch-doc-info").unwrap();
  app.press("id:settings-outline-dock-left").unwrap();
  app.press_key("escape").unwrap();
  app.settle();

  // Document info bar renders created/updated metadata below title, and outline docks on the left!
  app.wait_for("id:editor-doc-info-bar").unwrap();
  app.wait_for("id:outline-left-dock").unwrap();

  // Setting outline dock to Off closes the docked outline cleanly.
  app.press("id:open-settings-btn").unwrap();
  app.press("id:settings-tab-appearance").unwrap();
  app.press("id:settings-outline-dock-off").unwrap();
  app.press_key("escape").unwrap();
  app.settle();
  assert!(!app.screen().matches("id:outline-left-dock").unwrap());
}

#[test]
fn regression_inline_math_renders_ratex_svg_and_opens_popover_on_click() {
  use nsh_core::geometry::point;

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();

  let mut paste = nsh_core::PasteEvent::default();
  paste.text = "### 2.3 $N(N-1)/2$ 全互联扩展瓶颈的数学推导\n\n\
- 当 $N = 10$ 台时，需维护 $45$ 条会话（尚可人工维护）；\n\
- 当 $N = 100$ 台时，飙升至 **$4,950$ 条会话**；\n\n\
| 架构维度 | 域内路由 |\n\
| :--- | :--- |\n\
| **选路价值函数** | **性能最优**：最小化路径物理开销累加和 $\\min \\sum \\text{Metric}$ |"
    .to_owned();
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();

  app.wait_for("id:inline-math-svg").unwrap();
  app.settle();

  // 1. All 6 inline formulas render as sized RaTeX SVG attachments (heading + 2 bullets + table cell).
  let math_nodes: Vec<_> = app
    .screen()
    .layout_nodes()
    .into_iter()
    .filter(|n| n.test_id.as_deref() == Some("inline-math-svg"))
    .collect();
  assert_eq!(
    math_nodes.len(),
    6,
    "expected 6 inline RaTeX SVG attachments (heading + 2 bullets + table cell), got {}",
    math_nodes.len()
  );
  for node in &math_nodes {
    assert!(
      node.bounds.size.width.0 > 6.0 && node.bounds.size.height.0 > 8.0,
      "inline math SVG attachment must have non-zero laid-out dimensions: {:?}",
      node.bounds
    );
  }

  // 2. Clicking on the `$N = 10$` inline SVG in `block-text-1` opens `inline-math-popover`.
  let b1 = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|n| n.test_id.as_deref() == Some("block-text-1"))
    .expect("block-text-1 must exist");
  let n10_node = math_nodes
    .iter()
    .find(|n| {
      n.bounds.origin.y.0 >= b1.bounds.origin.y.0 - 4.0
        && n.bounds.origin.y.0 <= b1.bounds.origin.y.0 + b1.bounds.size.height.0 + 4.0
    })
    .expect("first bullet must contain an inline-math-svg node");
  let click_local = point(
    px((n10_node.bounds.origin.x.0 - b1.bounds.origin.x.0) + n10_node.bounds.size.width.0 * 0.5),
    px((n10_node.bounds.origin.y.0 - b1.bounds.origin.y.0) + n10_node.bounds.size.height.0 * 0.5),
  );
  app.press_at("id:block-text-1", click_local).unwrap();
  app.wait_for("id:inline-math-popover").unwrap();

  // 3. Clicking plain text away from the formula dismisses the popover cleanly.
  app
    .press_at("id:block-text-1", point(px(4.0), px(12.0)))
    .unwrap();
  app.settle();
  assert!(
    !app.screen().matches("id:inline-math-popover").unwrap(),
    "clicking plain text before an inline math SVG must close the popover"
  );
}

#[test]
fn regression_toolbar_and_bubble_code_block_converts_selected_lines_and_skips_tables() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  // Case 1: Single selected line + top toolbar `ed-code-block` converts the line
  // in place into a code block instead of inserting an empty code block below.
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  app.type_text("id:mica-rich-editor", "四方达").unwrap();
  app.wait_for("四方达").unwrap();
  app.press_key("ctrl+a").unwrap();
  app.settle();
  app.press("id:ed-code-block").unwrap();
  app.wait_for("id:code-block-editor").unwrap();
  app.wait_for("四方达").unwrap();
  assert!(
    !app.shows("输入代码..."),
    "converting a selected non-empty line to a code block must keep its text instead of inserting an empty code block"
  );

  // Clicking `ed-code-block` again on the single code block toggles it back to prose.
  app.press("id:ed-code-block").unwrap();
  app
    .wait_for_gone(
      "id:node-view-code-block",
      std::time::Duration::from_millis(800),
    )
    .unwrap();
  app.wait_for("四方达").unwrap();

  // Case 2: Multi-line selection (paragraph + unordered list + ordered list) +
  // floating bubble `bubble-code-block` merges all selected lines into ONE code block.
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  app.type_text("id:mica-rich-editor", "alpha line").unwrap();
  app.press_key("enter").unwrap();
  app
    .type_text("id:mica-rich-editor", "- bullet line")
    .unwrap();
  app.press_key("enter").unwrap();
  app.press_key("enter").unwrap();
  app
    .type_text("id:mica-rich-editor", "1. ordered line")
    .unwrap();
  app.wait_for("ordered line").unwrap();
  app.press_key("ctrl+a").unwrap();
  app.wait_for("id:bubble-code-block").unwrap();
  app.press("id:bubble-code-block").unwrap();
  app.wait_for("id:code-block-editor").unwrap();
  app
    .wait_for("alpha line\nbullet line\nordered line")
    .unwrap();

  // Case 3: When a table cell is focused, clicking `ed-code-block`, `ed-list`,
  // or `ed-ordered` must be a no-op (must not destroy the table or mutate other blocks).
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  app.type_text("id:mica-rich-editor", "keep prose").unwrap();
  app.wait_for("keep prose").unwrap();
  app.press("id:ed-table-quick").unwrap();
  app.wait_for("id:table-cell-1-0-0").unwrap();
  app.press("id:table-cell-1-0-0").unwrap();
  app.wait_for("id:table-cell-input-1-0-0").unwrap();
  app
    .type_text("id:table-cell-input-1-0-0", "cell_ok")
    .unwrap();
  app.wait_for("cell_ok").unwrap();
  app.press("id:ed-code-block").unwrap();
  app.press("id:ed-list").unwrap();
  app.press("id:ed-ordered").unwrap();
  app.settle();
  let has_tid = |app: &mut Headless, tid: &str| {
    app
      .screen()
      .layout_nodes()
      .into_iter()
      .any(|n| n.test_id.as_deref() == Some(tid))
  };
  assert!(
    has_tid(&mut app, "table-cell-1-0-0"),
    "toolbar block-type actions must leave focused table intact"
  );
  assert!(
    !has_tid(&mut app, "node-view-code-block"),
    "clicking code-block while a table is focused must not convert the table or unrelated prose"
  );
  app.wait_for("cell_ok").unwrap();
  app.wait_for("keep prose").unwrap();
}

/// Deterministic multi-line wrapping `TextEngine` for regression testing native
/// `TextGeometry` across variable-width CJK, bold, monospace inline-code pills,
/// and `nsh-core`'s synthetic span-padding placeholder attachments
/// (`ATTACHMENT_CHAR` and `PADDING_GLUE`). Unlike `ApproxTextEngine` (which lays
/// out every block as a single unwrapped line), this engine wraps across multiple
/// lines and computes exact per-cluster edges just like DirectWrite / CoreText.
struct RichWrappingTestTextEngine;

#[derive(Clone)]
struct RichTestCell {
  start: u32,
  end: u32,
  width: f32,
  is_newline: bool,
  is_attachment: bool,
}

#[derive(Clone)]
struct RichTestPrepared {
  cells: Vec<RichTestCell>,
  line_h: f32,
}

#[derive(Clone)]
struct RichTestLine {
  info: nsh_core::TextLine,
  stops: Vec<(u32, u32, f32, f32)>,
}

struct RichTestLayout {
  lines: Vec<RichTestLine>,
  attachments: Vec<Option<nsh_core::Point<nsh_core::Points>>>,
}

impl RichTestPrepared {
  fn flow(
    &self,
    max_w: f32,
  ) -> (
    Vec<RichTestLine>,
    Vec<Option<nsh_core::Point<nsh_core::Points>>>,
    f32,
  ) {
    use nsh_core::{Points, TextLine, geometry::point};
    let limit = if max_w.is_finite() && max_w > 24.0 {
      max_w
    } else {
      f32::INFINITY
    };
    let mut lines: Vec<RichTestLine> = Vec::new();
    let mut attachments: Vec<Option<nsh_core::Point<Points>>> = Vec::new();
    let mut cur_stops: Vec<(u32, u32, f32, f32)> = Vec::new();
    let mut line_start = 0u32;
    let mut line_end = 0u32;
    let mut x = 0.0f32;
    let mut row = 0usize;
    let mut widest = 0.0f32;

    let flush = |lines: &mut Vec<RichTestLine>,
                 cur_stops: &mut Vec<(u32, u32, f32, f32)>,
                 line_start: u32,
                 line_end: u32,
                 x: f32,
                 row: usize,
                 line_h: f32,
                 widest: &mut f32| {
      *widest = widest.max(x);
      lines.push(RichTestLine {
        info: TextLine {
          text: String::new(),
          start: line_start,
          end: line_end,
          x: Points(0.0),
          y: Points(row as f32 * line_h),
          width: Points(x),
          height: Points(line_h),
          ascender: Points(line_h * 0.78),
          descender: Points(line_h * 0.22),
          cap_height: Points(line_h * 0.60),
          x_height: Points(line_h * 0.44),
        },
        stops: std::mem::take(cur_stops),
      });
    };

    for cell in &self.cells {
      if cell.is_newline {
        flush(
          &mut lines,
          &mut cur_stops,
          line_start,
          cell.start,
          x,
          row,
          self.line_h,
          &mut widest,
        );
        row += 1;
        line_start = cell.end;
        line_end = cell.end;
        x = 0.0;
        continue;
      }
      if x > 0.0 && cell.width > 0.0 && x + cell.width > limit {
        flush(
          &mut lines,
          &mut cur_stops,
          line_start,
          cell.start,
          x,
          row,
          self.line_h,
          &mut widest,
        );
        row += 1;
        line_start = cell.start;
        x = 0.0;
      }
      if cell.is_attachment {
        attachments.push(Some(point(Points(x), Points(row as f32 * self.line_h))));
      }
      if cell.width > 0.0 {
        cur_stops.push((cell.start, cell.end, x, cell.width));
      }
      x += cell.width;
      line_end = cell.end;
    }

    flush(
      &mut lines,
      &mut cur_stops,
      line_start,
      line_end,
      x,
      row,
      self.line_h,
      &mut widest,
    );
    (lines, attachments, widest)
  }
}

impl nsh_core::TextEngine for RichWrappingTestTextEngine {
  type Prepared = RichTestPrepared;

  fn prepare(&self, text: &nsh_core::AttributedText) -> Self::Prepared {
    let default_font = text
      .spans
      .iter()
      .map(|s| s.style.font_size.0)
      .fold(0.0f32, f32::max)
      .max(14.0);
    let line_h = text
      .spans
      .iter()
      .map(|s| {
        if s.style.line_height.0 > 0.0 {
          s.style.line_height.0
        } else {
          s.style.font_size.0.max(14.0) * 1.4
        }
      })
      .fold(0.0f32, f32::max)
      .max(default_font * 1.4);
    let mut cells = Vec::new();
    let mut u16_off = 0u32;
    for ch in text.text.chars() {
      let len = ch.len_utf16() as u32;
      let span_style = text
        .spans
        .iter()
        .find(|s| u16_off >= s.start && u16_off < s.end)
        .map(|s| s.style);
      let font_px = span_style
        .map(|s| s.font_size.0)
        .filter(|&px| px > 1.0)
        .unwrap_or(default_font);
      let is_bold = span_style.is_some_and(|s| s.font_weight >= 600);
      let is_code_pill = span_style.is_some_and(|s| s.background.is_some());
      let (width, is_newline, is_attachment) = if ch == '\n' {
        (0.0, true, false)
      } else if ch == nsh_core::ATTACHMENT_CHAR {
        let aw = text
          .attachments
          .iter()
          .find(|a| a.index == u16_off)
          .map_or(0.0, |a| a.width.0);
        (aw, false, true)
      } else if ch == '\u{2060}' || ch == '\u{200B}' {
        (0.0, false, false)
      } else if ch >= '\u{2E80}' {
        (font_px * if is_bold { 1.06 } else { 1.0 }, false, false)
      } else if is_code_pill {
        (font_px * 0.62, false, false)
      } else if is_bold {
        (font_px * 0.60, false, false)
      } else {
        (font_px * 0.52, false, false)
      };
      cells.push(RichTestCell {
        start: u16_off,
        end: u16_off + len,
        width,
        is_newline,
        is_attachment,
      });
      u16_off += len;
    }
    RichTestPrepared {
      cells,
      line_h: line_h.max(16.0),
    }
  }

  fn measure(
    &self,
    prepared: &Self::Prepared,
    max_width: Option<nsh_core::Points>,
  ) -> nsh_core::Size<nsh_core::Points> {
    let limit = max_width.map_or(f32::INFINITY, |w| w.0);
    let (lines, _, widest) = prepared.flow(limit);
    size(px(widest), px(lines.len().max(1) as f32 * prepared.line_h))
  }

  fn layout(
    &self,
    prepared: &Self::Prepared,
    sz: nsh_core::Size<nsh_core::Points>,
  ) -> nsh_core::TextLayout {
    let (lines, attachments, _) = prepared.flow(sz.width.0);
    nsh_core::TextLayout(std::sync::Arc::new(RichTestLayout { lines, attachments }))
  }

  fn lines(&self, layout: &nsh_core::TextLayout) -> Vec<nsh_core::TextLine> {
    layout
      .downcast::<RichTestLayout>()
      .map_or_else(Vec::new, |l| {
        l.lines.iter().map(|r| r.info.clone()).collect()
      })
  }

  fn attachments(
    &self,
    layout: &nsh_core::TextLayout,
  ) -> Vec<Option<nsh_core::Point<nsh_core::Points>>> {
    layout
      .downcast::<RichTestLayout>()
      .map_or_else(Vec::new, |l| l.attachments.clone())
  }

  fn hit_test(
    &self,
    layout: &nsh_core::TextLayout,
    p: nsh_core::Point<nsh_core::Points>,
  ) -> nsh_core::TextPosition {
    use nsh_core::{Affinity, TextPosition};
    let Some(l) = layout.downcast::<RichTestLayout>() else {
      return TextPosition::default();
    };
    let Some(k) = l
      .lines
      .iter()
      .position(|row| p.y.0 < row.info.y.0 + row.info.height.0)
      .or_else(|| l.lines.len().checked_sub(1))
    else {
      return TextPosition::default();
    };
    let row = &l.lines[k];
    let mut best: Option<(f32, u32)> = None;
    for &(start, end, x, w) in &row.stops {
      for (edge, off) in [(x, start), (x + w, end)] {
        let d = (p.x.0 - edge).abs();
        if best.is_none_or(|b| d < b.0) {
          best = Some((d, off));
        }
      }
    }
    let offset = best.map_or(row.info.start, |(_, o)| o);
    let wrapped = offset == row.info.end
      && l
        .lines
        .get(k + 1)
        .is_some_and(|next| next.info.start == offset);
    TextPosition::new(
      offset,
      if wrapped {
        Affinity::Upstream
      } else {
        Affinity::Downstream
      },
    )
  }

  fn caret_rect(
    &self,
    layout: &nsh_core::TextLayout,
    position: nsh_core::TextPosition,
  ) -> Option<nsh_core::Bounds<nsh_core::Points>> {
    use nsh_core::{Bounds, Points, geometry::point};
    let l = layout.downcast::<RichTestLayout>()?;
    let idx = position.line_in(l.lines.iter().map(|r| r.info.start..r.info.end))?;
    let row = &l.lines[idx];
    let o = position.offset.clamp(row.info.start, row.info.end);
    let x = if let Some(&(_, _, sx, _)) = row.stops.iter().find(|&&(s, _, _, _)| s == o) {
      sx
    } else if let Some(&(_, _, sx, sw)) = row
      .stops
      .iter()
      .filter(|&&(s, _, _, _)| s < o)
      .max_by_key(|&&(s, _, _, _)| s)
    {
      sx + sw
    } else {
      row.info.x.0
    };
    Some(Bounds::new(
      point(Points(x), row.info.y),
      size(Points(0.0), row.info.height),
    ))
  }

  fn range_rects(
    &self,
    layout: &nsh_core::TextLayout,
    range: std::ops::Range<u32>,
    out: &mut Vec<nsh_core::Bounds<nsh_core::Points>>,
  ) {
    use nsh_core::{Bounds, Points, geometry::point};
    let Some(l) = layout.downcast::<RichTestLayout>() else {
      return;
    };
    for row in &l.lines {
      let mut seg: Option<(f32, f32)> = None;
      for &(start, _end, x, w) in &row.stops {
        if start < range.start || start >= range.end {
          continue;
        }
        seg = match seg {
          Some((a, b)) => Some((a.min(x), b.max(x + w))),
          None => Some((x, x + w)),
        };
      }
      if let Some((a, b)) = seg {
        out.push(Bounds::new(
          point(Points(a), row.info.y),
          size(Points(b - a), row.info.height),
        ));
      }
    }
  }

  fn register_font(&self, _: &[u8]) -> Result<(), String> {
    Ok(())
  }
}

#[test]
fn regression_inline_code_and_bold_caret_selection_hit_test_and_split() {
  use nsh_core::geometry::point;
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  config.environment.idiom = nsh_core::platform::Idiom::Desktop;
  let mut app = Headless::start_with_text_engine(config, || RichWrappingTestTextEngine).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  // Case 1: Ordered list item packed with 9 inline code pills + bold + CJK
  // (reproduces user screenshots 1 & 2 where synthetic span-padding spacers
  // broke TextLayout offsets, cutting off "归属。" and blocking end-of-line caret).
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  let mut paste1 = nsh_core::PasteEvent::default();
  paste1.text = "1. **`W6510-OOB-Leaf-01 / 02` 带外管理口 `eth0` 失联**：两台 Leaf 的 `eth0`（`10.2.51.7/.8`）链路状态均为 `up/up` 且路由正确指向 `10.2.51.254`，但实测无法 ping 通网关，目前只能依赖带内 `10.2.50.7/.8` 登录。需现场核查两台 Leaf `eth0` 跳线落点及对端 `VLAN 51` 归属。".into();
  let has_substr =
    |app: &Headless, needle: &str| app.screen().texts().iter().any(|t| t.contains(needle));

  app.paste("id:mica-editor-ime-sink", &paste1).unwrap();
  app.wait_for("id:block-text-0").unwrap();
  app.settle();
  assert!(
    has_substr(&app, "VLAN 51 归属。"),
    "pasted ordered list item must render full trailing text: {:?}",
    app.screen().texts()
  );

  // Step 1A: Drag-select with desktop mouse (PressDown -> MouseMove -> MouseUp)
  // from top-left to bottom-right past the end of `block-text-0`:
  // - Selection highlight rectangles MUST cover all 3 wrapped lines;
  // - Pressing Backspace MUST delete trailing "归属。" cleanly (reproduces Bug 1).
  let b0_drag = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|n| n.test_id.as_deref() == Some("block-text-0"))
    .expect("block-text-0 for drag selection");
  assert!(
    b0_drag.bounds.size.height.0 >= 50.0,
    "9-inline-code-pill paragraph must wrap across multiple lines, got height={}",
    b0_drag.bounds.size.height.0
  );
  let drag_start_local = point(px(2.0), px(6.0));
  let drag_start_page = point(
    b0_drag.bounds.origin.x + drag_start_local.x,
    b0_drag.bounds.origin.y + drag_start_local.y,
  );
  let drag_end_local = point(
    px((b0_drag.bounds.size.width.0 - 4.0).max(16.0)),
    px((b0_drag.bounds.size.height.0 - 4.0).max(8.0)),
  );
  let drag_end_page = point(
    b0_drag.bounds.origin.x + drag_end_local.x,
    b0_drag.bounds.origin.y + drag_end_local.y,
  );
  {
    use nsh_core::{
      EventKind, EventPayload, MouseButton, MouseEvent, PressEvent, keymap::Modifiers,
    };
    let control = app.engine().control();
    control.dispatch_event(
      b0_drag.id,
      EventKind::PressDown,
      EventPayload::Press(PressEvent {
        position: drag_start_local,
        page_position: drag_start_page,
        modifiers: Modifiers::default(),
        clicks: 1,
      }),
    );
    control.dispatch_event(
      b0_drag.id,
      EventKind::MouseMove,
      EventPayload::Mouse(MouseEvent::new(
        drag_end_local,
        drag_end_page,
        Modifiers::default(),
        Some(MouseButton::Left),
      )),
    );
    control.dispatch_event(
      b0_drag.id,
      EventKind::MouseUp,
      EventPayload::Mouse(MouseEvent::released(
        drag_end_local,
        drag_end_page,
        Modifiers::default(),
        MouseButton::Left,
      )),
    );
  }
  app.wait_for("id:mica-editor-selection-rect").unwrap();
  let sel_rects: Vec<_> = app
    .screen()
    .layout_nodes()
    .into_iter()
    .filter(|n| n.test_id.as_deref() == Some("mica-editor-selection-rect"))
    .map(|n| n.bounds)
    .collect();
  assert!(
    sel_rects.len() >= 3,
    "dragging full 3-line paragraph with 9 inline code pills must highlight all wrapped lines, got {} rects: {:?}",
    sel_rects.len(),
    sel_rects
  );
  app.press_key("backspace").unwrap();
  app.settle();
  assert!(
    !has_substr(&app, "归属。"),
    "drag-selecting to bottom-right of paragraph with 9 inline code pills must include trailing '归属。', got: {:?}",
    app.screen().texts()
  );

  // Undo deletion and test Step 1B: move caret to Home, click past the right
  // edge on the bottom line of `block-text-0`, and type "TAIL". With native
  // `TextGeometry`, the caret MUST reach the true line end after "归属。".
  app.press_key("ctrl+z").unwrap();
  app.settle();
  assert!(
    has_substr(&app, "VLAN 51 归属。"),
    "ctrl+z must restore full paragraph before end-of-line click test: {:?}",
    app.screen().texts()
  );
  app.press_key("home").unwrap();
  app.settle();
  let b0 = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|n| n.test_id.as_deref() == Some("block-text-0"))
    .expect("block-text-0 must exist")
    .bounds;
  app
    .press_at(
      "id:block-text-0",
      point(
        px((b0.size.width.0 - 8.0).max(16.0)),
        px((b0.size.height.0 - 8.0).max(8.0)),
      ),
    )
    .unwrap();
  app.settle();
  app.type_text("id:mica-editor-ime-sink", "TAIL").unwrap();
  app.settle();
  assert!(
    has_substr(&app, "归属。TAIL"),
    "clicking past last line after 9 inline code pills must place caret at true line end, got: {:?}",
    app.screen().texts()
  );

  // Case 2: Paragraph with bold spans + inline code pills ("VLAN 10",
  // "VLAN 30/40/50/51/60") -> click at the exact rendered caret position right
  // after "Spine。" and press Enter. "Spine。" MUST stay on block 0, and "W6940"
  // MUST start block 1 (reproduces user screenshots 3, 4 & 5: visual caret and
  // hit-test must agree to the exact glyph boundary with zero drift).
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  let mut paste2 = nsh_core::PasteEvent::default();
  paste2.text = "AIS 的六台 Micas 交换机分为三层角色：两台 **W6940 TAN Leaf** 接入 32 台 B200 节点的高速以太业务网并承载 `VLAN 10` 网关；两台 **W6510 OOB Spine** 承载管理网、带外管理网关（`VLAN 30/40/50/51/60`）及站内三层路由核心；两台 **W6510 OOB Leaf** 承担 1G 服务器 BMC/IPMI、以太网交换机/防火墙/QM9700 IB 主控交换机带外口二层接入并双归上联 Spine。W6940 与 W6510 Spine 之间运行两 AS 四条 100G eBGP + BFD。".into();
  app.paste("id:mica-editor-ime-sink", &paste2).unwrap();
  app.wait_for("id:block-text-0").unwrap();
  app.settle();
  assert!(
    has_substr(&app, "Spine。W6940"),
    "pasted Spine paragraph must render: {:?}",
    app.screen().texts()
  );

  // Move caret via keyboard to right after "Spine。", capture its rendered
  // visual `(cx, cy)`, then click that EXACT `(cx, cy)` point and press Enter.
  let suffix = "W6940 与 W6510 Spine 之间运行两 AS 四条 100G eBGP + BFD。";
  for _ in 0..suffix.chars().count() {
    app.press_key("left").unwrap();
  }
  app.settle();

  let b0_2 = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|n| n.test_id.as_deref() == Some("block-text-0"))
    .expect("block-text-0 for Spine paragraph")
    .bounds;
  let caret_node = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|n| n.test_id.as_deref() == Some("mica-active-caret"))
    .expect("caret must be visible after Spine。")
    .bounds;
  let click_x = (caret_node.origin.x.0 - b0_2.origin.x.0 + 1.0).max(0.0);
  let click_y = (caret_node.origin.y.0 - b0_2.origin.y.0 + caret_node.size.height.0 * 0.5).max(1.0);

  // Move caret away to start of paragraph first, then click the exact visual
  // coordinates where the caret was drawn right after "Spine。".
  app.press_key("home").unwrap();
  app.settle();
  app
    .press_at("id:block-text-0", point(px(click_x), px(click_y)))
    .unwrap();
  app.settle();
  app.press_key("enter").unwrap();
  app.settle();

  // Verify split happened EXACTLY between "Spine。" and "W6940":
  // "Spine。" stays on block 0, "W6940" starts block 1, and "Spine。W6940" is split!
  assert!(
    !has_substr(&app, "Spine。W6940"),
    "Enter after clicking visual caret behind Spine。 must split right between Spine。 and W6940, got: {:?}",
    app.screen().texts()
  );
  assert!(
    has_substr(&app, "双归上联 Spine。"),
    "Spine。 must remain at the end of block 0, got: {:?}",
    app.screen().texts()
  );
  app.wait_for("id:block-text-1").unwrap();
  // Verify block-text-1 starts with "W6940" (not "Spine。") by typing a marker.
  app
    .type_text("id:mica-editor-ime-sink", "SPLIT_HERE:")
    .unwrap();
  app.settle();
  assert!(
    has_substr(&app, "SPLIT_HERE:W6940"),
    "block 1 must start right at W6940 after Enter, got: {:?}",
    app.screen().texts()
  );
}

#[test]
fn regression_issue_213_android_soft_keyboard_enter_splits_paragraph_and_confirms_slash_menu() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(390.0), px(844.0));
  config.environment.os = nsh_core::platform::Os::Android;
  config.environment.idiom = nsh_core::platform::Idiom::Phone;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  // Create a fresh page from mobile top bar or drawer if needed; focus the body directly.
  app.wait_for("id:mica-editor-ime-sink").unwrap();
  app.press("id:block-text-0").unwrap();
  app.settle();

  let block_count = |app: &Headless| {
    app
      .screen()
      .layout_nodes()
      .iter()
      .filter(|n| {
        n.test_id
          .as_deref()
          .is_some_and(|id| id.starts_with("block-text-"))
      })
      .count()
  };

  let initial_blocks = block_count(&app);

  // Type a marker on the active block, then simulate Android soft keyboard Enter
  // (`InputBox.onEditorAction` -> `KeyPress("Enter")` + `SubmitEditing`, WITHOUT
  // firing a desktop hardware `KeyDown("enter")` shortcut).
  app
    .type_text("id:mica-editor-ime-sink", "MOBILE_LINE_ONE")
    .unwrap();
  app.settle();
  app.submit("id:mica-editor-ime-sink").unwrap();
  app.settle();

  // Must split into exactly ONE new block (never zero, and never double-split).
  let after_enter_blocks = block_count(&app);
  assert_eq!(
    after_enter_blocks,
    initial_blocks + 1,
    "Android soft-keyboard Enter must split into exactly one new block (before={initial_blocks}, after={after_enter_blocks})"
  );

  // Typing immediately after Android Enter must land on the newly created block.
  app
    .type_text("id:mica-editor-ime-sink", "MOBILE_LINE_TWO")
    .unwrap();
  app.settle();
  assert!(
    app
      .screen()
      .texts()
      .iter()
      .any(|t| t.contains("MOBILE_LINE_ONE")),
    "first line text must remain preserved: {:?}",
    app.screen().texts()
  );
  assert!(
    app
      .screen()
      .texts()
      .iter()
      .any(|t| t.contains("MOBILE_LINE_TWO")),
    "second line text must appear on the new block after Android Enter: {:?}",
    app.screen().texts()
  );
  assert!(
    !app
      .screen()
      .texts()
      .iter()
      .any(|t| t.contains("MOBILE_LINE_ONEMOBILE_LINE_TWO")),
    "lines must be split across distinct blocks rather than concatenated: {:?}",
    app.screen().texts()
  );

  // Android soft-keyboard Enter must also confirm the `/` slash command menu.
  app.submit("id:mica-editor-ime-sink").unwrap();
  app.settle();
  app.type_text("id:mica-editor-ime-sink", "/h1").unwrap();
  app.wait_for("id:slash-menu").unwrap();
  app.submit("id:mica-editor-ime-sink").unwrap();
  app
    .wait_for_gone("id:slash-menu", std::time::Duration::from_secs(3))
    .unwrap();
}

/// Issue #229: moving the pointer upward from a non-focused code block card
/// onto its top-right external toolbar MUST keep the toolbar mounted and
/// clickable instead of firing `on_mouse_leave` and vanishing.
#[test]
fn regression_code_block_hover_toolbar_stays_visible_when_moving_cursor_onto_toolbar() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();

  let mut paste = nsh_core::PasteEvent::default();
  paste.text = concat!(
    "关键输出（跨 boot 状态变化）：\n\n",
    "```bash\necho hello\nsudo journalctl --list-boots\n```\n\n",
    "收尾正文段落",
  )
  .into();
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app.wait_for("关键输出（跨 boot 状态变化）：").unwrap();
  app.wait_for("收尾正文段落").unwrap();
  app.wait_for("id:code-block-card").unwrap();

  // Resting state: caret is in the trailing prose paragraph, NOT inside the
  // code block, so the toolbar must be hidden.
  app
    .wait_for_gone(
      "id:code-block-toolbar",
      std::time::Duration::from_millis(200),
    )
    .unwrap();

  // Hovering the code block card reveals the external top-right toolbar.
  app.hover("id:code-block-card").unwrap();
  app.wait_for("id:code-block-toolbar").unwrap();
  app.wait_for("id:code-lang-btn").unwrap();
  {
    let nodes = app.screen().layout_nodes();
    let tb = nodes
      .iter()
      .find(|n| n.test_id.as_deref() == Some("code-block-toolbar"))
      .expect("code-block-toolbar visible on card hover")
      .bounds;
    let card = nodes
      .iter()
      .find(|n| n.test_id.as_deref() == Some("code-block-card"))
      .expect("code-block-card laid out")
      .bounds;
    let scroll = nodes
      .iter()
      .find(|n| n.test_id.as_deref() == Some("code-block-scroll"))
      .expect("code-block-scroll laid out")
      .bounds;
    assert!(
      tb.origin.y.0 + tb.size.height.0 <= card.origin.y.0 + 0.5,
      "code-block-toolbar must sit outside above the shaded code card (toolbar={tb:?}, card={card:?})"
    );
    assert!(
      tb.origin.y.0 + tb.size.height.0 <= scroll.origin.y.0,
      "code-block-toolbar must not overlap code-block-scroll (toolbar={tb:?}, scroll={scroll:?})"
    );
    let tb_right = tb.origin.x.0 + tb.size.width.0;
    let card_right = card.origin.x.0 + card.size.width.0;
    assert!(
      (tb_right - card_right).abs() <= 1.5,
      "code-block-toolbar right edge should align flush with code card right edge (tb_right={tb_right}, card_right={card_right})"
    );
  }

  // Moving the pointer upward onto `code-lang-btn` (outside the card bounds)
  // MUST keep the toolbar alive well past the 75ms leave debounce window.
  app.hover("id:code-lang-btn").unwrap();
  assert!(
    app
      .wait_for_gone(
        "id:code-block-toolbar",
        std::time::Duration::from_millis(180),
      )
      .is_err(),
    "toolbar must remain visible while cursor hovers toolbar outside code card"
  );

  // Clicking the toolbar button opens the language picker and switches the language.
  app.press("id:code-lang-btn").unwrap();
  app.wait_for("id:code-lang-picker").unwrap();
  app.type_text("id:code-lang-search", "log").unwrap();
  app.wait_for("id:code-lang-log").unwrap();
  app.press("id:code-lang-log").unwrap();
  app
    .wait_for_gone("id:code-lang-picker", std::time::Duration::from_millis(300))
    .unwrap();
  app.wait_for("Log (日志) ▾").unwrap();

  // Moving the pointer away from both card and toolbar hides the toolbar again.
  app.hover("id:page-title-input").unwrap();
  app
    .wait_for_gone(
      "id:code-block-toolbar",
      std::time::Duration::from_millis(500),
    )
    .unwrap();
}
