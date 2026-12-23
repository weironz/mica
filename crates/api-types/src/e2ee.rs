//! Shared wire DTOs for optional end-to-end encrypted workspaces (`e2ee_v1`).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Encryption mode identifier for optional E2EE workspaces.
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
  /// Keys of earlier epochs, each sealed under the next one.
  #[serde(default)]
  pub epoch_links: Vec<E2eeEpochLink>,
}

/// The workspace key of `key_epoch - 1`, sealed under the key of `key_epoch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eeEpochLink {
  pub key_epoch: i32,
  pub link_b64: String,
}

/// Request to store links that are missing on the server
/// (`POST .../e2ee/epoch-links`), sent by a device that still holds both keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreE2eeEpochLinksRequest {
  pub links: Vec<E2eeEpochLink>,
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

/// Step 1 of pairing: a locked device publishes its one-time `X25519 +
/// ML-KEM-768` public keys and a commitment to a nonce it reveals in step 3
/// (5-minute TTL). See `mica_crypto::pairing` for why the order matters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartPairingRequest {
  pub workspace_id: Uuid,
  pub new_pk_x25519_b64: String,
  pub new_pk_mlkem_b64: String,
  /// Absent from clients that predate the commitment; the server refuses those.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub commitment_b64: Option<String>,
  /// The device can keep the account identity and asks to receive it.
  #[serde(default)]
  pub wants_identity: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartPairingResponse {
  pub pairing_id: Uuid,
  pub workspace_id: Uuid,
  pub expires_at: DateTime<Utc>,
}

/// Step 2 of pairing: the trusted device's one-time public key and nonce.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChallengePairingRequest {
  pub old_pk_x25519_b64: String,
  pub old_nonce_b64: String,
}

/// Step 3 of pairing: the locked device reveals the nonce it committed to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevealPairingRequest {
  pub new_nonce_b64: String,
}

/// State of one pairing as both devices see it. Fields fill in as the exchange
/// advances; `status` turns `approved` only after the user confirmed the code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingRecord {
  pub pairing_id: Uuid,
  pub workspace_id: Uuid,
  pub status: String,
  pub new_pk_x25519_b64: String,
  pub new_pk_mlkem_b64: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub commitment_b64: Option<String>,
  #[serde(default)]
  pub wants_identity: bool,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub old_pk_x25519_b64: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub old_nonce_b64: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub new_nonce_b64: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub ct_kem_b64: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub wrapped_wmk_b64: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub wrapped_identity_b64: Option<String>,
  pub created_at: DateTime<Utc>,
  pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingListResponse {
  pub pairings: Vec<PairingRecord>,
}

/// Step 4 of pairing: keys uploaded by the trusted device after the user
/// confirmed that both devices show the same code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovePairingRequest {
  pub ct_kem_b64: String,
  pub wrapped_wmk_b64: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub wrapped_identity_b64: Option<String>,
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

/// Request payload to append a single encrypted CRDT update over REST
/// (used for background document writes such as database view property edits).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eePushUpdateRequest {
  pub key_epoch: i32,
  pub client_op_id: Uuid,
  pub ciphertext_b64: String,
  /// Files the page references with this update applied. Clients before 0.15.21
  /// send nothing, and blob GC then spares the workspace.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub added_file_ids: Option<Vec<Uuid>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eePushUpdateResponse {
  pub rid: i64,
  pub accepted: bool,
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

// ── Phase 3 Multi-Member E2EE Collaboration & Epoch Rotation DTOs ────────────

/// Request to register or update the authenticated user's long-term hybrid
/// `X25519 + ML-KEM-768` public identity bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisterE2eeIdentityRequest {
  pub pk_x25519_b64: String,
  pub pk_mlkem_b64: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub encrypted_sk_b64: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub kdf_params: Option<serde_json::Value>,
  /// The private key is stored somewhere that outlives this session. Once an
  /// identity is durable, only an explicit reset replaces it.
  #[serde(default)]
  pub durable: bool,
  /// Explicit reset: fingerprint of the registered key being replaced.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub replace_key_id_b64: Option<String>,
}

/// Public hybrid identity key bundle returned for a user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eeUserIdentityResponse {
  pub user_id: Uuid,
  pub pk_x25519_b64: String,
  pub pk_mlkem_b64: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub encrypted_sk_b64: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub kdf_params: Option<serde_json::Value>,
  #[serde(default)]
  pub durable: bool,
  pub updated_at: DateTime<Utc>,
}

/// Single member key wrap uploaded by the workspace owner/admin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eeMemberWrapPayload {
  pub user_id: Uuid,
  pub ephemeral_pk_x25519_b64: String,
  pub ct_kem_b64: String,
  pub wrapped_wmk_b64: String,
  /// Fingerprint of the public key this wrap is sealed to.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub recipient_key_id_b64: Option<String>,
  /// Proof, keyed by the workspace key, that a trusted device approved it.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub approval_tag_b64: Option<String>,
}

/// Request to grant a single member's wrapped WMK for the current `key_epoch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantE2eeMemberWrapRequest {
  pub key_epoch: i32,
  pub ephemeral_pk_x25519_b64: String,
  pub ct_kem_b64: String,
  pub wrapped_wmk_b64: String,
  /// Fingerprint of the public key this wrap is sealed to.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub recipient_key_id_b64: Option<String>,
  /// Proof, keyed by the workspace key, that a trusted device approved it.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub approval_tag_b64: Option<String>,
}

/// Stored per-member key wrap returned to the member (`GET .../e2ee/my-wraps`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eeMemberWrapRecord {
  pub workspace_id: Uuid,
  pub user_id: Uuid,
  pub key_epoch: i32,
  pub granter_user_id: Uuid,
  pub ephemeral_pk_x25519_b64: String,
  pub ct_kem_b64: String,
  pub wrapped_wmk_b64: String,
  /// Fingerprint of the public key this wrap is sealed to.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub recipient_key_id_b64: Option<String>,
  /// Proof, keyed by the workspace key, that a trusted device approved it.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub approval_tag_b64: Option<String>,
  pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eeMyWrapsResponse {
  pub workspace_id: Uuid,
  pub current_epoch: i32,
  pub kcv_b64: String,
  pub wraps: Vec<E2eeMemberWrapRecord>,
  /// Keys of earlier epochs, each sealed under the next one.
  #[serde(default)]
  pub epoch_links: Vec<E2eeEpochLink>,
}

/// Workspace member row enriched with E2EE public key & current-epoch wrap status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eeMemberKeyStatus {
  pub user_id: Uuid,
  pub email: String,
  pub display_name: String,
  pub role: String,
  pub has_identity_key: bool,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub pk_x25519_b64: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub pk_mlkem_b64: Option<String>,
  /// The current key is sealed to the public key above. False when the member
  /// has since registered a different key and needs the key again.
  pub has_current_epoch_wrap: bool,
  pub wrapped_epoch: Option<i32>,
  /// Fingerprint and approval proof stored with the current epoch's wrap.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub recipient_key_id_b64: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub approval_tag_b64: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eeMemberListResponse {
  pub workspace_id: Uuid,
  pub key_epoch: i32,
  pub rotation_required: bool,
  pub members: Vec<E2eeMemberKeyStatus>,
}

/// Atomic workspace `key_epoch + 1` rotation request (optionally revoking a
/// member in the exact same DB transaction).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RotateE2eeEpochRequest {
  /// Expected current workspace `key_epoch` (CAS guard against concurrent rotation).
  pub expected_current_epoch: i32,
  /// Optional collaborator to remove atomically as part of this key rotation.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub revoke_user_id: Option<Uuid>,
  pub new_kcv_b64: String,
  pub new_encrypted_name_b64: String,
  pub new_recovery_wrap_b64: String,
  pub new_recovery_kdf: serde_json::Value,
  /// The outgoing key sealed under the new one. Absent from clients that would
  /// make earlier content unreadable on new devices; the server refuses those.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub epoch_link_b64: Option<String>,
  /// Fresh `key_epoch + 1` key wraps for remaining members who hold identity keys.
  #[serde(default)]
  pub member_wraps: Vec<E2eeMemberWrapPayload>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RotateE2eeEpochResponse {
  pub workspace_id: Uuid,
  pub new_epoch: i32,
  pub revoked_user_id: Option<Uuid>,
  pub wrapped_members: usize,
  pub rotation_required: bool,
}
