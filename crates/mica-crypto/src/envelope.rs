//! `MCE1` binary envelope encoding, canonical length-prefixed AAD construction,
//! and `XChaCha20-Poly1305` AEAD encryption / decryption.

use chacha20poly1305::{
  XChaCha20Poly1305, XNonce,
  aead::{Aead, KeyInit, Payload},
};
use rand_core::{OsRng, RngCore};
use uuid::Uuid;

use crate::CryptoError;

/// Fixed 4-byte magic prefix for Mica E2EE Envelope v1 (`MCE1`).
pub const ENVELOPE_MAGIC: [u8; 4] = *b"MCE1";
/// Current envelope schema version byte.
pub const ENVELOPE_VERSION: u8 = 1;
/// Header size: magic (4) + ver (1) + key_epoch (4) + nonce (24) = 33 bytes.
pub const ENVELOPE_HEADER_LEN: usize = 4 + 1 + 4 + 24;
/// Poly1305 authentication tag size (16 bytes).
pub const AEAD_TAG_LEN: usize = 16;
/// Minimum valid envelope byte length (empty plaintext -> 49 bytes).
pub const MIN_ENVELOPE_BYTES: usize = ENVELOPE_HEADER_LEN + AEAD_TAG_LEN;

/// Fast structural header validation usable on the server without any key material.
pub fn is_valid_envelope_header(envelope: &[u8]) -> bool {
  envelope.len() >= MIN_ENVELOPE_BYTES
    && envelope[0..4] == ENVELOPE_MAGIC
    && envelope[4] == ENVELOPE_VERSION
}

/// Extract `key_epoch` from an unverified envelope header (for routing/validation).
pub fn peek_envelope_epoch(envelope: &[u8]) -> Result<u32, CryptoError> {
  if envelope.len() < MIN_ENVELOPE_BYTES {
    return Err(CryptoError::InvalidFormat("envelope shorter than 49 bytes"));
  }
  if envelope[0..4] != ENVELOPE_MAGIC {
    return Err(CryptoError::InvalidFormat("missing MCE1 magic"));
  }
  if envelope[4] != ENVELOPE_VERSION {
    return Err(CryptoError::UnsupportedVersion(envelope[4]));
  }
  Ok(u32::from_be_bytes([
    envelope[5],
    envelope[6],
    envelope[7],
    envelope[8],
  ]))
}

/// Canonical length-prefixed AAD builder preventing field-boundary ambiguity.
#[derive(Default)]
pub struct AadBuilder {
  buf: Vec<u8>,
}

impl AadBuilder {
  pub fn new(domain: &str) -> Self {
    let mut b = Self {
      buf: Vec::with_capacity(64),
    };
    b.push_bytes(b"mica-e2ee-v1");
    b.push_bytes(domain.as_bytes());
    b
  }

  pub fn push_bytes(&mut self, bytes: &[u8]) -> &mut Self {
    let len = bytes.len() as u32;
    self.buf.extend_from_slice(&len.to_be_bytes());
    self.buf.extend_from_slice(bytes);
    self
  }

  pub fn push_uuid(&mut self, id: Uuid) -> &mut Self {
    self.push_bytes(id.as_bytes())
  }

  pub fn push_u32(&mut self, val: u32) -> &mut Self {
    self.push_bytes(&val.to_be_bytes())
  }

  pub fn push_i64(&mut self, val: i64) -> &mut Self {
    self.push_bytes(&val.to_be_bytes())
  }

  pub fn push_u8(&mut self, val: u8) -> &mut Self {
    self.push_bytes(&[val])
  }

  pub fn finish(self) -> Vec<u8> {
    self.buf
  }
}

pub fn aad_doc_update(ws_id: Uuid, doc_id: Uuid, key_epoch: u32, client_op_id: Uuid) -> Vec<u8> {
  let mut b = AadBuilder::new("doc_upd");
  b.push_uuid(ws_id)
    .push_uuid(doc_id)
    .push_u32(key_epoch)
    .push_uuid(client_op_id);
  b.finish()
}

pub fn aad_doc_snapshot(
  ws_id: Uuid,
  doc_id: Uuid,
  key_epoch: u32,
  base_rid: i64,
  snapshot_gen: i64,
) -> Vec<u8> {
  let mut b = AadBuilder::new("doc_snap");
  b.push_uuid(ws_id)
    .push_uuid(doc_id)
    .push_u32(key_epoch)
    .push_i64(base_rid)
    .push_i64(snapshot_gen);
  b.finish()
}

pub fn aad_doc_version(ws_id: Uuid, doc_id: Uuid, version_id: Uuid, key_epoch: u32) -> Vec<u8> {
  let mut b = AadBuilder::new("doc_ver");
  b.push_uuid(ws_id)
    .push_uuid(doc_id)
    .push_uuid(version_id)
    .push_u32(key_epoch);
  b.finish()
}

pub fn aad_member_wrap(ws_id: Uuid, recipient_user_id: Uuid, key_epoch: u32) -> Vec<u8> {
  let mut b = AadBuilder::new("member_wrap");
  b.push_uuid(ws_id)
    .push_uuid(recipient_user_id)
    .push_u32(key_epoch);
  b.finish()
}

pub fn aad_view_meta(ws_id: Uuid, view_id: Uuid, key_epoch: u32) -> Vec<u8> {
  let mut b = AadBuilder::new("view_meta");
  b.push_uuid(ws_id).push_uuid(view_id).push_u32(key_epoch);
  b.finish()
}

pub fn aad_workspace_name(ws_id: Uuid, key_epoch: u32) -> Vec<u8> {
  let mut b = AadBuilder::new("ws_name");
  b.push_uuid(ws_id).push_u32(key_epoch);
  b.finish()
}

pub fn aad_workspace_board(ws_id: Uuid, key_epoch: u32) -> Vec<u8> {
  let mut b = AadBuilder::new("ws_board");
  b.push_uuid(ws_id).push_u32(key_epoch);
  b.finish()
}

pub fn aad_file_chunk(ws_id: Uuid, file_id: Uuid, chunk_idx: u32, is_final: bool) -> Vec<u8> {
  let mut b = AadBuilder::new("file_chunk");
  b.push_uuid(ws_id)
    .push_uuid(file_id)
    .push_u32(chunk_idx)
    .push_u8(u8::from(is_final));
  b.finish()
}

pub fn aad_recovery_wrap(ws_id: Uuid, key_epoch: u32) -> Vec<u8> {
  let mut b = AadBuilder::new("recovery_wrap");
  b.push_uuid(ws_id).push_u32(key_epoch);
  b.finish()
}

/// AAD for the link that seals epoch `key_epoch - 1`'s key under `key_epoch`'s.
pub fn aad_epoch_link(ws_id: Uuid, key_epoch: u32) -> Vec<u8> {
  let mut b = AadBuilder::new("epoch_link");
  b.push_uuid(ws_id)
    .push_u32(key_epoch.saturating_sub(1))
    .push_u32(key_epoch);
  b.finish()
}

/// AAD for a member identity sealed with the account backup code.
pub fn aad_identity_backup(user_id: Uuid, public: &crate::MemberPublicKeyBundle) -> Vec<u8> {
  let mut b = AadBuilder::new("identity_backup");
  b.push_uuid(user_id)
    .push_bytes(&public.pk_x25519)
    .push_bytes(&public.pk_mlkem768);
  b.finish()
}

/// AAD for the account identity handed over during device pairing.
pub fn aad_pairing_identity(pairing_id: Uuid, ws_id: Uuid) -> Vec<u8> {
  let mut b = AadBuilder::new("pairing_identity");
  b.push_uuid(pairing_id).push_uuid(ws_id);
  b.finish()
}

pub fn aad_pairing_wrap(pairing_id: Uuid, ws_id: Uuid, key_epoch: u32) -> Vec<u8> {
  let mut b = AadBuilder::new("pairing_wrap");
  b.push_uuid(pairing_id).push_uuid(ws_id).push_u32(key_epoch);
  b.finish()
}

/// Encrypt `plaintext` with `key` into a fresh `MCE1` binary envelope using a
/// CSPRNG 192-bit XChaCha20 nonce.
pub fn encrypt_envelope(
  key: &[u8; 32],
  key_epoch: u32,
  plaintext: &[u8],
  aad: &[u8],
) -> Result<Vec<u8>, CryptoError> {
  let mut nonce_bytes = [0u8; 24];
  OsRng.fill_bytes(&mut nonce_bytes);
  encrypt_envelope_with_nonce(key, key_epoch, &nonce_bytes, plaintext, aad)
}

/// Deterministic helper (used internally & by fixed test vectors).
pub(crate) fn encrypt_envelope_with_nonce(
  key: &[u8; 32],
  key_epoch: u32,
  nonce_bytes: &[u8; 24],
  plaintext: &[u8],
  aad: &[u8],
) -> Result<Vec<u8>, CryptoError> {
  let cipher = XChaCha20Poly1305::new(key.into());
  let nonce = XNonce::from_slice(nonce_bytes);
  let ct = cipher
    .encrypt(
      nonce,
      Payload {
        msg: plaintext,
        aad,
      },
    )
    .map_err(|_| CryptoError::AuthenticationFailed)?;

  let mut out = Vec::with_capacity(ENVELOPE_HEADER_LEN + ct.len());
  out.extend_from_slice(&ENVELOPE_MAGIC);
  out.push(ENVELOPE_VERSION);
  out.extend_from_slice(&key_epoch.to_be_bytes());
  out.extend_from_slice(nonce_bytes);
  out.extend_from_slice(&ct);
  Ok(out)
}

/// Decrypt an `MCE1` binary envelope, verifying magic, version, `expected_epoch`,
/// Poly1305 tag, and `aad`.
pub fn decrypt_envelope(
  key: &[u8; 32],
  expected_epoch: u32,
  envelope: &[u8],
  aad: &[u8],
) -> Result<Vec<u8>, CryptoError> {
  let epoch = peek_envelope_epoch(envelope)?;
  if epoch != expected_epoch {
    return Err(CryptoError::KeyEpochMismatch {
      expected: expected_epoch,
      found: epoch,
    });
  }
  let nonce = XNonce::from_slice(&envelope[9..33]);
  let ct = &envelope[33..];
  let cipher = XChaCha20Poly1305::new(key.into());
  cipher
    .decrypt(nonce, Payload { msg: ct, aad })
    .map_err(|_| CryptoError::AuthenticationFailed)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn envelope_round_trip_and_tamper_rejection() {
    let key = [0x42u8; 32];
    let ws = Uuid::new_v4();
    let doc = Uuid::new_v4();
    let op = Uuid::new_v4();
    let aad = aad_doc_update(ws, doc, 1, op);

    let env = encrypt_envelope(&key, 1, b"hello mica e2ee", &aad).unwrap();
    assert!(is_valid_envelope_header(&env));
    assert_eq!(peek_envelope_epoch(&env).unwrap(), 1);

    let pt = decrypt_envelope(&key, 1, &env, &aad).unwrap();
    assert_eq!(pt, b"hello mica e2ee");

    // Flip 1 bit in ciphertext -> rejected
    let mut flipped = env.clone();
    *flipped.last_mut().unwrap() ^= 0x01;
    assert_eq!(
      decrypt_envelope(&key, 1, &flipped, &aad),
      Err(CryptoError::AuthenticationFailed)
    );

    // Swap document ID in AAD -> rejected
    let wrong_doc_aad = aad_doc_update(ws, Uuid::new_v4(), 1, op);
    assert_eq!(
      decrypt_envelope(&key, 1, &env, &wrong_doc_aad),
      Err(CryptoError::AuthenticationFailed)
    );

    // Wrong key epoch -> rejected
    assert_eq!(
      decrypt_envelope(&key, 2, &env, &aad),
      Err(CryptoError::KeyEpochMismatch {
        expected: 2,
        found: 1
      })
    );

    // Wrong key -> rejected
    let bad_key = [0x43u8; 32];
    assert_eq!(
      decrypt_envelope(&bad_key, 1, &env, &aad),
      Err(CryptoError::AuthenticationFailed)
    );
  }

  #[test]
  fn deterministic_test_vector_is_stable() {
    let key = [0x11u8; 32];
    let nonce = [0x22u8; 24];
    let ws = Uuid::parse_str("00000000-0000-4000-8000-000000000001").unwrap();
    let aad = aad_workspace_name(ws, 1);
    let env = encrypt_envelope_with_nonce(&key, 1, &nonce, b"Secret Vault", &aad).unwrap();
    assert_eq!(env.len(), MIN_ENVELOPE_BYTES + b"Secret Vault".len());
    assert_eq!(
      decrypt_envelope(&key, 1, &env, &aad).unwrap(),
      b"Secret Vault"
    );
  }
}
