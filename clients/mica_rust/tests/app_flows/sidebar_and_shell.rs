use nsh_core::geometry::{px, size};
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, windowed_root};

#[test]
fn regression_recycle_bin_hidden_copy_path_appearance_and_board_click_edit() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  // 1. Recycle Bin must NOT be rendered in the sidebar footer (lives in Settings -> 回收站 only).
  assert!(
    app.press("id:toggle-recycle-bin").is_err(),
    "sidebar footer must not display Recycle Bin"
  );

  // 2. Breadcrumb is wrapped in a selectable view and copy-path button copies human path.
  app.wait_for("id:ed-breadcrumb-selectable").unwrap();
  app.wait_for("id:ed-copy-path").unwrap();
  app.press("id:ed-copy-path").unwrap();
  app.wait_for("已复制页面路径").unwrap();

  // 3. Settings Appearance: Language & UI Size take effect immediately across Settings & Sidebar.
  app.press("id:open-settings-btn").unwrap();
  app.wait_for("id:lang-en").unwrap();
  app.press("id:lang-en").unwrap();
  app.press("id:ui-font-large").unwrap();
  app.wait_for("Appearance").unwrap();
  app.wait_for("Interface size").unwrap();
  app.wait_for("Pages").unwrap();
  app.press("id:lang-zh").unwrap();
  app.press("id:ui-font-standard").unwrap();
  app.wait_for("外观").unwrap();
  app.press("id:settings-close-btn").unwrap();

  // 4. Embedded whiteboard opens directly by clicking the board preview card.
  app.press("id:ed-slash-open").unwrap();
  app.wait_for("id:slash-whiteboard").unwrap();
  app.press("id:slash-whiteboard").unwrap();
  app.wait_for("id:board-preview-open-btn").unwrap();
  app.press("id:board-preview-open-btn").unwrap();
  app.wait_for("id:embedded-board-modal").unwrap();
  app.press("id:board-done-btn").unwrap();
}

#[test]
fn regression_narrow_viewport_drawers_and_touch_bar() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(420.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  // 1. Narrow viewport (<768px) renders compact tab switcher and hides desktop inline sidebar (CAP-16-05).
  app.wait_for("id:narrow-tab-switcher").unwrap();
  app.press("id:narrow-tab-switcher").unwrap();
  app.wait_for("id:narrow-tab-popover").unwrap();
  app.press("id:narrow-tab-switcher").unwrap();
  app
    .wait_for_gone(
      "id:narrow-tab-popover",
      std::time::Duration::from_millis(600),
    )
    .unwrap();

  // 2. Opening sidebar on narrow viewport mounts overlay drawer + dismissible backdrop (CAP-16-05).
  app.press("id:toggle-sidebar-btn").unwrap();
  app.wait_for("id:mobile-left-drawer").unwrap();
  app.press("id:mobile-left-drawer-backdrop").unwrap();
  app
    .wait_for_gone(
      "id:mobile-left-drawer",
      std::time::Duration::from_millis(600),
    )
    .unwrap();

  // 3. Selecting text on narrow viewport mounts compact touch selection action bar
  //    AND draggable start/end teardrop selection handles (CAP-16-06).
  app.press("id:editor-bottom-append-zone").unwrap();
  app.press_key("mod+a").unwrap();
  app.wait_for("id:touch-selection-bar").unwrap();
  app.wait_for("id:touch-sel-copy").unwrap();
  app.wait_for("id:touch-handle-start").unwrap();
  app.wait_for("id:touch-handle-end").unwrap();

  // 4. Pressing `touch-sel-copy` copies selection, clears it, and dismisses bar + handles.
  app.press("id:touch-sel-copy").unwrap();
  app
    .wait_for_gone(
      "id:touch-selection-bar",
      std::time::Duration::from_millis(600),
    )
    .unwrap();
  app
    .wait_for_gone(
      "id:touch-handle-start",
      std::time::Duration::from_millis(600),
    )
    .unwrap();
}

#[test]
fn regression_mobile_touch_drag_selection_follows_finger_right_and_down_without_jumping() {
  use nsh_core::geometry::point;
  use nsh_testing::DragOptions;
  use std::time::Duration;

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(390.0), px(844.0));
  config.environment.os = nsh_core::platform::Os::Ios;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:toggle-sidebar-btn").unwrap();
  app.wait_for("id:new-page-btn").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  if app.press("id:mobile-left-drawer-backdrop").is_ok() {
    app.settle();
  }

  let mut paste = nsh_core::PasteEvent::default();
  paste.text = concat!(
    "Alpha beta gamma delta epsilon zeta eta theta iota kappa lambda.\n\n",
    "泰国算力交付清单第二段测试文本，继续向右延伸选择内容验证不跳回。\n\n",
    "第三段跨行继续向下拖动选择验证端点紧跟手指位置平滑扩展。\n\n",
    "第四段尾部段落确保选区手柄有充足向下扩展空间。"
  )
  .into();
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app.wait_for("id:block-text-0").unwrap();
  app.wait_for("id:block-text-3").unwrap();
  app.settle();

  let bounds_of = |app: &Headless, tid: &str| {
    app
      .screen()
      .layout_nodes()
      .into_iter()
      .find(|n| n.test_id.as_deref() == Some(tid))
      .unwrap_or_else(|| panic!("{tid} must exist in layout tree"))
      .bounds
  };

  // 1. Long-press on prose and immediately drag right + down WITHOUT lifting
  //    finger (#171): selection must expand smoothly from pressed word across
  //    wrapped lines and into the next paragraph.
  app
    .drag(
      "id:block-text-0",
      point(px(60.0), px(30.0)),
      DragOptions::default().hold(Duration::from_millis(600)),
    )
    .unwrap();
  app.wait_for("id:touch-selection-bar").unwrap();
  app.wait_for("id:touch-handle-start").unwrap();
  app.wait_for("id:touch-handle-end").unwrap();
  app.settle();

  let start_b1 = bounds_of(&app, "touch-handle-start");
  let end_b1 = bounds_of(&app, "touch-handle-end");
  assert!(
    end_b1.origin.y.0 > start_b1.origin.y.0 + 16.0,
    "long-press + downward drag must extend selection across lines/blocks: start={start_b1:?}, end={end_b1:?}"
  );

  // 2. Dragging `touch-handle-end` further right/down must follow the finger
  //    continuously without jumping back, and crossing `touch-handle-start`
  //    must NEVER unmount the handles mid-drag.
  app
    .drag_and_hold(
      "id:touch-handle-end",
      point(px(20.0), px(72.0)),
      DragOptions::default(),
    )
    .unwrap();
  app.settle();
  let end_b2 = bounds_of(&app, "touch-handle-end");
  assert!(
    end_b2.origin.y.0 > end_b1.origin.y.0 + 30.0,
    "dragging end handle down must extend selection across paragraphs without jumping back: before={end_b1:?}, after={end_b2:?}"
  );
  app.drop_held().unwrap();
  app.wait_for("id:touch-selection-bar").unwrap();

  // Crossing past the start anchor mid-drag must keep handles mounted (never aborting drag).
  app
    .drag_and_hold(
      "id:touch-handle-end",
      point(px(-140.0), px(-90.0)),
      DragOptions::default(),
    )
    .unwrap();
  app.wait_for("id:touch-handle-end").unwrap();
  app.drop_held().unwrap();
  app.wait_for("id:touch-handle-start").unwrap();
  app.wait_for("id:touch-handle-end").unwrap();
}

#[test]
fn regression_sidebar_context_menu_new_tab_unclipped_modals_transfer_and_exports() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  // Folders default to collapsed on workspace open; expand root folder to interact with its child page.
  app.press("id:sidebar-row-0").unwrap();
  app.wait_for("id:sidebar-row-1").unwrap();

  // 1. Right-click on the currently active page -> "在新标签页打开"
  //    MUST open a fresh 2nd tab (`doc-tab-1`) instead of silently no-oping!
  app.right_click("id:sidebar-row-1").unwrap();
  app.wait_for("id:sidebar-context-menu").unwrap();
  app.wait_for("id:ctx-open-new-tab").unwrap();
  app.wait_for("id:ctx-export-page-md").unwrap();
  app.wait_for("id:ctx-export-page-html").unwrap();
  app.press("id:ctx-open-new-tab").unwrap();
  app.wait_for("id:doc-tab-1").unwrap();

  // 2. "设置图标" MUST open `emoji-picker-modal` centered across the full 1280px window
  //    (NOT clipped inside the 280px sidebar!).
  app.right_click("id:sidebar-row-1").unwrap();
  app.wait_for("id:ctx-set-icon").unwrap();
  app.press("id:ctx-set-icon").unwrap();
  app.wait_for("id:emoji-picker-modal").unwrap();
  let nodes = app.screen().layout_nodes();
  let emoji_box = nodes
    .iter()
    .find(|n| n.test_id.as_deref() == Some("emoji-picker-modal"))
    .expect("emoji picker modal laid out")
    .bounds;
  assert!(
    emoji_box.origin.x.0 > 350.0 && emoji_box.size.width.0 >= 350.0,
    "emoji picker must be centered over full window, not clipped in 280px sidebar: {:?}",
    emoji_box
  );
  app
    .press_at(
      "id:emoji-picker-dismiss",
      nsh_core::geometry::point(px(24.0), px(24.0)),
    )
    .unwrap();
  app
    .wait_for_gone(
      "id:emoji-picker-modal",
      std::time::Duration::from_millis(800),
    )
    .unwrap();

  // 3. "移动到工作区" dialog MUST NOT be blank/collapsed (body renders visible copy with real height).
  app.right_click("id:sidebar-row-1").unwrap();
  app.wait_for("id:ctx-transfer-move").unwrap();
  app.press("id:ctx-transfer-move").unwrap();
  app.wait_for("id:transfer-dialog-panel").unwrap();
  app
    .wait_for("当前没有其他目标工作区，请先在左上角工作区切换器中新建一个工作区。")
    .unwrap();
  let t_nodes = app.screen().layout_nodes();
  let t_panel = t_nodes
    .iter()
    .find(|n| n.test_id.as_deref() == Some("transfer-dialog-panel"))
    .expect("transfer panel laid out")
    .bounds;
  assert!(
    t_panel.size.height.0 >= 150.0,
    "transfer dialog body must not collapse to 0px height: {:?}",
    t_panel
  );
  app.press("id:transfer-close-btn").unwrap();
  app
    .wait_for_gone(
      "id:transfer-dialog-panel",
      std::time::Duration::from_millis(800),
    )
    .unwrap();

  // 4. Folder backup (`ctx-export-backup`) & page Markdown export (`ctx-export-page-md`)
  //    MUST survive menu dismissal (`app_owner`) and complete instead of silently cancelling!
  app.right_click("id:sidebar-row-0").unwrap();
  app.wait_for("id:ctx-export-backup").unwrap();
  app.press("id:ctx-export-backup").unwrap();
  app.wait_for("已导出 ZIP").unwrap();

  app.right_click("id:sidebar-row-1").unwrap();
  app.wait_for("id:ctx-export-page-md").unwrap();
  app.press("id:ctx-export-page-md").unwrap();
  app.wait_for("已导出 Markdown").unwrap();
}

#[test]
fn regression_sidebar_shows_the_open_page_after_a_switch_and_table_spacing_is_compact() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  // 1. On initial workspace open, sidebar folders start collapsed:
  //    top-level folder `sidebar-row-0` is visible while its child page `sidebar-row-1` is hidden.
  app.wait_for("id:sidebar-row-0").unwrap();
  assert!(
    !app.screen().matches("id:sidebar-row-1").unwrap(),
    "sidebar folders must default to collapsed when opening a workspace"
  );

  // Expanding the folder reveals its child page.
  app.press("id:sidebar-row-0").unwrap();
  app.wait_for("id:sidebar-row-1").unwrap();

  // Switching into a workspace unfolds the folders around the page it opens (#225).
  app.press("id:workspace-switcher-btn").unwrap();
  app.wait_for("id:workspace-item-0").unwrap();
  app.press("id:workspace-item-0").unwrap();
  app.wait_for("id:sidebar-row-1").unwrap();

  // 2. Table vertical spacing matches standard prose spacing and right/bottom `+` bars are slim.
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();

  let mut paste = nsh_core::PasteEvent::default();
  paste.text = "上文标准段落\n\n| 列A | 列B |\n| --- | --- |\n| 值1 | 值2 |\n\n下文标准段落".into();
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app.wait_for("id:node-view-table").unwrap();
  app.wait_for("上文标准段落").unwrap();
  app.wait_for("下文标准段落").unwrap();
  app.wait_for("id:table-cell-1-0-0").unwrap();
  app.wait_for("id:table-cell-1-1-0").unwrap();
  app.wait_for("id:table-add-col-bar").unwrap();
  app.wait_for("id:table-add-row-bar").unwrap();

  let nodes = app.screen().layout_nodes();
  let top_para = nodes
    .iter()
    .find(|n| n.test_id.as_deref() == Some("block-row-0"))
    .expect("top prose block")
    .bounds;
  let first_cell = nodes
    .iter()
    .find(|n| n.test_id.as_deref() == Some("table-cell-1-0-0"))
    .expect("table header cell")
    .bounds;
  let last_cell = nodes
    .iter()
    .find(|n| n.test_id.as_deref() == Some("table-cell-1-1-0"))
    .expect("table last row cell")
    .bounds;
  let bottom_para = nodes
    .iter()
    .find(|n| n.test_id.as_deref() == Some("block-row-2"))
    .expect("bottom prose block")
    .bounds;
  let right_bar = nodes
    .iter()
    .find(|n| n.test_id.as_deref() == Some("table-add-col-bar"))
    .expect("right add-column bar")
    .bounds;
  let bottom_bar = nodes
    .iter()
    .find(|n| n.test_id.as_deref() == Some("table-add-row-bar"))
    .expect("bottom add-row bar")
    .bounds;

  let top_gap = first_cell.origin.y.0 - (top_para.origin.y.0 + top_para.size.height.0);
  let bottom_gap = bottom_para.origin.y.0 - (last_cell.origin.y.0 + last_cell.size.height.0);

  assert!(
    (3.0..=10.5).contains(&top_gap),
    "table top gap ({top_gap}px) must match standard prose spacing (~7px)"
  );
  assert!(
    (4.0..=12.5).contains(&bottom_gap),
    "table bottom gap ({bottom_gap}px) must stay compact near standard prose spacing (~9px)"
  );
  assert!(
    right_bar.size.width.0 <= 11.0,
    "right add-col bar width ({}px) should be slim (~10px)",
    right_bar.size.width.0
  );
  assert!(
    bottom_bar.size.height.0 <= 11.0,
    "bottom add-row bar height ({}px) should be slim (~10px)",
    bottom_bar.size.height.0
  );
}

#[test]
fn regression_sidebar_multi_select_preserves_blue_bg_on_hover() {
  use nsh_core::{EventKind, EventPayload, PressEvent, geometry::point, keymap::Modifiers};

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("id:sidebar-row-0").unwrap();
  // Create 3 sibling pages under the workspace root so rows 1, 2, 3 share the same parent.
  app.press("id:new-page-btn").unwrap();
  app.wait_for("id:sidebar-row-1").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("id:sidebar-row-2").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("id:sidebar-row-3").unwrap();

  let shift_click_row = |app: &mut Headless, test_id: &str| {
    let node = app
      .screen()
      .layout_nodes()
      .into_iter()
      .find(|n| n.test_id.as_deref() == Some(test_id))
      .unwrap_or_else(|| panic!("{test_id} must be laid out"));
    let center_local = point(
      px(node.bounds.size.width.0 * 0.5),
      px(node.bounds.size.height.0 * 0.5),
    );
    let center_page = point(
      node.bounds.origin.x + center_local.x,
      node.bounds.origin.y + center_local.y,
    );
    app.engine().control().dispatch_event(
      node.id,
      EventKind::Press,
      EventPayload::Press(PressEvent {
        position: center_local,
        page_position: center_page,
        modifiers: Modifiers {
          shift: true,
          ..Modifiers::default()
        },
        clicks: 1,
      }),
    );
    app.settle();
  };

  // Shift+Click first sibling page, then Shift+Click last sibling page.
  shift_click_row(&mut app, "sidebar-row-1");
  shift_click_row(&mut app, "sidebar-row-3");

  let p = mica_rust::mica_theme::light_palette();
  let rgba_to_u32 = |c: nsh_core::Rgba| -> u32 {
    let r = (c.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (c.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (c.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    let a = (c.a.clamp(0.0, 1.0) * 255.0).round() as u32;
    (r << 24) | (g << 16) | (b << 8) | a
  };
  let selection_u32 = rgba_to_u32(p.selection_bg);
  let surface_hover_u32 = rgba_to_u32(p.surface_hover);

  // All 3 rows in the range start with the blue selection background.
  for idx in 1..=3 {
    let bg = app
      .screen()
      .view_style(&format!("id:sidebar-row-body-{idx}"))
      .unwrap()
      .unwrap()
      .background_color
      .unwrap();
    assert_eq!(
      bg, selection_u32,
      "multi-selected sidebar row {idx} should render selection_bg before hover (got #{bg:08x})"
    );
  }

  // Hovering a selected row MUST keep the blue selection tint instead of reverting to grey surface_hover.
  app.hover("id:sidebar-row-3").unwrap();
  app.settle();
  let hovered_selected_bg = app
    .screen()
    .view_style("id:sidebar-row-body-3")
    .unwrap()
    .unwrap()
    .background_color
    .unwrap();
  assert_ne!(
    hovered_selected_bg, surface_hover_u32,
    "hovering a multi-selected sidebar row must not overwrite its blue selection background with grey surface_hover"
  );
  assert_eq!(
    hovered_selected_bg & 0xFFFF_FF00,
    selection_u32 & 0xFFFF_FF00,
    "hovered multi-selected sidebar row must preserve selection_bg blue RGB (got #{hovered_selected_bg:08x}, expected RGB #{:06x})",
    selection_u32 >> 8
  );
  assert!(
    (hovered_selected_bg & 0xFF) >= (selection_u32 & 0xFF),
    "hovered multi-selected sidebar row alpha should be at least selection_bg alpha"
  );

  // Hovering an unselected row still uses grey surface_hover.
  app.hover("id:sidebar-row-0").unwrap();
  app.settle();
  let hovered_unselected_bg = app
    .screen()
    .view_style("id:sidebar-row-body-0")
    .unwrap()
    .unwrap()
    .background_color
    .unwrap();
  assert_eq!(
    hovered_unselected_bg, surface_hover_u32,
    "hovering an unselected sidebar row must use surface_hover"
  );
}

#[test]
fn regression_sidebar_located_creation_placement() {
  use nsh_core::{EventKind, EventPayload, PressEvent, geometry::point, keymap::Modifiers};

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("id:sidebar-row-0").unwrap();

  // `virtual_list` keys rows by `view_id`, so inserting in the middle reuses existing DOM
  // elements (whose static `test_id` was captured at mount). Sort all laid-out row buttons
  // (`sidebar-row-<digits>`) by visual `bounds.origin.y` to inspect true top-to-bottom order.
  let visual_rows = |app: &mut Headless| {
    let mut rows: Vec<_> = app
      .screen()
      .layout_nodes()
      .into_iter()
      .filter(|n| {
        n.test_id.as_deref().is_some_and(|tid| {
          tid
            .strip_prefix("sidebar-row-")
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        })
      })
      .map(|n| {
        (
          n.id,
          n.bounds.origin.x.0,
          n.bounds.origin.y.0,
          n.bounds.size.width.0,
          n.bounds.size.height.0,
        )
      })
      .collect();
    rows.sort_by(|a, b| a.2.total_cmp(&b.2));
    rows
  };
  let wait_row_count = |app: &mut Headless, expected: usize| {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
      app.settle();
      if visual_rows(app).len() == expected {
        return;
      }
      std::thread::sleep(std::time::Duration::from_millis(15));
    }
    panic!(
      "expected {expected} visible sidebar rows, got {}",
      visual_rows(app).len()
    );
  };
  let row_x = |app: &mut Headless, idx: usize| -> f32 { visual_rows(app)[idx].1 };
  let click_visual_row = |app: &mut Headless, idx: usize| {
    let (id, x, y, w, h) = visual_rows(app)[idx];
    let local = point(px(w * 0.5), px(h * 0.5));
    let page = point(px(x + w * 0.5), px(y + h * 0.5));
    app.engine().control().dispatch_event(
      id,
      EventKind::Press,
      EventPayload::Press(PressEvent {
        position: local,
        page_position: page,
        modifiers: Modifiers::default(),
        clicks: 1,
      }),
    );
    app.settle();
  };
  let paste_body = |app: &mut Headless, marker: &str| {
    let mut paste = nsh_core::PasteEvent::default();
    paste.text = marker.into();
    app.paste("id:mica-editor-ime-sink", &paste).unwrap();
    app.wait_for(marker).unwrap();
  };

  let root_x = row_x(&mut app, 0);

  // 1. Initially `欢迎使用 Mica` (inside `知识库`) is open.
  //    Create Page A and Page B via top `+`: both land inside `知识库` (depth 1).
  app.press("id:new-page-btn").unwrap();
  wait_row_count(&mut app, 3);
  paste_body(&mut app, "MARKER-PAGE-A");

  app.press("id:new-page-btn").unwrap();
  wait_row_count(&mut app, 4);
  paste_body(&mut app, "MARKER-PAGE-B");

  // Layout inside `知识库` is now:
  //   row 0: 知识库 (depth 0)
  //   row 1: 欢迎使用 Mica (depth 1)
  //   row 2: Page A (depth 1)
  //   row 3: Page B (depth 1)
  assert!((row_x(&mut app, 1) - (root_x + 16.0)).abs() <= 1.5);
  assert!((row_x(&mut app, 2) - (root_x + 16.0)).abs() <= 1.5);
  assert!((row_x(&mut app, 3) - (root_x + 16.0)).abs() <= 1.5);

  // 2. Click visual row 1 (`欢迎使用 Mica`, the FIRST sibling) and create Page C:
  //    MUST land directly below `欢迎使用 Mica` at visual row 2 (NOT at the bottom row 4!).
  click_visual_row(&mut app, 1);
  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:new-page-btn").unwrap();
  wait_row_count(&mut app, 5);
  paste_body(&mut app, "MARKER-PAGE-C");

  // Verify exact visual order: row 2 == Page C, row 3 == Page A, row 4 == Page B.
  click_visual_row(&mut app, 3);
  app.wait_for("MARKER-PAGE-A").unwrap();
  click_visual_row(&mut app, 4);
  app.wait_for("MARKER-PAGE-B").unwrap();
  click_visual_row(&mut app, 2);
  app.wait_for("MARKER-PAGE-C").unwrap();

  // 3. While Page C (visual row 2, inside `知识库`) is located, click top `folder+`:
  //    New folder MUST be created inside `知识库` right below Page C (visual row 3, depth 1)
  //    and become the focused located node.
  app.press("id:new-folder-btn").unwrap();
  wait_row_count(&mut app, 6);
  assert!(
    (row_x(&mut app, 3) - (root_x + 16.0)).abs() <= 1.5,
    "new folder created while located on a depth-1 page must land at depth 1 right below it"
  );
  // Immediately click top `+` while the brand-new folder (visual row 3) is focused:
  //    New page MUST land INSIDE that new folder at visual row 4 (depth 2, +32px)!
  app.press("id:new-page-btn").unwrap();
  wait_row_count(&mut app, 7);
  paste_body(&mut app, "MARKER-NESTED-IN-SUBFOLDER");
  assert!(
    (row_x(&mut app, 4) - (root_x + 32.0)).abs() <= 1.5,
    "new page created while a depth-1 folder is focused must land inside it at depth 2"
  );
  // Verify visual row 5 is Page A (confirming subfolder + nested page were inserted between Page C and Page A).
  click_visual_row(&mut app, 5);
  app.wait_for("MARKER-PAGE-A").unwrap();

  // 4. Click blank area below tree (`sidebar-root-drop-zone`) -> focuses workspace root.
  //    Creating a folder and then clicking blank area again and creating a page must both
  //    land at depth 0 (workspace root) at the bottom of the tree.
  app.press("id:sidebar-root-drop-zone").unwrap();
  app.press("id:new-folder-btn").unwrap();
  wait_row_count(&mut app, 8);
  assert!(
    (row_x(&mut app, 7) - root_x).abs() <= 1.5,
    "new folder created after clicking empty sidebar area must land at workspace root (depth 0)"
  );

  app.press("id:sidebar-root-drop-zone").unwrap();
  app.press("id:new-page-btn").unwrap();
  wait_row_count(&mut app, 9);
  paste_body(&mut app, "MARKER-ROOT-PAGE");
  assert!(
    (row_x(&mut app, 8) - root_x).abs() <= 1.5,
    "new page created after clicking empty sidebar area must land at workspace root (depth 0)"
  );

  // 5. Folder row's own `+` button while `欢迎使用 Mica` (visual row 1, direct child of `知识库`)
  //    is located -> creates right below `欢迎使用 Mica` at visual row 2!
  click_visual_row(&mut app, 1);
  app.hover("id:sidebar-row-0").unwrap();
  app.wait_for("id:sidebar-row-new-page-0").unwrap();
  app.press("id:sidebar-row-new-page-0").unwrap();
  wait_row_count(&mut app, 10);
  paste_body(&mut app, "MARKER-FOLDER-BTN-AFTER-WELCOME");
  // Verify visual row 2 is the new page and visual row 3 is Page C.
  click_visual_row(&mut app, 3);
  app.wait_for("MARKER-PAGE-C").unwrap();
  click_visual_row(&mut app, 2);
  app.wait_for("MARKER-FOLDER-BTN-AFTER-WELCOME").unwrap();
}

/// Regression (v0.15.5):
/// 1. Multi-line selection over a bullet list pressing `Tab` indents every
///    selected item (including the first line, previously pinned at indent 0).
/// 2. Pasting inside a code block after Enter cleanly writes pasted code
///    without crashing or losing trailing content, and repeated Backspace
///    inside multi-line code blocks executes cleanly.

#[test]
fn regression_untitled_placeholder_folder_rename_and_batch_delete() {
  use nsh_core::{EventKind, EventPayload, PressEvent, geometry::point, keymap::Modifiers};

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  let click_row_with_mods = |app: &mut Headless, test_id: &str, mods: Modifiers| {
    let node = app
      .screen()
      .layout_nodes()
      .into_iter()
      .find(|n| n.test_id.as_deref() == Some(test_id))
      .unwrap_or_else(|| panic!("{test_id} must be laid out"));
    let center_local = point(
      px(node.bounds.size.width.0 * 0.5),
      px(node.bounds.size.height.0 * 0.5),
    );
    let center_page = point(
      node.bounds.origin.x + center_local.x,
      node.bounds.origin.y + center_local.y,
    );
    app.engine().control().dispatch_event(
      node.id,
      EventKind::Press,
      EventPayload::Press(PressEvent {
        position: center_local,
        page_position: center_page,
        modifiers: mods,
        clicks: 1,
      }),
    );
    app.settle();
  };

  // Focus workspace root (`sidebar-root-drop-zone`), then create a root folder (`row 1`)
  // and a root sibling page (`row 2`).
  app.press("id:sidebar-root-drop-zone").unwrap();
  app.press("id:new-folder-btn").unwrap();
  app.wait_for("新文件夹").unwrap();
  app.wait_for("id:sidebar-row-1").unwrap();

  app.press("id:sidebar-root-drop-zone").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  app.wait_for("id:sidebar-row-2").unwrap();
  assert!(
    !app
      .screen()
      .texts()
      .iter()
      .any(|t| t.starts_with("新页面 ")),
    "new page must not carry a numeric suffix: {:?}",
    app.screen().texts()
  );

  // Page title input starts empty (gray placeholder `"新页面"`); typing directly yields exact title.
  app.wait_for("新页面").unwrap();
  app
    .type_text("id:page-title-input", "直接输入标题")
    .unwrap();
  app.wait_for("直接输入标题").unwrap();
  assert!(
    !app.shows("新页面直接输入标题"),
    "typing into a new page title input must not concatenate with 新页面"
  );

  // Rename `新文件夹` (`sidebar-row-1`) via hover menu -> `重命名` modal -> stays `架构归档`.
  app.hover("id:sidebar-row-1").unwrap();
  app.wait_for("id:sidebar-row-menu-1").unwrap();
  app.press("id:sidebar-row-menu-1").unwrap();
  app.wait_for("id:ctx-rename").unwrap();
  app.press("id:ctx-rename").unwrap();
  app.wait_for("id:rename-dialog-input").unwrap();
  app.type_text("id:rename-dialog-input", "").unwrap();
  for _ in 0..4 {
    app.press_key("backspace").unwrap();
  }
  app.type_text("id:rename-dialog-input", "架构归档").unwrap();
  app.press("id:rename-dialog-save").unwrap();
  app.wait_for("架构归档").unwrap();
  assert!(
    !app.shows("新文件夹"),
    "renamed folder must not show old default name 新文件夹"
  );

  // Shift-select `架构归档` (row 1) through `直接输入标题` (row 2), batch delete both,
  // then click `new-folder-btn`: neither deleted item may resurrect.
  click_row_with_mods(&mut app, "sidebar-row-1", Modifiers::default());
  click_row_with_mods(
    &mut app,
    "sidebar-row-2",
    Modifiers {
      shift: true,
      ..Modifiers::default()
    },
  );

  app.hover("id:sidebar-row-1").unwrap();
  app.wait_for("id:sidebar-row-menu-1").unwrap();
  app.press("id:sidebar-row-menu-1").unwrap();
  app.wait_for("id:ctx-batch-delete").unwrap();
  app.press("id:ctx-batch-delete").unwrap();
  app
    .wait_for_gone("架构归档", std::time::Duration::from_millis(400))
    .unwrap();
  app
    .wait_for_gone("id:sidebar-row-1", std::time::Duration::from_millis(400))
    .unwrap();

  app.press("id:new-folder-btn").unwrap();
  app.wait_for("新文件夹").unwrap();
  app.wait_for("id:sidebar-row-1").unwrap();
  assert!(
    !app.shows("架构归档"),
    "deleted folder must remain deleted after creating a new folder"
  );
  assert!(
    app
      .screen()
      .layout_nodes()
      .iter()
      .all(|n| n.test_id.as_deref() != Some("sidebar-row-2")),
    "deleted page and folder must remain deleted so only 知识库 (row 0) and 新文件夹 (row 1) exist"
  );
}

#[test]
fn regression_page_more_menu_dismisses_on_outside_click_anchor_and_escape() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  // 1. Clicking outside inside the editor body closes the open `⋯` page menu.
  app.press("id:ed-more").unwrap();
  app.wait_for("id:page-more-menu").unwrap();
  app.press("id:editor-bottom-append-zone").unwrap();
  app
    .wait_for_gone("id:page-more-menu", std::time::Duration::from_millis(800))
    .unwrap();

  // 2. Clicking outside in the sidebar also closes the open `⋯` page menu.
  app.press("id:ed-more").unwrap();
  app.wait_for("id:page-more-menu").unwrap();
  app.press("id:sidebar-row-0").unwrap();
  app
    .wait_for_gone("id:page-more-menu", std::time::Duration::from_millis(800))
    .unwrap();

  // 3. Re-clicking the `ed-more` anchor button toggles the menu closed without
  //    immediately reopening from an `on_press_outside` + `on_press` race.
  app.press("id:ed-more").unwrap();
  app.wait_for("id:page-more-menu").unwrap();
  app.press("id:ed-more").unwrap();
  app
    .wait_for_gone("id:page-more-menu", std::time::Duration::from_millis(800))
    .unwrap();

  // 4. Escape dismisses the menu cleanly via overlay `on_cancel`.
  app.press("id:ed-more").unwrap();
  app.wait_for("id:page-more-menu").unwrap();
  app.press_key("escape").unwrap();
  app
    .wait_for_gone("id:page-more-menu", std::time::Duration::from_millis(800))
    .unwrap();
}

#[test]
fn regression_mobile_editor_toolbar_scrolls_format_bar_and_moves_overflow_to_more_menu() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(390.0), px(844.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.wait_for("id:ed-format-bar-scroll").unwrap();
  app.wait_for("id:ed-more").unwrap();

  let screen = app.screen();
  let nodes = screen.layout_nodes();
  for hidden_on_row1 in ["ed-open-board", "ed-copy-link", "ed-copy-path"] {
    assert!(
      nodes
        .iter()
        .all(|n| n.test_id.as_deref() != Some(hidden_on_row1)),
      "{hidden_on_row1} should move into `⋯` menu on < 640px mobile header"
    );
  }
  let more_btn = nodes
    .iter()
    .find(|n| n.test_id.as_deref() == Some("ed-more"))
    .expect("ed-more missing");
  assert!(
    more_btn.bounds.origin.x.0 + more_btn.bounds.size.width.0 <= 390.0,
    "ed-more overflowed 390px: {:?}",
    more_btn.bounds
  );

  app.press("id:ed-more").unwrap();
  app.wait_for("id:page-more-menu").unwrap();
  assert!(
    !app.screen().matches("id:page-menu-board").unwrap(),
    "standalone workspace board item must not appear in page more menu"
  );
  app.wait_for("id:page-menu-copy-link").unwrap();
  app.wait_for("id:page-menu-copy-path").unwrap();
}

#[test]
fn regression_workspace_row_menu_floats_in_overlay_without_pushing_rows() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("Mica 本地工作区").unwrap();

  // Create a second workspace so row 1 is visible below row 0.
  app.press("id:workspace-switcher-btn").unwrap();
  app.wait_for("id:ws-create-trigger").unwrap();
  app.press("id:ws-create-trigger").unwrap();
  app.type_text("id:ws-create-input", "第二工作区").unwrap();
  app.press("id:ws-create-confirm").unwrap();
  app
    .wait_for_gone(
      "id:workspace-switcher-popover",
      std::time::Duration::from_millis(600),
    )
    .unwrap();

  app.press("id:workspace-switcher-btn").unwrap();
  app.wait_for("id:workspace-item-0").unwrap();
  app.wait_for("id:workspace-item-1").unwrap();

  let y_before = app
    .screen()
    .layout_nodes()
    .iter()
    .find(|n| n.test_id.as_deref() == Some("workspace-item-1"))
    .expect("workspace-item-1 missing")
    .bounds
    .origin
    .y
    .0;

  app.press("id:ws-row-menu-0").unwrap();
  app.wait_for("id:ws-row-action-menu").unwrap();

  let y_after = app
    .screen()
    .layout_nodes()
    .iter()
    .find(|n| n.test_id.as_deref() == Some("workspace-item-1"))
    .expect("workspace-item-1 missing after opening menu")
    .bounds
    .origin
    .y
    .0;

  assert!(
    (y_after - y_before).abs() < 1.0,
    "ws-row-action-menu shifted sibling workspace row instead of floating: before={y_before}, after={y_after}"
  );
}

#[test]
fn regression_ctrl_wheel_and_shortcuts_zoom_within_bounds() {
  use nsh_core::geometry::point;

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  // Ctrl + `=` zooms to 105%
  app.press_key("mod+=").unwrap();
  app.wait_for("id:zoom-level-badge").unwrap();
  app.wait_for("105%").unwrap();

  // Ctrl + Wheel up over editor zooms further to 110%
  app.hold_keys("ctrl", true).unwrap();
  app
    .wheel("id:mica-rich-editor", point(px(0.0), px(-24.0)))
    .unwrap();
  app.hold_keys("ctrl", false).unwrap();
  app.wait_for("110%").unwrap();

  // Ctrl + `-` steps back down to 105%, and Ctrl + `0` resets to 100%
  app.press_key("mod+-").unwrap();
  app.wait_for("105%").unwrap();
  app.press_key("mod+0").unwrap();
  app.wait_for("100%").unwrap();
}

#[test]
fn regression_escape_closes_settings_and_layered_about_modal() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  // 1. Open Settings from bottom-left gear and verify Esc closes it even though editor_view is mounted.
  app.press("id:open-settings-btn").unwrap();
  app.wait_for("id:settings-panel").unwrap();

  app.press_key("escape").unwrap();
  app
    .wait_for_gone("id:settings-panel", std::time::Duration::from_millis(800))
    .unwrap();

  // 2. Re-open Settings, focus a text input inside Data tab, and verify Esc still closes Settings.
  app.press("id:open-settings-btn").unwrap();
  app.wait_for("id:settings-panel").unwrap();
  app.press("id:settings-tab-data").unwrap();
  app.wait_for("id:settings-import-path-input").unwrap();
  app
    .type_text("id:settings-import-path-input", "test")
    .unwrap();

  app.press_key("escape").unwrap();
  app
    .wait_for_gone("id:settings-panel", std::time::Duration::from_millis(800))
    .unwrap();

  // 3. Open About from Settings footer and verify Esc closes About modal too.
  app.press("id:open-settings-btn").unwrap();
  app.wait_for("id:settings-about-footer").unwrap();
  app.press("id:settings-about-footer").unwrap();
  app.wait_for("id:about-modal").unwrap();

  app.press_key("escape").unwrap();
  app
    .wait_for_gone("id:about-modal", std::time::Duration::from_millis(800))
    .unwrap();
}

mod sidebar_update_tests {
  use std::{cell::RefCell, rc::Rc};

  use mica_client::PageTreeModel;
  use nsh_base::button;
  use nsh_core::prelude::*;

  #[derive(Default)]
  pub(super) struct AboutUpdateHarness;

  impl Component for AboutUpdateHarness {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl IntoElement {
      let status = signal("发现新版本 v12.34.567（当前 v0.15.7）".to_owned());
      mica_rust::app_menu::about_modal_view(mica_rust::app_menu::AboutModalProps {
        open: signal(true),
        dark_mode: signal(false),
        app_version: "0.15.7",
        show_check_update: true,
        update_status: status,
        available_update: signal(Some(mica_rust::updater::UpdateInfo {
          version: "12.34.567".into(),
          download_url: String::new(),
          asset_name: String::new(),
          notes: None,
          size: None,
          sha256: None,
          sha256_file_url: None,
        })),
        update_busy: signal(false),
        on_check_update: Rc::new(move || status.set("已是最新版本".into())),
        on_install_update: Rc::new(|| {}),
      })
    }
  }

  #[derive(Default)]
  pub(super) struct SidebarUpdateHarness;

  impl Component for SidebarUpdateHarness {
    type Props = ();
    type Event = NoEvent;

    fn view(_props: Self::Props, _scope: Scope<Self::Event>) -> impl IntoElement {
      let available_update: Signal<Option<mica_rust::updater::UpdateInfo>> = signal(None);
      let update_busy = signal(false);
      let update_status = signal(String::new());
      let click_count = signal(0usize);

      mica_rust::tooltip::install_tooltip_host(signal(1280.0));
      provide_context(mica_rust::sidebar::SidebarUpdateState {
        available_update,
        update_busy,
        update_status,
        on_click_update: Rc::new(move || {
          click_count.set(click_count.get_untracked() + 1);
        }),
      });

      let tree = Rc::new(RefCell::new(PageTreeModel::default()));
      let cb = Rc::new(mica_rust::sidebar::SidebarCallbacks::default());

      view()
        .w_full()
        .h_full()
        .flex_row()
        .child(mica_rust::sidebar::sidebar_view(
          tree,
          signal(0),
          signal(None),
          signal(None),
          signal(false),
          signal(Vec::new()),
          signal(280.0),
          signal("本地工作区".to_string()),
          signal("local".to_string()),
          signal(false),
          cb,
        ))
        .child(
          view()
            .p_4()
            .gap_2()
            .child(
              button()
                .test_id("test-publish-update")
                .on_press(move || {
                  update_status.set("发现新版本 v0.99.0".to_string());
                  available_update.set(Some(mica_rust::updater::UpdateInfo {
                    version: "0.99.0".to_string(),
                    download_url: "https://example.com/Mica-Setup-0.99.0.exe".to_string(),
                    asset_name: "Mica-Setup-0.99.0.exe".to_string(),
                    notes: None,
                    size: Some(1024),
                    sha256: Some("a".repeat(64)),
                    sha256_file_url: None,
                  }));
                })
                .child(text("publish")),
            )
            .child(
              button()
                .test_id("test-clear-update")
                .on_press(move || {
                  available_update.set(None);
                  update_busy.set(false);
                })
                .child(text("clear")),
            )
            .child(text(move || format!("update-clicks-{}", click_count.get()))),
        )
    }
  }
}

#[test]
fn about_update_actions_center_their_labels_and_fit_the_dialog() {
  for width in [320.0, 1024.0] {
    let mut config = EngineConfig::new(windowed_root::<sidebar_update_tests::AboutUpdateHarness>());
    config.viewport = size(px(width), px(720.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("id:about-check-update-btn").unwrap();
    let nodes = app.screen().layout_nodes();
    let find = |id: &str| {
      nodes
        .iter()
        .find(|n| n.test_id.as_deref() == Some(id))
        .unwrap()
    };
    let status = find("about-update-status").bounds;
    let mut actions = vec!["about-check-update-btn", "about-close-btn"];
    if mica_rust::updater::update_supported() {
      actions.push("about-install-update-btn");
    }
    for id in actions {
      let button = find(id);
      let b = button.bounds;
      let label = nodes
        .iter()
        .find(|n| n.parent == button.id && n.text.is_some())
        .unwrap()
        .bounds;
      let dx = (label.origin.x.0 - b.origin.x.0) + (label.size.width.0 - b.size.width.0) / 2.0;
      let dy = (label.origin.y.0 - b.origin.y.0) + (label.size.height.0 - b.size.height.0) / 2.0;
      assert!(
        dx.abs() <= 1.0 && dy.abs() <= 1.0,
        "{id} at {width}: offset ({dx}, {dy})"
      );
      assert!(b.origin.y.0 >= status.origin.y.0 + status.size.height.0);
      assert!(b.origin.x.0 >= status.origin.x.0 - 1.0);
      assert!(b.origin.x.0 + b.size.width.0 <= status.origin.x.0 + status.size.width.0 + 1.0);
    }
    app.press("id:about-check-update-btn").unwrap();
    app.wait_for("已是最新版本").unwrap();
    app.press("id:about-close-btn").unwrap();
    assert!(!app.screen().matches("id:about-modal").unwrap());
  }
}

#[test]
fn regression_sidebar_update_button_shows_when_update_available_and_triggers_action() {
  let mut config = EngineConfig::new(windowed_root::<sidebar_update_tests::SidebarUpdateHarness>());
  config.viewport = size(px(900.0), px(720.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("update-clicks-0").unwrap();
  assert!(
    !app.screen().matches("id:sidebar-update-btn").unwrap(),
    "bottom-left update button must stay hidden when no update is available"
  );

  app.press("id:test-publish-update").unwrap();
  app.wait_for("id:sidebar-update-btn").unwrap();
  app.press("id:sidebar-update-btn").unwrap();
  app.wait_for("update-clicks-1").unwrap();

  app.press("id:test-clear-update").unwrap();
  app
    .wait_for_gone(
      "id:sidebar-update-btn",
      std::time::Duration::from_millis(800),
    )
    .unwrap();
}

#[test]
fn regression_new_page_focuses_title_and_new_folder_starts_inline_rename() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  // 1. Creating a new page focuses `page-title-input` directly so typing immediately sets the title.
  app.press("id:new-page-btn").unwrap();
  app.wait_for("id:page-title-input").unwrap();
  app.press_keys(&["n", "e", "w"]).unwrap();
  app.wait_for("new").unwrap();
  assert!(
    app.screen().layout_nodes().iter().any(|n| {
      n.text.as_ref().is_some_and(|t| t.text.text == "new") && n.bounds.origin.x < px(280.0)
    }),
    "typing after creating a new page must update the page title (reflected in sidebar), not body"
  );

  // 2. Creating a new folder enters inline rename state with `sidebar-inline-rename-input` focused.
  app.press("id:new-folder-btn").unwrap();
  app.wait_for("id:sidebar-inline-rename-input").unwrap();
  app.press_keys(&["d", "o", "c", "s", "enter"]).unwrap();
  app
    .wait_for_gone(
      "id:sidebar-inline-rename-input",
      std::time::Duration::from_millis(800),
    )
    .unwrap();
  app.wait_for("docs").unwrap();

  // 3. Creating another new folder, typing text, and pressing Escape cancels inline rename cleanly
  //    without panicking or committing typed draft on blur.
  app.press("id:new-folder-btn").unwrap();
  app.wait_for("id:sidebar-inline-rename-input").unwrap();
  app.press_keys(&["t", "m", "p", "escape"]).unwrap();
  app
    .wait_for_gone(
      "id:sidebar-inline-rename-input",
      std::time::Duration::from_millis(800),
    )
    .unwrap();
  app.wait_for("新文件夹").unwrap();
  assert!(
    !app.shows("tmp"),
    "cancelling inline folder rename with Escape must not commit typed draft on unmount blur"
  );

  // 4. Creating a folder and clicking outside (both editor append zone and blank editor margin
  //    outside the sidebar) releases inline rename mode and commits the typed name cleanly.
  app.press("id:new-folder-btn").unwrap();
  app.wait_for("id:sidebar-inline-rename-input").unwrap();
  app
    .press_keys(&["b", "l", "u", "r", "-", "o", "k"])
    .unwrap();
  app.press("id:editor-bottom-append-zone").unwrap();
  app
    .wait_for_gone(
      "id:sidebar-inline-rename-input",
      std::time::Duration::from_millis(800),
    )
    .unwrap();
  app.wait_for("blur-ok").unwrap();

  // 5. Clicking the white margin of the editor (outside the sidebar and not focusing any input)
  //    must also release the folder inline rename state cleanly.
  app.press("id:new-folder-btn").unwrap();
  app.wait_for("id:sidebar-inline-rename-input").unwrap();
  app.press_keys(&["m", "a", "r", "g", "i", "n"]).unwrap();
  let editor_node = app
    .screen()
    .layout_nodes()
    .iter()
    .find(|n| n.test_id.as_deref() == Some("mica-rich-editor"))
    .cloned()
    .expect("mica-rich-editor missing");
  let local_pt = nsh_core::geometry::point(px(24.0), px(200.0));
  let page_pt = nsh_core::geometry::point(
    editor_node.bounds.origin.x + local_pt.x,
    editor_node.bounds.origin.y + local_pt.y,
  );
  app.engine().control().dispatch_event(
    editor_node.id,
    nsh_core::EventKind::PressDown,
    nsh_core::EventPayload::Press(nsh_core::PressEvent {
      position: local_pt,
      page_position: page_pt,
      modifiers: Default::default(),
      clicks: 1,
    }),
  );
  app.settle();
  app
    .wait_for_gone(
      "id:sidebar-inline-rename-input",
      std::time::Duration::from_millis(800),
    )
    .unwrap();
  app.wait_for("margin").unwrap();
}

// 右键「上移」 moves a tree row above its previous sibling (the sidebar's
// on_move_view used to be passed in and never called).
#[test]
fn regression_sidebar_context_menu_move_up_reorders_row() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:sidebar-row-0").unwrap();
  for name in ["Alpha page", "Beta page"] {
    app.press("id:new-page-btn").unwrap();
    app.wait_for("id:page-title-input").unwrap();
    app.press_key("mod+a").unwrap();
    app.type_text("id:page-title-input", name).unwrap();
    app.press_key("enter").unwrap();
    app.wait_for(name).unwrap();
  }
  // The texts laid out inside `sidebar-row-{i}` (walking parent links).
  let row_texts = |app: &mut Headless, i: usize| -> Vec<String> {
    let nodes = app.screen().layout_nodes();
    let id = format!("sidebar-row-{i}");
    let Some(row) = nodes
      .iter()
      .find(|n| n.test_id.as_deref() == Some(id.as_str()))
    else {
      return Vec::new();
    };
    let row_id = row.id;
    let parent_of: std::collections::HashMap<_, _> =
      nodes.iter().map(|n| (n.id, n.parent)).collect();
    let inside = |start| {
      let mut cur = start;
      for _ in 0..64 {
        if cur == row_id {
          return true;
        }
        match parent_of.get(&cur) {
          Some(&p) if p != cur => cur = p,
          _ => return false,
        }
      }
      false
    };
    let out: Vec<String> = nodes
      .iter()
      .filter(|n| inside(n.id))
      .filter_map(|n| n.text.as_ref().map(|t| t.text.text.clone()))
      .collect();
    out
  };
  let find = |app: &mut Headless, name: &str| -> usize {
    (0..16)
      .find(|&i| row_texts(app, i).iter().any(|t| t == name))
      .unwrap_or_else(|| panic!("no sidebar row shows {name}"))
  };
  // Keyed rows keep their test id when they move, so compare screen position.
  let row_y = |app: &mut Headless, i: usize| -> f32 {
    let id = format!("sidebar-row-{i}");
    app
      .screen()
      .layout_nodes()
      .iter()
      .find(|n| n.test_id.as_deref() == Some(id.as_str()))
      .map(|n| n.bounds.origin.y.0)
      .unwrap()
  };
  let (a, b) = (find(&mut app, "Alpha page"), find(&mut app, "Beta page"));
  assert_eq!(b, a + 1, "Beta is created right after Alpha");
  app.right_click(&format!("id:sidebar-row-{b}")).unwrap();
  app.wait_for("id:ctx-move-up").unwrap();
  app.press("id:ctx-move-up").unwrap();
  app.settle();
  assert!(
    row_y(&mut app, b) < row_y(&mut app, a),
    "Beta must now be drawn above Alpha"
  );
}

fn batch_trash_open_pages(keep_welcome_tab: bool) -> Headless {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();

  for (title, body) in [("后台页", "后台页正文"), ("当前页", "当前页正文")] {
    app.press("id:new-page-btn").unwrap();
    app.type_text("id:page-title-input", title).unwrap();
    let mut paste = nsh_core::PasteEvent::default();
    paste.text = body.into();
    app.paste("id:mica-editor-ime-sink", &paste).unwrap();
    app.wait_for(body).unwrap();
  }

  // The first tab contains 当前页. Open two copies of 后台页 via the sidebar.
  for idx in 1..=2 {
    app.right_click("id:sidebar-row-2").unwrap();
    app.press("id:ctx-open-new-tab").unwrap();
    app
      .wait_for(&format!("id:doc-tab-{idx} >> text:后台页"))
      .unwrap();
  }
  if keep_welcome_tab {
    app.right_click("id:sidebar-row-1").unwrap();
    app.press("id:ctx-open-new-tab").unwrap();
    app.wait_for("id:doc-tab-3 >> text:欢迎使用 Mica").unwrap();
  }

  app.press("id:sidebar-row-3").unwrap();
  app.wait_for("当前页正文").unwrap();
  app.wait_for("id:doc-tab-0 >> text:当前页").unwrap();
  app.hold_keys("shift", true).unwrap();
  app.press("id:sidebar-row-2").unwrap();
  app.hold_keys("shift", false).unwrap();
  app.hover("id:sidebar-row-2").unwrap();
  app.press("id:sidebar-row-menu-2").unwrap();
  app.press("id:ctx-batch-delete").unwrap();
  app.settle();

  for stale in ["后台页", "当前页", "后台页正文", "当前页正文"] {
    assert!(
      !app.shows(stale),
      "trashed tab, sidebar row or body remains visible: {stale}"
    );
  }
  app
}

#[test]
fn sidebar_batch_trash_switches_all_copies_to_the_only_surviving_tab() {
  let mut app = batch_trash_open_pages(true);
  app.wait_for("id:doc-tab-0 >> text:欢迎使用 Mica").unwrap();
  assert!(!app.screen().matches("id:doc-tab-1").unwrap());
  assert!(!app.screen().matches("id:home-screen").unwrap());
  app.wait_for("核心能力").unwrap(); // Body heading unique to the surviving page.
}

#[test]
fn sidebar_batch_trash_of_last_open_pages_clears_tabs_and_shows_home() {
  let mut app = batch_trash_open_pages(false);
  app.wait_for("id:home-screen").unwrap();
  assert!(!app.screen().matches("id:doc-tab-0").unwrap());
  assert!(!app.screen().matches("id:page-title-input").unwrap());
  assert!(!app.screen().matches("id:mica-editor-ime-sink").unwrap());
}

#[test]
fn sidebar_trash_of_background_page_removes_it_from_the_active_tabs_history() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:new-page-btn").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.type_text("id:page-title-input", "保留页面").unwrap();
  app.wait_for("id:doc-tab-0 >> text:保留页面").unwrap();
  let mut paste = nsh_core::PasteEvent::default();
  paste.text = "保留页面正文".into();
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app.wait_for("保留页面正文").unwrap();

  // Prove the welcome page is in this tab's history before opening its second tab.
  app.press("id:nav-back-btn").unwrap();
  app.wait_for("核心能力").unwrap();
  app.press("id:nav-forward-btn").unwrap();
  app.wait_for("保留页面正文").unwrap();
  app.wait_for("id:doc-tab-0 >> text:保留页面").unwrap();
  app.right_click("id:sidebar-row-1").unwrap();
  app.press("id:ctx-open-new-tab").unwrap();
  app.wait_for("id:doc-tab-1 >> text:欢迎使用 Mica").unwrap();
  app.press("id:doc-tab-0").unwrap();
  app.wait_for("保留页面正文").unwrap();
  app.right_click("id:sidebar-row-1").unwrap();
  app.press("id:ctx-delete").unwrap();
  app.wait_for("id:doc-tab-0 >> text:保留页面").unwrap();
  assert!(!app.screen().matches("id:doc-tab-1").unwrap());
  app.press("id:nav-back-btn").unwrap();
  app.wait_for("id:doc-tab-0 >> text:保留页面").unwrap();
  app.wait_for("保留页面正文").unwrap();
  assert!(!app.shows("核心能力"));
}

#[test]
fn regression_new_tab_menu_dismisses_on_outside_click() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();

  app.press("id:tab-new-page-btn").unwrap();
  app.wait_for("id:new-tab-menu-popover").unwrap();
  app.wait_for("id:new-tab-menu-backdrop").unwrap();

  app.press("id:new-tab-menu-backdrop").unwrap();
  app
    .wait_for_gone(
      "id:new-tab-menu-popover",
      std::time::Duration::from_millis(400),
    )
    .unwrap();
}

// With no page open (the last one trashed) the editor area shows the start
// pane instead of an editable blank page; 新建页面 there opens a page.
#[test]
fn regression_empty_workspace_shows_home_screen_and_creates_page() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();
  assert!(
    app
      .wait_for_gone("id:home-screen", std::time::Duration::from_millis(50))
      .is_ok(),
    "a page is open, so no start pane"
  );
  // Expand 知识库 and trash its only page, the one that is open.
  app.press("id:sidebar-row-0").unwrap();
  app.wait_for("id:sidebar-row-1").unwrap();
  app.right_click("id:sidebar-row-1").unwrap();
  app.wait_for("id:ctx-delete").unwrap();
  app.press("id:ctx-delete").unwrap();
  app.settle();
  app.wait_for("id:home-screen").unwrap();
  app.press("id:home-new-page-btn").unwrap();
  app
    .wait_for_gone("id:home-screen", std::time::Duration::from_millis(800))
    .unwrap();
}

// Double-clicking a folder opens its overview (children as cards + breadcrumb);
// opening a card returns to the editor on that page.
#[test]
fn regression_folder_double_click_opens_overview_pane() {
  use nsh_core::{EventKind, EventPayload, PressEvent, geometry::point, keymap::Modifiers};

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();
  let folder = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|n| n.test_id.as_deref() == Some("sidebar-row-0"))
    .expect("知识库 folder row");
  let local = point(px(40.0), px(folder.bounds.size.height.0 * 0.5));
  let page = point(
    folder.bounds.origin.x + local.x,
    folder.bounds.origin.y + local.y,
  );
  for clicks in [1, 2] {
    app.engine().control().dispatch_event(
      folder.id,
      EventKind::Press,
      EventPayload::Press(PressEvent {
        position: local,
        page_position: page,
        modifiers: Modifiers::default(),
        clicks,
      }),
    );
    app.settle();
  }
  app.wait_for("id:overview-pane").unwrap();
  app.wait_for("id:overview-crumb-0").unwrap();
  app
    .wait_for("id:overview-crumb-0 >> text:Mica 本地工作区")
    .unwrap();
  app.wait_for("id:overview-copy-path-btn").unwrap();
  app.wait_for("id:overview-card-0").unwrap();
  app.press("id:overview-card-0").unwrap();
  app
    .wait_for_gone("id:overview-pane", std::time::Duration::from_millis(800))
    .unwrap();
  app.wait_for("id:mica-rich-editor").unwrap();
}

// Phase 1 smooth sidebar drag: dragging a page opens the rounded gray slot,
// hovering a collapsed folder mounts the soft receiving zone + 450ms dwell
// progress sweep and auto-expands the folder before drop, and releasing
// commits the move and unmounts all drag overlays cleanly.
#[test]
fn regression_sidebar_drag_slot_receiving_zone_and_dwell_expand() {
  use nsh_core::{
    EventKind, EventPayload, MouseButton, MouseEvent, PressEvent, geometry::point,
    keymap::Modifiers,
  };
  use std::time::Duration;

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();

  // Root folder `sidebar-row-0` starts collapsed; create a root sibling page `sidebar-row-1`
  // so the editor switches away from "欢迎使用 Mica" and "欢迎使用 Mica" is completely hidden.
  app.wait_for("id:sidebar-row-0").unwrap();
  assert!(!app.screen().matches("id:sidebar-row-1").unwrap());
  app.press("id:sidebar-root-drop-zone").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("id:sidebar-row-1").unwrap();
  app.settle();
  assert!(
    !app.shows("欢迎使用 Mica"),
    "child page inside collapsed folder must be hidden before dwell-expand"
  );

  let find_node = |app: &Headless, tid: &str| {
    app
      .screen()
      .layout_nodes()
      .into_iter()
      .find(|n| n.test_id.as_deref() == Some(tid))
      .unwrap_or_else(|| panic!("{tid} must exist in layout tree"))
  };
  let mut tree_rows: Vec<_> = app
    .screen()
    .layout_nodes()
    .into_iter()
    .filter(|n| {
      n.test_id
        .as_deref()
        .is_some_and(|tid| tid.starts_with("tree-row-"))
    })
    .collect();
  tree_rows.sort_by(|a, b| a.bounds.origin.y.0.total_cmp(&b.bounds.origin.y.0));
  assert_eq!(
    tree_rows.len(),
    2,
    "expected collapsed folder + new root page"
  );
  let folder_row = tree_rows[0].clone();
  let page_row = tree_rows[1].clone();
  let sidebar_root = find_node(&app, "mica-sidebar");

  let start_local = point(px(60.0), px(page_row.bounds.size.height.0 * 0.5));
  let start_page = point(
    page_row.bounds.origin.x + start_local.x,
    page_row.bounds.origin.y + start_local.y,
  );
  let lift_local = point(px(60.0), px(page_row.bounds.size.height.0 * 0.5 - 8.0));
  let lift_page = point(
    page_row.bounds.origin.x + lift_local.x,
    page_row.bounds.origin.y + lift_local.y,
  );
  let folder_mid_local = point(px(60.0), px(folder_row.bounds.size.height.0 * 0.5));
  let folder_mid_page = point(
    folder_row.bounds.origin.x + folder_mid_local.x,
    folder_row.bounds.origin.y + folder_mid_local.y,
  );

  let control = app.engine().control();
  // 1. Press down on the root page and drag past 4px -> mounts elevated ghost + open gray slot.
  control.dispatch_event(
    page_row.id,
    EventKind::PressDown,
    EventPayload::Press(PressEvent {
      position: start_local,
      page_position: start_page,
      modifiers: Modifiers::default(),
      clicks: 1,
    }),
  );
  control.dispatch_event(
    page_row.id,
    EventKind::MouseMove,
    EventPayload::Mouse(MouseEvent::new(
      lift_local,
      lift_page,
      Modifiers::default(),
      Some(MouseButton::Left),
    )),
  );
  app.settle();
  app.wait_for("id:tree-drag-ghost").unwrap();
  app.wait_for("id:sidebar-drag-slot").unwrap();

  // 2. Move pointer onto the collapsed folder's middle (`Into` zone) ->
  //    mounts receiving folder container + dwell sweep wash immediately before 450ms elapses.
  control.dispatch_event(
    folder_row.id,
    EventKind::MouseMove,
    EventPayload::Mouse(MouseEvent::new(
      folder_mid_local,
      folder_mid_page,
      Modifiers::default(),
      Some(MouseButton::Left),
    )),
  );
  app.wait_for("id:sidebar-drag-receiving-zone").unwrap();
  app.wait_for("id:sidebar-drag-dwell-wash").unwrap();

  // 3. Holding >= 450ms auto-expands the collapsed folder so its hidden child
  //    ("欢迎使用 Mica") appears and clears the dwell sweep wash.
  app
    .wait_for_within("欢迎使用 Mica", Duration::from_millis(1200))
    .unwrap();
  app
    .wait_for_gone("id:sidebar-drag-dwell-wash", Duration::from_millis(400))
    .unwrap();

  // 4. Releasing on sidebar commits the drop into the folder and unmounts all drag overlays.
  control.dispatch_event(
    sidebar_root.id,
    EventKind::MouseUp,
    EventPayload::Mouse(MouseEvent::released(
      folder_mid_local,
      folder_mid_page,
      Modifiers::default(),
      MouseButton::Left,
    )),
  );
  app.settle();
  app
    .wait_for_gone("id:tree-drag-ghost", Duration::from_millis(600))
    .unwrap();
  app
    .wait_for_gone("id:sidebar-drag-receiving-zone", Duration::from_millis(600))
    .unwrap();
  app
    .wait_for_gone("id:sidebar-drag-slot", Duration::from_millis(600))
    .unwrap();
}

// Phase 2 overview grid: skeuomorphic folder cards show item counts, dragging a
// document card mounts the miniature paper ghost + rounded gray slot, dropping
// onto a folder pocket moves the page into the folder (updating count 1 -> 2),
// and dragging between sibling cards reorders them inside the folder.
#[test]
fn regression_overview_skeuomorphic_folder_card_drag_reorder_and_drop_into() {
  use nsh_core::{
    EventKind, EventPayload, MouseButton, MouseEvent, PressEvent, geometry::point,
    keymap::Modifiers,
  };
  use std::time::Duration;

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();

  // Create a root sibling page (`新页面`) beside root folder (`知识库`).
  app.press("id:sidebar-root-drop-zone").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("id:sidebar-row-1").unwrap();
  app.settle();

  // Double-click `知识库` (`sidebar-row-0`) to open folder overview, then go to root (`全部页面`).
  let folder_nav = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|n| n.test_id.as_deref() == Some("sidebar-row-0"))
    .expect("知识库 row");
  let f_local = point(px(40.0), px(folder_nav.bounds.size.height.0 * 0.5));
  let f_page = point(
    folder_nav.bounds.origin.x + f_local.x,
    folder_nav.bounds.origin.y + f_local.y,
  );
  for clicks in [1, 2] {
    app.engine().control().dispatch_event(
      folder_nav.id,
      EventKind::Press,
      EventPayload::Press(PressEvent {
        position: f_local,
        page_position: f_page,
        modifiers: Modifiers::default(),
        clicks,
      }),
    );
    app.settle();
  }
  app.wait_for("id:overview-pane").unwrap();
  app.press("id:overview-crumb-0").unwrap();
  app.wait_for("id:overview-card-grid").unwrap();
  app.wait_for("id:overview-folder-label-0").unwrap();
  app.wait_for("1 项").unwrap();
  app.wait_for("id:overview-card-1").unwrap();
  app.settle();

  let find_node = |app: &Headless, tid: &str| {
    app
      .screen()
      .layout_nodes()
      .into_iter()
      .find(|n| n.test_id.as_deref() == Some(tid))
      .unwrap_or_else(|| panic!("{tid} must exist in layout tree"))
  };
  let grid = find_node(&app, "overview-card-grid");
  let folder_card = find_node(&app, "overview-card-0");
  let doc_card = find_node(&app, "overview-card-1");

  let start_local = point(
    px(doc_card.bounds.size.width.0 * 0.5),
    px(doc_card.bounds.size.height.0 * 0.5),
  );
  let start_page = point(
    doc_card.bounds.origin.x + start_local.x,
    doc_card.bounds.origin.y + start_local.y,
  );
  let lift_page = point(start_page.x - px(10.0), start_page.y);
  let lift_grid_local = point(
    lift_page.x - grid.bounds.origin.x,
    lift_page.y - grid.bounds.origin.y,
  );
  let folder_mid_page = point(
    folder_card.bounds.origin.x + px(folder_card.bounds.size.width.0 * 0.5),
    folder_card.bounds.origin.y + px(folder_card.bounds.size.height.0 * 0.5),
  );
  let folder_mid_grid_local = point(
    folder_mid_page.x - grid.bounds.origin.x,
    folder_mid_page.y - grid.bounds.origin.y,
  );

  // 1. Drag root document card past 4px -> mounts miniature paper ghost + rounded gray slot.
  let control = app.engine().control();
  control.dispatch_event(
    doc_card.id,
    EventKind::PressDown,
    EventPayload::Press(PressEvent {
      position: start_local,
      page_position: start_page,
      modifiers: Modifiers::default(),
      clicks: 1,
    }),
  );
  control.dispatch_event(
    grid.id,
    EventKind::MouseMove,
    EventPayload::Mouse(MouseEvent::new(
      lift_grid_local,
      lift_page,
      Modifiers::default(),
      Some(MouseButton::Left),
    )),
  );
  app.wait_for("id:overview-drag-ghost-doc").unwrap();
  app.wait_for("id:overview-drag-slot").unwrap();

  // 2. Move over folder card's middle pocket and release -> moves doc into folder (count 1 -> 2).
  control.dispatch_event(
    grid.id,
    EventKind::MouseMove,
    EventPayload::Mouse(MouseEvent::new(
      folder_mid_grid_local,
      folder_mid_page,
      Modifiers::default(),
      Some(MouseButton::Left),
    )),
  );
  control.dispatch_event(
    grid.id,
    EventKind::MouseUp,
    EventPayload::Mouse(MouseEvent::released(
      folder_mid_grid_local,
      folder_mid_page,
      Modifiers::default(),
      MouseButton::Left,
    )),
  );
  app.settle();
  app
    .wait_for_gone("id:overview-drag-ghost-doc", Duration::from_millis(600))
    .unwrap();
  app
    .wait_for_gone("id:overview-drag-slot", Duration::from_millis(600))
    .unwrap();
  app.wait_for("2 项").unwrap();
  app
    .wait_for_gone("id:overview-card-1", Duration::from_millis(600))
    .unwrap();

  // 3. Open the folder card (now containing 2 docs) and drag card 1 before card 0 to reorder.
  app.press("id:overview-card-0").unwrap();
  app.wait_for("id:overview-card-0").unwrap();
  app.wait_for("id:overview-card-1").unwrap();
  app.settle();

  let title_x_in_grid = |app: &Headless, needle: &str| -> f32 {
    let g = find_node(app, "overview-card-grid");
    app
      .screen()
      .layout_nodes()
      .into_iter()
      .find(|n| {
        n.text.as_ref().is_some_and(|t| t.text.text == needle)
          && n.bounds.origin.x.0 >= g.bounds.origin.x.0
          && n.bounds.origin.y.0 >= g.bounds.origin.y.0
      })
      .unwrap_or_else(|| panic!("text `{needle}` must appear inside overview-card-grid"))
      .bounds
      .origin
      .x
      .0
  };
  assert!(
    title_x_in_grid(&app, "欢迎使用 Mica") < title_x_in_grid(&app, "新页面"),
    "initially 欢迎使用 Mica should be to the left of 新页面"
  );

  let grid2 = find_node(&app, "overview-card-grid");
  let card0 = find_node(&app, "overview-card-0");
  let card1 = find_node(&app, "overview-card-1");
  let c1_local = point(
    px(card1.bounds.size.width.0 * 0.5),
    px(card1.bounds.size.height.0 * 0.5),
  );
  let c1_page = point(
    card1.bounds.origin.x + c1_local.x,
    card1.bounds.origin.y + c1_local.y,
  );
  let c0_left_page = point(
    card0.bounds.origin.x + px(card0.bounds.size.width.0 * 0.2),
    card0.bounds.origin.y + px(card0.bounds.size.height.0 * 0.5),
  );
  let c0_left_grid = point(
    c0_left_page.x - grid2.bounds.origin.x,
    c0_left_page.y - grid2.bounds.origin.y,
  );
  let control2 = app.engine().control();
  control2.dispatch_event(
    card1.id,
    EventKind::PressDown,
    EventPayload::Press(PressEvent {
      position: c1_local,
      page_position: c1_page,
      modifiers: Modifiers::default(),
      clicks: 1,
    }),
  );
  control2.dispatch_event(
    grid2.id,
    EventKind::MouseMove,
    EventPayload::Mouse(MouseEvent::new(
      c0_left_grid,
      c0_left_page,
      Modifiers::default(),
      Some(MouseButton::Left),
    )),
  );
  control2.dispatch_event(
    grid2.id,
    EventKind::MouseMove,
    EventPayload::Mouse(MouseEvent::new(
      c0_left_grid,
      c0_left_page,
      Modifiers::default(),
      Some(MouseButton::Left),
    )),
  );
  control2.dispatch_event(
    grid2.id,
    EventKind::MouseUp,
    EventPayload::Mouse(MouseEvent::released(
      c0_left_grid,
      c0_left_page,
      Modifiers::default(),
      MouseButton::Left,
    )),
  );
  app.settle();
  let x_new = title_x_in_grid(&app, "新页面");
  let x_welcome = title_x_in_grid(&app, "欢迎使用 Mica");
  assert!(
    x_new < x_welcome,
    "dragging card 1 onto the left half of card 0 must reorder siblings (x_new={x_new}, x_welcome={x_welcome})"
  );
}

// Phase 3 live document thumbnails: document cards render real opening blocks
// (`doc-thumb-body`) directly from cached CRDT blocks, skeuomorphic folder cards
// display their first child page's real miniature content on the upright front
// paper (`folder-peek-thumb-body`), and blank pages fall back cleanly.
#[test]
fn regression_overview_live_doc_thumbnails_and_folder_cover_peek() {
  use nsh_core::{EventKind, EventPayload, PressEvent, geometry::point, keymap::Modifiers};

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();

  // Double-click `知识库` (`sidebar-row-0`) to open folder overview.
  let folder_nav = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|n| n.test_id.as_deref() == Some("sidebar-row-0"))
    .expect("知识库 row");
  let f_local = point(px(40.0), px(folder_nav.bounds.size.height.0 * 0.5));
  let f_page = point(
    folder_nav.bounds.origin.x + f_local.x,
    folder_nav.bounds.origin.y + f_local.y,
  );
  for clicks in [1, 2] {
    app.engine().control().dispatch_event(
      folder_nav.id,
      EventKind::Press,
      EventPayload::Press(PressEvent {
        position: f_local,
        page_position: f_page,
        modifiers: Modifiers::default(),
        clicks,
      }),
    );
    app.settle();
  }

  // 1. Inside `知识库`: starter doc card renders real miniature content (`doc-thumb-body`).
  app.wait_for("id:overview-pane").unwrap();
  app.wait_for("id:doc-thumb-body").unwrap();
  app.wait_for("核心能力").unwrap();

  // 2. Navigate up to root (`全部页面`): folder card `知识库` renders its first child's
  //    real miniature content directly on the upright front paper (`folder-peek-thumb-body`).
  app.press("id:overview-crumb-0").unwrap();
  app.wait_for("id:overview-folder-label-0").unwrap();
  app.wait_for("id:folder-peek-thumb-body").unwrap();
  app.wait_for("核心能力").unwrap();
}

#[test]
fn regression_editor_breadcrumb_click_navigates_to_parent_folder_and_root() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.wait_for("id:ed-breadcrumb-root").unwrap();
  app.wait_for("id:ed-breadcrumb-folder-0").unwrap();

  // Clicking the immediate ancestor folder (`知识库`) opens that folder's overview pane.
  app.press("id:ed-breadcrumb-folder-0").unwrap();
  app.wait_for("id:overview-pane").unwrap();
  app.wait_for("id:overview-card-0").unwrap();
  app
    .wait_for("id:overview-breadcrumb >> text:知识库")
    .unwrap();

  // Re-open the document from the card, then click the workspace root breadcrumb segment.
  app.press("id:overview-card-0").unwrap();
  app.wait_for("id:ed-breadcrumb-root").unwrap();
  app.press("id:ed-breadcrumb-root").unwrap();
  app.wait_for("id:overview-pane").unwrap();
  app.wait_for("id:overview-folder-label-0").unwrap();
}

#[test]
fn regression_overview_card_menu_and_multi_column_list_view() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:ed-breadcrumb-folder-0").unwrap();
  app.wait_for("id:overview-pane").unwrap();
  app.wait_for("id:overview-card-menu-0").unwrap();

  // 1. Clicking card top-right `⋯` opens the floating item menu without opening the page.
  app.press("id:overview-card-menu-0").unwrap();
  app.wait_for("id:overview-item-menu").unwrap();
  app.wait_for("id:ov-ctx-duplicate").unwrap();
  app.wait_for("id:ov-ctx-rename").unwrap();
  app.wait_for("id:ov-ctx-delete").unwrap();

  // Trigger `创建副本` from the card menu and verify a second card appears.
  app.press("id:ov-ctx-duplicate").unwrap();
  app
    .wait_for_gone(
      "id:overview-item-menu",
      std::time::Duration::from_millis(600),
    )
    .unwrap();
  app.wait_for("id:overview-card-1").unwrap();

  // 2. Switch to multi-column list view and verify all four attribute columns + row `⋯` menu.
  app.press("id:overview-mode-list").unwrap();
  app.wait_for("id:overview-list-header").unwrap();
  app.wait_for("id:overview-col-title").unwrap();
  app.wait_for("id:overview-col-updated").unwrap();
  app.wait_for("id:overview-col-created").unwrap();
  app.wait_for("id:overview-col-visited").unwrap();
  app.wait_for("id:overview-row-0").unwrap();
  app.wait_for("id:overview-row-1").unwrap();

  app.press("id:overview-row-menu-0").unwrap();
  app.wait_for("id:overview-item-menu").unwrap();
  app.press_key("escape").unwrap();
  app
    .wait_for_gone(
      "id:overview-item-menu",
      std::time::Duration::from_millis(600),
    )
    .unwrap();
}

#[test]
fn regression_multi_dimension_sort_preserves_lossless_manual_order() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  // Create two pages inside `知识库` in explicit manual order: `Zeta` first, then `Alpha`.
  // (Alphabetical Title order will invert them to `Alpha` before `Zeta`.)
  app.press("id:new-page-btn").unwrap();
  app.wait_for("id:ed-breadcrumb-title").unwrap();
  app.press("id:ed-breadcrumb-title").unwrap();
  app.wait_for("id:ed-breadcrumb-title-input").unwrap();
  app
    .type_text("id:ed-breadcrumb-title-input", "Zeta")
    .unwrap();
  app.press_key("enter").unwrap();
  app
    .wait_for_gone(
      "id:ed-breadcrumb-title-input",
      std::time::Duration::from_millis(600),
    )
    .unwrap();

  app.press("id:new-page-btn").unwrap();
  app.wait_for("id:ed-breadcrumb-title").unwrap();
  app.press("id:ed-breadcrumb-title").unwrap();
  app.wait_for("id:ed-breadcrumb-title-input").unwrap();
  app
    .type_text("id:ed-breadcrumb-title-input", "Alpha")
    .unwrap();
  app.press_key("enter").unwrap();
  app
    .wait_for_gone(
      "id:ed-breadcrumb-title-input",
      std::time::Duration::from_millis(600),
    )
    .unwrap();

  // Open `知识库` overview in List mode so row vertical order is crisp and deterministic.
  app.press("id:ed-breadcrumb-folder-0").unwrap();
  app.wait_for("id:overview-pane").unwrap();
  app.press("id:overview-mode-list").unwrap();
  app.wait_for("id:overview-list-header").unwrap();

  let row_y = |app: &Headless, title: &str| -> f32 {
    let screen = app.screen();
    let table = screen
      .layout_nodes()
      .into_iter()
      .find(|n| n.test_id.as_deref() == Some("overview-list-table"))
      .expect("overview-list-table missing");
    screen
      .layout_nodes()
      .into_iter()
      .filter(|n| {
        n.bounds.origin.x.0 >= table.bounds.origin.x.0
          && n.bounds.origin.y.0 >= table.bounds.origin.y.0
      })
      .find(|n| n.text.as_ref().is_some_and(|t| t.text.text == title))
      .unwrap_or_else(|| panic!("row `{title}` not found in overview list"))
      .bounds
      .origin
      .y
      .0
  };

  // Initial manual order: `Zeta` was created before `Alpha`.
  assert!(
    row_y(&app, "Zeta") < row_y(&app, "Alpha"),
    "initial manual order must have Zeta before Alpha"
  );

  // Switch to Title sort via overview sort menu (`排序 -> 标题`).
  app.press("id:overview-sort-btn").unwrap();
  app.wait_for("id:sort-menu-popover").unwrap();
  app.press("id:sort-opt-title").unwrap();
  app
    .wait_for_gone(
      "id:sort-menu-popover",
      std::time::Duration::from_millis(600),
    )
    .unwrap();
  app.settle();
  assert!(
    row_y(&app, "Alpha") < row_y(&app, "Zeta"),
    "Title ascending sort must place Alpha before Zeta"
  );

  // Cycle through Created, Updated, Visited, and Kind via sidebar sort button.
  for opt in [
    "id:sort-opt-created",
    "id:sort-opt-updated",
    "id:sort-opt-visited",
    "id:sort-opt-kind",
  ] {
    app.press("id:sidebar-sort-btn").unwrap();
    app.wait_for("id:sort-menu-popover").unwrap();
    app.press(opt).unwrap();
    app
      .wait_for_gone(
        "id:sort-menu-popover",
        std::time::Duration::from_millis(600),
      )
      .unwrap();
  }

  // Return to `手动排序` -> original manual order (`Zeta` before `Alpha`) MUST be restored!
  app.press("id:sidebar-sort-btn").unwrap();
  app.wait_for("id:sort-menu-popover").unwrap();
  app.press("id:sort-opt-manual").unwrap();
  app
    .wait_for_gone(
      "id:sort-menu-popover",
      std::time::Duration::from_millis(600),
    )
    .unwrap();
  app.settle();
  assert!(
    row_y(&app, "Zeta") < row_y(&app, "Alpha"),
    "returning to 手动排序 must restore exact original manual order (Zeta before Alpha)"
  );
}

#[test]
fn regression_mobile_compact_breadcrumb_back_card_menu_and_long_press_touch_drag() {
  use nsh_core::geometry::point;
  use nsh_testing::DragOptions;
  use std::time::Duration;

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(390.0), px(844.0));
  config.environment.os = nsh_core::platform::Os::Ios;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  // 1. On 390px mobile viewport, compact back button `ed-breadcrumb-mobile-back` is shown
  //    without overflowing `ed-more` past 390px, and tapping it navigates to `知识库` overview.
  app.wait_for("id:ed-breadcrumb-mobile-back").unwrap();
  app.wait_for("id:ed-more").unwrap();
  let more_node = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|n| n.test_id.as_deref() == Some("ed-more"))
    .expect("ed-more missing");
  assert!(
    more_node.bounds.origin.x.0 + more_node.bounds.size.width.0 <= 390.0,
    "ed-more overflowed 390px with mobile back button: {:?}",
    more_node.bounds
  );

  app.press("id:ed-breadcrumb-mobile-back").unwrap();
  app.wait_for("id:overview-pane").unwrap();
  app.wait_for("id:overview-card-0").unwrap();
  app.wait_for("id:overview-card-menu-0").unwrap();

  // 2. Without any mouse hover, tapping the always-visible card `⋯` menu on narrow mobile works
  //    and duplicates the starter page so we have 2 cards to test touch drag-reorder.
  app.press("id:overview-card-menu-0").unwrap();
  app.wait_for("id:overview-item-menu").unwrap();
  app.press("id:ov-ctx-duplicate").unwrap();
  app
    .wait_for_gone("id:overview-item-menu", Duration::from_millis(600))
    .unwrap();
  app.wait_for("id:overview-card-1").unwrap();

  let find_node = |app: &Headless, tid: &str| {
    app
      .screen()
      .layout_nodes()
      .into_iter()
      .find(|n| n.test_id.as_deref() == Some(tid))
      .unwrap_or_else(|| panic!("missing test_id={tid}"))
  };
  let card_y = |app: &Headless, title: &str| -> f32 {
    let screen = app.screen();
    let grid = screen
      .layout_nodes()
      .into_iter()
      .find(|n| n.test_id.as_deref() == Some("overview-card-grid"))
      .expect("overview-card-grid missing");
    screen
      .layout_nodes()
      .into_iter()
      .filter(|n| {
        n.bounds.origin.x.0 >= grid.bounds.origin.x.0
          && n.bounds.origin.y.0 >= grid.bounds.origin.y.0
      })
      .find(|n| n.text.as_ref().is_some_and(|t| t.text.text == title))
      .unwrap_or_else(|| panic!("card `{title}` not found in mobile grid"))
      .bounds
      .origin
      .y
      .0
  };

  let orig_title = "欢迎使用 Mica";
  let copy_title = "欢迎使用 Mica (副本)";
  assert!(
    card_y(&app, orig_title) < card_y(&app, copy_title),
    "initially original card must sit above duplicated card"
  );

  // 3. Fast touch swipe (no long-press hold) must NOT hijack scrolling or reorder cards.
  let c0 = find_node(&app, "overview-card-0");
  let c1 = find_node(&app, "overview-card-1");
  let dy_to_top = (c0.bounds.origin.y.0 + c0.bounds.size.height.0 * 0.2)
    - (c1.bounds.origin.y.0 + c1.bounds.size.height.0 * 0.5);
  app
    .drag(
      "id:overview-card-1",
      point(px(0.0), px(dy_to_top)),
      DragOptions::default(),
    )
    .unwrap();
  app.settle();
  assert!(
    card_y(&app, orig_title) < card_y(&app, copy_title),
    "fast touch swipe without long-press must not reorder cards"
  );

  // 4. Holding touch for >500ms triggers NSH long-press lift, and dragging onto card 0 reorders!
  app
    .drag(
      "id:overview-card-1",
      point(px(0.0), px(dy_to_top)),
      DragOptions::default().hold(Duration::from_millis(600)),
    )
    .unwrap();
  app.settle();
  assert!(
    card_y(&app, copy_title) < card_y(&app, orig_title),
    "touch long-press drag must reorder card 1 above card 0 on mobile"
  );
}

#[test]
fn regression_overview_breadcrumb_last_folder_click_to_rename() {
  use nsh_core::{EventKind, EventPayload, PressEvent, geometry::point, keymap::Modifiers};

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  // Double-click `知识库` (`sidebar-row-0`) to enter its folder overview pane.
  let folder = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|n| n.test_id.as_deref() == Some("sidebar-row-0"))
    .expect("sidebar-row-0 folder missing");
  let local = point(
    px(folder.bounds.size.width.0 * 0.5),
    px(folder.bounds.size.height.0 * 0.5),
  );
  let page = point(
    folder.bounds.origin.x + local.x,
    folder.bounds.origin.y + local.y,
  );
  for clicks in [1, 2] {
    app.engine().control().dispatch_event(
      folder.id,
      EventKind::Press,
      EventPayload::Press(PressEvent {
        position: local,
        page_position: page,
        modifiers: Modifiers::default(),
        clicks,
      }),
    );
    app.settle();
  }
  app.wait_for("id:overview-pane").unwrap();
  app.wait_for("id:overview-breadcrumb-current").unwrap();

  // 1. Click the last folder crumb -> inline rename input opens; Escape cancels without changing.
  app.press("id:overview-breadcrumb-current").unwrap();
  app.wait_for("id:overview-breadcrumb-rename-input").unwrap();
  app
    .type_text("id:overview-breadcrumb-rename-input", "临时放弃名")
    .unwrap();
  app.press_key("escape").unwrap();
  app.settle();
  assert!(
    !app
      .screen()
      .matches("id:overview-breadcrumb-rename-input")
      .unwrap(),
    "Escape must exit overview folder breadcrumb rename"
  );
  app
    .wait_for("id:overview-breadcrumb-current >> text:知识库")
    .unwrap();

  // 2. Click again -> enter new folder name + Enter -> commits to breadcrumb and sidebar!
  app.press("id:overview-breadcrumb-current").unwrap();
  app.wait_for("id:overview-breadcrumb-rename-input").unwrap();
  app.press_key("ctrl+a").unwrap();
  app
    .type_text("id:overview-breadcrumb-rename-input", "架构沉淀")
    .unwrap();
  app.press_key("enter").unwrap();
  app.settle();
  app
    .wait_for("id:overview-breadcrumb-current >> text:架构沉淀")
    .unwrap();
  app.wait_for("id:sidebar-row-0 >> text:架构沉淀").unwrap();

  // 3. Navigate up to root (`全部页面`): root label is not a folder, so no rename button is mounted.
  app.press("id:overview-crumb-0").unwrap();
  app.settle();
  assert!(
    !app
      .screen()
      .matches("id:overview-breadcrumb-current")
      .unwrap(),
    "root `全部页面` crumb must remain non-editable"
  );
}

#[test]
fn regression_split_view_open_toggle_swap_and_close() {
  use std::time::Duration;

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:toggle-split-pane-btn").unwrap();
  assert!(
    !app.screen().matches("id:split-right-pane").unwrap(),
    "split pane must start closed by default"
  );

  // 1. Click header split-view toggle button -> opens right split pane with independent tab strip & `同步对照` badge.
  app.press("id:toggle-split-pane-btn").unwrap();
  app.wait_for("id:split-right-pane").unwrap();
  app.wait_for("id:split-pane-tab-strip").unwrap();
  app.wait_for("id:split-tab-0").unwrap();
  app.wait_for("id:split-view-divider").unwrap();
  app.wait_for("id:split-pane-same-doc-badge").unwrap();

  // 2. Toggle Phase 3 full WYSIWYG rich block editor inside right pane, then quick-edit, then back to preview.
  app.press("id:split-pane-rich-toggle-btn").unwrap();
  app.wait_for("id:split-ed-root").unwrap();
  app.wait_for("id:split-ed-toolbar").unwrap();
  app.wait_for("id:split-ed-ime-sink").unwrap();
  app.press("id:split-pane-edit-toggle-btn").unwrap();
  app.wait_for("id:split-pane-md-editor").unwrap();
  app.press("id:split-pane-edit-toggle-btn").unwrap();
  app.wait_for("id:split-pane-preview-body").unwrap();

  // 3. Create a second page and open it via top-tab context menu -> right pane now holds 2 independent tabs!
  app.press("id:new-page-btn").unwrap();
  app.settle();
  // Right pane still open with tab 0; right-click top tab 0 -> `在右侧分屏打开` appends tab 1 in right pane.
  app.right_click("id:doc-tab-0").unwrap();
  app.wait_for("id:doc-tab-ctx-menu").unwrap();
  app.wait_for("id:doc-tab-ctx-new-window").unwrap();
  app.press("id:doc-tab-ctx-split").unwrap();
  app.wait_for("id:split-tab-1").unwrap();

  // Close tab 1 -> split pane stays open with tab 0; close last tab 0 -> cleanly collapses back to single-pane!
  app.press("id:split-tab-close-1").unwrap();
  app
    .wait_for_gone("id:split-tab-1", Duration::from_millis(600))
    .unwrap();
  app.wait_for("id:split-tab-0").unwrap();
  app.press("id:split-tab-close-0").unwrap();
  app
    .wait_for_gone("id:split-right-pane", Duration::from_millis(600))
    .unwrap();

  // 4. `Ctrl+\` re-opens split pane cleanly and closes it again.
  app.press_key("ctrl+\\").unwrap();
  app.wait_for("id:split-right-pane").unwrap();
  app.press_key("ctrl+\\").unwrap();
  app
    .wait_for_gone("id:split-right-pane", Duration::from_millis(600))
    .unwrap();
}

#[test]
fn regression_page_templates_gallery_apply_save_custom_and_multi_window_menu() {
  use std::time::Duration;

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:app-menu-btn").unwrap();

  // 1. Open template gallery from Application Menu (`文件 -> 从模板新建页面…`),
  //    verify built-in `会议纪要`, and apply it to create a page.
  app.press("id:app-menu-btn").unwrap();
  app.wait_for("id:app-menu-templates").unwrap();
  app.press("id:app-menu-templates").unwrap();
  app.wait_for("id:template-picker-modal").unwrap();
  app.wait_for("会议纪要").unwrap();
  app.press("id:template-apply-btn").unwrap();
  app
    .wait_for_gone("id:template-picker-modal", Duration::from_millis(600))
    .unwrap();
  app.wait_for("行动项（Action Items）").unwrap();

  // 2. Save active page as a custom template via page `⋯` menu, then verify & delete it
  //    opening the gallery via the Account Menu (`页面模板库`).
  app.press("id:ed-more").unwrap();
  app.wait_for("id:page-menu-save-template").unwrap();
  app.press("id:page-menu-save-template").unwrap();
  app.wait_for("已将「会议纪要」存为页面模板").unwrap();

  app.press("id:account-menu-btn").unwrap();
  app.wait_for("id:account-menu-templates-btn").unwrap();
  app.press("id:account-menu-templates-btn").unwrap();
  app.wait_for("id:template-picker-modal").unwrap();
  app.wait_for("id:template-delete-0").unwrap();
  app.press("id:template-delete-0").unwrap();
  app
    .wait_for_gone("id:template-delete-0", Duration::from_millis(600))
    .unwrap();
  app.press("id:template-picker-close-btn").unwrap();
  app
    .wait_for_gone("id:template-picker-modal", Duration::from_millis(600))
    .unwrap();

  // 3. Multi-window host is mounted and top-tab right-click exposes `在新窗口中打开`.
  app.right_click("id:doc-tab-0").unwrap();
  app.wait_for("id:doc-tab-ctx-new-window").unwrap();
  app.press("id:doc-tab-ctx-new-window").unwrap();
  app.settle();
}

#[test]
fn regression_database_views_and_global_tags_with_graph_filtering() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:ed-breadcrumb-root").unwrap();

  // 1. Navigate to workspace root overview and switch to Database Table view.
  app.press("id:ed-breadcrumb-root").unwrap();
  app.wait_for("id:overview-mode-db-table").unwrap();
  app.press("id:overview-mode-db-table").unwrap();
  app.wait_for("id:db-table-view").unwrap();
  app.wait_for("id:db-new-record-btn").unwrap();

  // 2. Create a structured record (`status: 待办`, `priority: 中`, `tags: [任务]`),
  //    and verify the left sidebar remains clean (no inline `# 标签` pill block).
  app.press("id:db-new-record-btn").unwrap();
  app.wait_for("id:page-title-input").unwrap();
  assert!(
    !app.screen().matches("id:sidebar-tags-section").unwrap(),
    "sidebar must stay clean without inline `# 标签` pill block"
  );

  // 3. Return to root overview -> verify remembered Table view, inline Date editing, status cycle, Kanban Board, and Gallery views.
  app.press("id:ed-breadcrumb-root").unwrap();
  // Per-folder remembered default view automatically opens Table without re-clicking `overview-mode-db-table`!
  app.wait_for("id:db-table-view").unwrap();
  app.wait_for("id:db-row-status-0").unwrap();
  app.press("id:db-row-status-0").unwrap();
  app.settle();

  // Inline edit Date directly inside Table cell (`db-row-date-0` -> `db-inline-cell-input` -> Enter).
  app.wait_for("id:db-row-date-0").unwrap();
  app.press("id:db-row-date-0").unwrap();
  app.wait_for("id:db-inline-cell-input").unwrap();
  app.type_text("id:db-inline-cell-input", "").unwrap();
  app.press_key("ctrl+a").unwrap();
  app
    .type_text("id:db-inline-cell-input", "2026-08-15")
    .unwrap();
  app.press_key("enter").unwrap();
  app.wait_for("2026-08-15").unwrap();

  app.press("id:overview-mode-db-board").unwrap();
  app.wait_for("id:db-board-view").unwrap();
  app.wait_for("id:db-board-col-0").unwrap();
  app.wait_for("id:db-board-col-1").unwrap();
  app.wait_for("id:db-board-col-2").unwrap();

  // Leave overview and return -> root folder remembers Kanban Board as its default view!
  app.press("id:sidebar-row-1").unwrap();
  app.wait_for("id:ed-breadcrumb-root").unwrap();
  app.press("id:ed-breadcrumb-root").unwrap();
  app.wait_for("id:db-board-view").unwrap();

  app.press("id:overview-mode-db-gallery").unwrap();
  app.wait_for("id:db-gallery-view").unwrap();
  app.wait_for("id:db-gallery-card-0").unwrap();

  // 4. Open Tag Aggregation via Application Menu (`M -> 视图 -> 标签聚合`) -> open Knowledge Graph filtered by `#任务`.
  app.press("id:app-menu-btn").unwrap();
  app.wait_for("id:app-menu-group-view").unwrap();
  app.press("id:app-menu-group-view").unwrap();
  app.wait_for("id:app-menu-tags").unwrap();
  app.press("id:app-menu-tags").unwrap();
  app.wait_for("id:tag-aggregate-pane").unwrap();
  app.wait_for("id:tag-filter-chip-0").unwrap();
  app.press("id:tag-filter-chip-0").unwrap();
  app.wait_for("id:tag-doc-row-0").unwrap();
  app.press("id:tag-open-graph-btn").unwrap();
  app.wait_for("id:graph-dialog").unwrap();
  app.wait_for("id:graph-tag-filter-bar").unwrap();
  app.wait_for("id:graph-color-by-tag-toggle").unwrap();
  app.wait_for("id:graph-canvas").unwrap();
  app.press("id:graph-dialog-close").unwrap();
}

#[test]
fn regression_command_palette_and_workspace_ai_qa_with_clickable_citations() {
  use std::time::Duration;

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();

  // 1. `Ctrl+K` (without text selection) opens the Global Command Palette.
  app.press_key("ctrl+k").unwrap();
  app.wait_for("id:command-palette-modal").unwrap();
  app.wait_for("id:command-palette-input").unwrap();

  // 2. Fuzzy-search `问答` and press Enter -> opens Workspace AI Knowledge Q&A modal.
  app.type_text("id:command-palette-input", "问答").unwrap();
  app.wait_for("id:cmd-palette-item-cmd-ai-qa").unwrap();
  app.press_key("enter").unwrap();
  app
    .wait_for_gone("id:command-palette-modal", Duration::from_millis(600))
    .unwrap();
  app.wait_for("id:workspace-ai-qa-modal").unwrap();
  app.wait_for("id:ai-qa-scope-workspace").unwrap();
  app.wait_for("id:ai-qa-scope-folder").unwrap();

  // 3. Ask a question matching the seeded welcome page -> receives local citation answer with clickable source chip.
  app.type_text("id:ai-qa-input", "Mica").unwrap();
  app.press("id:ai-qa-submit-btn").unwrap();
  app.wait_for("id:ai-qa-turn-0").unwrap();
  app.wait_for("id:ai-qa-source-0-0").unwrap();

  // 4. Clicking source citation closes the Q&A modal and navigates cleanly to the cited page.
  app.press("id:ai-qa-source-0-0").unwrap();
  app
    .wait_for_gone("id:workspace-ai-qa-modal", Duration::from_millis(600))
    .unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();

  // 5. `Ctrl+Shift+K` always opens Command Palette and `Escape` dismisses it cleanly.
  app.press_key("ctrl+shift+k").unwrap();
  app.wait_for("id:command-palette-modal").unwrap();
  app.press_key("escape").unwrap();
  app
    .wait_for_gone("id:command-palette-modal", Duration::from_millis(600))
    .unwrap();
}

#[test]
fn regression_ai_weekly_summary_ollama_config_save_page_and_notifications_panel() {
  use std::time::Duration;

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();

  // 1. Enter root folder overview and click one-click `AI 汇总周报` trigger.
  app.press("id:ed-breadcrumb-root").unwrap();
  app.wait_for("id:overview-ai-summary-btn").unwrap();
  app.press("id:overview-ai-summary-btn").unwrap();
  app.wait_for("id:workspace-ai-qa-modal").unwrap();
  app.wait_for("id:ai-qa-scope-custom").unwrap();
  app.wait_for("id:ai-qa-turn-0").unwrap();

  // 2. Desktop local Ollama config bar toggles open with URL & model inputs.
  app.press("id:ai-qa-local-toggle-btn").unwrap();
  app.wait_for("id:ai-qa-local-config-panel").unwrap();
  app.wait_for("id:ai-qa-local-url-input").unwrap();

  // 3. Save summary turn directly as a new page (`💾 存为新页面`).
  app.wait_for("id:ai-qa-save-turn-0").unwrap();
  app.press("id:ai-qa-save-turn-0").unwrap();
  app
    .wait_for_gone("id:workspace-ai-qa-modal", Duration::from_millis(600))
    .unwrap();

  // 4. Open Collaboration Notifications & Workspace Activity modal from Application Menu (`视图`).
  app.press("id:app-menu-btn").unwrap();
  app.wait_for("id:app-menu-group-view").unwrap();
  app.press("id:app-menu-group-view").unwrap();
  app.wait_for("id:app-menu-notifications").unwrap();
  app.press("id:app-menu-notifications").unwrap();
  app.wait_for("id:notifications-panel-modal").unwrap();
  app.wait_for("id:notif-tab-inbox").unwrap();
  app.wait_for("id:notif-tab-activity").unwrap();
  app.press("id:notif-tab-activity").unwrap();
  app.wait_for("id:activity-item-0").unwrap();
  app.press("id:notif-tab-inbox").unwrap();

  // 5. Escape cleanly dismisses the notifications modal.
  app.press_key("escape").unwrap();
  app
    .wait_for_gone("id:notifications-panel-modal", Duration::from_millis(600))
    .unwrap();
}

#[test]
fn regression_embedded_database_block_relation_and_rollup() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();

  // 1. Create a target task page marked `已完成` with numeric `工时: 5`.
  app.press("id:new-page-btn").unwrap();
  app.wait_for("id:page-title-input").unwrap();
  app
    .type_text("id:page-title-input", "接口联调任务")
    .unwrap();
  app.press_key("enter").unwrap();
  let mut paste_task = nsh_core::PasteEvent::default();
  paste_task.text = "---\nstatus: 已完成\n工时: 5\n---\n\n任务已交付。".into();
  app.paste("id:mica-editor-ime-sink", &paste_task).unwrap();
  app.wait_for("任务已交付。").unwrap();

  // 2. Create a milestone page linking to the file of `接口联调任务` and embedding a `mica-db` block.
  app.press("id:new-page-btn").unwrap();
  app.wait_for("id:page-title-input").unwrap();
  app
    .type_text("id:page-title-input", "版本发布总览")
    .unwrap();
  app.press_key("enter").unwrap();
  let mut paste_db = nsh_core::PasteEvent::default();
  paste_db.text = concat!(
    "关联任务：[联调](./接口联调任务.md)\n\n",
    "```mica-db\n{\"title\":\"里程碑视图\",\"view\":\"table\",\"source\":\"workspace\",\"rollup\":\"done_percent\"}\n```\n"
  )
  .into();
  app.paste("id:mica-editor-ime-sink", &paste_db).unwrap();

  // 3. Embedded database block renders live table, clickable Relation chip, and 100% Rollup badge!
  app.wait_for("id:embedded-db-block").unwrap();
  app.wait_for("id:embedded-db-table").unwrap();
  app.wait_for("里程碑视图").unwrap();
  app.wait_for("1/1 完成 (100%)").unwrap();

  // 4. Switch embedded block layout to Board and Gallery cleanly.
  app.press("id:embedded-db-mode-board").unwrap();
  app.wait_for("id:embedded-db-board").unwrap();
  app.press("id:embedded-db-mode-gallery").unwrap();
  app.wait_for("id:embedded-db-gallery").unwrap();
  app.press("id:embedded-db-mode-table").unwrap();
  app.wait_for("id:embedded-db-table").unwrap();
}

#[test]
fn double_brackets_choose_a_page_and_insert_a_link() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();
  let title = "id:page-title-input";
  let sink = "id:mica-editor-ime-sink";
  let new_page = |app: &mut Headless, name: &str| {
    app.press("id:new-page-btn").unwrap();
    app.wait_for(title).unwrap();
    app.type_text(title, name).unwrap();
    app.press_key("enter").unwrap();
    app.settle();
  };
  new_page(&mut app, "安装步骤");
  new_page(&mut app, "总览");

  // Nothing to choose: the brackets are plain text.
  app.type_text(sink, "见 [[没有这页").unwrap();
  app.settle();
  assert!(!app.screen().matches("id:page-link-menu").unwrap());
  for _ in 0..4 {
    app.press_key("backspace").unwrap();
  }
  app.type_text(sink, "安").unwrap();
  app.wait_for("id:page-link-menu").unwrap();
  app.press_key("enter").unwrap();
  app.settle();
  assert!(!app.screen().matches("id:page-link-menu").unwrap());
  app.wait_for("见 安装步骤").unwrap();

  // Clicking it opens the page, which knows who links to it.
  app
    .press_at(
      "id:block-text-0",
      nsh_core::geometry::point(px(48.0), px(12.0)),
    )
    .unwrap();
  app.wait_for("id:editor-backlinks-panel").unwrap();
  app.wait_for("1 个反向链接").unwrap();
}

// Regression for #209: empty folder overview shows active workspace name as root
// crumb (not "全部页面"), mounts a working copy-path button in the overview
// breadcrumb, and exposes "复制路径" in the sidebar folder right-click menu.
#[test]
fn regression_issue_209_empty_folder_copy_path_and_workspace_root_crumb() {
  use nsh_core::{EventKind, EventPayload, PressEvent, geometry::point, keymap::Modifiers};

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:sidebar-row-0").unwrap();

  // 1. Focus root and create an empty folder, then rename it inline to `空目录`.
  app.press("id:sidebar-root-drop-zone").unwrap();
  app.settle();
  app.press("id:new-folder-btn").unwrap();
  app.wait_for("id:sidebar-inline-rename-input").unwrap();
  app.press_key("ctrl+a").unwrap();
  app
    .type_text("id:sidebar-inline-rename-input", "空目录")
    .unwrap();
  app.press_key("enter").unwrap();
  app.settle();
  app.wait_for("id:sidebar-row-1 >> text:空目录").unwrap();

  // 2. Right-click the empty folder in sidebar -> `ctx-copy-path` ("复制路径") is available and clickable.
  app.right_click("id:sidebar-row-1").unwrap();
  app.wait_for("id:sidebar-context-menu").unwrap();
  app.wait_for("id:ctx-copy-path").unwrap();
  app.press("id:ctx-copy-path").unwrap();
  app.settle();

  // 3. Double-click the empty folder to open its overview pane ->
  //    root crumb shows workspace name (`Mica 本地工作区`), NOT `全部页面`,
  //    and `overview-copy-path-btn` is mounted and works even when folder is empty.
  let empty_row = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|n| n.test_id.as_deref() == Some("sidebar-row-1"))
    .expect("sidebar-row-1");
  let local = point(px(40.0), px(14.0));
  let page = point(
    empty_row.bounds.origin.x + local.x,
    empty_row.bounds.origin.y + local.y,
  );
  for clicks in [1u32, 2u32] {
    app.engine().control().dispatch_event(
      empty_row.id,
      EventKind::Press,
      EventPayload::Press(PressEvent {
        position: local,
        page_position: page,
        modifiers: Modifiers::default(),
        clicks,
      }),
    );
    app.settle();
  }
  app.wait_for("id:overview-pane").unwrap();
  app.wait_for("id:overview-empty").unwrap();
  app
    .wait_for("id:overview-crumb-0 >> text:Mica 本地工作区")
    .unwrap();
  app
    .wait_for("id:overview-breadcrumb-current >> text:空目录")
    .unwrap();
  app.wait_for("id:overview-copy-path-btn").unwrap();
  app.press("id:overview-copy-path-btn").unwrap();
  app.settle();
}

// Regression for #210: clicking a search result whose page lives inside a
// collapsed folder automatically expands its ancestor folder(s) in the left
// sidebar tree so the active page becomes visible.
#[test]
fn regression_issue_210_search_result_click_auto_expands_sidebar_tree() {
  use std::time::Duration;

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:sidebar-row-0").unwrap();

  // At startup `知识库` folder is collapsed, so its child page `欢迎使用 Mica`
  // is NOT yet a visible sidebar row (`sidebar-row-1` does not exist).
  assert!(
    !app.screen().matches("id:sidebar-row-1").unwrap(),
    "child page inside collapsed folder should start hidden in sidebar"
  );

  // Open global search, search for `欢迎使用 Mica`, and click the hit.
  app.press("id:open-search-btn").unwrap();
  app.wait_for("id:search-panel").unwrap();
  app
    .type_text("id:search-query-input", "欢迎使用 Mica")
    .unwrap();
  app.wait_for("id:search-hit-0").unwrap();
  app.press("id:search-hit-0").unwrap();
  app
    .wait_for_gone("id:search-panel", Duration::from_millis(600))
    .unwrap();

  // Clicking the search hit must expand `知识库` so `欢迎使用 Mica` appears at `sidebar-row-1`.
  app
    .wait_for("id:sidebar-row-1 >> text:欢迎使用 Mica")
    .unwrap();
}

// Regression for #211: dragging a single page OR multiple selected pages across
// sibling page rows must smoothly target the exact pointer position (no blocked
// `Into` dead zone on pages, no stale pitch mismatch) and commit at the exact
// visual open-slot position.
#[test]
fn regression_issue_211_single_and_multi_select_sidebar_drag_matches_drop_position() {
  use nsh_core::{
    EventKind, EventPayload, MouseButton, MouseEvent, PressEvent, geometry::point,
    keymap::Modifiers,
  };
  use std::time::Duration;

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:sidebar-row-0").unwrap();

  // Create 4 root pages: P1, P2, P3, P4 (rows 1..=4 below collapsed folder `知识库` at row 0).
  for title in ["拖拽页A", "拖拽页B", "拖拽页C", "拖拽页D"] {
    app.press("id:sidebar-root-drop-zone").unwrap();
    app.settle();
    app.press("id:new-page-btn").unwrap();
    app.wait_for("id:page-title-input").unwrap();
    app.press_key("ctrl+a").unwrap();
    app.type_text("id:page-title-input", title).unwrap();
    app.press_key("enter").unwrap();
    app.settle();
  }
  app.wait_for("id:sidebar-row-1 >> text:拖拽页A").unwrap();
  app.wait_for("id:sidebar-row-2 >> text:拖拽页B").unwrap();
  app.wait_for("id:sidebar-row-3 >> text:拖拽页C").unwrap();
  app.wait_for("id:sidebar-row-4 >> text:拖拽页D").unwrap();

  let sorted_tree_rows = |app: &Headless| {
    let mut rows: Vec<_> = app
      .screen()
      .layout_nodes()
      .into_iter()
      .filter(|n| {
        n.test_id
          .as_deref()
          .is_some_and(|tid| tid.starts_with("tree-row-"))
      })
      .collect();
    rows.sort_by(|a, b| a.bounds.origin.y.0.total_cmp(&b.bounds.origin.y.0));
    rows
  };

  // 1. Single-page drag: drag `拖拽页A` (row 1) onto the bottom half of `拖拽页C` (row 3)
  //    (at 68% height — well inside the old blocked 30%-70% `Into` dead zone on pages!).
  let rows = sorted_tree_rows(&app);
  assert_eq!(rows.len(), 5, "expected folder + 4 root pages");
  let row1 = rows[1].clone();
  let row3 = rows[3].clone();
  let find_layout_node = |app: &Headless, tid: &str| {
    app
      .screen()
      .layout_nodes()
      .into_iter()
      .find(|n| n.test_id.as_deref() == Some(tid))
      .unwrap_or_else(|| panic!("expected layout node `{tid}`"))
  };
  let sidebar_root = find_layout_node(&app, "mica-sidebar");
  let p1_local = point(px(50.0), px(15.0));
  let p1_page = point(
    row1.bounds.origin.x + p1_local.x,
    row1.bounds.origin.y + p1_local.y,
  );
  let lift_page = point(p1_page.x, p1_page.y + px(8.0));
  let target_after_c_page = point(
    row3.bounds.origin.x + px(50.0),
    row3.bounds.origin.y + px(20.0),
  );
  let sidebar_local = |p: nsh_core::geometry::Point<nsh_core::geometry::Points>| {
    point(
      p.x - sidebar_root.bounds.origin.x,
      p.y - sidebar_root.bounds.origin.y,
    )
  };

  let control = app.engine().control();
  control.dispatch_event(
    row1.id,
    EventKind::PressDown,
    EventPayload::Press(PressEvent {
      position: p1_local,
      page_position: p1_page,
      modifiers: Modifiers::default(),
      clicks: 1,
    }),
  );
  control.dispatch_event(
    sidebar_root.id,
    EventKind::MouseMove,
    EventPayload::Mouse(MouseEvent::new(
      sidebar_local(lift_page),
      lift_page,
      Modifiers::default(),
      Some(MouseButton::Left),
    )),
  );
  app.settle();
  app.wait_for("id:tree-drag-ghost").unwrap();
  app.wait_for("id:sidebar-drag-slot").unwrap();

  control.dispatch_event(
    sidebar_root.id,
    EventKind::MouseMove,
    EventPayload::Mouse(MouseEvent::new(
      sidebar_local(target_after_c_page),
      target_after_c_page,
      Modifiers::default(),
      Some(MouseButton::Left),
    )),
  );
  app.settle();
  // Slot pill must remain visible (NOT hidden by a blocked `Into` state on leaf page).
  app.wait_for("id:sidebar-drag-slot").unwrap();

  control.dispatch_event(
    sidebar_root.id,
    EventKind::MouseUp,
    EventPayload::Mouse(MouseEvent::released(
      sidebar_local(target_after_c_page),
      target_after_c_page,
      Modifiers::default(),
      MouseButton::Left,
    )),
  );
  app.settle();
  app
    .wait_for_gone("id:tree-drag-ghost", Duration::from_millis(600))
    .unwrap();
  // Order must now be: [知识库, 拖拽页B, 拖拽页C, 拖拽页A, 拖拽页D]
  let visible_tree_order = |app: &Headless| -> Vec<String> {
    let sb = find_layout_node(app, "mica-sidebar");
    let sb_right = sb.bounds.origin.x.0 + sb.bounds.size.width.0;
    let mut items: Vec<(f32, String)> = app
      .screen()
      .layout_nodes()
      .into_iter()
      .filter(|n| n.bounds.origin.x.0 < sb_right)
      .filter_map(|n| {
        let t = n.text.as_ref()?.text.text.as_str();
        if t == "知识库" || t.starts_with("拖拽页") {
          Some((n.bounds.origin.y.0, t.to_string()))
        } else {
          None
        }
      })
      .collect();
    items.sort_by(|a, b| a.0.total_cmp(&b.0));
    items.into_iter().map(|(_, s)| s).collect()
  };
  assert_eq!(
    visible_tree_order(&app),
    vec!["知识库", "拖拽页B", "拖拽页C", "拖拽页A", "拖拽页D"]
  );

  // 2. Multi-select drag: Ctrl+Click `拖拽页B` and `拖拽页C` (now visual rows 1 and 2,
  //    whose keyed `sidebar-row-*` ids are still 2 and 3), then drag both together to
  //    the bottom half of `拖拽页D` (visual slot 3 after B & C lift).
  let click_b = find_layout_node(&app, "sidebar-row-2");
  let click_c = find_layout_node(&app, "sidebar-row-3");
  let ctrl_mods = Modifiers {
    ctrl: true,
    ..Modifiers::default()
  };
  for r in [&click_b, &click_c] {
    let loc = point(px(50.0), px(15.0));
    let pg = point(r.bounds.origin.x + loc.x, r.bounds.origin.y + loc.y);
    control.dispatch_event(
      r.id,
      EventKind::PressDown,
      EventPayload::Press(PressEvent {
        position: loc,
        page_position: pg,
        modifiers: ctrl_mods,
        clicks: 1,
      }),
    );
    control.dispatch_event(
      r.id,
      EventKind::Press,
      EventPayload::Press(PressEvent {
        position: loc,
        page_position: pg,
        modifiers: ctrl_mods,
        clicks: 1,
      }),
    );
    app.settle();
  }

  let rows_after = sorted_tree_rows(&app);
  let drag_row_b = rows_after[1].clone();
  let vis3_band = rows_after[3].clone();
  let start_b_page = point(
    drag_row_b.bounds.origin.x + px(50.0),
    drag_row_b.bounds.origin.y + px(15.0),
  );
  let lift_b_page = point(start_b_page.x, start_b_page.y + px(8.0));
  // Kept rows are [知识库(vis 0), 拖拽页A(vis 2), 拖拽页D(vis 3)] with open_slot=1 at init.
  // Moving to vis 3's bottom half (rows_after[3]'s Y band + 20px) targets `拖拽页D` After!
  let target_after_d_page = point(
    vis3_band.bounds.origin.x + px(50.0),
    vis3_band.bounds.origin.y + px(20.0),
  );

  control.dispatch_event(
    drag_row_b.id,
    EventKind::PressDown,
    EventPayload::Press(PressEvent {
      position: point(px(50.0), px(15.0)),
      page_position: start_b_page,
      modifiers: Modifiers::default(),
      clicks: 1,
    }),
  );
  control.dispatch_event(
    sidebar_root.id,
    EventKind::MouseMove,
    EventPayload::Mouse(MouseEvent::new(
      sidebar_local(lift_b_page),
      lift_b_page,
      Modifiers::default(),
      Some(MouseButton::Left),
    )),
  );
  app.settle();
  app.wait_for("id:tree-drag-ghost-deck").unwrap();

  control.dispatch_event(
    sidebar_root.id,
    EventKind::MouseMove,
    EventPayload::Mouse(MouseEvent::new(
      sidebar_local(target_after_d_page),
      target_after_d_page,
      Modifiers::default(),
      Some(MouseButton::Left),
    )),
  );
  app.settle();
  app.wait_for("id:sidebar-drag-slot").unwrap();

  control.dispatch_event(
    sidebar_root.id,
    EventKind::MouseUp,
    EventPayload::Mouse(MouseEvent::released(
      sidebar_local(target_after_d_page),
      target_after_d_page,
      Modifiers::default(),
      MouseButton::Left,
    )),
  );
  app.settle();
  app
    .wait_for_gone("id:tree-drag-ghost-deck", Duration::from_millis(600))
    .unwrap();
  // Order must now be: [知识库, 拖拽页A, 拖拽页D, 拖拽页B, 拖拽页C]
  assert_eq!(
    visible_tree_order(&app),
    vec!["知识库", "拖拽页A", "拖拽页D", "拖拽页B", "拖拽页C"]
  );
}

#[test]
fn regression_move_to_workspace_button_stays_reachable_in_a_short_window() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(560.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:sidebar-row-0").unwrap();

  // Two workspaces, each with starter pages. The app stays in the last one created,
  // so the dialog offers two targets and preselects neither.
  for name in ["目标甲", "目标乙"] {
    app.press("id:workspace-switcher-btn").unwrap();
    app.wait_for("id:ws-create-trigger").unwrap();
    app.press("id:ws-create-trigger").unwrap();
    app.wait_for("id:ws-create-input").unwrap();
    app.type_text("id:ws-create-input", name).unwrap();
    app.press("id:ws-create-confirm").unwrap();
    app
      .wait_for_gone(
        "id:workspace-switcher-popover",
        std::time::Duration::from_millis(800),
      )
      .unwrap();
    app.wait_for("id:new-page-btn").unwrap();
    app.press("id:new-page-btn").unwrap();
    app.wait_for("id:sidebar-row-0").unwrap();
  }

  app.right_click("id:sidebar-row-0").unwrap();
  app.wait_for("id:ctx-transfer-move").unwrap();
  app.press("id:ctx-transfer-move").unwrap();
  app.wait_for("id:transfer-dialog-panel").unwrap();
  let bounds = |app: &Headless, id: &str| {
    let nodes = app.screen().layout_nodes();
    let node = nodes.iter().find(|n| n.test_id.as_deref() == Some(id));
    node.unwrap_or_else(|| panic!("{id} laid out")).bounds
  };
  let assert_button_inside = |app: &Headless| {
    let panel = bounds(app, "transfer-dialog-panel");
    let button = bounds(app, "transfer-confirm-btn");
    assert!(
      button.origin.y.0 + button.size.height.0 <= panel.origin.y.0 + panel.size.height.0,
      "confirm button {button:?} is cut off by the dialog {panel:?}"
    );
  };

  // No target yet: the press says so instead of doing nothing.
  assert_button_inside(&app);
  app.press("id:transfer-confirm-btn").unwrap();
  app.wait_for("请先选择目标工作区").unwrap();
  assert_button_inside(&app);

  app.press("目标甲").unwrap();
  app.wait_for("id:destination-tree-picker").unwrap();
  assert!(!app.screen().matches("id:transfer-error").unwrap());
  assert_button_inside(&app);
  app.press("id:transfer-confirm-btn").unwrap();
  app
    .wait_for_gone(
      "id:transfer-dialog-panel",
      std::time::Duration::from_millis(800),
    )
    .unwrap();
  assert!(
    !app.screen().matches("id:sidebar-row-0").unwrap(),
    "the page left this workspace"
  );
}

/// GitHub issue 216: with the section collapsed, a new folder was created out of
/// sight and the button seemed dead.
#[test]
fn creating_while_the_pages_section_is_collapsed_opens_it() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:sidebar-row-0").unwrap();

  for (button, name) in [
    ("id:new-folder-btn", "新文件夹"),
    ("id:new-page-btn", "新页面"),
  ] {
    app.press("id:toggle-pages-section").unwrap();
    app.settle();
    assert!(app.press("id:sidebar-row-0").is_err(), "collapsed");
    app.press(button).unwrap();
    app.wait_for("id:sidebar-row-0").unwrap();
    app.wait_for(name).unwrap();
  }
}

/// Issue #222: the search dialog listed the first pages of the tree, all marked
/// "recently edited". An edit made here counts before the next refresh.
#[test]
fn regression_search_recents_follow_the_last_edit() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:sidebar-root-drop-zone").unwrap();
  for title in ["较早的页面", "较新的页面"] {
    app.press("id:new-page-btn").unwrap();
    app.wait_for("id:page-title-input").unwrap();
    app.type_text("id:page-title-input", title).unwrap();
    app.press_key("enter").unwrap();
    app.settle();
  }
  let first_recent = |app: &mut Headless| {
    app.press("id:open-search-btn").unwrap();
    app.wait_for("id:search-recent-0").unwrap();
    let texts: Vec<String> = app
      .screen()
      .texts()
      .into_iter()
      .map(str::to_owned)
      .collect();
    app.press_key("escape").unwrap();
    app.settle();
    let at = texts.iter().rposition(|t| t.contains("最近编辑")).unwrap();
    texts[at..]
      .iter()
      .find(|t| t.contains("的页面"))
      .cloned()
      .unwrap()
  };
  assert_eq!(first_recent(&mut app), "较新的页面");

  app.press("较早的页面").unwrap();
  app.settle();
  let mut paste = nsh_core::PasteEvent::default();
  paste.text = "补一句".to_owned();
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app.wait_for("补一句").unwrap();
  assert_eq!(first_recent(&mut app), "较早的页面");
}
