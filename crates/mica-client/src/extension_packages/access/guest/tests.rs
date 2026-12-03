use super::*;
use crate::extension_packages::tests::{Temp, run};
use crate::{ClaimTracker, WorldOrigin};
use base64::Engine as _;
use mica_plugin_protocol::wire::{Appearance, CommandRequest};
use serde_json::json;

const GUEST: &[u8] = include_bytes!(concat!(
  env!("CARGO_MANIFEST_DIR"),
  "/../../contracts/plugins/v1/runtime/guest.wasm"
));
const PACKAGE: &str = "example.probe";
const RENDERER: &str = "mica-example-probe-timeline";

fn setup() -> (Temp, PackageStore, SessionAccess, AccessTarget) {
  let root = Temp::new();
  let store = run(PackageStore::open_at(&root.0)).unwrap();
  let manifest = format!(
    "id='{PACKAGE}'\nname='Probe'\nversion='1.0.0'\napi_version=1\nmodule='p.wasm'\n[[renderers]]\nfence='{RENDERER}'\n[[commands]]\nid='draft'\nentrypoints=['palette']\npermissions=['editor.selection.read']\n[[views]]\nid='calendar'\nplacement='tab'\npermissions=['pages.metadata.read']\n"
  );
  let raw = json!({"manifest_sha256":crate::sha256_hex(manifest.as_bytes()),"manifest":manifest,"resources":{"p.wasm":{"base64":base64::engine::general_purpose::STANDARD.encode(GUEST),"sha256":crate::sha256_hex(GUEST)}}});
  run(store.install(&raw.to_string())).unwrap();
  run(store.set_enabled(PACKAGE, true)).unwrap();
  let workspace = Uuid::new_v4();
  let claim = ClaimTracker::new(WorldOrigin::Local).switch_workspace(Some(workspace));
  let access = SessionAccess::new(super::super::AccessContext::local(workspace), claim).unwrap();
  (root, store, access, AccessTarget::workspace(workspace))
}

fn render() -> GuestInput {
  GuestInput::Render(RenderRequest {
    fence: RENDERER.into(),
    source: "today".into(),
    width_px: 280,
    appearance: Appearance::Light,
    colors: Default::default(),
  })
}

#[test]
fn catalog_recovery_stops_real_renderer_and_resumes_only_after_explicit_enable() {
  let (_root, store, access, target) = setup();
  let view = access.open_view().unwrap();
  let call = || GuestCall {
    package: PACKAGE,
    contribution: RENDERER,
    view: Some(view.id()),
    target: &target,
    input: render(),
  };
  assert!(run(access.run_guest(&store, call())).is_ok());
  run(store.set_execution_disabled(true)).unwrap();
  let result = run(access.run_guest(&store, call()));
  assert!(matches!(result, Err(ref error) if error.contains("全局停用")));
  assert!(run(store.list()).unwrap()[0].enabled);
  run(store.set_execution_disabled(false)).unwrap();
  assert!(run(access.run_guest(&store, call())).is_ok());
}

#[test]
fn installed_renderer_runs_v1_abi_and_rejects_delivery_after_close() {
  let (_root, store, access, target) = setup();
  let view = access.open_view().unwrap();
  let call = || GuestCall {
    package: PACKAGE,
    contribution: RENDERER,
    view: Some(view.id()),
    target: &target,
    input: render(),
  };
  let out = access
    .take_guest_result(run(access.run_guest(&store, call())).unwrap())
    .unwrap();
  assert!(
    matches!(out,GuestOutput::Render(RenderResult::View {root}) if matches!(root.as_node(),ViewNode::Text{text} if text=="preview"))
  );
  let reply = run(access.run_guest(&store, call())).unwrap();
  drop(view);
  assert!(access.take_guest_result(reply).is_err());
}

#[test]
fn a_renderer_cannot_receive_a_command_or_read_ungranted_data() {
  let (_root, store, access, target) = setup();
  let with_selection = || {
    GuestInput::Command(CommandRequest {
      command: "draft".into(),
      target: None,
      selection_markdown: Some("private".into()),
      page_markdown: None,
      folder: None,
      fields: Default::default(),
    })
  };
  for contribution in [RENDERER, "draft"] {
    let result = run(access.run_guest(
      &store,
      GuestCall {
        package: PACKAGE,
        contribution,
        view: None,
        target: &target,
        input: with_selection(),
      },
    ));
    assert!(matches!(result,Err(e) if e.contains("权限")));
  }
  let wrong = run(access.run_guest(
    &store,
    GuestCall {
      package: PACKAGE,
      contribution: "draft",
      view: None,
      target: &target,
      input: render(),
    },
  ));
  assert!(matches!(wrong,Err(e) if e.contains("类型")));
}

#[test]
fn installed_view_and_command_decode_their_own_results_and_respect_revocation() {
  let (_root, store, access, target) = setup();
  let mount = access.open_view().unwrap();
  let package = run(store.list()).unwrap().pop().unwrap();
  let call = |id, input| {
    run(access.run_guest(
      &store,
      GuestCall {
        package: PACKAGE,
        contribution: id,
        target: &target,
        view: Some(mount.id()),
        input,
      },
    ))
    .unwrap()
  };
  let view = call("calendar", GuestInput::View(ViewRequest::default()));
  assert!(
    matches!(access.take_guest_result(view),Ok(GuestOutput::View(ViewNode::Text { text })) if text == "v1")
  );
  let permission = Permission::EditorSelectionRead;
  run(access.grant(
    &store,
    &package,
    "draft",
    permission,
    super::super::FolderScope::Workspace,
  ))
  .unwrap();
  let command = || {
    GuestInput::Command(CommandRequest {
      command: "draft".into(),
      target: None,
      selection_markdown: Some("选区".into()),
      page_markdown: None,
      folder: None,
      fields: Default::default(),
    })
  };
  let reply = call("draft", command());
  assert!(matches!(
    access.take_guest_result(reply),
    Ok(GuestOutput::Command(CommandResult::Cancelled))
  ));
  let delayed = call("draft", command());
  run(access.revoke(&store, PACKAGE, "draft", permission)).unwrap();
  assert!(access.take_guest_result(delayed).is_err());
}

#[test]
fn guest_failure_is_scoped_to_one_instance_and_memory_is_limited() {
  for input in [b"trap".as_slice(), b"oversize", b"invalid-pointer"] {
    assert!(windows::execute(GUEST, input, || Ok(())).is_err());
  }
  assert_eq!(
    windows::execute(GUEST, b"grow", || Ok(())).unwrap(),
    b"denied"
  );
  let bytes = windows::execute(GUEST, b"invalid-json", || Ok(())).unwrap();
  assert!(render().decode(&bytes).is_err());
}

#[test]
fn guest_cannot_import_or_exhaust_compute_and_cancellation_reaches_worker() {
  // Valid module importing only env.x, of type ()->().
  let import = b"\0asm\x01\0\0\0\x01\x04\x01\x60\0\0\x02\x09\x01\x03env\x01x\0\0";
  assert!(
    windows::execute(import, b"", || Ok(()))
      .unwrap_err()
      .contains("导入")
  );
  let start = b"\0asm\x01\0\0\0\x01\x04\x01\x60\0\0\x03\x02\x01\0\x08\x01\0\x0a\x04\x01\x02\0\x0b";
  assert!(
    windows::execute(start, b"", || Ok(()))
      .unwrap_err()
      .contains("start")
  );
  assert!(
    windows::execute(b"\0asm\x01\0\0\0", b"", || Ok(()))
      .unwrap_err()
      .contains("memory")
  );
  let no_yield = windows::execute(GUEST, b"loop", || Ok(())).unwrap_err();
  assert!(no_yield.contains("限额") || no_yield.contains("超时"));
  // Cancellation is observed between slices, even when the guest never returns.
  let steps = std::cell::Cell::new(0usize);
  let stopped = windows::execute(GUEST, b"loop", || {
    steps.set(steps.get() + 1);
    if steps.get() >= 12 {
      Err("cancel-requested".into())
    } else {
      Ok(())
    }
  });
  assert_eq!(stopped.unwrap_err(), "cancel-requested");
}

#[test]
fn closing_a_live_mount_interrupts_an_active_worker_while_editor_accepts_input() {
  use mica_editor::{EditorCommand, EditorSession, PasteInput};
  use std::{
    future::Future,
    sync::mpsc,
    task::{Context, Waker},
    time::Duration,
  };
  let (_root, store, access, _target) = setup();
  let package = run(store.list()).unwrap().pop().unwrap();
  let mount = access.open_view().unwrap();
  let permission = Permission::EditorSelectionRead;
  run(access.grant(
    &store,
    &package,
    "draft",
    permission,
    super::super::FolderScope::Workspace,
  ))
  .unwrap();
  let call = run(access.begin(&store, PACKAGE, "draft", permission, Some(mount.id()))).unwrap();
  let cancel = call.cancellation();
  let (entered, ready) = mpsc::channel();
  let (proceed, released) = mpsc::channel();
  let steps = std::cell::Cell::new(0usize);
  let mut worker = Box::pin(execute(GUEST.to_vec(), b"loop".to_vec(), move || {
    steps.set(steps.get() + 1);
    if steps.get() == 12 {
      entered.send(()).unwrap();
      released.recv_timeout(Duration::from_secs(10)).unwrap();
    }
    cancel.check()
  }));
  assert!(
    worker
      .as_mut()
      .poll(&mut Context::from_waker(Waker::noop()))
      .is_pending()
  );
  ready.recv_timeout(Duration::from_secs(10)).unwrap();
  let mut editor = EditorSession::from_markdown("");
  editor.dispatch(EditorCommand::Paste {
    input: PasteInput::Markdown {
      markdown: "正在编辑".into(),
      plain: "正在编辑".into(),
      rich: true,
    },
  });
  assert_eq!(editor.blocks()[0].text, "正在编辑");
  drop(mount);
  proceed.send(()).unwrap();
  assert!(run(worker).unwrap_err().contains("取消"));
  assert_eq!(
    run(execute(GUEST.to_vec(), b"grow".to_vec(), || Ok(()))).unwrap(),
    b"denied"
  );
}

#[test]
fn guest_messages_are_bounded_and_views_have_depth_and_node_limits() {
  assert!(serialize_bounded(&"x".repeat(MAX_MESSAGE_BYTES)).is_err());
  let text = || ViewNode::Text { text: "x".into() };
  let mut deep = text();
  for _ in 0..17 {
    deep = ViewNode::Column {
      children: vec![deep],
    };
  }
  assert!(check_tree(&deep).is_err());
  let request = GuestInput::View(ViewRequest::default());
  let oversized = ViewNode::List {
    children: (0..2048).map(|_| text()).collect(),
  };
  let reply = serde_json::to_vec(&oversized).unwrap();
  assert!(matches!(request.decode(&reply), Err(error) if error.contains("组件数")));
  assert!(matches!(
    request.decode(br#"{"type":"text","text":"ok"}"#),
    Ok(GuestOutput::View(_))
  ));
}

// Manual measurement alongside the release-engine probe. Keep timing out of the gate:
// cold Windows scheduling is noisy when the client and server are compiling.
#[test]
#[ignore = "Windows installed guest measurement"]
fn measure_installed_guest_and_idle_worker() {
  use std::time::Instant;
  let (_root, store, access, target) = setup();
  let mut idle = Vec::new();
  let mut guest = Vec::new();
  for _ in 0..15 {
    let started = Instant::now();
    std::thread::spawn(|| ()).join().unwrap();
    idle.push(started.elapsed().as_micros());
    let started = Instant::now();
    let reply = run(access.run_guest(
      &store,
      GuestCall {
        package: PACKAGE,
        contribution: RENDERER,
        view: None,
        target: &target,
        input: render(),
      },
    ))
    .unwrap();
    assert!(matches!(
      access.take_guest_result(reply),
      Ok(GuestOutput::Render(_))
    ));
    guest.push(started.elapsed().as_micros());
  }
  println!("idle_thread_us = {idle:?}\ninstalled_render_us = {guest:?}");
}
