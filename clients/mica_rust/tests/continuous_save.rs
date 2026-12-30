//! Real processes: the data directory is chosen by an environment variable, and one
//! of them crashes.

use std::{
  path::{Path, PathBuf},
  process::Command,
  time::{Duration, Instant},
};

use nsh_core::geometry::{px, size};
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, windowed_root};

struct Dir(PathBuf);

impl Dir {
  fn new() -> Self {
    let dir = std::env::temp_dir().join(format!("mica-save-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    Self(dir)
  }

  /// Run the ignored test `name` of this file on this data directory.
  fn run(&self, name: &str) -> bool {
    Command::new(std::env::current_exe().unwrap())
      .args(["--exact", name, "--ignored", "--nocapture"])
      .env("MICA_DATA_DIR", &self.0)
      .status()
      .unwrap()
      .success()
  }
}

impl Drop for Dir {
  fn drop(&mut self) {
    let _ = std::fs::remove_dir_all(&self.0);
  }
}

fn start() -> Headless {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaApp>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:new-page-btn").unwrap();
  app
}

/// Every key put the save off again, so typing without a pause was never saved.
#[test]
fn regression_a_local_page_is_saved_while_typing_goes_on() {
  assert!(Dir::new().run("types_without_a_pause"));
}

#[test]
#[ignore = "run by regression_a_local_page_is_saved_while_typing_goes_on"]
fn types_without_a_pause() {
  let dir = PathBuf::from(std::env::var("MICA_DATA_DIR").unwrap());
  let mut app = start();
  app.press("id:new-page-btn").unwrap();
  let started = Instant::now();
  while !on_disk(&dir, b"zqzq") {
    assert!(
      started.elapsed() < Duration::from_secs(10),
      "nothing saved in 10 s of typing"
    );
    app.type_text("id:mica-editor-ime-sink", "zq").unwrap();
    std::thread::sleep(Duration::from_millis(60));
  }
}

/// The last keys before a crash had not reached the page yet.
#[test]
fn regression_the_last_key_before_a_crash_is_there_after_a_restart() {
  let dir = Dir::new();
  assert!(!dir.run("types_and_crashes"), "it crashed");
  assert!(!on_disk(&dir.0, b"lastkey"), "the page was not saved");
  assert!(dir.run("shows_what_was_typed"));
}

#[test]
#[ignore = "run by regression_the_last_key_before_a_crash_is_there_after_a_restart"]
fn types_and_crashes() {
  let mut app = start();
  app.press("id:new-page-btn").unwrap();
  app.type_text("id:mica-editor-ime-sink", "lastkey").unwrap();
  std::process::abort();
}

#[test]
#[ignore = "run by regression_the_last_key_before_a_crash_is_there_after_a_restart"]
fn shows_what_was_typed() {
  start().wait_for("lastkey").unwrap();
}

fn on_disk(dir: &Path, text: &[u8]) -> bool {
  ["store.db", "store.db-wal"].iter().any(|name| {
    std::fs::read(dir.join(name))
      .unwrap_or_default()
      .windows(text.len())
      .any(|w| w == text)
  })
}
