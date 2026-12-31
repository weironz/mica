use std::pin::Pin;
use std::task::{Context, Poll, Waker};

use super::refresh_gate::*;
use super::*;

const SRV: &str = "https://mica.example.test";

fn conn_with(access: &str, refresh: &str, uid: &str) -> CloudConnector {
  CloudConnector::new(CloudConfig {
    server_url: SRV.to_string(),
    access_token: Some(access.to_string()),
    email: Some("a@example.test".to_string()),
  })
  .with_refresh_token(Some(refresh.to_string()))
  .with_user_id(Some(uid.to_string()))
}

// #195: a rotation led by a task-local clone must reach the shared
// connector, or its next refresh replays the spent token and the server
// revokes the whole sign-in.
#[test]
fn a_late_request_uses_the_latest_rotation_even_after_the_gate_cache_is_cleared() {
  let mut suspended = conn_with("a0", "r0", "u1");
  let mut shared = suspended.clone();
  let mut leader = shared.clone();
  for (spent, access, refresh) in [("r0", "a1", "r1"), ("r1", "a2", "r2")] {
    leader.apply_rotated_session(access.into(), Some(refresh.into()), None, None, None);
    leader.record_rotation();
    assert!(adopt_rotation(&mut shared, SRV, Some(spent), &leader));
  }
  clear_refresh_gate_for_server(SRV);
  // Poll the production entry point. Catch-up completes without a network call.
  let mut result = Box::pin(refresh_session_single_flight(&mut suspended));
  let mut cx = Context::from_waker(Waker::noop());
  assert_eq!(
    result.as_mut().poll(&mut cx),
    Poll::Ready(Ok(("a2".into(), "r2".into())))
  );
  drop(result);
  assert_eq!(suspended.refresh_token(), Some("r2"));
  let mut relogged = conn_with("b0", "s0", "u1");
  assert!(!adopt_rotation(&mut relogged, SRV, Some("r2"), &leader));
  assert!(!relogged.adopt_latest_rotation());
  assert_eq!(relogged.refresh_token(), Some("s0"));
}

#[test]
fn cookie_gate_isolates_new_logins_while_native_sessions_share_the_same_single_use_token_key() {
  let new_cookie_login = || {
    CloudConnector::new(CloudConfig {
      server_url: SRV.into(),
      access_token: None,
      email: None,
    })
  };
  let a = new_cookie_login();
  assert_eq!(
    RefreshKey::from_connector(&a),
    RefreshKey::from_connector(&a.clone())
  );
  assert_ne!(
    RefreshKey::from_connector(&a),
    RefreshKey::from_connector(&new_cookie_login())
  );
  assert_eq!(
    RefreshKey::from_connector(&conn_with("a", "r", "u")),
    RefreshKey::from_connector(&conn_with("a", "r", "u")),
  );
}

#[test]
fn rotation_updates_only_the_vault_credential_it_spent() {
  let vault = VaultStore::in_memory();
  let r1 = conn_with("a1", "r1", "u1");
  assert!(!persist_rotation_if_owned(&vault, SRV, "r0", &r1));
  vault
    .save_server_credential_full(SRV, "a@example.test", "u1", "a0", "r0")
    .unwrap();
  assert!(persist_rotation_if_owned(&vault, SRV, "r0", &r1));
  assert!(!persist_rotation_if_owned(
    &vault,
    SRV,
    "r1",
    &conn_with("b1", "s1", "u2")
  ));
  assert!(persist_rotation_if_owned(
    &vault,
    SRV,
    "r1",
    &conn_with("a2", "r2", "u1")
  ));
  assert!(!persist_rotation_if_owned(&vault, SRV, "r0", &r1));
  assert_eq!(vault.saved_server_credential_record(SRV).unwrap().3, "r2");
}

#[test]
fn canonicalize_cloud_url_adds_scheme_and_strips_slash() {
  assert_eq!(
    canonicalize_cloud_url("mica.cloudcele.com/"),
    "https://mica.cloudcele.com"
  );
  assert_eq!(
    canonicalize_cloud_url("https://mica.cloudcele.com///"),
    "https://mica.cloudcele.com"
  );
  assert_eq!(
    canonicalize_cloud_url("127.0.0.1:8080/"),
    "http://127.0.0.1:8080"
  );
  assert_eq!(
    canonicalize_cloud_url("localhost:3000"),
    "http://localhost:3000"
  );
}

#[test]
fn origin_classification_separates_local_and_cloud() {
  assert!(!is_cloud_origin("local"));
  assert!(!is_cloud_origin("local://1234"));
  assert!(!is_cloud_origin(""));
  assert!(is_cloud_origin("https://mica.cloudcele.com"));
  assert!(is_cloud_origin("http://127.0.0.1:8080"));
}

#[test]
fn refresh_gate_deduplicates_in_flight_caches_rotation_and_wakes_on_cancel() {
  use std::task::{RawWaker, RawWakerVTable};
  fn noop_waker() -> Waker {
    unsafe fn clone(_: *const ()) -> RawWaker {
      RawWaker::new(std::ptr::null(), &VTABLE)
    }
    unsafe fn noop(_: *const ()) {}
    static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
    unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) }
  }

  let gate = Rc::new(RefCell::new(RefreshGate::default()));
  let key = RefreshKey {
    server_url: "https://mica.example.com".to_string(),
    token_key: "rt_1".to_string(),
  };

  // 1. First caller becomes leader; second becomes waiter.
  let leader = match RefreshGate::acquire(&gate, key.clone(), 1000) {
    RefreshAcquire::Leader(g) => g,
    _ => panic!("first caller must be leader"),
  };
  let mut waiter = match RefreshGate::acquire(&gate, key.clone(), 1005) {
    RefreshAcquire::Wait(f) => f,
    _ => panic!("concurrent caller must wait"),
  };
  let w = noop_waker();
  let mut cx = Context::from_waker(&w);
  assert!(Pin::new(&mut waiter).poll(&mut cx).is_pending());

  // Leader completes -> waiter receives rotated tokens & subsequent stale caller hits cache.
  let rot = RotatedSession {
    access_token: "jwt_2".to_string(),
    refresh_token: Some("rt_2".to_string()),
    user_id: Some("u1".to_string()),
    display_name: Some("Will".to_string()),
    email: Some("w@example.com".to_string()),
  };
  leader.complete(Ok(rot.clone()));
  match Pin::new(&mut waiter).poll(&mut cx) {
    Poll::Ready(Ok(got)) => assert_eq!(got, rot),
    other => panic!("expected Ready(Ok), got {other:?}"),
  }
  match RefreshGate::acquire(&gate, key.clone(), 1050) {
    RefreshAcquire::Cached(got) => assert_eq!(got, rot),
    _ => panic!("late sibling with stale rt_1 must hit completed cache"),
  }

  // 2. Explicit clear_server drops cached rotation.
  gate.borrow_mut().clear_server("https://mica.example.com/");
  let leader2 = match RefreshGate::acquire(&gate, key.clone(), 2000) {
    RefreshAcquire::Leader(g) => g,
    _ => panic!("cleared server must acquire fresh leader"),
  };
  let mut waiter2 = match RefreshGate::acquire(&gate, key.clone(), 2001) {
    RefreshAcquire::Wait(f) => f,
    _ => panic!("second waiter must wait"),
  };

  // 3. RAII Drop guard: dropping leader mid-flight wakes waiters with Err (no hang).
  drop(leader2);
  match Pin::new(&mut waiter2).poll(&mut cx) {
    Poll::Ready(Err(msg)) => assert!(msg.contains("cancelled"), "msg={msg}"),
    other => panic!("expected Ready(Err(cancelled)), got {other:?}"),
  }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn concurrent_401_burst_issues_single_refresh_without_triggering_reuse_revocation() {
  use std::io::{Read, Write};
  use std::net::TcpListener;
  use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
  };

  let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock auth server");
  let addr = listener.local_addr().unwrap();
  let refresh_calls = Arc::new(AtomicUsize::new(0));
  let refresh_calls_srv = Arc::clone(&refresh_calls);

  let server_thread = std::thread::spawn(move || {
    // Handle 6 initial 401s + 1 refresh + 6 retried 200s = 13 requests max.
    for _ in 0..20 {
      let Ok((mut stream, _)) = listener.accept() else {
        break;
      };
      let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
      let mut buf = [0u8; 4096];
      let n = stream.read(&mut buf).unwrap_or(0);
      if n == 0 {
        continue;
      }
      let req = String::from_utf8_lossy(&buf[..n]);
      let first_line = req.lines().next().unwrap_or("");
      let (status, body) = if first_line.starts_with("POST /api/auth/refresh") {
        let prev = refresh_calls_srv.fetch_add(1, Ordering::SeqCst);
        if prev == 0 {
          // Delay slightly so all concurrent 401 callers pile onto the in-flight slot.
          std::thread::sleep(std::time::Duration::from_millis(60));
          (
            "200 OK",
            r#"{"access_token":"jwt-fresh","token_type":"Bearer","expires_at":"2099-01-01T00:00:00Z","refresh_token":"rt-fresh","user":{"id":"00000000-0000-4000-8000-000000000001","email":"u@mica.dev","display_name":"Will","created_at":"2026-01-01T00:00:00Z"}}"#,
          )
        } else {
          // Strict server-side single-use refresh token reuse detection!
          (
            "401 Unauthorized",
            r#"{"error":"refresh token reused - family revoked"}"#,
          )
        }
      } else if req
        .to_ascii_lowercase()
        .contains("authorization: bearer jwt-fresh")
      {
        ("200 OK", r#"{"markdown":"fresh content"}"#)
      } else {
        ("401 Unauthorized", r#"{"error":"access token expired"}"#)
      };
      let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
      );
      let _ = stream.write_all(resp.as_bytes());
    }
  });

  let base_url = format!("http://{addr}");
  clear_refresh_gate_for_server(&base_url);
  let stale_conn = CloudConnector::new(CloudConfig {
    server_url: base_url.clone(),
    access_token: Some("jwt-expired".to_string()),
    email: Some("u@mica.dev".to_string()),
  })
  .with_refresh_token(Some("rt-single-use".to_string()));

  let ws_id = Uuid::new_v4();
  let doc_id = Uuid::new_v4();

  type FetchOutcome = Result<(String, Option<(String, String)>), String>;
  type FetchFuture = Pin<Box<dyn Future<Output = FetchOutcome>>>;

  // Drive 6 concurrent `with_auto_refresh` tasks on a minimal single-threaded
  // executor (matching NSH's UI async runtime).
  let mut futs: Vec<FetchFuture> = (0..6)
    .map(|_| {
      let mut c = stale_conn.clone();
      Box::pin(async move {
        with_auto_refresh(&mut c, move |cc| async move {
          cc.fetch_document_markdown(ws_id, doc_id).await
        })
        .await
      }) as FetchFuture
    })
    .collect();

  use std::task::{RawWaker, RawWakerVTable};
  fn noop_waker() -> Waker {
    unsafe fn clone(_: *const ()) -> RawWaker {
      RawWaker::new(std::ptr::null(), &VTABLE)
    }
    unsafe fn noop(_: *const ()) {}
    static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
    unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) }
  }
  let waker = noop_waker();
  let mut cx = Context::from_waker(&waker);
  let mut results: Vec<Option<FetchOutcome>> = (0..futs.len()).map(|_| None).collect();
  let start = std::time::Instant::now();
  while results.iter().any(Option::is_none) {
    assert!(
      start.elapsed() < std::time::Duration::from_secs(10),
      "concurrent single-flight refresh timed out"
    );
    for (i, fut) in futs.iter_mut().enumerate() {
      if results[i].is_none()
        && let Poll::Ready(res) = fut.as_mut().poll(&mut cx)
      {
        results[i] = Some(res);
      }
    }
    std::thread::sleep(std::time::Duration::from_millis(5));
  }

  assert_eq!(
    refresh_calls.load(Ordering::SeqCst),
    1,
    "6 concurrent 401s must trigger EXACTLY ONE POST /api/auth/refresh"
  );
  for (idx, res) in results.into_iter().enumerate() {
    let (md, rot) = res
      .unwrap()
      .unwrap_or_else(|e| panic!("task {idx} failed: {e}"));
    assert_eq!(md, "fresh content");
    assert_eq!(rot, Some(("jwt-fresh".to_string(), "rt-fresh".to_string())));
  }
  clear_refresh_gate_for_server(&base_url);
  drop(server_thread);
}

#[test]
fn pending_view_ops_defers_refresh_until_all_mutations_finish_and_protects_title() {
  let mut ops = PendingViewOps::default();
  let ws = Uuid::new_v4();
  let vid = Uuid::new_v4();

  // No in-flight ops -> refresh runs immediately.
  assert!(!ops.defer_if_busy("https://mica.example".into(), "cloud".into(), ws));

  // Two overlapping mutations (e.g. rapid delete A + delete B):
  ops.begin_op();
  ops.begin_op();
  assert!(ops.in_flight > 0);
  // Incoming WS `views_changed` after delete A MUST be deferred so delete B doesn't resurrect.
  assert!(ops.defer_if_busy("https://mica.example".into(), "cloud".into(), ws));
  assert!(ops.end_op().is_none(), "still 1 op in flight");
  // Last op finishes -> returns exactly one coalesced follow-up refresh.
  let follow_up = ops.end_op();
  assert_eq!(
    follow_up,
    Some(("https://mica.example".to_string(), "cloud".to_string(), ws))
  );
  assert!(ops.in_flight == 0);

  // Duplicating a page lists the pages itself: only what others did meanwhile counts.
  ops.begin_op();
  let mark = ops.mark();
  assert!(!ops.others_since(mark));
  ops.begin_op();
  assert!(ops.others_since(mark), "a folder is being created");
  assert!(ops.others_since(ops.mark()), "it was already being created");
  ops.end_op();
  assert!(ops.others_since(mark), "it was created meanwhile");
  ops.end_op();

  // A page list requested before or during a change here can miss that change.
  let mark = ops.mark();
  assert!(!ops.changed_since(mark));
  ops.begin_op();
  let during = ops.mark();
  assert!(ops.changed_since(during));
  ops.end_op();
  assert!(ops.changed_since(mark) && ops.changed_since(during));
  assert!(!ops.changed_since(ops.mark()));

  // Pending title rename protects against stale overwrite and only clears when matching committed text.
  ops.set_pending_title(vid, "测试abc标题".to_string());
  assert_eq!(ops.pending_title_for(vid), Some("测试abc标题"));
  ops.clear_pending_title_if_matches(vid, "测试a标题");
  assert_eq!(
    ops.pending_title_for(vid),
    Some("测试abc标题"),
    "older committed rename must not unlock newer in-progress typing"
  );
  ops.clear_pending_title_if_matches(vid, "测试abc标题");
  assert_eq!(ops.pending_title_for(vid), None);

  let a = Uuid::new_v4();
  let b = Uuid::new_v4();
  assert_eq!(dedup_view_ids(vec![a, b, a, b]), vec![a, b]);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn cloud_rename_and_batch_trash_survive_disposed_when_scope_owner() {
  use nsh_core::geometry::{px, size};
  use nsh_engine::EngineConfig;
  use nsh_testing::{Headless, windowed_root};
  use std::io::{Read, Write};
  use std::net::TcpListener;
  use std::sync::{Arc, Mutex};

  let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock view ops server");
  let addr = listener.local_addr().unwrap();
  let recorded_methods: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
  let recorded_srv = Arc::clone(&recorded_methods);
  let view_id = Uuid::new_v4();
  let ws_id = Uuid::new_v4();

  let server_thread = std::thread::spawn(move || {
    for _ in 0..2 {
      let Ok((mut stream, _)) = listener.accept() else {
        break;
      };
      let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
      let mut raw = Vec::new();
      let mut chunk = [0u8; 2048];
      let mut expected_total = None;
      loop {
        match stream.read(&mut chunk) {
          Ok(0) | Err(_) => break,
          Ok(n) => {
            raw.extend_from_slice(&chunk[..n]);
            if expected_total.is_none()
              && let Some(hdr_end) = raw.windows(4).position(|w| w == b"\r\n\r\n")
            {
              let hdr_str = String::from_utf8_lossy(&raw[..hdr_end]);
              let content_len = hdr_str
                .lines()
                .find_map(|line| {
                  let (k, v) = line.split_once(':')?;
                  k.eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse::<usize>().ok())
                    .flatten()
                })
                .unwrap_or(0);
              expected_total = Some(hdr_end + 4 + content_len);
            }
            if expected_total.is_some_and(|need| raw.len() >= need) {
              break;
            }
          }
        }
      }
      if raw.is_empty() {
        continue;
      }
      let req = String::from_utf8_lossy(&raw);
      let first_line = req.lines().next().unwrap_or("").to_string();
      let (status, body) = if first_line.starts_with("PATCH ") {
        (
          "200 OK",
          format!(
            r#"{{"view":{{"id":"{view_id}","workspace_id":"{ws_id}","parent_view_id":null,"object_id":"{view_id}","object_type":"folder","name":"架构归档","icon":null,"position":"0000000010","is_deleted":false,"created_by":"00000000-0000-4000-8000-000000000001","created_at":"2026-11-28T00:00:00Z","updated_at":"2026-11-28T00:00:00Z"}}}}"#
          ),
        )
      } else {
        ("200 OK", r#"{"affected":1,"skipped":[]}"#.to_string())
      };
      recorded_srv.lock().unwrap().push(first_line);
      let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
      );
      let _ = stream.write_all(resp.as_bytes());
      let _ = stream.flush();
    }
  });

  static MOCK_TARGET: std::sync::Mutex<Option<(String, Uuid, Uuid)>> = std::sync::Mutex::new(None);
  *MOCK_TARGET.lock().unwrap() = Some((format!("http://{addr}"), ws_id, view_id));

  #[nsh_core::prelude::component]
  fn DisposedModalCloudOpHarness() -> impl IntoElement {
    let app_owner = Owner::current();
    let modal_open = signal(true);
    let done_count = signal(0usize);
    let (base_url, ws_id, view_id) = MOCK_TARGET
      .lock()
      .unwrap()
      .clone()
      .expect("mock target set");

    view()
      .flex_1()
      .child(text(move || format!("done-{}", done_count.get())))
      .child(when(
        move || modal_open.get(),
        move || {
          let base = base_url.clone();
          nsh_base::button()
            .test_id("trigger-modal-cloud-ops")
            .on_press(move || {
              modal_open.set(false);
              let base_c = base.clone();
              app_owner.run(move || {
                spawn(async move {
                  nsh_core::prelude::next_frame().await;
                  nsh_core::prelude::next_frame().await;
                  let conn = CloudConnector::new(CloudConfig {
                    server_url: base_c,
                    access_token: Some("tok".to_string()),
                    email: Some("w@mica.dev".to_string()),
                  });
                  conn
                    .update_view(ws_id, view_id, "架构归档", None)
                    .await
                    .expect("mock PATCH /views must succeed");
                  conn
                    .batch_trash_views(ws_id, &[view_id])
                    .await
                    .expect("mock POST /views/batch-trash must succeed");
                  done_count.set(2);
                });
              });
            })
            .child(text("提交云端变更"))
        },
      ))
  }

  let mut config = EngineConfig::new(windowed_root::<DisposedModalCloudOpHarness>());
  config.viewport = size(px(400.0), px(300.0));
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:trigger-modal-cloud-ops").unwrap();
  app.press("id:trigger-modal-cloud-ops").unwrap();
  app.wait_for("done-2").unwrap();

  let hits = recorded_methods.lock().unwrap().clone();
  assert!(
    hits
      .iter()
      .any(|h| h.starts_with(&format!("PATCH /api/workspaces/{ws_id}/views/{view_id}"))),
    "expected PATCH folder rename after modal closed, got: {hits:?}"
  );
  assert!(
    hits
      .iter()
      .any(|h| h.starts_with(&format!("POST /api/workspaces/{ws_id}/views/batch-trash"))),
    "expected POST batch-trash after menu closed, got: {hits:?}"
  );
  let _ = server_thread.join();
}

#[test]
fn breadcrumb_folder_resolver_never_falls_back_to_workspace_name() {
  let ws_id = Uuid::new_v4();
  let folder_id = Uuid::new_v4();
  let folder = crate::app_modals::make_view(ws_id, folder_id, "网络", "folder", None, "0000000010");
  let root_page =
    crate::app_modals::make_view(ws_id, Uuid::new_v4(), "根页面", "page", None, "0000000020");
  let nested_page = crate::app_modals::make_view(
    ws_id,
    Uuid::new_v4(),
    "VPN 配置",
    "page",
    Some(folder_id),
    "0000000030",
  );

  let empty_tree = PageTreeModel::new(Vec::new());
  assert_eq!(
    crate::app_modals::resolve_parent_folder_name(&empty_tree, root_page.object_id),
    None
  );

  let root_only_tree = PageTreeModel::new(vec![folder.clone(), root_page.clone()]);
  assert_eq!(
    crate::app_modals::resolve_parent_folder_name(&root_only_tree, root_page.object_id),
    None,
    "root-level page must not inherit unrelated workspace folder name"
  );

  let nested_tree = PageTreeModel::new(vec![folder, root_page, nested_page.clone()]);
  assert_eq!(
    crate::app_modals::resolve_parent_folder_name(&nested_tree, nested_page.object_id).as_deref(),
    Some("网络")
  );
}
