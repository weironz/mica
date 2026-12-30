use super::*;
use nsh_core::geometry::{px, size};
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, windowed_root, windowed_root_with};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

struct CachedApp;

#[derive(Clone, PartialEq, Props)]
struct CachedAppProps {
  server: String,
  user: String,
}

impl Component for CachedApp {
  type Props = CachedAppProps;
  type Event = NoEvent;

  fn view(props: Self::Props, _scope: Scope<Self::Event>) -> impl IntoElement {
    crate::install_mica_theme();
    crate::render_mica_app(
      cached_vault(&props.server, Uuid::parse_str(&props.user).unwrap()),
      true,
    )
  }
}

fn request_full(stream: &TcpStream) -> (String, String, String, String) {
  // Windows can inherit nonblocking mode from the listener.
  stream.set_nonblocking(false).unwrap();
  stream
    .set_read_timeout(Some(Duration::from_secs(3)))
    .unwrap();
  let mut input = BufReader::new(stream);
  let mut first = String::new();
  input.read_line(&mut first).unwrap();
  let mut bearer = String::new();
  let mut body_len = 0;
  loop {
    let mut line = String::new();
    input.read_line(&mut line).unwrap();
    if line.trim().is_empty() {
      break;
    }
    let (name, value) = line.split_once(':').unwrap();
    if name.eq_ignore_ascii_case("authorization") {
      bearer = value.trim().to_string();
    } else if name.eq_ignore_ascii_case("content-length") {
      body_len = value.trim().parse().unwrap();
    }
  }
  let mut body = vec![0; body_len];
  input.read_exact(&mut body).unwrap();
  let mut parts = first.split_whitespace();
  let method = parts.next().unwrap_or("").to_string();
  let path = parts.next().unwrap_or("").to_string();
  (method, path, bearer, String::from_utf8(body).unwrap())
}

fn request(stream: &TcpStream) -> (String, String) {
  let (_, path, bearer, _) = request_full(stream);
  (path, bearer)
}

fn reply(mut stream: TcpStream, status: &str, body: &str) {
  write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
}

fn reply_rotation(stream: TcpStream, user: Uuid) {
  let body = serde_json::json!({
    "access_token":"fresh", "refresh_token":"r1", "token_type":"Bearer",
    "expires_at":"2030-01-01T00:00:00Z",
    "user":{"id":user, "email":"a@example.test", "display_name":"A", "created_at":"2026-01-01T00:00:00Z"}
  });
  reply(stream, "200 OK", &body.to_string());
}

/// Vaults of the apps under test, by server. The app owns the other handle.
static APP_VAULTS: std::sync::Mutex<Vec<(String, VaultStore)>> = std::sync::Mutex::new(Vec::new());

/// Their key managers. Each starts with a key for its own account and one for
/// [`OTHER_ACCOUNT`], as a desktop with two remembered servers does.
static APP_KEYS: std::sync::Mutex<Vec<(String, mica_client::E2eeKeyManager)>> =
  std::sync::Mutex::new(Vec::new());
const OTHER_ACCOUNT: &str = "https://other.test::u1";
const SECRET_WS: Uuid = Uuid::from_u128(77);

struct DatabaseApp;

/// A cloud folder holding one page this device has never opened.
impl Component for DatabaseApp {
  type Props = CachedAppProps;
  type Event = NoEvent;

  fn view(props: Self::Props, _scope: Scope<Self::Event>) -> impl IntoElement {
    crate::install_mica_theme();
    let vault = VaultStore::in_memory();
    vault.set_active_origin(&props.server).unwrap();
    vault
      .save_server_credential_full(&props.server, "a@example.test", &props.user, "tok", "r0")
      .unwrap();
    let keys = mica_client::E2eeKeyManager::in_memory();
    let own = mica_client::cloud_cache_origin(&props.server, &props.user).unwrap();
    for origin in [own.as_str(), OTHER_ACCOUNT] {
      let key = mica_crypto::WorkspaceMasterKey::generate();
      keys.install_key(origin, SECRET_WS, 1, key, false).unwrap();
    }
    APP_KEYS.lock().unwrap().push((own, keys.clone()));
    crate::e2ee_views::TEST_KEYS.set(Some(keys));
    APP_VAULTS
      .lock()
      .unwrap()
      .push((props.server, vault.clone()));
    crate::render_mica_app(vault, true)
  }
}

/// Serve [`DatabaseApp`]'s workspace, recording `(method, path, body)` of every write.
fn start_database_app() -> (
  Headless,
  String,
  std::sync::mpsc::Receiver<(String, String, String)>,
) {
  let (user, ws, folder, doc, first) = (
    Uuid::new_v4(),
    Uuid::new_v4(),
    Uuid::new_v4(),
    Uuid::new_v4(),
    Uuid::new_v4(),
  );
  let listener = TcpListener::bind("127.0.0.1:0").unwrap();
  let server = format!("http://{}", listener.local_addr().unwrap());
  let (send, writes) = std::sync::mpsc::channel();
  std::thread::spawn(move || {
    let at = "2026-01-01T00:00:00Z";
    let mut status = serde_json::json!("进行中");
    while let Ok((stream, _)) = listener.accept() {
      let (method, path, _, sent) = request_full(&stream);
      if path.ends_with("/batch-read") {
        let asked: serde_json::Value = serde_json::from_str(&sent).unwrap();
        let markdown = format!(
          "---\nstatus: {}\ndate: 2026-08-01\n---\n\n正文",
          status.as_str().unwrap()
        );
        let read = asked["document_ids"].as_array().unwrap().iter();
        let documents: Vec<_> = read
          .map(|id| serde_json::json!({ "document_id": id, "markdown": markdown }))
          .collect();
        let body = serde_json::json!({ "documents": documents });
        reply(stream, "200 OK", &body.to_string());
        continue;
      }
      if method != "GET" {
        if path.ends_with("/properties") {
          let set: serde_json::Value = serde_json::from_str(&sent).unwrap();
          status = set["properties"]["status"].clone();
        }
        let _ = send.send((method, path, sent));
        reply(stream, "200 OK", "{}");
        continue;
      }
      let view = |id: Uuid, parent: Option<Uuid>, kind: &str, name: &str| {
        serde_json::json!({
          "id": id, "workspace_id": ws, "parent_view_id": parent, "object_id": id,
          "object_type": kind, "name": name, "position": "0000000010", "is_deleted": false,
          "created_by": user, "created_at": at, "updated_at": at
        })
      };
      let body = match path.as_str() {
        "/api/auth/me" => serde_json::json!({ "id": user, "display_name": "A" }),
        "/api/workspaces" => serde_json::json!({ "workspaces": [{
          "id": ws, "name": "test", "owner_id": user, "role": "owner",
          "created_at": at, "updated_at": at, "page_count": 1
        }]}),
        p if p == format!("/api/workspaces/{ws}/views") => serde_json::json!({ "views": [
          view(folder, None, "folder", "任务库"),
          view(doc, Some(folder), "document", "没打开过的页面"),
          view(first, None, "document", "首页"),
        ]}),
        p if p.ends_with("/trash") => serde_json::json!({ "views": [] }),
        p if p.ends_with("/bootstrap") => serde_json::json!({
          "document": { "id": doc, "current_seq": 7 },
          "snapshot": { "payload": { "schema_version": 1, "root_block_id": "r", "blocks": [
            { "id": "r", "type": "page", "text": "", "children": ["p"] },
            { "id": "p", "type": "paragraph", "text": "别人写的正文", "children": [] },
          ]}},
        }),
        _ => {
          reply(stream, "404 Not Found", "{}");
          continue;
        }
      };
      reply(stream, "200 OK", &body.to_string());
    }
  });
  let url = server.clone();
  let mut cfg = EngineConfig::new(windowed_root_with::<DatabaseApp>(move || CachedAppProps {
    server: url.clone(),
    user: user.to_string(),
  }));
  cfg.viewport = size(px(1280.0), px(800.0));
  let mut app = Headless::start(cfg).unwrap();
  app
    .wait_for_within("任务库", Duration::from_secs(8))
    .unwrap();
  (app, server, writes)
}

fn wait_for_write(
  app: &mut Headless,
  writes: &std::sync::mpsc::Receiver<(String, String, String)>,
  wanted: impl Fn(&str) -> bool,
) -> (String, String, String) {
  let deadline = Instant::now() + Duration::from_secs(5);
  while Instant::now() < deadline {
    app.settle();
    if let Ok(write) = writes.recv_timeout(Duration::from_millis(10))
      && wanted(&write.1)
    {
      return write;
    }
  }
  panic!("the expected request was never sent");
}

/// The database view used to answer this with `replace_all` over the page's
/// Markdown, which on this device is empty: one click wiped the page.
#[test]
fn changing_a_property_of_an_unopened_cloud_page_sends_only_that_property() {
  let (mut app, _server, writes) = start_database_app();
  app.press("id:ed-breadcrumb-root").unwrap();
  app.wait_for("id:overview-mode-db-table").unwrap();
  app.press("id:overview-mode-db-table").unwrap();
  // A click has to wait for the row's content, which redraws the table.
  app
    .wait_for_within("2026-08-01", Duration::from_secs(5))
    .unwrap();
  app.press("id:db-row-status-0").unwrap();
  let (method, path, _) = wait_for_write(&mut app, &writes, |p| p.contains("/documents/"));
  assert_eq!(method, "PATCH");
  assert!(path.ends_with("/properties"), "{path}");
}

/// Tables read only this device's copies, so a page never opened here looked
/// empty, and stayed empty after one of its properties was set.
#[test]
fn a_database_table_shows_and_edits_properties_of_pages_never_opened_here() {
  let (mut app, _server, writes) = start_database_app();
  app.press("id:ed-breadcrumb-root").unwrap();
  app.wait_for("id:overview-mode-db-table").unwrap();
  app.press("id:overview-mode-db-table").unwrap();
  let wait = Duration::from_secs(5);
  app.wait_for_within("2026-08-01", wait).unwrap();
  app.wait_for("id:db-row-status-0 >> 进行中").unwrap();
  app.press("id:db-row-status-0").unwrap();
  let (_, _, body) = wait_for_write(&mut app, &writes, |p| p.ends_with("/properties"));
  let body: serde_json::Value = serde_json::from_str(&body).unwrap();
  let next = body["properties"]["status"].as_str().unwrap();
  assert_ne!(next, "进行中");
  let shown = format!("id:db-row-status-0 >> {next}");
  app.wait_for_within(&shown, wait).unwrap();
  // The re-read after saving agrees, and the other properties are still there.
  let deadline = Instant::now() + Duration::from_millis(400);
  while Instant::now() < deadline {
    app.settle();
    std::thread::sleep(Duration::from_millis(10));
  }
  app.wait_for(&shown).unwrap();
  assert!(app.shows("2026-08-01"));
}

/// The split pane used to answer any edit with `replace_all` over its own copy.
/// This page's copy never loaded, so one typed character wiped the page.
#[test]
fn typing_in_a_split_pane_adds_to_the_page_instead_of_replacing_it() {
  let (mut app, _server, writes) = start_database_app();
  app.wait_for("id:toggle-split-pane-btn").unwrap();
  app.press("id:toggle-split-pane-btn").unwrap();
  app.wait_for("id:split-pane-edit-toggle-btn").unwrap();
  app.press("id:split-pane-edit-toggle-btn").unwrap();
  app.wait_for("id:split-pane-md-editor").unwrap();
  app.type_text("id:split-pane-md-editor", "补充").unwrap();
  let (method, path, body) = wait_for_write(&mut app, &writes, |p| p.contains("/documents/"));
  assert_eq!(method, "POST");
  assert!(path.ends_with("/updates"), "{path}");
  let body: serde_json::Value = serde_json::from_str(&body).unwrap();
  assert_eq!(body["expected_seq"], 7);
  let operations = body["operations"].as_array().unwrap();
  assert_eq!(operations.len(), 1, "{body}");
  assert_eq!(operations[0]["type"], "insert_block", "{body}");
}

/// Startup shows the cached tree while the real list loads. A page created in
/// that window was missing from the list and vanished when it arrived.
#[test]
fn a_page_created_while_the_first_list_loads_stays_open_and_listed() {
  let listener = TcpListener::bind("127.0.0.1:0").unwrap();
  let server = format!("http://{}", listener.local_addr().unwrap());
  let user = Uuid::new_v4();
  let (send, held) = std::sync::mpsc::channel();
  std::thread::spawn(move || {
    let at = "2026-01-01T00:00:00Z";
    let made = Uuid::from_u128(9);
    let mut ws = String::new();
    let mut created = false;
    while let Ok((stream, _)) = listener.accept() {
      let (method, path, ..) = request_full(&stream);
      if let Some(id) = path
        .strip_prefix("/api/workspaces/")
        .and_then(|rest| rest.split('/').next())
      {
        ws = id.to_string();
      }
      let view = |id: Uuid, name: &str, position: &str| {
        serde_json::json!({
          "id": id, "workspace_id": ws, "parent_view_id": null, "object_id": id,
          "object_type": "document", "name": name, "position": position, "is_deleted": false,
          "created_by": user, "created_at": at, "updated_at": at
        })
      };
      let old = view(SECOND_PAGE, "第二个缓存页", "0000000020");
      let body = match (method.as_str(), path.as_str()) {
        ("GET", "/api/auth/me") => serde_json::json!({ "id": user, "display_name": "A" }),
        ("GET", "/api/workspaces") => serde_json::json!({ "workspaces": [{
          "id": cached_workspace(user), "name": "test", "owner_id": user, "role": "owner",
          "created_at": at, "updated_at": at, "page_count": 1
        }]}),
        ("POST", p) if p.ends_with("/documents") => {
          created = true;
          serde_json::json!({ "view": view(made, "未命名", "0000000030") })
        }
        ("GET", p) if p.ends_with("/views") => {
          if !created {
            let list = serde_json::json!({ "views": [old] });
            send.send((stream, list.to_string())).unwrap();
            continue;
          }
          serde_json::json!({ "views": [
            old,
            view(made, "未命名", "0000000030"),
            view(Uuid::from_u128(10), "同事刚建的", "0000000040"),
          ]})
        }
        ("GET", p) if p.ends_with("/trash") => serde_json::json!({ "views": [] }),
        ("POST", _) => serde_json::json!({}),
        _ => {
          reply(stream, "404 Not Found", "{}");
          continue;
        }
      };
      reply(stream, "200 OK", &body.to_string());
    }
  });
  let mut app = start_cached_app(server, user);
  let deadline = Instant::now() + Duration::from_secs(8);
  let first = loop {
    app.settle();
    if let Ok(first) = held.recv_timeout(Duration::from_millis(10)) {
      break first;
    }
    assert!(Instant::now() < deadline, "the list was never requested");
  };
  app.wait_for("第二个缓存页").unwrap();
  assert!(!app.shows("未命名"));
  app.press("id:new-page-btn").unwrap();
  app
    .wait_for_within("未命名", Duration::from_secs(5))
    .unwrap();
  // Every list requested before the page existed arrives only now.
  for (stream, list) in std::iter::once(first).chain(held.try_iter()) {
    reply(stream, "200 OK", &list);
  }
  app
    .wait_for_within("同事刚建的", Duration::from_secs(5))
    .unwrap();
  assert!(app.shows("未命名"), "the new page is still listed");
  assert!(
    !app.shows("第二页缓存正文"),
    "the new page is still the open one"
  );
}

/// Signing out only switched to the local world: the credential stayed on disk
/// and one click in the server list was signed in again, with no password.
#[test]
fn signing_out_revokes_the_session_while_switching_to_local_keeps_it() {
  let (mut app, server, writes) = start_database_app();
  let has_credential = || {
    let vaults = APP_VAULTS.lock().unwrap();
    let (_, vault) = vaults.iter().find(|(s, _)| *s == server).unwrap();
    vault.saved_server_credential_record(&server).is_some()
  };
  let open_menu = |app: &mut Headless, item: &str| {
    app.press("id:account-menu-btn").unwrap();
    app.wait_for(item).unwrap();
    app.press(item).unwrap();
  };
  open_menu(&mut app, "id:account-quick-local-btn");
  app.wait_for("Mica 本地工作区").unwrap();
  assert!(has_credential(), "switching environments stays signed in");

  open_menu(&mut app, "id:account-quick-server-0");
  app
    .wait_for_within("任务库", Duration::from_secs(8))
    .unwrap();
  open_menu(&mut app, "id:account-menu-signout-btn");
  let (method, ..) = wait_for_write(&mut app, &writes, |p| p == "/api/auth/logout");
  assert_eq!(method, "POST");
  app.wait_for("Mica 本地工作区").unwrap();
  assert!(!has_credential());
}

/// Switching to another environment left the encryption keys of the one before
/// in memory; only signing out cleared them.
#[test]
fn only_the_account_in_use_keeps_its_encryption_keys_in_memory() {
  let (mut app, server, _writes) = start_database_app();
  let (own, keys) = {
    let all = APP_KEYS.lock().unwrap();
    all
      .iter()
      .find(|(o, _)| o.contains(&server))
      .unwrap()
      .clone()
  };
  assert!(keys.is_unlocked(&own, SECRET_WS));
  assert!(!keys.is_unlocked(OTHER_ACCOUNT, SECRET_WS));
  app.press("id:account-menu-btn").unwrap();
  app.wait_for("id:account-quick-local-btn").unwrap();
  app.press("id:account-quick-local-btn").unwrap();
  app.wait_for("Mica 本地工作区").unwrap();
  assert!(!keys.is_unlocked(&own, SECRET_WS));
}

const SECOND_PAGE: Uuid = Uuid::from_u128(2);

fn cached_workspace(user: Uuid) -> Uuid {
  Uuid::from_u128(user.as_u128() ^ 1)
}

fn cached_vault(server: &str, user: Uuid) -> VaultStore {
  let ws = cached_workspace(user);
  let doc = Uuid::new_v4();
  let vault = VaultStore::in_memory();
  let origin = mica_client::cloud_cache_origin(server, &user.to_string()).unwrap();
  vault.set_active_origin(server).unwrap();
  vault
    .save_server_credential_full(server, "a@example.test", &user.to_string(), "expired", "r0")
    .unwrap();
  vault
    .replace_origin_workspaces(&origin, &[(ws, "本地缓存".into())])
    .unwrap();
  vault
    .save_view(
      &origin,
      &crate::app_modals::make_view(ws, doc, "缓存页", "page", None, "0000000010"),
    )
    .unwrap();
  vault
    .save_view(
      &origin,
      &crate::app_modals::make_view(ws, SECOND_PAGE, "第二个缓存页", "page", None, "0000000020"),
    )
    .unwrap();
  vault
    .save_markdown(&origin, SECOND_PAGE, "第二页缓存正文")
    .unwrap();
  vault
}

fn start_cached_app(server: String, user: Uuid) -> Headless {
  let mut cfg = EngineConfig::new(windowed_root_with::<CachedApp>(move || CachedAppProps {
    server: server.clone(),
    user: user.to_string(),
  }));
  cfg.viewport = size(px(1024.0), px(768.0));
  Headless::start(cfg).unwrap()
}

#[test]
fn cached_startup_reconnects_both_sockets_after_a_late_handshake_401() {
  let listener = TcpListener::bind("127.0.0.1:0").unwrap();
  let user = Uuid::new_v4();
  let server = format!("http://{}", listener.local_addr().unwrap());

  // Keep the two initial handshake responses in flight until /auth/me has
  // accepted the new access token. Only let bootstrap finish after both actual
  // transport workers have retried with that bearer.
  let fixture = std::thread::spawn(move || {
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut initial = HashSet::new();
    let mut reconnected = HashSet::new();
    let mut pending_handshakes = Vec::new();
    let mut pending_workspaces = None;
    let mut me_ok = false;
    let mut refresh_count = 0;
    while Instant::now() < deadline {
      let (stream, _) = match listener.accept() {
        Ok(client) => client,
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
          std::thread::sleep(Duration::from_millis(2));
          continue;
        }
        Err(e) => panic!("{e}"),
      };
      let (path, bearer) = request(&stream);
      if path.starts_with("/ws/") {
        match bearer.as_str() {
          "Bearer expired" => {
            initial.insert(path);
            pending_handshakes.push(stream);
          }
          "Bearer fresh" => {
            reconnected.insert(path);
            reply(stream, "503 Service Unavailable", "{}");
          }
          _ => panic!("cold-start WebSocket missing restored bearer"),
        }
      } else if path == "/api/auth/me" && bearer == "Bearer expired" {
        reply(stream, "401 Unauthorized", "{}");
      } else if path == "/api/auth/refresh" {
        refresh_count += 1;
        reply_rotation(stream, user);
      } else if path == "/api/auth/me" && bearer == "Bearer fresh" {
        me_ok = true;
        reply(
          stream,
          "200 OK",
          &serde_json::json!({"id":user,"display_name":"A"}).to_string(),
        );
      } else if path == "/api/workspaces" && bearer == "Bearer fresh" {
        pending_workspaces = Some(stream);
      } else {
        reply(stream, "404 Not Found", "{}");
      }
      if me_ok {
        for handshake in pending_handshakes.drain(..) {
          reply(handshake, "401 Unauthorized", "{}");
        }
      }
      if initial.len() == 2
        && reconnected == initial
        && let Some(s) = pending_workspaces.take()
      {
        reply(s, "200 OK", r#"{"workspaces":[]}"#);
        assert_eq!(refresh_count, 1);
        return;
      }
    }
    panic!(
      "startup timed out, initial={initial:?}, reconnected={reconnected:?}, refreshes={refresh_count}, me_ok={me_ok}"
    );
  });
  let mut app = start_cached_app(server, user);
  let deadline = Instant::now() + Duration::from_secs(14);
  while !fixture.is_finished() && Instant::now() < deadline {
    app.settle();
    std::thread::sleep(Duration::from_millis(5));
  }
  fixture.join().unwrap();
  app.wait_for("暂无云端工作区").unwrap();
  assert!(!app.screen().matches("id:cloud-relogin-banner").unwrap());
}

#[test]
fn opening_a_second_cached_page_during_the_me_retry_keeps_it_online() {
  let listener = TcpListener::bind("127.0.0.1:0").unwrap();
  let server = format!("http://{}", listener.local_addr().unwrap());
  let user = Uuid::new_v4();
  let (send, requests) = std::sync::mpsc::channel();
  let fixture = std::thread::spawn(move || {
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(12);
    let page_suffix = format!("/documents/{SECOND_PAGE}/markdown?stored_links=true");
    let mut refresh_count = 0;
    while Instant::now() < deadline {
      let Ok((stream, _)) = listener.accept() else {
        std::thread::sleep(Duration::from_millis(2));
        continue;
      };
      let (path, bearer) = request(&stream);
      match path.as_str() {
        "/api/auth/me" if bearer == "Bearer expired" => reply(stream, "401 Unauthorized", "{}"),
        "/api/auth/refresh" => {
          refresh_count += 1;
          reply_rotation(stream, user);
        }
        "/api/auth/me" if bearer == "Bearer fresh" => send.send(("me", stream)).unwrap(),
        p if p.ends_with(&page_suffix) && bearer == "Bearer fresh" => {
          send.send(("page", stream)).unwrap()
        }
        "/api/workspaces" if bearer == "Bearer fresh" => {
          reply(stream, "200 OK", r#"{"workspaces":[]}"#);
          assert_eq!(refresh_count, 1);
          return;
        }
        _ => reply(stream, "503 Service Unavailable", "{}"),
      }
    }
    panic!("cached-page startup did not finish");
  });
  let mut app = start_cached_app(server, user);
  let next_request = |app: &mut Headless, expected| {
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
      app.settle();
      if let Ok((name, stream)) = requests.recv_timeout(Duration::from_millis(10)) {
        assert_eq!(name, expected);
        return stream;
      }
    }
    panic!("expected {expected} request");
  };
  let pending_me = next_request(&mut app, "me");
  app.press("id:sidebar-row-1").unwrap();
  app.wait_for("第二页缓存正文").unwrap();
  let pending_page = next_request(&mut app, "page");
  // A cached page can already be owned by the CRDT editor. The Markdown
  // fetch verifies authentication independently of which body is displayed.
  reply(pending_page, "200 OK", r#"{"markdown":"第二页缓存正文"}"#);
  app.wait_for("第二页缓存正文").unwrap();
  assert!(!app.screen().matches("id:cloud-relogin-banner").unwrap());
  reply(
    pending_me,
    "200 OK",
    &serde_json::json!({"id":user,"display_name":"A"}).to_string(),
  );
  app.wait_for("暂无云端工作区").unwrap();
  assert!(!app.screen().matches("id:cloud-relogin-banner").unwrap());
  fixture.join().unwrap();
}

#[test]
fn rejected_session_cannot_be_restored_by_an_older_bootstrap() {
  let listener = TcpListener::bind("127.0.0.1:0").unwrap();
  let user = Uuid::new_v4();
  let server = format!("http://{}", listener.local_addr().unwrap());
  // Hold the last bootstrap response while a socket discovers a revoked refresh.
  let fixture = std::thread::spawn(move || {
    listener.set_nonblocking(true).unwrap();
    let mut pending_handshakes = Vec::new();
    let mut bootstrap = None;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
      let Ok((stream, _)) = listener.accept() else {
        std::thread::sleep(Duration::from_millis(2));
        continue;
      };
      let (path, _) = request(&stream);
      match path.as_str() {
        "/api/auth/me" => reply(
          stream,
          "200 OK",
          &serde_json::json!({"id":user,"display_name":"A"}).to_string(),
        ),
        "/api/workspaces" => bootstrap = Some(stream),
        "/api/auth/refresh" => {
          reply(stream, "401 Unauthorized", "{}");
          return bootstrap.expect("bootstrap is awaiting workspaces");
        }
        p if p.starts_with("/ws/") => pending_handshakes.push(stream),
        _ => reply(stream, "404 Not Found", "{}"),
      }
      if bootstrap.is_some() {
        for socket in pending_handshakes.drain(..) {
          reply(socket, "401 Unauthorized", "{}");
        }
      }
    }
    panic!("did not reach a rejected refresh during bootstrap");
  });
  let mut app = start_cached_app(server, user);
  app
    .wait_for_within("id:cloud-relogin-banner", Duration::from_secs(12))
    .unwrap();
  let pending_bootstrap = fixture.join().unwrap();
  reply(pending_bootstrap, "200 OK", r#"{"workspaces":[]}"#);
  // Pump native HTTP completions after the stale response. Applying it would
  // replace the cached workspace and remove the re-login banner.
  let until = Instant::now() + Duration::from_millis(500);
  while Instant::now() < until {
    app.settle();
    assert!(
      app
        .screen()
        .texts()
        .iter()
        .any(|t| t.contains("云端登录已过期"))
    );
    std::thread::sleep(Duration::from_millis(5));
  }
  app.wait_for("本地缓存").unwrap();
}

#[test]
fn ws_rejection_expires_access_only_logins_but_preserves_an_uninitialized_connection() {
  use std::future::Future;
  use std::task::{Context, Poll, Waker};

  for access in [None, Some("old-bearer".to_owned())] {
    let expect_expired = access.is_some();
    let shared = Rc::new(RefCell::new(CloudConnector::new(CloudConfig {
      server_url: "https://example.invalid".into(),
      email: None,
      access_token: access,
    })));
    let mut refresh = std::pin::pin!(refresh_shared_connector(&shared));
    let Poll::Ready(Err(err)) = refresh
      .as_mut()
      .poll(&mut Context::from_waker(Waker::noop()))
    else {
      panic!("a native connector without a refresh token cannot send a refresh");
    };
    assert_eq!(is_session_expired_error(&err), expect_expired);
  }
}

#[test]
fn only_confirmed_authentication_failures_expire_sessions() {
  assert!(is_session_expired_error(
    "token refresh failed: HTTP error: 401 Unauthorized"
  ));
  assert!(is_session_expired_error(ACCESS_ONLY_SESSION_EXPIRED));
  for error in [
    "authentication required",
    "GET /api/workspaces failed: http status: 401",
    "token refresh failed: http status: 503",
    "token refresh failed: connection reset",
    "token refresh failed: http status: 429",
    "invalid refresh response: missing access token",
  ] {
    assert!(!is_session_expired_error(error), "{error}");
  }
}

#[test]
fn workspace_refresh_failure_keeps_cached_page_readable_without_error_overlay() {
  let listener = TcpListener::bind("127.0.0.1:0").unwrap();
  let server = format!("http://{}", listener.local_addr().unwrap());
  let user = Uuid::new_v4();
  let ws1 = Uuid::new_v4();
  let ws2 = Uuid::new_v4();
  let doc1 = Uuid::new_v4();
  let doc2 = Uuid::new_v4();

  let (tx_failed, rx_failed) = std::sync::mpsc::channel::<()>();
  let fixture = std::thread::spawn(move || {
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut sent_fail = false;
    while Instant::now() < deadline {
      let Ok((stream, _)) = listener.accept() else {
        std::thread::sleep(Duration::from_millis(2));
        continue;
      };
      let (path, _) = request(&stream);
      match path.as_str() {
        "/api/auth/me" => reply(
          stream,
          "200 OK",
          &serde_json::json!({"id":user,"display_name":"A"}).to_string(),
        ),
        "/api/workspaces" => reply(
          stream,
          "200 OK",
          &serde_json::json!({
            "workspaces": [
              {"id": ws1, "name": "工作区一", "page_count": 1, "role": "owner"},
              {"id": ws2, "name": "linux", "page_count": 1, "role": "owner"}
            ]
          })
          .to_string(),
        ),
        p if p == format!("/api/workspaces/{ws1}/views") => reply(
          stream,
          "200 OK",
          &serde_json::json!({
            "views": [
              {"id": doc1, "workspace_id": ws1, "object_id": doc1, "object_type": "page", "name": "首页", "parent_view_id": null, "position": "0000000010", "is_deleted": false}
            ]
          })
          .to_string(),
        ),
        p if p == format!("/api/workspaces/{ws1}/trash") => {
          reply(stream, "200 OK", r#"{"views":[]}"#)
        }
        p if p == format!("/api/workspaces/{ws2}/views") => {
          reply(stream, "503 Service Unavailable", r#"{"error":"dns timeout"}"#);
          if !sent_fail {
            sent_fail = true;
            let _ = tx_failed.send(());
          }
        }
        _ => reply(stream, "404 Not Found", "{}"),
      }
    }
  });

  struct TwoWsApp;
  #[derive(Clone, PartialEq, Props)]
  struct TwoWsProps {
    server: String,
    user: String,
    ws1: String,
    ws2: String,
    doc1: String,
    doc2: String,
  }
  impl Component for TwoWsApp {
    type Props = TwoWsProps;
    type Event = NoEvent;
    fn view(props: Self::Props, _scope: Scope<Self::Event>) -> impl IntoElement {
      crate::install_mica_theme();
      let user = Uuid::parse_str(&props.user).unwrap();
      let ws1 = Uuid::parse_str(&props.ws1).unwrap();
      let ws2 = Uuid::parse_str(&props.ws2).unwrap();
      let doc1 = Uuid::parse_str(&props.doc1).unwrap();
      let doc2 = Uuid::parse_str(&props.doc2).unwrap();
      let vault = VaultStore::in_memory();
      let origin = mica_client::cloud_cache_origin(&props.server, &user.to_string()).unwrap();
      vault.set_active_origin(&props.server).unwrap();
      vault
        .save_server_credential_full(
          &props.server,
          "a@example.test",
          &user.to_string(),
          "tok",
          "r0",
        )
        .unwrap();
      vault
        .replace_origin_workspaces(&origin, &[(ws1, "工作区一".into()), (ws2, "linux".into())])
        .unwrap();
      vault
        .save_view(
          &origin,
          &crate::app_modals::make_view(ws1, doc1, "首页", "page", None, "0000000010"),
        )
        .unwrap();
      vault.save_markdown(&origin, doc1, "首页正文内容").unwrap();
      vault
        .save_view(
          &origin,
          &crate::app_modals::make_view(ws2, doc2, "前言", "page", None, "0000000010"),
        )
        .unwrap();
      vault
        .save_markdown(&origin, doc2, "前言离线正文内容")
        .unwrap();
      crate::render_mica_app(vault, true)
    }
  }

  let mut cfg = EngineConfig::new(windowed_root_with::<TwoWsApp>(move || TwoWsProps {
    server: server.clone(),
    user: user.to_string(),
    ws1: ws1.to_string(),
    ws2: ws2.to_string(),
    doc1: doc1.to_string(),
    doc2: doc2.to_string(),
  }));
  cfg.viewport = size(px(1024.0), px(768.0));
  let mut app = Headless::start(cfg).unwrap();

  app
    .wait_for_within("首页正文内容", Duration::from_secs(8))
    .unwrap();
  app.press("id:workspace-switcher-btn").unwrap();
  app.wait_for("linux").unwrap();
  app.press("linux").unwrap();
  app
    .wait_for_within("前言离线正文内容", Duration::from_secs(5))
    .unwrap();

  rx_failed
    .recv_timeout(Duration::from_secs(8))
    .expect("refresh_workspace must have attempted GET /views for ws2");
  let until = Instant::now() + Duration::from_millis(400);
  while Instant::now() < until {
    app.settle();
    assert!(
      app
        .screen()
        .layout_nodes()
        .iter()
        .all(|n| n.test_id.as_deref() != Some("doc-load-error-overlay")),
      "failed background workspace refresh must NOT cover a readable cached page with doc-load-error-overlay"
    );
    std::thread::sleep(Duration::from_millis(10));
  }
  app.wait_for("前言离线正文内容").unwrap();
  drop(app);
  drop(fixture);
}

/// Regression: when a cached cloud workspace starts up (or refreshes),
/// `apply_bootstrap` / `refresh_workspace` lands on the already-open page.
/// It MUST NOT overwrite the live CRDT session with `load_markdown` (which used
/// to reset `crdt_synced = false` while `open_cloud_doc` returned early, causing
/// `PATCH /markdown` `replace_all` to race with typing — yanking the caret to
/// offset 0 on line 1 and duplicating blocks on line 2+).
#[test]
fn cached_cloud_bootstrap_preserves_crdt_session_and_never_fires_replace_all_patch() {
  let user = Uuid::new_v4();
  let ws = Uuid::new_v4();
  let doc = Uuid::new_v4();
  let view_id = Uuid::new_v4();
  let listener = TcpListener::bind("127.0.0.1:0").unwrap();
  let addr = listener.local_addr().unwrap();
  let server = format!("http://{addr}");

  let (tx_boot_done, rx_boot_done) = std::sync::mpsc::channel();
  let patch_called = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
  let patch_called_bg = patch_called.clone();
  let server_handle = std::thread::spawn(move || {
    let mut boot_signaled = false;
    while let Ok((stream, _)) = listener.accept() {
      let (method, path, ..) = request_full(&stream);
      if path == "/api/auth/me" {
        let body = serde_json::json!({
          "id": user, "email": "a@example.test", "display_name": "A", "created_at": "2026-01-01T00:00:00Z"
        });
        reply(stream, "200 OK", &body.to_string());
      } else if path == "/api/workspaces" {
        let body = serde_json::json!({
          "workspaces": [{
            "id": ws, "name": "test", "owner_id": user, "role": "owner",
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z", "page_count": 1
          }]
        });
        reply(stream, "200 OK", &body.to_string());
      } else if path == format!("/api/workspaces/{ws}/views") {
        let body = serde_json::json!({
          "views": [{
            "id": view_id, "workspace_id": ws, "parent_view_id": null, "object_id": doc,
            "object_type": "document", "name": "test", "position": "0000000010",
            "is_deleted": false, "created_by": user,
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
          }]
        });
        reply(stream, "200 OK", &body.to_string());
      } else if path.ends_with("/trash") {
        reply(stream, "200 OK", r#"{"views":[]}"#);
        if !boot_signaled {
          boot_signaled = true;
          let _ = tx_boot_done.send(());
        }
      } else if path == format!("/api/workspaces/{ws}/documents/{doc}/markdown") {
        if method.eq_ignore_ascii_case("PATCH") {
          patch_called_bg.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        reply(stream, "200 OK", r#"{"markdown":"初始行"}"#);
      } else {
        reply(stream, "404 Not Found", "{}");
      }
    }
  });

  #[derive(Clone, PartialEq, Props)]
  struct CloudEditProps {
    server: String,
    user: String,
    ws: String,
    doc: String,
    view_id: String,
  }
  struct CloudEditApp;
  impl Component for CloudEditApp {
    type Props = CloudEditProps;
    type Event = NoEvent;

    fn view(props: Self::Props, _scope: Scope<Self::Event>) -> impl IntoElement {
      crate::install_mica_theme();
      let user = Uuid::parse_str(&props.user).unwrap();
      let ws = Uuid::parse_str(&props.ws).unwrap();
      let doc = Uuid::parse_str(&props.doc).unwrap();
      let view_id = Uuid::parse_str(&props.view_id).unwrap();
      let vault = VaultStore::in_memory();
      let origin = mica_client::cloud_cache_origin(&props.server, &user.to_string()).unwrap();
      vault.set_active_origin(&props.server).unwrap();
      vault
        .save_server_credential_full(
          &props.server,
          "a@example.test",
          &user.to_string(),
          "tok",
          "r0",
        )
        .unwrap();
      vault
        .replace_origin_workspaces(&origin, &[(ws, "test".into())])
        .unwrap();
      let mut v = crate::app_modals::make_view(ws, doc, "test", "page", None, "0000000010");
      v.id = view_id;
      vault.save_view(&origin, &v).unwrap();
      vault.save_markdown(&origin, doc, "初始行").unwrap();
      crate::render_mica_app(vault, true)
    }
  }

  let mut cfg = EngineConfig::new(windowed_root_with::<CloudEditApp>(move || CloudEditProps {
    server: server.clone(),
    user: user.to_string(),
    ws: ws.to_string(),
    doc: doc.to_string(),
    view_id: view_id.to_string(),
  }));
  cfg.viewport = size(px(1024.0), px(768.0));
  let mut app = Headless::start(cfg).unwrap();

  app
    .wait_for_within("初始行", Duration::from_secs(8))
    .unwrap();
  rx_boot_done
    .recv_timeout(Duration::from_secs(8))
    .expect("bootstrap must complete");
  std::thread::sleep(Duration::from_millis(120));
  app.settle();

  // Type on line 1, press Enter, type line 2, wait past 300ms dirty + 600ms cloud-patch timers.
  app.press("id:block-text-0").unwrap();
  app.press_key("end").unwrap();
  app.type_text("id:mica-editor-ime-sink", "测试").unwrap();
  app.wait_for("初始行测试").unwrap();
  app.press_key("enter").unwrap();
  app.type_text("id:mica-editor-ime-sink", "工作").unwrap();
  app.wait_for("工作").unwrap();
  let deadline = Instant::now() + Duration::from_millis(1100);
  while Instant::now() < deadline {
    app.settle();
    std::thread::sleep(Duration::from_millis(20));
  }

  assert!(
    !patch_called.load(std::sync::atomic::Ordering::SeqCst),
    "live CRDT-owned cloud page must NEVER fall back to HTTP PATCH /markdown (replace_all)"
  );
  let work_count = app
    .screen()
    .texts()
    .iter()
    .filter(|t| t.trim() == "工作")
    .count();
  assert_eq!(
    work_count,
    1,
    "line 2 text must appear exactly once, never duplicated: {:?}",
    app.screen().texts()
  );

  drop(app);
  drop(server_handle);
}

#[test]
fn cloud_md_cache_isolates_origins_and_clears_on_logout() {
  clear_cloud_markdown_cache();
  let doc_id = Uuid::new_v4();
  let orig_a = r#"["https://mica.example","acct-a"]"#;
  let orig_b = r#"["https://mica.example","acct-b"]"#;

  remember_cloud_markdown(orig_a, doc_id, "# ib_write_bw\n\nRDMA write test");
  assert_eq!(
    cached_cloud_markdown(orig_a, doc_id).as_deref(),
    Some("# ib_write_bw\n\nRDMA write test")
  );
  assert_eq!(
    cached_cloud_markdown(orig_b, doc_id),
    None,
    "account-scoped origins must stay strictly isolated"
  );
  assert_eq!(
    cached_cloud_markdown("local", doc_id),
    None,
    "local origin must not use the cloud preview cache"
  );

  clear_cloud_markdown_cache();
  assert_eq!(cached_cloud_markdown(orig_a, doc_id), None);
}

#[test]
fn join2_and_join3_complete_concurrent_futures() {
  use std::future::Future;
  use std::task::{Context, Poll, Waker};

  let waker = Waker::noop();
  let mut cx = Context::from_waker(waker);
  let mut f2 = std::pin::pin!(join2(async { 11u32 }, async { "views" }));
  let Poll::Ready((a, b)) = f2.as_mut().poll(&mut cx) else {
    panic!("join2 of ready futures must complete immediately");
  };
  assert_eq!((a, b), (11, "views"));

  let mut f3 = std::pin::pin!(join3(async { 1 }, async { 2 }, async { 3 }));
  let Poll::Ready((x, y, z)) = f3.as_mut().poll(&mut cx) else {
    panic!("join3 of ready futures must complete immediately");
  };
  assert_eq!((x, y, z), (1, 2, 3));
}

/// The server stops right after creating a page, before it could answer, and is
/// then away for a moment: the page must be neither lost nor created twice.
#[test]
fn an_import_waits_for_the_server_and_creates_the_page_once() {
  use super::outage::Outage;
  use std::sync::{Arc, Mutex};

  static TARGET: Mutex<Option<(String, Uuid)>> = Mutex::new(None);
  let ws = Uuid::new_v4();
  let listener = TcpListener::bind("127.0.0.1:0").unwrap();
  *TARGET.lock().unwrap() = Some((format!("http://{}", listener.local_addr().unwrap()), ws));
  let seen: Arc<Mutex<Vec<String>>> = Arc::default();
  let log = seen.clone();
  std::thread::spawn(move || {
    let mut created = Vec::new();
    while let Ok((stream, _)) = listener.accept() {
      let (method, path, _, sent) = request_full(&stream);
      let nth = {
        let mut log = log.lock().unwrap();
        log.push(format!("{method} {}", path.rsplit('/').next().unwrap()));
        log.len()
      };
      if method == "POST" {
        let sent: serde_json::Value = serde_json::from_str(&sent).unwrap();
        created.push(serde_json::json!({
          "id": sent["view_id"], "workspace_id": ws, "parent_view_id": null,
          "object_id": Uuid::new_v4(), "object_type": "document", "name": sent["name"],
          "position": "0000000010", "is_deleted": false, "created_by": Uuid::nil(),
          "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
        }));
        drop(stream);
      } else if nth == 2 {
        reply(stream, "502 Bad Gateway", "");
      } else {
        let body = serde_json::json!({ "views": created }).to_string();
        reply(stream, "200 OK", &body);
      }
    }
  });

  #[component]
  fn Importing() -> impl IntoElement {
    let (server_url, ws) = TARGET.lock().unwrap().clone().unwrap();
    let (waits, result) = (signal(0), signal(String::new()));
    spawn(async move {
      let mut conn = CloudConnector::new(CloudConfig {
        server_url,
        access_token: Some("tok".into()),
        email: None,
      });
      let outage = Outage {
        stopped: &|| false,
        waiting: &|| waits.set(waits.get_untracked() + 1),
        gave_up: false.into(),
      };
      let id = Uuid::new_v4();
      let made = outage
        .create(&mut conn, ws, id, |c| async move {
          c.create_document(ws, "页面", None, Some(id)).await
        })
        .await;
      result.set(match made {
        Ok((view, _)) if view.id == id => {
          format!("{} 等了 {} 次", view.name, waits.get_untracked())
        }
        other => format!("{other:?}"),
      });
    });
    view().flex_1().child(text(move || result.get()))
  }

  let mut config = EngineConfig::new(windowed_root::<Importing>());
  config.viewport = size(px(600.0), px(300.0));
  let mut app = Headless::start(config).unwrap();
  app
    .wait_for_within("页面 等了 1 次", Duration::from_secs(15))
    .unwrap();
  assert_eq!(
    *seen.lock().unwrap(),
    ["POST documents", "GET views", "GET views"]
  );
}
