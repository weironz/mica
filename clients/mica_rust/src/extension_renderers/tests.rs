use nsh_core::geometry::{px, size};
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, windowed_root};
use std::sync::Mutex;
use std::task::{Poll, Waker};
use uuid::Uuid;

static CALLS: Mutex<Vec<(String, String, u64)>> = Mutex::new(Vec::new());
pub(super) fn record(id: &str, source: &str, structure_revision: u64) {
  CALLS
    .lock()
    .unwrap()
    .push((id.into(), source.into(), structure_revision));
}

// Hold one actual guest reply after execution so the editor can change while
// it is in flight. Released or unmounted cells must never publish that reply.
struct HeldReply {
  block: String,
  waiter: Option<Waker>,
}
static HELD: Mutex<Option<HeldReply>> = Mutex::new(None);

pub(super) async fn delay_delivery(id: &str, on_hold: impl Fn()) -> bool {
  let mut selected = false;
  std::future::poll_fn(|cx| {
    let mut held = HELD.lock().unwrap();
    if let Some(reply) = held
      .as_mut()
      .filter(|reply| reply.block == id && (selected || reply.waiter.is_none()))
    {
      if !selected {
        selected = true;
        on_hold();
      }
      reply.waiter = Some(cx.waker().clone());
      Poll::Pending
    } else {
      Poll::Ready(selected)
    }
  })
  .await
}

fn hold_next_reply(app: &mut Headless, block: &str, toggle: &str) {
  *HELD.lock().unwrap() = Some(HeldReply {
    block: block.to_owned(),
    waiter: None,
  });
  app.press(toggle).unwrap();
  app.press(toggle).unwrap();
  app.wait_for("测试已挂起时间线回送").unwrap();
}

fn release_stale_reply() {
  let held = HELD.lock().unwrap().take().unwrap();
  held.waiter.unwrap().wake();
}

fn windows_app_with_timeline(path: &std::path::Path) -> Headless {
  let mut config = EngineConfig::new(windowed_root::<crate::MicaAppInMemory>());
  config.viewport = size(px(1280.), px(820.));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  let package = path.join("timeline.micaext");
  std::fs::write(
    &package,
    include_bytes!("../../../../examples/extensions/timeline.micaext"),
  )
  .unwrap();
  app.wait_for("id:open-settings-btn").unwrap();
  app.press("id:open-settings-btn").unwrap();
  app.press("id:settings-tab-extensions").unwrap();
  app.wait_for("尚未安装扩展").unwrap();
  app.on_pick_paths(vec![package]).unwrap();
  app.press("id:extension-import").unwrap();
  app.wait_for("example.timeline · 已停用").unwrap();
  app.press("id:extension-toggle-example.timeline").unwrap();
  app.wait_for("example.timeline · 已启用").unwrap();
  app.press("id:settings-close-btn").unwrap();
  app
}

#[test]
fn timeline_updates_only_its_visible_cell_and_falls_back_to_source() {
  let marker = "MICA_TIMELINE_PROFILE";
  let Ok(path) = std::env::var(marker) else {
    let path = std::env::temp_dir().join(format!("mica-timeline-{}", Uuid::new_v4()));
    std::fs::create_dir(&path).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
      .args([
        "timeline_updates_only_its_visible_cell_and_falls_back_to_source",
        "--nocapture",
      ])
      .env(marker, &path)
      .env("MICA_DATA_DIR", &path)
      .output()
      .unwrap();
    std::fs::remove_dir_all(&path).unwrap();
    for line in String::from_utf8_lossy(&output.stderr)
      .lines()
      .filter(|line| line.starts_with("timeline:"))
    {
      eprintln!("{line}");
    }
    assert!(
      output.status.success(),
      "{}\n{}",
      String::from_utf8_lossy(&output.stdout),
      String::from_utf8_lossy(&output.stderr)
    );
    return;
  };
  let mut app = windows_app_with_timeline(std::path::Path::new(&path));
  app.press("id:new-page-btn").unwrap();
  app.wait_for("新页面").unwrap();
  let mut md = String::from("普通段落\n\n```mica-example-timeline-events\n周日 | 远处\n```");
  for i in 0..80 {
    md.push_str(&format!("\n\n第 {i} 段笔记"));
  }
  // Paste leaves the viewport at the end of the document.
  md.push_str("\n\n```mica-example-timeline-events\n周五 | 交流\n```\n\n```mica-example-timeline-events\n周六 | 漫步\n```");
  let mut paste = nsh_core::PasteEvent::default();
  paste.text = md;
  app.paste("id:mica-editor-ime-sink", &paste).unwrap();
  app.wait_for("周五 · 交流").unwrap();
  app.wait_for("周六 · 漫步").unwrap();
  let before = CALLS.lock().unwrap().clone();
  let (id, _, structure_revision) = before
    .iter()
    .find(|(_, s, _)| s.trim_end() == "周五 | 交流")
    .unwrap()
    .clone();
  let toggle = format!("id:extension-renderer-toggle-{id}");
  app.press(&toggle).unwrap();
  app.press("id:code-block-editor").unwrap();
  app.press_key("end").unwrap();
  app.type_text("id:mica-editor-ime-sink", "心得").unwrap();
  app.press(&toggle).unwrap();
  app.wait_for("周五 · 交流心得").unwrap();
  let after = CALLS.lock().unwrap().clone();
  assert!(after.len() > before.len());
  assert!(
    after[before.len()..]
      .iter()
      .all(|(block, _, rev)| block == &id && *rev == structure_revision),
    "other visible or offscreen blocks reran: {:?}",
    &after[before.len()..]
  );
  eprintln!(
    "timeline: 80 prose paragraphs, edited one cell, {} additional call(s)",
    after.len() - before.len()
  );
  app.press(&toggle).unwrap();
  app.press("id:code-block-editor").unwrap();
  app.press_key("end").unwrap();
  app.press_key("enter").unwrap();
  app
    .type_text("id:mica-editor-ime-sink", "格式有误")
    .unwrap();
  app.press(&toggle).unwrap();
  app.wait_for("第 2 行需要日期 | 事件").unwrap();
  app.wait_for("周六 · 漫步").unwrap();
  hold_next_reply(&mut app, &id, &toggle);
  app.press("id:open-settings-btn").unwrap();
  app.press("id:settings-tab-appearance").unwrap();
  app.press("id:theme-dark").unwrap();
  app.press("id:settings-close-btn").unwrap();
  release_stale_reply();
  app.wait_for("第 2 行需要日期 | 事件").unwrap();

  hold_next_reply(&mut app, &id, &toggle);
  app.press("id:open-settings-btn").unwrap();
  app.press("id:settings-tab-extensions").unwrap();
  let package = std::path::Path::new(&path).join("timeline.micaext");
  let mut updated: serde_json::Value =
    serde_json::from_slice(&std::fs::read(&package).unwrap()).unwrap();
  let manifest = updated["manifest"]
    .as_str()
    .unwrap()
    .replace("1.0.0", "1.0.1");
  updated["manifest_sha256"] = mica_client::sha256_hex(manifest.as_bytes()).into();
  updated["manifest"] = manifest.into();
  std::fs::write(&package, serde_json::to_vec(&updated).unwrap()).unwrap();
  app.wait_for("example.timeline · 已启用").unwrap();
  app.on_pick_paths(vec![package]).unwrap();
  app.wait_for("id:extension-import").unwrap();
  app.press("id:extension-import").unwrap();
  app.wait_for("example.timeline · 已停用").unwrap();
  app.press("id:settings-close-btn").unwrap();
  release_stale_reply();
  app.wait_for("id:code-block-editor").unwrap();
  app
    .wait_for_gone(&toggle, std::time::Duration::from_secs(2))
    .unwrap();
  app
    .wait_for_gone("第 2 行需要日期 | 事件", std::time::Duration::from_secs(2))
    .unwrap();
  app.press("id:open-settings-btn").unwrap();
  app.press("id:settings-tab-extensions").unwrap();
  app
    .wait_for("id:extension-toggle-example.timeline")
    .unwrap();
  app.press("id:extension-toggle-example.timeline").unwrap();
  app.wait_for("example.timeline · 已启用").unwrap();
  app.press("id:settings-close-btn").unwrap();
  app.wait_for("第 2 行需要日期 | 事件").unwrap();
  hold_next_reply(&mut app, &id, &toggle);
  app.press("id:new-page-btn").unwrap();
  app
    .wait_for_gone(&toggle, std::time::Duration::from_secs(2))
    .unwrap();
  release_stale_reply();
  app.wait_for("id:mica-editor-ime-sink").unwrap();
  assert!(!app.screen().texts().contains(&"测试检测到已失效的回送"));
}

/// Driven by e2e/extension_timeline.mjs with a disposable API account.
#[test]
#[ignore = "requires PostgreSQL, a running API, a second Chromium client and a disposable account"]
fn live_timeline_receives_web_edit_and_uninstalls() {
  let path = std::path::PathBuf::from(std::env::var_os("MICA_DATA_DIR").unwrap());
  let account: serde_json::Value = serde_json::from_slice(
    &std::fs::read(std::env::var_os("MICA_TIMELINE_ACCOUNT").unwrap()).unwrap(),
  )
  .unwrap();
  let name = std::env::var("MICA_TIMELINE_PAGE").unwrap();
  let mut app = windows_app_with_timeline(&path);
  app.press("id:account-menu-btn").unwrap();
  app.press("id:account-switch-world-btn").unwrap();
  app.press("id:world-add-server-btn").unwrap();
  app
    .type_text(
      "id:world-add-server-input",
      account["base"].as_str().unwrap(),
    )
    .unwrap();
  app.press("id:world-add-server-confirm").unwrap();
  app.wait_for("id:world-auth-email").unwrap();
  app
    .type_text("id:world-auth-email", account["email"].as_str().unwrap())
    .unwrap();
  app
    .type_text(
      "id:world-auth-password",
      account["password"].as_str().unwrap(),
    )
    .unwrap();
  app.press("id:world-auth-submit").unwrap();
  let limit = std::time::Duration::from_secs(60);
  app.wait_for_within(&name, limit).unwrap();
  app.press(&name).unwrap();
  app.wait_for_within("2030-01-01 · 春季书会", limit).unwrap();
  std::fs::write(path.join("windows-ready"), []).unwrap();
  app
    .wait_for_within("2030-01-01 · 春季书会确认", limit)
    .unwrap();
  app.press("id:open-settings-btn").unwrap();
  app.press("id:settings-tab-extensions").unwrap();
  app
    .wait_for("id:extension-remove-example.timeline")
    .unwrap();
  app.press("id:extension-remove-example.timeline").unwrap();
  app.press("id:extension-uninstall-keep").unwrap();
  app.wait_for("尚未安装扩展").unwrap();
  app.press("id:settings-close-btn").unwrap();
  app.wait_for("id:code-block-editor").unwrap();
  app
    .wait_until("edited source remains after uninstall", limit, |screen| {
      screen.texts().join("").contains("春季书会确认")
    })
    .unwrap();
}
