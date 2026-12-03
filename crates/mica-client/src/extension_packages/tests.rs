use super::*;
use base64::Engine;
use std::path::PathBuf;

pub(super) struct Temp(pub(super) PathBuf);
impl Temp {
  pub(super) fn new() -> Self {
    Self(std::env::temp_dir().join(format!("mica-extension-test-{}", uuid::Uuid::new_v4())))
  }
}
impl Drop for Temp {
  fn drop(&mut self) {
    let _ = std::fs::remove_dir_all(&self.0);
  }
}

// Wait on the waker supplied to the native I/O worker.
pub(super) fn run<F: std::future::Future>(future: F) -> F::Output {
  struct Signal(std::thread::Thread);
  impl std::task::Wake for Signal {
    fn wake(self: std::sync::Arc<Self>) {
      self.0.unpark();
    }
  }
  let signal = std::task::Waker::from(std::sync::Arc::new(Signal(std::thread::current())));
  let mut future = std::pin::pin!(future);
  loop {
    match future
      .as_mut()
      .poll(&mut std::task::Context::from_waker(&signal))
    {
      std::task::Poll::Ready(value) => return value,
      std::task::Poll::Pending => std::thread::park(),
    }
  }
}

const THEME: &str = r##"{"light":{"colors":{"surface":"#FFFFFF"}}}"##;
fn manifest(id: &str, version: &str) -> String {
  format!(
    "id='{id}'\nname='Paper'\nversion='{version}'\napi_version=1\n[[themes]]\nid='paper'\npath='themes/paper.json'\n"
  )
}
fn envelope(manifest: &str) -> serde_json::Value {
  serde_json::json!({
    "manifest": manifest, "manifest_sha256":crate::sha256_hex(manifest.as_bytes()),
    "resources":{"themes/paper.json": {
      "base64":base64::engine::general_purpose::STANDARD.encode(THEME.as_bytes()),
      "sha256":crate::sha256_hex(THEME.as_bytes())
    }}
  })
}

#[test]
fn lifecycle_persists_activation_and_keeps_or_clears_settings() {
  let root = Temp::new();
  let store = run(PackageStore::open_at(&root.0)).unwrap();
  let raw = envelope(&manifest("example.reading", "1.0.0")).to_string();
  let pkg = run(store.install(&raw)).unwrap();
  assert!(!pkg.enabled);
  assert!(run(store.resource(&pkg.id, "themes/paper.json")).is_err());
  run(store.set_enabled(&pkg.id, true)).unwrap();
  run(store.set_settings(&pkg.id, serde_json::json!({"page":7}))).unwrap();
  let reopened = run(PackageStore::open_at(&root.0)).unwrap();
  assert!(run(reopened.list()).unwrap()[0].enabled);
  assert_eq!(
    run(reopened.resource(&pkg.id, "themes/paper.json")).unwrap(),
    THEME.as_bytes()
  );
  assert!(run(store.install(&raw)).unwrap().enabled);
  run(reopened.uninstall(&pkg.id, false)).unwrap();
  assert!(run(store.list()).unwrap().is_empty());
  run(store.install(&raw)).unwrap();
  assert_eq!(run(store.settings(&pkg.id)).unwrap()["page"], 7);
  run(store.uninstall(&pkg.id, true)).unwrap();
  run(store.install(&raw)).unwrap();
  assert!(run(store.settings(&pkg.id)).unwrap().is_null());
}

#[test]
fn failed_installs_leave_old_package_enabled() {
  let root = Temp::new();
  let store = run(PackageStore::open_at(&root.0)).unwrap();
  let id = "example.reading";
  let v1 = envelope(&manifest(id, "1.0.0"));
  run(store.install(&v1.to_string())).unwrap();
  run(store.set_enabled(id, true)).unwrap();
  let v2 = envelope(&manifest(id, "2.0.0"));
  let mut inputs = Vec::new();
  for pointer in [
    "/manifest_sha256",
    "/resources/themes~1paper.json/sha256",
    "/resources/themes~1paper.json/base64",
  ] {
    let mut bad = v2.clone();
    *bad.pointer_mut(pointer).unwrap() = serde_json::json!("bad");
    inputs.push(bad.to_string());
  }
  let mut missing = v2.clone();
  missing["resources"] = serde_json::json!({});
  inputs.push(missing.to_string());
  let mut extra = v2.clone();
  extra["resources"]["../outside"] = v2["resources"]["themes/paper.json"].clone();
  inputs.push(extra.to_string());
  let mut invalid_theme = v2.clone();
  invalid_theme["resources"]["themes/paper.json"] = serde_json::json!({
    "base64":"YQ==","sha256":crate::sha256_hex(b"a")
  });
  inputs.push(invalid_theme.to_string());
  inputs.push(" ".repeat(MAX_PACKAGE_BYTES + 1));
  for bad in inputs {
    assert!(run(store.install(&bad)).is_err());
  }
  let data = run(store.list()).unwrap();
  assert_eq!(data.len(), 1);
  assert_eq!(data[0].version, "1.0.0");
  assert!(data[0].enabled);
  assert!(!run(store.install(&v2.to_string())).unwrap().enabled);
}

#[test]
fn interrupted_sqlite_replacement_recovers_the_entire_old_package() {
  let root = Temp::new();
  let store = run(PackageStore::open_at(&root.0)).unwrap();
  let id = "example.reading";
  run(store.install(&envelope(&manifest(id, "1.0.0")).to_string())).unwrap();
  run(store.set_enabled(id, true)).unwrap();
  // Close an actual separate connection after writing its transaction but
  // before COMMIT, the durable boundary used by the package registry.
  let conn = rusqlite::Connection::open(root.0.join("extensions.sqlite3")).unwrap();
  conn
    .execute_batch("BEGIN IMMEDIATE; UPDATE registry SET state = '{}' WHERE id = 1")
    .unwrap();
  drop(conn);
  let reopened = run(PackageStore::open_at(&root.0)).unwrap();
  let packages = run(reopened.list()).unwrap();
  assert_eq!(packages.len(), 1);
  assert!(packages[0].enabled);
  assert_eq!(packages[0].version, "1.0.0");
  assert_eq!(
    run(reopened.resource(id, "themes/paper.json")).unwrap(),
    THEME.as_bytes()
  );
}

#[test]
fn retained_settings_count_toward_device_quota() {
  let mut reg = Registry::default();
  let empty_bytes = reg.encode().unwrap().len();
  reg.settings.insert(
    "example.uninstalled".into(),
    serde_json::json!({"notes":"saved"}),
  );
  assert!(reg.encode_with_limit(empty_bytes).is_err());
  let exact = reg.encode().unwrap().len();
  assert!(reg.encode_with_limit(exact).is_ok());
  assert!(reg.encode_with_limit(exact - 1).is_err());
}

#[test]
fn development_directory_rejects_linked_resource_directories() {
  let root = Temp::new();
  std::fs::create_dir_all(root.0.join("actual")).unwrap();
  std::fs::write(root.0.join("actual/paper.json"), THEME).unwrap();
  std::fs::write(
    root.0.join("manifest.toml"),
    manifest("example.dev", "1.0.0"),
  )
  .unwrap();
  #[cfg(windows)]
  assert!(
    std::process::Command::new("cmd")
      .args(["/d", "/c", "mklink", "/j", "themes", "actual"])
      .current_dir(&root.0)
      .output()
      .unwrap()
      .status
      .success()
  );
  #[cfg(unix)]
  std::os::unix::fs::symlink("actual", root.0.join("themes")).unwrap();
  let error = bundle::pack_directory(&root.0).unwrap_err();
  assert!(error.contains("链接"), "{error}");
}

#[test]
fn development_directory_uses_declared_files_and_snapshot() {
  let root = Temp::new();
  let dev = root.0.join("src");
  std::fs::create_dir_all(dev.join("themes")).unwrap();
  std::fs::write(dev.join("manifest.toml"), manifest("example.dev", "1.0.0")).unwrap();
  std::fs::write(dev.join("themes/paper.json"), THEME).unwrap();
  let store = run(PackageStore::open_at(&root.0)).unwrap();
  let pkg = run(store.install_directory(&dev)).unwrap();
  assert_eq!(pkg.source, Source::DevelopmentDirectory);
  std::fs::write(dev.join("themes/paper.json"), "broken").unwrap();
  assert!(run(store.install_directory(&dev)).is_err());
  run(store.set_enabled(&pkg.id, true)).unwrap();
  assert_eq!(
    run(store.resource(&pkg.id, "themes/paper.json")).unwrap(),
    THEME.as_bytes()
  );
}

#[test]
fn simultaneous_writers_do_not_drop_each_others_installations() {
  let root = Temp::new();
  let store = run(PackageStore::open_at(&root.0)).unwrap();
  let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
  std::thread::scope(|scope| {
    for i in 0..4 {
      let store = store.clone();
      let barrier = barrier.clone();
      scope.spawn(move || {
        let pack = envelope(&manifest(&format!("example.pkg{i}"), "1.0.0")).to_string();
        barrier.wait();
        run(store.install(&pack)).unwrap();
      });
    }
  });
  assert_eq!(run(store.list()).unwrap().len(), 4);
}

#[test]
fn conflicting_fences_or_duplicate_resource_keys_cannot_replace_a_record() {
  let root = Temp::new();
  let store = run(PackageStore::open_at(&root.0)).unwrap();
  let renderer = |id| {
    let manifest = format!(
      "id='{id}'\nname='Timeline'\nversion='1.0.0'\napi_version=1\nmodule='x.wasm'\n[[renderers]]\nfence='mica-a-b-c-demo'\n"
    );
    let bytes = b"\0asm\x01\0\0\0";
    serde_json::json!({"manifest_sha256":crate::sha256_hex(manifest.as_bytes()),"manifest":manifest,"resources":{"x.wasm":{
      "base64":base64::engine::general_purpose::STANDARD.encode(bytes),"sha256":crate::sha256_hex(bytes)
    }}}).to_string()
  };
  run(store.install(&renderer("a-b.c"))).unwrap();
  assert!(run(store.install(&renderer("a.b-c"))).is_err());
  let dup = renderer("a-b.c").replace(
    "\"x.wasm\":{",
    "\"x.wasm\":{\"base64\":\"\",\"sha256\":\"\"},\"x.wasm\":{",
  );
  assert!(run(store.install(&dup)).is_err());
  assert_eq!(run(store.list()).unwrap().len(), 1);
}

#[test]
fn declared_settings_merge_fields_and_reject_a_stale_editor() {
  let root = Temp::new();
  let store = run(PackageStore::open_at(&root.0)).unwrap();
  let id = "example.paper";
  let make = |version| {
    format!(
      "{}\n[[settings]]\nid='week'\nlabel='周'\ntype='integer'\nmin=1\nmax=7\ndefault=1\n[[settings]]\nid='compact'\nlabel='紧凑'\ntype='boolean'\ndefault=false\n",
      manifest(id, version)
    )
  };
  let first = run(store.install(&envelope(&make("1.0.0")).to_string())).unwrap();
  run(store.set_enabled(id, true)).unwrap();
  run(store.set_declared_setting(&first, "compact", true.into())).unwrap();
  assert!(run(store.set_declared_setting(&first, "week", 9.into())).is_err());
  run(store.set_declared_setting(&first, "week", 7.into())).unwrap();
  let second = run(store.install(&envelope(&make("1.1.0")).to_string())).unwrap();
  run(store.set_enabled(id, true)).unwrap();
  assert!(run(store.set_declared_setting(&first, "week", 3.into())).is_err());
  let values = run(store.guest_settings(id, second.installation_id)).unwrap();
  assert_eq!(values["week"], 7);
  assert_eq!(values["compact"], true);
  run(store.set_settings(id, serde_json::json!({"week":"bad legacy","unknown":42}))).unwrap();
  let projected = run(store.guest_settings(id, second.installation_id)).unwrap();
  assert_eq!(projected["week"], 1);
  assert!(!projected.contains_key("unknown"));
}

/// A clean SDK build can point this test at its actual archives. Normal CI replays
/// the distributed samples through the same device store and verifies the upgrade.
#[test]
fn public_example_archives_install_upgrade_and_reopen() {
  let root = Temp::new();
  let source = std::env::var_os("MICA_TEST_EXAMPLE_PACKAGES")
    .map(PathBuf::from)
    .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/extensions"));
  let store = run(PackageStore::open_at(&root.0)).unwrap();
  for (file, id) in [
    ("paper", "example.paper"),
    ("calendar", "example.calendar"),
    ("timeline", "example.timeline"),
    ("reading-workflow", "example.reading-workflow"),
  ] {
    let raw = std::fs::read_to_string(source.join(format!("{file}.micaext"))).unwrap();
    let pkg = run(store.install(&raw)).unwrap();
    assert_eq!(pkg.id, id);
    run(store.set_enabled(id, true)).unwrap();
    let manifest = run(store.active_manifest(id)).unwrap();
    assert_eq!(manifest.id, id);
  }
  let upgraded = if std::env::var_os("MICA_TEST_EXAMPLE_PACKAGES").is_some() {
    std::fs::read_to_string(source.join("paper-upgrade.micaext")).unwrap()
  } else {
    let raw = std::fs::read_to_string(source.join("paper.micaext")).unwrap();
    let mut json: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let manifest = json["manifest"]
      .as_str()
      .unwrap()
      .replace("version = \"1.0.0\"", "version = \"1.0.1\"");
    json["manifest_sha256"] = crate::sha256_hex(manifest.as_bytes()).into();
    json["manifest"] = manifest.into();
    json.to_string()
  };
  let changed = run(store.install(&upgraded)).unwrap();
  assert_eq!(changed.version, "1.0.1");
  run(store.set_enabled(&changed.id, true)).unwrap();
  let reopened = run(PackageStore::open_at(&root.0)).unwrap();
  let list = run(reopened.list()).unwrap();
  assert_eq!(list.len(), 4);
  assert!(list.iter().all(|pkg| pkg.enabled));
}
