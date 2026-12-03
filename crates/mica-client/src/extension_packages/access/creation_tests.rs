use super::*;
use crate::extension_packages::access::{AccessContext, FolderScope};
use crate::extension_packages::tests::{Temp, run};
use crate::{ClaimTracker, WorldOrigin};
use base64::{Engine, engine::general_purpose::STANDARD};
use mica_api_types::View;
use serde_json::json;

const ID: &str = "example.page-maker";
fn host(ws: Uuid) -> SessionAccess {
  SessionAccess::new(
    AccessContext::local(ws),
    ClaimTracker::new(WorldOrigin::Local).switch_workspace(Some(ws)),
  )
  .unwrap()
}
fn folder(ws: Uuid, name: &str, parent: Option<Uuid>) -> View {
  let id = Uuid::new_v4();
  serde_json::from_value(json!({"id":id,"object_id":id,"object_type":"folder","workspace_id":ws,"parent_view_id":parent,"name":name,"position":"01"})).unwrap()
}
fn installed() -> (
  Temp,
  PackageStore,
  crate::extension_packages::InstalledPackage,
) {
  let root = Temp::new();
  let packages = run(PackageStore::open_at(&root.0)).unwrap();
  let manifest = "id='example.page-maker'\nname='Creator'\nversion='1.0.0'\napi_version=1\nmodule='p.wasm'\n[[commands]]\nid='create'\nentrypoints=['palette']\npermissions=['pages.create']";
  let wasm = b"\0asm\x01\0\0\0";
  let raw = json!({"manifest":manifest,"manifest_sha256":crate::sha256_hex(manifest.as_bytes()),"resources":{"p.wasm":{"sha256":crate::sha256_hex(wasm),"base64":STANDARD.encode(wasm)}}});
  run(packages.install(&raw.to_string())).unwrap();
  run(packages.set_enabled(ID, true)).unwrap();
  let pkg = run(packages.list()).unwrap().pop().unwrap();
  (root, packages, pkg)
}

#[test]
fn plugin_creation_sqlite_restart_resolves_lost_ack_and_rechecks_folder_and_grants() {
  let (root, packages, pkg) = installed();
  let ws = Uuid::new_v4();
  let session = host(ws);
  let vault_path = root.0.join("vault.db");
  let vault = VaultStore::open_at(vault_path.to_str().unwrap()).unwrap();
  vault.save_workspace_name("local", ws, "Home").unwrap();
  let allowed = folder(ws, "Allowed", None);
  let escape = folder(ws, "Other", None);
  let mut nested = folder(ws, "Nested", Some(allowed.id));
  for f in [&allowed, &nested, &escape] {
    vault.save_view("local", f).unwrap()
  }
  let draft = NewPage {
    operation: Uuid::new_v4(),
    folder: Some(nested.id),
    title: "读书".into(),
    markdown: "正文 😀".into(),
  };
  assert!(run(session.prepare_creation(&packages, ID, "create", None, draft.clone())).is_err());
  run(session.grant(
    &packages,
    &pkg,
    "create",
    Permission::PagesCreate,
    FolderScope::Folder(allowed.id),
  ))
  .unwrap();
  run(session.prepare_creation(&packages, ID, "create", None, draft.clone())).unwrap();
  assert!(
    run(host(Uuid::new_v4()).pending_creations(&packages))
      .unwrap()
      .is_empty()
  );
  let mut changed = draft.clone();
  changed.markdown = "不同".into();
  assert!(run(session.prepare_creation(&packages, ID, "create", None, changed)).is_err());
  // The page commit succeeded but the acknowledgement never reached the intent queue.
  let digest = crate::sha256_hex(&serde_json::to_vec(&draft).unwrap());
  let current_target = super::super::AccessTarget::from_tree(
    &crate::PageTreeModel::new(vault.list_workspace_views("local", ws)),
    ws,
    nested.id,
  )
  .unwrap();
  let call = run(session.begin(&packages, ID, "create", Permission::PagesCreate, None)).unwrap();
  let accepted = run(session.accept(&packages, call, &current_target)).unwrap();
  let committed = vault
    .create_plugin_page(ws, Some(allowed.id), &draft, &digest, |tx| {
      session.commit_local_creation(&packages, &accepted, tx)
    })
    .unwrap();
  drop(vault);
  drop(packages);
  let packages = run(PackageStore::open_at(&root.0)).unwrap();
  let vault = VaultStore::open_at(vault_path.to_str().unwrap()).unwrap();
  let session = host(ws);
  assert_eq!(
    run(session.pending_creations(&packages)).unwrap(),
    vec![draft.operation]
  );
  let receipt =
    run(session.retry_creation(&packages, draft.operation, CreateSource::Local(&vault))).unwrap();
  assert_eq!(receipt, committed);
  assert!(
    vault
      .load_markdown("local", receipt.document_id)
      .unwrap()
      .contains("正文 😀")
  );
  assert!(
    run(session.pending_creations(&packages))
      .unwrap()
      .is_empty()
  );
  let mut fresh = draft.clone();
  fresh.operation = Uuid::new_v4();
  run(session.prepare_creation(&packages, ID, "create", None, fresh.clone())).unwrap();
  nested.parent_view_id = Some(escape.id);
  vault.save_view("local", &nested).unwrap();
  assert!(
    run(session.retry_creation(&packages, fresh.operation, CreateSource::Local(&vault))).is_err()
  );
  nested.parent_view_id = Some(allowed.id);
  vault.save_view("local", &nested).unwrap();
  run(session.revoke(&packages, ID, "create", Permission::PagesCreate)).unwrap();
  run(session.grant(
    &packages,
    &pkg,
    "create",
    Permission::PagesCreate,
    FolderScope::Workspace,
  ))
  .unwrap();
  assert!(
    run(session.retry_creation(&packages, fresh.operation, CreateSource::Local(&vault))).is_err()
  );
  assert_eq!(
    vault
      .list_workspace_views("local", ws)
      .iter()
      .filter(|v| v.object_type == "page")
      .count(),
    1
  );
  run(session.discard_creation(&packages, fresh.operation)).unwrap();
  // A cancellation between staging the view and committing the vault rolls
  // back the CRDT, the tree row and the receipt together.
  let call = run(session.begin(&packages, ID, "create", Permission::PagesCreate, None)).unwrap();
  let accepted = run(session.accept(&packages, call, &current_target)).unwrap();
  let digest = crate::sha256_hex(&serde_json::to_vec(&fresh).unwrap());
  let refused = vault.create_plugin_page(ws, None, &fresh, &digest, |tx| {
    // A different window revokes the grant without sharing a SessionAccess.
    let other = host(ws);
    run(other.revoke(&packages, ID, "create", Permission::PagesCreate)).unwrap();
    session.commit_local_creation(&packages, &accepted, tx)
  });
  assert!(refused.is_err());
  assert_eq!(
    vault
      .list_workspace_views("local", ws)
      .iter()
      .filter(|v| v.object_type == "page")
      .count(),
    1
  );
  assert!(
    run(session.pending_creations(&packages))
      .unwrap()
      .is_empty()
  );
}

#[test]
fn plugin_creation_cloud_disconnect_retains_exact_request_across_restart() {
  use std::io::{BufRead, BufReader, Read, Write};
  let (root, packages, pkg) = installed();
  let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
  let server = format!("http://{}", listener.local_addr().unwrap());
  let ws = Uuid::new_v4();
  let user = Uuid::new_v4();
  let scope = Uuid::new_v4();
  let cloud = |actor: Uuid| {
    SessionAccess::new(
      AccessContext::cloud(&server, &actor.to_string(), ws).unwrap(),
      ClaimTracker::new(WorldOrigin::Cloud {
        server_url: server.clone(),
      })
      .switch_workspace(Some(ws)),
    )
    .unwrap()
  };
  let alice = cloud(user);
  let bob = cloud(Uuid::new_v4());
  run(alice.grant(
    &packages,
    &pkg,
    "create",
    Permission::PagesCreate,
    FolderScope::Folder(scope),
  ))
  .unwrap();
  let page = NewPage {
    operation: Uuid::new_v4(),
    folder: Some(scope),
    title: "重试".into(),
    markdown: "断线后".into(),
  };
  run(alice.prepare_creation(&packages, ID, "create", None, page.clone())).unwrap();
  assert!(run(bob.pending_creations(&packages)).unwrap().is_empty());
  let connector = CloudConnector::new(crate::net::CloudConfig {
    server_url: server.clone(),
    access_token: Some("test-only".into()),
    email: None,
  })
  .with_user_id(Some(user.to_string()));
  assert!(
    run(bob.retry_creation(&packages, page.operation, CreateSource::Online(&connector))).is_err()
  );
  let expected = CreateOutcome {
    view_id: Uuid::new_v4(),
    document_id: Uuid::new_v4(),
  };
  let op = page.operation;
  let service = std::thread::spawn(move || {
    let mut original = None;
    for attempt in 0..3 {
      let (mut stream, _) = listener.accept().unwrap();
      stream
        .set_read_timeout(Some(std::time::Duration::from_secs(7)))
        .unwrap();
      let mut input = BufReader::new(stream.try_clone().unwrap());
      let mut line = String::new();
      assert!(
        input.read_line(&mut line).unwrap() > 0,
        "missing request line"
      );
      assert!(line.starts_with(&format!("POST /api/workspaces/{ws}/extension-pages ")));
      let mut size = 0;
      loop {
        line.clear();
        assert!(
          input.read_line(&mut line).unwrap() > 0,
          "incomplete headers"
        );
        if line == "\r\n" {
          break;
        }
        if let Some((key, value)) = line.split_once(':')
          && key.eq_ignore_ascii_case("Content-Length")
        {
          size = value.trim().parse().unwrap();
        }
      }
      let mut body = vec![0; size];
      input.read_exact(&mut body).unwrap();
      let request: CreateRequest = serde_json::from_slice(&body).unwrap();
      assert_eq!(request.expected_user, user);
      assert_eq!(request.granted_folder, Some(scope));
      assert_eq!(request.page.operation, op);
      if attempt == 0 {
        original = Some(body);
        continue;
      }
      assert_eq!(Some(body), original);
      let result = serde_json::to_string(&expected).unwrap();
      write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",result.len(),result).unwrap();
      drop(stream);
      drop(input);

      let (mut stream, _) = listener.accept().unwrap();
      stream
        .set_read_timeout(Some(std::time::Duration::from_secs(7)))
        .unwrap();
      let mut input = BufReader::new(stream.try_clone().unwrap());
      line.clear();
      assert!(input.read_line(&mut line).unwrap() > 0);
      assert!(line.starts_with(&format!("GET /api/workspaces/{ws}/views ")));
      loop {
        line.clear();
        assert!(input.read_line(&mut line).unwrap() > 0);
        if line == "\r\n" {
          break;
        }
      }
      if attempt == 1 {
        stream
          .write_all(
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
          )
          .unwrap();
      } else {
        let result = json!({"views": [{
          "id": expected.view_id, "object_id": expected.document_id,
          "workspace_id": ws, "parent_view_id": scope, "object_type": "document",
          "name": "服务端页面标题", "position": "01"
        }]})
        .to_string();
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",result.len(),result).unwrap();
      }
    }
  });
  assert!(run(alice.retry_creation(&packages, op, CreateSource::Online(&connector))).is_err());
  drop(alice);
  drop(packages);
  let reopened = run(PackageStore::open_at(&root.0)).unwrap();
  let alice = cloud(user);
  assert_eq!(run(alice.pending_creations(&reopened)).unwrap(), vec![op]);
  // The POST acknowledgement reached the client, but the sidebar row could not
  // be read. Reopen the store again to exercise the actual reconnect source.
  assert!(run(alice.retry_created_view(&reopened, op, CreateSource::Online(&connector))).is_err());
  drop(alice);
  drop(reopened);
  let reopened = run(PackageStore::open_at(&root.0)).unwrap();
  let alice = cloud(user);
  assert_eq!(run(alice.pending_creations(&reopened)).unwrap(), vec![op]);
  let row = run(alice.retry_created_view(&reopened, op, CreateSource::Online(&connector))).unwrap();
  assert_eq!(
    (row.id, row.object_id),
    (expected.view_id, expected.document_id)
  );
  assert_eq!((row.workspace_id, row.parent_view_id), (ws, Some(scope)));
  assert_eq!(row.name, "服务端页面标题");
  service.join().unwrap();
  assert!(run(alice.pending_creations(&reopened)).unwrap().is_empty());
}
