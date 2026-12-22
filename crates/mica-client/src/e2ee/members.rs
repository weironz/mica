//! Workspace keys shared between members: unlocking with wraps addressed to this
//! account, granting them to others, and choosing who receives the next key when
//! the workspace is rotated.

use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use mica_api_types::e2ee::{
  E2eeEpochLink, E2eeMemberKeyStatus, E2eeMemberWrapPayload, E2eeMemberWrapRecord,
  E2eeMyWrapsResponse, E2eeWorkspaceKeyInfo, GrantE2eeMemberWrapRequest, RotateE2eeEpochRequest,
};
use mica_crypto::{
  MEMBER_KEY_ID_LEN, MemberIdentityKeypair, MemberKeyWrap, MemberPublicKeyBundle, RecoveryCode,
  RecoveryKdfParams, WorkspaceMasterKey, member_approval_tag, member_key_id, member_safety_code,
  prepare_epoch_rotation, verify_member_approval_tag, wrap_wmk_for_member,
};
use uuid::Uuid;

use super::identity::decode_public_bundle;
use super::{E2eeClientError, E2eeKeyManager};

/// Who receives the next key when a workspace is rotated.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RotationRecipients {
  /// Members whose registered key a trusted device has already approved.
  pub approved: Vec<(Uuid, MemberPublicKeyBundle)>,
  /// Members who have access but whose registered key is not the approved one,
  /// or was never approved. A person has to compare safety codes first.
  pub needs_review: Vec<E2eeMemberKeyStatus>,
}

/// Whether a stored wrap is sealed to `key_id` and carries a valid approval.
fn is_approved(
  wmk: &WorkspaceMasterKey,
  workspace_id: Uuid,
  key_epoch: u32,
  user_id: Uuid,
  key_id: &[u8; MEMBER_KEY_ID_LEN],
  (recipient_key_id_b64, approval_tag_b64): (Option<&str>, Option<&str>),
) -> bool {
  let decode = |raw: Option<&str>| raw.and_then(|raw| STANDARD.decode(raw.trim()).ok());
  decode(recipient_key_id_b64).as_deref() == Some(key_id.as_slice())
    && decode(approval_tag_b64).is_some_and(|tag| {
      verify_member_approval_tag(wmk, workspace_id, key_epoch, user_id, key_id, &tag)
    })
}

impl E2eeKeyManager {
  /// The public key a member has registered, if any.
  pub fn member_public_key(member: &E2eeMemberKeyStatus) -> Option<MemberPublicKeyBundle> {
    decode_public_bundle(
      member.pk_x25519_b64.as_deref()?,
      member.pk_mlkem_b64.as_deref()?,
    )
    .ok()
  }

  /// Unlock a workspace with the wraps addressed to this account
  /// (`GET .../e2ee/my-wraps`) and the key chain that comes with them.
  ///
  /// Also useful on a workspace that is already open: it picks up a newer key or
  /// earlier ones this device lacks. Succeeds when the current key is held.
  pub fn unlock_with_member_wraps(
    &self,
    origin: &str,
    my_user_id: Uuid,
    identity: Option<&MemberIdentityKeypair>,
    my_wraps: &E2eeMyWrapsResponse,
    persist: bool,
  ) -> Result<u32, E2eeClientError> {
    let current_epoch = my_wraps.current_epoch.max(1) as u32;
    let kcv = STANDARD
      .decode(my_wraps.kcv_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("kcv_b64"))?;
    let unwrap = |identity: &MemberIdentityKeypair,
                  rec: &E2eeMemberWrapRecord|
     -> Result<WorkspaceMasterKey, E2eeClientError> {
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

    let mut keys = Vec::new();
    let mut current_error = None;
    for rec in identity.map_or(&[][..], |_| my_wraps.wraps.as_slice()) {
      match identity.map(|identity| unwrap(identity, rec)) {
        Some(Ok(wmk)) => keys.push((rec.key_epoch.max(1) as u32, wmk)),
        // Sealed to an identity this device does not have. For an earlier epoch
        // the key chain usually still leads there.
        Some(Err(err)) if rec.key_epoch == my_wraps.current_epoch => current_error = Some(err),
        _ => {}
      }
    }
    self.install_keys(origin, my_wraps.workspace_id, keys, persist)?;
    self.absorb_epoch_links(
      origin,
      my_wraps.workspace_id,
      &my_wraps.epoch_links,
      persist,
    )?;
    match self.get_key(origin, my_wraps.workspace_id) {
      Some((held, _)) if held >= current_epoch => Ok(held),
      _ => Err(current_error.unwrap_or(E2eeClientError::WorkspaceLocked)),
    }
  }

  /// Wrap the current workspace key for a member whose public key was approved:
  /// by a person comparing safety codes, or because it is this account's own.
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
    let key_id = member_key_id(recipient_pub);
    let tag = member_approval_tag(&wmk, workspace_id, epoch, recipient_user_id, &key_id);
    Ok(GrantE2eeMemberWrapRequest {
      key_epoch: epoch as i32,
      ephemeral_pk_x25519_b64: STANDARD.encode(&wrap.ephemeral_pk_x25519),
      ct_kem_b64: STANDARD.encode(&wrap.ct_mlkem768),
      wrapped_wmk_b64: STANDARD.encode(&wrap.wrapped_wmk),
      recipient_key_id_b64: Some(STANDARD.encode(key_id)),
      approval_tag_b64: Some(STANDARD.encode(tag)),
    })
  }

  /// The wrap this account should store for itself, if the server lacks a valid
  /// one for the current epoch. It lets the account's other devices unlock, and
  /// its approval tag lets the owner rotate without checking the key again.
  pub fn prepare_own_wrap_if_missing(
    &self,
    origin: &str,
    my_user_id: Uuid,
    identity: &MemberIdentityKeypair,
    my_wraps: &E2eeMyWrapsResponse,
  ) -> Result<Option<GrantE2eeMemberWrapRequest>, E2eeClientError> {
    let ws_id = my_wraps.workspace_id;
    let Some((epoch, wmk)) = self.get_key(origin, ws_id) else {
      return Ok(None);
    };
    let kcv = STANDARD
      .decode(my_wraps.kcv_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("kcv_b64"))?;
    if epoch as i32 != my_wraps.current_epoch || wmk.verify_kcv(ws_id, &kcv).is_err() {
      return Ok(None);
    }
    let key_id = member_key_id(identity.public_bundle());
    let stored = my_wraps.wraps.iter().any(|rec| {
      rec.key_epoch == my_wraps.current_epoch
        && is_approved(
          &wmk,
          ws_id,
          epoch,
          my_user_id,
          &key_id,
          (
            rec.recipient_key_id_b64.as_deref(),
            rec.approval_tag_b64.as_deref(),
          ),
        )
    });
    if stored {
      return Ok(None);
    }
    self
      .prepare_member_wrap_request(origin, ws_id, my_user_id, identity.public_bundle())
      .map(Some)
  }

  /// The code a person compares before trusting a member's key. For this account
  /// it is computed from the private key held here, never from what the server
  /// lists, so it is the reference the other side compares against.
  pub fn member_safety_code(
    &self,
    origin: &str,
    my_user_id: Option<Uuid>,
    member: &E2eeMemberKeyStatus,
  ) -> Option<String> {
    if my_user_id == Some(member.user_id) {
      let own = self.get_member_identity(origin, member.user_id)?;
      return Some(member_safety_code(own.public_bundle()));
    }
    Self::member_public_key(member).map(|public| member_safety_code(&public))
  }

  /// Split the members who hold the current key into those who can receive the
  /// next one automatically and those whose key a person has to check first.
  /// Members who were never granted access stay without it.
  pub fn rotation_recipients(
    &self,
    origin: &str,
    workspace_id: Uuid,
    my_user_id: Option<Uuid>,
    members: &[E2eeMemberKeyStatus],
    revoke_user_id: Option<Uuid>,
  ) -> Result<RotationRecipients, E2eeClientError> {
    let (epoch, wmk) = self
      .get_key(origin, workspace_id)
      .ok_or(E2eeClientError::WorkspaceLocked)?;
    let own: Option<Arc<MemberIdentityKeypair>> =
      my_user_id.and_then(|uid| self.get_member_identity(origin, uid));
    let mut out = RotationRecipients::default();
    for member in members {
      if Some(member.user_id) == revoke_user_id {
        continue;
      }
      let Some(public) = Self::member_public_key(member) else {
        continue;
      };
      if Some(member.user_id) == my_user_id {
        // Our own key needs nobody's approval, but the server must list the one
        // we actually hold.
        if own
          .as_ref()
          .is_some_and(|own| *own.public_bundle() == public)
        {
          out.approved.push((member.user_id, public));
        }
        continue;
      }
      if member.wrapped_epoch != Some(epoch as i32) {
        continue;
      }
      let approved = is_approved(
        &wmk,
        workspace_id,
        epoch,
        member.user_id,
        &member_key_id(&public),
        (
          member.recipient_key_id_b64.as_deref(),
          member.approval_tag_b64.as_deref(),
        ),
      );
      if approved {
        out.approved.push((member.user_id, public));
      } else {
        out.needs_review.push(member.clone());
      }
    }
    Ok(out)
  }

  /// The recipients after a person confirmed the safety codes of everyone in
  /// `needs_review`.
  pub fn confirm_reviewed_recipients(
    recipients: RotationRecipients,
  ) -> Vec<(Uuid, MemberPublicKeyBundle)> {
    let mut all = recipients.approved;
    all.extend(
      recipients
        .needs_review
        .iter()
        .filter_map(|m| Some((m.user_id, Self::member_public_key(m)?))),
    );
    all
  }

  /// Prepare an atomic `POST .../e2ee/rotate-epoch` request that bumps
  /// `key_epoch + 1`, optionally revokes `revoke_user_id`, generates a fresh
  /// recovery code & WMK, links the outgoing key to it, and wraps the new WMK for
  /// `recipients`, whose keys the caller has established as approved.
  #[allow(clippy::too_many_arguments)]
  pub fn prepare_rotate_epoch_request(
    &self,
    origin: &str,
    workspace_id: Uuid,
    workspace_name: &str,
    revoke_user_id: Option<Uuid>,
    recipients: &[(Uuid, MemberPublicKeyBundle)],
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
    let (cur_epoch, cur_wmk) = self
      .get_key(origin, workspace_id)
      .ok_or(E2eeClientError::WorkspaceLocked)?;
    let new_epoch = cur_epoch + 1;
    let new_recovery = RecoveryCode::generate();
    let bundle = prepare_epoch_rotation(
      workspace_id,
      new_epoch,
      &cur_wmk,
      workspace_name,
      &new_recovery,
      kdf,
      recipients,
    )?;
    let kdf_val = serde_json::to_value(&bundle.new_recovery_kdf)
      .map_err(|e| E2eeClientError::InvalidJson(e.to_string()))?;
    let member_wraps = bundle
      .member_wraps
      .iter()
      .zip(recipients)
      .map(|((uid, wrap), (_, public))| {
        let key_id = member_key_id(public);
        let tag = member_approval_tag(&bundle.new_wmk, workspace_id, new_epoch, *uid, &key_id);
        E2eeMemberWrapPayload {
          user_id: *uid,
          ephemeral_pk_x25519_b64: STANDARD.encode(&wrap.ephemeral_pk_x25519),
          ct_kem_b64: STANDARD.encode(&wrap.ct_mlkem768),
          wrapped_wmk_b64: STANDARD.encode(&wrap.wrapped_wmk),
          recipient_key_id_b64: Some(STANDARD.encode(key_id)),
          approval_tag_b64: Some(STANDARD.encode(tag)),
        }
      })
      .collect();
    let req = RotateE2eeEpochRequest {
      expected_current_epoch: cur_epoch as i32,
      revoke_user_id,
      new_kcv_b64: STANDARD.encode(bundle.new_kcv),
      new_encrypted_name_b64: STANDARD.encode(&bundle.new_encrypted_name),
      new_recovery_wrap_b64: STANDARD.encode(&bundle.new_recovery_wrap),
      new_recovery_kdf: kdf_val,
      epoch_link_b64: Some(STANDARD.encode(&bundle.epoch_link)),
      member_wraps,
    };
    Ok((req, new_recovery, bundle.new_wmk, new_epoch))
  }

  /// Whether the server's key info shows that exactly this rotation took effect.
  /// Settles what happened when the request's own answer never arrived: the new
  /// key exists only in this device's memory until then.
  pub fn rotation_took_effect(req: &RotateE2eeEpochRequest, info: &E2eeWorkspaceKeyInfo) -> bool {
    info.key_epoch == req.expected_current_epoch + 1 && info.kcv_b64 == req.new_kcv_b64
  }

  /// Key info as it stands once `req` has taken effect.
  pub fn key_info_after_rotation(
    mut info: E2eeWorkspaceKeyInfo,
    req: &RotateE2eeEpochRequest,
  ) -> E2eeWorkspaceKeyInfo {
    info.key_epoch = req.expected_current_epoch + 1;
    info.kcv_b64 = req.new_kcv_b64.clone();
    info.encrypted_name_b64 = req.new_encrypted_name_b64.clone();
    info.recovery_wrap_b64 = req.new_recovery_wrap_b64.clone();
    info.recovery_kdf = req.new_recovery_kdf.clone();
    if let Some(link_b64) = &req.epoch_link_b64 {
      info.epoch_links.retain(|l| l.key_epoch != info.key_epoch);
      info.epoch_links.push(E2eeEpochLink {
        key_epoch: info.key_epoch,
        link_b64: link_b64.clone(),
      });
    }
    info
  }
}
