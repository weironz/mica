//! L2 end-to-end encrypted workspace (`e2ee_v1`) key manager, ciphertext-only
//! local vault bridge, encrypted file helpers, and local decrypted search.
//!
//! Security invariants:
//! - On Web (`wasm32`), unlocked `WorkspaceMasterKey`s live strictly in memory
//!   (`MemoryKeyPersistence`) and are NEVER written to `localStorage`.
//! - On Desktop, optional `FileKeyPersistence` stores key entries in a
//!   user-private file (`0600` on Unix) under the user's local app data dir.
//! - For `e2ee_v1` workspaces, `VaultStore` (`store.db`) persists ONLY
//!   `MCE1` ciphertext for both view metadata (`name`, `icon`) and document
//!   bodies; plaintext exists solely in memory while the workspace is unlocked.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use mica_api_types::{
  View,
  e2ee::{
    ApprovePairingRequest, CreateE2eeWorkspaceRequest, E2eeFileBlockMeta, E2eeMemberWrapPayload,
    E2eeMemberWrapRecord, E2eeMyWrapsResponse, E2eeWorkspaceKeyInfo, GrantE2eeMemberWrapRequest,
    PairingRecord, RegisterE2eeIdentityRequest, RotateE2eeEpochRequest, StartPairingRequest,
    UpdateE2eeWorkspaceRequest,
  },
};
use mica_core::MicaDoc;
use mica_crypto::{
  CryptoError, DEFAULT_FILE_CHUNK_SIZE, EncryptedViewMeta, FileDek, MemberIdentityKeypair,
  MemberKeyWrap, MemberPublicKeyBundle, PairingApprovalPayload, PairingPublicBundle,
  PairingSession, RecoveryCode, RecoveryKdfParams, WorkspaceMasterKey,
  approve_pairing as crypto_approve_pairing, compute_sas_code, decrypt_file_bytes,
  encrypt_file_bytes, peek_envelope_epoch, prepare_epoch_rotation, unwrap_wmk_with_recovery,
  wrap_wmk_for_member, wrap_wmk_with_recovery,
};
#[cfg(not(target_arch = "wasm32"))]
use mica_crypto::{
  MemberIdentitySecretBytes,
  envelope::{aad_member_wrap, decrypt_envelope, encrypt_envelope},
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::doc_markdown::{doc_from_markdown, markdown_from_doc};
use crate::search::extract_document_search_text;
use crate::storage::{VaultSearchHit, VaultStore};

#[derive(Debug, Error)]
pub enum E2eeClientError {
  #[error("encrypted workspace is locked")]
  WorkspaceLocked,
  #[error("browser unlocking is disabled for this workspace")]
  WebUnlockDisabled,
  #[error("crypto error: {0}")]
  Crypto(#[from] CryptoError),
  #[error("invalid base64 in {0}")]
  InvalidBase64(&'static str),
  #[error("invalid json: {0}")]
  InvalidJson(String),
  #[error("storage error: {0}")]
  Storage(String),
  #[error("pairing payload incomplete")]
  PairingIncomplete,
}

/// Persisted key entry (never serialized to browser `localStorage`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredKeyEntry {
  pub origin: String,
  pub workspace_id: Uuid,
  pub key_epoch: u32,
  pub wmk_b64: String,
  /// Keys of earlier epochs. Rotation does not re-encrypt what is already
  /// stored, so losing these on restart would lose everything written before it.
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub previous_wmks_b64: BTreeMap<u32, String>,
}

/// Write a secret so that it never exists with wider permissions than `0600`,
/// and so that a crash midway leaves the previous file intact.
#[cfg(not(target_arch = "wasm32"))]
fn write_private_file(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
  use std::io::Write;
  if let Some(parent) = path.parent() {
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
  }
  let tmp = path.with_extension(format!("tmp-{}", Uuid::new_v4().simple()));
  let mut options = std::fs::OpenOptions::new();
  options.write(true).create_new(true);
  #[cfg(unix)]
  std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
  let written = options
    .open(&tmp)
    .and_then(|mut file| {
      file.write_all(bytes)?;
      file.sync_all()
    })
    .and_then(|()| std::fs::rename(&tmp, path));
  if written.is_err() {
    let _ = std::fs::remove_file(&tmp);
  }
  written.map_err(|e| e.to_string())
}

/// Pluggable persistence backend for unlocked workspace master keys.
pub trait KeyPersistence: Send + Sync {
  /// Human-readable label for Settings UI (e.g. `"Windows 凭据管理器"`, `"仅内存"`).
  fn backend_label(&self) -> &'static str {
    "仅内存"
  }
  fn load_all(&self) -> Vec<StoredKeyEntry>;
  fn save_entry(&self, entry: &StoredKeyEntry) -> Result<(), String>;
  fn remove_entry(&self, origin: &str, workspace_id: Uuid) -> Result<(), String>;
  fn remove_origin(&self, origin: &str) -> Result<(), String>;
}

/// Strictly memory-only persistence (used by Web `wasm32` and headless tests).
#[derive(Default)]
pub struct MemoryKeyPersistence;

impl KeyPersistence for MemoryKeyPersistence {
  fn load_all(&self) -> Vec<StoredKeyEntry> {
    Vec::new()
  }
  fn save_entry(&self, _entry: &StoredKeyEntry) -> Result<(), String> {
    Ok(())
  }
  fn remove_entry(&self, _origin: &str, _workspace_id: Uuid) -> Result<(), String> {
    Ok(())
  }
  fn remove_origin(&self, _origin: &str) -> Result<(), String> {
    Ok(())
  }
}

/// Desktop user-private key file persistence (0600 on Unix, user AppData dir on Windows).
#[cfg(not(target_arch = "wasm32"))]
pub struct DesktopFileKeyPersistence {
  path: std::path::PathBuf,
  lock: Mutex<()>,
}

#[cfg(not(target_arch = "wasm32"))]
impl DesktopFileKeyPersistence {
  pub const BACKEND_LABEL: &'static str = "本地受限文件 (0600)";

  pub fn new(path: std::path::PathBuf) -> Self {
    Self {
      path,
      lock: Mutex::new(()),
    }
  }

  pub fn default_app_path() -> Option<std::path::PathBuf> {
    dirs_next::data_local_dir().map(|d| d.join("mica").join("e2ee_keystore.json"))
  }

  fn read_entries_unlocked(&self) -> Vec<StoredKeyEntry> {
    let Ok(raw) = std::fs::read_to_string(&self.path) else {
      return Vec::new();
    };
    serde_json::from_str::<Vec<StoredKeyEntry>>(&raw).unwrap_or_default()
  }

  fn write_entries_unlocked(&self, entries: &[StoredKeyEntry]) -> Result<(), String> {
    let json = serde_json::to_vec(entries).map_err(|e| e.to_string())?;
    write_private_file(&self.path, &json)
  }
}

#[cfg(not(target_arch = "wasm32"))]
impl KeyPersistence for DesktopFileKeyPersistence {
  fn backend_label(&self) -> &'static str {
    Self::BACKEND_LABEL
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

struct UnlockedEntry {
  key_epoch: u32,
  wmk: WorkspaceMasterKey,
  /// Historical & current epoch keys keyed by `key_epoch` so Phase 3 key
  /// rotation can encrypt under `key_epoch` while decrypting historical epochs.
  epoch_keys: HashMap<u32, WorkspaceMasterKey>,
}

impl UnlockedEntry {
  fn single(key_epoch: u32, wmk: WorkspaceMasterKey) -> Self {
    let mut epoch_keys = HashMap::new();
    epoch_keys.insert(key_epoch, WorkspaceMasterKey::from_bytes(*wmk.as_bytes()));
    Self {
      key_epoch,
      wmk,
      epoch_keys,
    }
  }

  fn from_stored(entry: &StoredKeyEntry) -> Option<Self> {
    let mut unlocked = Self::single(entry.key_epoch, decode_wmk(&entry.wmk_b64)?);
    for (epoch, wmk_b64) in &entry.previous_wmks_b64 {
      if let Some(wmk) = decode_wmk(wmk_b64) {
        unlocked.epoch_keys.entry(*epoch).or_insert(wmk);
      }
    }
    Some(unlocked)
  }

  fn to_stored(&self, origin: &str, workspace_id: Uuid) -> StoredKeyEntry {
    StoredKeyEntry {
      origin: origin.to_string(),
      workspace_id,
      key_epoch: self.key_epoch,
      wmk_b64: STANDARD.encode(self.wmk.as_bytes()),
      previous_wmks_b64: self
        .epoch_keys
        .iter()
        .filter(|(epoch, _)| **epoch != self.key_epoch)
        .map(|(epoch, wmk)| (*epoch, STANDARD.encode(wmk.as_bytes())))
        .collect(),
    }
  }

  fn copy_epoch_keys(&self) -> Vec<(u32, WorkspaceMasterKey)> {
    self
      .epoch_keys
      .iter()
      .map(|(epoch, wmk)| (*epoch, WorkspaceMasterKey::from_bytes(*wmk.as_bytes())))
      .collect()
  }

  fn insert(&mut self, key_epoch: u32, wmk: WorkspaceMasterKey) {
    self
      .epoch_keys
      .insert(key_epoch, WorkspaceMasterKey::from_bytes(*wmk.as_bytes()));
    if key_epoch >= self.key_epoch {
      self.key_epoch = key_epoch;
      self.wmk = wmk;
    }
  }

  fn key_for_epoch(&self, epoch: u32) -> Option<WorkspaceMasterKey> {
    if epoch == self.key_epoch {
      Some(WorkspaceMasterKey::from_bytes(*self.wmk.as_bytes()))
    } else {
      self
        .epoch_keys
        .get(&epoch)
        .map(|k| WorkspaceMasterKey::from_bytes(*k.as_bytes()))
    }
  }
}

fn decode_wmk(wmk_b64: &str) -> Option<WorkspaceMasterKey> {
  let bytes = STANDARD.decode(wmk_b64.trim()).ok()?;
  let raw: [u8; 32] = bytes.try_into().ok()?;
  Some(WorkspaceMasterKey::from_bytes(raw))
}

const IDENTITY_SEAL_ORIGIN_PREFIX: &str = "identity-seal:";

type MemberIdentityCache = Arc<Mutex<HashMap<(String, Uuid), Arc<MemberIdentityKeypair>>>>;

/// Thread-safe manager holding unlocked `WorkspaceMasterKey` instances and
/// per-user hybrid `X25519 + ML-KEM-768` member identity keypairs in memory.
#[derive(Clone)]
pub struct E2eeKeyManager {
  keys: Arc<Mutex<HashMap<(String, Uuid), UnlockedEntry>>>,
  identities: MemberIdentityCache,
  persistence: Arc<dyn KeyPersistence>,
}

impl Default for E2eeKeyManager {
  fn default() -> Self {
    Self::in_memory()
  }
}

impl E2eeKeyManager {
  /// Strictly memory-only manager (default for Web `wasm32` & headless tests).
  pub fn in_memory() -> Self {
    Self::with_persistence(Arc::new(MemoryKeyPersistence))
  }

  /// Desktop default: uses the native OS keychain (Windows Credential Manager,
  /// macOS Keychain, or Linux Secret Service with `0600` fallback) and migrates
  /// any legacy plaintext `e2ee_keystore.json` file automatically.
  #[cfg(not(target_arch = "wasm32"))]
  pub fn desktop_default() -> Self {
    Self::with_persistence(Arc::new(
      crate::e2ee_keychain::OsKeychainPersistence::default_for_platform(),
    ))
  }

  /// Web default: strictly memory-only (never persists WMK to `localStorage`).
  #[cfg(target_arch = "wasm32")]
  pub fn desktop_default() -> Self {
    Self::in_memory()
  }

  pub fn with_persistence(persistence: Arc<dyn KeyPersistence>) -> Self {
    let mut map = HashMap::new();
    for item in persistence.load_all() {
      if item.origin.starts_with(IDENTITY_SEAL_ORIGIN_PREFIX) {
        continue;
      }
      if let Some(entry) = UnlockedEntry::from_stored(&item) {
        map.insert((item.origin, item.workspace_id), entry);
      }
    }
    Self {
      keys: Arc::new(Mutex::new(map)),
      identities: Arc::new(Mutex::new(HashMap::new())),
      persistence,
    }
  }

  /// Load an existing per-user hybrid `X25519 + ML-KEM-768` identity keypair
  /// for `(origin, user_id)` (from memory or OS-keychain-sealed storage on
  /// Desktop), or generate and seal a fresh one, returning both the keypair and
  /// the public [`RegisterE2eeIdentityRequest`] ready for `PUT /api/e2ee/identity`.
  pub fn ensure_member_identity(
    &self,
    origin: &str,
    user_id: Uuid,
  ) -> Result<(Arc<MemberIdentityKeypair>, RegisterE2eeIdentityRequest), E2eeClientError> {
    if let Some(existing) = self.get_member_identity(origin, user_id) {
      let req = identity_to_register_request(&existing);
      return Ok((existing, req));
    }
    let fresh = Arc::new(MemberIdentityKeypair::generate());
    let _ = self.persist_member_identity(origin, user_id, &fresh);
    {
      let mut guard = self.identities.lock().unwrap_or_else(|e| e.into_inner());
      guard.insert((origin.to_string(), user_id), fresh.clone());
    }
    let req = identity_to_register_request(&fresh);
    Ok((fresh, req))
  }

  /// Retrieve the cached or OS-keychain-sealed member identity keypair for
  /// `(origin, user_id)` if already created on this device.
  pub fn get_member_identity(
    &self,
    origin: &str,
    user_id: Uuid,
  ) -> Option<Arc<MemberIdentityKeypair>> {
    {
      let guard = self.identities.lock().unwrap_or_else(|e| e.into_inner());
      if let Some(kp) = guard.get(&(origin.to_string(), user_id)) {
        return Some(kp.clone());
      }
    }
    if let Some(kp) = self.load_persisted_member_identity(origin, user_id) {
      let arc = Arc::new(kp);
      let mut guard = self.identities.lock().unwrap_or_else(|e| e.into_inner());
      guard.insert((origin.to_string(), user_id), arc.clone());
      return Some(arc);
    }
    None
  }

  #[cfg(not(target_arch = "wasm32"))]
  fn sealed_identity_path(origin: &str, user_id: Uuid) -> Option<std::path::PathBuf> {
    let hash = crate::net::sha256_hex(origin.as_bytes());
    let short = &hash[..16];
    dirs_next::data_local_dir().map(|d| {
      d.join("mica")
        .join(format!("e2ee_identity_{short}_{user_id}.sealed"))
    })
  }

  #[cfg(not(target_arch = "wasm32"))]
  fn persist_member_identity(
    &self,
    origin: &str,
    user_id: Uuid,
    kp: &MemberIdentityKeypair,
  ) -> Result<(), String> {
    if self.persistence.backend_label() == "仅内存" {
      return Ok(());
    }
    let Some(path) = Self::sealed_identity_path(origin, user_id) else {
      return Ok(());
    };
    let seal_origin = format!("{IDENTITY_SEAL_ORIGIN_PREFIX}{origin}");
    let seal_key = WorkspaceMasterKey::generate();
    self.persistence.save_entry(&StoredKeyEntry {
      origin: seal_origin,
      workspace_id: user_id,
      key_epoch: 1,
      wmk_b64: STANDARD.encode(seal_key.as_bytes()),
      previous_wmks_b64: BTreeMap::new(),
    })?;
    let plain = serde_json::to_vec(&kp.to_secret_bytes()).map_err(|e| e.to_string())?;
    let aad = aad_member_wrap(Uuid::nil(), user_id, 1);
    let env = encrypt_envelope(seal_key.as_bytes(), 1, &plain, &aad).map_err(|e| e.to_string())?;
    write_private_file(&path, &env)
  }

  #[cfg(target_arch = "wasm32")]
  fn persist_member_identity(
    &self,
    _origin: &str,
    _user_id: Uuid,
    _kp: &MemberIdentityKeypair,
  ) -> Result<(), String> {
    Ok(())
  }

  #[cfg(not(target_arch = "wasm32"))]
  fn load_persisted_member_identity(
    &self,
    origin: &str,
    user_id: Uuid,
  ) -> Option<MemberIdentityKeypair> {
    if self.persistence.backend_label() == "仅内存" {
      return None;
    }
    let path = Self::sealed_identity_path(origin, user_id)?;
    let env = std::fs::read(&path).ok()?;
    let seal_origin = format!("{IDENTITY_SEAL_ORIGIN_PREFIX}{origin}");
    let entry = self
      .persistence
      .load_all()
      .into_iter()
      .find(|e| e.origin == seal_origin && e.workspace_id == user_id)?;
    let key_bytes = STANDARD.decode(entry.wmk_b64.trim()).ok()?;
    if key_bytes.len() != 32 {
      return None;
    }
    let mut raw = [0u8; 32];
    raw.copy_from_slice(&key_bytes);
    let aad = aad_member_wrap(Uuid::nil(), user_id, 1);
    let plain = decrypt_envelope(&raw, 1, &env, &aad).ok()?;
    let secret: MemberIdentitySecretBytes = serde_json::from_slice(&plain).ok()?;
    MemberIdentityKeypair::from_secret_bytes(&secret).ok()
  }

  #[cfg(target_arch = "wasm32")]
  fn load_persisted_member_identity(
    &self,
    _origin: &str,
    _user_id: Uuid,
  ) -> Option<MemberIdentityKeypair> {
    None
  }

  pub fn is_unlocked(&self, origin: &str, workspace_id: Uuid) -> bool {
    let guard = self.keys.lock().unwrap_or_else(|e| e.into_inner());
    guard.contains_key(&(origin.to_string(), workspace_id))
  }

  /// Human-readable label of the active key persistence backend.
  pub fn persistence_backend_label(&self) -> &'static str {
    self.persistence.backend_label()
  }

  /// True when an entry for `(origin, workspace_id)` is currently persisted in
  /// the OS keychain / desktop keystore. Always `false` on memory-only Web.
  pub fn has_persisted_key(&self, origin: &str, workspace_id: Uuid) -> bool {
    self
      .persistence
      .load_all()
      .into_iter()
      .any(|e| e.origin == origin && e.workspace_id == workspace_id)
  }

  /// Save or remove an already-unlocked workspace's WMK in the OS keychain
  /// without locking the in-memory session.
  pub fn set_key_persisted(
    &self,
    origin: &str,
    workspace_id: Uuid,
    persist: bool,
  ) -> Result<(), E2eeClientError> {
    if cfg!(target_arch = "wasm32") || !persist {
      self
        .persistence
        .remove_entry(origin, workspace_id)
        .map_err(E2eeClientError::Storage)?;
      return Ok(());
    }
    let entry = {
      let guard = self.keys.lock().unwrap_or_else(|e| e.into_inner());
      guard
        .get(&(origin.to_string(), workspace_id))
        .ok_or(E2eeClientError::WorkspaceLocked)?
        .to_stored(origin, workspace_id)
    };
    self
      .persistence
      .save_entry(&entry)
      .map_err(E2eeClientError::Storage)
  }

  /// Verify a user-entered recovery code against `key_info` locally without
  /// modifying in-memory keys or locking the workspace.
  pub fn verify_recovery_code(
    key_info: &E2eeWorkspaceKeyInfo,
    recovery_code_input: &str,
  ) -> Result<(), E2eeClientError> {
    let code = RecoveryCode::parse(recovery_code_input)?;
    let kdf: RecoveryKdfParams = serde_json::from_value(key_info.recovery_kdf.clone())
      .map_err(|e| E2eeClientError::InvalidJson(e.to_string()))?;
    let wrap_bytes = STANDARD
      .decode(key_info.recovery_wrap_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("recovery_wrap_b64"))?;
    let kcv_bytes = STANDARD
      .decode(key_info.kcv_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("kcv_b64"))?;
    let epoch = key_info.key_epoch.max(1) as u32;
    let _wmk = unwrap_wmk_with_recovery(
      &wrap_bytes,
      key_info.workspace_id,
      epoch,
      &kcv_bytes,
      &code,
      &kdf,
    )?;
    Ok(())
  }

  pub fn get_key(&self, origin: &str, workspace_id: Uuid) -> Option<(u32, WorkspaceMasterKey)> {
    let guard = self.keys.lock().unwrap_or_else(|e| e.into_inner());
    guard.get(&(origin.to_string(), workspace_id)).map(|e| {
      (
        e.key_epoch,
        WorkspaceMasterKey::from_bytes(*e.wmk.as_bytes()),
      )
    })
  }

  /// Fetch the workspace key for a specific `key_epoch` (falls back to current
  /// key only when `epoch == current_epoch`).
  pub fn get_key_for_epoch(
    &self,
    origin: &str,
    workspace_id: Uuid,
    epoch: u32,
  ) -> Option<WorkspaceMasterKey> {
    let guard = self.keys.lock().unwrap_or_else(|e| e.into_inner());
    guard
      .get(&(origin.to_string(), workspace_id))
      .and_then(|e| e.key_for_epoch(epoch))
  }

  /// Auto-select the matching epoch key by peeking the `MCE1` header epoch.
  pub fn get_key_for_envelope(
    &self,
    origin: &str,
    workspace_id: Uuid,
    envelope: &[u8],
  ) -> Option<(u32, WorkspaceMasterKey)> {
    let ep = peek_envelope_epoch(envelope).ok()?;
    self
      .get_key_for_epoch(origin, workspace_id, ep)
      .map(|k| (ep, k))
  }

  pub fn install_key(
    &self,
    origin: &str,
    workspace_id: Uuid,
    key_epoch: u32,
    wmk: WorkspaceMasterKey,
    persist: bool,
  ) -> Result<(), E2eeClientError> {
    let mut guard = self.keys.lock().unwrap_or_else(|e| e.into_inner());
    let key = (origin.to_string(), workspace_id);
    let mut next = match guard.get(&key) {
      Some(existing) => UnlockedEntry {
        key_epoch: existing.key_epoch,
        wmk: WorkspaceMasterKey::from_bytes(*existing.wmk.as_bytes()),
        epoch_keys: existing.copy_epoch_keys().into_iter().collect(),
      },
      None => UnlockedEntry::single(key_epoch, WorkspaceMasterKey::from_bytes(*wmk.as_bytes())),
    };
    next.insert(key_epoch, wmk);
    if persist {
      self
        .persistence
        .save_entry(&next.to_stored(origin, workspace_id))
        .map_err(E2eeClientError::Storage)?;
    }
    guard.insert(key, next);
    Ok(())
  }

  /// Every key held for a workspace, one per epoch.
  pub fn epoch_keys(&self, origin: &str, workspace_id: Uuid) -> Vec<(u32, WorkspaceMasterKey)> {
    let guard = self.keys.lock().unwrap_or_else(|e| e.into_inner());
    guard
      .get(&(origin.to_string(), workspace_id))
      .map(UnlockedEntry::copy_epoch_keys)
      .unwrap_or_default()
  }

  /// Bring back the keys remembered on this device for `origin`, after
  /// [`Self::lock_origin`] cleared them from memory at sign-out.
  pub fn reload_persisted_origin(&self, origin: &str) {
    let stored = self.persistence.load_all();
    let mut guard = self.keys.lock().unwrap_or_else(|e| e.into_inner());
    for item in stored.iter().filter(|e| e.origin == origin) {
      if let Some(entry) = UnlockedEntry::from_stored(item) {
        guard
          .entry((item.origin.clone(), item.workspace_id))
          .or_insert(entry);
      }
    }
  }

  /// Phase 3: Unlock a workspace using the collaborator's own hybrid identity
  /// keypair and per-epoch wraps fetched from `GET .../e2ee/my-wraps`.
  /// Installs ALL historical & current epoch keys into the keyring.
  pub fn unlock_with_member_wraps(
    &self,
    origin: &str,
    my_user_id: Uuid,
    identity: &MemberIdentityKeypair,
    my_wraps: &E2eeMyWrapsResponse,
    persist: bool,
  ) -> Result<u32, E2eeClientError> {
    let kcv = STANDARD
      .decode(my_wraps.kcv_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("kcv_b64"))?;
    let unwrap = |rec: &E2eeMemberWrapRecord| -> Result<WorkspaceMasterKey, E2eeClientError> {
      let field = |b64: &str, name: &'static str| {
        STANDARD
          .decode(b64.trim())
          .map_err(|_| E2eeClientError::InvalidBase64(name))
      };
      let expected_kcv = (rec.key_epoch == my_wraps.current_epoch).then_some(kcv.as_slice());
      Ok(identity.unwrap_wmk_for_member(
        my_wraps.workspace_id,
        my_user_id,
        rec.key_epoch.max(1) as u32,
        expected_kcv,
        &MemberKeyWrap {
          ephemeral_pk_x25519: field(&rec.ephemeral_pk_x25519_b64, "ephemeral_pk_x25519_b64")?,
          ct_mlkem768: field(&rec.ct_kem_b64, "ct_kem_b64")?,
          wrapped_wmk: field(&rec.wrapped_wmk_b64, "wrapped_wmk_b64")?,
        },
      )?)
    };
    let mut installed_latest = 0u32;
    for rec in &my_wraps.wraps {
      let wmk = match unwrap(rec) {
        Ok(wmk) => wmk,
        Err(err) if rec.key_epoch == my_wraps.current_epoch => return Err(err),
        // Sealed to an identity this device no longer has. That costs the pages
        // of one epoch; failing here would cost the whole workspace.
        Err(_) => continue,
      };
      let ep = rec.key_epoch.max(1) as u32;
      self.install_key(origin, my_wraps.workspace_id, ep, wmk, persist)?;
      installed_latest = installed_latest.max(ep);
    }
    if installed_latest == 0 {
      return Err(E2eeClientError::WorkspaceLocked);
    }
    Ok(installed_latest)
  }

  /// Phase 3: Prepare a `POST .../e2ee/members/{uid}/wrap` request wrapping the
  /// current workspace WMK for `recipient_user_id`.
  pub fn prepare_member_wrap_request(
    &self,
    origin: &str,
    workspace_id: Uuid,
    recipient_user_id: Uuid,
    recipient_pub: &MemberPublicKeyBundle,
  ) -> Result<GrantE2eeMemberWrapRequest, E2eeClientError> {
    let (epoch, wmk) = self
      .get_key(origin, workspace_id)
      .ok_or(E2eeClientError::WorkspaceLocked)?;
    let wrap = wrap_wmk_for_member(workspace_id, recipient_user_id, epoch, &wmk, recipient_pub)?;
    Ok(GrantE2eeMemberWrapRequest {
      key_epoch: epoch as i32,
      ephemeral_pk_x25519_b64: STANDARD.encode(&wrap.ephemeral_pk_x25519),
      ct_kem_b64: STANDARD.encode(&wrap.ct_mlkem768),
      wrapped_wmk_b64: STANDARD.encode(&wrap.wrapped_wmk),
    })
  }

  /// Phase 3: Prepare an atomic `POST .../e2ee/rotate-epoch` request that bumps
  /// `key_epoch + 1`, optionally revokes `revoke_user_id`, generates a fresh
  /// recovery code & WMK, and wraps the new WMK for all `remaining_members`.
  #[allow(clippy::too_many_arguments)]
  pub fn prepare_rotate_epoch_request(
    &self,
    origin: &str,
    workspace_id: Uuid,
    workspace_name: &str,
    revoke_user_id: Option<Uuid>,
    remaining_members: &[(Uuid, MemberPublicKeyBundle)],
    kdf: RecoveryKdfParams,
  ) -> Result<
    (
      RotateE2eeEpochRequest,
      RecoveryCode,
      WorkspaceMasterKey,
      u32,
    ),
    E2eeClientError,
  > {
    let (cur_epoch, _) = self
      .get_key(origin, workspace_id)
      .ok_or(E2eeClientError::WorkspaceLocked)?;
    let new_epoch = cur_epoch + 1;
    let new_recovery = RecoveryCode::generate();
    let bundle = prepare_epoch_rotation(
      workspace_id,
      new_epoch,
      workspace_name,
      &new_recovery,
      kdf,
      remaining_members,
    )?;
    let kdf_val = serde_json::to_value(&bundle.new_recovery_kdf)
      .map_err(|e| E2eeClientError::InvalidJson(e.to_string()))?;
    let member_wraps = bundle
      .member_wraps
      .into_iter()
      .map(|(uid, w)| E2eeMemberWrapPayload {
        user_id: uid,
        ephemeral_pk_x25519_b64: STANDARD.encode(&w.ephemeral_pk_x25519),
        ct_kem_b64: STANDARD.encode(&w.ct_mlkem768),
        wrapped_wmk_b64: STANDARD.encode(&w.wrapped_wmk),
      })
      .collect();
    let req = RotateE2eeEpochRequest {
      expected_current_epoch: cur_epoch as i32,
      revoke_user_id,
      new_kcv_b64: STANDARD.encode(bundle.new_kcv),
      new_encrypted_name_b64: STANDARD.encode(&bundle.new_encrypted_name),
      new_recovery_wrap_b64: STANDARD.encode(&bundle.new_recovery_wrap),
      new_recovery_kdf: kdf_val,
      member_wraps,
    };
    Ok((req, new_recovery, bundle.new_wmk, new_epoch))
  }

  /// Lock a single workspace immediately, zeroizing its in-memory WMK and
  /// optionally purging its persisted entry.
  pub fn lock_workspace(&self, origin: &str, workspace_id: Uuid, forget_persisted: bool) {
    {
      let mut guard = self.keys.lock().unwrap_or_else(|e| e.into_inner());
      guard.remove(&(origin.to_string(), workspace_id));
    }
    if forget_persisted {
      let _ = self.persistence.remove_entry(origin, workspace_id);
    }
  }

  /// Lock and clear all keys for a server origin (called on logout / account switch).
  pub fn lock_origin(&self, origin: &str, forget_persisted: bool) {
    {
      let mut guard = self.keys.lock().unwrap_or_else(|e| e.into_inner());
      guard.retain(|(o, _), _| o != origin);
    }
    {
      let mut id_guard = self.identities.lock().unwrap_or_else(|e| e.into_inner());
      id_guard.retain(|(o, _), _| o != origin);
    }
    if forget_persisted {
      let _ = self.persistence.remove_origin(origin);
    }
  }

  /// Prepare a `POST /api/workspaces/e2ee` request, returning the generated
  /// `RecoveryCode` (to display ONCE to the user) and `WorkspaceMasterKey`.
  pub fn prepare_create_workspace(
    name: &str,
    allow_web_unlock: bool,
    kdf_params: &RecoveryKdfParams,
  ) -> Result<(CreateE2eeWorkspaceRequest, RecoveryCode, WorkspaceMasterKey), E2eeClientError> {
    let workspace_id = Uuid::new_v4();
    let wmk = WorkspaceMasterKey::generate();
    let recovery_code = RecoveryCode::generate();
    let kcv = wmk.kcv(workspace_id);
    let encrypted_name = wmk.encrypt_workspace_name(workspace_id, 1, name)?;
    let recovery_wrap = wrap_wmk_with_recovery(&wmk, workspace_id, 1, &recovery_code, kdf_params)?;
    let recovery_kdf =
      serde_json::to_value(kdf_params).map_err(|e| E2eeClientError::InvalidJson(e.to_string()))?;

    let req = CreateE2eeWorkspaceRequest {
      workspace_id,
      encrypted_name_b64: STANDARD.encode(&encrypted_name),
      kcv_b64: STANDARD.encode(kcv),
      recovery_wrap_b64: STANDARD.encode(&recovery_wrap),
      recovery_kdf,
      allow_web_unlock,
    };
    Ok((req, recovery_code, wmk))
  }

  /// Unlock an encrypted workspace using the user's recovery code and server
  /// `E2eeWorkspaceKeyInfo`, verifying the 16-byte KCV locally.
  pub fn unlock_with_recovery_code(
    &self,
    origin: &str,
    key_info: &E2eeWorkspaceKeyInfo,
    recovery_code_input: &str,
    persist: bool,
  ) -> Result<String, E2eeClientError> {
    #[cfg(target_arch = "wasm32")]
    if !key_info.allow_web_unlock {
      return Err(E2eeClientError::WebUnlockDisabled);
    }

    let code = RecoveryCode::parse(recovery_code_input)?;
    let kdf: RecoveryKdfParams = serde_json::from_value(key_info.recovery_kdf.clone())
      .map_err(|e| E2eeClientError::InvalidJson(e.to_string()))?;
    let wrap_bytes = STANDARD
      .decode(key_info.recovery_wrap_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("recovery_wrap_b64"))?;
    let kcv_bytes = STANDARD
      .decode(key_info.kcv_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("kcv_b64"))?;

    let epoch = key_info.key_epoch.max(1) as u32;
    let wmk = unwrap_wmk_with_recovery(
      &wrap_bytes,
      key_info.workspace_id,
      epoch,
      &kcv_bytes,
      &code,
      &kdf,
    )?;

    let name_bytes = STANDARD
      .decode(key_info.encrypted_name_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("encrypted_name_b64"))?;
    let workspace_name = wmk.decrypt_workspace_name(key_info.workspace_id, epoch, &name_bytes)?;

    // On Web (`wasm32`), never persist WMK even if caller passes `persist = true`.
    let effective_persist = if cfg!(target_arch = "wasm32") {
      false
    } else {
      persist
    };
    self.install_key(origin, key_info.workspace_id, epoch, wmk, effective_persist)?;
    Ok(workspace_name)
  }

  /// Start a hybrid `X25519 + ML-KEM-768` pairing session on a locked device.
  /// Once the server returns `pairing_id`, compute the 6-digit SAS code with
  /// [`Self::session_sas_code`].
  pub fn start_pairing(workspace_id: Uuid) -> (PairingSession, StartPairingRequest) {
    let (session, bundle) = PairingSession::start();
    let req = StartPairingRequest {
      workspace_id,
      new_pk_x25519_b64: STANDARD.encode(&bundle.pk_x25519),
      new_pk_mlkem_b64: STANDARD.encode(&bundle.pk_mlkem768),
    };
    (session, req)
  }

  /// Compute the 6-digit SAS code on the new device after receiving `pairing_id`.
  pub fn session_sas_code(pairing_id: Uuid, session: &PairingSession) -> String {
    compute_sas_code(pairing_id, session.public_bundle())
  }

  /// Compute the 6-digit SAS code for an incoming `PairingRecord` on a trusted device.
  pub fn pairing_sas_code(record: &PairingRecord) -> Result<String, E2eeClientError> {
    let pk_x = STANDARD
      .decode(record.new_pk_x25519_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("new_pk_x25519_b64"))?;
    let pk_ml = STANDARD
      .decode(record.new_pk_mlkem_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("new_pk_mlkem_b64"))?;
    let bundle = PairingPublicBundle {
      pk_x25519: pk_x,
      pk_mlkem768: pk_ml,
    };
    Ok(compute_sas_code(record.pairing_id, &bundle))
  }

  /// Approve a pending pairing on an already-unlocked trusted device.
  pub fn approve_pairing(
    &self,
    origin: &str,
    record: &PairingRecord,
  ) -> Result<(ApprovePairingRequest, String), E2eeClientError> {
    let (epoch, wmk) = self
      .get_key(origin, record.workspace_id)
      .ok_or(E2eeClientError::WorkspaceLocked)?;
    let pk_x = STANDARD
      .decode(record.new_pk_x25519_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("new_pk_x25519_b64"))?;
    let pk_ml = STANDARD
      .decode(record.new_pk_mlkem_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("new_pk_mlkem_b64"))?;
    let bundle = PairingPublicBundle {
      pk_x25519: pk_x,
      pk_mlkem768: pk_ml,
    };
    let sas = compute_sas_code(record.pairing_id, &bundle);
    let approval =
      crypto_approve_pairing(record.pairing_id, record.workspace_id, epoch, &wmk, &bundle)?;
    let req = ApprovePairingRequest {
      old_pk_x25519_b64: STANDARD.encode(&approval.old_pk_x25519),
      ct_kem_b64: STANDARD.encode(&approval.ct_mlkem768),
      wrapped_wmk_b64: STANDARD.encode(&approval.wrapped_wmk),
    };
    Ok((req, sas))
  }

  /// Finish a pairing session on the newly-unlocked device after polling `status == "approved"`.
  pub fn finish_pairing(
    &self,
    origin: &str,
    session: PairingSession,
    record: &PairingRecord,
    key_info: &E2eeWorkspaceKeyInfo,
    persist: bool,
  ) -> Result<String, E2eeClientError> {
    let old_pk_b64 = record
      .old_pk_x25519_b64
      .as_deref()
      .ok_or(E2eeClientError::PairingIncomplete)?;
    let ct_b64 = record
      .ct_kem_b64
      .as_deref()
      .ok_or(E2eeClientError::PairingIncomplete)?;
    let wrap_b64 = record
      .wrapped_wmk_b64
      .as_deref()
      .ok_or(E2eeClientError::PairingIncomplete)?;

    let old_pk_x25519 = STANDARD
      .decode(old_pk_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("old_pk_x25519_b64"))?;
    let ct_mlkem768 = STANDARD
      .decode(ct_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("ct_kem_b64"))?;
    let wrapped_wmk = STANDARD
      .decode(wrap_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("wrapped_wmk_b64"))?;
    let kcv = STANDARD
      .decode(key_info.kcv_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("kcv_b64"))?;

    let epoch = key_info.key_epoch.max(1) as u32;
    let approval = PairingApprovalPayload {
      old_pk_x25519,
      ct_mlkem768,
      wrapped_wmk,
    };
    let wmk = session.finish(
      record.pairing_id,
      key_info.workspace_id,
      epoch,
      &kcv,
      &approval,
    )?;

    let name_bytes = STANDARD
      .decode(key_info.encrypted_name_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("encrypted_name_b64"))?;
    let ws_name = wmk.decrypt_workspace_name(key_info.workspace_id, epoch, &name_bytes)?;

    let effective_persist = if cfg!(target_arch = "wasm32") {
      false
    } else {
      persist
    };
    self.install_key(origin, key_info.workspace_id, epoch, wmk, effective_persist)?;
    Ok(ws_name)
  }

  /// Rotate the workspace recovery code (Option A) without re-encrypting any documents.
  pub fn prepare_rotate_recovery_code(
    &self,
    origin: &str,
    workspace_id: Uuid,
    kdf_params: &RecoveryKdfParams,
  ) -> Result<(UpdateE2eeWorkspaceRequest, RecoveryCode), E2eeClientError> {
    let (epoch, wmk) = self
      .get_key(origin, workspace_id)
      .ok_or(E2eeClientError::WorkspaceLocked)?;
    let new_code = RecoveryCode::generate();
    let wrap = wrap_wmk_with_recovery(&wmk, workspace_id, epoch, &new_code, kdf_params)?;
    let kdf_val =
      serde_json::to_value(kdf_params).map_err(|e| E2eeClientError::InvalidJson(e.to_string()))?;
    let req = UpdateE2eeWorkspaceRequest {
      encrypted_name_b64: None,
      allow_web_unlock: None,
      recovery_wrap_b64: Some(STANDARD.encode(&wrap)),
      recovery_kdf: Some(kdf_val),
    };
    Ok((req, new_code))
  }

  pub fn encrypt_workspace_name(
    &self,
    origin: &str,
    workspace_id: Uuid,
    name: &str,
  ) -> Result<String, E2eeClientError> {
    let (epoch, wmk) = self
      .get_key(origin, workspace_id)
      .ok_or(E2eeClientError::WorkspaceLocked)?;
    let env = wmk.encrypt_workspace_name(workspace_id, epoch, name)?;
    Ok(STANDARD.encode(&env))
  }

  pub fn decrypt_workspace_name(
    &self,
    origin: &str,
    workspace_id: Uuid,
    encrypted_name_b64: &str,
  ) -> Result<String, E2eeClientError> {
    let bytes = STANDARD
      .decode(encrypted_name_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("encrypted_name"))?;
    let (epoch, wmk) = self
      .get_key_for_envelope(origin, workspace_id, &bytes)
      .or_else(|| self.get_key(origin, workspace_id))
      .ok_or(E2eeClientError::WorkspaceLocked)?;
    Ok(wmk.decrypt_workspace_name(workspace_id, epoch, &bytes)?)
  }

  pub fn encrypt_view_meta(
    &self,
    origin: &str,
    workspace_id: Uuid,
    view_id: Uuid,
    name: &str,
    icon: Option<String>,
  ) -> Result<String, E2eeClientError> {
    let (epoch, wmk) = self
      .get_key(origin, workspace_id)
      .ok_or(E2eeClientError::WorkspaceLocked)?;
    let meta = EncryptedViewMeta {
      name: name.to_string(),
      icon,
    };
    let env = wmk.encrypt_view_meta(workspace_id, view_id, epoch, &meta)?;
    Ok(STANDARD.encode(&env))
  }

  pub fn decrypt_view_meta(
    &self,
    origin: &str,
    workspace_id: Uuid,
    view_id: Uuid,
    encrypted_meta_b64: &str,
  ) -> Result<EncryptedViewMeta, E2eeClientError> {
    let bytes = STANDARD
      .decode(encrypted_meta_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("encrypted_meta"))?;
    let (epoch, wmk) = self
      .get_key_for_envelope(origin, workspace_id, &bytes)
      .or_else(|| self.get_key(origin, workspace_id))
      .ok_or(E2eeClientError::WorkspaceLocked)?;
    Ok(wmk.decrypt_view_meta(workspace_id, view_id, epoch, &bytes)?)
  }

  /// Hydrate decrypted `{name, icon}` onto views in memory; locked or corrupted
  /// views get a clear placeholder without failing the whole tree.
  pub fn hydrate_views_in_memory(
    &self,
    origin: &str,
    workspace_id: Uuid,
    views: Vec<View>,
  ) -> Vec<View> {
    views
      .into_iter()
      .map(|mut v| {
        if let Some(meta_b64) = v.encrypted_meta.clone() {
          match self.decrypt_view_meta(origin, workspace_id, v.id, &meta_b64) {
            Ok(meta) => {
              v.name = meta.name;
              v.icon = meta.icon;
            }
            Err(_) => {
              v.name = if v.object_type == "folder" {
                "🔒 加密文件夹".to_string()
              } else {
                "🔒 加密页面".to_string()
              };
              v.icon = None;
            }
          }
        }
        v
      })
      .collect()
  }

  /// Encrypt a file's plaintext bytes into an `MCEF` stream + block metadata.
  pub fn encrypt_file_for_upload(
    workspace_id: Uuid,
    file_id: Uuid,
    plain_bytes: &[u8],
    file_name: &str,
    mime_type: &str,
  ) -> Result<(Vec<u8>, E2eeFileBlockMeta), E2eeClientError> {
    let dek = FileDek::generate();
    let chunk_size = DEFAULT_FILE_CHUNK_SIZE;
    let encrypted = encrypt_file_bytes(&dek, workspace_id, file_id, plain_bytes, chunk_size)?;
    let meta = E2eeFileBlockMeta {
      ver: 1,
      dek_b64: STANDARD.encode(dek.as_bytes()),
      chunk_size,
      mime: mime_type.to_string(),
      name: file_name.to_string(),
      plain_size: plain_bytes.len() as u64,
    };
    Ok((encrypted, meta))
  }

  /// Decrypt a downloaded `MCEF` blob using the block's `E2eeFileBlockMeta`.
  pub fn decrypt_downloaded_file(
    workspace_id: Uuid,
    file_id: Uuid,
    mcef_bytes: &[u8],
    meta: &E2eeFileBlockMeta,
  ) -> Result<Vec<u8>, E2eeClientError> {
    let dek_vec = STANDARD
      .decode(meta.dek_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("dek_b64"))?;
    let dek_arr: [u8; 32] = dek_vec.try_into().map_err(|_| {
      E2eeClientError::Crypto(CryptoError::InvalidKeyLength {
        expected: 32,
        actual: 0,
      })
    })?;
    let dek = FileDek::from_bytes(dek_arr);
    Ok(decrypt_file_bytes(&dek, workspace_id, file_id, mcef_bytes)?)
  }

  /// Encrypt a single incremental yrs CRDT update for a background write
  /// (`POST /api/workspaces/{ws}/documents/{doc}/e2ee/updates`).
  pub fn encrypt_doc_update_b64(
    &self,
    origin: &str,
    workspace_id: Uuid,
    doc_id: Uuid,
    client_op_id: Uuid,
    yrs_update: &[u8],
  ) -> Result<(i32, String), E2eeClientError> {
    let (epoch, wmk) = self
      .get_key(origin, workspace_id)
      .ok_or(E2eeClientError::WorkspaceLocked)?;
    let env = wmk.encrypt_doc_update(workspace_id, doc_id, epoch, client_op_id, yrs_update)?;
    Ok((epoch as i32, STANDARD.encode(&env)))
  }

  /// Encrypt a workspace board payload (JSON / yrs bytes) into a base64 `MCE1`
  /// envelope along with its `key_epoch` for `PUT /api/workspaces/{ws}/e2ee/board`.
  pub fn encrypt_workspace_board_b64(
    &self,
    origin: &str,
    workspace_id: Uuid,
    plain_bytes: &[u8],
  ) -> Result<(i32, String), E2eeClientError> {
    let (epoch, wmk) = self
      .get_key(origin, workspace_id)
      .ok_or(E2eeClientError::WorkspaceLocked)?;
    let env = wmk.encrypt_workspace_board(workspace_id, epoch, plain_bytes)?;
    Ok((epoch as i32, STANDARD.encode(&env)))
  }

  /// Decrypt a base64 `MCE1` workspace board envelope fetched from
  /// `GET /api/workspaces/{ws}/e2ee/board`.
  pub fn decrypt_workspace_board_b64(
    &self,
    origin: &str,
    workspace_id: Uuid,
    key_epoch: i32,
    ciphertext_b64: &str,
  ) -> Result<Vec<u8>, E2eeClientError> {
    let bytes = STANDARD
      .decode(ciphertext_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("e2ee_board"))?;
    let ep = key_epoch.max(1) as u32;
    let wmk = self
      .get_key_for_epoch(origin, workspace_id, ep)
      .ok_or(E2eeClientError::WorkspaceLocked)?;
    Ok(wmk.decrypt_workspace_board(workspace_id, ep, &bytes)?)
  }

  /// Seal a document checkpoint into a [`CreateE2eeVersionRequest`] (encrypted
  /// Yrs state + optional encrypted label + referenced `file_id`s for Blob GC).
  pub fn prepare_create_e2ee_version(
    &self,
    origin: &str,
    workspace_id: Uuid,
    doc_id: Uuid,
    doc: &MicaDoc,
    label: Option<&str>,
  ) -> Result<mica_api_types::e2ee::CreateE2eeVersionRequest, E2eeClientError> {
    let (epoch, wmk) = self
      .get_key(origin, workspace_id)
      .ok_or(E2eeClientError::WorkspaceLocked)?;
    let version_id = Uuid::new_v4();
    let state = doc.encode_state();
    let env = wmk.encrypt_doc_version(workspace_id, doc_id, version_id, epoch, &state)?;
    let encrypted_label_b64 = match label.map(str::trim).filter(|s| !s.is_empty()) {
      Some(lbl) => {
        let lbl_env =
          wmk.encrypt_doc_version(workspace_id, doc_id, version_id, epoch, lbl.as_bytes())?;
        Some(STANDARD.encode(&lbl_env))
      }
      None => None,
    };
    let referenced_file_ids = mica_sync::e2ee::extract_doc_file_ids(doc);
    Ok(mica_api_types::e2ee::CreateE2eeVersionRequest {
      version_id,
      key_epoch: epoch as i32,
      is_named: encrypted_label_b64.is_some(),
      encrypted_label_b64,
      ciphertext_b64: STANDARD.encode(&env),
      referenced_file_ids,
    })
  }

  /// Decrypt an [`E2eeVersionEntry`] fetched from `GET .../e2ee/versions` into
  /// `(decrypted_label, decrypted_markdown)`.
  pub fn decrypt_e2ee_version(
    &self,
    origin: &str,
    workspace_id: Uuid,
    entry: &mica_api_types::e2ee::E2eeVersionEntry,
  ) -> Result<(Option<String>, String), E2eeClientError> {
    let ep = entry.key_epoch.max(1) as u32;
    let wmk = self
      .get_key_for_epoch(origin, workspace_id, ep)
      .ok_or(E2eeClientError::WorkspaceLocked)?;
    let state_ct = STANDARD
      .decode(entry.ciphertext_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("e2ee_version_ciphertext"))?;
    let state_plain =
      wmk.decrypt_doc_version(workspace_id, entry.document_id, entry.id, ep, &state_ct)?;
    let doc = MicaDoc::from_update(&state_plain)
      .map_err(|e| E2eeClientError::Storage(format!("corrupt decrypted version doc: {e}")))?;
    let md = markdown_from_doc(&doc);
    let label = match entry.encrypted_label_b64.as_deref() {
      Some(b64) if !b64.trim().is_empty() => {
        let lbl_ct = STANDARD
          .decode(b64.trim())
          .map_err(|_| E2eeClientError::InvalidBase64("e2ee_version_label"))?;
        let lbl_plain =
          wmk.decrypt_doc_version(workspace_id, entry.document_id, entry.id, ep, &lbl_ct)?;
        String::from_utf8(lbl_plain).ok()
      }
      _ => None,
    };
    Ok((label, md))
  }
}

// ── Ciphertext-Only Local SQLite Vault Bridge ────────────────────────────────

/// Build a public-only [`RegisterE2eeIdentityRequest`] from a member identity keypair.
fn identity_to_register_request(kp: &MemberIdentityKeypair) -> RegisterE2eeIdentityRequest {
  RegisterE2eeIdentityRequest {
    pk_x25519_b64: STANDARD.encode(&kp.public_bundle().pk_x25519),
    pk_mlkem_b64: STANDARD.encode(&kp.public_bundle().pk_mlkem768),
    encrypted_sk_b64: None,
    kdf_params: None,
  }
}

/// Persists `e2ee_v1` workspace views and documents into local `VaultStore`
/// (`store.db`) strictly as `MCE1` ciphertext — zero plaintext ever touches disk.
pub struct E2eeVaultBridge;

impl E2eeVaultBridge {
  fn view_meta_key(origin: &str, view_id: Uuid) -> String {
    format!("e2ee_vm:{origin}:{view_id}")
  }

  fn doc_ct_key(origin: &str, doc_id: Uuid) -> String {
    format!("e2ee_doc:{origin}:{doc_id}")
  }

  fn board_ct_key(origin: &str, workspace_id: Uuid) -> String {
    format!("e2ee_board:{origin}:{workspace_id}")
  }

  /// Replace all cached views for an `e2ee_v1` workspace in `store.db` with
  /// scrubbed plaintext columns (`name = ""`, `icon = None`) and `MCE1`
  /// `encrypted_meta` entries — zero plaintext view metadata touches disk.
  pub fn replace_workspace_views_ciphertext(
    vault: &VaultStore,
    origin: &str,
    workspace_id: Uuid,
    views: &[View],
  ) -> Result<(), E2eeClientError> {
    let mut scrubbed = Vec::with_capacity(views.len());
    for v in views {
      let mut row = v.clone();
      row.name = String::new();
      row.icon = None;
      scrubbed.push(row);
      if let Some(meta_b64) = v.encrypted_meta.as_deref()
        && !meta_b64.trim().is_empty()
      {
        vault
          .set_pref(&Self::view_meta_key(origin, v.id), meta_b64)
          .map_err(E2eeClientError::Storage)?;
      }
    }
    vault
      .replace_workspace_views(origin, workspace_id, &scrubbed)
      .map_err(E2eeClientError::Storage)?;
    Ok(())
  }

  /// Save an E2EE view to `store.db` with scrubbed plaintext columns (`name = ""`,
  /// `icon = None`) and `encrypted_meta` stored separately as `MCE1` ciphertext.
  pub fn save_view_ciphertext(
    vault: &VaultStore,
    origin: &str,
    view: &View,
  ) -> Result<(), E2eeClientError> {
    let enc_meta = view
      .encrypted_meta
      .as_deref()
      .ok_or_else(|| E2eeClientError::Storage("missing encrypted_meta for e2ee view".into()))?;
    let mut scrubbed = view.clone();
    scrubbed.name = String::new();
    scrubbed.icon = None;
    vault
      .save_view(origin, &scrubbed)
      .map_err(E2eeClientError::Storage)?;
    vault
      .set_pref(&Self::view_meta_key(origin, view.id), enc_meta)
      .map_err(E2eeClientError::Storage)?;
    Ok(())
  }

  /// Load views for an `e2ee_v1` workspace from `store.db` and decrypt their
  /// `{name, icon}` in memory if `key_manager` holds the unlocked WMK.
  pub fn load_views_decrypted(
    vault: &VaultStore,
    origin: &str,
    workspace_id: Uuid,
    key_manager: &E2eeKeyManager,
  ) -> Vec<View> {
    let views: Vec<View> = vault
      .list_views(origin)
      .into_iter()
      .filter(|v| v.workspace_id == workspace_id)
      .map(|mut v| {
        if v.encrypted_meta.is_none() {
          v.encrypted_meta = vault.get_pref(&Self::view_meta_key(origin, v.id));
        }
        v
      })
      .collect();
    key_manager.hydrate_views_in_memory(origin, workspace_id, views)
  }

  /// Encrypt `doc` into an `MCE1` envelope and persist ONLY the ciphertext into `store.db`.
  pub fn save_doc_ciphertext(
    vault: &VaultStore,
    origin: &str,
    workspace_id: Uuid,
    doc_id: Uuid,
    doc: &MicaDoc,
    key_manager: &E2eeKeyManager,
  ) -> Result<(), E2eeClientError> {
    let (epoch, wmk) = key_manager
      .get_key(origin, workspace_id)
      .ok_or(E2eeClientError::WorkspaceLocked)?;
    let state = doc.encode_state();
    let env = wmk.encrypt_doc_snapshot(workspace_id, doc_id, epoch, 0, 0, &state)?;
    vault
      .set_pref(&Self::doc_ct_key(origin, doc_id), &STANDARD.encode(&env))
      .map_err(E2eeClientError::Storage)?;
    Ok(())
  }

  /// Persist an already-sealed `MCE1` document envelope directly into `store.db`.
  pub fn save_raw_doc_envelope(
    vault: &VaultStore,
    origin: &str,
    doc_id: Uuid,
    envelope: &[u8],
  ) -> Result<(), E2eeClientError> {
    vault
      .set_pref(
        &Self::doc_ct_key(origin, doc_id),
        &STANDARD.encode(envelope),
      )
      .map_err(E2eeClientError::Storage)
  }

  /// Load and decrypt a cached E2EE document from `store.db` into memory.
  pub fn load_doc_decrypted(
    vault: &VaultStore,
    origin: &str,
    workspace_id: Uuid,
    doc_id: Uuid,
    key_manager: &E2eeKeyManager,
  ) -> Result<Option<MicaDoc>, E2eeClientError> {
    if !key_manager.is_unlocked(origin, workspace_id) {
      return Err(E2eeClientError::WorkspaceLocked);
    }
    let Some(b64) = vault.get_pref(&Self::doc_ct_key(origin, doc_id)) else {
      return Ok(None);
    };
    let bytes = STANDARD
      .decode(b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("e2ee_doc_cache"))?;
    // A page last saved before a rotation is still under the older key.
    let (epoch, wmk) = key_manager
      .get_key_for_envelope(origin, workspace_id, &bytes)
      .ok_or(E2eeClientError::WorkspaceLocked)?;
    let plain = wmk.decrypt_doc_snapshot(workspace_id, doc_id, epoch, 0, 0, &bytes)?;
    let doc = MicaDoc::from_update(&plain)
      .map_err(|e| E2eeClientError::Storage(format!("corrupt decrypted yrs doc: {e}")))?;
    Ok(Some(doc))
  }

  /// Load and decrypt a cached E2EE document from `store.db` into Markdown in memory.
  pub fn load_doc_markdown_decrypted(
    vault: &VaultStore,
    origin: &str,
    workspace_id: Uuid,
    doc_id: Uuid,
    key_manager: &E2eeKeyManager,
  ) -> Option<String> {
    let doc = Self::load_doc_decrypted(vault, origin, workspace_id, doc_id, key_manager)
      .ok()
      .flatten()?;
    Some(markdown_from_doc(&doc))
  }

  /// Parse Markdown into a `MicaDoc`, seal with `MCE1`, and persist ONLY ciphertext
  /// into `store.db` (used by local offline `e2ee_v1` workspaces).
  pub fn save_markdown_ciphertext(
    vault: &VaultStore,
    origin: &str,
    workspace_id: Uuid,
    doc_id: Uuid,
    markdown: &str,
    key_manager: &E2eeKeyManager,
  ) -> Result<(), E2eeClientError> {
    let doc = doc_from_markdown(markdown, None);
    Self::save_doc_ciphertext(vault, origin, workspace_id, doc_id, &doc, key_manager)
  }

  /// Persist an encrypted workspace board snapshot (`MCE1`) into `store.db`.
  pub fn save_board_ciphertext(
    vault: &VaultStore,
    origin: &str,
    workspace_id: Uuid,
    board_bytes: &[u8],
    key_manager: &E2eeKeyManager,
  ) -> Result<(), E2eeClientError> {
    let (_epoch, b64) =
      key_manager.encrypt_workspace_board_b64(origin, workspace_id, board_bytes)?;
    vault
      .set_pref(&Self::board_ct_key(origin, workspace_id), &b64)
      .map_err(E2eeClientError::Storage)
  }

  /// Load and decrypt a cached E2EE workspace board snapshot from `store.db`.
  pub fn load_board_decrypted(
    vault: &VaultStore,
    origin: &str,
    workspace_id: Uuid,
    key_manager: &E2eeKeyManager,
  ) -> Result<Option<Vec<u8>>, E2eeClientError> {
    if !key_manager.is_unlocked(origin, workspace_id) {
      return Err(E2eeClientError::WorkspaceLocked);
    }
    let Some(b64) = vault.get_pref(&Self::board_ct_key(origin, workspace_id)) else {
      return Ok(None);
    };
    let epoch = STANDARD
      .decode(b64.trim())
      .ok()
      .and_then(|bytes| peek_envelope_epoch(&bytes).ok())
      .ok_or(E2eeClientError::InvalidBase64("e2ee_board"))?;
    let plain =
      key_manager.decrypt_workspace_board_b64(origin, workspace_id, epoch as i32, &b64)?;
    Ok(Some(plain))
  }

  /// Export an unlocked `e2ee_v1` workspace's live views (with decrypted titles)
  /// and cached documents (decrypted in memory and serialized to Markdown).
  ///
  /// Fails closed with [`E2eeClientError::WorkspaceLocked`] if the workspace key
  /// is not currently unlocked in memory.
  pub fn export_workspace_decrypted(
    vault: &VaultStore,
    origin: &str,
    workspace_id: Uuid,
    key_manager: &E2eeKeyManager,
  ) -> Result<(Vec<mica_api_types::View>, HashMap<Uuid, String>), E2eeClientError> {
    if !key_manager.is_unlocked(origin, workspace_id) {
      return Err(E2eeClientError::WorkspaceLocked);
    }
    let views: Vec<mica_api_types::View> =
      Self::load_views_decrypted(vault, origin, workspace_id, key_manager)
        .into_iter()
        .filter(|v| !v.is_deleted)
        .collect();
    let mut docs = HashMap::new();
    for v in &views {
      if v.object_type == "folder" {
        continue;
      }
      if let Some(doc) =
        Self::load_doc_decrypted(vault, origin, workspace_id, v.object_id, key_manager)?
      {
        docs.insert(v.object_id, markdown_from_doc(&doc));
      }
    }
    Ok((views, docs))
  }

  /// Local-only in-memory decrypted full-text search for an unlocked `e2ee_v1` workspace.
  /// Never invokes server `/search` and never writes plaintext to disk.
  pub fn search_workspace_local(
    vault: &VaultStore,
    origin: &str,
    workspace_id: Uuid,
    query: &str,
    key_manager: &E2eeKeyManager,
  ) -> Vec<VaultSearchHit> {
    let q = query.trim().to_lowercase();
    if q.is_empty() || !key_manager.is_unlocked(origin, workspace_id) {
      return Vec::new();
    }
    let views = Self::load_views_decrypted(vault, origin, workspace_id, key_manager);
    let mut hits = Vec::new();
    for v in views {
      if v.is_deleted {
        continue;
      }
      let title_match = v.name.to_lowercase().contains(&q);
      let is_folder = v.object_type == "folder";
      let mut snippet = String::new();
      let mut body_match = false;
      if !is_folder
        && let Ok(Some(doc)) =
          Self::load_doc_decrypted(vault, origin, workspace_id, v.object_id, key_manager)
      {
        let text = extract_document_search_text(&doc.to_blocks());
        let lower = text.to_lowercase();
        if let Some(pos) = lower.find(&q) {
          body_match = true;
          let start = text.floor_char_boundary(pos.saturating_sub(24));
          let end = text.ceil_char_boundary((pos + q.len() + 64).min(text.len()));
          snippet = text[start..end].trim().to_string();
        }
      }
      if title_match || body_match {
        hits.push(VaultSearchHit {
          view_id: v.id,
          object_id: v.object_id,
          workspace_id: v.workspace_id,
          name: v.name,
          parent_view_id: v.parent_view_id,
          is_folder,
          title_match,
          snippet,
        });
      }
    }
    hits.sort_by(|a, b| {
      b.title_match
        .cmp(&a.title_match)
        .then_with(|| a.name.cmp(&b.name))
    });
    hits
  }

  /// Background-thread variant of [`Self::search_workspace_local`]: executes
  /// ChaCha20-Poly1305 decryption and `yrs` text extraction off the UI thread
  /// on native platforms (inline on `wasm32`) so typing in large E2EE
  /// workspaces never stalls frame rendering. Plaintext never touches disk or
  /// the cloud server.
  pub async fn search_workspace_local_async(
    vault: VaultStore,
    origin: String,
    workspace_id: Uuid,
    query: String,
    key_manager: E2eeKeyManager,
  ) -> Vec<VaultSearchHit> {
    if query.trim().is_empty() || !key_manager.is_unlocked(&origin, workspace_id) {
      return Vec::new();
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
      crate::net::run_blocking(move || {
        Self::search_workspace_local(&vault, &origin, workspace_id, &query, &key_manager)
      })
      .await
    }
    #[cfg(target_arch = "wasm32")]
    {
      Self::search_workspace_local(&vault, &origin, workspace_id, &query, &key_manager)
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use chrono::Utc;

  #[test]
  fn create_unlock_rotate_and_pair_lifecycle() {
    let origin = "https://mica.test";
    let kdf = RecoveryKdfParams::fast_for_test();
    let (req, code, wmk) =
      E2eeKeyManager::prepare_create_workspace("机密知识库", true, &kdf).unwrap();

    let key_info = E2eeWorkspaceKeyInfo {
      workspace_id: req.workspace_id,
      encryption_mode: "e2ee_v1".into(),
      key_epoch: 1,
      kcv_b64: req.kcv_b64.clone(),
      recovery_wrap_b64: req.recovery_wrap_b64.clone(),
      recovery_kdf: req.recovery_kdf.clone(),
      encrypted_name_b64: req.encrypted_name_b64.clone(),
      allow_web_unlock: true,
    };

    // Device 1 installs initial WMK, rotates recovery code without re-encrypting docs.
    let dev1 = E2eeKeyManager::in_memory();
    dev1
      .install_key(origin, req.workspace_id, 1, wmk, false)
      .unwrap();
    let (rot_req, new_code) = dev1
      .prepare_rotate_recovery_code(
        origin,
        req.workspace_id,
        &RecoveryKdfParams::fast_for_test(),
      )
      .unwrap();

    let rotated_info = E2eeWorkspaceKeyInfo {
      recovery_wrap_b64: rot_req.recovery_wrap_b64.unwrap(),
      recovery_kdf: rot_req.recovery_kdf.unwrap(),
      ..key_info.clone()
    };

    // Device 2 unlocks with new recovery code; old recovery code is rejected!
    let dev2 = E2eeKeyManager::in_memory();
    assert!(
      dev2
        .unlock_with_recovery_code(origin, &rotated_info, &code.to_formatted_string(), false)
        .is_err()
    );
    let name = dev2
      .unlock_with_recovery_code(
        origin,
        &rotated_info,
        &new_code.to_formatted_string(),
        false,
      )
      .unwrap();
    assert_eq!(name, "机密知识库");

    // Device 3 pairs via X25519 + ML-KEM-768 with Device 2.
    let dev3 = E2eeKeyManager::in_memory();
    let (session, start_req) = E2eeKeyManager::start_pairing(req.workspace_id);
    let pairing_id = Uuid::new_v4();
    let sas_new = E2eeKeyManager::session_sas_code(pairing_id, &session);
    let pending_rec = PairingRecord {
      pairing_id,
      workspace_id: req.workspace_id,
      status: "pending".into(),
      new_pk_x25519_b64: start_req.new_pk_x25519_b64,
      new_pk_mlkem_b64: start_req.new_pk_mlkem_b64,
      old_pk_x25519_b64: None,
      ct_kem_b64: None,
      wrapped_wmk_b64: None,
      created_at: Utc::now(),
      expires_at: Utc::now() + chrono::Duration::minutes(5),
    };
    let (approve_req, sas_old) = dev2.approve_pairing(origin, &pending_rec).unwrap();
    assert_eq!(sas_new, sas_old);

    let approved_rec = PairingRecord {
      status: "approved".into(),
      old_pk_x25519_b64: Some(approve_req.old_pk_x25519_b64),
      ct_kem_b64: Some(approve_req.ct_kem_b64),
      wrapped_wmk_b64: Some(approve_req.wrapped_wmk_b64),
      ..pending_rec
    };
    let paired_name = dev3
      .finish_pairing(origin, session, &approved_rec, &rotated_info, false)
      .unwrap();
    assert_eq!(paired_name, "机密知识库");
    assert!(dev3.is_unlocked(origin, req.workspace_id));
  }

  #[test]
  fn ciphertext_only_vault_stores_zero_plaintext_and_supports_local_decrypted_search() {
    let origin = "https://mica.test";
    let vault = VaultStore::in_memory();
    let km = E2eeKeyManager::in_memory();
    let ws_id = Uuid::new_v4();
    let view_id = Uuid::new_v4();
    let doc_id = Uuid::new_v4();
    let wmk = WorkspaceMasterKey::generate();
    km.install_key(origin, ws_id, 1, wmk, false).unwrap();

    let enc_meta = km
      .encrypt_view_meta(origin, ws_id, view_id, "顶级商业计划书", Some("🔐".into()))
      .unwrap();
    let view = View {
      id: view_id,
      workspace_id: ws_id,
      parent_view_id: None,
      object_id: doc_id,
      object_type: "document".into(),
      name: "顶级商业计划书".into(),
      icon: Some("🔐".into()),
      position: "0000000010".into(),
      is_deleted: false,
      created_by: Uuid::nil(),
      created_at: Utc::now(),
      updated_at: Utc::now(),
      state_bytes: None,
      encrypted_meta: Some(enc_meta),
    };
    E2eeVaultBridge::save_view_ciphertext(&vault, origin, &view).unwrap();

    // Verify raw persisted view has ZERO plaintext name/icon on disk!
    let raw_views = vault.list_views(origin);
    assert_eq!(raw_views.len(), 1);
    assert_eq!(raw_views[0].name, "");
    assert_eq!(raw_views[0].icon, None);

    // Save document as ciphertext only.
    let blocks = vec![
      mica_core::Block {
        id: "root".into(),
        kind: "page".into(),
        text: String::new(),
        data: serde_json::json!({}),
        children: vec!["p1".into()],
      },
      mica_core::Block {
        id: "p1".into(),
        kind: "paragraph".into(),
        text: "绝密核心算法参数 Alpha-99".into(),
        data: serde_json::json!({}),
        children: vec![],
      },
    ];
    let doc = MicaDoc::from_blocks("root", &blocks);
    E2eeVaultBridge::save_doc_ciphertext(&vault, origin, ws_id, doc_id, &doc, &km).unwrap();

    // Unlocked: views & doc decrypt cleanly and local search finds body & title!
    let decrypted_views = E2eeVaultBridge::load_views_decrypted(&vault, origin, ws_id, &km);
    assert_eq!(decrypted_views[0].name, "顶级商业计划书");
    assert_eq!(decrypted_views[0].icon.as_deref(), Some("🔐"));

    let hits = E2eeVaultBridge::search_workspace_local(&vault, origin, ws_id, "Alpha-99", &km);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].view_id, view_id);
    assert!(hits[0].snippet.contains("Alpha-99"));

    // Unlocked: export_workspace_decrypted returns decrypted view titles & Markdown body.
    let (exp_views, exp_docs) =
      E2eeVaultBridge::export_workspace_decrypted(&vault, origin, ws_id, &km).unwrap();
    assert_eq!(exp_views.len(), 1);
    assert_eq!(exp_views[0].name, "顶级商业计划书");
    assert!(
      exp_docs
        .get(&doc_id)
        .is_some_and(|md| md.contains("Alpha-99"))
    );

    // Locked: doc load & decrypted export refuse with WorkspaceLocked, views show placeholder!
    km.lock_workspace(origin, ws_id, true);
    assert!(matches!(
      E2eeVaultBridge::load_doc_decrypted(&vault, origin, ws_id, doc_id, &km),
      Err(E2eeClientError::WorkspaceLocked)
    ));
    assert!(matches!(
      E2eeVaultBridge::export_workspace_decrypted(&vault, origin, ws_id, &km),
      Err(E2eeClientError::WorkspaceLocked)
    ));
    let locked_views = E2eeVaultBridge::load_views_decrypted(&vault, origin, ws_id, &km);
    assert_eq!(locked_views[0].name, "🔒 加密页面");
    assert!(
      E2eeVaultBridge::search_workspace_local(&vault, origin, ws_id, "Alpha-99", &km).is_empty()
    );
  }

  #[derive(Default)]
  struct SharedPersistence(Mutex<Vec<StoredKeyEntry>>);

  impl KeyPersistence for SharedPersistence {
    fn load_all(&self) -> Vec<StoredKeyEntry> {
      self.0.lock().unwrap().clone()
    }
    fn save_entry(&self, entry: &StoredKeyEntry) -> Result<(), String> {
      self.remove_entry(&entry.origin, entry.workspace_id)?;
      self.0.lock().unwrap().push(entry.clone());
      Ok(())
    }
    fn remove_entry(&self, origin: &str, workspace_id: Uuid) -> Result<(), String> {
      let mut all = self.0.lock().unwrap();
      all.retain(|e| !(e.origin == origin && e.workspace_id == workspace_id));
      Ok(())
    }
    fn remove_origin(&self, origin: &str) -> Result<(), String> {
      self.0.lock().unwrap().retain(|e| e.origin != origin);
      Ok(())
    }
  }

  #[test]
  fn pages_cached_before_a_rotation_open_after_it_and_after_a_restart() {
    let store = Arc::new(SharedPersistence::default());
    let km = E2eeKeyManager::with_persistence(store.clone());
    let vault = VaultStore::in_memory();
    let (origin, ws, doc) = ("https://mica.test::u1", Uuid::new_v4(), Uuid::new_v4());
    km.install_key(origin, ws, 1, WorkspaceMasterKey::generate(), true)
      .unwrap();
    let page = "---\nstatus: todo\n---\n# Before";
    E2eeVaultBridge::save_markdown_ciphertext(&vault, origin, ws, doc, page, &km).unwrap();
    km.install_key(origin, ws, 2, WorkspaceMasterKey::generate(), true)
      .unwrap();

    let restarted = E2eeKeyManager::with_persistence(store);
    for km in [&km, &restarted] {
      assert_eq!(km.get_key(origin, ws).unwrap().0, 2);
      let md = E2eeVaultBridge::load_doc_markdown_decrypted(&vault, origin, ws, doc, km);
      assert_eq!(md.as_deref(), Some(page));
    }

    // Signing out clears memory; signing back in restores what was remembered.
    restarted.lock_origin(origin, false);
    assert!(!restarted.is_unlocked(origin, ws));
    restarted.reload_persisted_origin("https://other.test::u1");
    assert!(!restarted.is_unlocked(origin, ws));
    restarted.reload_persisted_origin(origin);
    assert_eq!(restarted.epoch_keys(origin, ws).len(), 2);
  }

  #[test]
  fn keys_saved_by_earlier_versions_still_load() {
    let entry: StoredKeyEntry = serde_json::from_value(serde_json::json!({
      "origin": "o", "workspace_id": Uuid::nil(), "key_epoch": 3,
      "wmk_b64": STANDARD.encode([7u8; 32]),
    }))
    .unwrap();
    assert_eq!(UnlockedEntry::from_stored(&entry).unwrap().key_epoch, 3);
  }

  #[test]
  fn one_unreadable_old_wrap_does_not_keep_the_workspace_locked() {
    let (ws, user) = (Uuid::new_v4(), Uuid::new_v4());
    let (current, replaced) = (
      MemberIdentityKeypair::generate(),
      MemberIdentityKeypair::generate(),
    );
    let wmk = WorkspaceMasterKey::generate();
    let record = |epoch: u32, to: &MemberIdentityKeypair| {
      let wrap = wrap_wmk_for_member(ws, user, epoch, &wmk, to.public_bundle()).unwrap();
      E2eeMemberWrapRecord {
        workspace_id: ws,
        user_id: user,
        granter_user_id: user,
        created_at: chrono::Utc::now(),
        key_epoch: epoch as i32,
        ephemeral_pk_x25519_b64: STANDARD.encode(&wrap.ephemeral_pk_x25519),
        ct_kem_b64: STANDARD.encode(&wrap.ct_mlkem768),
        wrapped_wmk_b64: STANDARD.encode(&wrap.wrapped_wmk),
      }
    };
    let mut wraps = E2eeMyWrapsResponse {
      workspace_id: ws,
      current_epoch: 2,
      kcv_b64: STANDARD.encode(wmk.kcv(ws)),
      wraps: vec![record(1, &replaced), record(2, &current)],
    };
    let km = E2eeKeyManager::in_memory();
    assert_eq!(
      km.unlock_with_member_wraps("o", user, &current, &wraps, false)
        .unwrap(),
      2
    );
    // The current epoch is the one that must work.
    wraps.wraps = vec![record(1, &current), record(2, &replaced)];
    let km = E2eeKeyManager::in_memory();
    assert!(
      km.unlock_with_member_wraps("o", user, &current, &wraps, false)
        .is_err()
    );
  }

  #[test]
  fn encrypted_file_roundtrip_and_tamper_detection() {
    let ws = Uuid::new_v4();
    let fid = Uuid::new_v4();
    let payload = b"secret-png-binary-payload-1234567890".repeat(2000);
    let (mut mcef, meta) =
      E2eeKeyManager::encrypt_file_for_upload(ws, fid, &payload, "secret.png", "image/png")
        .unwrap();
    let plain = E2eeKeyManager::decrypt_downloaded_file(ws, fid, &mcef, &meta).unwrap();
    assert_eq!(plain, payload);

    // Flip 1 byte -> auth failure!
    let last = mcef.len() - 1;
    mcef[last] ^= 0x01;
    assert!(E2eeKeyManager::decrypt_downloaded_file(ws, fid, &mcef, &meta).is_err());
  }

  #[test]
  fn verify_recovery_code_and_toggle_key_persistence() {
    let tmp = std::env::temp_dir().join(format!("mica-e2ee-persist-{}.json", Uuid::new_v4()));
    let persist = Arc::new(DesktopFileKeyPersistence::new(tmp.clone()));
    let km = E2eeKeyManager::with_persistence(persist.clone());
    assert_eq!(km.persistence_backend_label(), "本地受限文件 (0600)");

    let kdf = RecoveryKdfParams::fast_for_test();
    let (req, code, wmk) =
      E2eeKeyManager::prepare_create_workspace("钥匙串测试", true, &kdf).unwrap();
    let ws_id = req.workspace_id;
    let ki = E2eeWorkspaceKeyInfo {
      workspace_id: ws_id,
      encryption_mode: "e2ee_v1".into(),
      key_epoch: 1,
      kcv_b64: req.kcv_b64,
      recovery_wrap_b64: req.recovery_wrap_b64,
      recovery_kdf: req.recovery_kdf,
      encrypted_name_b64: req.encrypted_name_b64,
      allow_web_unlock: true,
    };

    // Offline recovery verification succeeds for real code, fails for wrong code.
    assert!(E2eeKeyManager::verify_recovery_code(&ki, &code.to_formatted_string()).is_ok());
    assert!(E2eeKeyManager::verify_recovery_code(&ki, "AAAA-BBBB-CCCC-DDDD").is_err());

    // Start memory-only, then enable persistence -> survives fresh manager reload.
    km.install_key("local", ws_id, 1, wmk, false).unwrap();
    assert!(!km.has_persisted_key("local", ws_id));
    km.set_key_persisted("local", ws_id, true).unwrap();
    assert!(km.has_persisted_key("local", ws_id));

    let km_reloaded = E2eeKeyManager::with_persistence(persist.clone());
    assert!(km_reloaded.is_unlocked("local", ws_id));

    // Disable persistence -> still unlocked in memory, gone from persisted store.
    km.set_key_persisted("local", ws_id, false).unwrap();
    assert!(km.is_unlocked("local", ws_id));
    assert!(!km.has_persisted_key("local", ws_id));

    let km_reloaded2 = E2eeKeyManager::with_persistence(persist);
    assert!(!km_reloaded2.is_unlocked("local", ws_id));
    let _ = std::fs::remove_file(tmp);
  }

  #[test]
  fn encrypted_board_version_checkpoint_and_views_ciphertext_replace() {
    let vault = VaultStore::in_memory();
    let km = E2eeKeyManager::in_memory();
    let origin = "https://mica.test::u1";
    let kdf = RecoveryKdfParams::fast_for_test();
    let (req, _code, wmk) =
      E2eeKeyManager::prepare_create_workspace("二期全链路测试", true, &kdf).unwrap();
    let ws_id = req.workspace_id;
    km.install_key(origin, ws_id, 1, wmk, false).unwrap();

    // 1. Encrypted workspace board round-trip (cloud b64 + local SQLite ciphertext).
    let board_json = r#"{"nodes":[{"id":"n1","text":"绝密路线图"}]}"#.as_bytes();
    let (epoch, ct_b64) = km
      .encrypt_workspace_board_b64(origin, ws_id, board_json)
      .unwrap();
    assert_eq!(epoch, 1);
    assert!(!ct_b64.contains("绝密路线图"));
    let plain_board = km
      .decrypt_workspace_board_b64(origin, ws_id, epoch, &ct_b64)
      .unwrap();
    assert_eq!(plain_board, board_json);

    E2eeVaultBridge::save_board_ciphertext(&vault, origin, ws_id, board_json, &km).unwrap();
    let cached_board = E2eeVaultBridge::load_board_decrypted(&vault, origin, ws_id, &km)
      .unwrap()
      .unwrap();
    assert_eq!(cached_board, board_json);

    // 2. Encrypted version checkpoint round-trip (label + Yrs state + file refs).
    let doc_id = Uuid::new_v4();
    let img_fid = Uuid::new_v4();
    let blocks = vec![
      mica_core::Block {
        id: "root".into(),
        kind: "page".into(),
        text: String::new(),
        data: serde_json::json!({}),
        children: vec!["p1".into(), "img1".into()],
      },
      mica_core::Block {
        id: "p1".into(),
        kind: "paragraph".into(),
        text: "绝密版本正文 V2".into(),
        data: serde_json::json!({}),
        children: vec![],
      },
      mica_core::Block {
        id: "img1".into(),
        kind: "image".into(),
        text: String::new(),
        data: serde_json::json!({ "file_id": img_fid.to_string() }),
        children: vec![],
      },
    ];
    let doc = MicaDoc::from_blocks("root", &blocks);
    let ver_req = km
      .prepare_create_e2ee_version(origin, ws_id, doc_id, &doc, Some("发布前里程碑"))
      .unwrap();
    assert!(ver_req.is_named);
    assert_eq!(ver_req.referenced_file_ids, vec![img_fid]);
    assert!(!ver_req.ciphertext_b64.contains("绝密版本正文"));

    let entry = mica_api_types::e2ee::E2eeVersionEntry {
      id: ver_req.version_id,
      document_id: doc_id,
      key_epoch: ver_req.key_epoch,
      is_named: ver_req.is_named,
      encrypted_label_b64: ver_req.encrypted_label_b64,
      ciphertext_b64: ver_req.ciphertext_b64,
      created_at: Utc::now(),
    };
    let (dec_label, dec_md) = km.decrypt_e2ee_version(origin, ws_id, &entry).unwrap();
    assert_eq!(dec_label.as_deref(), Some("发布前里程碑"));
    assert!(dec_md.contains("绝密版本正文 V2"));

    // 3. replace_workspace_views_ciphertext scrubs plaintext columns in store.db.
    let vid = Uuid::new_v4();
    let enc_meta = km
      .encrypt_view_meta(origin, ws_id, vid, "私密文件夹", Some("🛡️".into()))
      .unwrap();
    let v = View {
      id: vid,
      workspace_id: ws_id,
      parent_view_id: None,
      object_id: vid,
      object_type: "folder".into(),
      name: "私密文件夹".into(),
      icon: Some("🛡️".into()),
      position: "0000000010".into(),
      is_deleted: false,
      created_by: Uuid::nil(),
      created_at: Utc::now(),
      updated_at: Utc::now(),
      state_bytes: None,
      encrypted_meta: Some(enc_meta),
    };
    E2eeVaultBridge::replace_workspace_views_ciphertext(&vault, origin, ws_id, &[v]).unwrap();
    let raw = vault.list_workspace_views(origin, ws_id);
    assert_eq!(raw.len(), 1);
    assert_eq!(raw[0].name, "");
    assert_eq!(raw[0].icon, None);
    let decrypted = E2eeVaultBridge::load_views_decrypted(&vault, origin, ws_id, &km);
    assert_eq!(decrypted[0].name, "私密文件夹");
    assert_eq!(decrypted[0].icon.as_deref(), Some("🛡️"));
  }

  #[test]
  fn phase3_multi_member_wraps_and_epoch_rotation_preserve_historical_decryption() {
    use chrono::Utc;
    use mica_api_types::e2ee::{E2eeMemberWrapRecord, E2eeMyWrapsResponse};

    let origin = "https://mica.example";
    let ws_id = Uuid::new_v4();
    let owner_id = Uuid::new_v4();
    let bob_id = Uuid::new_v4();
    let charlie_id = Uuid::new_v4();

    let owner_km = E2eeKeyManager::in_memory();
    let bob_km = E2eeKeyManager::in_memory();
    let bob_kp = MemberIdentityKeypair::generate();

    // Epoch 1: Owner creates workspace and grants Bob a wrap.
    let wmk1 = WorkspaceMasterKey::generate();
    owner_km.install_key(origin, ws_id, 1, wmk1, false).unwrap();
    let vid1 = Uuid::new_v4();
    let enc_meta_ep1 = owner_km
      .encrypt_view_meta(origin, ws_id, vid1, "Epoch1 机密页", None)
      .unwrap();

    let bob_grant1 = owner_km
      .prepare_member_wrap_request(origin, ws_id, bob_id, bob_kp.public_bundle())
      .unwrap();

    // Owner revokes Charlie & rotates workspace to Epoch 2 for Bob only.
    let (rot_req, _new_code, new_wmk2, new_epoch) = owner_km
      .prepare_rotate_epoch_request(
        origin,
        ws_id,
        "加密团队库",
        Some(charlie_id),
        &[(bob_id, bob_kp.public_bundle().clone())],
        RecoveryKdfParams::fast_for_test(),
      )
      .unwrap();
    assert_eq!(new_epoch, 2);
    assert_eq!(rot_req.expected_current_epoch, 1);
    assert_eq!(rot_req.revoke_user_id, Some(charlie_id));
    owner_km
      .install_key(origin, ws_id, new_epoch, new_wmk2, false)
      .unwrap();

    let vid2 = Uuid::new_v4();
    let enc_meta_ep2 = owner_km
      .encrypt_view_meta(origin, ws_id, vid2, "Epoch2 机密页", None)
      .unwrap();

    // Bob fetches his wraps across epoch 1 + epoch 2 and unlocks both!
    let bob_w2 = &rot_req.member_wraps[0];
    let my_wraps = E2eeMyWrapsResponse {
      workspace_id: ws_id,
      current_epoch: 2,
      kcv_b64: rot_req.new_kcv_b64.clone(),
      wraps: vec![
        E2eeMemberWrapRecord {
          workspace_id: ws_id,
          user_id: bob_id,
          key_epoch: 1,
          granter_user_id: owner_id,
          ephemeral_pk_x25519_b64: bob_grant1.ephemeral_pk_x25519_b64,
          ct_kem_b64: bob_grant1.ct_kem_b64,
          wrapped_wmk_b64: bob_grant1.wrapped_wmk_b64,
          created_at: Utc::now(),
        },
        E2eeMemberWrapRecord {
          workspace_id: ws_id,
          user_id: bob_id,
          key_epoch: 2,
          granter_user_id: owner_id,
          ephemeral_pk_x25519_b64: bob_w2.ephemeral_pk_x25519_b64.clone(),
          ct_kem_b64: bob_w2.ct_kem_b64.clone(),
          wrapped_wmk_b64: bob_w2.wrapped_wmk_b64.clone(),
          created_at: Utc::now(),
        },
      ],
    };
    let latest = bob_km
      .unlock_with_member_wraps(origin, bob_id, &bob_kp, &my_wraps, false)
      .unwrap();
    assert_eq!(latest, 2);

    // Bob can decrypt BOTH historical Epoch 1 and new Epoch 2 view metadata!
    let m1 = bob_km
      .decrypt_view_meta(origin, ws_id, vid1, &enc_meta_ep1)
      .unwrap();
    let m2 = bob_km
      .decrypt_view_meta(origin, ws_id, vid2, &enc_meta_ep2)
      .unwrap();
    assert_eq!(m1.name, "Epoch1 机密页");
    assert_eq!(m2.name, "Epoch2 机密页");
  }

  #[test]
  fn ensure_member_identity_caches_and_reloads_sealed_identity_cleanly() {
    let origin = format!("https://identity-test-{}.mica.local", Uuid::new_v4());
    let uid = Uuid::new_v4();

    // 1. In-memory manager generates & caches deterministically within a session.
    let mem_km = E2eeKeyManager::in_memory();
    let (kp1, req1) = mem_km.ensure_member_identity(&origin, uid).unwrap();
    let (kp2, req2) = mem_km.ensure_member_identity(&origin, uid).unwrap();
    assert_eq!(kp1.public_bundle(), kp2.public_bundle());
    assert_eq!(req1, req2);

    // 2. File/keychain-backed manager seals identity private key under OS-keychain seal key
    //    and reloads the exact same hybrid public bundle after a simulated restart!
    #[cfg(not(target_arch = "wasm32"))]
    {
      let tmp = std::env::temp_dir().join(format!("mica-id-store-{}.json", Uuid::new_v4()));
      let p1 = Arc::new(DesktopFileKeyPersistence::new(tmp.clone()));
      let km_a = E2eeKeyManager::with_persistence(p1);
      let (id_a, req_a) = km_a.ensure_member_identity(&origin, uid).unwrap();

      let p2 = Arc::new(DesktopFileKeyPersistence::new(tmp.clone()));
      let km_b = E2eeKeyManager::with_persistence(p2);
      // Synthetic `identity-seal:` entry must NOT be misread as an unlocked workspace key!
      assert!(!km_b.is_unlocked(&origin, uid));
      let (id_b, req_b) = km_b.ensure_member_identity(&origin, uid).unwrap();
      assert_eq!(id_a.public_bundle(), id_b.public_bundle());
      assert_eq!(req_a, req_b);

      // Cleanup temp files
      let _ = std::fs::remove_file(&tmp);
      if let Some(sealed) = E2eeKeyManager::sealed_identity_path(&origin, uid) {
        let _ = std::fs::remove_file(sealed);
      }
    }
  }
}
