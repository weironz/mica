//! Device pairing on both ends: wire records in, wire requests out. The protocol
//! itself, and why its steps come in this order, is in `mica_crypto::pairing`.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use mica_api_types::e2ee::{
  ApprovePairingRequest, ChallengePairingRequest, E2eeWorkspaceKeyInfo, PairingRecord,
  RevealPairingRequest, StartPairingRequest,
};
use mica_crypto::{
  MemberIdentityKeypair, PAIRING_NONCE_LEN, PairingApprovalPayload, PairingApprover,
  PairingChallenge, PairingOffer, PairingPublicBundle, PairingSession,
};
use uuid::Uuid;

use super::{E2eeClientError, E2eeKeyManager};

fn decode(raw: &str, field: &'static str) -> Result<Vec<u8>, E2eeClientError> {
  STANDARD
    .decode(raw.trim())
    .map_err(|_| E2eeClientError::InvalidBase64(field))
}

fn decode_32(raw: &str, field: &'static str) -> Result<[u8; PAIRING_NONCE_LEN], E2eeClientError> {
  decode(raw, field)?
    .try_into()
    .map_err(|_| E2eeClientError::InvalidBase64(field))
}

impl E2eeKeyManager {
  /// New device, step 1: generate one-time keys and commit to a nonce.
  /// `wants_identity` asks for the account identity too; only a device that can
  /// store it should.
  pub fn start_pairing(
    workspace_id: Uuid,
    wants_identity: bool,
  ) -> (PairingSession, StartPairingRequest) {
    let (session, offer) = PairingSession::start(workspace_id, wants_identity);
    let req = StartPairingRequest {
      workspace_id,
      new_pk_x25519_b64: STANDARD.encode(&offer.public.pk_x25519),
      new_pk_mlkem_b64: STANDARD.encode(&offer.public.pk_mlkem768),
      commitment_b64: Some(STANDARD.encode(offer.commitment)),
      wants_identity,
    };
    (session, req)
  }

  /// New device, step 3: once the trusted device has answered, return the nonce
  /// to reveal and the code to show. `None` while still waiting.
  pub fn accept_pairing_challenge(
    session: &mut PairingSession,
    record: &PairingRecord,
  ) -> Result<Option<(RevealPairingRequest, String)>, E2eeClientError> {
    let (Some(pk), Some(nonce)) = (&record.old_pk_x25519_b64, &record.old_nonce_b64) else {
      return Ok(None);
    };
    let challenge = PairingChallenge {
      pk_x25519: decode_32(pk, "old_pk_x25519_b64")?,
      nonce: decode_32(nonce, "old_nonce_b64")?,
    };
    let (new_nonce, code) = session.accept_challenge(&challenge)?;
    let reveal = RevealPairingRequest {
      new_nonce_b64: STANDARD.encode(new_nonce),
    };
    Ok(Some((reveal, code)))
  }

  /// Trusted device, step 2: answer the request the user chose to check.
  pub fn challenge_pairing(
    record: &PairingRecord,
  ) -> Result<(PairingApprover, ChallengePairingRequest), E2eeClientError> {
    let commitment = record
      .commitment_b64
      .as_deref()
      .ok_or(E2eeClientError::PairingIncomplete)?;
    let offer = PairingOffer {
      public: PairingPublicBundle {
        pk_x25519: decode(&record.new_pk_x25519_b64, "new_pk_x25519_b64")?,
        pk_mlkem768: decode(&record.new_pk_mlkem_b64, "new_pk_mlkem_b64")?,
      },
      wants_identity: record.wants_identity,
      commitment: decode_32(commitment, "commitment_b64")?,
    };
    let (approver, challenge) = PairingApprover::challenge(record.workspace_id, offer)?;
    let req = ChallengePairingRequest {
      old_pk_x25519_b64: STANDARD.encode(challenge.pk_x25519),
      old_nonce_b64: STANDARD.encode(challenge.nonce),
    };
    Ok((approver, req))
  }

  /// Trusted device: check the revealed nonce and return the code to compare.
  /// `None` while the new device has not revealed it yet.
  pub fn verify_pairing_reveal(
    approver: &mut PairingApprover,
    record: &PairingRecord,
  ) -> Result<Option<String>, E2eeClientError> {
    let Some(nonce) = &record.new_nonce_b64 else {
      return Ok(None);
    };
    Ok(Some(
      approver.verify_reveal(&decode(nonce, "new_nonce_b64")?)?,
    ))
  }

  /// Trusted device, step 4: the user confirmed the code; seal the keys.
  pub fn approve_pairing(
    &self,
    origin: &str,
    my_user_id: Option<Uuid>,
    approver: &PairingApprover,
    record: &PairingRecord,
  ) -> Result<ApprovePairingRequest, E2eeClientError> {
    let (epoch, wmk) = self
      .get_key(origin, record.workspace_id)
      .ok_or(E2eeClientError::WorkspaceLocked)?;
    let identity = my_user_id
      .filter(|_| approver.wants_identity())
      .and_then(|uid| self.get_member_identity(origin, uid));
    let approval = approver.approve(record.pairing_id, epoch, &wmk, identity.as_deref())?;
    Ok(ApprovePairingRequest {
      ct_kem_b64: STANDARD.encode(&approval.ct_mlkem768),
      wrapped_wmk_b64: STANDARD.encode(&approval.wrapped_wmk),
      wrapped_identity_b64: approval.wrapped_identity.map(|b| STANDARD.encode(b)),
    })
  }

  /// New device: open the approval, install the workspace's keys, and return its
  /// name plus the account identity if one was handed over.
  pub fn finish_pairing(
    &self,
    origin: &str,
    session: PairingSession,
    record: &PairingRecord,
    key_info: &E2eeWorkspaceKeyInfo,
    persist: bool,
  ) -> Result<(String, Option<MemberIdentityKeypair>), E2eeClientError> {
    let (Some(ct), Some(wrapped)) = (&record.ct_kem_b64, &record.wrapped_wmk_b64) else {
      return Err(E2eeClientError::PairingIncomplete);
    };
    let approval = PairingApprovalPayload {
      ct_mlkem768: decode(ct, "ct_kem_b64")?,
      wrapped_wmk: decode(wrapped, "wrapped_wmk_b64")?,
      wrapped_identity: record
        .wrapped_identity_b64
        .as_deref()
        .map(|raw| decode(raw, "wrapped_identity_b64"))
        .transpose()?,
    };
    let kcv = decode(&key_info.kcv_b64, "kcv_b64")?;
    let epoch = key_info.key_epoch.max(1) as u32;
    let keys = session.finish(record.pairing_id, epoch, &kcv, &approval)?;

    let ws_id = key_info.workspace_id;
    let name = keys.wmk.decrypt_workspace_name(
      ws_id,
      epoch,
      &decode(&key_info.encrypted_name_b64, "encrypted_name_b64")?,
    )?;
    self.install_key(origin, ws_id, epoch, keys.wmk, persist)?;
    self.absorb_epoch_links(origin, ws_id, &key_info.epoch_links, persist)?;
    Ok((name, keys.identity))
  }
}
