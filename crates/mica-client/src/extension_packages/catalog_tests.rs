use super::catalog::{Catalog, verify};
use super::tests::{Temp, run};
use super::{PackageStore, Source};
use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};
use uuid::Uuid;

const ID: &str = "example.published";
fn key(b: u8) -> SigningKey {
  SigningKey::from_bytes(&[b; 32])
}
fn public(key: &SigningKey) -> String {
  STANDARD.encode(key.verifying_key().to_bytes())
}
fn sign(key: &SigningKey, domain: &str, text: &str) -> String {
  STANDARD.encode(key.sign(format!("{domain}\0{text}").as_bytes()).to_bytes())
}
fn package(version: &str, expanded: bool) -> String {
  let mut manifest = format!("id='{ID}'\nname='Test'\nversion='{version}'\napi_version=1\n");
  let resource =
    |bytes: &[u8]| json!({"base64":STANDARD.encode(bytes),"sha256":crate::sha256_hex(bytes)});
  let mut files = json!({"body.md":resource(b"Note")});
  if expanded {
    manifest.push_str("module='guest.wasm'\n[[views]]\nid='list'\nplacement='tab'\npermissions=['pages.metadata.read']\n");
    files["guest.wasm"] = resource(include_bytes!(concat!(
      env!("CARGO_MANIFEST_DIR"),
      "/../../contracts/plugins/v1/runtime/guest.wasm"
    )));
    manifest.push_str("[[commands]]\nid='extra'\ntemplate='body.md'\nentrypoints=['palette']\npermissions=['editor.insert']\n");
  }
  manifest.push_str("[[commands]]\nid='note'\ntemplate='body.md'\nentrypoints=['palette']\npermissions=['editor.insert']\n");
  json!({"manifest_sha256":crate::sha256_hex(manifest.as_bytes()),"manifest":manifest,"resources":files}).to_string()
}
fn release(author: u8, raw: &str) -> Value {
  let key = key(author);
  let digest = crate::sha256_hex(raw.as_bytes());
  json!({"publisher":"test.publisher","public_key":public(&key),"sha256":digest,"signature":sign(&key,"mica-package-v1",&digest),"package":raw})
}
fn signed(releases: Vec<Value>) -> String {
  let payload = json!({"version":1,"releases":releases}).to_string();
  json!({"signature":sign(&key(1),"mica-catalog-v1",&payload),"payload":payload}).to_string()
}
fn catalog(author: u8, raw: &str) -> Catalog {
  Catalog::from_signed(
    &signed(vec![release(author, raw)]),
    &public(&key(1)),
    "test",
  )
  .unwrap()
}
#[test]
fn catalog_signatures_bind_index_publisher_and_complete_package() {
  let raw = package("1.0.0", false);
  let mut item = release(2, &raw);
  let original = signed(vec![item.clone()]);
  assert!(Catalog::from_signed(&original, &public(&key(3)), "test").is_err());
  item["package"] = Value::String(format!("{raw} "));
  assert!(Catalog::from_signed(&signed(vec![item.clone()]), &public(&key(1)), "test").is_err());
  item = release(2, &raw);
  item["public_key"] = json!(public(&key(4)));
  assert!(Catalog::from_signed(&signed(vec![item]), &public(&key(1)), "test").is_err());
  assert!(verify("", "", b"", "").is_err());
  let built = run(Catalog::bundled()).unwrap();
  assert!(built.entries().next().is_some());
}
#[test]
fn catalog_update_preserves_running_version_across_refusal_damage_reopen_and_rollback() {
  use super::access::{AccessContext, FolderScope, SessionAccess};
  use crate::{ClaimTracker, WorldOrigin};
  use mica_plugin_protocol::manifest::Permission;
  let root = Temp::new();
  let store = run(PackageStore::open_at(&root.0)).unwrap();
  let v1 = catalog(2, &package("1.0.0", false));
  let p1 = run(v1.preview(&store, ID)).unwrap();
  let first = run(v1.apply(&store, &p1, false)).unwrap();
  assert_eq!(first.source, Source::Catalog);
  run(store.set_enabled(ID, true)).unwrap();
  let ws = Uuid::new_v4();
  let host = SessionAccess::new(
    AccessContext::local(ws),
    ClaimTracker::new(WorldOrigin::Local).switch_workspace(Some(ws)),
  )
  .unwrap();
  run(host.grant(
    &store,
    &first,
    "note",
    Permission::EditorInsert,
    FolderScope::Workspace,
  ))
  .unwrap();
  let v2 = catalog(2, &package("1.1.0", false));
  let p2 = run(v2.preview(&store, ID)).unwrap();
  let second = run(v2.apply(&store, &p2, false)).unwrap();
  assert!(second.enabled);
  assert_ne!(second.installation_id, first.installation_id);
  assert_eq!(run(host.grants(&store, ID)).unwrap().len(), 1);
  assert!(run(v2.apply(&store, &p2, false)).is_err());
  assert!(run(catalog(3, &package("9.0.0", false)).preview(&store, ID)).is_err());
  assert!(run(store.install(&package("9.0.0", false))).is_err());
  let v3 = catalog(2, &package("2.0.0", true));
  let plan = run(v3.preview(&store, ID)).unwrap();
  assert!(
    plan
      .added
      .iter()
      .any(|s| s.contains("extra") && s.contains("editor.insert"))
  );
  assert!(run(v3.apply(&store, &plan, false)).is_err());
  let mut broken: Value = serde_json::from_str(&package("3.0.0", false)).unwrap();
  broken["resources"]["body.md"]["sha256"] = json!("damaged");
  let broken = catalog(2, &broken.to_string());
  assert!(run(broken.apply(&store, &run(broken.preview(&store, ID)).unwrap(), true)).is_err());
  #[cfg(windows)]
  {
    let mut broken: Value = serde_json::from_str(&package("3.0.1", true)).unwrap();
    let invalid = b"\0asm\x01\x00\x00\x00\xff";
    broken["resources"]["guest.wasm"] =
      json!({"base64":STANDARD.encode(invalid),"sha256":crate::sha256_hex(invalid)});
    let broken = catalog(2, &broken.to_string());
    assert!(run(broken.apply(&store, &run(broken.preview(&store, ID)).unwrap(), true)).is_err());
  }
  crash_before_commit(&root.0.join("extensions.sqlite3"));
  let reopened = run(PackageStore::open_at(&root.0)).unwrap();
  assert_eq!(run(reopened.list()).unwrap()[0], second);
  let third = run(v3.apply(&reopened, &plan, true)).unwrap();
  assert_eq!(run(host.grants(&reopened, ID)).unwrap().len(), 1);
  run(host.revoke(&store, ID, "note", Permission::EditorInsert)).unwrap();
  let previous = run(store.rollback_release(&third)).unwrap();
  assert_eq!(previous.version, "1.1.0");
  assert!(run(host.grants(&store, ID)).unwrap().is_empty());
  assert!(run(store.previous_version(ID)).unwrap().is_none());
}
#[test]
fn catalog_old_device_records_survive_migration_and_persistent_recovery() {
  let root = Temp::new();
  let store = run(PackageStore::open_at(&root.0)).unwrap();
  let raw = package("1.0.0", false);
  run(store.install(&raw)).unwrap();
  let path = root.0.join("extensions.sqlite3");
  let db = rusqlite::Connection::open(&path).unwrap();
  let current: String = db
    .query_row("SELECT state FROM registry", [], |r| r.get(0))
    .unwrap();
  let mut old: Value = serde_json::from_str(&current).unwrap();
  old.as_object_mut().unwrap().remove("executables_disabled");
  let record = old["packages"][ID].as_object_mut().unwrap();
  record.remove("provenance");
  record.remove("previous");
  record
    .get_mut("summary")
    .unwrap()
    .as_object_mut()
    .unwrap()
    .remove("installation_id");
  db.execute("UPDATE registry SET state=?1", [old.to_string()])
    .unwrap();
  let legacy = run(PackageStore::open_at(&root.0)).unwrap();
  assert_eq!(run(legacy.list()).unwrap()[0].installation_id, Uuid::nil());
  assert!(run(catalog(2, &raw).preview(&legacy, ID)).is_err());
  assert_eq!(
    run(PackageStore::open_at(&root.0))
      .and_then(|s| run(s.list()))
      .unwrap()[0]
      .id,
    ID
  );
  run(legacy.set_enabled(ID, true)).unwrap();
  run(
    legacy
      .backend
      .transact(false, |r| r.executable(ID).map(|_| ())),
  )
  .unwrap();
  run(legacy.set_execution_disabled(true)).unwrap();
  let reopened = run(PackageStore::open_at(&root.0)).unwrap();
  assert!(run(reopened.execution_disabled()).unwrap());
  assert!(
    run(
      reopened
        .backend
        .transact(false, |r| r.executable(ID).map(|_| ()))
    )
    .is_err()
  );
  run(reopened.uninstall(ID, true)).unwrap();
  assert!(run(reopened.list()).unwrap().is_empty());
}
fn crash_before_commit(path: &std::path::Path) {
  let test = "extension_packages::catalog_tests::catalog_crash_writer";
  let status = std::process::Command::new(std::env::current_exe().unwrap())
    .args(["--ignored", "--exact", test])
    .env("MICA_TEST_CATALOG_CRASH_DB", path)
    .status()
    .unwrap();
  assert_eq!(status.code(), Some(73));
}

#[test]
fn catalog_startup_argument_can_recover_an_enabled_installation() {
  const MARKER: &str = "MICA_TEST_CATALOG_STARTUP_DIR";
  if let Some(path) = std::env::var_os(MARKER) {
    let store = run(PackageStore::open_at(std::path::Path::new(&path))).unwrap();
    assert!(run(store.list()).unwrap()[0].enabled);
    assert!(run(store.execution_disabled()).unwrap());
    assert!(run(store.set_execution_disabled(false)).is_err());
    assert!(
      run(
        store
          .backend
          .transact(false, |r| r.executable(ID).map(|_| ()))
      )
      .is_err()
    );
    run(store.uninstall(ID, true)).unwrap();
    return;
  }
  let root = Temp::new();
  let store = run(PackageStore::open_at(&root.0)).unwrap();
  run(store.install(&package("1.0.0", false))).unwrap();
  run(store.set_enabled(ID, true)).unwrap();
  let output = std::process::Command::new(std::env::current_exe().unwrap())
    .args(["--exact", "extension_packages::catalog_tests::catalog_startup_argument_can_recover_an_enabled_installation", "--", "--disable-extensions"])
    .env(MARKER, &root.0).output().unwrap();
  assert!(
    output.status.success(),
    "{}{}",
    String::from_utf8_lossy(&output.stdout),
    String::from_utf8_lossy(&output.stderr)
  );
  assert!(run(store.list()).unwrap().is_empty());
}

#[test]
#[ignore = "child process intentionally exits with an uncommitted SQLite transaction"]
fn catalog_crash_writer() {
  let Some(path) = std::env::var_os("MICA_TEST_CATALOG_CRASH_DB") else {
    return;
  };
  let db = rusqlite::Connection::open(path).unwrap();
  db.execute_batch("BEGIN IMMEDIATE; UPDATE registry SET state='interrupted' WHERE id=1;")
    .unwrap();
  std::process::exit(73);
}
