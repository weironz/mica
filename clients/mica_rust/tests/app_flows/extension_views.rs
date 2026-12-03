use chrono::Datelike;
use nsh_core::geometry::{px, size};
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, windowed_root};
use std::time::Duration;

fn app() -> Headless {
  let mut cfg = EngineConfig::new(windowed_root::<mica_rust::MicaApp>());
  cfg.viewport = size(px(1280.), px(820.));
  cfg.environment.os = nsh_core::platform::Os::Windows;
  Headless::start(cfg).unwrap()
}
fn wait(app: &mut Headless, selector: &str) {
  app
    .wait_for_within(selector, Duration::from_secs(20))
    .unwrap_or_else(|error| panic!("{selector}: {error}"));
}
fn settings(app: &mut Headless) {
  app.press("id:open-settings-btn").unwrap();
  app.press("id:settings-tab-extensions").unwrap();
}
fn open_calendar_settings(app: &mut Headless) {
  let panel = "id:extension-config-example.calendar";
  wait(app, panel);
  app.press(panel).unwrap();
}
fn grant(app: &mut Headless, c: &str, p: &str) {
  let key = format!("id:extension-grant-example.calendar-{c}-{p}");
  wait(app, &key);
  app.press(&key).unwrap();
  wait(
    app,
    &format!("id:extension-revoke-example.calendar-{c}-{p}"),
  );
}

#[test]
fn calendar_guest_mounts_queries_opens_and_restores_navigation() {
  let marker = "MICA_TEST_CALENDAR_PROFILE";
  let Ok(profile) = std::env::var(marker) else {
    let profile = std::env::temp_dir().join(format!("mica-ui-calendar-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&profile).unwrap();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
      .args([
        "calendar_guest_mounts_queries_opens_and_restores_navigation",
        "--nocapture",
      ])
      .env(marker, &profile)
      .env("MICA_DATA_DIR", &profile)
      .output()
      .unwrap();
    std::fs::remove_dir_all(profile).unwrap();
    assert!(
      result.status.success(),
      "{}\n{}",
      String::from_utf8_lossy(&result.stdout),
      String::from_utf8_lossy(&result.stderr)
    );
    return;
  };
  let bundle = std::path::Path::new(&profile).join("calendar.micaext");
  std::fs::write(
    &bundle,
    include_bytes!("../../../../examples/extensions/calendar.micaext"),
  )
  .unwrap();
  let mut ui = app();
  wait(&mut ui, "id:new-page-btn");
  ui.press("id:new-page-btn").unwrap();
  wait(&mut ui, "id:page-title-input");
  ui.type_text("id:page-title-input", "日历真实笔记").unwrap();
  ui.press_key("enter").unwrap();
  settings(&mut ui);
  wait(&mut ui, "尚未安装扩展");
  ui.on_pick_paths(vec![bundle]).unwrap();
  ui.press("id:extension-import").unwrap();
  wait(&mut ui, "id:extension-toggle-example.calendar");
  ui.press("id:extension-toggle-example.calendar").unwrap();
  wait(&mut ui, "example.calendar · 已启用");
  ui.press("id:extension-permissions-example.calendar")
    .unwrap();
  for c in ["calendar", "recent"] {
    for p in ["pages.metadata.read", "pages.open"] {
      grant(&mut ui, c, p);
    }
  }
  open_calendar_settings(&mut ui);
  wait(&mut ui, "✓ 10");
  ui.press("id:plugin-setting-example.calendar-recent-limit-5")
    .unwrap();
  wait(&mut ui, "✓ 5");
  ui.press("id:settings-close-btn").unwrap();
  let calendar = "id:extension-view-example.calendar-calendar";
  let recent = "id:extension-view-example.calendar-recent";
  wait(&mut ui, calendar);
  ui.press(calendar).unwrap();
  wait(&mut ui, "id:extension-action-following");
  let page = ui
    .screen()
    .layout_nodes()
    .iter()
    .filter_map(|n| n.test_id.clone())
    .find(|s| {
      s.starts_with("extension-action-open:")
        && ui
          .screen()
          .accessibility(Some(&format!("id:{s}")))
          .unwrap()
          .is_some_and(|n| n.name == "日历真实笔记")
    })
    .expect("current month has the newly created document");
  ui.press(&format!("id:{page}")).unwrap();
  wait(&mut ui, "id:page-title-input");
  ui.press(calendar).unwrap();
  wait(&mut ui, "id:extension-action-date-field");
  ui.press("id:extension-action-date-field").unwrap();
  ui.press("id:extension-option-date-field-created").unwrap();
  wait(&mut ui, "日期字段 · 创建日期");
  ui.press("id:extension-action-following").unwrap();
  let date = chrono::Local::now()
    .date_naive()
    .with_day(1)
    .unwrap()
    .checked_add_months(chrono::Months::new(1))
    .unwrap();
  let month = format!("{} 年 {} 月", date.year(), date.month());
  wait(&mut ui, &month);
  drop(ui);
  let mut ui = app();
  wait(&mut ui, &month);
  ui.press(recent).unwrap();
  wait(&mut ui, "近期笔记");
  wait(&mut ui, &format!("id:{page}"));
  ui.press(recent).unwrap();
  ui.wait_for_gone("近期笔记", Duration::from_secs(6))
    .unwrap();
  settings(&mut ui);
  open_calendar_settings(&mut ui);
  wait(&mut ui, "✓ 5");
  ui.press("id:plugin-setting-example.calendar-recent-limit-10")
    .unwrap();
  wait(&mut ui, "✓ 10");
  wait(&mut ui, "id:extension-permissions-example.calendar");
  ui.press("id:extension-permissions-example.calendar")
    .unwrap();
  wait(
    &mut ui,
    "id:extension-revoke-example.calendar-calendar-pages.metadata.read",
  );
  ui.press("id:extension-revoke-example.calendar-calendar-pages.metadata.read")
    .unwrap();
  wait(
    &mut ui,
    "id:extension-grant-example.calendar-calendar-pages.metadata.read",
  );
  ui.press("id:settings-close-btn").unwrap();
  wait(&mut ui, "该贡献在当前工作区尚未得到此权限");
  settings(&mut ui);
  wait(&mut ui, "id:extension-toggle-example.calendar");
  ui.press("id:extension-toggle-example.calendar").unwrap();
  wait(&mut ui, "example.calendar · 已停用");
  ui.press("id:settings-close-btn").unwrap();
  wait(&mut ui, "此插件视图不可用");
  ui.press_key("ctrl+w").unwrap();
  ui.wait_for_gone("此插件视图不可用", Duration::from_secs(6))
    .unwrap();
}
