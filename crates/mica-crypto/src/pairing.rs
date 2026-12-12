//! Passwordless hybrid post-quantum device pairing (`X25519 + ML-KEM-768`)
//! with a 6-digit human-verifiable SAS (Short Authentication String) code.
//!
//! Security property:
//! - Even if the untrusted relay server swaps either public key, the 6-digit SAS
//!   code diverges between the two devices and the user aborts pairing.
//! - Shared secret combines both X25519 ECDH and NIST FIPS 203 ML-KEM-768 via
//!   HKDF-SHA256, protecting against harvest-now-decrypt-later quantum attacks.

use hkdf::Hkdf;
use ml_kem::{
  EncodedSizeUser, KemCore, MlKem768, MlKem768Params,
  kem::{Decapsulate, DecapsulationKey, Encapsulate, EncapsulationKey},
};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519StaticSecret};
use zeroize::Zeroizing;

use crate::{
  CryptoError, WorkspaceMasterKey,
  envelope::{aad_pairing_wrap, decrypt_envelope, encrypt_envelope},
};

/// Raw X25519 public key byte length.
pub const X25519_PK_LEN: usize = 32;
/// NIST FIPS 203 ML-KEM-768 encapsulation (public) key byte length.
pub const MLKEM768_PK_LEN: usize = 1184;
/// NIST FIPS 203 ML-KEM-768 ciphertext byte length.
pub const MLKEM768_CT_LEN: usize = 1088;

/// Public hybrid key bundle uploaded by the new (locked) device when starting a pairing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingPublicBundle {
  pub pk_x25519: Vec<u8>,
  pub pk_mlkem768: Vec<u8>,
}

/// Approval ciphertext bundle uploaded by the existing trusted device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingApprovalPayload {
  pub old_pk_x25519: Vec<u8>,
  pub ct_mlkem768: Vec<u8>,
  pub wrapped_wmk: Vec<u8>,
}

/// Ephemeral private pairing session held in memory on the new device until
/// pairing completes or expires.
pub struct PairingSession {
  x25519_secret: X25519StaticSecret,
  mlkem_dk: DecapsulationKey<MlKem768Params>,
  public: PairingPublicBundle,
}

impl PairingSession {
  /// Generate ephemeral X25519 + ML-KEM-768 keypairs for a new pairing session.
  pub fn start() -> (Self, PairingPublicBundle) {
    let mut x_raw = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(x_raw.as_mut());
    let x_sec = X25519StaticSecret::from(*x_raw);
    let x_pub = X25519PublicKey::from(&x_sec);
    let (dk, ek) = MlKem768::generate(&mut OsRng);
    let bundle = PairingPublicBundle {
      pk_x25519: x_pub.as_bytes().to_vec(),
      pk_mlkem768: ek.as_bytes().as_slice().to_vec(),
    };
    let session = Self {
      x25519_secret: x_sec,
      mlkem_dk: dk,
      public: bundle.clone(),
    };
    (session, bundle)
  }

  pub fn public_bundle(&self) -> &PairingPublicBundle {
    &self.public
  }

  /// Complete pairing on the new device using the trusted device's approval
  /// payload, verifying the recovered `WMK` against `workspaces.e2ee_kcv`.
  pub fn finish(
    self,
    pairing_id: Uuid,
    ws_id: Uuid,
    key_epoch: u32,
    expected_kcv: &[u8],
    approval: &PairingApprovalPayload,
  ) -> Result<WorkspaceMasterKey, CryptoError> {
    if approval.old_pk_x25519.len() != X25519_PK_LEN {
      return Err(CryptoError::PairingFailed("invalid old_pk_x25519 length"));
    }
    if approval.ct_mlkem768.len() != MLKEM768_CT_LEN {
      return Err(CryptoError::PairingFailed("invalid ct_mlkem768 length"));
    }

    let mut old_pk_arr = [0u8; X25519_PK_LEN];
    old_pk_arr.copy_from_slice(&approval.old_pk_x25519);
    let old_pk = X25519PublicKey::from(old_pk_arr);
    let ss_x25519 = Zeroizing::new(*self.x25519_secret.diffie_hellman(&old_pk).as_bytes());

    let ct_arr = ml_kem::Ciphertext::<MlKem768>::try_from(approval.ct_mlkem768.as_slice())
      .map_err(|_| CryptoError::PairingFailed("malformed ML-KEM-768 ciphertext"))?;
    let ss_mlkem = self
      .mlkem_dk
      .decapsulate(&ct_arr)
      .map_err(|_| CryptoError::PairingFailed("ML-KEM-768 decapsulation failed"))?;

    let k_pair = derive_pairing_key(
      &ss_x25519,
      ss_mlkem.as_slice(),
      pairing_id,
      ws_id,
      &self.public,
      &old_pk_arr,
    );
    let aad = aad_pairing_wrap(pairing_id, ws_id, key_epoch);
    let wmk_bytes = decrypt_envelope(&k_pair, key_epoch, &approval.wrapped_wmk, &aad)?;
    let wmk = WorkspaceMasterKey::from_slice(&wmk_bytes)?;
    wmk.verify_kcv(ws_id, expected_kcv)?;
    Ok(wmk)
  }
}

/// Compute the 6-digit human-verifiable SAS confirmation code (`"000000".."999999"`)
/// displayed on both the new device and the approving trusted device.
pub fn compute_sas_code(pairing_id: Uuid, bundle: &PairingPublicBundle) -> String {
  let mut hasher = Sha256::new();
  hasher.update(b"mica-e2ee-v1/sas/");
  hasher.update(pairing_id.as_bytes());
  hasher.update((bundle.pk_x25519.len() as u32).to_be_bytes());
  hasher.update(&bundle.pk_x25519);
  hasher.update((bundle.pk_mlkem768.len() as u32).to_be_bytes());
  hasher.update(&bundle.pk_mlkem768);
  let digest = hasher.finalize();
  let val = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % 1_000_000;
  format!("{val:06}")
}

/// Approve a pending pairing on an already-unlocked trusted device, wrapping
/// `wmk` to the new device's hybrid `X25519 + ML-KEM-768` public keys.
pub fn approve_pairing(
  pairing_id: Uuid,
  ws_id: Uuid,
  key_epoch: u32,
  wmk: &WorkspaceMasterKey,
  new_device_pub: &PairingPublicBundle,
) -> Result<PairingApprovalPayload, CryptoError> {
  if new_device_pub.pk_x25519.len() != X25519_PK_LEN {
    return Err(CryptoError::PairingFailed("invalid new pk_x25519 length"));
  }
  if new_device_pub.pk_mlkem768.len() != MLKEM768_PK_LEN {
    return Err(CryptoError::PairingFailed("invalid new pk_mlkem768 length"));
  }

  let mut new_x_arr = [0u8; X25519_PK_LEN];
  new_x_arr.copy_from_slice(&new_device_pub.pk_x25519);
  let new_x_pub = X25519PublicKey::from(new_x_arr);

  let mut old_x_raw = Zeroizing::new([0u8; 32]);
  OsRng.fill_bytes(old_x_raw.as_mut());
  let old_x_sec = X25519StaticSecret::from(*old_x_raw);
  let old_x_pub = X25519PublicKey::from(&old_x_sec);
  let ss_x25519 = Zeroizing::new(*old_x_sec.diffie_hellman(&new_x_pub).as_bytes());

  let ek_encoded = ml_kem::Encoded::<EncapsulationKey<MlKem768Params>>::try_from(
    new_device_pub.pk_mlkem768.as_slice(),
  )
  .map_err(|_| CryptoError::PairingFailed("malformed ML-KEM-768 encapsulation key"))?;
  let ek = EncapsulationKey::<MlKem768Params>::from_bytes(&ek_encoded);
  let (ct_kem, ss_mlkem) = ek
    .encapsulate(&mut OsRng)
    .map_err(|_| CryptoError::PairingFailed("ML-KEM-768 encapsulation failed"))?;

  let k_pair = derive_pairing_key(
    &ss_x25519,
    ss_mlkem.as_slice(),
    pairing_id,
    ws_id,
    new_device_pub,
    old_x_pub.as_bytes(),
  );
  let aad = aad_pairing_wrap(pairing_id, ws_id, key_epoch);
  let wrapped_wmk = encrypt_envelope(&k_pair, key_epoch, wmk.as_bytes(), &aad)?;

  Ok(PairingApprovalPayload {
    old_pk_x25519: old_x_pub.as_bytes().to_vec(),
    ct_mlkem768: ct_kem.as_slice().to_vec(),
    wrapped_wmk,
  })
}

fn derive_pairing_key(
  ss_x25519: &[u8; 32],
  ss_mlkem: &[u8],
  pairing_id: Uuid,
  ws_id: Uuid,
  new_pub: &PairingPublicBundle,
  old_x_pub: &[u8; 32],
) -> Zeroizing<[u8; 32]> {
  let mut ikm = Zeroizing::new(Vec::with_capacity(32 + ss_mlkem.len()));
  ikm.extend_from_slice(ss_x25519);
  ikm.extend_from_slice(ss_mlkem);

  let mut transcript = Sha256::new();
  transcript.update(pairing_id.as_bytes());
  transcript.update(ws_id.as_bytes());
  transcript.update(&new_pub.pk_x25519);
  transcript.update(&new_pub.pk_mlkem768);
  transcript.update(old_x_pub);
  let transcript_hash = transcript.finalize();

  let mut info = Vec::with_capacity(64);
  info.extend_from_slice(b"mica-e2ee-v1/pair/");
  info.extend_from_slice(&transcript_hash);

  let hk = Hkdf::<Sha256>::new(Some(b"mica-e2ee-v1-pair-salt"), &ikm);
  let mut okm = Zeroizing::new([0u8; 32]);
  hk.expand(&info, okm.as_mut())
    .expect("32-byte HKDF-SHA256 expansion always succeeds");
  okm
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn hybrid_x25519_mlkem768_pairing_round_trip_and_mitm_detection() {
    let ws = Uuid::new_v4();
    let pairing_id = Uuid::new_v4();
    let wmk = WorkspaceMasterKey::generate();
    let kcv = wmk.kcv(ws);

    let (session, pub_bundle) = PairingSession::start();
    assert_eq!(pub_bundle.pk_x25519.len(), X25519_PK_LEN);
    assert_eq!(pub_bundle.pk_mlkem768.len(), MLKEM768_PK_LEN);

    let sas_new = compute_sas_code(pairing_id, &pub_bundle);
    let sas_old = compute_sas_code(pairing_id, &pub_bundle);
    assert_eq!(sas_new.len(), 6);
    assert_eq!(sas_new, sas_old);

    // If a MITM server substitutes pk_x25519 or pk_mlkem768, SAS diverges!
    let mut mitm_bundle = pub_bundle.clone();
    mitm_bundle.pk_x25519[0] ^= 0xFF;
    assert_ne!(compute_sas_code(pairing_id, &mitm_bundle), sas_new);

    // Normal approval recovers exact WMK
    let approval = approve_pairing(pairing_id, ws, 1, &wmk, &pub_bundle).unwrap();
    assert_eq!(approval.ct_mlkem768.len(), MLKEM768_CT_LEN);
    let recovered = session.finish(pairing_id, ws, 1, &kcv, &approval).unwrap();
    assert_eq!(recovered.as_bytes(), wmk.as_bytes());
  }

  #[test]
  fn tampered_pairing_approval_is_rejected() {
    let ws = Uuid::new_v4();
    let pairing_id = Uuid::new_v4();
    let wmk = WorkspaceMasterKey::generate();
    let kcv = wmk.kcv(ws);

    let (session, pub_bundle) = PairingSession::start();
    let mut approval = approve_pairing(pairing_id, ws, 1, &wmk, &pub_bundle).unwrap();
    approval.ct_mlkem768[0] ^= 0x01;
    assert_eq!(
      session
        .finish(pairing_id, ws, 1, &kcv, &approval)
        .unwrap_err(),
      CryptoError::AuthenticationFailed
    );
  }
}
