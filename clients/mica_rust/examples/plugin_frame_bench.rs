//! Measure the same long-document editing and virtualized scrolling sequence on two client revisions.
use nsh_core::geometry::{px, size};
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, windowed_root};
use std::time::Instant;

fn report(label: &str, samples: &[f64]) {
  let mut ordered = samples.to_vec();
  ordered.sort_by(f64::total_cmp);
  let percentile = |p: usize| ordered[(ordered.len() * p).div_ceil(100) - 1];
  println!(
    "{label} count={} p50_ms={:.3} p95_ms={:.3} max_ms={:.3} samples_ms={samples:.3?}",
    ordered.len(),
    percentile(50),
    percentile(95),
    ordered.last().unwrap()
  );
}

fn rows(app: &Headless) -> Vec<usize> {
  let mut rows: Vec<_> = app
    .screen()
    .layout_nodes()
    .iter()
    .filter_map(|node| {
      node
        .test_id
        .as_deref()?
        .strip_prefix("block-row-")?
        .parse::<usize>()
        .ok()
    })
    .collect();
  rows.sort_unstable();
  rows
}

fn main() {
  if std::env::var_os("MICA_PLUGIN_FRAME_BENCH_CHILD").is_none() {
    let profile = std::env::temp_dir().join(format!("mica-frame-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&profile).unwrap();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
      .env("MICA_PLUGIN_FRAME_BENCH_CHILD", "1")
      .env("MICA_DATA_DIR", &profile)
      .env("APPDATA", &profile)
      .env("LOCALAPPDATA", &profile)
      .status();
    std::fs::remove_dir_all(profile).unwrap();
    assert!(
      result.unwrap().success(),
      "isolated frame measurement failed"
    );
    return;
  }
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  let mut markdown = String::new();
  for i in 0..1000 {
    markdown.push_str(&format!(
      "Paragraph {i:04} 中文与 emoji 📖 persisted in a long notebook.\n\n"
    ));
  }
  let mut paste = nsh_core::PasteEvent::default();
  paste.text = markdown;
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  // Pasting leaves the caret in the final paragraph. Inspect real mounted rows
  // to exclude gestures clamped against the document boundary.
  let mut keys = Vec::new();
  for _ in 0..35 {
    let t = Instant::now();
    app.type_text("id:mica-editor-ime-sink", "K").unwrap();
    keys.push(t.elapsed().as_secs_f64() * 1000.0);
  }
  report("typing", &keys);
  let mut scroll = Vec::new();
  let mut before = rows(&app);
  assert!(
    !before.is_empty(),
    "virtual list did not mount document rows"
  );
  println!("initial_rows={}..{}", before[0], before.last().unwrap());
  let mut delta = if before[0] > 500 { -120.0 } else { 120.0 };
  let mut first = usize::MAX;
  let mut last = 0;
  for _ in 0..80 {
    // Name a child of the actual virtual-list scroll host. The editor surface
    // also contains the overlaid IME and toolbar, which can consume a wheel.
    let row = format!("id:block-row-{}", before[before.len() / 2]);
    let t = Instant::now();
    if let Err(error) = app.scroll(&row, px(delta)) {
      assert!(error.contains("cannot scroll by"), "{error}");
      delta = -delta;
      continue;
    }
    let elapsed = t.elapsed().as_secs_f64() * 1000.0;
    let now = rows(&app);
    if now == before {
      continue;
    }
    first = first.min(*now.first().unwrap());
    last = last.max(*now.last().unwrap());
    scroll.push(elapsed);
    before = now;
    if scroll.len() == 35 {
      break;
    }
  }
  assert_eq!(
    scroll.len(),
    35,
    "insufficient scrolling frames changed the virtualized rows"
  );
  println!("scroll_row_span={first}..{last}");
  report("scroll", &scroll);
}
