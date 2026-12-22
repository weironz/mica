//! Passwordless hybrid post-quantum device pairing (`X25519 + ML-KEM-768`)
//! with a 6-digit human-verifiable SAS (Short Authentication String) code.
//!
//! The code is short, so neither side may be able to choose inputs after seeing
//! what the other contributes; otherwise a relay could search for keys that
//! produce a matching code. The exchange therefore commits first:
//!
//! 1. The new device publishes its public keys and `H(its nonce ‖ its keys)`.
//! 2. The trusted device answers with its own public key and nonce.
//! 3. The new device reveals its nonce; the trusted device checks it against the
//!    commitment.
//! 4. Both derive the code from everything above, and a person compares them.
//!
//! A relay that swaps any value gets one blind 1-in-1,000,000 guess per attempt.
//! Callers must keep attempts human-paced: a trusted device answers a request
//! only when the user asks for it (see `PairingApprover::challenge`).
//!
//! The shared secret combines X25519 ECDH and NIST FIPS 203 ML-KEM-768 via
//! HKDF-SHA256, protecting against harvest-now-decrypt-later quantum attacks.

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
  CryptoError, MemberIdentityKeypair, WorkspaceMasterKey,
  envelope::{aad_pairing_identity, aad_pairing_wrap, decrypt_envelope, encrypt_envelope},
};

/// Raw X25519 public key byte length.
pub const X25519_PK_LEN: usize = 32;
/// NIST FIPS 203 ML-KEM-768 encapsulation (public) key byte length.
pub const MLKEM768_PK_LEN: usize = 1184;
/// NIST FIPS 203 ML-KEM-768 ciphertext byte length.
pub const MLKEM768_CT_LEN: usize = 1088;
/// Length of the nonces and of the commitment.
pub const PAIRING_NONCE_LEN: usize = 32;

/// Public hybrid key bundle of the new (locked) device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingPublicBundle {
  pub pk_x25519: Vec<u8>,
  pub pk_mlkem768: Vec<u8>,
}

/// What the new device publishes to start a pairing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingOffer {
  pub public: PairingPublicBundle,
  /// Whether the new device can keep the account identity and asks for it.
  pub wants_identity: bool,
  pub commitment: [u8; PAIRING_NONCE_LEN],
}

/// The trusted device's contribution, sent before it can know the code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingChallenge {
  pub pk_x25519: [u8; X25519_PK_LEN],
  pub nonce: [u8; PAIRING_NONCE_LEN],
}

/// Approval ciphertext bundle uploaded by the existing trusted device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingApprovalPayload {
  pub ct_mlkem768: Vec<u8>,
  pub wrapped_wmk: Vec<u8>,
  pub wrapped_identity: Option<Vec<u8>>,
}

/// What a completed pairing yields on the new device.
pub struct PairedKeys {
  pub wmk: WorkspaceMasterKey,
  pub identity: Option<MemberIdentityKeypair>,
}

/// Ephemeral pairing state held in memory on the new device until pairing
/// completes or expires.
pub struct PairingSession {
  ws_id: Uuid,
  x25519_secret: X25519StaticSecret,
  mlkem_dk: DecapsulationKey<MlKem768Params>,
  offer: PairingOffer,
  nonce: [u8; PAIRING_NONCE_LEN],
  challenge: Option<PairingChallenge>,
}

impl PairingSession {
  /// Generate ephemeral keys and commit to a nonce for a new pairing.
  pub fn start(ws_id: Uuid, wants_identity: bool) -> (Self, PairingOffer) {
    let (x25519_secret, x_pub) = random_x25519();
    let (dk, ek) = MlKem768::generate(&mut OsRng);
    let public = PairingPublicBundle {
      pk_x25519: x_pub.to_vec(),
      pk_mlkem768: ek.as_bytes().as_slice().to_vec(),
    };
    let nonce = random_nonce();
    let offer = PairingOffer {
      commitment: commitment(ws_id, &public, wants_identity, &nonce),
      public,
      wants_identity,
    };
    let session = Self {
      ws_id,
      x25519_secret,
      mlkem_dk: dk,
      offer: offer.clone(),
      nonce,
      challenge: None,
    };
    (session, offer)
  }

  /// Take the trusted device's challenge, returning the nonce to reveal and the
  /// code to display.
  ///
  /// The first challenge is final: once the nonce is out, accepting another one
  /// would let a relay try challenges until the codes match.
  pub fn accept_challenge(
    &mut self,
    challenge: &PairingChallenge,
  ) -> Result<([u8; PAIRING_NONCE_LEN], String), CryptoError> {
    match &self.challenge {
      Some(accepted) if accepted != challenge => {
        return Err(CryptoError::PairingFailed("pairing challenge changed"));
      }
      Some(_) => {}
      None => self.challenge = Some(challenge.clone()),
    }
    let code = sas_code(self.ws_id, &self.offer, &self.nonce, challenge);
    Ok((self.nonce, code))
  }

  /// Complete pairing on the new device using the trusted device's approval
  /// payload, verifying the recovered `WMK` against `workspaces.e2ee_kcv`.
  pub fn finish(
    self,
    pairing_id: Uuid,
    key_epoch: u32,
    expected_kcv: &[u8],
    approval: &PairingApprovalPayload,
  ) -> Result<PairedKeys, CryptoError> {
    let challenge = self
      .challenge
      .as_ref()
      .ok_or(CryptoError::PairingFailed("pairing was not verified"))?;
    if approval.ct_mlkem768.len() != MLKEM768_CT_LEN {
      return Err(CryptoError::PairingFailed("invalid ct_mlkem768 length"));
    }
    let old_pk = X25519PublicKey::from(challenge.pk_x25519);
    let ss_x25519 = Zeroizing::new(*self.x25519_secret.diffie_hellman(&old_pk).as_bytes());
    let ct_arr = ml_kem::Ciphertext::<MlKem768>::try_from(approval.ct_mlkem768.as_slice())
      .map_err(|_| CryptoError::PairingFailed("malformed ML-KEM-768 ciphertext"))?;
    let ss_mlkem = self
      .mlkem_dk
      .decapsulate(&ct_arr)
      .map_err(|_| CryptoError::PairingFailed("ML-KEM-768 decapsulation failed"))?;

    let secret = SharedSecret {
      x25519: &ss_x25519,
      mlkem: ss_mlkem.as_slice(),
      transcript: transcript(pairing_id, self.ws_id, &self.offer, &self.nonce, challenge),
    };
    let wmk_bytes = Zeroizing::new(decrypt_envelope(
      &secret.derive(WMK_KEY_DOMAIN),
      key_epoch,
      &approval.wrapped_wmk,
      &aad_pairing_wrap(pairing_id, self.ws_id, key_epoch),
    )?);
    let wmk = WorkspaceMasterKey::from_slice(&wmk_bytes)?;
    wmk.verify_kcv(self.ws_id, expected_kcv)?;

    let identity = match &approval.wrapped_identity {
      Some(sealed) if self.offer.wants_identity => {
        let raw = Zeroizing::new(decrypt_envelope(
          &secret.derive(IDENTITY_KEY_DOMAIN),
          key_epoch,
          sealed,
          &aad_pairing_identity(pairing_id, self.ws_id),
        )?);
        Some(MemberIdentityKeypair::from_raw_bytes(&raw)?)
      }
      _ => None,
    };
    Ok(PairedKeys { wmk, identity })
  }
}

/// Ephemeral pairing state held in memory on the trusted device.
pub struct PairingApprover {
  ws_id: Uuid,
  x25519_secret: X25519StaticSecret,
  offer: PairingOffer,
  challenge: PairingChallenge,
  /// The new device's nonce, once it matched the commitment.
  revealed: Option<[u8; PAIRING_NONCE_LEN]>,
}

impl PairingApprover {
  /// Answer a pairing request with a fresh public key and nonce.
  ///
  /// Every call hands a relay one guess at the code, so call it only in response
  /// to a user action, never automatically for whatever requests are listed.
  pub fn challenge(
    ws_id: Uuid,
    offer: PairingOffer,
  ) -> Result<(Self, PairingChallenge), CryptoError> {
    if offer.public.pk_x25519.len() != X25519_PK_LEN {
      return Err(CryptoError::PairingFailed("invalid new pk_x25519 length"));
    }
    if offer.public.pk_mlkem768.len() != MLKEM768_PK_LEN {
      return Err(CryptoError::PairingFailed("invalid new pk_mlkem768 length"));
    }
    let (x25519_secret, pk_x25519) = random_x25519();
    let challenge = PairingChallenge {
      pk_x25519,
      nonce: random_nonce(),
    };
    let approver = Self {
      ws_id,
      x25519_secret,
      offer,
      challenge: challenge.clone(),
      revealed: None,
    };
    Ok((approver, challenge))
  }

  /// Whether the new device asked for the account identity.
  pub fn wants_identity(&self) -> bool {
    self.offer.wants_identity
  }

  /// Check the revealed nonce against the commitment and return the code to
  /// compare with the new device's screen.
  pub fn verify_reveal(&mut self, nonce: &[u8]) -> Result<String, CryptoError> {
    let nonce: [u8; PAIRING_NONCE_LEN] = nonce
      .try_into()
      .map_err(|_| CryptoError::PairingFailed("invalid pairing nonce length"))?;
    let expected = commitment(
      self.ws_id,
      &self.offer.public,
      self.offer.wants_identity,
      &nonce,
    );
    if expected != self.offer.commitment {
      return Err(CryptoError::PairingFailed(
        "pairing nonce does not match its commitment",
      ));
    }
    self.revealed = Some(nonce);
    Ok(sas_code(self.ws_id, &self.offer, &nonce, &self.challenge))
  }

  /// Hand the workspace key (and, if the new device asked for it, the account
  /// identity) to the device whose code the user just confirmed.
  pub fn approve(
    &self,
    pairing_id: Uuid,
    key_epoch: u32,
    wmk: &WorkspaceMasterKey,
    identity: Option<&MemberIdentityKeypair>,
  ) -> Result<PairingApprovalPayload, CryptoError> {
    let nonce = self
      .revealed
      .as_ref()
      .ok_or(CryptoError::PairingFailed("pairing was not verified"))?;
    let new_x_arr: [u8; X25519_PK_LEN] = self
      .offer
      .public
      .pk_x25519
      .as_slice()
      .try_into()
      .map_err(|_| CryptoError::PairingFailed("invalid new pk_x25519 length"))?;
    let new_x_pub = X25519PublicKey::from(new_x_arr);
    let ss_x25519 = Zeroizing::new(*self.x25519_secret.diffie_hellman(&new_x_pub).as_bytes());

    let ek_encoded = ml_kem::Encoded::<EncapsulationKey<MlKem768Params>>::try_from(
      self.offer.public.pk_mlkem768.as_slice(),
    )
    .map_err(|_| CryptoError::PairingFailed("malformed ML-KEM-768 encapsulation key"))?;
    let ek = EncapsulationKey::<MlKem768Params>::from_bytes(&ek_encoded);
    let (ct_kem, ss_mlkem) = ek
      .encapsulate(&mut OsRng)
      .map_err(|_| CryptoError::PairingFailed("ML-KEM-768 encapsulation failed"))?;

    let secret = SharedSecret {
      x25519: &ss_x25519,
      mlkem: ss_mlkem.as_slice(),
      transcript: transcript(pairing_id, self.ws_id, &self.offer, nonce, &self.challenge),
    };
    let wrapped_wmk = encrypt_envelope(
      &secret.derive(WMK_KEY_DOMAIN),
      key_epoch,
      wmk.as_bytes(),
      &aad_pairing_wrap(pairing_id, self.ws_id, key_epoch),
    )?;
    let wrapped_identity = match identity {
      Some(identity) if self.offer.wants_identity => Some(encrypt_envelope(
        &secret.derive(IDENTITY_KEY_DOMAIN),
        key_epoch,
        &identity.to_raw_bytes(),
        &aad_pairing_identity(pairing_id, self.ws_id),
      )?),
      _ => None,
    };
    Ok(PairingApprovalPayload {
      ct_mlkem768: ct_kem.as_slice().to_vec(),
      wrapped_wmk,
      wrapped_identity,
    })
  }
}

const WMK_KEY_DOMAIN: &[u8] = b"mica-e2ee-v1/pair2/";
const IDENTITY_KEY_DOMAIN: &[u8] = b"mica-e2ee-v1/pair2-identity/";

fn random_nonce() -> [u8; PAIRING_NONCE_LEN] {
  let mut nonce = [0u8; PAIRING_NONCE_LEN];
  OsRng.fill_bytes(&mut nonce);
  nonce
}

fn random_x25519() -> (X25519StaticSecret, [u8; X25519_PK_LEN]) {
  let mut raw = Zeroizing::new([0u8; 32]);
  OsRng.fill_bytes(raw.as_mut());
  let secret = X25519StaticSecret::from(*raw);
  let public = *X25519PublicKey::from(&secret).as_bytes();
  (secret, public)
}

/// Hash the offer's fixed parts; every field is length-prefixed or fixed-size.
fn hash_offer(
  hasher: &mut Sha256,
  ws_id: Uuid,
  public: &PairingPublicBundle,
  wants_identity: bool,
) {
  hasher.update(ws_id.as_bytes());
  hasher.update((public.pk_x25519.len() as u32).to_be_bytes());
  hasher.update(&public.pk_x25519);
  hasher.update((public.pk_mlkem768.len() as u32).to_be_bytes());
  hasher.update(&public.pk_mlkem768);
  hasher.update([u8::from(wants_identity)]);
}

fn commitment(
  ws_id: Uuid,
  public: &PairingPublicBundle,
  wants_identity: bool,
  nonce: &[u8; PAIRING_NONCE_LEN],
) -> [u8; PAIRING_NONCE_LEN] {
  let mut hasher = Sha256::new();
  hasher.update(b"mica-e2ee-v1/pair2-commit/");
  hasher.update(nonce);
  hash_offer(&mut hasher, ws_id, public, wants_identity);
  hasher.finalize().into()
}

/// The 6-digit confirmation code (`"000000".."999999"`) shown on both devices.
fn sas_code(
  ws_id: Uuid,
  offer: &PairingOffer,
  new_nonce: &[u8; PAIRING_NONCE_LEN],
  challenge: &PairingChallenge,
) -> String {
  let mut hasher = Sha256::new();
  hasher.update(b"mica-e2ee-v1/pair2-sas/");
  hash_offer(&mut hasher, ws_id, &offer.public, offer.wants_identity);
  hasher.update(new_nonce);
  hasher.update(challenge.pk_x25519);
  hasher.update(challenge.nonce);
  let digest = hasher.finalize();
  let value = digest[..8]
    .iter()
    .fold(0u64, |acc, byte| (acc << 8) | u64::from(*byte));
  format!("{:06}", value % 1_000_000)
}

fn transcript(
  pairing_id: Uuid,
  ws_id: Uuid,
  offer: &PairingOffer,
  new_nonce: &[u8; PAIRING_NONCE_LEN],
  challenge: &PairingChallenge,
) -> [u8; 32] {
  let mut hasher = Sha256::new();
  hasher.update(pairing_id.as_bytes());
  hash_offer(&mut hasher, ws_id, &offer.public, offer.wants_identity);
  hasher.update(new_nonce);
  hasher.update(challenge.pk_x25519);
  hasher.update(challenge.nonce);
  hasher.finalize().into()
}

struct SharedSecret<'a> {
  x25519: &'a [u8; 32],
  mlkem: &'a [u8],
  transcript: [u8; 32],
}

impl SharedSecret<'_> {
  fn derive(&self, domain: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut ikm = Zeroizing::new(Vec::with_capacity(32 + self.mlkem.len()));
    ikm.extend_from_slice(self.x25519);
    ikm.extend_from_slice(self.mlkem);
    let hk = Hkdf::<Sha256>::new(Some(b"mica-e2ee-v1-pair-salt"), &ikm);
    let mut okm = Zeroizing::new([0u8; 32]);
    hk.expand_multi_info(&[domain, &self.transcript], okm.as_mut())
      .expect("32-byte HKDF-SHA256 expansion always succeeds");
    okm
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  struct Paired {
    session: PairingSession,
    approver: PairingApprover,
    new_code: String,
    trusted_code: String,
  }

  /// Run the exchange honestly up to the point where both codes are on screen.
  fn exchange(ws: Uuid, wants_identity: bool) -> Paired {
    let (mut session, offer) = PairingSession::start(ws, wants_identity);
    let (mut approver, challenge) = PairingApprover::challenge(ws, offer).unwrap();
    let (nonce, new_code) = session.accept_challenge(&challenge).unwrap();
    let trusted_code = approver.verify_reveal(&nonce).unwrap();
    Paired {
      session,
      approver,
      new_code,
      trusted_code,
    }
  }

  #[test]
  fn both_devices_show_one_code_and_the_key_and_identity_arrive() {
    let (ws, id) = (Uuid::new_v4(), Uuid::new_v4());
    let wmk = WorkspaceMasterKey::generate();
    let identity = MemberIdentityKeypair::generate();
    let p = exchange(ws, true);
    assert_eq!(p.new_code.len(), 6);
    assert_eq!(p.new_code, p.trusted_code);

    let approval = p.approver.approve(id, 3, &wmk, Some(&identity)).unwrap();
    let keys = p.session.finish(id, 3, &wmk.kcv(ws), &approval).unwrap();
    assert_eq!(keys.wmk.as_bytes(), wmk.as_bytes());
    assert_eq!(
      keys.identity.unwrap().public_bundle(),
      identity.public_bundle()
    );
  }

  #[test]
  fn a_device_that_did_not_ask_never_receives_the_identity() {
    let (ws, id) = (Uuid::new_v4(), Uuid::new_v4());
    let wmk = WorkspaceMasterKey::generate();
    let identity = MemberIdentityKeypair::generate();
    let p = exchange(ws, false);
    let approval = p.approver.approve(id, 1, &wmk, Some(&identity)).unwrap();
    assert!(approval.wrapped_identity.is_none());
    let keys = p.session.finish(id, 1, &wmk.kcv(ws), &approval).unwrap();
    assert!(keys.identity.is_none());
  }

  #[test]
  fn a_reveal_must_match_what_was_committed() {
    let ws = Uuid::new_v4();
    type Tamper = fn(&mut PairingOffer);
    let tampers: [Tamper; 3] = [
      |offer| offer.public.pk_x25519[0] ^= 1,
      |offer| offer.public.pk_mlkem768[0] ^= 1,
      |offer| offer.wants_identity = true,
    ];
    for tamper in tampers {
      let (mut session, mut offer) = PairingSession::start(ws, false);
      tamper(&mut offer);
      let (mut approver, challenge) = PairingApprover::challenge(ws, offer).unwrap();
      let (nonce, _) = session.accept_challenge(&challenge).unwrap();
      assert!(approver.verify_reveal(&nonce).is_err());
      // Nothing leaves the trusted device without a verified reveal.
      let wmk = WorkspaceMasterKey::generate();
      assert!(approver.approve(Uuid::new_v4(), 1, &wmk, None).is_err());
    }
    let (_, offer) = PairingSession::start(ws, false);
    let (mut approver, _) = PairingApprover::challenge(ws, offer).unwrap();
    assert!(approver.verify_reveal(&random_nonce()).is_err());
    assert!(approver.verify_reveal(&[]).is_err());
  }

  /// A relay that runs its own pairing with each side ends up with two codes it
  /// cannot steer: over many runs they agree no more often than chance.
  #[test]
  fn a_relay_in_the_middle_gets_unrelated_codes() {
    let ws = Uuid::new_v4();
    let mut matches = 0;
    for _ in 0..40 {
      let (mut victim, _offer) = PairingSession::start(ws, true);
      let (mut relay_new, relay_offer) = PairingSession::start(ws, true);
      let (mut trusted, challenge) = PairingApprover::challenge(ws, relay_offer).unwrap();
      let relayed = PairingChallenge {
        pk_x25519: random_x25519().1,
        nonce: challenge.nonce,
      };
      let (_, victim_code) = victim.accept_challenge(&relayed).unwrap();
      let (nonce, _) = relay_new.accept_challenge(&challenge).unwrap();
      let trusted_code = trusted.verify_reveal(&nonce).unwrap();
      matches += usize::from(victim_code == trusted_code);
    }
    assert!(matches <= 1, "{matches} of 40 codes matched");
  }

  #[test]
  fn the_first_challenge_is_final() {
    let ws = Uuid::new_v4();
    let (mut session, offer) = PairingSession::start(ws, false);
    let (_, first) = PairingApprover::challenge(ws, offer.clone()).unwrap();
    let (_, second) = PairingApprover::challenge(ws, offer).unwrap();
    let accepted = session.accept_challenge(&first).unwrap();
    assert_eq!(session.accept_challenge(&first).unwrap(), accepted);
    assert!(session.accept_challenge(&second).is_err());
  }

  #[test]
  fn tampered_or_unverified_approvals_are_rejected() {
    let (ws, id) = (Uuid::new_v4(), Uuid::new_v4());
    let wmk = WorkspaceMasterKey::generate();
    let kcv = wmk.kcv(ws);
    let p = exchange(ws, false);
    let mut approval = p.approver.approve(id, 1, &wmk, None).unwrap();
    approval.ct_mlkem768[0] ^= 0x01;
    assert_eq!(
      p.session.finish(id, 1, &kcv, &approval).err(),
      Some(CryptoError::AuthenticationFailed)
    );

    // An approval that arrives before any challenge was accepted.
    let (session, _) = PairingSession::start(ws, false);
    assert!(session.finish(id, 1, &kcv, &approval).is_err());
  }
}
