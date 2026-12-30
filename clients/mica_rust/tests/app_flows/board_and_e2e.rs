use nsh_core::geometry::{px, size};
use nsh_engine::EngineConfig;
use nsh_testing::{DragOptions, Headless, windowed_root};

#[test]
fn fullstack_rust_end_to_end_workspace_editor_and_board_flows() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  // 1. Initial warm-gray workspace shell & starter document (including Rust code block!) render cleanly
  app.wait_for("Mica 本地工作区").unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();

  // 2. Right Outline Sidebar toggle sits in the 34px top bar right side (mirroring left sidebar toggle),
  //    and standalone workspace whiteboard buttons are removed (whiteboards live inside pages).
  {
    let nodes = app.screen().layout_nodes();
    let left_toggle = nodes
      .iter()
      .find(|n| n.test_id.as_deref() == Some("toggle-sidebar-btn"))
      .expect("toggle-sidebar-btn missing");
    let right_toggle = nodes
      .iter()
      .find(|n| n.test_id.as_deref() == Some("toggle-right-panel-btn"))
      .expect("toggle-right-panel-btn missing");
    assert!(
      right_toggle.bounds.origin.y.0 + right_toggle.bounds.size.height.0 <= 36.0,
      "toggle-right-panel-btn must live in the 34px top bar (got {:?})",
      right_toggle.bounds
    );
    assert!(
      right_toggle.bounds.origin.x.0 > left_toggle.bounds.origin.x.0 + 400.0,
      "toggle-right-panel-btn must align on the right side of the top bar (left={:?}, right={:?})",
      left_toggle.bounds,
      right_toggle.bounds
    );
    assert!(
      nodes
        .iter()
        .all(|n| n.test_id.as_deref() != Some("ed-open-board")
          && n.test_id.as_deref() != Some("open-workspace-board-btn")),
      "standalone workspace whiteboard buttons must not be mounted"
    );
  }
  app.press("id:toggle-right-panel-btn").unwrap();
  app.wait_for("页面大纲").unwrap();
  app.wait_for("核心能力").unwrap();
  app.wait_for("初始版本").unwrap();
  app.wait_for("反向链接").unwrap();
  app.press("id:right-sidebar-close").unwrap();

  // 3. Bottom Account Menu opens stacked-card popover (with Desktop bounded quick-switch + `管理服务器…`) and closes cleanly
  app.press("id:account-menu-btn").unwrap();
  app.wait_for("这台设备").unwrap();
  app.wait_for("id:account-quick-switch-card").unwrap();
  app.wait_for("id:account-quick-switch-scroll").unwrap();
  app.wait_for("id:account-quick-local-btn").unwrap();
  app.wait_for("管理服务器…").unwrap();
  app.press("id:account-menu-backdrop").unwrap();

  // 4. 320px Workspace Switcher popover opens with collapsed import toggle; expanding reveals compact format tags
  app.press("id:workspace-switcher-btn").unwrap();
  app.wait_for("新建工作区").unwrap();
  app.wait_for("导入工作区").unwrap();
  assert!(
    !app.screen().matches("id:ws-import-zip").unwrap(),
    "workspace import options should be collapsed by default"
  );
  app.press("id:ws-import-toggle").unwrap();
  app.wait_for("从 ZIP 导入").unwrap();
  app.wait_for("Mica / Markdown").unwrap();
  app.wait_for("从 Notion 导入").unwrap();
  app.wait_for("Markdown & CSV").unwrap();
  assert!(
    !app
      .screen()
      .texts()
      .iter()
      .any(|t| t.contains("从 ZIP 导入(") || t.contains("从 Notion 导入(")),
    "workspace import items must not use cramped parenthesized labels: {:?}",
    app.screen().texts()
  );
  app.press("id:workspace-menu-close").unwrap();

  // 5. Create a new folder and a new page via sidebar icons (names must NOT carry numeric suffixes)
  app.press("id:new-folder-btn").unwrap();
  app.wait_for("新文件夹").unwrap();
  assert!(
    !app
      .screen()
      .texts()
      .iter()
      .any(|t| t.starts_with("文件夹 ") || t.starts_with("新文件夹 ")),
    "new folder name must not include a numeric suffix: {:?}",
    app.screen().texts()
  );
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  assert!(
    !app
      .screen()
      .texts()
      .iter()
      .any(|t| t.starts_with("新页面 ")),
    "new page name must not include a numeric suffix: {:?}",
    app.screen().texts()
  );

  // 6. Rename active page via borderless large title (new page starts with empty input + gray placeholder)
  app
    .type_text("id:page-title-input", "纯Rust架构设计")
    .unwrap();
  app.wait_for("纯Rust架构设计").unwrap();
  assert!(
    !app.shows("新页面纯Rust架构设计"),
    "typing into a new page title must not prepend literal 新页面"
  );

  // 7. Toolbar formatting, Favorites pinned section, Slash menu (Code Block & Table & Divider) + Undo
  app.press("id:ed-star").unwrap();
  app.wait_for("收藏").unwrap();
  app.press("id:ed-h1").unwrap();
  app.press("id:ed-divider").unwrap();
  app.press("id:ed-undo").unwrap();

  // 8. Open caret-anchored 22-item slash menu and insert an original borderless code block + table
  app.press("id:ed-slash-open").unwrap();
  app.wait_for("id:slash-code").unwrap();
  app.press("id:slash-code").unwrap();
  app.wait_for("id:code-block-editor").unwrap();
  app.press("id:ed-table-quick").unwrap();

  // 9. Embedded Whiteboard modal (inserted via `/whiteboard`, Feishu 1:1 50px topbar, 10-tool vertical dock, contextual inspector)
  app.press("id:ed-slash-open").unwrap();
  app.wait_for("id:slash-whiteboard").unwrap();
  app.press("id:slash-whiteboard").unwrap();
  app.wait_for("id:board-preview-open-btn").unwrap();
  app.press("id:board-preview-open-btn").unwrap();
  app.wait_for("Auto Layout").unwrap();
  app.press("id:board-add-sticky").unwrap();
  app.press("id:board-add-node").unwrap();
  app.press("id:board-add-child").unwrap();
  app.press("id:board-add-sibling").unwrap();
  app.press("id:board-layout").unwrap();
  app.press("id:board-edit-label").unwrap();
  app.wait_for("id:board-node-text-input").unwrap();
  assert!(
    !app
      .screen()
      .layout_nodes()
      .iter()
      .any(|n| n.test_id.as_deref() == Some("board-edit-done")),
    "inline node editing must sit directly inside the shape without a detached '完成' button"
  );
  app
    .type_text("id:board-node-text-input", "核心节点")
    .unwrap();
  app.press_key("enter").unwrap();
  app
    .wait_for_gone(
      "id:board-inline-edit-bar",
      std::time::Duration::from_millis(800),
    )
    .unwrap();
  app.press("id:board-export-svg").unwrap();
  app.press("id:board-undo").unwrap();
  app.press("id:board-done-btn").unwrap();
  app
    .wait_for_gone(
      "id:embedded-board-modal",
      std::time::Duration::from_millis(800),
    )
    .unwrap();

  // 10. Floating Search Modal opens over workspace, finds hit, and opens document
  app.press("id:open-search-btn").unwrap();
  app
    .wait_for("输入关键词实时检索当前工作区全部文档")
    .unwrap();
  app.type_text("id:search-query-input", "纯Rust").unwrap();
  app.wait_for("找到 1 条与 \"纯Rust\" 相关的结果").unwrap();
  app.press("id:search-hit-0").unwrap();
  app.wait_for("纯Rust架构设计").unwrap();

  // 11. 1120×840 Two-column Settings Modal: Appearance, Cloud Account, Data Export, Shortcuts
  app.press("id:open-settings-btn").unwrap();
  app.wait_for("外观").unwrap();
  app.press("id:settings-toggle-theme").unwrap();
  app.wait_for("当前：深色模式").unwrap();
  app.press("id:settings-toggle-locale").unwrap();
  app.wait_for("Language: English").unwrap();
  app.press("id:settings-toggle-locale").unwrap();
  app.wait_for("语言：简体中文").unwrap();
  app.press("id:settings-tab-account").unwrap();
  app.wait_for("登录 Mica 云端账号").unwrap();
  app.press("id:settings-tab-data").unwrap();
  app.press("id:settings-export-md").unwrap();
  app.press("id:settings-export-html").unwrap();
  app.press("id:settings-save-snapshot").unwrap();
  app.wait_for("版本快照已保存（共 2 个）").unwrap();
  app.press("id:settings-tab-about").unwrap();
  app.wait_for("常用快捷键").unwrap();
  app.press("id:settings-close-btn").unwrap();

  // 12. Trash active page via `⋯` page menu (header trash icon intentionally removed) and restore from Settings -> 回收站
  app
    .wait_for_gone("id:trash-page-btn", std::time::Duration::from_millis(200))
    .unwrap();
  app.press("id:ed-more").unwrap();
  app.wait_for("id:page-menu-trash").unwrap();
  app.press("id:page-menu-trash").unwrap();
  app.press("id:open-settings-btn").unwrap();
  app.press("id:settings-tab-trash").unwrap();
  app.wait_for("id:trash-restore-btn").unwrap();
  app.press("id:trash-restore-btn").unwrap();
  app.wait_for("回收站是空的").unwrap();
  app.press("id:settings-close-btn").unwrap();
}

#[test]
fn flutter_parity_app_menu_world_switcher_graph_version_diff_and_width_grips() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  // 1. Top-left M-logo Application Menu (`文件` / `视图` / `历史` / `帮助`)
  app.press("id:app-menu-btn").unwrap();
  app.wait_for("文件").unwrap();
  app.wait_for("视图").unwrap();
  app.wait_for("帮助").unwrap();
  app.press_key("escape").unwrap();

  // 2. Bottom Account Menu -> `管理服务器…` -> Centered 440px Environment Switcher Modal
  app.press("id:account-menu-btn").unwrap();
  app.wait_for("id:account-switch-world-btn").unwrap();
  app.press("id:account-switch-world-btn").unwrap();
  app.wait_for("id:world-switcher-modal").unwrap();
  app.wait_for("id:world-env-list").unwrap();
  app.wait_for("切换服务器与本地库").unwrap();
  app.wait_for("id:world-enter-local-btn").unwrap();
  app.wait_for("id:world-server-enter-0").unwrap();
  let t0 = std::time::Instant::now();
  app.press("id:world-server-enter-0").unwrap();
  app.wait_for("id:world-auth-form").unwrap();
  app.wait_for("id:world-server-card").unwrap();
  app.wait_for("id:world-auth-mode-register").unwrap();
  assert!(
    t0.elapsed() < std::time::Duration::from_millis(1500),
    "entering server auth view must not block the UI thread on HTTP health probe (took {:?})",
    t0.elapsed()
  );
  // Switch between Login and Register via bottom text links (no stacked segmented tabs)
  app.press("id:world-auth-mode-register").unwrap();
  app.wait_for("id:world-auth-display-name").unwrap();
  app.press("id:world-auth-mode-login").unwrap();
  // Return to flat environment list and re-enter local vault
  app.press("id:world-auth-back-btn").unwrap();
  app.wait_for("id:world-env-list").unwrap();
  app.press("id:world-enter-local-btn").unwrap();

  // 3. Sidebar top row -> Knowledge Graph (900×640) & Workspace Settings (440px)
  app.press("id:open-graph-btn").unwrap();
  app.wait_for("关系图").unwrap();
  app.press_key("escape").unwrap();

  app.press("id:open-ws-settings-btn").unwrap();
  app.wait_for("工作区设置").unwrap();
  app.press_key("escape").unwrap();

  // 4. Right sidebar -> 980×640 Version History Diff modal
  app.press("id:toggle-right-panel-btn").unwrap();
  app.wait_for("id:open-version-history-btn").unwrap();
  app.press("id:open-version-history-btn").unwrap();
  app.wait_for("版本历史").unwrap();
  app.press_key("escape").unwrap();
  app.press("id:right-sidebar-close").unwrap();

  // 5. Editor body drag-to-resize width grips have been removed (page width is configured in Settings).
  assert!(
    app.screen().layout_nodes().iter().all(|n| {
      n.test_id.as_deref() != Some("page-width-grip-left")
        && n.test_id.as_deref() != Some("page-width-grip-right")
    }),
    "page-width drag grips must not be mounted on the editor canvas"
  );

  // 6. 1120×840 Settings Dialog with all 8 tabs including Recycle Bin & Live Appearance Preview
  app.press("id:open-settings-btn").unwrap();
  app.wait_for("id:settings-appearance-preview").unwrap();
  app.press("id:settings-tab-trash").unwrap();
  app.wait_for("回收站").unwrap();
  app.press("id:settings-close-btn").unwrap();
}

#[test]
fn regression_capability_gaps_closed() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  // 1. Starter page's unfocused Rust code block renders syntax-highlighted preview cleanly (CAP-06-10).
  app.wait_for("欢迎使用 Mica").unwrap();
  app.wait_for("id:node-view-code-block").unwrap();
  app
    .wait_for("fn main() {\n    println!(\"Hello from Mica Pure Rust!\");\n}")
    .unwrap();

  // 2. Focus code block -> `⋯` menu -> `编辑标题` -> inline bottom title input -> persists `code-block-caption` (CAP-06-06).
  app.press("id:code-block-editor").unwrap();
  app.wait_for("id:code-more-btn").unwrap();
  app.press("id:code-more-btn").unwrap();
  app.wait_for("id:code-menu-title").unwrap();
  app.press("id:code-menu-title").unwrap();
  app.wait_for("id:code-title-input").unwrap();
  app
    .type_text("id:code-title-input", "main.rs 示例")
    .unwrap();
  app.press("保存").unwrap();
  app.wait_for("id:code-block-caption").unwrap();
  app.wait_for("main.rs 示例").unwrap();

  // 3. Table cell focus, Tab navigation to next cell, and Escape back to document (CAP-05-06, CAP-05-07).
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  let mut tbl_paste = nsh_core::PasteEvent::default();
  tbl_paste.text = "| 字段 | 数值 |\n| --- | --- |\n| GPU | 8x B300 |\n| IB | 800G |".into();
  app.paste("id:mica-editor-ime-sink", &tbl_paste).unwrap();
  app.wait_for("id:node-view-table").unwrap();
  app.wait_for("8x B300").unwrap();
  app.press("id:table-cell-0-0-0").unwrap();
  app.wait_for("id:table-cell-input-0-0-0").unwrap();
  app.press_key("tab").unwrap();
  app.wait_for("id:table-cell-input-0-0-1").unwrap();
  app.press_key("escape").unwrap();
  app
    .wait_for_gone(
      "id:table-cell-input-0-0-1",
      std::time::Duration::from_millis(600),
    )
    .unwrap();
}

#[test]
fn regression_board_inspector_never_collapses_empty_after_edit_and_drag() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:ed-slash-open").unwrap();
  app.wait_for("id:slash-whiteboard").unwrap();
  app.press("id:slash-whiteboard").unwrap();
  app.wait_for("id:board-preview-open-btn").unwrap();
  app.press("id:board-preview-open-btn").unwrap();
  app.wait_for("Auto Layout").unwrap();

  // Add a mind_root node via dock button (selects it immediately)
  app.press("id:board-add-node").unwrap();
  app.wait_for("id:board-inspector-card").unwrap();
  let card = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|n| n.test_id.as_deref() == Some("board-inspector-card"))
    .expect("node inspector card must be mounted")
    .bounds;
  assert!(
    card.size.width.0 >= 400.0 && card.size.height.0 >= 32.0,
    "node inspector card must never collapse empty (got {:?})",
    card.size
  );

  // Enter & exit inline edit: inspector must hide during edit and return intact afterwards
  app.press("id:board-edit-label").unwrap();
  app.wait_for("id:board-node-text-input").unwrap();
  app.press_key("escape").unwrap();
  app.wait_for("id:board-node-dashed").unwrap();

  // Drag on canvas and verify inspector remains valid (or cleanly absent if deselected)
  app
    .drag(
      "id:board-canvas",
      nsh_core::geometry::point(px(120.0), px(60.0)),
      DragOptions::default(),
    )
    .unwrap();
  if let Some(after) = app
    .screen()
    .layout_nodes()
    .into_iter()
    .find(|n| n.test_id.as_deref() == Some("board-inspector-card"))
  {
    assert!(
      after.bounds.size.width.0 >= 300.0 && after.bounds.size.height.0 >= 32.0,
      "contextual inspector card must never render as an empty collapsed pill (got {:?})",
      after.bounds.size
    );
  }
}

#[test]
fn regression_cloud_search_finds_unopened_and_cross_workspace_pages_and_opens_target() {
  use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
      Arc,
      atomic::{AtomicBool, Ordering},
    },
    time::Duration,
  };
  use uuid::Uuid;

  let ws_ai = Uuid::new_v4();
  let ws_linux = Uuid::new_v4();
  let v_ai_home = Uuid::new_v4();
  let d_ai_home = Uuid::new_v4();
  let v_ai_unopened = Uuid::new_v4();
  let d_ai_unopened = Uuid::new_v4();
  let v_linux_kea = Uuid::new_v4();
  let d_linux_kea = Uuid::new_v4();
  let user_id = Uuid::new_v4();

  let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock cloud server");
  listener.set_nonblocking(true).unwrap();
  let addr = listener.local_addr().unwrap();
  let stop = Arc::new(AtomicBool::new(false));
  let ws_search_called = Arc::new(AtomicBool::new(false));
  let search_called = Arc::new(AtomicBool::new(false));
  let stop_bg = stop.clone();
  let ws_search_called_bg = ws_search_called.clone();
  let search_called_bg = search_called.clone();

  let now = "2026-12-10T00:00:00Z";
  let server = std::thread::spawn(move || {
    while !stop_bg.load(Ordering::Relaxed) {
      match listener.accept() {
        Ok((mut stream, _)) => {
          let _ = stream.set_nonblocking(false);
          let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
          let mut buf = [0u8; 4096];
          let n = stream.read(&mut buf).unwrap_or(0);
          let req = String::from_utf8_lossy(&buf[..n]);
          let first_line = req.lines().next().unwrap_or("");
          let mut parts = first_line.split_whitespace();
          let method = parts.next().unwrap_or("");
          let path = parts.next().unwrap_or("");

          let (status, body) = if method == "POST" && path == "/api/auth/login" {
            (
              "200 OK",
              serde_json::json!({
                "access_token": "tok-access-1",
                "token_type": "Bearer",
                "expires_at": now,
                "refresh_token": "tok-refresh-1",
                "user": { "id": user_id, "email": "demo@mica.dev", "display_name": "Demo", "created_at": now }
              })
              .to_string(),
            )
          } else if method == "GET" && path == "/api/auth/me" {
            (
              "200 OK",
              serde_json::json!({
                "id": user_id, "email": "demo@mica.dev", "display_name": "Demo", "created_at": now
              })
              .to_string(),
            )
          } else if method == "GET" && path == "/api/workspaces" {
            (
              "200 OK",
              serde_json::json!({
                "workspaces": [
                  { "id": ws_ai, "name": "ai", "owner_id": user_id, "role": "owner", "created_at": now, "updated_at": now, "page_count": 2 },
                  { "id": ws_linux, "name": "linux", "owner_id": user_id, "role": "owner", "created_at": now, "updated_at": now, "page_count": 1 }
                ]
              })
              .to_string(),
            )
          } else if method == "GET" && path == format!("/api/workspaces/{ws_ai}/views") {
            (
              "200 OK",
              serde_json::json!({
                "views": [
                  {
                    "id": v_ai_home, "workspace_id": ws_ai, "parent_view_id": null,
                    "object_id": d_ai_home, "object_type": "document", "name": "AI 首页",
                    "position": "0000000010", "is_deleted": false,
                    "created_by": user_id, "created_at": now, "updated_at": now
                  },
                  {
                    "id": v_ai_unopened, "workspace_id": ws_ai, "parent_view_id": null,
                    "object_id": d_ai_unopened, "object_type": "document", "name": "集群笔记",
                    "position": "0000000020", "is_deleted": false,
                    "created_by": user_id, "created_at": now, "updated_at": now
                  }
                ]
              })
              .to_string(),
            )
          } else if method == "GET" && path == format!("/api/workspaces/{ws_linux}/views") {
            (
              "200 OK",
              serde_json::json!({
                "views": [
                  {
                    "id": v_linux_kea, "workspace_id": ws_linux, "parent_view_id": null,
                    "object_id": d_linux_kea, "object_type": "document", "name": "Kea DHCP 服务",
                    "position": "0000000010", "is_deleted": false,
                    "created_by": user_id, "created_at": now, "updated_at": now
                  }
                ]
              })
              .to_string(),
            )
          } else if method == "GET" && path.ends_with("/trash") {
            ("200 OK", r#"{"views":[]}"#.to_string())
          } else if method == "GET"
            && path == format!("/api/workspaces/{ws_ai}/documents/{d_ai_home}/markdown")
          {
            (
              "200 OK",
              serde_json::json!({ "markdown": "当前只打开了 AI 首页。" }).to_string(),
            )
          } else if method == "GET"
            && path == format!("/api/workspaces/{ws_linux}/documents/{d_linux_kea}/markdown")
          {
            (
              "200 OK",
              serde_json::json!({ "markdown": "Kea DHCP4 配置与高可用指南" }).to_string(),
            )
          } else if method == "GET" && path.starts_with(&format!("/api/workspaces/{ws_ai}/search?"))
          {
            ws_search_called_bg.store(true, Ordering::Relaxed);
            (
              "200 OK",
              serde_json::json!({
                "results": [
                  {
                    "view_id": v_ai_unopened,
                    "object_id": d_ai_unopened,
                    "workspace_id": ws_ai,
                    "name": "集群笔记",
                    "snippet": "内网采用 kea 动态分配 IP 地址",
                    "title_match": false,
                    "parent_view_id": null,
                    "is_folder": false
                  }
                ]
              })
              .to_string(),
            )
          } else if method == "GET" && path.starts_with("/api/search?") {
            search_called_bg.store(true, Ordering::Relaxed);
            assert!(
              path.contains(&format!("prefer_workspace={ws_ai}")),
              "cloud search should prefer active workspace, got {path}"
            );
            (
              "200 OK",
              serde_json::json!({
                "results": [
                  {
                    "view_id": v_linux_kea,
                    "object_id": d_linux_kea,
                    "workspace_id": ws_linux,
                    "name": "Kea DHCP 服务",
                    "snippet": "Kea DHCP4 配置与高可用指南",
                    "title_match": true,
                    "parent_view_id": null,
                    "is_folder": false
                  },
                  {
                    "view_id": v_ai_unopened,
                    "object_id": d_ai_unopened,
                    "workspace_id": ws_ai,
                    "name": "集群笔记",
                    "snippet": "内网采用 kea 动态分配 IP 地址",
                    "title_match": false,
                    "parent_view_id": null,
                    "is_folder": false
                  }
                ]
              })
              .to_string(),
            )
          } else {
            ("404 Not Found", "{}".to_string())
          };

          let resp = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
          );
          let _ = stream.write_all(resp.as_bytes());
        }
        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
          std::thread::sleep(Duration::from_millis(5));
        }
        Err(_) => break,
      }
    }
  });

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();

  // Sign in to the mock cloud server (only `AI 首页` is loaded in `docs_store`;
  // `集群笔记` and `linux / Kea DHCP 服务` are never opened locally before searching).
  app.press("id:open-settings-btn").unwrap();
  app.press("id:settings-tab-account").unwrap();
  app.wait_for("id:settings-server-url").unwrap();
  app.type_text("id:settings-server-url", "").unwrap();
  app.press_key("ctrl+a").unwrap();
  app.press_key("backspace").unwrap();
  app
    .type_text("id:settings-server-url", &format!("http://{addr}"))
    .unwrap();
  app
    .type_text("id:settings-email-input", "demo@mica.dev")
    .unwrap();
  app
    .type_text("id:settings-password-input", "secret123")
    .unwrap();
  app.press("id:settings-login-btn").unwrap();
  app
    .wait_for_within("AI 首页", Duration::from_secs(10))
    .unwrap();
  app.press("id:settings-close-btn").unwrap();

  // Open search and type "kea" — by default it must search ONLY the active
  // workspace (`GET /api/workspaces/{ws_ai}/search`), displaying the unopened
  // page (`ai / 集群笔记`) without leaking hits from `linux`.
  app.press("id:open-search-btn").unwrap();
  app.wait_for("id:search-query-input").unwrap();
  app.wait_for("id:search-scope-global-toggle").unwrap();
  app.type_text("id:search-query-input", "kea").unwrap();
  app
    .wait_for_within("id:search-hit-0", Duration::from_secs(5))
    .unwrap();
  app
    .wait_for_within("找到 1 条与 \"kea\" 相关的结果", Duration::from_secs(5))
    .unwrap();
  assert!(
    ws_search_called.load(Ordering::Relaxed),
    "default search must query GET /api/workspaces/{{id}}/search"
  );
  assert!(
    !search_called.load(Ordering::Relaxed),
    "default current-workspace search must not query global GET /api/search"
  );
  assert!(
    !app.shows("Kea DHCP 服务"),
    "default current-workspace search must not include hits from other workspaces"
  );

  // Toggling `全局搜索` on must immediately query `GET /api/search` and surface
  // the cross-workspace page (`linux / Kea DHCP 服务`).
  app.press("id:search-scope-global-toggle").unwrap();
  app
    .wait_for_within("Kea DHCP 服务", Duration::from_secs(5))
    .unwrap();
  app.wait_for("集群笔记").unwrap();
  assert!(
    search_called.load(Ordering::Relaxed),
    "global search toggle must query GET /api/search"
  );

  // Clicking the cross-workspace hit must close the modal, switch to `linux`, and open `Kea DHCP 服务`.
  app.press("id:search-hit-0").unwrap();
  app
    .wait_for_gone("id:search-panel", Duration::from_secs(3))
    .unwrap();
  app
    .wait_for_within("Kea DHCP 服务", Duration::from_secs(10))
    .unwrap();
  app.wait_for("linux").unwrap();
  stop.store(true, Ordering::Relaxed);
  let _ = server.join();
}

#[test]
fn regression_search_modal_discards_stale_out_of_order_remote_results() {
  use mica_client::PageTreeModel;
  use mica_rust::search_view::{RichSearchHit, SearchViewProps, search_modal_view_with_props};
  use nsh_core::{element::Scope, prelude::*};
  use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Duration};
  use uuid::Uuid;

  type PendingCallback = Rc<dyn Fn(Result<Vec<RichSearchHit>, String>)>;

  struct TestSearchHost;
  impl Component for TestSearchHost {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<Self::Event>) -> impl IntoElement {
      let dark_mode = signal(false);
      let tree = Rc::new(RefCell::new(PageTreeModel::new(Vec::new())));
      let docs = Rc::new(RefCell::new(HashMap::new()));
      let pending: Rc<RefCell<Vec<(String, PendingCallback)>>> = Rc::new(RefCell::new(Vec::new()));
      let slot = pending.clone();
      let remote: mica_rust::search_view::RemoteSearchFn = Rc::new(move |q, _all_ws, cb| {
        slot.borrow_mut().push((q, cb));
      });
      let deliver_slot = pending;
      view()
        .w_full()
        .h_full()
        .child(search_modal_view_with_props(Rc::new(SearchViewProps {
          tree,
          docs,
          dark_mode,
          current_workspace_id: None,
          current_workspace_name: Some("ai".into()),
          workspaces: Vec::new(),
          allow_global_scope: false,
          recents: Vec::new(),
          initial_query: Some("old".into()),
          on_open_doc: Rc::new(|_, _| {}),
          on_open_doc_new_tab: None,
          on_open_doc_in_workspace: None,
          on_reveal_folder: None,
          on_reveal_folder_in_workspace: None,
          on_switch_workspace: None,
          supplemental_local_search: None,
          async_local_search: None,
          remote_search: Some(remote),
          on_close: Rc::new(|| {}),
        })))
        .child(
          nsh_base::button()
            .test_id("deliver-out-of-order")
            .absolute()
            .top(px(8.0))
            .left(px(8.0))
            .z_index(100)
            .on_press(move || {
              let items = deliver_slot.borrow().clone();
              // Deliver newest query ("oldkea") FIRST, then stale query ("old") SECOND.
              for (q, cb) in items.iter().rev() {
                let vid = Uuid::new_v4();
                cb(Ok(vec![RichSearchHit {
                  view_id: vid,
                  document_id: vid,
                  workspace_id: None,
                  title: format!("Result-{q}"),
                  is_folder: false,
                  title_match: true,
                  snippet: String::new(),
                  ancestor_path: vec!["ai".into()],
                }]));
              }
            })
            .child(text("deliver")),
        )
    }
  }

  let mut config = EngineConfig::new(windowed_root::<TestSearchHost>());
  config.viewport = size(px(900.0), px(640.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:search-query-input").unwrap();
  // Let initial "old" remote search enqueue, then type "kea" (making query "oldkea") and wait past debounce.
  std::thread::sleep(Duration::from_millis(50));
  app.settle();
  app.type_text("id:search-query-input", "kea").unwrap();
  std::thread::sleep(Duration::from_millis(220));
  app.settle();
  app.press("id:deliver-out-of-order").unwrap();
  app.wait_for("Result-oldkea").unwrap();
  assert!(
    !app.screen().texts().contains(&"Result-old"),
    "stale out-of-order response must never overwrite newer query results: {:?}",
    app.screen().texts()
  );
}

#[test]
fn regression_search_typing_word_coalesces_into_single_debounced_query() {
  use mica_client::PageTreeModel;
  use mica_rust::search_view::{RichSearchHit, SearchViewProps, search_modal_view_with_props};
  use nsh_core::{element::Scope, prelude::*};
  use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::{Mutex, OnceLock},
  };
  use uuid::Uuid;

  static LOCAL_QUERIES: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
  static REMOTE_QUERIES: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
  LOCAL_QUERIES
    .get_or_init(|| Mutex::new(Vec::new()))
    .lock()
    .unwrap()
    .clear();
  REMOTE_QUERIES
    .get_or_init(|| Mutex::new(Vec::new()))
    .lock()
    .unwrap()
    .clear();

  struct CoalesceSearchHost;
  impl Component for CoalesceSearchHost {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<Self::Event>) -> impl IntoElement {
      let dark_mode = signal(false);
      let tree = Rc::new(RefCell::new(PageTreeModel::new(Vec::new())));
      let docs = Rc::new(RefCell::new(HashMap::new()));
      let supplemental: mica_rust::search_view::SupplementalLocalSearchFn =
        Rc::new(|q, _all_ws| {
          LOCAL_QUERIES
            .get_or_init(|| Mutex::new(Vec::new()))
            .lock()
            .unwrap()
            .push(q.to_owned());
          let vid = Uuid::new_v4();
          vec![RichSearchHit {
            view_id: vid,
            document_id: vid,
            workspace_id: None,
            title: format!("Hit-{q}"),
            is_folder: false,
            title_match: true,
            snippet: String::new(),
            ancestor_path: vec!["notes".into()],
          }]
        });
      let remote: mica_rust::search_view::RemoteSearchFn = Rc::new(|q, _all_ws, cb| {
        REMOTE_QUERIES
          .get_or_init(|| Mutex::new(Vec::new()))
          .lock()
          .unwrap()
          .push(q.clone());
        let vid = Uuid::new_v4();
        cb(Ok(vec![RichSearchHit {
          view_id: vid,
          document_id: vid,
          workspace_id: None,
          title: format!("Hit-{q}"),
          is_folder: false,
          title_match: true,
          snippet: String::new(),
          ancestor_path: vec!["notes".into()],
        }]));
      });
      view()
        .w_full()
        .h_full()
        .child(search_modal_view_with_props(Rc::new(SearchViewProps {
          tree,
          docs,
          dark_mode,
          current_workspace_id: None,
          current_workspace_name: Some("notes".into()),
          workspaces: Vec::new(),
          allow_global_scope: false,
          recents: Vec::new(),
          initial_query: None,
          on_open_doc: Rc::new(|_, _| {}),
          on_open_doc_new_tab: None,
          on_open_doc_in_workspace: None,
          on_reveal_folder: None,
          on_reveal_folder_in_workspace: None,
          on_switch_workspace: None,
          supplemental_local_search: Some(supplemental),
          async_local_search: None,
          remote_search: Some(remote),
          on_close: Rc::new(|| {}),
        })))
    }
  }

  let mut config = EngineConfig::new(windowed_root::<CoalesceSearchHost>());
  config.viewport = size(px(900.0), px(640.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:search-query-input").unwrap();

  // Type a full word (`netbird`) char-by-char as a real user does; intermediate
  // prefixes (`n`, `ne`, `net`, `netb`, `netbi`, `netbir`) must coalesce instead
  // of firing 7 separate searches one letter at a time.
  app.type_text("id:search-query-input", "netbird").unwrap();
  app.wait_for("Hit-netbird").unwrap();
  app.wait_for("找到 1 条与 \"netbird\" 相关的结果").unwrap();

  let ran_local = LOCAL_QUERIES.get().unwrap().lock().unwrap().clone();
  let ran_remote = REMOTE_QUERIES.get().unwrap().lock().unwrap().clone();
  assert_eq!(
    ran_local,
    vec!["netbird".to_string()],
    "local search must coalesce rapid typing instead of running per-letter"
  );
  assert_eq!(
    ran_remote,
    vec!["netbird".to_string()],
    "remote search must coalesce rapid typing instead of running per-letter"
  );

  // Clearing and re-typing the same query inside the open search modal must hit
  // the in-modal cache immediately without firing duplicate local or remote queries.
  app.clear("id:search-query-input").unwrap();
  app.wait_for("按标题或内容查找页面。").unwrap();
  app.type_text("id:search-query-input", "netbird").unwrap();
  app.wait_for("Hit-netbird").unwrap();
  app.wait_for("找到 1 条与 \"netbird\" 相关的结果").unwrap();
  assert_eq!(
    LOCAL_QUERIES.get().unwrap().lock().unwrap().len(),
    1,
    "re-typing a cached query in the same modal must not re-run local search"
  );
  assert_eq!(
    REMOTE_QUERIES.get().unwrap().lock().unwrap().len(),
    1,
    "re-typing a cached query in the same modal must not re-run remote search"
  );
}
