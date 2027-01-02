use nsh_core::geometry::{px, size};
use nsh_engine::EngineConfig;
use nsh_testing::{DragOptions, Headless, windowed_root};

#[test]
fn regression_table_wysiwyg_chrome_handles_expand_bars_and_hscroll() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();

  let mut paste = nsh_core::PasteEvent::default();
  paste.text = "| 编号 | **待确认事项** | 责任方 |\n| --- | --- | --- |\n| IDC-01 | **单机柜可用功率** (kW/柜) | IDC |\n| NET-02 | Q3400-RA / 200G / 接入交换机准确型号与端口 | 网络供应商 |".into();
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app.wait_for("id:node-view-table").unwrap();
  app.wait_for("IDC-01").unwrap();
  app.wait_for("单机柜可用功率 (kW/柜)").unwrap();

  // 1. Clicking a header or body cell mounts the transparent WYSIWYG caret + IME proxy
  //    WITHOUT hiding/replacing the cell's rich rendered text!
  app.press("id:table-cell-0-0-1").unwrap();
  app.wait_for("id:table-cell-input-0-0-1").unwrap();
  app.wait_for("id:mica-table-active-caret").unwrap();
  app.wait_for("待确认事项").unwrap();

  // 2. Full-height column resize handles exist for inner borders AND right edge,
  //    and the horizontal scrollbar element is mounted.
  app.wait_for("id:table-col-resize-0-1").unwrap();
  app.wait_for("id:table-col-resize-0-2").unwrap();
  app.wait_for("id:table-col-resize-0-3").unwrap();
  app.wait_for("id:table-horizontal-scrollbar").unwrap();

  // 3. Legacy chrome: top-left corner menu, top column anchor menu, left row anchor menu,
  //    and right/bottom `+` expand bars all work!
  app.press("id:table-corner-handle").unwrap();
  app.wait_for("id:table-corner-menu").unwrap();
  app.press("id:table-autofit").unwrap();

  app.press("id:table-col-handle-1").unwrap();
  app.wait_for("id:table-col-menu").unwrap();
  app.press("id:table-col-align-center").unwrap();

  app.press("id:table-row-handle-1").unwrap();
  app.wait_for("id:table-row-menu").unwrap();
  app.press("id:table-row-insert-below").unwrap();
  // Original 3 rows -> 4 rows (`table-row-handle-3` now exists!)
  app.wait_for("id:table-row-handle-3").unwrap();

  // Bottom `+` bar appends a 5th row (`table-row-handle-4`), right `+` bar appends a 4th column (`table-col-handle-3`).
  app.press("id:table-add-row-bar").unwrap();
  app.wait_for("id:table-row-handle-4").unwrap();
  app.press("id:table-add-col-bar").unwrap();
  app.wait_for("id:table-col-handle-3").unwrap();

  // 4. Verify the table grid's left edge (`table-cell-0-0-0`) aligns flush with the
  //    page title's left edge (`page-title-input`) within 2.5px (the left row-handle
  //    gutter sits cleanly in the negative left margin).
  let nodes = app.screen().layout_nodes();
  let title_box = nodes
    .iter()
    .find(|n| n.test_id.as_deref() == Some("page-title-input"))
    .expect("title input present")
    .bounds;
  let cell_box = nodes
    .iter()
    .find(|n| n.test_id.as_deref() == Some("table-cell-0-0-0"))
    .expect("first table cell present")
    .bounds;
  assert!(
    (cell_box.origin.x.0 - title_box.origin.x.0).abs() <= 2.5,
    "table left edge ({}) must align flush with page left edge ({})",
    cell_box.origin.x.0,
    title_box.origin.x.0
  );

  // 5. Code block language picker aligns labels flush with the search box (no empty left gutter)
  //    and closes cleanly on Escape AND on outside click.
  app.press("id:ed-slash-open").unwrap();
  app.wait_for("id:slash-code").unwrap();
  app.press("id:slash-code").unwrap();
  app.wait_for("id:code-lang-btn").unwrap();
  app.press("id:code-lang-btn").unwrap();
  app.wait_for("id:code-lang-picker").unwrap();
  app.wait_for("id:code-lang-search").unwrap();
  app.wait_for("id:code-lang-label-bash").unwrap();
  let picker_nodes = app.screen().layout_nodes();
  let search_box = picker_nodes
    .iter()
    .find(|n| n.test_id.as_deref() == Some("code-lang-search"))
    .expect("code-lang-search must have layout bounds")
    .bounds;
  let label_box = picker_nodes
    .iter()
    .find(|n| n.test_id.as_deref() == Some("code-lang-label-bash"))
    .expect("code-lang-label-bash must have layout bounds")
    .bounds;
  let left_offset = label_box.origin.x.0 - search_box.origin.x.0;
  assert!(
    (8.0..=14.0).contains(&left_offset),
    "code language label left edge ({}) must align with search box inner padding ({} + ~10px), got offset={left_offset}",
    label_box.origin.x.0,
    search_box.origin.x.0
  );
  app.press_key("escape").unwrap();
  app
    .wait_for_gone("id:code-lang-picker", std::time::Duration::from_millis(800))
    .unwrap();
  app.press("id:code-lang-btn").unwrap();
  app.wait_for("id:code-lang-picker").unwrap();
  app.press("id:table-cell-0-0-0").unwrap();
  app
    .wait_for_gone("id:code-lang-picker", std::time::Duration::from_millis(800))
    .unwrap();
}

#[nsh_core::prelude::component]
fn TableCellMidCaretHarness() -> impl nsh_core::prelude::IntoElement {
  use nsh_core::prelude::*;
  use std::{cell::RefCell, rc::Rc};

  let md = "\
| DGX OS 大版本 | 底层 Ubuntu 版本 | 典型适配硬件与定位 |\n\
| --- | --- | --- |\n\
| **DGX OS 7** | **Ubuntu 24.04 LTS** (7.6.0 对应 24.04.5) | 当前 DGX B200 / B300 生产主力基线 |\n";
  let bridge = mica_rust::editor_bridge::MicaDocumentBridge::from_markdown(md);
  let layouts = Rc::new(RefCell::new(
    mica_rust::text_geometry::VisibleLayoutCache::default(),
  ));
  let dark_mode = signal(false);
  let page_width = signal(880.0_f32);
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
    .pt(px(140.0))
    .pl(px(180.0))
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
      .estimated_item_size(px(120.0))
      .flex_1()
      .w_full()
      .h_full(),
    )
}

#[test]
fn regression_table_cell_mid_click_places_caret_in_middle_and_drag_selects_substring() {
  use nsh_core::{
    EventKind, EventPayload, MouseButton, MouseEvent, PayloadValue, PressEvent, geometry::point,
    keymap::Modifiers,
  };

  let mut config = EngineConfig::new(windowed_root::<TableCellMidCaretHarness>());
  config.viewport = size(px(1100.0), px(700.0));
  let mut app = Headless::start(config).unwrap();

  app.wait_for("id:table-cell-0-1-1").unwrap();
  let cell_node = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|n| n.test_id.as_deref() == Some("table-cell-0-1-1"))
    .expect("target table cell must exist");
  let cell_id = cell_node.id;
  let cell_bounds = cell_node.bounds;

  // 1. Click near the start/middle of the cell (local x=48px inside a >200px cell)
  //    in a table offset far from window (0, 0) (`pl=180, pt=140`).
  //    Previously, `on_press_down` subtracted parent-local origin from `page_position`
  //    AND `on_press` snapped the caret back to end-of-cell on mouse-up!
  app
    .press_at("id:table-cell-0-1-1", point(px(48.0), px(18.0)))
    .unwrap();
  app.wait_for("id:mica-table-active-caret").unwrap();

  // Simulate the Windows RichEdit `set_value` -> `EM_SETSEL(end, end)` spurious
  // initial `SelectionChange` echo right after mount: caret must NOT jump to end!
  let input_id = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|n| n.test_id.as_deref() == Some("table-cell-input-0-1-1"))
    .expect("active table cell input proxy must exist")
    .id;
  app.engine().control().dispatch_event(
    input_id,
    EventKind::SelectionChange,
    EventPayload::Map(vec![
      ("start", PayloadValue::Number(36.0)),
      ("end", PayloadValue::Number(36.0)),
    ]),
  );
  app.settle();

  let caret_bounds = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|n| n.test_id.as_deref() == Some("mica-table-active-caret"))
    .expect("active table caret must be rendered")
    .bounds;
  let caret_local_x = caret_bounds.origin.x.0 - cell_bounds.origin.x.0;
  assert!(
    caret_local_x > 16.0 && caret_local_x < 96.0,
    "clicking at local x=48 must place caret near the clicked character and resist RichEdit end-echo (got local x={caret_local_x:.1}, cell width={:.1})",
    cell_bounds.size.width.0
  );

  // 2. Desktop left-button drag within the same cell from local x=48 to x=148:
  //    dispatch the exact desktop mouse sequence (`PressDown` -> `MouseMove(Left)` -> `MouseUp` -> `Press`).
  //    Must highlight a substring inside the cell and KEEP it selected after release!
  let start_local = point(px(48.0), px(18.0));
  let start_page = point(
    cell_bounds.origin.x + start_local.x,
    cell_bounds.origin.y + start_local.y,
  );
  let end_local = point(px(148.0), px(18.0));
  let end_page = point(
    cell_bounds.origin.x + end_local.x,
    cell_bounds.origin.y + end_local.y,
  );
  let control = app.engine().control();
  control.dispatch_event(
    cell_id,
    EventKind::PressDown,
    EventPayload::Press(PressEvent {
      position: start_local,
      page_position: start_page,
      modifiers: Modifiers::default(),
      clicks: 1,
    }),
  );
  control.dispatch_event(
    cell_id,
    EventKind::MouseMove,
    EventPayload::Mouse(MouseEvent::new(
      end_local,
      end_page,
      Modifiers::default(),
      Some(MouseButton::Left),
    )),
  );
  control.dispatch_event(
    cell_id,
    EventKind::MouseUp,
    EventPayload::Mouse(MouseEvent::released(
      end_local,
      end_page,
      Modifiers::default(),
      MouseButton::Left,
    )),
  );
  // Desktop also delivers `on_press` when mouse-up occurs inside the same view.
  control.dispatch_event(cell_id, EventKind::Press, EventPayload::None);

  app.wait_for("id:mica-table-cell-selection-rect").unwrap();
  let sel_rect = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|n| n.test_id.as_deref() == Some("mica-table-cell-selection-rect"))
    .expect("intra-cell selection highlight must remain visible after drag release")
    .bounds;
  assert!(
    sel_rect.size.width.0 >= 50.0,
    "intra-cell drag selection must highlight dragged substring (got width={:.1})",
    sel_rect.size.width.0
  );
  let sel_local_x = sel_rect.origin.x.0 - cell_bounds.origin.x.0;
  assert!(
    sel_local_x > 16.0 && sel_local_x < 96.0,
    "intra-cell selection highlight must start near drag anchor x=48 (got local x={sel_local_x:.1})"
  );
}

#[test]
fn regression_table_default_fits_page_live_column_drag_and_right_edge_resize() {
  use nsh_core::geometry::point;

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();

  // Paste a 5-column table with long Chinese/English content (same class as the bug report).
  let mut paste = nsh_core::PasteEvent::default();
  paste.text = concat!(
    "| Fortinet 公告编号 | CVE 编号 | 严重级别 / CVSSv3 | 漏洞类型与受影响组件 | 风险描述 |\n",
    "| --- | --- | --- | --- | --- |\n",
    "| **FG-IR-26-268** | CVE-2026-126254 | **Critical (9.6)** | 数值截断错误 (CWE-197) / BGP Daemon | 已认证 iBGP 邻居可发送特制报文，触发路由属性异常 |\n",
    "| **FG-IR-26-267** | CVE-2026-126253 | **Critical (9.3)** | 认证绕过 (CWE-305) / OSPF Daemon | 相邻网段未认证攻击者可通过特制报文绕过认证 |\n",
  )
  .into();
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app.wait_for("id:node-view-table").unwrap();
  app.wait_for("id:table-col-resize-0-5").unwrap();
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
  let total_cols_w = |app: &Headless| -> f32 {
    (0..5)
      .map(|c| bounds_of(app, &format!("table-cell-0-0-{c}")).size.width.0)
      .sum()
  };

  // 1. Default 5-column table MUST fit within page column width (no horizontal overflow / scrollbar).
  let title_box = bounds_of(&app, "page-title-input");
  let initial_total_w = total_cols_w(&app);
  let initial_sb = bounds_of(&app, "table-horizontal-scrollbar");
  assert!(
    initial_total_w <= title_box.size.width.0 + 3.0,
    "default 5-col table width ({initial_total_w}) must fit page width ({})",
    title_box.size.width.0
  );
  assert!(
    initial_sb.size.height.0 <= 1.5,
    "default page-fit table must not show horizontal scrollbar (got height {})",
    initial_sb.size.height.0
  );

  // 2. Dragging an inner column divider (`table-col-resize-0-2`) MUST update cell widths
  //    in REAL TIME while the pointer is still held down (before release)!
  let col1_before = bounds_of(&app, "table-cell-0-0-1").size.width.0;
  let col2_before = bounds_of(&app, "table-cell-0-0-2").size.width.0;
  app
    .drag_and_hold(
      "id:table-col-resize-0-2",
      point(px(45.0), px(0.0)),
      DragOptions::default(),
    )
    .unwrap();
  let col1_mid = bounds_of(&app, "table-cell-0-0-1").size.width.0;
  let col2_mid = bounds_of(&app, "table-cell-0-0-2").size.width.0;
  assert!(
    col1_mid > col1_before + 30.0 && col2_mid < col2_before - 30.0,
    "column widths must update live mid-drag before release: col1 {col1_before}->{col1_mid}, col2 {col2_before}->{col2_mid}"
  );
  app.drop_held().unwrap();
  app.settle();
  let col1_after = bounds_of(&app, "table-cell-0-0-1").size.width.0;
  assert!(
    (col1_after - col1_mid).abs() <= 4.0,
    "persisted column width after release ({col1_after}) must match live drag width ({col1_mid})"
  );

  // 3. Dragging the RIGHTMOST edge (`table-col-resize-0-5`) right MUST widen the last column
  //    and total table width past page width LIVE during drag, revealing the horizontal scrollbar,
  //    and persist after release!
  let col0_before_right = bounds_of(&app, "table-cell-0-0-0").size.width.0;
  let col4_before_right = bounds_of(&app, "table-cell-0-0-4").size.width.0;
  let total_before_right = total_cols_w(&app);
  app
    .drag_and_hold(
      "id:table-col-resize-0-5",
      point(px(180.0), px(0.0)),
      DragOptions::default(),
    )
    .unwrap();
  let col0_mid_right = bounds_of(&app, "table-cell-0-0-0").size.width.0;
  let col4_mid_right = bounds_of(&app, "table-cell-0-0-4").size.width.0;
  let total_mid_right = total_cols_w(&app);
  let sb_mid_right = bounds_of(&app, "table-horizontal-scrollbar");
  assert!(
    col4_mid_right > col4_before_right + 140.0,
    "dragging rightmost edge right must live-widen last column: {col4_before_right}->{col4_mid_right}"
  );
  assert!(
    (col0_mid_right - col0_before_right).abs() <= 2.0,
    "dragging rightmost edge right must keep earlier columns stable: {col0_before_right}->{col0_mid_right}"
  );
  assert!(
    total_mid_right > title_box.size.width.0 + 140.0,
    "dragging rightmost edge right must allow table to exceed page width ({total_mid_right} vs {})",
    title_box.size.width.0
  );
  assert!(
    sb_mid_right.size.height.0 >= 7.0,
    "horizontal scrollbar must appear live once dragged past page width (got height {})",
    sb_mid_right.size.height.0
  );

  app.drop_held().unwrap();
  app.settle();
  let total_after_right = total_cols_w(&app);
  let sb_after_right = bounds_of(&app, "table-horizontal-scrollbar");
  assert!(
    total_after_right > total_before_right + 140.0,
    "widened table width must persist after releasing rightmost edge: {total_before_right}->{total_after_right}"
  );
  assert!(
    sb_after_right.size.height.0 >= 7.0,
    "horizontal scrollbar must remain visible after releasing overflow drag"
  );

  // 4. Dragging the rightmost edge back left shrinks the table back within page width.
  app
    .drag_and_hold(
      "id:table-col-resize-0-5",
      point(px(-220.0), px(0.0)),
      DragOptions::default(),
    )
    .unwrap();
  let total_mid_narrow = total_cols_w(&app);
  assert!(
    total_mid_narrow < total_after_right - 160.0,
    "dragging rightmost edge left must live-narrow table: {total_after_right}->{total_mid_narrow}"
  );
  app.drop_held().unwrap();
  app.settle();
  let total_after_narrow = total_cols_w(&app);
  assert!(
    total_after_narrow <= title_box.size.width.0 + 2.0,
    "narrowed table must fit back inside page width ({total_after_narrow} vs {})",
    title_box.size.width.0
  );
}

#[test]
fn regression_wide_many_column_table_auto_overflows_with_bottom_scrollbar() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();

  // Issue #205: a 10-column table must automatically exceed page width rather than
  // crushing every column, and display the bottom horizontal scrollbar.
  let mut paste = nsh_core::PasteEvent::default();
  paste.text = concat!(
    "| C1 | C2 | C3 | C4 | C5 | C6 | C7 | C8 | C9 | C10 |\n",
    "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |\n",
    "| SXM1 | PCI-97 | NVSwitch-1 | Link71 | Fatal | Down | FW-01 | Rack-A | Node-01 | Checked |\n",
  )
  .into();
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app.wait_for("id:node-view-table").unwrap();
  app.wait_for("id:table-cell-0-0-9").unwrap();
  app.settle();

  let nodes = app.screen().layout_nodes();
  let title_w = nodes
    .iter()
    .find(|n| n.test_id.as_deref() == Some("page-title-input"))
    .expect("title input present")
    .bounds
    .size
    .width
    .0;
  let total_w: f32 = (0..10)
    .map(|c| {
      nodes
        .iter()
        .find(|n| n.test_id.as_deref() == Some(&format!("table-cell-0-0-{c}")))
        .expect("cell present")
        .bounds
        .size
        .width
        .0
    })
    .sum();
  let sb_h = nodes
    .iter()
    .find(|n| n.test_id.as_deref() == Some("table-horizontal-scrollbar"))
    .expect("bottom scrollbar present")
    .bounds
    .size
    .height
    .0;
  assert!(
    total_w > title_w + 50.0,
    "10-column table ({total_w}) must overflow page width ({title_w}) to keep columns readable"
  );
  assert!(
    sb_h >= 10.0,
    "wide 10-column table must show visible bottom horizontal scrollbar (got height {sb_h})"
  );
}

#[test]
fn regression_vertical_scroll_over_table_divider_never_triggers_column_resize() {
  use nsh_core::geometry::point;

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(390.0), px(844.0));
  config.environment.os = nsh_core::platform::Os::Android;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:toggle-sidebar-btn").unwrap();
  app.wait_for("id:new-page-btn").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  if app.press("id:mobile-left-drawer-backdrop").is_ok() {
    app.settle();
  }

  // Build a scrollable document with a 2-column table (center divider right in the
  // natural vertical thumb-scrolling lane — issue #207).
  let mut md = String::from("| 左侧栏目 | 右侧详情内容说明 |\n| --- | --- |\n");
  for i in 0..8 {
    md.push_str(&format!(
      "| 项目 {i} | 较长的右侧说明文字用于展示上下滑动表格场景 {i} |\n"
    ));
  }
  for i in 0..24 {
    md.push_str(&format!(
      "\n第 {i} 段用于撑起页面垂直滚动高度的测试正文。\n"
    ));
  }
  let mut paste = nsh_core::PasteEvent::default();
  paste.text = md;
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app.wait_for("id:table-col-resize-0-1").unwrap();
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

  let col0_before = bounds_of(&app, "table-cell-0-0-0").size.width.0;
  let col1_before = bounds_of(&app, "table-cell-0-0-1").size.width.0;
  let table_y_before = bounds_of(&app, "node-view-table").origin.y.0;

  // 1. Vertical touch swipe starting directly on the center divider (with slight
  //    natural thumb horizontal drift) MUST scroll the page and NEVER resize columns.
  app
    .drag(
      "id:table-col-resize-0-1",
      point(px(6.0), px(-160.0)),
      DragOptions::default(),
    )
    .unwrap();
  app.settle();

  let col0_after_scroll = bounds_of(&app, "table-cell-0-0-0").size.width.0;
  let col1_after_scroll = bounds_of(&app, "table-cell-0-0-1").size.width.0;
  let table_y_after_scroll = bounds_of(&app, "node-view-table").origin.y.0;
  assert!(
    (col0_after_scroll - col0_before).abs() <= 0.5
      && (col1_after_scroll - col1_before).abs() <= 0.5,
    "vertical swipe on center divider must not resize columns: col0 {col0_before}->{col0_after_scroll}, col1 {col1_before}->{col1_after_scroll}"
  );
  assert!(
    table_y_after_scroll < table_y_before - 40.0,
    "vertical swipe on center divider must scroll document vertically: y {table_y_before}->{table_y_after_scroll}"
  );

  // 2. Intentional horizontal drag on the same divider MUST still resize columns smoothly.
  app
    .drag(
      "id:table-col-resize-0-1",
      point(px(44.0), px(0.0)),
      DragOptions::default(),
    )
    .unwrap();
  app.settle();
  let col0_after_resize = bounds_of(&app, "table-cell-0-0-0").size.width.0;
  assert!(
    col0_after_resize > col0_before + 25.0,
    "intentional horizontal drag on divider must resize column: {col0_before}->{col0_after_resize}"
  );
}

#[test]
fn regression_table_br_renders_multiline_and_progressive_ctrl_a_reaches_full_document() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:sidebar-root-drop-zone").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("id:page-title-input").unwrap();
  app
    .type_text("id:page-title-input", "表格换行与全选回归")
    .unwrap();
  app.press_key("enter").unwrap();
  app.settle();

  let md = concat!(
    "表前正文段落\n\n",
    "| 项目 | 内容 |\n",
    "| --- | --- |\n",
    "| 合格标准 | ① **驱动**：`eth0` <br>② **双归**：0 偏差 <br/>③ **速率**：`200G` |\n\n",
    "表后正文段落"
  );
  let mut paste = nsh_core::PasteEvent::default();
  paste.text = md.to_owned();
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app.wait_for("id:table-cell-1-1-1").unwrap();
  app.settle();

  // 1. `<br>` and `<br/>` must render as real multi-line breaks, never literal `<br>`.
  let texts = app.screen().texts();
  assert!(
    !texts.iter().any(|t| t.contains("<br")),
    "table cell must not render literal <br> tags: {texts:?}"
  );
  assert!(
    texts
      .iter()
      .any(|t| t.contains("① 驱动：eth0") && t.contains('\n') && t.contains("② 双归：0 偏差")),
    "table cell must contain real newline breaks between lines: {texts:?}"
  );

  // 2. Click inside cell (1, 1) and press Ctrl+A progressively:
  //    1st Ctrl+A -> selects all text inside the cell (cell input stays mounted);
  //    2nd Ctrl+A -> promotes to whole-table selection (cell input unmounts);
  //    3rd Ctrl+A -> promotes to full document selection (Delete/Backspace wipes all blocks).
  app.press("id:table-cell-1-1-1").unwrap();
  app.wait_for("id:table-cell-input-1-1-1").unwrap();
  app.settle();

  // 1st Ctrl+A: select all text inside the cell (cell stays focused).
  app.press_key("ctrl+a").unwrap();
  app.settle();
  assert!(
    app
      .screen()
      .layout_nodes()
      .iter()
      .any(|n| n.test_id.as_deref() == Some("table-cell-input-1-1-1")),
    "1st Ctrl+A inside a non-empty cell must stay in cell to select cell text"
  );

  // 2nd Ctrl+A: promote from full-cell text selection to whole-table selection.
  app.press_key("ctrl+a").unwrap();
  app.settle();
  assert!(
    !app
      .screen()
      .layout_nodes()
      .iter()
      .any(|n| n.test_id.as_deref() == Some("table-cell-input-1-1-1")),
    "2nd Ctrl+A must exit single cell and promote to whole-table selection"
  );
  assert!(
    app.screen().texts().contains(&"表前正文段落"),
    "2nd Ctrl+A should only select table, not wipe document"
  );

  // 3rd Ctrl+A: promote from whole-table selection to full document selection.
  app.press_key("ctrl+a").unwrap();
  app.settle();
  app.press_key("backspace").unwrap();
  app.settle();
  let after_texts = app.screen().texts();
  assert!(
    !after_texts.contains(&"表前正文段落") && !after_texts.contains(&"表后正文段落"),
    "3rd Ctrl+A must select the entire document (including prose before & after table), remaining texts: {after_texts:?}"
  );
  assert!(
    !app
      .screen()
      .layout_nodes()
      .iter()
      .any(|n| n.test_id.as_deref() == Some("node-view-table")),
    "deleting full-document selection after 3x Ctrl+A must also remove the table"
  );
}

#[test]
fn regression_wide_page_table_keeps_narrow_first_column_compact_without_dead_whitespace() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1600.0), px(900.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();

  // Switch page width to full width so the table renders on a wide (~1200px+) canvas.
  app.press("id:ed-more").unwrap();
  app.wait_for("id:page-menu-full-width").unwrap();
  app.press("id:page-menu-full-width").unwrap();
  app.settle();

  let md = concat!(
    "| 项目 | 内容 |\n",
    "| --- | --- |\n",
    "| 站点 | ReadyIDC |\n",
    "| 管理 IP / BMC IP | `10.1.10.25` (OS 管理口) / `10.1.40.25` (BMC) |\n",
    "| 标配存储基线 | 2 × 960 GB 系统盘 (`SAMSUNG MZQL2960HCJR-00A07`) + 8 × 3.84 TB 数据盘 (`SAMSUNG MZQL23T8HCLS-00A07`) |\n",
    "| 故障硬件（待 RMA） | **Samsung PM9A3 3.84TB U.2 NVMe SSD**，型号 `SAMSUNG MZQL23T8HCLS-00A07`，原序列号 `S64HNT0Y611507` |\n\n",
    "| 时间 (UTC+7) | 事件 / 阶段 | 证据来源与说明 |\n",
    "| --- | --- | --- |\n",
    "| `2026-12-25 23:56` ~ `12-26 00:12` | 整机 AC 断电与 Power Cycle | `boot -10` 内核日志记录 `nvme nvme2: controller is down; will reset: CSTS=0x3, PCI_STATUS=0x10`，`udisksd` 捕获原 SN `S64HNT0Y611507`，随后 `Device not ready; aborting reset` |\n"
  );
  let mut paste = nsh_core::PasteEvent::default();
  paste.text = md.to_owned();
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app.wait_for("id:table-cell-0-0-0").unwrap();
  app.wait_for("id:table-cell-1-0-2").unwrap();
  app.settle();

  let cell_width = |tid: &str| {
    app
      .screen()
      .layout_nodes()
      .into_iter()
      .find(|n| n.test_id.as_deref() == Some(tid))
      .unwrap_or_else(|| panic!("missing {tid}"))
      .bounds
      .size
      .width
      .0
  };

  let kv_col0 = cell_width("table-cell-0-0-0");
  let kv_col1 = cell_width("table-cell-0-0-1");
  let kv_total = kv_col0 + kv_col1;
  assert!(
    kv_total >= 1000.0,
    "expected wide full-width KV table >=1000px, got {kv_total}"
  );
  assert!(
    kv_col0 <= 215.0 && kv_col0 / kv_total < 0.20,
    "wide-page 2-col KV key column must stay capped near its max-content width (<=215px, <20%), got col0={kv_col0}, col1={kv_col1}"
  );

  let tl_col0 = cell_width("table-cell-1-0-0");
  let tl_col1 = cell_width("table-cell-1-0-1");
  let tl_col2 = cell_width("table-cell-1-0-2");
  let tl_total = tl_col0 + tl_col1 + tl_col2;
  assert!(
    tl_col0 <= 285.0 && tl_col1 <= 265.0 && tl_col2 / tl_total >= 0.56,
    "wide-page 3-col timeline table must keep narrow timestamp/event columns compact and give >=56% to long description, got [{tl_col0}, {tl_col1}, {tl_col2}]"
  );
}

/// Issues #219, #221 and #226: with the caret in a cell, formatting, alignment and
/// undo act on the table, not on the page behind it or on the input's own history.
#[test]
fn regression_table_cell_formatting_alignment_and_undo_act_on_the_table() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1500.0), px(900.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  let has = |app: &mut Headless, id: &str| {
    app
      .screen()
      .layout_nodes()
      .iter()
      .any(|n| n.test_id.as_deref() == Some(id))
  };

  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:sidebar-root-drop-zone").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("id:page-title-input").unwrap();
  app.type_text("id:page-title-input", "单元格操作").unwrap();
  app.press_key("enter").unwrap();
  app.settle();
  let mut paste = nsh_core::PasteEvent::default();
  paste.text = "| a | b |\n| --- | --- |\n| ~~gone~~ | 2 |".to_owned();
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app.wait_for("id:table-cell-0-1-1").unwrap();
  app.settle();
  assert!(!has(&mut app, "ed-table-align-left"));

  // Enter in the last row adds one, from any column; undo takes it back and keeps
  // a cell focused.
  app.press("id:table-cell-0-1-0").unwrap();
  app.wait_for("id:table-cell-input-0-1-0").unwrap();
  app.press_key("enter").unwrap();
  app.wait_for("id:table-cell-input-0-2-0").unwrap();
  app.press_key("ctrl+z").unwrap();
  app.settle();
  assert!(!has(&mut app, "table-cell-0-2-1"), "undo removes the row");
  assert!(
    has(&mut app, "table-cell-input-0-1-0"),
    "focus moves to the last remaining row"
  );
  app.press_key("ctrl+y").unwrap();
  app.wait_for("id:table-cell-0-2-1").unwrap();
  app.press_key("ctrl+z").unwrap();
  app.settle();

  // Alignment buttons stand in for the block types while a cell is active.
  assert!(has(&mut app, "ed-table-align-left") && !has(&mut app, "ed-h1"));
  app.press("id:ed-table-align-right").unwrap();
  app.settle();
  assert!(
    has(&mut app, "table-cell-input-0-1-0"),
    "the cell stays active"
  );

  // Strike off by button, back on by shortcut.
  app.press("id:table-cell-0-1-0").unwrap();
  app.wait_for("id:table-cell-input-0-1-0").unwrap();
  app.press_key("ctrl+a").unwrap();
  app.settle();
  // The cell text is selected here; one more Ctrl+A takes the whole table.
  let table = |app: &mut Headless| {
    app.press_key("ctrl+a").unwrap();
    app.settle();
    app.press_key("ctrl+c").unwrap();
    app.settle();
    let copied = app.screen().clipboard().expect("table copied").to_owned();
    app.press("id:table-cell-0-1-0").unwrap();
    app.wait_for("id:table-cell-input-0-1-0").unwrap();
    app.press_key("ctrl+a").unwrap();
    app.settle();
    copied
  };
  app.press("id:ed-strike").unwrap();
  app.settle();
  let off = table(&mut app);
  assert!(off.contains("gone") && !off.contains("~~"), "{off}");
  assert!(off.contains("---:") || off.contains("--:"), "{off}");
  app.press_key("ctrl+shift+s").unwrap();
  app.settle();
  let on = table(&mut app);
  assert!(on.contains("~~gone~~"), "{on}");
}

/// The cell's input proxy is one pixel wide, so the platform's own Home / End move by
/// one character: the cell has to move by logical line itself.
#[test]
fn regression_table_cell_home_end_reach_the_logical_line_edges() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  let mut paste = nsh_core::PasteEvent::default();
  paste.text = "| a | b |\n| --- | --- |\n| abcdefgh | one<br>two<br>three |".into();
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app.wait_for("id:table-cell-0-1-1").unwrap();
  app.settle();

  // Clicks the middle of the cell (its second line, where it has three), presses
  // `keys`, types `#`, and gives the table row that makes; undo then restores it.
  let mut row_after = |col: usize, keys: &[&str]| {
    let cell = format!("id:table-cell-0-1-{col}");
    let input = format!("id:table-cell-input-0-1-{col}");
    // Leaving the cell first keeps this from counting as a double tap.
    app.press("id:table-cell-0-0-0").unwrap();
    app.settle();
    app.press(&cell).unwrap();
    app.wait_for(&input).unwrap();
    for key in keys {
      app.press_key(key).unwrap();
      app.settle();
    }
    app.type_text(&input, "#").unwrap();
    app.settle();
    for key in ["ctrl+a", "ctrl+a", "ctrl+c"] {
      app.press_key(key).unwrap();
      app.settle();
    }
    let copied = app
      .screen()
      .clipboard()
      .expect("table copied")
      .trim()
      .to_owned();
    app.press(&cell).unwrap();
    app.wait_for(&input).unwrap();
    app.press_key("ctrl+z").unwrap();
    app.settle();
    copied.lines().last().unwrap().to_owned()
  };

  let first = |text: &str| format!("| {text} | one<br>two<br>three |");
  let second = |text: &str| format!("| abcdefgh | {text} |");
  for (keys, want) in [
    (&["home"][..], "#abcdefgh"),
    (&["home", "end"], "abcdefgh#"),
    (&["home", "shift+end"], "#"),
    (&["end", "shift+home"], "#"),
    // The end that moved last is the one that keeps moving.
    (&["end", "shift+home", "shift+right"], "a#"),
    (
      &[
        "end",
        "shift+home",
        "shift+right",
        "shift+right",
        "shift+left",
      ],
      "a#",
    ),
    (&["end", "shift+home", "shift+end"], "abcdefgh#"),
    (&["end", "shift+home", "end"], "abcdefgh#"),
  ] {
    assert_eq!(row_after(0, keys), first(want), "{keys:?}");
  }
  for (keys, want) in [
    (&["end", "home"][..], "one<br>#two<br>three"),
    (&["end", "shift+home"], "one<br>#<br>three"),
    (
      &["end", "shift+home", "shift+left", "shift+home"],
      "#<br>three",
    ),
    (
      &["end", "shift+home", "shift+left", "home", "end"],
      "one#<br>two<br>three",
    ),
  ] {
    assert_eq!(row_after(1, keys), second(want), "{keys:?}");
  }
}
