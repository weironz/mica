use nsh_core::geometry::{px, size};
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, windowed_root};

fn isolated_profile(name: &str) -> Option<std::path::PathBuf> {
  let marker = format!("MICA_TEST_PROFILE_{name}");
  let Ok(profile) = std::env::var(&marker) else {
    let profile = std::env::temp_dir().join(format!("mica-ui-extensions-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&profile).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
      .args([name, "--nocapture"])
      .env(&marker, &profile)
      .env("MICA_DATA_DIR", &profile)
      .output()
      .unwrap();
    std::fs::remove_dir_all(profile).unwrap();
    assert!(
      output.status.success(),
      "{}\n{}",
      String::from_utf8_lossy(&output.stdout),
      String::from_utf8_lossy(&output.stderr)
    );
    return None;
  };
  Some(std::path::PathBuf::from(profile))
}

/// The child owns its profile, including the SQLite registry. Other headless
/// tests can keep using their profiles concurrently.
#[test]
fn extension_settings_local_package_lifecycle() {
  let Some(profile) = isolated_profile("extension_settings_local_package_lifecycle") else {
    return;
  };
  let manifest = include_str!("../../../../contracts/plugins/v1/workflow.toml");
  let bundle = serde_json::json!({
    "manifest": manifest, "manifest_sha256": mica_client::sha256_hex(manifest.as_bytes()),
    "resources": {"templates/reading-note.md": {"base64":"IyB7e+S5puWQjX19", "sha256":mica_client::sha256_hex("# {{书名}}".as_bytes())}}
  });
  let package = std::path::Path::new(&profile).join("paper.micaext");
  std::fs::write(&package, bundle.to_string()).unwrap();

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.), px(820.));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app
    .wait_for_within("id:open-settings-btn", std::time::Duration::from_secs(30))
    .unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  app.type_text("id:mica-rich-editor", "空命令列表").unwrap();
  app.wait_for("空命令列表").unwrap();
  app.press_key("ctrl+shift+p").unwrap();
  app.wait_for("没有可用命令").unwrap();
  app.press("id:command-cancel").unwrap();
  app.press("id:open-settings-btn").unwrap();
  app.press("id:settings-tab-extensions").unwrap();
  app.wait_for("尚未安装扩展").unwrap();
  app.on_pick_paths(vec![package]).unwrap();
  app.press("id:extension-import").unwrap();
  app.wait_for("example.reading · 已停用").unwrap();
  app.press("id:extension-toggle-example.reading").unwrap();
  app.wait_for("example.reading · 已启用").unwrap();
  app
    .press("id:extension-permissions-example.reading")
    .unwrap();
  let grant = "id:extension-grant-example.reading-insert-reading-note-editor.insert";
  let revoke = "id:extension-revoke-example.reading-insert-reading-note-editor.insert";
  app.wait_for(grant).unwrap();
  app.press(grant).unwrap();
  app.wait_for(revoke).unwrap();
  app.press("id:settings-close-btn").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  app.type_text("id:mica-rich-editor", "原文").unwrap();
  app.wait_for("原文").unwrap();
  let cmd = "id:ext-palette-example.reading-insert-reading-note";
  app.press_key("ctrl+shift+p").unwrap();
  app.wait_for(cmd).unwrap();
  app.press(cmd).unwrap();
  app.wait_for("id:template-field-书名").unwrap();
  app
    .type_text("id:template-field-书名", "取消的笔记")
    .unwrap();
  app.press("id:command-cancel").unwrap();
  app.wait_for("原文").unwrap();
  assert!(
    !app
      .screen()
      .texts()
      .iter()
      .any(|t| t.contains("取消的笔记"))
  );
  app.press("id:ed-slash-open").unwrap();
  let slash = "id:ext-slash-example.reading-insert-reading-note";
  app.wait_for(slash).unwrap();
  app.press(slash).unwrap();
  app.wait_for("id:template-field-书名").unwrap();
  app.type_text("id:template-field-书名", "读书手记").unwrap();
  app.press("id:template-insert").unwrap();
  app
    .wait_for_gone("id:template-insert", std::time::Duration::from_secs(4))
    .unwrap();
  app.wait_for("读书手记").unwrap();
  app.press("id:ed-undo").unwrap();
  app
    .wait_for_gone("读书手记", std::time::Duration::from_secs(4))
    .unwrap();
  app.wait_for("原文").unwrap();
  assert!(!app.screen().texts().iter().any(|t| t.contains("读书手记")));
  app.press("id:open-settings-btn").unwrap();
  app.press("id:settings-tab-extensions").unwrap();
  app.wait_for("example.reading · 已启用").unwrap();
  if !app.screen().texts().contains(&"撤销授权") {
    app
      .press("id:extension-permissions-example.reading")
      .unwrap();
  }
  app.wait_for(revoke).unwrap();
  app.press(revoke).unwrap();
  app.wait_for(grant).unwrap();
  app.press("id:settings-tab-appearance").unwrap();
  app.press("id:settings-tab-extensions").unwrap();
  app.wait_for("example.reading · 已启用").unwrap();
  app.press("id:extension-toggle-example.reading").unwrap();
  app.wait_for("example.reading · 已停用").unwrap();
  app.press("id:extension-remove-example.reading").unwrap();
  app.press("id:extension-uninstall-cancel").unwrap();
  app.wait_for("id:extension-remove-example.reading").unwrap();
  app.press("id:extension-remove-example.reading").unwrap();
  app.press("id:extension-uninstall-keep").unwrap();
  app.wait_for("尚未安装扩展").unwrap();
}

#[cfg(target_os = "windows")]
#[test]
fn reading_workflow_runs_the_installed_guest_and_undoes_the_proposal() {
  let Some(profile) =
    isolated_profile("reading_workflow_runs_the_installed_guest_and_undoes_the_proposal")
  else {
    return;
  };
  let archive = profile.join("reading.micaext");
  std::fs::write(
    &archive,
    include_bytes!("../../../../examples/extensions/reading-workflow.micaext"),
  )
  .unwrap();
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaApp>());
  config.viewport = size(px(1360.), px(1040.));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app
    .wait_for_within("id:open-settings-btn", std::time::Duration::from_secs(30))
    .unwrap();
  app.press("id:open-settings-btn").unwrap();
  app.press("id:settings-tab-extensions").unwrap();
  app.wait_for("尚未安装扩展").unwrap();
  app.on_pick_paths(vec![archive]).unwrap();
  app.press("id:extension-import").unwrap();
  app.wait_for("example.reading-workflow · 已停用").unwrap();
  app
    .press("id:extension-toggle-example.reading-workflow")
    .unwrap();
  app.wait_for("example.reading-workflow · 已启用").unwrap();
  app
    .press("id:extension-permissions-example.reading-workflow")
    .unwrap();
  for (command, permission) in [
    ("quote-selection", "editor.selection.read"),
    ("quote-selection", "editor.replace"),
    ("append-reflection", "editor.insert"),
    ("create-reading-page", "pages.create"),
  ] {
    let grant = format!("id:extension-grant-example.reading-workflow-{command}-{permission}");
    let revoke = format!("id:extension-revoke-example.reading-workflow-{command}-{permission}");
    app.wait_for(&grant).unwrap();
    app.press(&grant).unwrap();
    app.wait_for(&revoke).unwrap();
  }
  app.press("id:settings-close-btn").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  app.type_text("id:mica-rich-editor", "摘录原文").unwrap();
  app.wait_for("摘录原文").unwrap();
  app.press_key("ctrl+shift+p").unwrap();
  let cmd = "id:ext-palette-example.reading-workflow-append-reflection";
  app.wait_for(cmd).unwrap();
  // Shortcuts and the context menu resolve the same granted installation and command.
  let assigned = "id:shortcut-example.reading-workflow-append-reflection";
  let conflicting = "id:shortcut-example.reading-workflow-quote-selection";
  app.type_text(assigned, "1").unwrap();
  app.press_key("enter").unwrap();
  app.type_text(conflicting, "1").unwrap();
  app.press_key("enter").unwrap();
  app.wait_for("快捷键 1 已分配给其他命令").unwrap();
  app.press("id:command-cancel").unwrap();
  app.right_click("id:block-row-0").unwrap();
  let context_command = "id:ext-ctx-example.reading-workflow-append-reflection";
  app.wait_for(context_command).unwrap();
  app.press(context_command).unwrap();
  app.wait_for("阅读感想").unwrap();
  app.press("id:ed-undo").unwrap();
  app
    .wait_for_gone("阅读感想", std::time::Duration::from_secs(4))
    .unwrap();
  app.wait_for("摘录原文").unwrap();
  app.press_key("ctrl+alt+shift+1").unwrap();
  app.wait_for("阅读感想").unwrap();
  app.press("id:ed-undo").unwrap();
  app
    .wait_for_gone("阅读感想", std::time::Duration::from_secs(4))
    .unwrap();
  app.press("id:ed-more").unwrap();
  app.press("id:page-menu-reading-mode").unwrap();
  app.wait_for("id:exit-reading-mode").unwrap();
  app.press_key("ctrl+shift+p").unwrap();
  assert!(
    !app
      .screen()
      .texts()
      .iter()
      .any(|t| t.contains("append-reflection"))
  );
  app.press("id:exit-reading-mode").unwrap();
  app.press_key("ctrl+shift+p").unwrap();
  let create = "id:ext-palette-example.reading-workflow-create-reading-page";
  app.wait_for(create).unwrap();
  app.press(create).unwrap();
  // This is the title in the real folder tree. The current note contains different text.
  app
    .wait_for_within("读书笔记", std::time::Duration::from_secs(15))
    .unwrap();
  let vault = mica_client::storage::VaultStore::open_default();
  let pages: Vec<_> = vault
    .list_views(mica_client::storage::DEFAULT_ORIGIN)
    .into_iter()
    .filter(|v| v.name == "读书笔记")
    .collect();
  assert_eq!(pages.len(), 1);
  let markdown = vault
    .load_markdown(mica_client::storage::DEFAULT_ORIGIN, pages[0].object_id)
    .unwrap();
  assert!(markdown.contains("## 摘录") && markdown.contains("## 阅读感想"));
}

#[test]
fn theme_package_preview_persist_and_restore() {
  let marker = "MICA_TEST_THEME_PROFILE";
  let Ok(profile) = std::env::var(marker) else {
    let profile = std::env::temp_dir().join(format!("mica-ui-theme-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&profile).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
      .args(["theme_package_preview_persist_and_restore", "--nocapture"])
      .env(marker, &profile)
      .env("MICA_DATA_DIR", &profile)
      .output()
      .unwrap();
    std::fs::remove_dir_all(profile).unwrap();
    assert!(
      output.status.success(),
      "{}\n{}",
      String::from_utf8_lossy(&output.stdout),
      String::from_utf8_lossy(&output.stderr)
    );
    return;
  };
  fn open() -> Headless {
    let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaApp>());
    config.viewport = size(px(1280.), px(820.));
    config.environment.os = nsh_core::platform::Os::Windows;
    let mut app = Headless::start(config).unwrap();
    app.wait_for("id:open-settings-btn").unwrap();
    app.press("id:open-settings-btn").unwrap();
    app
  }
  const PAPER: &str = "id:theme-preview-example.paper/paper";
  const CONTRAST: &str = "id:theme-preview-example.paper/contrast";
  let package = std::path::Path::new(&profile).join("paper.micaext");
  std::fs::write(
    &package,
    include_bytes!("../../../../examples/extensions/paper.micaext"),
  )
  .unwrap();
  let prefs = || mica_client::storage::VaultStore::open_default();
  prefs().set_pref("editorFontFamily", "mono").unwrap();
  prefs().set_pref("editorFontPx", "19").unwrap();
  prefs().set_pref("uiZoomPercent", "125").unwrap();
  {
    let mut app = open();
    app.press("id:settings-tab-extensions").unwrap();
    app.wait_for("尚未安装扩展").unwrap();
    app.on_pick_paths(vec![package]).unwrap();
    app.press("id:extension-import").unwrap();
    app.wait_for("example.paper · 已停用").unwrap();
    app.press("id:extension-toggle-example.paper").unwrap();
    app.wait_for("example.paper · 已启用").unwrap();
    app.press("id:settings-tab-appearance").unwrap();
    app.wait_for(PAPER).unwrap();
    app.press(PAPER).unwrap();
    app.wait_for("纸感 · paper · 试用中").unwrap();
    assert!(
      prefs()
        .get_pref("extensionTheme")
        .unwrap_or_default()
        .is_empty()
    );
    app.press("id:theme-apply").unwrap();
    app.wait_for("纸感 · paper · 已应用").unwrap();
    assert_eq!(
      prefs().get_pref("extensionTheme").as_deref(),
      Some("example.paper/paper")
    );
    app.press(CONTRAST).unwrap();
    app.wait_for("纸感 · contrast · 试用中").unwrap();
    app.press("id:theme-cancel").unwrap();
    app.wait_for("纸感 · paper · 已应用").unwrap();
    app.press(CONTRAST).unwrap();
    app.press("id:settings-tab-extensions").unwrap();
    app.press("id:settings-tab-appearance").unwrap();
    app.wait_for("纸感 · paper · 已应用").unwrap();
    app
      .wait_for_gone("id:theme-cancel", std::time::Duration::from_secs(2))
      .unwrap();
  }
  {
    let mut app = open();
    app.press("id:settings-tab-appearance").unwrap();
    app.wait_for("纸感 · paper · 已应用").unwrap();
    app.press("id:theme-default").unwrap();
    app
      .wait_for_gone("id:theme-default", std::time::Duration::from_secs(2))
      .unwrap();
    app.press(PAPER).unwrap();
    app.press("id:theme-apply").unwrap();
    app.press("id:settings-tab-extensions").unwrap();
    app.wait_for("id:extension-remove-example.paper").unwrap();
    app.press("id:extension-remove-example.paper").unwrap();
    app.press("id:extension-uninstall-keep").unwrap();
    app.wait_for("尚未安装扩展").unwrap();
    app.press("id:settings-tab-appearance").unwrap();
    app
      .wait_for_gone(PAPER, std::time::Duration::from_secs(2))
      .unwrap();
    assert!(
      prefs()
        .get_pref("extensionTheme")
        .unwrap_or_default()
        .is_empty()
    );
    assert_eq!(
      prefs().get_pref("editorFontFamily").as_deref(),
      Some("mono")
    );
    assert_eq!(prefs().get_pref("editorFontPx").as_deref(), Some("19"));
    assert_eq!(prefs().get_pref("uiZoomPercent").as_deref(), Some("125"));
  }
}

#[test]
fn regression_workspace_settings_modal_body_is_visible() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:open-ws-settings-btn").unwrap();
  app.wait_for("id:workspace-settings-modal").unwrap();
  app.wait_for("id:ws-settings-rename-input").unwrap();
  app.wait_for("id:ws-members-local-empty").unwrap();
  app.wait_for("id:ws-settings-delete-btn").unwrap();
  // Verify the rename button inside the scroll body is laid out with real hit-testable bounds.
  app.press("id:ws-settings-rename-save").unwrap();
  app.press("id:ws-settings-close").unwrap();
  app
    .wait_for_gone(
      "id:workspace-settings-modal",
      std::time::Duration::from_millis(800),
    )
    .unwrap();
}

#[test]
fn regression_usage_statistics_dashboard_and_live_updates() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  // 1. Create a fresh page so local activity records at least 1 creation today.
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();

  // 2. Open AccountMenu -> click "使用统计" shortcut to jump straight to Settings -> 使用统计.
  app.press("id:account-menu-btn").unwrap();
  app.wait_for("id:account-menu-usage-stats-btn").unwrap();
  app.press("id:account-menu-usage-stats-btn").unwrap();

  // 3. Verify all dashboard sections render with live local data (2 live pages: starter + new page,
  //    exact word count from unified `mica_core::word_count`, and 1 creation recorded today).
  app.wait_for("id:usage-stats-panel").unwrap();
  app.wait_for("id:usage-stats-kpis").unwrap();
  app.wait_for("id:usage-stats-trend").unwrap();
  app.wait_for("id:usage-stats-heatmap").unwrap();
  app.wait_for("id:usage-stats-health").unwrap();
  app.wait_for("id:usage-stats-table").unwrap();
  app.wait_for("本地存储 · 无配额上限").unwrap();
  app
    .wait_for("新建 1 篇 · 编辑 0 篇 · 新增 +0 词 · 净增 0 词 · 活跃 1 天")
    .unwrap();
  app
    .wait_for("活跃 1 天 · 当前连续 1 天 · 最长连续 1 天")
    .unwrap();
  app.wait_for("156").unwrap();

  // 4. Switch time range, metric selector, include-imports toggle, and table sort.
  app.press("id:usage-stats-range-7d").unwrap();
  app.press("id:usage-stats-metric-created").unwrap();
  app.press("id:usage-stats-include-imports").unwrap();
  app.wait_for("☑ 含导入/转移").unwrap();
  app.press("id:usage-stats-sort-words").unwrap();
  app.press("id:usage-stats-refresh-btn").unwrap();

  // 5. Close settings cleanly.
  app.press("id:settings-close-btn").unwrap();
  app
    .wait_for_gone(
      "id:usage-stats-panel",
      std::time::Duration::from_millis(800),
    )
    .unwrap();
}

#[test]
fn regression_web_cloud_only_hides_local_workspace_controls() {
  use nsh_core::prelude::*;
  use std::rc::Rc;

  struct WebOnlySignInRoot;
  impl Component for WebOnlySignInRoot {
    type Props = ();
    type Event = NoEvent;

    fn view(_props: Self::Props, _scope: Scope<Self::Event>) -> impl IntoElement {
      let state = mica_rust::world_switcher::WorldSwitcherState {
        open: signal(true),
        can_close: signal(false),
        allow_local: false,
        initial_auth_view: signal(false),
        dark_mode: signal(false),
        app_version: "0.14.11",
        active_origin: signal("https://mica.example.com".to_string()),
        servers: signal(vec!["https://mica.example.com".to_string()]),
        signed_in_origins: signal(Vec::new()),
        selected_cloud_origin: signal("https://mica.example.com".to_string()),
        health_status: signal("reachable".to_string()),
        busy: signal(false),
        error_msg: signal(String::new()),
        info_msg: signal(String::new()),
        on_close: Rc::new(|| {}),
        on_enter_local: Rc::new(|| {}),
        on_select_server: Rc::new(|_| {}),
        on_probe_server: Rc::new(|_| {}),
        on_add_server: Rc::new(|_| Ok(())),
        on_remove_server: Rc::new(|_| {}),
        on_enter_signed_in: Rc::new(|_| {}),
        on_login: Rc::new(|_, _, _| {}),
        on_register: Rc::new(|_, _, _, _| {}),
        on_forgot_password: Rc::new(|_, _| {}),
      };
      view()
        .w_full()
        .h_full()
        .relative()
        .child(mica_rust::world_switcher::world_switcher_overlay(state))
    }
  }

  let mut config = EngineConfig::new(windowed_root::<WebOnlySignInRoot>());
  config.viewport = size(px(1280.0), px(820.0));
  let mut app = Headless::start(config).unwrap();

  app.wait_for("id:world-switcher-overlay").unwrap();
  app.wait_for("id:world-switcher-form-pane").unwrap();
  app.wait_for("id:world-server-card").unwrap();
  app.wait_for("mica.example.com").unwrap();
  app.wait_for("登录到 Mica").unwrap();
  app.wait_for("云端协作知识库").unwrap();
  assert!(
    !app.screen().matches("id:world-env-list").unwrap(),
    "Web must not show multi-host environment list"
  );
  assert!(
    !app.screen().matches("id:world-tab-local").unwrap(),
    "Web must not show local mode tab"
  );
  assert!(
    !app.screen().matches("id:world-tab-cloud").unwrap(),
    "Web must not show world tabs switcher"
  );
  assert!(
    !app.screen().matches("id:world-server-chevron").unwrap(),
    "Web same-origin must not show server dropdown"
  );
  assert!(
    !app.screen().matches("id:world-switcher-close").unwrap(),
    "Unauthenticated Web sign-in must not be dismissible"
  );
  assert!(!app.shows("本地离线库"), "Web must not mention local vault");
  assert!(!app.shows("本地模式"), "Web must not mention local mode");
  assert!(
    !app.shows("本地工作区"),
    "Web must not mention local workspace"
  );

  struct WebOnlyAccountMenuRoot;
  impl Component for WebOnlyAccountMenuRoot {
    type Props = ();
    type Event = NoEvent;

    fn view(_props: Self::Props, _scope: Scope<Self::Event>) -> impl IntoElement {
      let state = mica_rust::app_menu::AccountMenuState {
        allow_local: false,
        is_local: signal(false),
        is_signed_in: signal(true),
        show_cloud_signin: signal(true),
        display_name: signal("demo@mica.dev".to_string()),
        email: signal("demo@mica.dev".to_string()),
        avatar_url: signal(None),
        active_origin: signal("https://mica.example.com".to_string()),
        signed_in_origins: signal(vec![(
          "https://mica.example.com".to_string(),
          "demo@mica.dev".to_string(),
        )]),
        app_version: "0.14.11",
        update_status: signal(String::new()),
        on_open_settings: Rc::new(|| {}),
        on_open_usage_stats: Some(Rc::new(|| {})),
        on_enter_local: Rc::new(|| {}),
        on_enter_signed_in: Rc::new(|_| {}),
        on_switch_world: Rc::new(|| {}),
        on_check_update: Rc::new(|| {}),
        on_sign_out: Rc::new(|| {}),
        on_sign_in: Rc::new(|| {}),
      };
      view()
        .w_full()
        .h_full()
        .relative()
        .child(mica_rust::app_menu::account_menu_popover(
          signal(true),
          signal(false),
          state,
        ))
    }
  }

  let mut menu_cfg = EngineConfig::new(windowed_root::<WebOnlyAccountMenuRoot>());
  menu_cfg.viewport = size(px(1280.0), px(820.0));
  let mut menu_app = Headless::start(menu_cfg).unwrap();
  menu_app.wait_for("id:account-menu-popover").unwrap();
  menu_app.wait_for("id:account-menu-settings-btn").unwrap();
  menu_app
    .wait_for("id:account-menu-usage-stats-btn")
    .unwrap();
  menu_app.wait_for("id:account-menu-signout-btn").unwrap();
  assert!(
    !menu_app
      .screen()
      .matches("id:account-quick-switch-card")
      .unwrap(),
    "Web account menu must hide multi-environment quick switcher"
  );
  assert!(
    !menu_app
      .screen()
      .matches("id:account-switch-world-btn")
      .unwrap(),
    "Web account menu must hide '管理服务器…'"
  );
  assert!(
    !menu_app
      .screen()
      .matches("id:account-menu-update-btn")
      .unwrap(),
    "Web account menu must hide '检查更新'"
  );
  assert!(
    !menu_app.shows("检查更新"),
    "Web account menu must not show update text"
  );
  assert!(!menu_app.shows("本地工作区"));

  struct WebOnlyAppMenuAndAboutRoot;
  impl Component for WebOnlyAppMenuAndAboutRoot {
    type Props = ();
    type Event = NoEvent;

    fn view(_props: Self::Props, _scope: Scope<Self::Event>) -> impl IntoElement {
      let app_cb = mica_rust::app_menu::AppMenuCallbacks {
        on_new_page: Rc::new(|| {}),
        on_new_tab: Rc::new(|| {}),
        on_close_tab: Rc::new(|| {}),
        can_close_tab: signal(false),
        on_open_settings: Rc::new(|| {}),
        sidebar_open: signal(true),
        on_toggle_sidebar: Rc::new(|| {}),
        right_panel_open: signal(false),
        on_toggle_right_panel: Rc::new(|| {}),
        can_go_back: signal(false),
        can_go_forward: signal(false),
        on_go_back: Rc::new(|| {}),
        on_go_forward: Rc::new(|| {}),
        on_open_about: Rc::new(|| {}),
        show_check_update: false,
        on_check_update: Rc::new(|| {}),
      };
      let about_props = mica_rust::app_menu::AboutModalProps {
        open: signal(true),
        dark_mode: signal(false),
        app_version: "0.14.11",
        show_check_update: false,
        update_status: signal(String::new()),
        available_update: signal(None),
        update_busy: signal(false),
        on_check_update: Rc::new(|| {}),
        on_install_update: Rc::new(|| {}),
      };
      view()
        .w_full()
        .h_full()
        .relative()
        .child(mica_rust::app_menu::app_menu_popover(
          signal(true),
          signal(false),
          app_cb,
        ))
        .child(mica_rust::app_menu::about_modal_view(about_props))
    }
  }

  let mut web_menu_cfg = EngineConfig::new(windowed_root::<WebOnlyAppMenuAndAboutRoot>());
  web_menu_cfg.viewport = size(px(1280.0), px(820.0));
  let mut web_menu_app = Headless::start(web_menu_cfg).unwrap();
  web_menu_app.wait_for("当前版本 v0.14.11").unwrap();
  web_menu_app.wait_for("id:about-close-btn").unwrap();
  assert!(
    !web_menu_app
      .screen()
      .matches("id:about-check-update-btn")
      .unwrap(),
    "Web About modal must hide '检查更新'"
  );
  assert!(
    !web_menu_app
      .screen()
      .matches("id:about-install-update-btn")
      .unwrap(),
    "Web About modal must hide install-update button"
  );
  assert!(
    !web_menu_app.shows("检查更新"),
    "Web app menu and About modal must not show '检查更新' anywhere"
  );
  web_menu_app.press("id:about-close-btn").unwrap();
  web_menu_app
    .wait_for_gone("id:about-close-btn", std::time::Duration::from_millis(600))
    .unwrap();
  web_menu_app.wait_for("id:app-menu-popover").unwrap();
  web_menu_app.press("id:app-menu-group-help").unwrap();
  web_menu_app.wait_for("id:app-menu-about").unwrap();
  assert!(
    !web_menu_app
      .screen()
      .matches("id:app-menu-check-update")
      .unwrap(),
    "Web help menu must hide '检查更新'"
  );
}

#[nsh_core::prelude::component]
fn ShareToggleRegressionHarness() -> impl nsh_core::prelude::IntoElement {
  use nsh_core::prelude::*;
  use std::rc::Rc;

  let app_owner = Owner::current();
  let open = signal(true);
  let loading = signal(false);
  let busy = signal(false);
  let shared = signal(false);
  let token: Signal<Option<String>> = signal(None);
  let origin = signal("https://mica.example.com".to_string());
  let error: Signal<Option<String>> = signal(None);
  let dark_mode = signal(false);

  let state = mica_rust::share_dialog::ShareDialogState {
    open,
    loading,
    busy,
    shared,
    token,
    meta: signal(mica_rust::share_dialog::ShareMeta::default()),
    origin,
    error,
    on_toggle_public: Rc::new(move |enable: bool| {
      busy.set(true);
      error.set(None);
      app_owner.run(move || {
        spawn(async move {
          // Yield across reactive flushes so any transient `dynamic(...)` owner
          // teardown triggered by `busy.set(true)` would cancel an un-owned task.
          nsh_core::prelude::next_frame().await;
          nsh_core::prelude::next_frame().await;
          if enable {
            shared.set(true);
            token.set(Some("tok_live_123".to_string()));
          } else {
            shared.set(false);
            token.set(None);
          }
          busy.set(false);
        });
      });
    }),
    on_update_options: Rc::new(|_| {}),
    on_close: Rc::new(move || open.set(false)),
  };

  view()
    .flex_1()
    .relative()
    .child(mica_rust::share_dialog::share_dialog_modal(
      state, dark_mode,
    ))
}

#[test]
fn regression_share_dialog_public_toggle_survives_busy_rebuild_and_reveals_url() {
  let mut config = EngineConfig::new(windowed_root::<ShareToggleRegressionHarness>());
  config.viewport = size(px(800.0), px(600.0));
  let mut app = Headless::start(config).unwrap();

  app.wait_for("公开访问").unwrap();
  // Enable public sharing: setting `busy = true` rebuilds the dynamic body; the
  // spawned async request must NOT be cancelled by that rebuild.
  app.press("id:share-public-toggle").unwrap();
  app
    .wait_for("text:https://mica.example.com/s/tok_live_123")
    .unwrap();

  // Copy button inside the dynamic body must also flip cleanly to `已复制`.
  app.press("id:share-copy-btn").unwrap();
  app.wait_for("已复制").unwrap();

  // Disable public sharing again: URL box must disappear cleanly (toggle is not stuck busy).
  app.press("id:share-public-toggle").unwrap();
  app
    .wait_for_gone("id:share-url-box", std::time::Duration::from_millis(500))
    .unwrap();
}

mod wave2_settings_tests {
  use std::rc::Rc;

  use nsh_core::geometry::{px, size};
  use nsh_core::prelude::*;
  use nsh_engine::EngineConfig;
  use nsh_testing::{Headless, windowed_root};

  fn build_settings_view(signed_in: bool) -> impl IntoElement {
    let dark = signal(false);
    let legacy = Rc::new(mica_rust::settings_view::SettingsCallbacks {
      dark_mode: dark,
      locale_zh: signal(true),
      server_url: signal("https://mica.example.com".to_string()),
      cloud_status: signal(String::new()),
      export_preview: signal(String::new()),
      account_email: signal("user@mica.dev".to_string()),
      is_cloud_signed_in: signal(signed_in),
      on_toggle_theme: Rc::new(|| {}),
      on_toggle_locale: Rc::new(|| {}),
      on_check_server: Rc::new(|_| {}),
      on_cloud_login: Rc::new(|_, _, _| {}),
      on_cloud_logout: Rc::new(|| {}),
      on_sync_now: Rc::new(|| {}),
      on_export_markdown: Rc::new(|| {}),
      on_export_html: Rc::new(|| {}),
      on_export_bundle: Rc::new(|| {}),
      on_import_markdown: Rc::new(|_| {}),
      on_save_snapshot: Rc::new(|| {}),
      on_close: Rc::new(|| {}),
    });
    let mut props = mica_rust::settings_view::SettingsViewProps::from_legacy(legacy);
    props.allow_local = false;
    if signed_in {
      props.avatar_url.set(Some(
        "https://mica.example.com/api/users/u1/avatar?v=1".to_string(),
      ));
    }
    view().w_full().h_full().relative().child(
      mica_rust::settings_view::settings_modal_view_with_props(Rc::new(props)),
    )
  }

  #[derive(Default)]
  struct Wave2SettingsSignedOut;

  impl Component for Wave2SettingsSignedOut {
    type Props = ();
    type Event = NoEvent;

    fn view(_props: Self::Props, _scope: Scope<Self::Event>) -> impl IntoElement {
      build_settings_view(false)
    }
  }

  #[derive(Default)]
  struct Wave2SettingsSignedIn;

  impl Component for Wave2SettingsSignedIn {
    type Props = ();
    type Event = NoEvent;

    fn view(_props: Self::Props, _scope: Scope<Self::Event>) -> impl IntoElement {
      build_settings_view(true)
    }
  }

  #[test]
  fn regression_settings_mobile_responsive_layout_shows_full_width_detail_pane() {
    let mut config = EngineConfig::new(windowed_root::<Wave2SettingsSignedOut>());
    config.viewport = size(px(390.0), px(844.0));
    config.environment.os = nsh_core::platform::Os::Windows;
    let mut app = Headless::start(config).unwrap();

    app.wait_for("id:settings-mobile-nav").unwrap();
    app.wait_for("id:settings-detail-scroll").unwrap();

    let screen = app.screen();
    let nodes = screen.layout_nodes();
    let panel = nodes
      .iter()
      .find(|n| n.test_id.as_deref() == Some("settings-panel"))
      .expect("settings-panel missing");
    let detail = nodes
      .iter()
      .find(|n| n.test_id.as_deref() == Some("settings-detail-scroll"))
      .expect("settings-detail-scroll missing");
    assert!(
      panel.bounds.size.width.0 <= 390.0,
      "settings-panel overflowed 390px: {}",
      panel.bounds.size.width.0
    );
    assert!(
      detail.bounds.size.width.0 >= panel.bounds.size.width.0 - 12.0,
      "detail pane cut off on mobile: panel_w={}, detail_w={}",
      panel.bounds.size.width.0,
      detail.bounds.size.width.0
    );
    assert!(
      (detail.bounds.origin.x.0 - panel.bounds.origin.x.0).abs() < 12.0,
      "detail pane offset horizontally on mobile: panel_x={}, detail_x={}",
      panel.bounds.origin.x.0,
      detail.bounds.origin.x.0
    );

    app.press("id:settings-tab-account").unwrap();
    app.wait_for("id:settings-server-url-readonly").unwrap();
  }

  #[test]
  fn regression_settings_web_mode_hides_desktop_only_controls_and_exposes_avatar_actions() {
    let mut config = EngineConfig::new(windowed_root::<Wave2SettingsSignedIn>());
    config.viewport = size(px(1200.0), px(840.0));
    config.environment.os = nsh_core::platform::Os::Windows;
    let mut app = Headless::start(config).unwrap();

    app.wait_for("id:settings-panel").unwrap();
    assert!(
      !app
        .screen()
        .layout_nodes()
        .iter()
        .any(|n| n.test_id.as_deref() == Some("settings-tab-diagnostics")),
      "Diagnostics tab must stay hidden when allow_local == false"
    );
    assert!(
      !app
        .screen()
        .layout_nodes()
        .iter()
        .any(|n| n.test_id.as_deref() == Some("close-behavior-quit")),
      "Desktop window close behavior must stay hidden on Web"
    );

    app.press("id:settings-tab-account").unwrap();
    app.wait_for("id:settings-change-avatar-btn").unwrap();
    app.wait_for("id:settings-remove-avatar-btn").unwrap();

    app.wait_for("id:settings-tab-extensions").unwrap();

    app.press("id:settings-tab-data").unwrap();
    app.wait_for("id:settings-upload-md-web-btn").unwrap();
    let nodes = app.screen().layout_nodes().to_vec();
    for hidden_id in [
      "settings-import-folder-btn",
      "settings-import-path-input",
      "settings-clear-cache-btn",
    ] {
      assert!(
        nodes
          .iter()
          .all(|n| n.test_id.as_deref() != Some(hidden_id)),
        "Desktop-only Data control {hidden_id} should be hidden on Web"
      );
    }
  }
}

#[test]
fn reading_mode_locks_and_unlocks_from_the_page_menu() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();

  // 1. Toggle via page `⋯` menu.
  app.press("id:ed-more").unwrap();
  app.press("id:page-menu-reading-mode").unwrap();
  app.wait_for("id:exit-reading-mode").unwrap();
  app
    .wait_for_gone("id:ed-undo", std::time::Duration::from_millis(800))
    .unwrap();
  app.press("id:exit-reading-mode").unwrap();
  app.wait_for("id:ed-undo").unwrap();

  // 2. Toggle via direct header Reading Mode button (`ed-reading-mode-btn`).
  app.wait_for("id:ed-reading-mode-btn").unwrap();
  app.press("id:ed-reading-mode-btn").unwrap();
  app.wait_for("id:exit-reading-mode").unwrap();

  // 3. Toggle via keyboard shortcut (`Ctrl+Alt+R`).
  app.press_key("ctrl+alt+r").unwrap();
  app.wait_for("id:ed-reading-mode-btn").unwrap();

  // 4. Toggle via Global Command Palette (`Ctrl+K` -> `阅读`).
  app.press_key("ctrl+shift+k").unwrap();
  app.wait_for("id:command-palette-input").unwrap();
  app.type_text("id:command-palette-input", "阅读").unwrap();
  app
    .wait_for("id:cmd-palette-item-cmd-reading-mode")
    .unwrap();
  app.press_key("enter").unwrap();
  app.wait_for("id:exit-reading-mode").unwrap();

  // Exit cleanly via shortcut back to editable mode.
  app.press_key("ctrl+alt+r").unwrap();
  app.wait_for("id:ed-undo").unwrap();
}

#[test]
fn reading_mode_allows_code_block_copy_button_and_keyboard_copy_while_staying_readonly() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:node-view-code-block").unwrap();

  // Enter reading mode.
  app.press("id:ed-reading-mode-btn").unwrap();
  app.wait_for("id:exit-reading-mode").unwrap();

  // 1. Clicking inside the starter Rust code block in reading mode must mount
  //    the copy button (`code-copy-btn`) while hiding edit-only toolbar buttons
  //    (`code-lang-btn`, `code-ai-btn`, `code-more-btn`), and clicking copy works.
  app.press("id:code-block-editor").unwrap();
  app.wait_for("id:code-copy-btn").unwrap();
  assert!(
    !app.screen().matches("id:code-lang-btn").unwrap(),
    "reading mode must hide editable language picker button"
  );
  assert!(
    !app.screen().matches("id:code-ai-btn").unwrap(),
    "reading mode must hide AI rewrite button"
  );
  assert!(
    !app.screen().matches("id:code-more-btn").unwrap(),
    "reading mode must hide code block edit more menu"
  );
  app.press("id:code-copy-btn").unwrap();
  app.settle();

  // 2. Progressive Ctrl+A + Ctrl+C inside the code block works in reading mode,
  //    while Backspace still cannot mutate the read-only code block.
  app.press("id:code-block-editor").unwrap();
  app.press_key("ctrl+a").unwrap();
  app.press_key("ctrl+c").unwrap();
  app.wait_for("已复制").unwrap();
  app.press_key("backspace").unwrap();
  app.settle();
  assert!(
    app
      .screen()
      .texts()
      .iter()
      .any(|t| t.contains("Hello from Mica Pure Rust!")),
    "code block content must remain unchanged in reading mode"
  );
}

#[test]
fn startup_preferences_remember_last_page_and_respect_default_page_settings() {
  let marker = "MICA_TEST_STARTUP_PREFS_PROFILE";
  if std::env::var_os(marker).is_none() {
    let dir = std::env::temp_dir().join(format!("mica-startup-prefs-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
      .args([
        "startup_preferences_remember_last_page_and_respect_default_page_settings",
        "--nocapture",
      ])
      .env(marker, "1")
      .env("MICA_DATA_DIR", &dir)
      .output()
      .unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert!(
      output.status.success(),
      "{}\n{}",
      String::from_utf8_lossy(&output.stdout),
      String::from_utf8_lossy(&output.stderr)
    );
    return;
  }

  let start_app = || {
    let mut cfg = EngineConfig::new(windowed_root::<mica_rust::MicaApp>());
    cfg.viewport = size(px(1280.0), px(820.0));
    cfg.environment.os = nsh_core::platform::Os::Windows;
    Headless::start(cfg).unwrap()
  };

  // 1. Launch #1: create a 2nd page, title it "上次记忆页", write content, then close.
  let mut app = start_app();
  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("id:page-title-input").unwrap();
  app.type_text("id:page-title-input", "上次记忆页").unwrap();
  app.press_key("enter").unwrap();
  app
    .type_text("id:mica-editor-ime-sink", "记住上次停留页面正文")
    .unwrap();
  app.wait_for("记住上次停留页面正文").unwrap();
  // Flush the 300ms debounced local persist synchronously before simulating app exit.
  app.press("id:open-settings-btn").unwrap();
  app.press("id:settings-tab-data").unwrap();
  app.press("id:settings-save-snapshot").unwrap();
  app.press("id:settings-close-btn").unwrap();
  drop(app);

  // 2. Launch #2 (default: ContinuePrevious): must reopen "上次记忆页", NOT the first page!
  let mut app = start_app();
  app.wait_for("记住上次停留页面正文").unwrap();

  // 3. Switch Settings -> 启动时 = 我的默认页面 + 默认页面 = 工作区首页, then restart.
  app.press("id:open-settings-btn").unwrap();
  app.wait_for("id:settings-startup-default-page").unwrap();
  app.press("id:settings-startup-default-page").unwrap();
  app.press("id:settings-default-page-home").unwrap();
  app.press("id:settings-close-btn").unwrap();
  drop(app);

  // 4. Launch #3: must open workspace home (no page title input active).
  let mut app = start_app();
  app.wait_for("Mica 本地工作区").unwrap();
  app.settle();
  assert!(
    app
      .screen()
      .layout_nodes()
      .iter()
      .all(|n| n.test_id.as_deref() != Some("page-title-input")),
    "DefaultPageChoice::WorkspaceHome must not auto-open a document on startup"
  );

  // 5. Switch 默认页面 = 侧边栏中的第一页, then restart -> opens "欢迎使用 Mica".
  app.press("id:open-settings-btn").unwrap();
  app.wait_for("id:settings-default-page-first").unwrap();
  app.press("id:settings-default-page-first").unwrap();
  app.press("id:settings-close-btn").unwrap();
  drop(app);

  let mut app = start_app();
  app.wait_for("欢迎使用 Mica").unwrap();
  assert!(
    !app
      .screen()
      .texts()
      .iter()
      .any(|t| t.contains("记住上次停留页面正文")),
    "FirstInSidebar must open the first sidebar page instead of the last visited page"
  );
}
