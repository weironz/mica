//! E2EE Phase 3 multi-member collaboration primitives:
//! - Per-user hybrid post-quantum identity keypairs (`X25519 + ML-KEM-768`)
//! - Per-member workspace master key (`WMK`) wrapping & unwrapping bound via
//!   structured AAD `(workspace_id, recipient_user_id, key_epoch)`
//! - Atomic epoch rotation (`key_epoch + 1`) generating a fresh `WMK`, updated
//!   `kcv`, re-encrypted workspace name, updated recovery wrap, and fresh
//!   per-member key wraps exclusively for remaining authorized members (so a
//!   removed member cryptographically cannot decrypt future epochs).

use hkdf::Hkdf;
use ml_kem::{
  EncodedSizeUser, KemCore, MlKem768, MlKem768Params,
  kem::{Decapsulate, DecapsulationKey, Encapsulate, EncapsulationKey},
};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use uuid::Uuid;
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519StaticSecret};
use zeroize::Zeroizing;

use crate::{
  CryptoError, MLKEM768_CT_LEN, MLKEM768_PK_LEN, RecoveryCode, RecoveryKdfParams,
  WorkspaceMasterKey, X25519_PK_LEN,
  envelope::{aad_member_wrap, decrypt_envelope, encrypt_envelope},
  seal_epoch_link, wrap_wmk_with_recovery,
};

/// Public hybrid key bundle published by a user for receiving E2EE workspace
/// key wraps (`user_e2ee_identities`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberPublicKeyBundle {
  pub pk_x25519: Vec<u8>,
  pub pk_mlkem768: Vec<u8>,
}

/// Per-member encrypted `WMK` wrap stored in `e2ee_member_key_wraps`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberKeyWrap {
  pub ephemeral_pk_x25519: Vec<u8>,
  pub ct_mlkem768: Vec<u8>,
  pub wrapped_wmk: Vec<u8>,
}

/// Serialized private identity key material (32-byte X25519 secret + 2400-byte
/// ML-KEM-768 decapsulation key) intended for OS keychain storage or
/// user-encrypted backup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberIdentitySecretBytes {
  pub sk_x25519: Vec<u8>,
  pub dk_mlkem768: Vec<u8>,
}

/// Long-term hybrid post-quantum identity keypair owned by a workspace member.
pub struct MemberIdentityKeypair {
  x25519_secret: X25519StaticSecret,
  mlkem_dk: DecapsulationKey<MlKem768Params>,
  public: MemberPublicKeyBundle,
}

impl MemberIdentityKeypair {
  /// Generate a fresh hybrid `X25519 + ML-KEM-768` member identity keypair.
  pub fn generate() -> Self {
    let mut x_raw = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(x_raw.as_mut());
    let x_sec = X25519StaticSecret::from(*x_raw);
    let x_pub = X25519PublicKey::from(&x_sec);
    let (dk, ek) = MlKem768::generate(&mut OsRng);
    let public = MemberPublicKeyBundle {
      pk_x25519: x_pub.as_bytes().to_vec(),
      pk_mlkem768: ek.as_bytes().as_slice().to_vec(),
    };
    Self {
      x25519_secret: x_sec,
      mlkem_dk: dk,
      public,
    }
  }

  /// Reconstruct a [`MemberIdentityKeypair`] from stored secret bytes.
  pub fn from_secret_bytes(bytes: &MemberIdentitySecretBytes) -> Result<Self, CryptoError> {
    if bytes.sk_x25519.len() != 32 {
      return Err(CryptoError::InvalidKeyLength {
        expected: 32,
        actual: bytes.sk_x25519.len(),
      });
    }
    let mut x_arr = [0u8; 32];
    x_arr.copy_from_slice(&bytes.sk_x25519);
    let x_sec = X25519StaticSecret::from(x_arr);
    let x_pub = X25519PublicKey::from(&x_sec);

    let dk_encoded =
      ml_kem::Encoded::<DecapsulationKey<MlKem768Params>>::try_from(bytes.dk_mlkem768.as_slice())
        .map_err(|_| CryptoError::PairingFailed("malformed ML-KEM-768 decapsulation key"))?;
    let dk = DecapsulationKey::<MlKem768Params>::from_bytes(&dk_encoded);
    let ek = dk.encapsulation_key();
    let public = MemberPublicKeyBundle {
      pk_x25519: x_pub.as_bytes().to_vec(),
      pk_mlkem768: ek.as_bytes().as_slice().to_vec(),
    };
    Ok(Self {
      x25519_secret: x_sec,
      mlkem_dk: dk,
      public,
    })
  }

  /// Export private key bytes for secure keychain persistence.
  pub fn to_secret_bytes(&self) -> MemberIdentitySecretBytes {
    MemberIdentitySecretBytes {
      sk_x25519: self.x25519_secret.to_bytes().to_vec(),
      dk_mlkem768: self.mlkem_dk.as_bytes().as_slice().to_vec(),
    }
  }

  /// Private key as fixed-layout bytes (`X25519 secret ‖ ML-KEM-768 key`), the
  /// compact form sealed into backups and pairing transfers.
  pub fn to_raw_bytes(&self) -> Zeroizing<Vec<u8>> {
    let mut raw = Zeroizing::new(self.x25519_secret.to_bytes().to_vec());
    raw.extend_from_slice(self.mlkem_dk.as_bytes().as_slice());
    raw
  }

  /// Inverse of [`Self::to_raw_bytes`].
  pub fn from_raw_bytes(raw: &[u8]) -> Result<Self, CryptoError> {
    if raw.len() < 32 {
      return Err(CryptoError::InvalidKeyLength {
        expected: 32,
        actual: raw.len(),
      });
    }
    let (sk_x25519, dk_mlkem768) = raw.split_at(32);
    Self::from_secret_bytes(&MemberIdentitySecretBytes {
      sk_x25519: sk_x25519.to_vec(),
      dk_mlkem768: dk_mlkem768.to_vec(),
    })
  }

  pub fn public_bundle(&self) -> &MemberPublicKeyBundle {
    &self.public
  }

  /// Unwrap a workspace master key addressed to `my_user_id` at `key_epoch`,
  /// optionally verifying the recovered key against `expected_kcv` (pass
  /// `Some(kcv)` for the workspace's current epoch, `None` for historical epochs).
  pub fn unwrap_wmk_for_member(
    &self,
    ws_id: Uuid,
    my_user_id: Uuid,
    key_epoch: u32,
    expected_kcv: Option<&[u8]>,
    wrap: &MemberKeyWrap,
  ) -> Result<WorkspaceMasterKey, CryptoError> {
    if wrap.ephemeral_pk_x25519.len() != X25519_PK_LEN {
      return Err(CryptoError::PairingFailed(
        "invalid ephemeral_pk_x25519 length",
      ));
    }
    if wrap.ct_mlkem768.len() != MLKEM768_CT_LEN {
      return Err(CryptoError::PairingFailed("invalid ct_mlkem768 length"));
    }

    let mut eph_arr = [0u8; X25519_PK_LEN];
    eph_arr.copy_from_slice(&wrap.ephemeral_pk_x25519);
    let eph_pk = X25519PublicKey::from(eph_arr);
    let ss_x25519 = Zeroizing::new(*self.x25519_secret.diffie_hellman(&eph_pk).as_bytes());

    let ct_arr = ml_kem::Ciphertext::<MlKem768>::try_from(wrap.ct_mlkem768.as_slice())
      .map_err(|_| CryptoError::PairingFailed("malformed ML-KEM-768 ciphertext"))?;
    let ss_mlkem = self
      .mlkem_dk
      .decapsulate(&ct_arr)
      .map_err(|_| CryptoError::PairingFailed("ML-KEM-768 decapsulation failed"))?;

    let k_wrap = derive_member_wrap_key(
      &ss_x25519,
      ss_mlkem.as_slice(),
      ws_id,
      my_user_id,
      key_epoch,
      &self.public,
      &eph_arr,
    );
    let aad = aad_member_wrap(ws_id, my_user_id, key_epoch);
    let wmk_bytes = decrypt_envelope(&k_wrap, key_epoch, &wrap.wrapped_wmk, &aad)?;
    let wmk = WorkspaceMasterKey::from_slice(&wmk_bytes)?;
    if let Some(kcv) = expected_kcv {
      wmk.verify_kcv(ws_id, kcv)?;
    }
    Ok(wmk)
  }
}

/// Wrap `wmk` for `recipient_user_id` at `key_epoch` using hybrid
/// `X25519 + ML-KEM-768` + HKDF-SHA256 + XChaCha20-Poly1305.
pub fn wrap_wmk_for_member(
  ws_id: Uuid,
  recipient_user_id: Uuid,
  key_epoch: u32,
  wmk: &WorkspaceMasterKey,
  recipient_pub: &MemberPublicKeyBundle,
) -> Result<MemberKeyWrap, CryptoError> {
  if recipient_pub.pk_x25519.len() != X25519_PK_LEN {
    return Err(CryptoError::PairingFailed(
      "invalid recipient pk_x25519 length",
    ));
  }
  if recipient_pub.pk_mlkem768.len() != MLKEM768_PK_LEN {
    return Err(CryptoError::PairingFailed(
      "invalid recipient pk_mlkem768 length",
    ));
  }

  let mut rec_x_arr = [0u8; X25519_PK_LEN];
  rec_x_arr.copy_from_slice(&recipient_pub.pk_x25519);
  let rec_x_pub = X25519PublicKey::from(rec_x_arr);

  let mut eph_raw = Zeroizing::new([0u8; 32]);
  OsRng.fill_bytes(eph_raw.as_mut());
  let eph_sec = X25519StaticSecret::from(*eph_raw);
  let eph_pub = X25519PublicKey::from(&eph_sec);
  let ss_x25519 = Zeroizing::new(*eph_sec.diffie_hellman(&rec_x_pub).as_bytes());

  let ek_encoded = ml_kem::Encoded::<EncapsulationKey<MlKem768Params>>::try_from(
    recipient_pub.pk_mlkem768.as_slice(),
  )
  .map_err(|_| CryptoError::PairingFailed("malformed ML-KEM-768 encapsulation key"))?;
  let ek = EncapsulationKey::<MlKem768Params>::from_bytes(&ek_encoded);
  let (ct_kem, ss_mlkem) = ek
    .encapsulate(&mut OsRng)
    .map_err(|_| CryptoError::PairingFailed("ML-KEM-768 encapsulation failed"))?;

  let k_wrap = derive_member_wrap_key(
    &ss_x25519,
    ss_mlkem.as_slice(),
    ws_id,
    recipient_user_id,
    key_epoch,
    recipient_pub,
    eph_pub.as_bytes(),
  );
  let aad = aad_member_wrap(ws_id, recipient_user_id, key_epoch);
  let wrapped_wmk = encrypt_envelope(&k_wrap, key_epoch, wmk.as_bytes(), &aad)?;

  Ok(MemberKeyWrap {
    ephemeral_pk_x25519: eph_pub.as_bytes().to_vec(),
    ct_mlkem768: ct_kem.as_slice().to_vec(),
    wrapped_wmk,
  })
}

/// Complete client-generated cryptographic payload for an atomic `key_epoch + 1`
/// workspace key rotation (e.g. triggered upon removing a collaborator).
pub struct EpochRotationBundle {
  pub new_epoch: u32,
  pub new_wmk: WorkspaceMasterKey,
  pub new_kcv: [u8; crate::KCV_LEN],
  pub new_encrypted_name: Vec<u8>,
  pub new_recovery_wrap: Vec<u8>,
  pub new_recovery_kdf: RecoveryKdfParams,
  /// The outgoing key sealed under `new_wmk`; see [`crate::epoch_link`].
  pub epoch_link: Vec<u8>,
  pub member_wraps: Vec<(Uuid, MemberKeyWrap)>,
}

/// Generate a fresh `WorkspaceMasterKey` at `new_epoch`, re-encrypt workspace
/// name and recovery wrap, link the outgoing `current_wmk` to it, and create
/// fresh per-member key wraps exclusively for `remaining_members`.
pub fn prepare_epoch_rotation(
  ws_id: Uuid,
  new_epoch: u32,
  current_wmk: &WorkspaceMasterKey,
  workspace_name: &str,
  recovery_code: &RecoveryCode,
  kdf: RecoveryKdfParams,
  remaining_members: &[(Uuid, MemberPublicKeyBundle)],
) -> Result<EpochRotationBundle, CryptoError> {
  if new_epoch < 2 {
    return Err(CryptoError::InvalidFormat("rotated epoch must be >= 2"));
  }
  let new_wmk = WorkspaceMasterKey::generate();
  let new_kcv = new_wmk.kcv(ws_id);
  let new_encrypted_name = new_wmk.encrypt_workspace_name(ws_id, new_epoch, workspace_name)?;
  let new_recovery_wrap = wrap_wmk_with_recovery(&new_wmk, ws_id, new_epoch, recovery_code, &kdf)?;

  let epoch_link = seal_epoch_link(ws_id, new_epoch, &new_wmk, current_wmk)?;

  let mut member_wraps = Vec::with_capacity(remaining_members.len());
  for (uid, pub_bundle) in remaining_members {
    let wrap = wrap_wmk_for_member(ws_id, *uid, new_epoch, &new_wmk, pub_bundle)?;
    member_wraps.push((*uid, wrap));
  }

  Ok(EpochRotationBundle {
    new_epoch,
    new_wmk,
    new_kcv,
    new_encrypted_name,
    new_recovery_wrap,
    new_recovery_kdf: kdf,
    epoch_link,
    member_wraps,
  })
}

fn derive_member_wrap_key(
  ss_x25519: &[u8; 32],
  ss_mlkem: &[u8],
  ws_id: Uuid,
  recipient_user_id: Uuid,
  key_epoch: u32,
  recipient_pub: &MemberPublicKeyBundle,
  ephemeral_pk: &[u8; 32],
) -> [u8; 32] {
  let mut ikm = Zeroizing::new(Vec::with_capacity(32 + ss_mlkem.len()));
  ikm.extend_from_slice(ss_x25519);
  ikm.extend_from_slice(ss_mlkem);

  let mut info = Vec::with_capacity(128 + recipient_pub.pk_mlkem768.len());
  info.extend_from_slice(b"mica-e2ee-v1/member-wrap/");
  info.extend_from_slice(ws_id.as_bytes());
  info.extend_from_slice(recipient_user_id.as_bytes());
  info.extend_from_slice(&key_epoch.to_be_bytes());
  info.extend_from_slice(&recipient_pub.pk_x25519);
  info.extend_from_slice(&recipient_pub.pk_mlkem768);
  info.extend_from_slice(ephemeral_pk);

  let hk = Hkdf::<Sha256>::new(Some(b"mica-e2ee-v1/member-wrap-salt"), &ikm);
  let mut out = [0u8; 32];
  hk.expand(&info, &mut out)
    .expect("32-byte HKDF-SHA256 output is always valid");
  out
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn member_wrap_roundtrip_and_revocation_epoch_rotation_isolates_removed_member() {
    let ws_id = Uuid::new_v4();
    let doc_id = Uuid::new_v4();
    let op_id = Uuid::new_v4();
    let alice_id = Uuid::new_v4();
    let bob_id = Uuid::new_v4();
    let charlie_id = Uuid::new_v4();

    let alice_kp = MemberIdentityKeypair::generate();
    let bob_kp = MemberIdentityKeypair::generate();
    let charlie_kp = MemberIdentityKeypair::generate();

    // Verify secret serialization roundtrip.
    let restored_bob = MemberIdentityKeypair::from_secret_bytes(&bob_kp.to_secret_bytes()).unwrap();
    assert_eq!(restored_bob.public_bundle(), bob_kp.public_bundle());

    // Epoch 1: Alice shares WMK1 with Bob and Charlie.
    let wmk1 = WorkspaceMasterKey::generate();
    let kcv1 = wmk1.kcv(ws_id);
    let bob_wrap1 = wrap_wmk_for_member(ws_id, bob_id, 1, &wmk1, bob_kp.public_bundle()).unwrap();
    let charlie_wrap1 =
      wrap_wmk_for_member(ws_id, charlie_id, 1, &wmk1, charlie_kp.public_bundle()).unwrap();

    let bob_wmk1 = restored_bob
      .unwrap_wmk_for_member(ws_id, bob_id, 1, Some(&kcv1), &bob_wrap1)
      .unwrap();
    let charlie_wmk1 = charlie_kp
      .unwrap_wmk_for_member(ws_id, charlie_id, 1, Some(&kcv1), &charlie_wrap1)
      .unwrap();
    assert_eq!(bob_wmk1.as_bytes(), wmk1.as_bytes());
    assert_eq!(charlie_wmk1.as_bytes(), wmk1.as_bytes());

    // Wrong recipient user_id must fail AAD + HKDF check.
    assert!(
      charlie_kp
        .unwrap_wmk_for_member(ws_id, bob_id, 1, Some(&kcv1), &charlie_wrap1)
        .is_err()
    );

    // Epoch 1 doc update encrypted under WMK1.
    let ct_epoch1 = wmk1
      .encrypt_doc_update(ws_id, doc_id, 1, op_id, b"epoch 1 secret")
      .unwrap();

    // Charlie is removed -> Alice rotates workspace to key_epoch = 2 for [Alice, Bob] only!
    let recovery = RecoveryCode::generate();
    let kdf = RecoveryKdfParams::fast_for_test();
    let rot = prepare_epoch_rotation(
      ws_id,
      2,
      &wmk1,
      "研发保密库",
      &recovery,
      kdf,
      &[
        (alice_id, alice_kp.public_bundle().clone()),
        (bob_id, bob_kp.public_bundle().clone()),
      ],
    )
    .unwrap();
    assert_eq!(rot.new_epoch, 2);
    assert_eq!(rot.member_wraps.len(), 2);

    // Bob unwraps WMK2 cleanly and decrypts both Epoch 2 AND historical Epoch 1 docs!
    let bob_wrap2 = &rot.member_wraps[1].1;
    let bob_wmk2 = restored_bob
      .unwrap_wmk_for_member(ws_id, bob_id, 2, Some(&rot.new_kcv), bob_wrap2)
      .unwrap();
    let op2 = Uuid::new_v4();
    let ct_epoch2 = rot
      .new_wmk
      .encrypt_doc_update(ws_id, doc_id, 2, op2, b"epoch 2 after removal")
      .unwrap();
    assert!(
      bob_wmk2
        .decrypt_doc_update(ws_id, doc_id, 2, Uuid::nil(), &ct_epoch2)
        .is_err()
    );
    assert_eq!(
      bob_wmk2
        .decrypt_doc_update(ws_id, doc_id, 2, op2, &ct_epoch2)
        .unwrap(),
      b"epoch 2 after removal"
    );
    assert_eq!(
      bob_wmk1
        .decrypt_doc_update(ws_id, doc_id, 1, op_id, &ct_epoch1)
        .unwrap(),
      b"epoch 1 secret"
    );

    // Removed member Charlie CANNOT unwrap Bob's Epoch 2 wrap AND CANNOT decrypt Epoch 2 doc with WMK1!
    assert!(
      charlie_kp
        .unwrap_wmk_for_member(ws_id, charlie_id, 2, Some(&rot.new_kcv), bob_wrap2)
        .is_err()
    );
    assert!(
      charlie_wmk1
        .decrypt_doc_update(ws_id, doc_id, 2, op2, &ct_epoch2)
        .is_err()
    );
  }
}
