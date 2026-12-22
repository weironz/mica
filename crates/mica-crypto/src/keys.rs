//! Workspace Master Key (`WMK`), Key Check Value (`KCV`), HKDF-SHA256
//! domain-separated subkey derivation, and typed entity encryption helpers.

use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use uuid::Uuid;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{
  CryptoError,
  envelope::{
    aad_doc_snapshot, aad_doc_update, aad_doc_version, aad_view_meta, aad_workspace_board,
    aad_workspace_name, decrypt_envelope, encrypt_envelope,
  },
};

type HmacSha256 = Hmac<Sha256>;

/// Length of the Key Check Value stored in `workspaces.e2ee_kcv`.
pub const KCV_LEN: usize = 16;

/// Decrypted metadata for a single page-tree `views` row in an E2EE workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedViewMeta {
  pub name: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub icon: Option<String>,
}

/// 256-bit domain-derived symmetric key, zeroized automatically on drop.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct DerivedKey([u8; 32]);

impl DerivedKey {
  pub fn as_bytes(&self) -> &[u8; 32] {
    &self.0
  }
}

/// 256-bit Workspace Master Key (`WMK`) — never leaves trusted client devices
/// in plaintext; zeroized automatically on drop.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct WorkspaceMasterKey([u8; 32]);

impl std::fmt::Debug for WorkspaceMasterKey {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.write_str("WorkspaceMasterKey([REDACTED])")
  }
}

impl WorkspaceMasterKey {
  /// Generate a fresh 256-bit workspace master key from the OS/browser CSPRNG.
  pub fn generate() -> Self {
    let mut raw = [0u8; 32];
    OsRng.fill_bytes(&mut raw);
    Self(raw)
  }

  /// Construct from an exact 32-byte key array.
  pub fn from_bytes(bytes: [u8; 32]) -> Self {
    Self(bytes)
  }

  /// Construct from a slice, validating exact 32-byte length.
  pub fn from_slice(slice: &[u8]) -> Result<Self, CryptoError> {
    if slice.len() != 32 {
      return Err(CryptoError::InvalidKeyLength {
        expected: 32,
        actual: slice.len(),
      });
    }
    let mut raw = [0u8; 32];
    raw.copy_from_slice(slice);
    Ok(Self(raw))
  }

  /// Raw 32-byte representation (use only for wrapping or OS keychain persistence).
  pub fn as_bytes(&self) -> &[u8; 32] {
    &self.0
  }

  /// Compute the 16-byte Key Check Value (`HMAC-SHA256(WMK, "mica-e2ee-v1/kcv" || ws_id)[0..16]`).
  pub fn kcv(&self, ws_id: Uuid) -> [u8; KCV_LEN] {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(&self.0).expect("HMAC accepts 32-byte keys");
    mac.update(b"mica-e2ee-v1/kcv/");
    mac.update(ws_id.as_bytes());
    let tag = mac.finalize().into_bytes();
    let mut out = [0u8; KCV_LEN];
    out.copy_from_slice(&tag[..KCV_LEN]);
    out
  }

  /// Constant-time verification of a stored 16-byte `e2ee_kcv`.
  pub fn verify_kcv(&self, ws_id: Uuid, expected_kcv: &[u8]) -> Result<(), CryptoError> {
    if expected_kcv.len() != KCV_LEN {
      return Err(CryptoError::KeyCheckFailed);
    }
    let actual = self.kcv(ws_id);
    let mut diff = 0u8;
    for (a, b) in actual.iter().zip(expected_kcv.iter()) {
      diff |= a ^ b;
    }
    if diff == 0 {
      Ok(())
    } else {
      Err(CryptoError::KeyCheckFailed)
    }
  }

  fn derive_subkey(&self, info: &[u8]) -> DerivedKey {
    let hk = Hkdf::<Sha256>::new(Some(b"mica-e2ee-v1-hkdf-salt"), &self.0);
    let mut okm = [0u8; 32];
    hk.expand(info, &mut okm)
      .expect("32-byte HKDF-SHA256 expansion always succeeds");
    DerivedKey(okm)
  }

  /// Derive the document-specific symmetric key `K_doc`.
  pub fn derive_doc_key(&self, ws_id: Uuid, doc_id: Uuid, key_epoch: u32) -> DerivedKey {
    let mut info = Vec::with_capacity(64);
    info.extend_from_slice(b"mica-e2ee-v1/doc/");
    info.extend_from_slice(ws_id.as_bytes());
    info.extend_from_slice(doc_id.as_bytes());
    info.extend_from_slice(&key_epoch.to_be_bytes());
    self.derive_subkey(&info)
  }

  /// Derive the workspace metadata key `K_meta` (for `views.encrypted_meta` & `workspaces.encrypted_name`).
  pub fn derive_meta_key(&self, ws_id: Uuid, key_epoch: u32) -> DerivedKey {
    let mut info = Vec::with_capacity(48);
    info.extend_from_slice(b"mica-e2ee-v1/meta/");
    info.extend_from_slice(ws_id.as_bytes());
    info.extend_from_slice(&key_epoch.to_be_bytes());
    self.derive_subkey(&info)
  }

  /// Derive the workspace standalone whiteboard key `K_board`.
  pub fn derive_board_key(&self, ws_id: Uuid, key_epoch: u32) -> DerivedKey {
    let mut info = Vec::with_capacity(48);
    info.extend_from_slice(b"mica-e2ee-v1/board/");
    info.extend_from_slice(ws_id.as_bytes());
    info.extend_from_slice(&key_epoch.to_be_bytes());
    self.derive_subkey(&info)
  }

  /// Derive the key that seals the previous epoch's `WMK` (see [`crate::epoch_link`]).
  pub(crate) fn derive_epoch_link_key(&self, ws_id: Uuid, key_epoch: u32) -> DerivedKey {
    self.derive_epoch_subkey(b"mica-e2ee-v1/prev-key/", ws_id, key_epoch)
  }

  /// Derive the key that authenticates approved member public keys.
  pub(crate) fn derive_member_approval_key(&self, ws_id: Uuid, key_epoch: u32) -> DerivedKey {
    self.derive_epoch_subkey(b"mica-e2ee-v1/member-approval/", ws_id, key_epoch)
  }

  fn derive_epoch_subkey(&self, domain: &[u8], ws_id: Uuid, key_epoch: u32) -> DerivedKey {
    let mut info = Vec::with_capacity(64);
    info.extend_from_slice(domain);
    info.extend_from_slice(ws_id.as_bytes());
    info.extend_from_slice(&key_epoch.to_be_bytes());
    self.derive_subkey(&info)
  }

  // ── Typed Entity Encrypt / Decrypt Facades ──────────────────────────────

  pub fn encrypt_doc_update(
    &self,
    ws_id: Uuid,
    doc_id: Uuid,
    key_epoch: u32,
    client_op_id: Uuid,
    yrs_update: &[u8],
  ) -> Result<Vec<u8>, CryptoError> {
    let k = self.derive_doc_key(ws_id, doc_id, key_epoch);
    let aad = aad_doc_update(ws_id, doc_id, key_epoch, client_op_id);
    encrypt_envelope(k.as_bytes(), key_epoch, yrs_update, &aad)
  }

  pub fn decrypt_doc_update(
    &self,
    ws_id: Uuid,
    doc_id: Uuid,
    key_epoch: u32,
    client_op_id: Uuid,
    envelope: &[u8],
  ) -> Result<Vec<u8>, CryptoError> {
    let k = self.derive_doc_key(ws_id, doc_id, key_epoch);
    let aad = aad_doc_update(ws_id, doc_id, key_epoch, client_op_id);
    decrypt_envelope(k.as_bytes(), key_epoch, envelope, &aad)
  }

  pub fn encrypt_doc_snapshot(
    &self,
    ws_id: Uuid,
    doc_id: Uuid,
    key_epoch: u32,
    base_rid: i64,
    snapshot_gen: i64,
    yrs_state: &[u8],
  ) -> Result<Vec<u8>, CryptoError> {
    let k = self.derive_doc_key(ws_id, doc_id, key_epoch);
    let aad = aad_doc_snapshot(ws_id, doc_id, key_epoch, base_rid, snapshot_gen);
    encrypt_envelope(k.as_bytes(), key_epoch, yrs_state, &aad)
  }

  pub fn decrypt_doc_snapshot(
    &self,
    ws_id: Uuid,
    doc_id: Uuid,
    key_epoch: u32,
    base_rid: i64,
    snapshot_gen: i64,
    envelope: &[u8],
  ) -> Result<Vec<u8>, CryptoError> {
    let k = self.derive_doc_key(ws_id, doc_id, key_epoch);
    let aad = aad_doc_snapshot(ws_id, doc_id, key_epoch, base_rid, snapshot_gen);
    decrypt_envelope(k.as_bytes(), key_epoch, envelope, &aad)
  }

  pub fn encrypt_doc_version(
    &self,
    ws_id: Uuid,
    doc_id: Uuid,
    version_id: Uuid,
    key_epoch: u32,
    yrs_state: &[u8],
  ) -> Result<Vec<u8>, CryptoError> {
    let k = self.derive_doc_key(ws_id, doc_id, key_epoch);
    let aad = aad_doc_version(ws_id, doc_id, version_id, key_epoch);
    encrypt_envelope(k.as_bytes(), key_epoch, yrs_state, &aad)
  }

  pub fn decrypt_doc_version(
    &self,
    ws_id: Uuid,
    doc_id: Uuid,
    version_id: Uuid,
    key_epoch: u32,
    envelope: &[u8],
  ) -> Result<Vec<u8>, CryptoError> {
    let k = self.derive_doc_key(ws_id, doc_id, key_epoch);
    let aad = aad_doc_version(ws_id, doc_id, version_id, key_epoch);
    decrypt_envelope(k.as_bytes(), key_epoch, envelope, &aad)
  }

  pub fn encrypt_view_meta(
    &self,
    ws_id: Uuid,
    view_id: Uuid,
    key_epoch: u32,
    meta: &EncryptedViewMeta,
  ) -> Result<Vec<u8>, CryptoError> {
    let json = serde_json::to_vec(meta).map_err(|_| CryptoError::InvalidPayload)?;
    let k = self.derive_meta_key(ws_id, key_epoch);
    let aad = aad_view_meta(ws_id, view_id, key_epoch);
    encrypt_envelope(k.as_bytes(), key_epoch, &json, &aad)
  }

  pub fn decrypt_view_meta(
    &self,
    ws_id: Uuid,
    view_id: Uuid,
    key_epoch: u32,
    envelope: &[u8],
  ) -> Result<EncryptedViewMeta, CryptoError> {
    let k = self.derive_meta_key(ws_id, key_epoch);
    let aad = aad_view_meta(ws_id, view_id, key_epoch);
    let bytes = decrypt_envelope(k.as_bytes(), key_epoch, envelope, &aad)?;
    serde_json::from_slice(&bytes).map_err(|_| CryptoError::InvalidPayload)
  }

  pub fn encrypt_workspace_name(
    &self,
    ws_id: Uuid,
    key_epoch: u32,
    name: &str,
  ) -> Result<Vec<u8>, CryptoError> {
    let k = self.derive_meta_key(ws_id, key_epoch);
    let aad = aad_workspace_name(ws_id, key_epoch);
    encrypt_envelope(k.as_bytes(), key_epoch, name.as_bytes(), &aad)
  }

  pub fn decrypt_workspace_name(
    &self,
    ws_id: Uuid,
    key_epoch: u32,
    envelope: &[u8],
  ) -> Result<String, CryptoError> {
    let k = self.derive_meta_key(ws_id, key_epoch);
    let aad = aad_workspace_name(ws_id, key_epoch);
    let bytes = decrypt_envelope(k.as_bytes(), key_epoch, envelope, &aad)?;
    String::from_utf8(bytes).map_err(|_| CryptoError::InvalidPayload)
  }

  pub fn encrypt_workspace_board(
    &self,
    ws_id: Uuid,
    key_epoch: u32,
    board_bytes: &[u8],
  ) -> Result<Vec<u8>, CryptoError> {
    let k = self.derive_board_key(ws_id, key_epoch);
    let aad = aad_workspace_board(ws_id, key_epoch);
    encrypt_envelope(k.as_bytes(), key_epoch, board_bytes, &aad)
  }

  pub fn decrypt_workspace_board(
    &self,
    ws_id: Uuid,
    key_epoch: u32,
    envelope: &[u8],
  ) -> Result<Vec<u8>, CryptoError> {
    let k = self.derive_board_key(ws_id, key_epoch);
    let aad = aad_workspace_board(ws_id, key_epoch);
    decrypt_envelope(k.as_bytes(), key_epoch, envelope, &aad)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn domain_separation_prevents_cross_document_and_cross_view_swaps() {
    let wmk = WorkspaceMasterKey::generate();
    let ws = Uuid::new_v4();
    let doc_a = Uuid::new_v4();
    let doc_b = Uuid::new_v4();
    let op = Uuid::new_v4();

    assert_ne!(
      wmk.derive_doc_key(ws, doc_a, 1).as_bytes(),
      wmk.derive_doc_key(ws, doc_b, 1).as_bytes()
    );
    assert_ne!(
      wmk.derive_meta_key(ws, 1).as_bytes(),
      wmk.derive_board_key(ws, 1).as_bytes()
    );

    let kcv = wmk.kcv(ws);
    assert!(wmk.verify_kcv(ws, &kcv).is_ok());
    assert_eq!(
      wmk.verify_kcv(Uuid::new_v4(), &kcv),
      Err(CryptoError::KeyCheckFailed)
    );

    // Encrypt doc A update -> cannot be decrypted as doc B
    let ct = wmk
      .encrypt_doc_update(ws, doc_a, 1, op, b"yrs-bin")
      .unwrap();
    assert_eq!(
      wmk.decrypt_doc_update(ws, doc_a, 1, op, &ct).unwrap(),
      b"yrs-bin"
    );
    assert_eq!(
      wmk.decrypt_doc_update(ws, doc_b, 1, op, &ct),
      Err(CryptoError::AuthenticationFailed)
    );

    // Snapshot rollback to wrong base_rid or snapshot_gen fails
    let snap = wmk
      .encrypt_doc_snapshot(ws, doc_a, 1, 100, 3, b"full-yrs-state")
      .unwrap();
    assert_eq!(
      wmk
        .decrypt_doc_snapshot(ws, doc_a, 1, 100, 3, &snap)
        .unwrap(),
      b"full-yrs-state"
    );
    assert_eq!(
      wmk.decrypt_doc_snapshot(ws, doc_a, 1, 99, 3, &snap),
      Err(CryptoError::AuthenticationFailed)
    );
    assert_eq!(
      wmk.decrypt_doc_snapshot(ws, doc_a, 1, 100, 2, &snap),
      Err(CryptoError::AuthenticationFailed)
    );

    // View metadata round-trip + cross-view swap rejection
    let v1 = Uuid::new_v4();
    let v2 = Uuid::new_v4();
    let meta = EncryptedViewMeta {
      name: "私密日记".into(),
      icon: Some("🔒".into()),
    };
    let enc_meta = wmk.encrypt_view_meta(ws, v1, 1, &meta).unwrap();
    assert_eq!(wmk.decrypt_view_meta(ws, v1, 1, &enc_meta).unwrap(), meta);
    assert_eq!(
      wmk.decrypt_view_meta(ws, v2, 1, &enc_meta),
      Err(CryptoError::AuthenticationFailed)
    );

    // Workspace name & board round-trip
    let enc_name = wmk.encrypt_workspace_name(ws, 1, "核心加密库").unwrap();
    assert_eq!(
      wmk.decrypt_workspace_name(ws, 1, &enc_name).unwrap(),
      "核心加密库"
    );
    let enc_board = wmk
      .encrypt_workspace_board(ws, 1, b"{\"nodes\":[]}")
      .unwrap();
    assert_eq!(
      wmk.decrypt_workspace_board(ws, 1, &enc_board).unwrap(),
      b"{\"nodes\":[]}"
    );
  }
}
