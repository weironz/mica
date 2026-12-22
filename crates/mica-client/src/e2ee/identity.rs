//! The account's long-term member identity on this device: generating, keeping,
//! backing up and restoring it, and deciding what to do about the one already
//! registered on the server.
//!
//! Workspace keys are sealed to the registered identity, so there must be one per
//! account, not one per sign-in. A device that lacks the private key of an
//! identity kept elsewhere asks for it (pairing, or the account backup code)
//! instead of registering a replacement.

use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use mica_api_types::e2ee::{E2eeUserIdentityResponse, RegisterE2eeIdentityRequest};
use mica_crypto::{
  CryptoError, MemberIdentityKeypair, MemberPublicKeyBundle, RecoveryCode, RecoveryKdfParams,
  member_key_id, open_identity_backup, seal_identity_backup,
};
#[cfg(not(target_arch = "wasm32"))]
use mica_crypto::{
  MemberIdentitySecretBytes, WorkspaceMasterKey,
  envelope::{aad_member_wrap, decrypt_envelope, encrypt_envelope},
};
use uuid::Uuid;

use super::{E2eeClientError, E2eeKeyManager};
#[cfg(not(target_arch = "wasm32"))]
use super::{IDENTITY_SEAL_ORIGIN_PREFIX, StoredKeyEntry, write_private_file};

/// What signing in has to do about the account's identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdentityPlan {
  /// The registered identity is the one on this device.
  Ready,
  /// Register (or mark durable) the identity on this device.
  Register(RegisterE2eeIdentityRequest),
  /// The registered identity is kept on another device or in a backup.
  NeedsLink,
}

/// Decode the public half of a registered identity.
pub(super) fn decode_public_bundle(
  pk_x25519_b64: &str,
  pk_mlkem_b64: &str,
) -> Result<MemberPublicKeyBundle, E2eeClientError> {
  Ok(MemberPublicKeyBundle {
    pk_x25519: STANDARD
      .decode(pk_x25519_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("pk_x25519_b64"))?,
    pk_mlkem768: STANDARD
      .decode(pk_mlkem_b64.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("pk_mlkem_b64"))?,
  })
}

fn register_request(
  identity: &MemberIdentityKeypair,
  durable: bool,
) -> RegisterE2eeIdentityRequest {
  let public = identity.public_bundle();
  RegisterE2eeIdentityRequest {
    pk_x25519_b64: STANDARD.encode(&public.pk_x25519),
    pk_mlkem_b64: STANDARD.encode(&public.pk_mlkem768),
    encrypted_sk_b64: None,
    kdf_params: None,
    durable,
    replace_key_id_b64: None,
  }
}

impl E2eeKeyManager {
  /// Decide how to bring this device and the server's `registered` identity
  /// together. Generates an identity only when the account has none worth keeping.
  pub fn plan_identity_sync(
    &self,
    origin: &str,
    user_id: Uuid,
    registered: Option<&E2eeUserIdentityResponse>,
  ) -> Result<IdentityPlan, E2eeClientError> {
    if let Some(registered) = registered {
      let public = decode_public_bundle(&registered.pk_x25519_b64, &registered.pk_mlkem_b64)?;
      let local = self.get_member_identity(origin, user_id);
      if let Some(local) = local.filter(|local| *local.public_bundle() == public) {
        if !registered.durable && self.has_persisted_member_identity(origin, user_id) {
          return Ok(IdentityPlan::Register(register_request(&local, true)));
        }
        return Ok(IdentityPlan::Ready);
      }
      if registered.durable {
        return Ok(IdentityPlan::NeedsLink);
      }
    }
    let identity = self.ensure_member_identity(origin, user_id);
    let durable = self.has_persisted_member_identity(origin, user_id);
    Ok(IdentityPlan::Register(register_request(&identity, durable)))
  }

  /// The identity on this device, generated (and sealed on Desktop) if absent.
  pub fn ensure_member_identity(&self, origin: &str, user_id: Uuid) -> Arc<MemberIdentityKeypair> {
    self
      .get_member_identity(origin, user_id)
      .unwrap_or_else(|| {
        self.install_member_identity(origin, user_id, MemberIdentityKeypair::generate())
      })
  }

  /// Retrieve the cached or OS-keychain-sealed member identity keypair for
  /// `(origin, user_id)` if this device has it.
  pub fn get_member_identity(
    &self,
    origin: &str,
    user_id: Uuid,
  ) -> Option<Arc<MemberIdentityKeypair>> {
    let key = (origin.to_string(), user_id);
    let mut cache = self.identities.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(identity) = cache.get(&key) {
      return Some(identity.clone());
    }
    let identity = Arc::new(self.load_persisted_member_identity(origin, user_id)?);
    cache.insert(key, identity.clone());
    Some(identity)
  }

  /// Adopt an identity received from another device or a backup. A failure to
  /// store it leaves it usable for this session, and it is not reported durable.
  pub fn install_member_identity(
    &self,
    origin: &str,
    user_id: Uuid,
    identity: MemberIdentityKeypair,
  ) -> Arc<MemberIdentityKeypair> {
    let _ = self.persist_member_identity(origin, user_id, &identity);
    let identity = Arc::new(identity);
    self
      .identities
      .lock()
      .unwrap_or_else(|e| e.into_inner())
      .insert((origin.to_string(), user_id), identity.clone());
    identity
  }

  /// Whether the identity in use can be read back after a restart.
  fn has_persisted_member_identity(&self, origin: &str, user_id: Uuid) -> bool {
    let Some(stored) = self.load_persisted_member_identity(origin, user_id) else {
      return false;
    };
    self
      .get_member_identity(origin, user_id)
      .is_some_and(|current| current.public_bundle() == stored.public_bundle())
  }

  /// Seal the identity on this device with a fresh account backup code (shown
  /// ONCE), ready for `PUT /api/e2ee/identity`.
  pub fn prepare_identity_backup(
    &self,
    origin: &str,
    user_id: Uuid,
    kdf: &RecoveryKdfParams,
  ) -> Result<(RegisterE2eeIdentityRequest, RecoveryCode), E2eeClientError> {
    let identity = self
      .get_member_identity(origin, user_id)
      .ok_or(E2eeClientError::IdentityMissing)?;
    let code = RecoveryCode::generate();
    let sealed = seal_identity_backup(user_id, &identity, &code, kdf)?;
    let mut req = register_request(&identity, true);
    req.encrypted_sk_b64 = Some(STANDARD.encode(sealed));
    req.kdf_params =
      Some(serde_json::to_value(kdf).map_err(|e| E2eeClientError::InvalidJson(e.to_string()))?);
    Ok((req, code))
  }

  /// Bring the account identity back from its server-side backup.
  pub fn restore_identity_from_backup(
    &self,
    origin: &str,
    user_id: Uuid,
    registered: &E2eeUserIdentityResponse,
    code_input: &str,
  ) -> Result<Arc<MemberIdentityKeypair>, E2eeClientError> {
    let code = RecoveryCode::parse(code_input)?;
    let (Some(sealed), Some(kdf)) = (&registered.encrypted_sk_b64, &registered.kdf_params) else {
      return Err(E2eeClientError::IdentityMissing);
    };
    let sealed = STANDARD
      .decode(sealed.trim())
      .map_err(|_| E2eeClientError::InvalidBase64("encrypted_sk_b64"))?;
    let kdf: RecoveryKdfParams = serde_json::from_value(kdf.clone())
      .map_err(|e| E2eeClientError::InvalidJson(e.to_string()))?;
    let public = decode_public_bundle(&registered.pk_x25519_b64, &registered.pk_mlkem_b64)?;
    let identity = open_identity_backup(user_id, &public, &sealed, &code, &kdf)?;
    Ok(self.install_member_identity(origin, user_id, identity))
  }

  /// Adopt an identity handed over by a paired device, but only if it is the one
  /// registered for the account.
  pub fn install_paired_identity(
    &self,
    origin: &str,
    user_id: Uuid,
    registered: &E2eeUserIdentityResponse,
    identity: MemberIdentityKeypair,
  ) -> Result<(), E2eeClientError> {
    let public = decode_public_bundle(&registered.pk_x25519_b64, &registered.pk_mlkem_b64)?;
    if *identity.public_bundle() != public {
      return Err(CryptoError::KeyCheckFailed.into());
    }
    self.install_member_identity(origin, user_id, identity);
    Ok(())
  }

  /// A new identity to replace a registered one whose private key is lost, with
  /// the request that does so. Install it once the server has accepted.
  pub fn prepare_identity_reset(
    registered: &E2eeUserIdentityResponse,
  ) -> Result<(MemberIdentityKeypair, RegisterE2eeIdentityRequest), E2eeClientError> {
    let public = decode_public_bundle(&registered.pk_x25519_b64, &registered.pk_mlkem_b64)?;
    let identity = MemberIdentityKeypair::generate();
    let mut req = register_request(&identity, false);
    req.replace_key_id_b64 = Some(STANDARD.encode(member_key_id(&public)));
    Ok((identity, req))
  }

  #[cfg(not(target_arch = "wasm32"))]
  pub(super) fn sealed_identity_path(origin: &str, user_id: Uuid) -> Option<std::path::PathBuf> {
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
      previous_wmks_b64: Default::default(),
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
}
