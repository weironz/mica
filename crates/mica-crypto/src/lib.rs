//! Pure-Rust cross-platform E2EE cryptography core for Mica (`e2ee_v1`).
//!
//! Shared identically across Desktop (Windows/macOS/Linux), Web (`wasm32`),
//! Android, iOS, CLI, and MCP — zero C/OpenSSL dependencies.
//!
//! Key guarantees:
//! - Authenticated encryption via `XChaCha20-Poly1305` (192-bit CSPRNG nonces).
//! - Mandatory structured AAD binding every ciphertext to its exact domain,
//!   workspace, entity ID, key epoch, and ordering metadata.
//! - Domain-separated HKDF-SHA256 subkeys per document / metadata / board.
//! - Argon2id recovery code wrapping (Option A) enabling future recovery-code
//!   rotation without re-encrypting workspace documents.
//! - Hybrid post-quantum device pairing (`X25519 + ML-KEM-768`) with a 6-digit
//!   human-verifiable SAS code that both devices commit to before it is known.
//! - A key chain across epochs, so unlocking the current key also opens content
//!   written before the last rotation.
//! - Chunked streaming AEAD for encrypted blobs (`MCEF`) with per-chunk index
//!   and `is_final` AAD binding preventing reordering or truncation.

pub mod envelope;
pub mod epoch_link;
pub mod file_stream;
pub mod identity_backup;
pub mod keys;
pub mod member_keys;
pub mod member_trust;
pub mod pairing;
pub mod recovery;

pub use envelope::{
  ENVELOPE_MAGIC, ENVELOPE_VERSION, MIN_ENVELOPE_BYTES, is_valid_envelope_header,
  peek_envelope_epoch,
};
pub use epoch_link::{EPOCH_LINK_LEN, open_epoch_link, seal_epoch_link};
pub use file_stream::{
  DEFAULT_FILE_CHUNK_SIZE, FILE_MAGIC, FILE_VERSION, FileDek, decrypt_file_bytes,
  encrypt_file_bytes,
};
pub use identity_backup::{open_identity_backup, seal_identity_backup};
pub use keys::{DerivedKey, EncryptedViewMeta, KCV_LEN, WorkspaceMasterKey};
pub use member_keys::{
  EpochRotationBundle, MemberIdentityKeypair, MemberIdentitySecretBytes, MemberKeyWrap,
  MemberPublicKeyBundle, prepare_epoch_rotation, wrap_wmk_for_member,
};
pub use member_trust::{
  MEMBER_KEY_ID_LEN, member_approval_tag, member_key_id, member_safety_code,
  verify_member_approval_tag,
};
pub use pairing::{
  MLKEM768_CT_LEN, MLKEM768_PK_LEN, PAIRING_NONCE_LEN, PairedKeys, PairingApprovalPayload,
  PairingApprover, PairingChallenge, PairingOffer, PairingPublicBundle, PairingSession,
  X25519_PK_LEN,
};
pub use recovery::{
  RecoveryCode, RecoveryKdfParams, unwrap_wmk_with_recovery, wrap_wmk_with_recovery,
};

use thiserror::Error;

/// Unified cryptography error type for `mica-crypto`.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum CryptoError {
  #[error("invalid ciphertext envelope format: {0}")]
  InvalidFormat(&'static str),
  #[error("unsupported protocol version: {0}")]
  UnsupportedVersion(u8),
  #[error("key epoch mismatch: expected {expected}, found {found}")]
  KeyEpochMismatch { expected: u32, found: u32 },
  #[error("authentication failed (wrong key, tampered ciphertext, or AAD mismatch)")]
  AuthenticationFailed,
  #[error("key check value mismatch (wrong workspace key or recovery code)")]
  KeyCheckFailed,
  #[error("invalid recovery code format or checksum")]
  InvalidRecoveryCode,
  #[error("invalid KDF parameters: {0}")]
  InvalidKdfParams(String),
  #[error("invalid key material length: expected {expected}, got {actual}")]
  InvalidKeyLength { expected: usize, actual: usize },
  #[error("invalid UTF-8 or JSON payload after decryption")]
  InvalidPayload,
  #[error("invalid chunk size: {0}")]
  InvalidChunkSize(u32),
  #[error("hybrid KEM pairing error: {0}")]
  PairingFailed(&'static str),
}
