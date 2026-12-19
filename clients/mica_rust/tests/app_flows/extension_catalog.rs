use nsh_core::geometry::{px, size};
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, windowed_root};

#[test]
fn signed_catalog_recovery_and_uninstall_are_reachable_in_settings() {
  let marker = "MICA_TEST_SIGNED_CATALOG_PROFILE";
  if std::env::var_os(marker).is_none() {
    let dir = std::env::temp_dir().join(format!("mica-catalog-ui-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
      .args([
        "signed_catalog_recovery_and_uninstall_are_reachable_in_settings",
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
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.), px(1040.));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:open-settings-btn").unwrap();
  app.press("id:open-settings-btn").unwrap();
  app.press("id:settings-tab-extensions").unwrap();
  app.wait_for("id:catalog-preview-example.paper").unwrap();
  app.press("id:catalog-preview-example.paper").unwrap();
  app.wait_for("id:catalog-apply").unwrap();
  app.press("id:catalog-cancel").unwrap();
  app.wait_for("尚未安装扩展").unwrap();
  app.press("id:catalog-preview-example.paper").unwrap();
  app.wait_for("id:catalog-apply").unwrap();
  app.press("id:catalog-apply").unwrap();
  app.wait_for("example.paper · 已停用").unwrap();
  app.press("id:extension-recovery").unwrap();
  app.wait_for("恢复可执行扩展").unwrap();
  app.press("id:settings-close-btn").unwrap();
  app.press("id:open-settings-btn").unwrap();
  app.press("id:settings-tab-extensions").unwrap();
  app.wait_for("恢复可执行扩展").unwrap();
  app.wait_for("id:extension-remove-example.paper").unwrap();
  app.press("id:extension-remove-example.paper").unwrap();
  app.press("id:extension-uninstall-clear").unwrap();
  app.wait_for("尚未安装扩展").unwrap();
}
