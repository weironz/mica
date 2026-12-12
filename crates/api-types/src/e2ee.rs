//! Shared wire DTOs for optional end-to-end encrypted workspaces (`e2ee_v1`).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Encryption mode identifier for Phase 1 optional E2EE workspaces.
pub const ENCRYPTION_MODE_NONE: &str = "none";
pub const ENCRYPTION_MODE_E2EE_V1: &str = "e2ee_v1";

/// Request payload to create an `e2ee_v1` workspace.
///
/// The client generates `workspace_id` (UUID v4) upfront so all AADs and
/// `e2ee_kcv` / `encrypted_name` / `e2ee_recovery_wrap` are cryptographically
/// bound to the workspace's permanent ID before the first byte leaves the device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateE2eeWorkspaceRequest {
  pub workspace_id: Uuid,
  /// Base64 `MCE1` envelope encrypting the workspace name.
  pub encrypted_name_b64: String,
  /// Base64 16-byte Key Check Value (`HMAC-SHA256(WMK, ws_id)[..16]`).
  pub kcv_b64: String,
  /// Base64 `MCE1` envelope wrapping `WMK` with the user's Argon2id recovery key.
  pub recovery_wrap_b64: String,
  /// JSON KDF parameters (`alg`, `m_kib`, `t_cost`, `p_cost`, `salt_b64`).
  pub recovery_kdf: serde_json::Value,
  #[serde(default = "default_true")]
  pub allow_web_unlock: bool,
}

fn default_true() -> bool {
  true
}

/// Public (non-secret) E2EE metadata fetched by a locked device to unlock a
/// workspace via recovery code or to verify a paired `WMK`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eeWorkspaceKeyInfo {
  pub workspace_id: Uuid,
  pub encryption_mode: String,
  pub key_epoch: i32,
  pub kcv_b64: String,
  pub recovery_wrap_b64: String,
  pub recovery_kdf: serde_json::Value,
  pub encrypted_name_b64: String,
  pub allow_web_unlock: bool,
}

/// Request to update E2EE workspace settings (e.g. encrypted rename, web unlock
/// toggle, or recovery-code rotation without re-encrypting documents).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateE2eeWorkspaceRequest {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub encrypted_name_b64: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub allow_web_unlock: Option<bool>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub recovery_wrap_b64: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub recovery_kdf: Option<serde_json::Value>,
}

/// Request sent by a locked device to initiate a hybrid `X25519 + ML-KEM-768`
/// pairing session (5-minute TTL).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartPairingRequest {
  pub workspace_id: Uuid,
  pub new_pk_x25519_b64: String,
  pub new_pk_mlkem_b64: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartPairingResponse {
  pub pairing_id: Uuid,
  pub workspace_id: Uuid,
  pub expires_at: DateTime<Utc>,
}

/// Pending pairing entry listed on an already-unlocked trusted device so the
/// user can verify the 6-digit SAS code and click "允许".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingRecord {
  pub pairing_id: Uuid,
  pub workspace_id: Uuid,
  pub status: String,
  pub new_pk_x25519_b64: String,
  pub new_pk_mlkem_b64: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub old_pk_x25519_b64: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub ct_kem_b64: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub wrapped_wmk_b64: Option<String>,
  pub created_at: DateTime<Utc>,
  pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingListResponse {
  pub pairings: Vec<PairingRecord>,
}

/// Approval payload uploaded by a trusted device after verifying the SAS code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovePairingRequest {
  pub old_pk_x25519_b64: String,
  pub ct_kem_b64: String,
  pub wrapped_wmk_b64: String,
}

/// Request payload for client-side E2EE snapshot compaction (REST or WS).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eeCompactRequest {
  pub key_epoch: i32,
  pub expected_snapshot_gen: i64,
  pub compacted_up_to_rid: i64,
  pub ciphertext_b64: String,
  #[serde(default)]
  pub referenced_file_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eeCompactResponse {
  pub status: String,
  pub snapshot_gen: i64,
  pub base_rid: i64,
  pub pruned_rows: i64,
}

/// Request to create an encrypted named/auto version checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateE2eeVersionRequest {
  pub version_id: Uuid,
  pub key_epoch: i32,
  #[serde(default)]
  pub is_named: bool,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub encrypted_label_b64: Option<String>,
  pub ciphertext_b64: String,
  #[serde(default)]
  pub referenced_file_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eeVersionEntry {
  pub id: Uuid,
  pub document_id: Uuid,
  pub key_epoch: i32,
  pub is_named: bool,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub encrypted_label_b64: Option<String>,
  pub ciphertext_b64: String,
  pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eeVersionListResponse {
  pub versions: Vec<E2eeVersionEntry>,
}

/// Per-file encryption metadata stored inside an encrypted image/file block's
/// `data.e2ee_file` JSON field (never sent to the server in plaintext).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eeFileBlockMeta {
  pub ver: u8,
  pub dek_b64: String,
  pub chunk_size: u32,
  pub mime: String,
  pub name: String,
  pub plain_size: u64,
}
