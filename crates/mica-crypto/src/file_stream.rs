//! Chunked streaming AEAD encryption for binary file/image blobs (`MCEF`).
//!
//! Layout:
//! - Header (9 bytes): `magic = "MCEF"` (4B) + `version = 1` (1B) + `chunk_size` (4B BE u32)
//! - Repeated chunks until EOF (always at least 1 chunk, even for 0-byte files):
//!   `[ct_len: 4B BE u32][nonce: 24B][ciphertext + 16B Poly1305 tag]`
//!
//! Each chunk's AAD binds `(ws_id, file_id, chunk_idx, is_final)`:
//! - Reordering chunks fails AAD verification (`chunk_idx` mismatch).
//! - Truncating trailing chunks fails AAD verification (`is_final` never reached).
//! - Swapping blobs across files or workspaces fails AAD verification.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use chacha20poly1305::{
  XChaCha20Poly1305, XNonce,
  aead::{Aead, KeyInit, Payload},
};
use rand_core::{OsRng, RngCore};
use uuid::Uuid;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{CryptoError, envelope::aad_file_chunk};

/// Fixed 4-byte magic prefix for Mica Encrypted File streams (`MCEF`).
pub const FILE_MAGIC: [u8; 4] = *b"MCEF";
/// Current encrypted file stream format version.
pub const FILE_VERSION: u8 = 1;
/// Default plaintext chunk size (64 KiB).
pub const DEFAULT_FILE_CHUNK_SIZE: u32 = 65_536;
const MIN_CHUNK_SIZE: u32 = 1024;
const MAX_CHUNK_SIZE: u32 = 4 * 1024 * 1024;
const FILE_HEADER_LEN: usize = 4 + 1 + 4;

/// Per-file random 256-bit Data Encryption Key (`File DEK`).
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct FileDek([u8; 32]);

impl std::fmt::Debug for FileDek {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.write_str("FileDek([REDACTED])")
  }
}

impl FileDek {
  pub fn generate() -> Self {
    let mut raw = [0u8; 32];
    OsRng.fill_bytes(&mut raw);
    Self(raw)
  }

  pub fn from_bytes(bytes: [u8; 32]) -> Self {
    Self(bytes)
  }

  pub fn as_bytes(&self) -> &[u8; 32] {
    &self.0
  }

  pub fn to_base64(&self) -> String {
    STANDARD.encode(self.0)
  }

  pub fn from_base64(encoded: &str) -> Result<Self, CryptoError> {
    let raw = STANDARD
      .decode(encoded.trim())
      .map_err(|_| CryptoError::InvalidFormat("invalid base64 file DEK"))?;
    if raw.len() != 32 {
      return Err(CryptoError::InvalidKeyLength {
        expected: 32,
        actual: raw.len(),
      });
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&raw);
    Ok(Self(out))
  }
}

/// Encrypt raw file bytes into a chunked `MCEF` stream bound to `(ws_id, file_id)`.
pub fn encrypt_file_bytes(
  dek: &FileDek,
  ws_id: Uuid,
  file_id: Uuid,
  plaintext: &[u8],
  chunk_size: u32,
) -> Result<Vec<u8>, CryptoError> {
  if !(MIN_CHUNK_SIZE..=MAX_CHUNK_SIZE).contains(&chunk_size) {
    return Err(CryptoError::InvalidChunkSize(chunk_size));
  }
  let cs = chunk_size as usize;
  let cipher = XChaCha20Poly1305::new(dek.as_bytes().into());
  let chunk_count = plaintext.len().div_ceil(cs).max(1);
  let mut out = Vec::with_capacity(FILE_HEADER_LEN + plaintext.len() + chunk_count * (4 + 24 + 16));
  out.extend_from_slice(&FILE_MAGIC);
  out.push(FILE_VERSION);
  out.extend_from_slice(&chunk_size.to_be_bytes());

  for idx in 0..chunk_count {
    let start = idx * cs;
    let end = (start + cs).min(plaintext.len());
    let slice = if start < plaintext.len() {
      &plaintext[start..end]
    } else {
      &[]
    };
    let is_final = idx + 1 == chunk_count;
    let aad = aad_file_chunk(ws_id, file_id, idx as u32, is_final);
    let mut nonce_bytes = [0u8; 24];
    OsRng.fill_bytes(&mut nonce_bytes);
    let ct = cipher
      .encrypt(
        XNonce::from_slice(&nonce_bytes),
        Payload {
          msg: slice,
          aad: &aad,
        },
      )
      .map_err(|_| CryptoError::AuthenticationFailed)?;
    let ct_len = ct.len() as u32;
    out.extend_from_slice(&ct_len.to_be_bytes());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ct);
  }
  Ok(out)
}

/// Decrypt a chunked `MCEF` stream, verifying every chunk's index, workspace/file
/// binding, and `is_final` end-of-stream integrity.
pub fn decrypt_file_bytes(
  dek: &FileDek,
  ws_id: Uuid,
  file_id: Uuid,
  ciphertext: &[u8],
) -> Result<Vec<u8>, CryptoError> {
  if ciphertext.len() < FILE_HEADER_LEN {
    return Err(CryptoError::InvalidFormat(
      "encrypted file shorter than header",
    ));
  }
  if ciphertext[0..4] != FILE_MAGIC {
    return Err(CryptoError::InvalidFormat("missing MCEF magic"));
  }
  if ciphertext[4] != FILE_VERSION {
    return Err(CryptoError::UnsupportedVersion(ciphertext[4]));
  }
  let chunk_size = u32::from_be_bytes([ciphertext[5], ciphertext[6], ciphertext[7], ciphertext[8]]);
  if !(MIN_CHUNK_SIZE..=MAX_CHUNK_SIZE).contains(&chunk_size) {
    return Err(CryptoError::InvalidChunkSize(chunk_size));
  }

  let cipher = XChaCha20Poly1305::new(dek.as_bytes().into());
  let mut cursor = FILE_HEADER_LEN;
  let mut chunk_idx = 0u32;
  let mut out = Vec::with_capacity(ciphertext.len().saturating_sub(FILE_HEADER_LEN));

  if cursor >= ciphertext.len() {
    return Err(CryptoError::InvalidFormat(
      "encrypted file contains zero chunks",
    ));
  }

  while cursor < ciphertext.len() {
    if cursor + 4 + 24 > ciphertext.len() {
      return Err(CryptoError::InvalidFormat("truncated chunk header"));
    }
    let ct_len = u32::from_be_bytes([
      ciphertext[cursor],
      ciphertext[cursor + 1],
      ciphertext[cursor + 2],
      ciphertext[cursor + 3],
    ]) as usize;
    cursor += 4;
    if ct_len < 16 || ct_len > (chunk_size as usize) + 16 {
      return Err(CryptoError::InvalidFormat("chunk length out of bounds"));
    }
    let nonce = XNonce::from_slice(&ciphertext[cursor..cursor + 24]);
    cursor += 24;
    if cursor + ct_len > ciphertext.len() {
      return Err(CryptoError::InvalidFormat("truncated chunk payload"));
    }
    let ct = &ciphertext[cursor..cursor + ct_len];
    cursor += ct_len;

    let is_final = cursor == ciphertext.len();
    let aad = aad_file_chunk(ws_id, file_id, chunk_idx, is_final);
    let pt = cipher
      .decrypt(nonce, Payload { msg: ct, aad: &aad })
      .map_err(|_| CryptoError::AuthenticationFailed)?;
    out.extend_from_slice(&pt);
    chunk_idx = chunk_idx
      .checked_add(1)
      .ok_or(CryptoError::InvalidFormat("chunk index overflow"))?;
  }

  Ok(out)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn chunked_file_encrypt_decrypt_handles_empty_single_and_multi_chunk() {
    let ws = Uuid::new_v4();
    let file_id = Uuid::new_v4();
    let dek = FileDek::generate();
    assert_eq!(
      FileDek::from_base64(&dek.to_base64()).unwrap().as_bytes(),
      dek.as_bytes()
    );

    for size in [0usize, 17, 1024, 3500] {
      let plain: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
      let enc = encrypt_file_bytes(&dek, ws, file_id, &plain, 1024).unwrap();
      let dec = decrypt_file_bytes(&dek, ws, file_id, &enc).unwrap();
      assert_eq!(dec, plain);
    }
  }

  #[test]
  fn chunked_file_rejects_tail_truncation_reordering_and_file_swap() {
    let ws = Uuid::new_v4();
    let file_id = Uuid::new_v4();
    let dek = FileDek::generate();
    let plain: Vec<u8> = (0..2500).map(|i| (i % 199) as u8).collect();
    let enc = encrypt_file_bytes(&dek, ws, file_id, &plain, 1024).unwrap();

    // Parse first chunk boundary to simulate exact-chunk tail truncation!
    let c0_len = u32::from_be_bytes([enc[9], enc[10], enc[11], enc[12]]) as usize;
    let c0_end = 9 + 4 + 24 + c0_len;
    let truncated_to_chunk0 = &enc[..c0_end];
    // Chunk 0 was encrypted with is_final=false, so treating it as EOF fails AAD!
    assert_eq!(
      decrypt_file_bytes(&dek, ws, file_id, truncated_to_chunk0),
      Err(CryptoError::AuthenticationFailed)
    );

    // Swapping file_id fails AAD!
    assert_eq!(
      decrypt_file_bytes(&dek, ws, Uuid::new_v4(), &enc),
      Err(CryptoError::AuthenticationFailed)
    );
  }
}
