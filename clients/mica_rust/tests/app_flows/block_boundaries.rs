use nsh_core::geometry::{px, size};
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, windowed_root};

fn blank_page() -> Headless {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  app
}

#[test]
fn leading_empty_body_paragraph_is_removed_by_backspace() {
  let mut app = blank_page();
  app
    .type_text("id:mica-rich-editor", "保留下方正文")
    .unwrap();
  app.wait_for("保留下方正文").unwrap();
  app.type_text("id:page-title-input", "测试标题").unwrap();
  app.press_key("enter").unwrap();
  // Blank prose is rendered with a zero-width space. A retained virtual row
  // keeps the test ID assigned at mount even after moving down one position.
  app.wait_for("\u{200b}").unwrap();
  app.press_key("backspace").unwrap();
  app
    .wait_for_gone("\u{200b}", std::time::Duration::from_secs(1))
    .unwrap();
  app.wait_for("保留下方正文").unwrap();
}

#[test]
fn backspace_at_start_of_multiline_first_paragraph_removes_its_blank_line() {
  let mut app = blank_page();
  let start = nsh_core::geometry::point(px(1.0), px(4.0));
  app
    .type_text("id:mica-rich-editor", "保留同段正文")
    .unwrap();
  app.press_key("home").unwrap();
  app.press_key("shift+enter").unwrap();
  app.settle();
  assert!(
    app
      .screen()
      .texts()
      .iter()
      .any(|line| line.contains("\n保留同段正文"))
  );
  app.press_at("id:block-text-0", start).unwrap();
  app.press_key("backspace").unwrap();
  app.settle();
  assert!(
    app.screen().texts().contains(&"保留同段正文"),
    "{:?}",
    app.screen().texts()
  );
}

#[test]
fn adjacent_code_blocks_accept_a_paragraph_between_them() {
  let mut app = blank_page();
  let mut paste = nsh_core::PasteEvent::default();
  paste.text = "```text\nfirst sample\n```\n\n```text\nsecond sample\n```".into();
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app.wait_for("first sample").unwrap();
  app.wait_for("second sample").unwrap();
  // Issue #203: no visible "＋ 插入段落" prompt text, tight clickable gap (<= 12px).
  assert!(
    !app.screen().texts().iter().any(|t| t.contains("插入段落")),
    "inter-code gap must not show visible prompt text: {:?}",
    app.screen().texts()
  );
  let gap_bounds = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|n| n.test_id.as_deref() == Some("insert-between-code-blocks"))
    .expect("inter-code clickable gap must exist")
    .bounds;
  assert!(
    gap_bounds.size.height.0 <= 12.5,
    "inter-code gap should stay tight (<= 12.5px, got {})",
    gap_bounds.size.height.0
  );
  app.press("id:insert-between-code-blocks").unwrap();
  app
    .wait_for_gone(
      "id:insert-between-code-blocks",
      std::time::Duration::from_secs(1),
    )
    .unwrap();
  app.press_key("ctrl+z").unwrap();
  app.wait_for("id:insert-between-code-blocks").unwrap();
  app.press("id:insert-between-code-blocks").unwrap();
  app
    .type_text("id:mica-editor-ime-sink", "两段代码之间的说明")
    .unwrap();
  app.wait_for("两段代码之间的说明").unwrap();
  app.wait_for("first sample").unwrap();
  app.wait_for("second sample").unwrap();
  let nodes = app.screen().layout_nodes();
  let paragraph_y = nodes
    .iter()
    .find(|node| node.test_id.as_deref() == Some("block-row-1"))
    .expect("inserted prose row at index 1")
    .bounds
    .origin
    .y
    .0;
  let cards: Vec<_> = nodes
    .iter()
    .filter(|node| node.test_id.as_deref() == Some("node-view-code-block"))
    .map(|node| node.bounds.origin.y.0)
    .collect();
  assert_eq!(cards.len(), 2);
  assert!(cards.iter().any(|&y| y < paragraph_y) && cards.iter().any(|&y| y > paragraph_y));
}

#[test]
fn mobile_code_block_does_not_wrap_long_lines_by_default() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(375.0), px(812.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:toggle-sidebar-btn").unwrap();
  app.wait_for("id:mobile-left-drawer").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();

  let mut paste = nsh_core::PasteEvent::default();
  paste.text =
    "```text\nconfig system global\n    set gui-auto-upgrade-setup-warning disable\nend\n```"
      .into();
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app.wait_for("id:code-block-scroll").unwrap();
  app.wait_for("id:code-block-editor").unwrap();
  app.settle();

  let nodes = app.screen().layout_nodes();
  let scroll_box = nodes
    .iter()
    .find(|n| n.test_id.as_deref() == Some("code-block-scroll"))
    .expect("horizontal code scroll container must exist")
    .bounds;
  let editor_box = nodes
    .iter()
    .find(|n| n.test_id.as_deref() == Some("code-block-editor"))
    .expect("code editor box must exist")
    .bounds;
  // 3 code lines * 22px = 66px; if the long line wrapped onto 3 lines, height would jump to >= 110px.
  assert!(
    editor_box.size.height.0 <= 80.0,
    "long code line must not soft-wrap on narrow mobile viewport by default (height={}, scroll_w={}, editor_w={})",
    editor_box.size.height.0,
    scroll_box.size.width.0,
    editor_box.size.width.0
  );
  assert!(
    editor_box.size.width.0 > scroll_box.size.width.0,
    "unwrapped code editor ({}) should overflow narrow scroll viewport ({}) horizontally",
    editor_box.size.width.0,
    scroll_box.size.width.0
  );
  // When code overflows horizontally, an always-visible horizontal scrollbar
  // (`code-block-horizontal-scrollbar`, visible even without mouse hover) sits
  // cleanly below `code-block-editor` with breathing room so truncated lines are
  // immediately obvious.
  let h_bar = nodes
    .iter()
    .find(|n| n.test_id.as_deref() == Some("code-block-horizontal-scrollbar"))
    .expect("overflowing code block must render code-block-horizontal-scrollbar")
    .bounds;
  assert!(
    h_bar.size.height.0 >= 8.0,
    "overflowing code block horizontal scrollbar must be visible at rest (height={})",
    h_bar.size.height.0
  );
  assert!(
    h_bar.origin.y.0 >= editor_box.origin.y.0 + editor_box.size.height.0 + 4.0,
    "horizontal scrollbar (y={}) must sit cleanly below code-block-editor (bottom={}) without hugging code text",
    h_bar.origin.y.0,
    editor_box.origin.y.0 + editor_box.size.height.0
  );

  // Conversely, a short non-overflowing code block must collapse the scrollbar to 0px.
  app.press("id:toggle-sidebar-btn").unwrap();
  app.wait_for("id:mobile-left-drawer").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  let mut short_paste = nsh_core::PasteEvent::default();
  short_paste.text = "```text\nshort\n```".into();
  app.paste("id:mica-editor-ime-sink", &short_paste).unwrap();
  app.wait_for("id:code-block-scroll").unwrap();
  app.wait_for("short").unwrap();
  app.settle();
  let short_nodes = app.screen().layout_nodes();
  assert!(
    !short_nodes
      .iter()
      .any(|n| n.test_id.as_deref() == Some("code-block-horizontal-scrollbar")),
    "non-overflowing code block must not mount the horizontal scrollbar"
  );
}

#[test]
fn first_line_backspace_appends_to_title_and_title_enter_splits_back_as_plain_text() {
  let mut app = blank_page();

  // 1. Set title and two body paragraphs.
  app.type_text("id:page-title-input", "项目计划").unwrap();
  app.press_key("enter").unwrap();
  app
    .type_text("id:mica-editor-ime-sink", "第一阶段目标")
    .unwrap();
  app.press_key("enter").unwrap();
  app
    .type_text("id:mica-editor-ime-sink", "第二阶段目标")
    .unwrap();
  app.wait_for("第一阶段目标").unwrap();
  app.wait_for("第二阶段目标").unwrap();

  // 2. Move caret to start of line 1 (`block-text-0`) and press Backspace:
  //    line 1 text MUST append to the end of title, leaving line 2 as the new line 1.
  let start = nsh_core::geometry::point(px(1.0), px(4.0));
  app.press_at("id:block-text-0", start).unwrap();
  app.press_key("home").unwrap();
  app.press_key("backspace").unwrap();
  app.settle();

  app.wait_for("项目计划第一阶段目标").unwrap();
  app.wait_for("第二阶段目标").unwrap();
  assert!(
    !app.screen().texts().contains(&"第一阶段目标"),
    "merged first body line must be removed from body: {:?}",
    app.screen().texts()
  );

  // 3. Caret now sits right at the join boundary (`项目计划|第一阶段目标`).
  //    Pressing Enter in the title MUST split trailing text back into body line 1
  //    as plain unformatted text above `第二阶段目标`.
  app.press_key("enter").unwrap();
  app.settle();

  app.wait_for("项目计划").unwrap();
  app.wait_for("第一阶段目标").unwrap();
  app.wait_for("第二阶段目标").unwrap();
  assert!(
    !app
      .screen()
      .texts()
      .iter()
      .any(|t| t.contains("项目计划第一阶段目标")),
    "title must keep only text before caret after Enter split: {:?}",
    app.screen().texts()
  );
}

#[test]
fn long_first_line_backspace_wraps_multiline_title_without_horizontal_clipping() {
  let mut app = blank_page();

  app
    .type_text("id:page-title-input", "details 折叠自测")
    .unwrap();
  app.press_key("enter").unwrap();
  app
    .type_text(
      "id:mica-editor-ime-sink",
      "这一页是给 <details> 折叠渲染做真机验证用的，可以随时删。",
    )
    .unwrap();
  app.press_key("enter").unwrap();
  app
    .type_text("id:mica-editor-ime-sink", "一、紧凑形态（本次支持折叠）")
    .unwrap();
  app.settle();

  let title_before_h = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|n| n.test_id.as_deref() == Some("page-title-input"))
    .expect("page-title-input")
    .bounds
    .size
    .height
    .0;

  // Backspace at start of line 1 merges the long paragraph into the title.
  let start = nsh_core::geometry::point(px(1.0), px(4.0));
  app.press_at("id:block-text-0", start).unwrap();
  app.press_key("home").unwrap();
  app.press_key("backspace").unwrap();
  app.settle();

  let merged = "details 折叠自测这一页是给 <details> 折叠渲染做真机验证用的，可以随时删。";
  app.wait_for(merged).unwrap();
  let title_after_h = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|n| n.test_id.as_deref() == Some("page-title-input"))
    .expect("page-title-input")
    .bounds
    .size
    .height
    .0;
  assert!(
    title_after_h > title_before_h + 10.0,
    "multiline title must grow vertically to wrap merged text instead of scrolling `details ` off-screen (before={title_before_h}, after={title_after_h})"
  );

  // Pressing Enter at the join boundary must cleanly restore title and body line 1.
  app.press_key("enter").unwrap();
  app.settle();
  app.wait_for("details 折叠自测").unwrap();
  app
    .wait_for("这一页是给 <details> 折叠渲染做真机验证用的，可以随时删。")
    .unwrap();
}

#[test]
fn code_block_and_table_accept_a_paragraph_between_them_in_both_orders() {
  let mut app = blank_page();
  let mut paste = nsh_core::PasteEvent::default();
  paste.text = concat!(
    "```text\ncmd before table\n```\n\n",
    "| ColA | ColB |\n| --- | --- |\n| val1 | val2 |\n\n",
    "```text\ncmd after table\n```",
  )
  .into();
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app.wait_for("cmd before table").unwrap();
  app.wait_for("ColA").unwrap();
  app.wait_for("cmd after table").unwrap();

  // Issue #217: both `code_block -> table` and `table -> code_block` expose a
  // tight, silent clickable insertion gap (<= 12.5px) uncovered by the table.
  let nodes = app.screen().layout_nodes();
  let mut gaps: Vec<_> = nodes
    .iter()
    .filter(|n| n.test_id.as_deref() == Some("insert-between-blocks"))
    .map(|n| n.bounds)
    .collect();
  gaps.sort_by(|a, b| a.origin.y.0.total_cmp(&b.origin.y.0));
  assert_eq!(
    gaps.len(),
    2,
    "expected two inter-block gaps (code->table and table->code), got {gaps:?}"
  );
  for gap in &gaps {
    assert!(
      gap.size.height.0 <= 12.5 && gap.size.height.0 >= 8.0,
      "inter-block gap height should stay ~10px (got {})",
      gap.size.height.0
    );
  }
  let table_bounds = nodes
    .iter()
    .find(|n| n.test_id.as_deref() == Some("node-view-table"))
    .expect("table bounds")
    .bounds;
  assert!(
    gaps[0].origin.y.0 + gaps[0].size.height.0 <= table_bounds.origin.y.0 + 0.5,
    "code->table gap must not be covered by table top gutter (gap={:?}, table={table_bounds:?})",
    gaps[0]
  );
  assert!(
    gaps[1].origin.y.0 >= table_bounds.origin.y.0 + table_bounds.size.height.0 - 0.5,
    "table->code gap must sit cleanly below table (gap={:?}, table={table_bounds:?})",
    gaps[1]
  );

  // 1. Click first gap (`code_block -> table`), undo restores it, re-click and type prose.
  app.press("id:insert-between-blocks >> nth=0").unwrap();
  app.settle();
  let remaining = app
    .screen()
    .layout_nodes()
    .into_iter()
    .filter(|n| n.test_id.as_deref() == Some("insert-between-blocks"))
    .count();
  assert_eq!(
    remaining, 1,
    "first gap should disappear after inserting paragraph"
  );

  app.press_key("ctrl+z").unwrap();
  app.settle();
  let restored = app
    .screen()
    .layout_nodes()
    .into_iter()
    .filter(|n| n.test_id.as_deref() == Some("insert-between-blocks"))
    .count();
  assert_eq!(restored, 2, "undo should restore adjacency and both gaps");

  app.press("id:insert-between-blocks >> nth=0").unwrap();
  app
    .type_text("id:mica-editor-ime-sink", "代码块与表格之间的说明")
    .unwrap();
  app.wait_for("代码块与表格之间的说明").unwrap();

  // 2. Click second remaining gap (`table -> code_block`) and insert prose there too.
  app.press("id:insert-between-blocks").unwrap();
  app
    .wait_for_gone(
      "id:insert-between-blocks",
      std::time::Duration::from_secs(1),
    )
    .unwrap();
  app
    .type_text("id:mica-editor-ime-sink", "表格与代码块之间的说明")
    .unwrap();
  app.wait_for("表格与代码块之间的说明").unwrap();

  // Verify vertical order: code1 < prose1 < table < prose2 < code2.
  let final_nodes = app.screen().layout_nodes();
  let mut code_ys: Vec<f32> = final_nodes
    .iter()
    .filter(|n| n.test_id.as_deref() == Some("node-view-code-block"))
    .map(|n| n.bounds.origin.y.0)
    .collect();
  code_ys.sort_by(f32::total_cmp);
  let table_y = final_nodes
    .iter()
    .find(|n| n.test_id.as_deref() == Some("node-view-table"))
    .expect("table after insertions")
    .bounds
    .origin
    .y
    .0;
  let prose1_y = final_nodes
    .iter()
    .find(|n| n.test_id.as_deref() == Some("block-row-1"))
    .expect("inserted paragraph between code1 and table")
    .bounds
    .origin
    .y
    .0;
  let prose2_y = final_nodes
    .iter()
    .find(|n| n.test_id.as_deref() == Some("block-row-3"))
    .expect("inserted paragraph between table and code2")
    .bounds
    .origin
    .y
    .0;
  assert_eq!(code_ys.len(), 2);
  assert!(
    code_ys[0] < prose1_y && prose1_y < table_y && table_y < prose2_y && prose2_y < code_ys[1],
    "unexpected vertical block order: code1={}, prose1={}, table={}, prose2={}, code2={}",
    code_ys[0],
    prose1_y,
    table_y,
    prose2_y,
    code_ys[1]
  );
}
