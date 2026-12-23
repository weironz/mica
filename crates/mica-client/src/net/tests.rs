use super::*;
#[cfg(not(target_arch = "wasm32"))]
use std::{
  io::{Read, Write},
  net::TcpListener,
  thread,
};

#[cfg(not(target_arch = "wasm32"))]
fn mock_conn(
  status: &'static str,
  body: &str,
  authed: bool,
) -> (CloudConnector, String, thread::JoinHandle<String>) {
  let body = body.to_string();
  let listener = TcpListener::bind("127.0.0.1:0").expect("bind localhost");
  let addr = listener.local_addr().unwrap();
  let handle = thread::spawn(move || {
    let (mut stream, _) = listener.accept().unwrap();
    let (mut raw, mut buf, mut hdr_end, mut clen, mut chunked) =
      (Vec::new(), [0u8; 4096], None, 0usize, false);
    loop {
      let n = stream.read(&mut buf).unwrap_or(0);
      if n == 0 {
        break;
      }
      raw.extend_from_slice(&buf[..n]);
      if hdr_end.is_none()
        && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
      {
        hdr_end = Some(pos + 4);
        for line in String::from_utf8_lossy(&raw[..pos + 4]).lines() {
          if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
              clen = v.trim().parse().unwrap_or(0);
            } else if k.eq_ignore_ascii_case("transfer-encoding")
              && v.to_ascii_lowercase().contains("chunked")
            {
              chunked = true;
            }
          }
        }
      }
      if let Some(end) = hdr_end {
        if chunked {
          if raw[end..].windows(5).any(|w| w == b"0\r\n\r\n") {
            break;
          }
        } else if raw.len() >= end + clen {
          break;
        }
      }
    }
    let resp = format!(
      "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
      body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
    String::from_utf8_lossy(&raw).to_string()
  });
  let url = format!("http://{addr}");
  let conn = CloudConnector::new(CloudConfig {
    server_url: url.clone(),
    access_token: authed.then(|| "jwt".to_string()),
    email: authed.then(|| "a@mica.dev".to_string()),
  });
  (conn, url, handle)
}

#[test]
fn auth_status_is_read_from_the_transport_error_and_not_the_request_path() {
  let path = "GET /api/workspaces/401abc-403bad/board failed: ";
  assert!(!CloudConnector::is_unauthorized_error(&format!(
    "{path}connection reset"
  )));
  assert!(CloudConnector::is_unauthorized_error(&format!(
    "{path}http status: 401"
  )));
  assert!(CloudConnector::is_unauthorized_error(&format!(
    "{path}HTTP 401: login required"
  )));
  assert_eq!(
    CloudConnector::error_http_status(&format!("{path}HTTP 403: request failed: HTTP 401")),
    Some(403)
  );
  assert!(CloudConnector::is_unauthorized_error(
    "HTTP error: 401 Unauthorized"
  ));
  assert!(!CloudConnector::is_unauthorized_error("HTTP 4010"));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn ws_upgrade_and_expiry_close_refresh_only_the_mica_session() {
  use crate::ws_transport::{self, WsEvent};

  for (status, should_refresh) in [("401 Unauthorized", true), ("403 Forbidden", false)] {
    let (_, origin, server) = mock_conn(status, "", false);
    let (_socket, mut rx) = ws_transport::connect(
      &ws_transport::http_to_ws_url(&origin, "/ws/workspaces/401abc/views"),
      Some("expired"),
    );
    let event = block_on_test(rx.recv()).expect("upgrade response");
    assert!(matches!(event, WsEvent::Error(_)), "{event:?}");
    assert_eq!(
      event.requires_session_refresh(),
      should_refresh,
      "{event:?}"
    );
    server.join().unwrap();
  }
  assert!(WsEvent::Closed(4401, "token expired".into()).requires_session_refresh());
  assert!(!WsEvent::Closed(4403, "no longer a member".into()).requires_session_refresh());
  assert!(!WsEvent::Closed(1006, "network error".into()).requires_session_refresh());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn ai_endpoint_auth_response_is_distinct_from_upstream_provider_auth_errors() {
  for (status, should_refresh) in [("401 Unauthorized", true), ("502 Bad Gateway", false)] {
    let (conn, _, server) = mock_conn(status, r#"{"error":"AI provider error: HTTP 401"}"#, true);
    let err = block_on_test(conn.stream_ai_prompt("", "test")).unwrap_err();
    assert_eq!(
      CloudConnector::is_unauthorized_error(&err),
      should_refresh,
      "{err}"
    );
    server.join().unwrap();
  }
  assert!(!CloudConnector::is_unauthorized_error(
    "AI request unavailable: POST /api/ai/complete failed: HTTP 502: AI provider error: HTTP 401 Unauthorized"
  ));
  assert!(!CloudConnector::is_unauthorized_error(
    "AI provider error: HTTP 401 Unauthorized"
  ));
}

#[test]
fn local_defaults_and_phase_labels() {
  let mut conn = CloudConnector::new(CloudConfig {
    server_url: "https://notes.example.com/".into(),
    access_token: None,
    email: None,
  });
  assert_eq!(conn.server_url(), "https://notes.example.com");
  assert!(!conn.is_authenticated());
  assert_eq!(
    (
      conn.account_label().as_str(),
      conn.sync_phase_label().as_str()
    ),
    ("Local Vault", "Local Only")
  );
  assert_eq!(conn.claims().capture().origin, WorldOrigin::Local);
  conn.set_sync_phase(SyncPhase::Synced);
  assert_eq!(conn.sync_phase_label(), "Local Only");
}

#[test]
fn authenticated_config_and_logout_advance_claims() {
  let mut conn = CloudConnector::new(CloudConfig {
    server_url: "https://cloud.mica.test/".into(),
    access_token: Some("tok-123".into()),
    email: Some("dev@mica.test".into()),
  });
  assert!(conn.is_authenticated());
  assert_eq!(
    (
      conn.account_label().as_str(),
      conn.sync_phase_label().as_str()
    ),
    ("dev@mica.test", "Offline")
  );
  conn.set_sync_phase(SyncPhase::Syncing);
  assert_eq!(conn.sync_phase_label(), "Syncing");
  conn.set_sync_phase(SyncPhase::Synced);
  assert_eq!(conn.sync_phase_label(), "Synced");

  let cloud_claim = conn.claims().capture();
  assert_eq!(
    cloud_claim.origin,
    WorldOrigin::Cloud {
      server_url: "https://cloud.mica.test".into()
    }
  );
  conn.logout();
  assert!(!conn.is_authenticated() && !conn.claims().matches_account(&cloud_claim));
  assert_eq!(conn.claims().capture().origin, WorldOrigin::Local);
}

#[test]
fn create_doc_sync_and_push_local_update() {
  let conn = CloudConnector::new(CloudConfig::default());
  let mut engine = conn.create_doc_sync("doc-1", 42, "Alice");
  let doc = mica_core::MicaDoc::from_blocks(
    "root",
    &[
      mica_core::Block::new("root", "page").with_children(vec!["b1".into()]),
      mica_core::Block::new("b1", "paragraph").with_text("Hello sync"),
    ],
  );
  let effects = CloudConnector::push_local_update(&mut engine, doc.encode_state());
  assert!(!effects.is_empty() && !engine.outbox_empty());
}

#[cfg(not(target_arch = "wasm32"))]
fn block_on_test<F: std::future::Future>(fut: F) -> F::Output {
  use std::sync::{Arc, Condvar, Mutex};
  use std::task::{Context, Poll, Wake, Waker};
  struct CondWaker {
    ready: Mutex<bool>,
    cv: Condvar,
  }
  impl Wake for CondWaker {
    fn wake(self: Arc<Self>) {
      *self.ready.lock().unwrap() = true;
      self.cv.notify_all();
    }
  }
  let mut fut = Box::pin(fut);
  let wake = Arc::new(CondWaker {
    ready: Mutex::new(false),
    cv: Condvar::new(),
  });
  let waker = Waker::from(Arc::clone(&wake));
  let mut cx = Context::from_waker(&waker);
  loop {
    match fut.as_mut().poll(&mut cx) {
      Poll::Ready(out) => return out,
      Poll::Pending => {
        let mut g = wake.ready.lock().unwrap();
        while !*g {
          g = wake.cv.wait(g).unwrap();
        }
        *g = false;
      }
    }
  }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn probe_register_forgot_share_comments_tokens_ai_members_graph_and_ai_prompt() {
  block_on_test(async {
    let (ws, doc, tid) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());

    // 1. probe_server_meta, register, forgot_password
    let (_, probe_url, probe_h) = mock_conn(
      "200 OK",
      r#"{"status":"ready","version":"0.14.11","registration_open":true}"#,
      false,
    );
    let meta = CloudConnector::new(CloudConfig::default())
      .probe_server_meta(&probe_url)
      .await
      .unwrap();
    assert!(
      meta.reachable
        && meta.version.as_deref() == Some("0.14.11")
        && meta.registration_open == Some(true)
    );
    assert!(probe_h.join().unwrap().starts_with("GET /api/ready "));

    let (reg_c, _, reg_h) = mock_conn("200 OK", r#"{"verified":true}"#, false);
    let u = reg_c
      .register("new@mica.dev", "New User", "secret123")
      .await
      .unwrap();
    assert!(
      u.verified
        && u.email == "new@mica.dev"
        && reg_h
          .join()
          .unwrap()
          .starts_with("POST /api/auth/register ")
    );

    let (fp_c, _, fp_h) = mock_conn("204 No Content", "", false);
    fp_c.forgot_password("new@mica.dev").await.unwrap();
    assert!(
      fp_h
        .join()
        .unwrap()
        .starts_with("POST /api/auth/password/forgot ")
    );

    // 2. share create / get / delete
    let (sc, surl, sh) = mock_conn("200 OK", r#"{"shared":true,"token":"abc123"}"#, true);
    let share = sc.create_share(ws, doc).await.unwrap();
    assert!(share.shared && share.url.as_deref() == Some(format!("{surl}/s/abc123").as_str()));
    assert!(
      sh.join()
        .unwrap()
        .to_ascii_lowercase()
        .contains("authorization: bearer jwt")
    );
    let (gsc, _, _) = mock_conn("200 OK", r#"{"shared":true,"token":"abc123"}"#, true);
    assert!(gsc.get_share(ws, doc).await.unwrap().shared);
    let (dsc, _, _) = mock_conn("200 OK", r#"{"shared":false}"#, true);
    assert!(!dsc.delete_share(ws, doc).await.unwrap().shared);

    // 3. comments list / create / reply / resolve / delete
    let (lc, _, _) = mock_conn(
      "200 OK",
      r#"{"threads":[{"id":"t1","status":"open","quote":"hi","created_by":"u1","created_at":"2026-01-01T00:00:00Z","anchor":{"start_block":"b1","start_offset":0,"end_block":"b1","end_offset":2},"comments":[{"id":"c1","author_id":"u1","body":"Nice!","created_at":"2026-01-01T00:00:00Z"}]}]}"#,
      true,
    );
    let threads = lc.list_comments(ws, doc).await.unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].start_block.as_deref(), Some("b1"));
    assert_eq!(threads[0].comments[0].body, "Nice!");
    let (cc, _, _) = mock_conn(
      "200 OK",
      r#"{"id":"t2","status":"open","comments":[]}"#,
      true,
    );
    assert_eq!(
      cc.create_comment(ws, doc, "b1", 0, "b1", 5, "w", "Hello")
        .await
        .unwrap()
        .id,
      "t2"
    );
    let (rc, _, _) = mock_conn(
      "200 OK",
      r#"{"id":"c3","author_id":"u2","body":"Reply!"}"#,
      true,
    );
    assert_eq!(
      rc.reply_comment(ws, doc, tid, "Reply!").await.unwrap().body,
      "Reply!"
    );
    mock_conn("200 OK", r#"{"resolved":true}"#, true)
      .0
      .resolve_comment(ws, doc, tid, true)
      .await
      .unwrap();
    mock_conn("200 OK", r#"{"deleted":true}"#, true)
      .0
      .delete_comment(ws, doc, tid)
      .await
      .unwrap();

    // 4. tokens list / create / revoke
    let (tc, _, _) = mock_conn(
      "200 OK",
      r#"{"tokens":[{"id":"tk1","name":"CLI","scopes":["read","write"],"created_at":"2026-01-01T00:00:00Z"}]}"#,
      true,
    );
    assert!(tc.list_tokens().await.unwrap()[0].can_write);
    let (ctc, _, _) = mock_conn(
      "200 OK",
      r#"{"id":"tk2","name":"CI","scopes":["read"],"token":"mica_pat_secret","created_at":"2026-01-01T00:00:00Z"}"#,
      true,
    );
    assert_eq!(
      ctc.create_token("CI", false, Some(30)).await.unwrap().token,
      "mica_pat_secret"
    );
    mock_conn("204 No Content", "", true)
      .0
      .revoke_token("tk2")
      .await
      .unwrap();

    // 5. AI providers list / save / delete / models / prompt
    let ai_body = r#"{"configured":true,"provider_id":"deepseek","key_hint":"9f2a","configured_providers":[{"provider_id":"deepseek","has_key":true,"model":"deepseek-chat","base_url":"https://api.deepseek.com","protocol":"openai","active":true}]}"#;
    let providers = mock_conn("200 OK", ai_body, true)
      .0
      .list_ai_providers()
      .await
      .unwrap();
    assert_eq!(
      (providers[0].id.as_str(), providers[0].key_tail.as_str()),
      ("deepseek", "9f2a")
    );
    assert_eq!(
      mock_conn("200 OK", ai_body, true)
        .0
        .save_ai_provider(&providers[0], Some("sk-9f2a"))
        .await
        .unwrap()
        .len(),
      1
    );
    assert!(
      mock_conn(
        "200 OK",
        r#"{"configured":false,"configured_providers":[]}"#,
        true
      )
      .0
      .delete_ai_provider("deepseek")
      .await
      .unwrap()
      .is_empty()
    );
    assert_eq!(
      mock_conn(
        "200 OK",
        r#"{"models":["deepseek-chat"],"endpoint":"https://api.deepseek.com/v1/models"}"#,
        true
      )
      .0
      .fetch_ai_models(Some("deepseek"), "https://api.deepseek.com", "openai", None)
      .await
      .unwrap(),
      vec!["deepseek-chat"]
    );
    assert!(
      CloudConnector::new(CloudConfig::default())
        .stream_ai_prompt("", "Summarize")
        .await
        .is_err()
    );
    assert_eq!(
      mock_conn("200 OK", r#"{"text":"Summary"}"#, true)
        .0
        .stream_ai_prompt("Brief", "Sum")
        .await
        .unwrap(),
      "Summary"
    );

    // 6. workspace members, invitations & graph
    let members = mock_conn("200 OK", r#"{"members":[{"user_id":"u1","email":"a@mica.dev","display_name":"Alice","role":"owner","joined_at":"2026-01-01T00:00:00Z"}]}"#, true).0.list_members(ws).await.unwrap();
    assert_eq!(members[0].role, "owner");
    let inv = mock_conn("200 OK", r#"{"invitation":{"id":"inv1","workspace_id":"ws1","email":"b@mica.dev","role":"editor","created_at":"2026-01-01T00:00:00Z"}}"#, true).0.invite_member(ws, "b@mica.dev", "editor").await.unwrap();
    assert_eq!(inv.id, "inv1");
    assert_eq!(
      mock_conn(
        "200 OK",
        r#"{"invitations":[{"id":"inv1","workspace_id":"ws1","role":"editor"}]}"#,
        true
      )
      .0
      .list_invitations(ws)
      .await
      .unwrap()
      .len(),
      1
    );
    assert_eq!(mock_conn("200 OK", r#"{"invitations":[{"id":"inv2","workspace_id":"ws2","workspace_name":"Team","role":"viewer"}]}"#, true).0.list_received_invitations().await.unwrap()[0].workspace_name.as_deref(), Some("Team"));

    let graph = mock_conn("200 OK", r#"{"nodes":[{"view_id":"v1","name":"Home","degree":2}],"edges":[{"source":"v1","target":"v2"}],"unlinked":3}"#, true).0.fetch_graph(ws).await.unwrap();
    assert_eq!(
      (graph.nodes.len(), graph.edges.len(), graph.unlinked),
      (1, 1, 3)
    );

    // 7. Cookie-based refresh (`POST /api/auth/refresh` with `{}`) & server logout (`POST /api/auth/logout`)
    let (mut rc, _, rh) = mock_conn(
      "200 OK",
      r#"{"access_token":"jwt-rotated","token_type":"Bearer","expires_at":"2026-12-31T00:00:00Z","refresh_token":"rt-rotated","user":{"id":"00000000-0000-0000-0000-000000000001","email":"cookie@mica.dev","display_name":"Cookie","created_at":"2026-01-01T00:00:00Z"}}"#,
      false,
    );
    let refreshed_email = rc.refresh_session_cookie().await.unwrap();
    assert_eq!(refreshed_email, "cookie@mica.dev");
    assert_eq!(rc.access_token(), Some("jwt-rotated"));
    assert!(
      rc.refresh_token().is_none(),
      "cookie mode must not retain refresh token in client state"
    );
    let raw_req = rh.join().unwrap();
    assert!(raw_req.starts_with("POST /api/auth/refresh "));
    assert!(raw_req.ends_with("{}"));

    // 7b. Ephemeral Web boot-shell preauth handoff populates connector without extra HTTP.
    let mut pre = CloudConnector::new(CloudConfig {
      server_url: "https://mica.example.com".into(),
      access_token: None,
      email: None,
    });
    let pre_email = pre
      .apply_preauth_response(
        r#"{"access_token":"jwt-preauth","token_type":"Bearer","expires_at":"2026-12-31T00:00:00Z","refresh_token":"","user":{"id":"00000000-0000-0000-0000-000000000002","email":"fast@mica.dev","display_name":"Fast Boot","created_at":"2026-01-01T00:00:00Z"}}"#,
      )
      .unwrap();
    assert_eq!(pre_email, "fast@mica.dev");
    assert_eq!(pre.access_token(), Some("jwt-preauth"));
    assert_eq!(pre.user_id(), Some("00000000-0000-0000-0000-000000000002"));
    assert_eq!(pre.display_name(), Some("Fast Boot"));
    assert!(pre.refresh_token().is_none());

    let (lc_out, _, lh_out) = mock_conn("204 No Content", "", false);
    lc_out.logout_server().await.unwrap();
    assert!(lh_out.join().unwrap().starts_with("POST /api/auth/logout "));
  });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn run_blocking_executes_off_calling_thread_and_wakes() {
  use std::future::Future;
  use std::sync::{Arc, Condvar, Mutex};
  use std::task::{Context, Poll, Wake, Waker};

  struct CondWaker {
    ready: Mutex<bool>,
    cv: Condvar,
  }
  impl Wake for CondWaker {
    fn wake(self: Arc<Self>) {
      *self.ready.lock().unwrap() = true;
      self.cv.notify_all();
    }
  }

  let caller = thread::current().id();
  let mut fut = Box::pin(run_blocking(move || thread::current().id()));
  let wake = Arc::new(CondWaker {
    ready: Mutex::new(false),
    cv: Condvar::new(),
  });
  let waker = Waker::from(Arc::clone(&wake));
  let mut cx = Context::from_waker(&waker);

  let worker_id = loop {
    match fut.as_mut().poll(&mut cx) {
      Poll::Ready(id) => break id,
      Poll::Pending => {
        let mut g = wake.ready.lock().unwrap();
        while !*g {
          g = wake.cv.wait(g).unwrap();
        }
        *g = false;
      }
    }
  };
  assert_ne!(
    worker_id, caller,
    "HTTP work must execute off the UI thread"
  );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn stale_keepalive_and_timeout_errors_retry_with_zero_initial_delay() {
  let eof = ureq::Error::Io(std::io::Error::new(
    std::io::ErrorKind::UnexpectedEof,
    "closed keep-alive",
  ));
  assert!(is_stale_keepalive_error(&eof));
  assert!(is_retryable_get_error(&eof));
  assert_eq!(get_retry_delay(&eof, 0), Duration::ZERO);
  assert!(get_retry_delay(&eof, 1) > Duration::ZERO);

  let conn_failed = ureq::Error::ConnectionFailed;
  assert!(is_stale_keepalive_error(&conn_failed));
  assert!(is_retryable_get_error(&conn_failed));
  assert_eq!(get_retry_delay(&conn_failed, 0), Duration::ZERO);

  let timeout = ureq::Error::Timeout(ureq::Timeout::RecvResponse);
  assert!(is_retryable_get_error(&timeout));
  assert_eq!(get_retry_delay(&timeout, 0), Duration::ZERO);

  let dns = ureq::Error::HostNotFound;
  assert!(!is_stale_keepalive_error(&dns));
  assert!(is_retryable_get_error(&dns));
  assert!(get_retry_delay(&dns, 0) > Duration::ZERO);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn shared_http_agent_reuses_keep_alive_tcp_connection() {
  use std::io::{BufRead, BufReader, Write};
  use std::net::TcpListener;
  use std::sync::Arc;
  use std::sync::atomic::{AtomicUsize, Ordering};

  let listener = TcpListener::bind("127.0.0.1:0").expect("bind keep-alive test listener");
  let addr = listener.local_addr().unwrap();
  let accepts = Arc::new(AtomicUsize::new(0));
  let accepts_srv = Arc::clone(&accepts);

  let srv = thread::spawn(move || {
    let (stream, _) = listener.accept().expect("accept first connection");
    accepts_srv.fetch_add(1, Ordering::SeqCst);
    stream
      .set_read_timeout(Some(Duration::from_secs(3)))
      .expect("set read timeout");
    let mut writer = stream.try_clone().expect("clone stream");
    let mut reader = BufReader::new(stream);
    for seq in 1..=2 {
      let mut line = String::new();
      loop {
        line.clear();
        let n = reader.read_line(&mut line).expect("read request line");
        if n == 0 || line == "\r\n" {
          break;
        }
      }
      let body = format!("{{\"seq\":{seq}}}");
      let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: keep-alive\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
      );
      writer.write_all(resp.as_bytes()).expect("write response");
      writer.flush().expect("flush response");
    }
  });

  let url = format!("http://{addr}/api/health");
  let r1 = send_http_blocking("GET", &url, None, None, 5).expect("first GET");
  let r2 = send_http_blocking("GET", &url, None, None, 5).expect("second GET");
  srv.join().expect("server thread finished");

  assert_eq!(r1, "{\"seq\":1}");
  assert_eq!(r2, "{\"seq\":2}");
  assert_eq!(
    accepts.load(Ordering::SeqCst),
    1,
    "sequential requests to the same host must reuse the pooled Keep-Alive connection"
  );
}

#[test]
fn build_and_parse_file_blob_url_round_trip() {
  let ws = Uuid::parse_str("11111111-2222-3333-4444-555555555555").unwrap();
  let fid = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
  let named = build_file_blob_url("https://mica.cloudcele.com/", ws, fid, Some("架构 图.png"));
  assert_eq!(
    named,
    "https://mica.cloudcele.com/api/workspaces/11111111-2222-3333-4444-555555555555/files/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee/blob/%E6%9E%B6%E6%9E%84%20%E5%9B%BE.png"
  );
  let parsed = parse_mica_blob_link(&named, "https://mica.cloudcele.com").unwrap();
  assert_eq!(parsed.0, ws);
  assert_eq!(parsed.1, fid);
  assert_eq!(
    parsed.2.as_deref(),
    Some("%E6%9E%B6%E6%9E%84%20%E5%9B%BE.png")
  );

  let bare = build_file_blob_url("https://mica.cloudcele.com", ws, fid, None);
  assert_eq!(
    bare,
    "https://mica.cloudcele.com/api/workspaces/11111111-2222-3333-4444-555555555555/files/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee/blob"
  );
  let parsed_bare = parse_mica_blob_link(&bare, "https://mica.cloudcele.com/").unwrap();
  assert_eq!(parsed_bare, (ws, fid.to_string(), None));

  assert!(parse_mica_blob_link(&bare, "https://other.example.com").is_none());
}

#[test]
fn sha256_hex_and_uploaded_file_parser() {
  assert_eq!(
    sha256_hex(b"abc"),
    "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
  );
  let parsed = parse_uploaded_file_value(
    &json!({
      "file": { "id": "f-1", "original_name": "diagram.png" },
      "download_url": "https://cdn.example/f-1"
    }),
    "fallback.png",
  )
  .unwrap();
  assert_eq!(parsed.file_id, "f-1");
  assert_eq!(parsed.name, "diagram.png");
  assert_eq!(parsed.download_url, "https://cdn.example/f-1");
}

#[test]
fn parse_transfer_views_report_matches_server_contract() {
  let root_id = Uuid::new_v4();
  let raw = json!({
    "new_root_view_id": root_id,
    "new_root_view_ids": [root_id],
    "documents": 3,
    "folders": 1,
    "images": 4,
    "dangling_links": [
      { "document": "Note", "target_view_id": Uuid::new_v4() }
    ],
    "removed_source": true,
    "dry_run": false
  })
  .to_string();
  let rep = parse_transfer_views_report(&raw).expect("parse transfer report");
  assert_eq!(rep.new_root_view_ids, vec![root_id]);
  assert_eq!(rep.documents, 3);
  assert_eq!(rep.folders, 1);
  assert_eq!(rep.images, 4);
  assert_eq!(rep.dangling_links, 1);
  assert!(rep.removed_source);
  assert!(!rep.dry_run);
}

#[test]
fn build_avatar_url_formats_valid_inputs_and_skips_empty() {
  assert_eq!(
    build_avatar_url("https://mica.cloudcele.com/", "u-1", Some("abc123")),
    Some("https://mica.cloudcele.com/api/users/u-1/avatar?v=abc123".to_string())
  );
  assert_eq!(
    build_avatar_url("https://mica.cloudcele.com", "u-1", None),
    None
  );
  assert_eq!(
    build_avatar_url("https://mica.cloudcele.com", "u-1", Some("   ")),
    None
  );
  assert_eq!(build_avatar_url("", "u-1", Some("abc123")), None);
  assert_eq!(
    build_avatar_url("https://mica.cloudcele.com", "", Some("abc123")),
    None
  );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn avatar_and_account_management_endpoints_round_trip() {
  block_on_test(async {
    // 1. fetch_me / apply_preauth_response retain avatar_version
    let (me_conn, _, me_h) = mock_conn(
      "200 OK",
      r#"{"user":{"id":"u1","email":"a@mica.dev","display_name":"Alice","created_at":"2026-01-01T00:00:00Z","avatar_version":"ver123"}}"#,
      true,
    );
    let me = me_conn.fetch_me().await.unwrap();
    assert_eq!(me.avatar_version.as_deref(), Some("ver123"));
    assert!(me_h.join().unwrap().starts_with("GET /api/auth/me "));

    let mut pre = CloudConnector::new(CloudConfig {
      server_url: "https://mica.example.com".into(),
      access_token: None,
      email: None,
    });
    pre
      .apply_preauth_response(
        r#"{"access_token":"jwt-1","token_type":"Bearer","expires_at":"2026-12-31T00:00:00Z","refresh_token":"","user":{"id":"00000000-0000-0000-0000-000000000001","email":"a@mica.dev","display_name":"Alice","created_at":"2026-01-01T00:00:00Z","avatar_version":"hex16"}}"#,
      )
      .unwrap();
    assert_eq!(pre.avatar_version(), Some("hex16"));

    // 2. upload_avatar sends raw bytes with Content-Type and Bearer header
    let (up_conn, _, up_h) = mock_conn("200 OK", r#"{"avatar_version":"deadbeef12345678"}"#, true);
    let ver = up_conn
      .upload_avatar(b"\x89PNG\r\n\x1a\n", "image/png")
      .await
      .unwrap();
    assert_eq!(ver.as_deref(), Some("deadbeef12345678"));
    let up_req = up_h.join().unwrap();
    assert!(up_req.starts_with("PUT /api/auth/me/avatar "));
    let up_lower = up_req.to_ascii_lowercase();
    assert!(up_lower.contains("content-type: image/png"));
    assert!(up_lower.contains("authorization: bearer jwt"));

    // 3. delete_avatar calls DELETE /api/auth/me/avatar
    let (del_conn, _, del_h) = mock_conn("200 OK", r#"{"avatar_version":null}"#, true);
    del_conn.delete_avatar().await.unwrap();
    assert!(
      del_h
        .join()
        .unwrap()
        .starts_with("DELETE /api/auth/me/avatar ")
    );

    // 4. update_me calls PATCH /api/auth/me
    let (upd_conn, _, upd_h) = mock_conn(
      "200 OK",
      r#"{"user":{"id":"u1","email":"a@mica.dev","display_name":"New Name","created_at":"2026-01-01T00:00:00Z","avatar_version":"hex16"}}"#,
      true,
    );
    let updated = upd_conn.update_me("New Name").await.unwrap();
    assert_eq!(updated.display_name, "New Name");
    assert_eq!(updated.avatar_version.as_deref(), Some("hex16"));
    let upd_req = upd_h.join().unwrap();
    assert!(
      upd_req.starts_with("PATCH /api/auth/me "),
      "upd_req: {upd_req}"
    );
    assert!(upd_req.contains("\"New Name\""), "upd_req: {upd_req}");

    // 5. change_password calls POST /api/auth/password
    let (pw_conn, _, pw_h) = mock_conn("204 No Content", "", true);
    pw_conn
      .change_password("old-secret-1", "new-secret-2")
      .await
      .unwrap();
    let pw_req = pw_h.join().unwrap();
    assert!(
      pw_req.starts_with("POST /api/auth/password "),
      "pw_req: {pw_req}"
    );
    assert!(pw_req.contains("\"old-secret-1\""), "pw_req: {pw_req}");

    // 6. delete_account calls DELETE /api/auth/me with JSON password body
    let (da_conn, _, da_h) = mock_conn("204 No Content", "", true);
    da_conn.delete_account("confirm-pass").await.unwrap();
    let da_req = da_h.join().unwrap();
    assert!(
      da_req.starts_with("DELETE /api/auth/me "),
      "da_req: {da_req}"
    );
    assert!(da_req.contains("\"confirm-pass\""), "da_req: {da_req}");
  });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn clone_view_posts_to_clone_endpoint_and_parses_report() {
  block_on_test(async {
    let ws_id = Uuid::new_v4();
    let view_id = Uuid::new_v4();
    let new_root = Uuid::new_v4();
    let expected_body = serde_json::json!({
      "new_root_view_id": new_root,
      "new_name": "测试页 (副本)",
      "documents": 1,
      "folders": 0,
      "dry_run": false,
    })
    .to_string();
    let (conn, _, handle) = mock_conn("200 OK", &expected_body, true);
    let report = conn
      .clone_view(ws_id, view_id, None, Some("测试页 (副本)"))
      .await
      .unwrap();
    let req = handle.join().unwrap();
    assert!(
      req.starts_with(&format!(
        "POST /api/workspaces/{ws_id}/views/{view_id}/clone "
      )),
      "unexpected request: {req}"
    );
    assert!(
      req.contains("测试页 (副本)"),
      "request body missing name: {req}"
    );
    assert_eq!(report.new_root_view_id, Some(new_root));
    assert_eq!(report.new_name, "测试页 (副本)");
    assert_eq!(report.documents, 1);
  });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn retryable_get_error_matches_transient_dns_and_socket_resets_only() {
  assert!(is_retryable_get_error(&ureq::Error::HostNotFound));
  assert!(is_retryable_get_error(&ureq::Error::Io(
    std::io::Error::from_raw_os_error(11002)
  )));
  assert!(is_retryable_get_error(&ureq::Error::Io(
    std::io::Error::new(std::io::ErrorKind::ConnectionReset, "reset")
  )));
  assert!(is_retryable_get_error(&ureq::Error::Io(
    std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "eof")
  )));
  assert!(is_retryable_get_error(&ureq::Error::Io(
    std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout")
  )));
  assert!(!is_retryable_get_error(&ureq::Error::Io(
    std::io::Error::new(std::io::ErrorKind::ConnectionRefused, "refused")
  )));
  assert!(!is_retryable_get_error(&ureq::Error::StatusCode(500)));
  assert!(!is_retryable_get_error(&ureq::Error::StatusCode(401)));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn get_retries_after_transient_socket_drop_and_succeeds() {
  use std::io::Write;
  use std::net::TcpListener;

  let listener = TcpListener::bind("127.0.0.1:0").unwrap();
  let addr = listener.local_addr().unwrap();
  let handle = std::thread::spawn(move || {
    // Attempt 1: accept and drop immediately without sending any bytes (UnexpectedEof).
    if let Ok((stream, _)) = listener.accept() {
      drop(stream);
    }
    // Attempt 2: return 200 OK.
    if let Ok((mut stream, _)) = listener.accept() {
      let mut buf = [0u8; 1024];
      let _ = std::io::Read::read(&mut stream, &mut buf);
      let body = r#"{"ok":true}"#;
      let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
      );
      let _ = stream.write_all(resp.as_bytes());
    }
  });

  let body = send_http_blocking("GET", &format!("http://{addr}/api/views"), None, None, 10)
    .expect("GET should recover on retry after transient socket drop");
  handle.join().unwrap();
  assert_eq!(body, r#"{"ok":true}"#);
}

#[test]
fn search_path_encodes_query_and_decodes_gold_contract() {
  let ws = Uuid::parse_str("00000000-0000-0000-0000-000000000002").unwrap();
  let path = build_search_all_path("kea #标签", true, Some(ws));
  assert_eq!(
    path,
    "/api/search?q=kea%20%23%E6%A0%87%E7%AD%BE&include_folders=true&prefer_workspace=00000000-0000-0000-0000-000000000002"
  );
  assert_eq!(
    build_search_all_path("kea", false, None),
    "/api/search?q=kea&include_folders=false"
  );

  let gold = include_str!("../../../../contracts/search.json");
  let hits = decode_search_results(gold).expect("contracts/search.json must decode");
  assert_eq!(hits.len(), 2);
  assert_eq!(hits[0].name, "部署手册");
  assert_eq!(hits[0].workspace_id, ws);
  assert!(!hits[0].is_folder);
  assert!(hits[0].title_match);
  assert_eq!(hits[1].name, "部署资料");
  assert!(hits[1].is_folder);
}

#[test]
fn local_openai_helpers_normalize_urls_and_parse_chat_and_models() {
  assert_eq!(
    normalize_openai_v1_url("http://127.0.0.1:11434", "chat/completions").unwrap(),
    "http://127.0.0.1:11434/v1/chat/completions"
  );
  assert_eq!(
    normalize_openai_v1_url("http://localhost:11434/v1/", "models").unwrap(),
    "http://localhost:11434/v1/models"
  );
  assert_eq!(
    normalize_openai_v1_url(
      "http://localhost:1234/v1/chat/completions",
      "chat/completions"
    )
    .unwrap(),
    "http://localhost:1234/v1/chat/completions"
  );

  let content = parse_openai_chat_content(
    r#"{"choices":[{"message":{"role":"assistant","content":"本周完成三项交付。"}}]}"#,
  )
  .expect("standard OpenAI content must parse");
  assert_eq!(content, "本周完成三项交付。");

  let models = parse_openai_models_list(
    r#"{"data":[{"id":"qwen2.5:7b"},{"id":"llama3.2:latest"},{"id":"qwen2.5:7b"}]}"#,
  );
  assert_eq!(models, vec!["llama3.2:latest", "qwen2.5:7b"]);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn folder_share_notifications_activity_and_e2ee_push_http_contracts() {
  block_on_test(async {
    let (ws, vid, doc, uid, nid, aid) = (
      Uuid::new_v4(),
      Uuid::new_v4(),
      Uuid::new_v4(),
      Uuid::new_v4(),
      Uuid::new_v4(),
      Uuid::new_v4(),
    );

    let (conn_fs, _, h_fs) = mock_conn(
      "200 OK",
      r#"{"token":"f_tok_1","url":"https://mica.test/s/f_tok_1","created_at":"2026-12-13T00:00:00Z"}"#,
      true,
    );
    let fs = conn_fs.create_folder_share(ws, vid).await.unwrap();
    h_fs.join().unwrap();
    assert_eq!(fs.token.as_deref(), Some("f_tok_1"));
    assert_eq!(fs.url.as_deref(), Some("https://mica.test/s/f_tok_1"));

    let notif_json = serde_json::json!({
      "unread_count": 2,
      "notifications": [{
        "id": nid,
        "kind": "comment_mention",
        "actor_id": uid,
        "actor_name": "Alice",
        "doc_id": doc,
        "comment_id": null,
        "title": "Alice 在「周报」中提到了你",
        "body": "@Bob 请确认",
        "read_at": null,
        "created_at": "2026-12-13T01:00:00Z"
      }]
    })
    .to_string();
    let (conn_n, _, h_n) = mock_conn("200 OK", &notif_json, true);
    let feed = conn_n.list_notifications(ws).await.unwrap();
    h_n.join().unwrap();
    assert_eq!(feed.unread_count, 2);
    assert_eq!(feed.notifications.len(), 1);
    assert_eq!(feed.notifications[0].actor_name, "Alice");

    let (conn_r, _, h_r) = mock_conn("200 OK", r#"{"unread_count":0}"#, true);
    let left = conn_r.mark_notifications_read(ws, None).await.unwrap();
    h_r.join().unwrap();
    assert_eq!(left, 0);

    let act_json = serde_json::json!({
      "items": [{
        "id": aid,
        "action": "share",
        "actor_id": uid,
        "actor_name": "Alice",
        "target_type": "folder",
        "target_id": vid,
        "target_title": "项目资料",
        "detail": "",
        "created_at": "2026-12-13T01:05:00Z"
      }]
    })
    .to_string();
    let (conn_a, _, h_a) = mock_conn("200 OK", &act_json, true);
    let acts = conn_a.list_workspace_activity(ws).await.unwrap();
    h_a.join().unwrap();
    assert_eq!(acts.len(), 1);
    assert_eq!(acts[0].target_title, "项目资料");

    let (conn_e, _, h_e) = mock_conn("200 OK", r#"{"rid":7,"accepted":true}"#, true);
    let pushed = conn_e
      .push_e2ee_document_update(
        ws,
        doc,
        &mica_api_types::e2ee::E2eePushUpdateRequest {
          key_epoch: 1,
          client_op_id: Uuid::new_v4(),
          ciphertext_b64: "TUNFMQ==".into(),
          added_file_ids: None,
        },
      )
      .await
      .unwrap();
    h_e.join().unwrap();
    assert!(pushed.accepted && pushed.rid == 7);
  });
}
