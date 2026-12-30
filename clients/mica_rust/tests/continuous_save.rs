//! Its own process: the data directory is chosen by an environment variable.

use std::{path::Path, time::Duration, time::Instant};

use nsh_core::geometry::{px, size};
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, windowed_root};

/// Every key put the save off again, so typing without a pause was never saved.
#[test]
fn regression_a_local_page_is_saved_while_typing_goes_on() {
  let dir = std::env::temp_dir().join(format!("mica-save-{}", uuid::Uuid::new_v4()));
  std::fs::create_dir_all(&dir).unwrap();
  // SAFETY: the only test of this process, before the app starts any thread.
  unsafe { std::env::set_var("MICA_DATA_DIR", &dir) };

  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaApp>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:new-page-btn").unwrap();
  app.press("id:new-page-btn").unwrap();
  let started = Instant::now();
  let mut saved = false;
  while !saved && started.elapsed() < Duration::from_secs(10) {
    app.type_text("id:mica-editor-ime-sink", "zq").unwrap();
    std::thread::sleep(Duration::from_millis(60));
    saved = on_disk(&dir, b"zqzq");
  }
  drop(app);
  let _ = std::fs::remove_dir_all(&dir);
  assert!(saved, "nothing saved in 10 s of typing");
}

fn on_disk(dir: &Path, text: &[u8]) -> bool {
  ["store.db", "store.db-wal"].iter().any(|name| {
    std::fs::read(dir.join(name))
      .unwrap_or_default()
      .windows(text.len())
      .any(|w| w == text)
  })
}
