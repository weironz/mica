use super::access::{AccessContext, AccessTarget, FolderScope, SessionAccess};
use super::*;
use crate::{ClaimTracker, WorldOrigin};
use mica_plugin_protocol::manifest::Permission;
use serde_json::json;
use uuid::Uuid;

use super::tests::{Temp, run};

const PKG: &str = "example.reader";
const CMD: &str = "append";
const INSERT: Permission = Permission::EditorInsert;
const SERVER: &str = "https://mica.example";

fn setup() -> (Temp, PackageStore) {
  use base64::Engine;
  let root = Temp::new();
  let store = run(PackageStore::open_at(&root.0)).unwrap();
  let text = "Note";
  let manifest = format!(
    "id='{PKG}'\nname='Reader'\nversion='1.0.0'\napi_version=1\nmodule='plugin.wasm'\n[[renderers]]\nfence='mica-example-reader-render'\n[[commands]]\nid='{CMD}'\nentrypoints=['palette']\ntemplate='note.md'\npermissions=['editor.insert']\n[[themes]]\nid='paper'\npath='paper.json'\n"
  );
  let resource = |data: &str| json!({"base64":base64::engine::general_purpose::STANDARD.encode(data.as_bytes()),"sha256":crate::sha256_hex(data.as_bytes())});
  let raw = json!({"manifest_sha256":crate::sha256_hex(manifest.as_bytes()),"manifest":manifest,"resources":{"note.md":resource(text),"paper.json":resource("{}"),"plugin.wasm":resource("\0asm\x01\0\0\0")}});
  run(store.install(&raw.to_string())).unwrap();
  run(store.set_enabled(PKG, true)).unwrap();
  (root, store)
}

fn selected(store: &PackageStore) -> InstalledPackage {
  run(store.list())
    .unwrap()
    .into_iter()
    .find(|p| p.id == PKG)
    .unwrap()
}
fn login(user: &str, server: &str, ws: Uuid) -> (ClaimTracker, SessionAccess) {
  let mut tracker = ClaimTracker::new(WorldOrigin::Cloud {
    server_url: server.into(),
  });
  let claim = tracker.switch_workspace(Some(ws));
  let host = SessionAccess::new(AccessContext::cloud(server, user, ws).unwrap(), claim).unwrap();
  (tracker, host)
}

#[test]
fn persisted_grant_is_specific_to_account_server_workspace_contribution_and_operation() {
  let (root, store) = setup();
  let ws = Uuid::new_v4();
  let (_, alice) = login("alice", SERVER, ws);
  let (_, bob) = login("bob", SERVER, ws);
  let (_, other_workspace) = login("alice", SERVER, Uuid::new_v4());
  let (_, other_server) = login("alice", "https://elsewhere.example", ws);
  run(alice.grant(
    &store,
    &selected(&store),
    CMD,
    INSERT,
    FolderScope::Workspace,
  ))
  .unwrap();
  for host in [bob, other_workspace, other_server] {
    assert!(run(host.grants(&store, PKG)).unwrap().is_empty());
    assert!(run(host.begin(&store, PKG, CMD, INSERT, None)).is_err());
  }
  for (c, op) in [
    ("paper", INSERT),
    ("mica-example-reader-render", INSERT),
    (CMD, Permission::PagesCreate),
  ] {
    assert!(run(alice.grant(&store, &selected(&store), c, op, FolderScope::Workspace)).is_err());
    assert!(run(alice.begin(&store, PKG, c, op, None)).is_err());
  }
  let reopened = run(PackageStore::open_at(&root.0)).unwrap();
  let (_, same) = login("alice", "https://MICA.example:443/", ws);
  let receipt = run(same.begin(&reopened, PKG, CMD, INSERT, None)).unwrap();
  same
    .consume(run(same.accept(&store, receipt, &AccessTarget::workspace(ws))).unwrap())
    .unwrap();
}

#[test]
fn scoped_grant_is_rechecked_against_current_folder_and_view_lifetime() {
  let (_root, store) = setup();
  let ws = Uuid::new_v4();
  let (_, host) = login("alice", SERVER, ws);
  let allowed = Uuid::new_v4();
  let other = Uuid::new_v4();
  let lease = host.open_view().unwrap();
  let view = lease.id();
  let row = |id, kind, parent: Option<Uuid>| {
    serde_json::from_value(json!({
      "id": id, "workspace_id": ws, "object_id": id, "object_type":kind,
      "parent_view_id":parent,"name":"example","position":""
    }))
    .unwrap()
  };
  let tree = crate::PageTreeModel::new(vec![
    row(allowed, "folder", None),
    row(other, "folder", None),
    row(view, "page", Some(allowed)),
  ]);
  let inside = AccessTarget::from_tree(&tree, ws, view).unwrap();
  let outside = AccessTarget::from_tree(&tree, ws, other).unwrap();
  assert!(AccessTarget::from_tree(&tree, Uuid::new_v4(), view).is_err());
  let cyclic = crate::PageTreeModel::new(vec![
    row(allowed, "folder", Some(other)),
    row(other, "folder", Some(allowed)),
  ]);
  assert!(AccessTarget::from_tree(&cyclic, ws, allowed).is_err());

  run(host.grant(
    &store,
    &selected(&store),
    CMD,
    INSERT,
    FolderScope::Folder(allowed),
  ))
  .unwrap();
  let start = || run(host.begin(&store, PKG, CMD, INSERT, Some(view))).unwrap();
  let request = start();
  assert_eq!(request.scope(), FolderScope::Folder(allowed));
  assert!(run(host.accept(&store, request, &outside)).is_err());
  let request = start();
  let abort = request.cancellation();
  drop(lease);
  run(abort.cancelled());
  assert!(run(host.accept(&store, request, &inside)).is_err());
  assert!(run(host.begin(&store, PKG, CMD, INSERT, Some(view))).is_err());
  let next = host.open_view().unwrap();
  let request = run(host.begin(&store, PKG, CMD, INSERT, Some(next.id()))).unwrap();
  let result = run(host.accept(&store, request, &inside)).unwrap();
  host.cancel_package(PKG);
  assert!(host.consume(result).is_err());
}

#[test]
fn late_result_dies_on_switch_reopen_or_relogin() {
  let (_root, store) = setup();
  let ws = Uuid::new_v4();
  let (mut tracker, host) = login("alice", SERVER, ws);
  run(host.grant(
    &store,
    &selected(&store),
    CMD,
    INSERT,
    FolderScope::Workspace,
  ))
  .unwrap();
  let ctx = AccessContext::cloud(SERVER, "alice", ws).unwrap();
  let request = run(host.begin(&store, PKG, CMD, INSERT, None)).unwrap();
  let other = Uuid::new_v4();
  host
    .switch(
      AccessContext::cloud(SERVER, "alice", other).unwrap(),
      tracker.switch_workspace(Some(other)),
    )
    .unwrap();
  host
    .switch(ctx.clone(), tracker.switch_workspace(Some(ws)))
    .unwrap();
  assert!(run(host.accept(&store, request, &AccessTarget::workspace(ws))).is_err());
  let request = run(host.begin(&store, PKG, CMD, INSERT, None)).unwrap();
  let accepted = run(host.accept(&store, request, &AccessTarget::workspace(ws))).unwrap();
  host.invalidate();
  tracker.switch_account(WorldOrigin::Cloud {
    server_url: SERVER.into(),
  });
  host
    .switch(ctx, tracker.switch_workspace(Some(ws)))
    .unwrap();
  assert!(host.consume(accepted).is_err());
}

#[test]
fn revoke_regrant_disable_and_reinstall_invalidate_old_handles() {
  let (_root, store) = setup();
  let ws = Uuid::new_v4();
  let (_, host) = login("alice", SERVER, ws);
  let grant = || {
    run(host.grant(
      &store,
      &selected(&store),
      CMD,
      INSERT,
      FolderScope::Workspace,
    ))
    .unwrap()
  };
  let start = || run(host.begin(&store, PKG, CMD, INSERT, None)).unwrap();
  grant();
  let old = start();
  let accepted = run(host.accept(&store, start(), &AccessTarget::workspace(ws))).unwrap();
  run(host.revoke(&store, PKG, CMD, INSERT)).unwrap();
  grant();
  assert!(host.consume(accepted).is_err());
  assert!(run(host.accept(&store, old, &AccessTarget::workspace(ws))).is_err());
  let old = start();
  run(store.set_enabled(PKG, false)).unwrap();
  run(store.set_enabled(PKG, true)).unwrap();
  assert!(run(host.accept(&store, old, &AccessTarget::workspace(ws))).is_err());
  let old = start();
  let envelope = run(
    store
      .backend
      .transact(false, |r| Ok(r.active(PKG)?.envelope.clone())),
  )
  .unwrap();
  run(store.uninstall(PKG, false)).unwrap();
  run(store.install(&envelope)).unwrap();
  run(store.set_enabled(PKG, true)).unwrap();
  assert!(run(host.grants(&store, PKG)).unwrap().is_empty());
  assert!(run(host.accept(&store, old, &AccessTarget::workspace(ws))).is_err());
}

#[test]
fn concurrent_registry_revoke_then_new_grant_cannot_authorize_old_result() {
  let (root, store) = setup();
  let ws = Uuid::new_v4();
  let (_, host) = login("alice", SERVER, ws);
  run(host.grant(
    &store,
    &selected(&store),
    CMD,
    INSERT,
    FolderScope::Workspace,
  ))
  .unwrap();
  let invocation = run(host.begin(&store, PKG, CMD, INSERT, None)).unwrap();
  let (revoked, ready) = std::sync::mpsc::channel();
  std::thread::scope(|scope| {
    // Separate client, SQLite connection and session, same persistent subject.
    scope.spawn(|| {
      let other_store = run(PackageStore::open_at(&root.0)).unwrap();
      let (_, other) = login("alice", SERVER, ws);
      run(other.revoke(&other_store, PKG, CMD, INSERT)).unwrap();
      run(other.grant(
        &other_store,
        &selected(&other_store),
        CMD,
        INSERT,
        FolderScope::Workspace,
      ))
      .unwrap();
      revoked.send(()).unwrap();
    });
    ready.recv().unwrap();
    assert!(run(host.accept(&store, invocation, &AccessTarget::workspace(ws))).is_err());
  });
}

#[test]
fn mismatched_owner_closes_session_and_does_not_mutate_grants() {
  let (_root, store) = setup();
  let ws = Uuid::new_v4();
  let (tracker, host) = login("alice", SERVER, ws);
  assert!(
    host
      .switch(AccessContext::local(ws), tracker.capture())
      .is_err()
  );
  assert!(
    run(host.grant(
      &store,
      &selected(&store),
      CMD,
      INSERT,
      FolderScope::Workspace
    ))
    .is_err()
  );
  let (_, same) = login("alice", SERVER, ws);
  assert!(run(same.grants(&store, PKG)).unwrap().is_empty());
}

#[test]
fn consent_for_a_replaced_package_does_not_grant_its_successor() {
  let (_root, store) = setup();
  let ws = Uuid::new_v4();
  let (_, host) = login("alice", SERVER, ws);
  let selected = selected(&store);
  let envelope = run(
    store
      .backend
      .transact(false, |r| Ok(r.active(PKG)?.envelope.clone())),
  )
  .unwrap();
  run(store.uninstall(PKG, false)).unwrap();
  let installed = run(store.install(&envelope)).unwrap();
  assert_ne!(selected.installation_id, installed.installation_id);
  run(store.set_enabled(PKG, true)).unwrap();
  assert!(run(host.grant(&store, &selected, CMD, INSERT, FolderScope::Workspace)).is_err());
  assert!(run(host.grants(&store, PKG)).unwrap().is_empty());
}
