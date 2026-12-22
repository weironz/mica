//! Native OS keychain persistence for Desktop `e2ee_v1` workspace master keys.
//!
//! Security boundary:
//! - Web (`wasm32`) NEVER compiles or uses this module; browser sessions stay
//!   strictly in memory (`MemoryKeyPersistence`).
//! - Windows stores each `(origin, workspace_id)` entry as a generic credential
//!   in **Windows Credential Manager** (`advapi32.dll` `CredWriteW` /
//!   `CredEnumerateW` / `CredDeleteW`, `CRED_PERSIST_LOCAL_MACHINE`), so zero
//!   raw keys sit in plaintext JSON on disk.
//! - macOS stores entries in the user's **macOS Keychain** via `/usr/bin/security -i`
//!   (passing secrets over stdin, never argv).
//! - Linux uses **Secret Service** (`secret-tool`, stdin-fed) when a keyring
//!   daemon is available, falling back cleanly to a `0600` user-private file
//!   only on headless sessions without D-Bus / Secret Service.
//! - On first boot with a live OS keychain, any legacy plaintext
//!   `e2ee_keystore.json` entries are migrated into the OS keychain and the
//!   legacy file is removed.

use std::sync::Mutex;

use uuid::Uuid;

use crate::e2ee::{DesktopFileKeyPersistence, KeyPersistence, StoredKeyEntry};

/// Default prefix used in Windows Credential Manager (`mica:e2ee:<hash>:<ws>`).
#[cfg(target_os = "windows")]
const WIN_CRED_PREFIX: &str = "mica:e2ee:";

/// Desktop OS keychain persistence with automatic legacy-file migration.
pub struct OsKeychainPersistence {
  inner: Box<dyn KeyPersistence>,
}

impl OsKeychainPersistence {
  /// Build the best native secure persistence available on the current OS,
  /// migrating any legacy plaintext `e2ee_keystore.json` file if present.
  pub fn default_for_platform() -> Self {
    let inner = build_platform_backend();
    migrate_legacy_file_if_present(inner.as_ref());
    Self { inner }
  }
}

impl KeyPersistence for OsKeychainPersistence {
  fn backend_label(&self) -> &'static str {
    self.inner.backend_label()
  }

  fn load_all(&self) -> Vec<StoredKeyEntry> {
    self.inner.load_all()
  }

  fn save_entry(&self, entry: &StoredKeyEntry) -> Result<(), String> {
    self.inner.save_entry(entry)
  }

  fn remove_entry(&self, origin: &str, workspace_id: Uuid) -> Result<(), String> {
    self.inner.remove_entry(origin, workspace_id)
  }

  fn remove_origin(&self, origin: &str) -> Result<(), String> {
    self.inner.remove_origin(origin)
  }
}

fn migrate_legacy_file_if_present(target: &dyn KeyPersistence) {
  // Only migrate when the active backend is not already the file fallback.
  if target.backend_label() == DesktopFileKeyPersistence::BACKEND_LABEL {
    return;
  }
  let Some(legacy_path) = DesktopFileKeyPersistence::default_app_path() else {
    return;
  };
  if !legacy_path.is_file() {
    return;
  }
  let legacy = DesktopFileKeyPersistence::new(legacy_path.clone());
  let entries = legacy.load_all();
  let mut all_ok = true;
  for entry in &entries {
    if target.save_entry(entry).is_err() {
      all_ok = false;
      break;
    }
  }
  if all_ok {
    let _ = std::fs::remove_file(&legacy_path);
  }
}

fn build_platform_backend() -> Box<dyn KeyPersistence> {
  #[cfg(target_os = "windows")]
  {
    Box::new(WindowsCredentialPersistence::new(WIN_CRED_PREFIX))
  }
  #[cfg(target_os = "macos")]
  {
    Box::new(MacosKeychainPersistence::new(
      "com.mica.e2ee.keystore",
      "default",
    ))
  }
  #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
  {
    if linux_secret_tool_available() {
      return Box::new(LinuxSecretServicePersistence::new("mica-e2ee", "keystore"));
    }
    match DesktopFileKeyPersistence::default_app_path() {
      Some(path) => Box::new(DesktopFileKeyPersistence::new(path)),
      None => Box::new(crate::e2ee::MemoryKeyPersistence),
    }
  }
  #[cfg(target_os = "android")]
  {
    match DesktopFileKeyPersistence::default_app_path() {
      Some(path) => Box::new(DesktopFileKeyPersistence::new(path)),
      None => Box::new(crate::e2ee::MemoryKeyPersistence),
    }
  }
}

// ============================================================================
// Windows Credential Manager (`advapi32.dll`)
// ============================================================================

#[cfg(target_os = "windows")]
pub struct WindowsCredentialPersistence {
  prefix: String,
  lock: Mutex<()>,
}

#[cfg(target_os = "windows")]
impl WindowsCredentialPersistence {
  pub fn new(prefix: impl Into<String>) -> Self {
    Self {
      prefix: prefix.into(),
      lock: Mutex::new(()),
    }
  }

  fn target_name_for(&self, origin: &str, workspace_id: Uuid) -> String {
    let digest = crate::net::sha256_hex(origin.as_bytes());
    let short = &digest[..16];
    format!("{}{short}:{workspace_id}", self.prefix)
  }
}

#[cfg(target_os = "windows")]
#[allow(clippy::upper_case_acronyms)]
mod wincred_ffi {
  use std::ffi::c_void;

  pub const CRED_TYPE_GENERIC: u32 = 1;
  pub const CRED_PERSIST_LOCAL_MACHINE: u32 = 2;

  #[repr(C)]
  pub struct FILETIME {
    pub dw_low_date_time: u32,
    pub dw_high_date_time: u32,
  }

  #[repr(C)]
  pub struct CREDENTIALW {
    pub flags: u32,
    pub type_: u32,
    pub target_name: *mut u16,
    pub comment: *mut u16,
    pub last_written: FILETIME,
    pub credential_blob_size: u32,
    pub credential_blob: *mut u8,
    pub persist: u32,
    pub attribute_count: u32,
    pub attributes: *mut c_void,
    pub target_alias: *mut u16,
    pub user_name: *mut u16,
  }

  #[link(name = "advapi32")]
  unsafe extern "system" {
    pub fn CredWriteW(credential: *const CREDENTIALW, flags: u32) -> i32;
    pub fn CredDeleteW(target_name: *const u16, type_: u32, flags: u32) -> i32;
    pub fn CredEnumerateW(
      filter: *const u16,
      flags: u32,
      count: *mut u32,
      credentials: *mut *mut *mut CREDENTIALW,
    ) -> i32;
    pub fn CredFree(buffer: *mut c_void);
  }

  pub fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
  }
}

#[cfg(target_os = "windows")]
impl KeyPersistence for WindowsCredentialPersistence {
  fn backend_label(&self) -> &'static str {
    "Windows 凭据管理器"
  }

  fn load_all(&self) -> Vec<StoredKeyEntry> {
    use wincred_ffi::*;
    let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
    let filter = to_wide_null(&format!("{}*", self.prefix));
    let mut count: u32 = 0;
    let mut creds_ptr: *mut *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: Valid null-terminated UTF-16 filter and stack out-pointers.
    let ok = unsafe { CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut creds_ptr) };
    if ok == 0 || creds_ptr.is_null() {
      return Vec::new();
    }
    let mut out = Vec::new();
    // SAFETY: `CredEnumerateW` returned `count` valid `CREDENTIALW*` pointers
    // owned until `CredFree(creds_ptr)`.
    unsafe {
      let slice = std::slice::from_raw_parts(creds_ptr, count as usize);
      for &cred_ptr in slice {
        if cred_ptr.is_null() {
          continue;
        }
        let cred = &*cred_ptr;
        if cred.type_ != CRED_TYPE_GENERIC
          || cred.credential_blob.is_null()
          || cred.credential_blob_size == 0
        {
          continue;
        }
        let blob =
          std::slice::from_raw_parts(cred.credential_blob, cred.credential_blob_size as usize);
        if let Ok(entry) = serde_json::from_slice::<StoredKeyEntry>(blob) {
          out.push(entry);
        }
      }
      CredFree(creds_ptr.cast());
    }
    out
  }

  fn save_entry(&self, entry: &StoredKeyEntry) -> Result<(), String> {
    use wincred_ffi::*;
    let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
    let target = self.target_name_for(&entry.origin, entry.workspace_id);
    let mut target_w = to_wide_null(&target);
    let mut user_w = to_wide_null("mica-e2ee");
    let mut comment_w = to_wide_null("Mica End-to-End Encrypted Workspace Key");
    let mut blob = serde_json::to_vec(entry).map_err(|e| e.to_string())?;
    let cred = CREDENTIALW {
      flags: 0,
      type_: CRED_TYPE_GENERIC,
      target_name: target_w.as_mut_ptr(),
      comment: comment_w.as_mut_ptr(),
      last_written: FILETIME {
        dw_low_date_time: 0,
        dw_high_date_time: 0,
      },
      credential_blob_size: blob.len() as u32,
      credential_blob: blob.as_mut_ptr(),
      persist: CRED_PERSIST_LOCAL_MACHINE,
      attribute_count: 0,
      attributes: std::ptr::null_mut(),
      target_alias: std::ptr::null_mut(),
      user_name: user_w.as_mut_ptr(),
    };
    // SAFETY: All pointers in `cred` remain valid for the duration of `CredWriteW`.
    let ok = unsafe { CredWriteW(&cred, 0) };
    if ok == 0 {
      return Err(format!(
        "Windows CredWriteW failed: {}",
        std::io::Error::last_os_error()
      ));
    }
    Ok(())
  }

  fn remove_entry(&self, origin: &str, workspace_id: Uuid) -> Result<(), String> {
    use wincred_ffi::*;
    let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
    let target = self.target_name_for(origin, workspace_id);
    let target_w = to_wide_null(&target);
    // SAFETY: Valid null-terminated UTF-16 target name.
    let _ = unsafe { CredDeleteW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0) };
    Ok(())
  }

  fn remove_origin(&self, origin: &str) -> Result<(), String> {
    let entries = self.load_all();
    for entry in entries {
      if entry.origin == origin {
        let _ = self.remove_entry(&entry.origin, entry.workspace_id);
      }
    }
    Ok(())
  }
}

// ============================================================================
// macOS Keychain (`/usr/bin/security -i`)
// ============================================================================

#[cfg(target_os = "macos")]
pub struct MacosKeychainPersistence {
  service: String,
  account: String,
  lock: Mutex<()>,
}

#[cfg(target_os = "macos")]
impl MacosKeychainPersistence {
  pub fn new(service: impl Into<String>, account: impl Into<String>) -> Self {
    Self {
      service: service.into(),
      account: account.into(),
      lock: Mutex::new(()),
    }
  }

  fn read_entries_unlocked(&self) -> Vec<StoredKeyEntry> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let output = std::process::Command::new("/usr/bin/security")
      .args([
        "find-generic-password",
        "-s",
        &self.service,
        "-a",
        &self.account,
        "-w",
      ])
      .output();
    let Ok(out) = output else {
      return Vec::new();
    };
    if !out.status.success() {
      return Vec::new();
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    let Ok(json_bytes) = STANDARD.decode(raw.trim()) else {
      return Vec::new();
    };
    serde_json::from_slice(&json_bytes).unwrap_or_default()
  }

  fn write_entries_unlocked(&self, entries: &[StoredKeyEntry]) -> Result<(), String> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use std::io::Write;
    use std::process::{Command, Stdio};

    if entries.is_empty() {
      let _ = Command::new("/usr/bin/security")
        .args([
          "delete-generic-password",
          "-s",
          &self.service,
          "-a",
          &self.account,
        ])
        .output();
      return Ok(());
    }

    let payload_b64 = STANDARD.encode(serde_json::to_vec(entries).map_err(|e| e.to_string())?);
    let mut child = Command::new("/usr/bin/security")
      .arg("-i")
      .stdin(Stdio::piped())
      .stdout(Stdio::null())
      .stderr(Stdio::piped())
      .spawn()
      .map_err(|e| format!("failed to launch macOS security CLI: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
      // Pass secret via stdin (`security -i`) so it never appears in process argv.
      writeln!(
        stdin,
        "add-generic-password -U -s \"{}\" -a \"{}\" -w \"{}\"",
        self.service, self.account, payload_b64
      )
      .map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
      return Err(format!(
        "macOS Keychain write failed: {}",
        String::from_utf8_lossy(&out.stderr).trim()
      ));
    }
    Ok(())
  }
}

#[cfg(target_os = "macos")]
impl KeyPersistence for MacosKeychainPersistence {
  fn backend_label(&self) -> &'static str {
    "macOS 钥匙串"
  }

  fn load_all(&self) -> Vec<StoredKeyEntry> {
    let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
    self.read_entries_unlocked()
  }

  fn save_entry(&self, entry: &StoredKeyEntry) -> Result<(), String> {
    let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut entries = self.read_entries_unlocked();
    entries.retain(|e| !(e.origin == entry.origin && e.workspace_id == entry.workspace_id));
    entries.push(entry.clone());
    self.write_entries_unlocked(&entries)
  }

  fn remove_entry(&self, origin: &str, workspace_id: Uuid) -> Result<(), String> {
    let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut entries = self.read_entries_unlocked();
    entries.retain(|e| !(e.origin == origin && e.workspace_id == workspace_id));
    self.write_entries_unlocked(&entries)
  }

  fn remove_origin(&self, origin: &str) -> Result<(), String> {
    let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut entries = self.read_entries_unlocked();
    entries.retain(|e| e.origin != origin);
    self.write_entries_unlocked(&entries)
  }
}

// ============================================================================
// Linux Secret Service (`secret-tool`, stdin-fed)
// ============================================================================

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
fn linux_secret_tool_available() -> bool {
  if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
    return false;
  }
  std::process::Command::new("secret-tool")
    .arg("--version")
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null())
    .status()
    .is_ok()
}

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
pub struct LinuxSecretServicePersistence {
  app: String,
  kind: String,
  lock: Mutex<()>,
}

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
impl LinuxSecretServicePersistence {
  pub fn new(app: impl Into<String>, kind: impl Into<String>) -> Self {
    Self {
      app: app.into(),
      kind: kind.into(),
      lock: Mutex::new(()),
    }
  }

  fn read_entries_unlocked(&self) -> Vec<StoredKeyEntry> {
    let output = std::process::Command::new("secret-tool")
      .args(["lookup", "application", &self.app, "kind", &self.kind])
      .output();
    let Ok(out) = output else {
      return Vec::new();
    };
    if !out.status.success() {
      return Vec::new();
    }
    serde_json::from_slice(&out.stdout).unwrap_or_default()
  }

  fn write_entries_unlocked(&self, entries: &[StoredKeyEntry]) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    if entries.is_empty() {
      let _ = Command::new("secret-tool")
        .args(["clear", "application", &self.app, "kind", &self.kind])
        .output();
      return Ok(());
    }

    let json = serde_json::to_vec(entries).map_err(|e| e.to_string())?;
    let mut child = Command::new("secret-tool")
      .args([
        "store",
        "--label=Mica E2EE Keystore",
        "application",
        &self.app,
        "kind",
        &self.kind,
      ])
      .stdin(Stdio::piped())
      .stdout(Stdio::null())
      .stderr(Stdio::piped())
      .spawn()
      .map_err(|e| format!("failed to launch secret-tool: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
      stdin.write_all(&json).map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
      return Err(format!(
        "Linux Secret Service write failed: {}",
        String::from_utf8_lossy(&out.stderr).trim()
      ));
    }
    Ok(())
  }
}

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
impl KeyPersistence for LinuxSecretServicePersistence {
  fn backend_label(&self) -> &'static str {
    "Linux 系统钥匙串"
  }

  fn load_all(&self) -> Vec<StoredKeyEntry> {
    let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
    self.read_entries_unlocked()
  }

  fn save_entry(&self, entry: &StoredKeyEntry) -> Result<(), String> {
    let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut entries = self.read_entries_unlocked();
    entries.retain(|e| !(e.origin == entry.origin && e.workspace_id == entry.workspace_id));
    entries.push(entry.clone());
    self.write_entries_unlocked(&entries)
  }

  fn remove_entry(&self, origin: &str, workspace_id: Uuid) -> Result<(), String> {
    let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut entries = self.read_entries_unlocked();
    entries.retain(|e| !(e.origin == origin && e.workspace_id == workspace_id));
    self.write_entries_unlocked(&entries)
  }

  fn remove_origin(&self, origin: &str) -> Result<(), String> {
    let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut entries = self.read_entries_unlocked();
    entries.retain(|e| e.origin != origin);
    self.write_entries_unlocked(&entries)
  }
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
  use super::*;
  use base64::{Engine as _, engine::general_purpose::STANDARD};

  #[test]
  fn windows_credential_manager_roundtrip_and_cleanup() {
    // Use an isolated per-test prefix so real user credentials are never touched.
    let prefix = format!("mica:e2ee:test:{}:", Uuid::new_v4());
    let store = WindowsCredentialPersistence::new(prefix);
    assert_eq!(store.backend_label(), "Windows 凭据管理器");

    let ws_a = Uuid::new_v4();
    let ws_b = Uuid::new_v4();
    let entry_a = StoredKeyEntry {
      origin: "https://example.test".to_string(),
      workspace_id: ws_a,
      key_epoch: 1,
      wmk_b64: STANDARD.encode([0x42u8; 32]),
      previous_wmks_b64: Default::default(),
    };
    let entry_b = StoredKeyEntry {
      origin: "https://other.test".to_string(),
      workspace_id: ws_b,
      key_epoch: 2,
      wmk_b64: STANDARD.encode([0x99u8; 32]),
      previous_wmks_b64: Default::default(),
    };

    // RAII cleanup even if an assertion panics.
    struct Cleanup<'a>(&'a WindowsCredentialPersistence, Uuid, Uuid);
    impl Drop for Cleanup<'_> {
      fn drop(&mut self) {
        let _ = self.0.remove_entry("https://example.test", self.1);
        let _ = self.0.remove_entry("https://other.test", self.2);
      }
    }
    let _guard = Cleanup(&store, ws_a, ws_b);

    store.save_entry(&entry_a).expect("save entry_a");
    store.save_entry(&entry_b).expect("save entry_b");

    let loaded = store.load_all();
    assert_eq!(loaded.len(), 2);
    assert!(
      loaded
        .iter()
        .any(|e| e.workspace_id == ws_a && e.wmk_b64 == entry_a.wmk_b64)
    );
    assert!(
      loaded
        .iter()
        .any(|e| e.workspace_id == ws_b && e.key_epoch == 2)
    );

    store
      .remove_origin("https://example.test")
      .expect("remove origin");
    let after_origin = store.load_all();
    assert_eq!(after_origin.len(), 1);
    assert_eq!(after_origin[0].workspace_id, ws_b);

    store
      .remove_entry("https://other.test", ws_b)
      .expect("remove entry_b");
    assert!(store.load_all().is_empty());
  }
}
