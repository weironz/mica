//! 256-bit Crockford Base32 Recovery Code (with 16-bit CRC checksum) and
//! Argon2id `WMK` wrapping (Option A — supports future recovery-code rotation
//! without re-encrypting workspace documents).

use argon2::{Algorithm, Argon2, Params, Version};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::{
  CryptoError, WorkspaceMasterKey,
  envelope::{aad_recovery_wrap, decrypt_envelope, encrypt_envelope},
};

const CROCKFORD_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Production Argon2id defaults: 64 MiB memory, 3 iterations, 1 lane.
pub const DEFAULT_ARGON2_M_KIB: u32 = 65_536;
pub const DEFAULT_ARGON2_T_COST: u32 = 3;
pub const DEFAULT_ARGON2_P_COST: u32 = 1;

/// Hard minimum KDF floor accepted on unwrap (prevents malicious server KDF downgrade).
const MIN_ARGON2_M_KIB: u32 = 8_192;
const MIN_ARGON2_T_COST: u32 = 1;

/// Stored JSON metadata (`workspaces.e2ee_recovery_kdf`) describing how
/// `e2ee_recovery_wrap` was derived from the user's recovery code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryKdfParams {
  pub alg: String,
  pub m_kib: u32,
  pub t_cost: u32,
  pub p_cost: u32,
  pub salt_b64: String,
}

impl RecoveryKdfParams {
  /// Generate standard production Argon2id parameters with a fresh 16-byte CSPRNG salt.
  pub fn standard() -> Self {
    let mut salt = [0u8; 16];
    OsRng.fill_bytes(&mut salt);
    Self {
      alg: "argon2id".to_string(),
      m_kib: DEFAULT_ARGON2_M_KIB,
      t_cost: DEFAULT_ARGON2_T_COST,
      p_cost: DEFAULT_ARGON2_P_COST,
      salt_b64: STANDARD.encode(salt),
    }
  }

  /// Fast Argon2id parameters for unit/integration tests (`8 MiB, t=1, p=1`).
  pub fn fast_for_test() -> Self {
    let mut salt = [0u8; 16];
    OsRng.fill_bytes(&mut salt);
    Self {
      alg: "argon2id".to_string(),
      m_kib: MIN_ARGON2_M_KIB,
      t_cost: MIN_ARGON2_T_COST,
      p_cost: 1,
      salt_b64: STANDARD.encode(salt),
    }
  }

  pub(crate) fn derive_wrap_key(
    &self,
    code: &RecoveryCode,
  ) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
    if self.alg != "argon2id" {
      return Err(CryptoError::InvalidKdfParams(format!(
        "unsupported KDF algorithm: {}",
        self.alg
      )));
    }
    if self.m_kib < MIN_ARGON2_M_KIB || self.m_kib > 524_288 {
      return Err(CryptoError::InvalidKdfParams(format!(
        "m_kib out of safe bounds: {}",
        self.m_kib
      )));
    }
    if self.t_cost < MIN_ARGON2_T_COST || self.t_cost > 16 {
      return Err(CryptoError::InvalidKdfParams(format!(
        "t_cost out of safe bounds: {}",
        self.t_cost
      )));
    }
    if self.p_cost == 0 || self.p_cost > 8 {
      return Err(CryptoError::InvalidKdfParams(format!(
        "p_cost out of safe bounds: {}",
        self.p_cost
      )));
    }
    let salt = STANDARD
      .decode(&self.salt_b64)
      .map_err(|_| CryptoError::InvalidKdfParams("invalid base64 salt".into()))?;
    if salt.len() < 16 {
      return Err(CryptoError::InvalidKdfParams(
        "salt must be at least 16 bytes".into(),
      ));
    }

    let params = Params::new(self.m_kib, self.t_cost, self.p_cost, Some(32))
      .map_err(|e| CryptoError::InvalidKdfParams(e.to_string()))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut out = Zeroizing::new([0u8; 32]);
    argon2
      .hash_password_into(&code.0, &salt, out.as_mut())
      .map_err(|e| CryptoError::InvalidKdfParams(e.to_string()))?;
    Ok(out)
  }
}

/// 256-bit human-backupable recovery code, encoded in Crockford Base32 with a
/// 16-bit CRC-CCITT checksum formatted as hyphenated 5-char groups
/// (`XXXXX-XXXXX-XXXXX-...`, 55 chars + 10 hyphens).
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct RecoveryCode([u8; 32]);

impl std::fmt::Debug for RecoveryCode {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.write_str("RecoveryCode([REDACTED])")
  }
}

impl RecoveryCode {
  /// Generate a fresh 256-bit recovery code from CSPRNG.
  pub fn generate() -> Self {
    let mut raw = [0u8; 32];
    OsRng.fill_bytes(&mut raw);
    Self(raw)
  }

  /// Format as uppercase Crockford Base32 grouped in 5-character blocks separated by `-`.
  pub fn to_formatted_string(&self) -> String {
    let mut payload = [0u8; 34];
    payload[..32].copy_from_slice(&self.0);
    let crc = crc16_ccitt(&self.0);
    payload[32..34].copy_from_slice(&crc.to_be_bytes());

    let encoded = encode_crockford(&payload);
    let mut out = String::with_capacity(encoded.len() + encoded.len() / 5);
    for (i, ch) in encoded.chars().enumerate() {
      if i > 0 && i % 5 == 0 {
        out.push('-');
      }
      out.push(ch);
    }
    out
  }

  /// Parse a user-typed recovery code (ignores spaces/hyphens, case-insensitive,
  /// maps `O->0`, `I/L->1`, and validates the 16-bit CRC checksum).
  pub fn parse(input: &str) -> Result<Self, CryptoError> {
    let decoded = decode_crockford(input)?;
    if decoded.len() != 34 {
      return Err(CryptoError::InvalidRecoveryCode);
    }
    let mut raw = [0u8; 32];
    raw.copy_from_slice(&decoded[..32]);
    let expected_crc = u16::from_be_bytes([decoded[32], decoded[33]]);
    if crc16_ccitt(&raw) != expected_crc {
      return Err(CryptoError::InvalidRecoveryCode);
    }
    Ok(Self(raw))
  }
}

/// Wrap `wmk` with the user's recovery code via Argon2id + `XChaCha20-Poly1305`.
pub fn wrap_wmk_with_recovery(
  wmk: &WorkspaceMasterKey,
  ws_id: Uuid,
  key_epoch: u32,
  code: &RecoveryCode,
  params: &RecoveryKdfParams,
) -> Result<Vec<u8>, CryptoError> {
  let rwk = params.derive_wrap_key(code)?;
  let aad = aad_recovery_wrap(ws_id, key_epoch);
  encrypt_envelope(&rwk, key_epoch, wmk.as_bytes(), &aad)
}

/// Unwrap `wmk` from `workspaces.e2ee_recovery_wrap` using the user's recovery
/// code and verify against `workspaces.e2ee_kcv`.
pub fn unwrap_wmk_with_recovery(
  wrapped: &[u8],
  ws_id: Uuid,
  key_epoch: u32,
  expected_kcv: &[u8],
  code: &RecoveryCode,
  params: &RecoveryKdfParams,
) -> Result<WorkspaceMasterKey, CryptoError> {
  let rwk = params.derive_wrap_key(code)?;
  let aad = aad_recovery_wrap(ws_id, key_epoch);
  let raw = decrypt_envelope(&rwk, key_epoch, wrapped, &aad)?;
  let wmk = WorkspaceMasterKey::from_slice(&raw)?;
  wmk.verify_kcv(ws_id, expected_kcv)?;
  Ok(wmk)
}

fn crc16_ccitt(bytes: &[u8]) -> u16 {
  let mut crc: u16 = 0xFFFF;
  for &b in bytes {
    crc ^= (b as u16) << 8;
    for _ in 0..8 {
      if (crc & 0x8000) != 0 {
        crc = (crc << 1) ^ 0x1021;
      } else {
        crc <<= 1;
      }
    }
  }
  crc
}

fn encode_crockford(data: &[u8]) -> String {
  let mut out = String::with_capacity((data.len() * 8).div_ceil(5));
  let mut acc: u32 = 0;
  let mut bits: u32 = 0;
  for &byte in data {
    acc = (acc << 8) | (byte as u32);
    bits += 8;
    while bits >= 5 {
      bits -= 5;
      let idx = ((acc >> bits) & 0x1F) as usize;
      out.push(CROCKFORD_ALPHABET[idx] as char);
    }
  }
  if bits > 0 {
    let idx = ((acc << (5 - bits)) & 0x1F) as usize;
    out.push(CROCKFORD_ALPHABET[idx] as char);
  }
  out
}

fn decode_crockford(input: &str) -> Result<Vec<u8>, CryptoError> {
  let mut vals = Vec::with_capacity(64);
  for ch in input.chars() {
    if ch == '-' || ch.is_whitespace() {
      continue;
    }
    let mapped = match ch.to_ascii_uppercase() {
      'O' => '0',
      'I' | 'L' => '1',
      c => c,
    };
    let pos = CROCKFORD_ALPHABET
      .iter()
      .position(|&c| c as char == mapped)
      .ok_or(CryptoError::InvalidRecoveryCode)?;
    vals.push(pos as u8);
  }
  // 34 bytes = 272 bits -> ceil(272 / 5) = 55 Base32 chars (3 trailing zero pad bits).
  if vals.len() != 55 {
    return Err(CryptoError::InvalidRecoveryCode);
  }
  let mut out = Vec::with_capacity(34);
  let mut acc: u32 = 0;
  let mut bits: u32 = 0;
  for v in vals {
    acc = (acc << 5) | (v as u32);
    bits += 5;
    if bits >= 8 {
      bits -= 8;
      out.push(((acc >> bits) & 0xFF) as u8);
    }
  }
  // Ensure leftover padding bits are zero.
  if bits > 0 && (acc & ((1 << bits) - 1)) != 0 {
    return Err(CryptoError::InvalidRecoveryCode);
  }
  Ok(out)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn recovery_code_formatting_lookalikes_and_checksum() {
    let code = RecoveryCode::generate();
    let formatted = code.to_formatted_string();
    assert_eq!(formatted.replace('-', "").len(), 55);

    // Lowercase + spaces + O/I/L lookalikes still parse identically
    let messy = formatted
      .to_lowercase()
      .replace('-', " ")
      .replace('0', "o")
      .replace('1', "l");
    let parsed = RecoveryCode::parse(&messy).unwrap();
    assert_eq!(parsed.0, code.0);

    // Single character typo is caught immediately by CRC-16 checksum
    let mut chars: Vec<char> = formatted.chars().collect();
    chars[0] = if chars[0] == 'A' { 'B' } else { 'A' };
    let typo: String = chars.into_iter().collect();
    assert_eq!(
      RecoveryCode::parse(&typo).unwrap_err(),
      CryptoError::InvalidRecoveryCode
    );
  }

  #[test]
  fn recovery_wrap_and_unwrap_round_trip_and_rotation() {
    let ws = Uuid::new_v4();
    let wmk = WorkspaceMasterKey::generate();
    let kcv = wmk.kcv(ws);
    let code1 = RecoveryCode::generate();
    let params1 = RecoveryKdfParams::fast_for_test();

    let wrapped1 = wrap_wmk_with_recovery(&wmk, ws, 1, &code1, &params1).unwrap();
    let recovered = unwrap_wmk_with_recovery(&wrapped1, ws, 1, &kcv, &code1, &params1).unwrap();
    assert_eq!(recovered.as_bytes(), wmk.as_bytes());

    // Wrong recovery code fails authentication
    let wrong_code = RecoveryCode::generate();
    assert_eq!(
      unwrap_wmk_with_recovery(&wrapped1, ws, 1, &kcv, &wrong_code, &params1).unwrap_err(),
      CryptoError::AuthenticationFailed
    );

    // Recovery code rotation wraps the SAME WMK without touching any workspace documents!
    let code2 = RecoveryCode::generate();
    let params2 = RecoveryKdfParams::fast_for_test();
    let wrapped2 = wrap_wmk_with_recovery(&wmk, ws, 1, &code2, &params2).unwrap();
    let recovered2 = unwrap_wmk_with_recovery(&wrapped2, ws, 1, &kcv, &code2, &params2).unwrap();
    assert_eq!(recovered2.as_bytes(), wmk.as_bytes());

    // Downgraded KDF parameters from a malicious server are rejected
    let mut weak = params1.clone();
    weak.m_kib = 512;
    assert!(matches!(
      unwrap_wmk_with_recovery(&wrapped1, ws, 1, &kcv, &code1, &weak),
      Err(CryptoError::InvalidKdfParams(_))
    ));
  }
}
