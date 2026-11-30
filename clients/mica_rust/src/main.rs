//! Native desktop launcher for the Mica L3 pure-Rust shell (Route 2-B).

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
use nsh_platform_linux as platform;
#[cfg(target_os = "macos")]
use nsh_platform_macos as platform;
#[cfg(target_os = "windows")]
use nsh_platform_windows as platform;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[nsh_core::prelude::component]
fn DesktopApp() -> impl nsh_core::prelude::IntoElement {
  use nsh_core::{element::desktop, prelude::*};

  desktop::window()
    .id("main")
    .title("Mica")
    .default_size(size(px(1280.0), px(820.0)))
    .content(|| mica_rust::MicaApp::element(()))
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn install_panic_log_hook() {
  let prev = std::panic::take_hook();
  std::panic::set_hook(Box::new(move |info| {
    let dir = std::env::var_os("LOCALAPPDATA")
      .map(|base| std::path::PathBuf::from(base).join("Mica"))
      .unwrap_or_else(std::env::temp_dir);
    let _ = std::fs::create_dir_all(&dir);
    let log_path = dir.join("last-panic.log");
    let bt = std::backtrace::Backtrace::force_capture();
    let msg = format!("{info}\n\nBacktrace:\n{bt}\n");
    let _ = std::fs::write(&log_path, msg);
    prev(info);
  }));
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn main() -> impl std::process::Termination {
  if std::env::args()
    .skip(1)
    .any(|a| a == "--version" || a == "-V")
  {
    println!("Mica {}", env!("CARGO_PKG_VERSION"));
    std::process::exit(0);
  }

  install_panic_log_hook();

  // #179: Enforce single instance per profile directory (matching legacy Flutter's
  // named mutex so old Flutter and new pure-Rust clients never concurrently open
  // the same `store.db`). Surfaces the existing Mica window and exits 0.
  let Some(_single_instance_guard) = mica_rust::single_instance::acquire() else {
    std::process::exit(0);
  };

  platform::run_app(
    platform::AppSource::Rust(platform::Root::of::<DesktopApp>()),
    platform::AppOptions {
      // Windows single-instance activation looks up the visible window by title.
      #[cfg(target_os = "windows")]
      title: "Mica Host".to_owned(),
      #[cfg(not(target_os = "windows"))]
      title: "Mica".to_owned(),
      #[cfg(any(target_os = "linux", target_os = "windows"))]
      app_id: "com.mica.rust.client".to_owned(),
      ..Default::default()
    },
  )
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
compile_error!("Build native binary on Windows/macOS/Linux; use nsh-platform-web for wasm32.");
