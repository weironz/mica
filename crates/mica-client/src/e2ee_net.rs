//! Cloud HTTP client methods for `e2ee_v1` encrypted workspaces, hybrid device
//! pairing, E2EE compaction/versions/boards, and encrypted file uploads.

use mica_api_types::{
  View, Workspace,
  e2ee::{
    ApprovePairingRequest, ChallengePairingRequest, CreateE2eeVersionRequest,
    CreateE2eeWorkspaceRequest, E2eeCompactRequest, E2eeCompactResponse, E2eeMemberListResponse,
    E2eeMemberWrapRecord, E2eeMyWrapsResponse, E2eePushUpdateRequest, E2eePushUpdateResponse,
    E2eeUserIdentityResponse, E2eeVersionEntry, E2eeVersionListResponse, E2eeWorkspaceKeyInfo,
    GrantE2eeMemberWrapRequest, PairingListResponse, PairingRecord, RegisterE2eeIdentityRequest,
    RevealPairingRequest, RotateE2eeEpochRequest, RotateE2eeEpochResponse, StartPairingRequest,
    StartPairingResponse, StoreE2eeEpochLinksRequest, UpdateE2eeWorkspaceRequest,
  },
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::net::{
  CloudConnector, UploadedFile, parse_uploaded_file_value, put_presigned_bytes, sha256_hex,
};

const E2EE_API_TIMEOUT_SECS: u64 = 20;

impl CloudConnector {
  /// `POST /api/workspaces/e2ee`
  pub async fn create_e2ee_workspace(
    &self,
    req: &CreateE2eeWorkspaceRequest,
  ) -> Result<Workspace, String> {
    let body = serde_json::to_value(req).map_err(|e| e.to_string())?;
    let raw = self
      .authed_post_json("/api/workspaces/e2ee", &body, E2EE_API_TIMEOUT_SECS)
      .await?;
    let val: Value =
      serde_json::from_str(&raw).map_err(|e| format!("invalid create_e2ee_workspace json: {e}"))?;
    let ws_val = val
      .get("workspace")
      .cloned()
      .ok_or_else(|| "missing workspace field".to_string())?;
    serde_json::from_value(ws_val).map_err(|e| format!("invalid workspace dto: {e}"))
  }

  /// `GET /api/workspaces/{ws}/e2ee/key-info`
  pub async fn get_e2ee_key_info(
    &self,
    workspace_id: Uuid,
  ) -> Result<E2eeWorkspaceKeyInfo, String> {
    let raw = self
      .authed_get(
        &format!("/api/workspaces/{workspace_id}/e2ee/key-info"),
        E2EE_API_TIMEOUT_SECS,
      )
      .await?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid e2ee key-info json: {e}"))
  }

  /// `PATCH /api/workspaces/{ws}/e2ee`
  pub async fn update_e2ee_workspace(
    &self,
    workspace_id: Uuid,
    req: &UpdateE2eeWorkspaceRequest,
  ) -> Result<Workspace, String> {
    let body = serde_json::to_value(req).map_err(|e| e.to_string())?;
    let raw = self
      .authed_patch_json(
        &format!("/api/workspaces/{workspace_id}/e2ee"),
        &body,
        E2EE_API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value =
      serde_json::from_str(&raw).map_err(|e| format!("invalid update_e2ee_workspace json: {e}"))?;
    let ws_val = val
      .get("workspace")
      .cloned()
      .ok_or_else(|| "missing workspace field".to_string())?;
    serde_json::from_value(ws_val).map_err(|e| format!("invalid workspace dto: {e}"))
  }

  /// `POST /api/workspaces/{ws}/documents` (E2EE variant with pre-chosen `view_id` + `encrypted_meta`).
  pub async fn create_e2ee_document(
    &self,
    workspace_id: Uuid,
    view_id: Uuid,
    parent_view_id: Option<Uuid>,
    encrypted_meta_b64: &str,
  ) -> Result<View, String> {
    let raw = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/documents"),
        &json!({
          "name": "",
          "view_id": view_id,
          "parent_view_id": parent_view_id,
          "encrypted_meta": encrypted_meta_b64,
        }),
        E2EE_API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value =
      serde_json::from_str(&raw).map_err(|e| format!("invalid create_e2ee_document json: {e}"))?;
    let view_val = val
      .get("view")
      .cloned()
      .ok_or_else(|| "missing view field".to_string())?;
    serde_json::from_value(view_val).map_err(|e| format!("invalid view dto: {e}"))
  }

  /// `POST /api/workspaces/{ws}/folders` (E2EE variant).
  pub async fn create_e2ee_folder(
    &self,
    workspace_id: Uuid,
    view_id: Uuid,
    parent_view_id: Option<Uuid>,
    encrypted_meta_b64: &str,
  ) -> Result<View, String> {
    let raw = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/folders"),
        &json!({
          "name": "",
          "view_id": view_id,
          "parent_view_id": parent_view_id,
          "encrypted_meta": encrypted_meta_b64,
        }),
        E2EE_API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value =
      serde_json::from_str(&raw).map_err(|e| format!("invalid create_e2ee_folder json: {e}"))?;
    let view_val = val
      .get("view")
      .cloned()
      .ok_or_else(|| "missing view field".to_string())?;
    serde_json::from_value(view_val).map_err(|e| format!("invalid view dto: {e}"))
  }

  /// `PATCH /api/workspaces/{ws}/views/{view_id}` (E2EE rename/icon update).
  pub async fn update_e2ee_view(
    &self,
    workspace_id: Uuid,
    view_id: Uuid,
    encrypted_meta_b64: &str,
  ) -> Result<View, String> {
    let raw = self
      .authed_patch_json(
        &format!("/api/workspaces/{workspace_id}/views/{view_id}"),
        &json!({
          "name": "",
          "encrypted_meta": encrypted_meta_b64,
        }),
        E2EE_API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value =
      serde_json::from_str(&raw).map_err(|e| format!("invalid update_e2ee_view json: {e}"))?;
    let view_val = val
      .get("view")
      .cloned()
      .ok_or_else(|| "missing view field".to_string())?;
    serde_json::from_value(view_val).map_err(|e| format!("invalid view dto: {e}"))
  }

  /// `POST /api/workspaces/{ws}/documents/{doc}/e2ee/updates`
  pub async fn push_e2ee_document_update(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
    req: &E2eePushUpdateRequest,
  ) -> Result<E2eePushUpdateResponse, String> {
    let body = serde_json::to_value(req).map_err(|e| e.to_string())?;
    let raw = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/documents/{document_id}/e2ee/updates"),
        &body,
        30,
      )
      .await?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid push_e2ee_update response: {e}"))
  }

  /// `POST /api/workspaces/{ws}/documents/{doc}/e2ee/compact`
  pub async fn compact_e2ee_document(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
    req: &E2eeCompactRequest,
  ) -> Result<E2eeCompactResponse, String> {
    let body = serde_json::to_value(req).map_err(|e| e.to_string())?;
    let raw = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/documents/{document_id}/e2ee/compact"),
        &body,
        30,
      )
      .await?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid compact response: {e}"))
  }

  /// `GET /api/workspaces/{ws}/documents/{doc}/e2ee/versions`
  pub async fn list_e2ee_versions(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
  ) -> Result<Vec<E2eeVersionEntry>, String> {
    let raw = self
      .authed_get(
        &format!("/api/workspaces/{workspace_id}/documents/{document_id}/e2ee/versions"),
        E2EE_API_TIMEOUT_SECS,
      )
      .await?;
    let resp: E2eeVersionListResponse =
      serde_json::from_str(&raw).map_err(|e| format!("invalid e2ee versions json: {e}"))?;
    Ok(resp.versions)
  }

  /// `POST /api/workspaces/{ws}/documents/{doc}/e2ee/versions`
  pub async fn create_e2ee_version(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
    req: &CreateE2eeVersionRequest,
  ) -> Result<E2eeVersionEntry, String> {
    let body = serde_json::to_value(req).map_err(|e| e.to_string())?;
    let raw = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/documents/{document_id}/e2ee/versions"),
        &body,
        30,
      )
      .await?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid e2ee version response: {e}"))
  }

  /// `GET /api/workspaces/{ws}/e2ee/board`
  pub async fn get_e2ee_board(&self, workspace_id: Uuid) -> Result<Option<(i32, String)>, String> {
    let raw = self
      .authed_get(
        &format!("/api/workspaces/{workspace_id}/e2ee/board"),
        E2EE_API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value =
      serde_json::from_str(&raw).map_err(|e| format!("invalid e2ee board json: {e}"))?;
    let Some(board) = val.get("board").and_then(Value::as_object) else {
      return Ok(None);
    };
    let epoch = board.get("key_epoch").and_then(Value::as_i64).unwrap_or(1) as i32;
    let ct = board
      .get("ciphertext_b64")
      .and_then(Value::as_str)
      .unwrap_or("")
      .to_string();
    Ok(Some((epoch, ct)))
  }

  /// `PUT /api/workspaces/{ws}/e2ee/board`
  pub async fn put_e2ee_board(
    &self,
    workspace_id: Uuid,
    key_epoch: i32,
    ciphertext_b64: &str,
  ) -> Result<(), String> {
    let _ = self
      .authed_put_json(
        &format!("/api/workspaces/{workspace_id}/e2ee/board"),
        &json!({
          "key_epoch": key_epoch,
          "ciphertext_b64": ciphertext_b64,
        }),
        30,
      )
      .await?;
    Ok(())
  }

  /// `POST /api/e2ee/pairings`
  pub async fn start_e2ee_pairing(
    &self,
    req: &StartPairingRequest,
  ) -> Result<StartPairingResponse, String> {
    let body = serde_json::to_value(req).map_err(|e| e.to_string())?;
    let raw = self
      .authed_post_json("/api/e2ee/pairings", &body, E2EE_API_TIMEOUT_SECS)
      .await?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid start pairing response: {e}"))
  }

  /// `GET /api/e2ee/pairings`
  pub async fn list_e2ee_pairings(&self) -> Result<Vec<PairingRecord>, String> {
    let raw = self
      .authed_get("/api/e2ee/pairings", E2EE_API_TIMEOUT_SECS)
      .await?;
    let resp: PairingListResponse =
      serde_json::from_str(&raw).map_err(|e| format!("invalid pairings json: {e}"))?;
    Ok(resp.pairings)
  }

  /// `GET /api/e2ee/pairings/{pairing_id}`
  pub async fn get_e2ee_pairing(&self, pairing_id: Uuid) -> Result<PairingRecord, String> {
    let raw = self
      .authed_get(
        &format!("/api/e2ee/pairings/{pairing_id}"),
        E2EE_API_TIMEOUT_SECS,
      )
      .await?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid pairing record json: {e}"))
  }

  /// `POST /api/e2ee/pairings/{pairing_id}/challenge`
  pub async fn challenge_e2ee_pairing(
    &self,
    pairing_id: Uuid,
    req: &ChallengePairingRequest,
  ) -> Result<PairingRecord, String> {
    let body = serde_json::to_value(req).map_err(|e| e.to_string())?;
    self.post_pairing_step(pairing_id, "challenge", &body).await
  }

  /// `POST /api/e2ee/pairings/{pairing_id}/reveal`
  pub async fn reveal_e2ee_pairing(
    &self,
    pairing_id: Uuid,
    req: &RevealPairingRequest,
  ) -> Result<PairingRecord, String> {
    let body = serde_json::to_value(req).map_err(|e| e.to_string())?;
    self.post_pairing_step(pairing_id, "reveal", &body).await
  }

  async fn post_pairing_step(
    &self,
    pairing_id: Uuid,
    step: &str,
    body: &Value,
  ) -> Result<PairingRecord, String> {
    let raw = self
      .authed_post_json(
        &format!("/api/e2ee/pairings/{pairing_id}/{step}"),
        body,
        E2EE_API_TIMEOUT_SECS,
      )
      .await?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid {step} pairing json: {e}"))
  }

  /// `POST /api/e2ee/pairings/{pairing_id}/approve`
  pub async fn approve_e2ee_pairing(
    &self,
    pairing_id: Uuid,
    req: &ApprovePairingRequest,
  ) -> Result<PairingRecord, String> {
    let body = serde_json::to_value(req).map_err(|e| e.to_string())?;
    self.post_pairing_step(pairing_id, "approve", &body).await
  }

  /// `DELETE /api/e2ee/pairings/{pairing_id}`
  pub async fn consume_e2ee_pairing(&self, pairing_id: Uuid) -> Result<(), String> {
    let _ = self
      .authed_delete(
        &format!("/api/e2ee/pairings/{pairing_id}"),
        E2EE_API_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  /// Upload an already-encrypted `MCEF` blob to an `e2ee_v1` workspace using
  /// the client-chosen `file_id` already bound into the `MCEF` header AAD.
  pub async fn upload_encrypted_blob(
    &self,
    workspace_id: Uuid,
    file_id: Uuid,
    mcef_bytes: &[u8],
    chunk_size: u32,
  ) -> Result<UploadedFile, String> {
    if mcef_bytes.is_empty() {
      return Err("encrypted blob bytes are empty".to_string());
    }
    let hash = sha256_hex(mcef_bytes);
    let presign_raw = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/files/presign"),
        &json!({
          "file_name": "blob.mcef",
          "mime_type": "application/octet-stream",
          "byte_size": mcef_bytes.len() as i64,
          "content_hash": hash,
          "is_encrypted": true,
          "chunk_size": chunk_size as i32,
        }),
        E2EE_API_TIMEOUT_SECS,
      )
      .await?;
    let presign_val: Value =
      serde_json::from_str(&presign_raw).map_err(|e| format!("invalid presign response: {e}"))?;

    if let Some(existing) = presign_val.get("existing").filter(|v| v.is_object()) {
      return parse_uploaded_file_value(existing, "blob.mcef");
    }

    let object_key = presign_val
      .get("object_key")
      .and_then(Value::as_str)
      .ok_or_else(|| "presign response missing object_key".to_string())?;
    let upload = presign_val
      .get("upload")
      .and_then(Value::as_object)
      .ok_or_else(|| "presign response missing upload details".to_string())?;
    let upload_url = upload
      .get("upload_url")
      .and_then(Value::as_str)
      .ok_or_else(|| "presign response missing upload_url".to_string())?;
    let content_type = upload
      .get("content_type")
      .and_then(Value::as_str)
      .unwrap_or("application/octet-stream");
    let if_none_match = upload
      .get("if_none_match")
      .and_then(Value::as_str)
      .unwrap_or("*");
    let checksum_sha256 = upload
      .get("checksum_sha256")
      .and_then(Value::as_str)
      .unwrap_or("");

    let mut headers = vec![
      ("Content-Type", content_type),
      ("If-None-Match", if_none_match),
    ];
    if !checksum_sha256.is_empty() {
      headers.push(("x-amz-checksum-sha256", checksum_sha256));
    }
    let status = put_presigned_bytes(upload_url, &headers, mcef_bytes, 60).await?;
    if !(200..300).contains(&status) && status != 412 {
      return Err(format!("encrypted blob upload failed (HTTP {status})"));
    }

    let complete_raw = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/files/complete"),
        &json!({
          "object_key": object_key,
          "file_name": "blob.mcef",
          "mime_type": "application/octet-stream",
          "byte_size": mcef_bytes.len() as i64,
          "is_encrypted": true,
          "chunk_size": chunk_size as i32,
          "file_id": file_id,
        }),
        E2EE_API_TIMEOUT_SECS,
      )
      .await?;
    let complete_val: Value =
      serde_json::from_str(&complete_raw).map_err(|e| format!("invalid complete response: {e}"))?;
    parse_uploaded_file_value(&complete_val, "blob.mcef")
  }

  /// `GET /api/workspaces/{ws}/files/{file_id}/encrypted-blob`
  ///
  /// Downloads raw `MCEF` ciphertext bytes via the authenticated same-origin
  /// endpoint so Desktop and Web can decrypt attachments strictly in memory.
  pub async fn download_encrypted_blob(
    &self,
    workspace_id: Uuid,
    file_id: Uuid,
  ) -> Result<Vec<u8>, String> {
    self
      .authed_get_bytes(
        &format!("/api/workspaces/{workspace_id}/files/{file_id}/encrypted-blob"),
        30,
      )
      .await
  }

  // ── Phase 3 Multi-Member Collaboration & Epoch Rotation ──────────────────

  /// `PUT /api/e2ee/identity`
  pub async fn register_e2ee_identity(
    &self,
    req: &RegisterE2eeIdentityRequest,
  ) -> Result<E2eeUserIdentityResponse, String> {
    let body = serde_json::to_value(req).map_err(|e| e.to_string())?;
    let raw = self
      .authed_put_json("/api/e2ee/identity", &body, E2EE_API_TIMEOUT_SECS)
      .await?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid register_e2ee_identity json: {e}"))
  }

  /// `GET /api/e2ee/users/{user_id}/identity`
  pub async fn get_user_e2ee_identity(
    &self,
    user_id: Uuid,
  ) -> Result<E2eeUserIdentityResponse, String> {
    let raw = self
      .authed_get(
        &format!("/api/e2ee/users/{user_id}/identity"),
        E2EE_API_TIMEOUT_SECS,
      )
      .await?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid user_e2ee_identity json: {e}"))
  }

  /// `GET /api/workspaces/{ws}/e2ee/members`
  pub async fn list_e2ee_members(
    &self,
    workspace_id: Uuid,
  ) -> Result<E2eeMemberListResponse, String> {
    let raw = self
      .authed_get(
        &format!("/api/workspaces/{workspace_id}/e2ee/members"),
        E2EE_API_TIMEOUT_SECS,
      )
      .await?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid list_e2ee_members json: {e}"))
  }

  /// `POST /api/workspaces/{ws}/e2ee/members/{member_user_id}/wrap`
  pub async fn grant_e2ee_member_wrap(
    &self,
    workspace_id: Uuid,
    member_user_id: Uuid,
    req: &GrantE2eeMemberWrapRequest,
  ) -> Result<E2eeMemberWrapRecord, String> {
    let body = serde_json::to_value(req).map_err(|e| e.to_string())?;
    let raw = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/e2ee/members/{member_user_id}/wrap"),
        &body,
        E2EE_API_TIMEOUT_SECS,
      )
      .await?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid grant_e2ee_member_wrap json: {e}"))
  }

  /// `GET /api/workspaces/{ws}/e2ee/my-wraps`
  pub async fn get_my_e2ee_wraps(&self, workspace_id: Uuid) -> Result<E2eeMyWrapsResponse, String> {
    let raw = self
      .authed_get(
        &format!("/api/workspaces/{workspace_id}/e2ee/my-wraps"),
        E2EE_API_TIMEOUT_SECS,
      )
      .await?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid get_my_e2ee_wraps json: {e}"))
  }

  /// `POST /api/workspaces/{ws}/e2ee/epoch-links`
  pub async fn store_e2ee_epoch_links(
    &self,
    workspace_id: Uuid,
    req: &StoreE2eeEpochLinksRequest,
  ) -> Result<(), String> {
    let body = serde_json::to_value(req).map_err(|e| e.to_string())?;
    self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/e2ee/epoch-links"),
        &body,
        E2EE_API_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  /// `POST /api/workspaces/{ws}/e2ee/rotate-epoch`
  pub async fn rotate_e2ee_epoch(
    &self,
    workspace_id: Uuid,
    req: &RotateE2eeEpochRequest,
  ) -> Result<RotateE2eeEpochResponse, String> {
    let body = serde_json::to_value(req).map_err(|e| e.to_string())?;
    let raw = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/e2ee/rotate-epoch"),
        &body,
        E2EE_API_TIMEOUT_SECS,
      )
      .await?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid rotate_e2ee_epoch json: {e}"))
  }
}
