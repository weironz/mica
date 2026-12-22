//! Key chain across epochs: each rotation seals the outgoing `WMK` under the
//! new one, so whoever unlocks the current epoch can walk back to every earlier
//! one.
//!
//! Rotation never re-encrypts what is already stored. Without the chain, a new
//! device that unlocks with the recovery code or by pairing receives only the
//! current key and cannot read anything written before the last rotation.

use uuid::Uuid;

use crate::{
  CryptoError, WorkspaceMasterKey,
  envelope::{
    AEAD_TAG_LEN, ENVELOPE_HEADER_LEN, aad_epoch_link, decrypt_envelope, encrypt_envelope,
  },
};

/// Exact size of one sealed link (header + 32-byte key + AEAD tag).
pub const EPOCH_LINK_LEN: usize = ENVELOPE_HEADER_LEN + 32 + AEAD_TAG_LEN;

/// Seal the key of `key_epoch - 1` under the key of `key_epoch`.
pub fn seal_epoch_link(
  ws_id: Uuid,
  key_epoch: u32,
  wmk: &WorkspaceMasterKey,
  previous: &WorkspaceMasterKey,
) -> Result<Vec<u8>, CryptoError> {
  if key_epoch < 2 {
    return Err(CryptoError::InvalidFormat(
      "an epoch link needs a predecessor",
    ));
  }
  let key = wmk.derive_epoch_link_key(ws_id, key_epoch);
  encrypt_envelope(
    key.as_bytes(),
    key_epoch,
    previous.as_bytes(),
    &aad_epoch_link(ws_id, key_epoch),
  )
}

/// Recover the key of `key_epoch - 1` with the key of `key_epoch`.
pub fn open_epoch_link(
  ws_id: Uuid,
  key_epoch: u32,
  wmk: &WorkspaceMasterKey,
  link: &[u8],
) -> Result<WorkspaceMasterKey, CryptoError> {
  let key = wmk.derive_epoch_link_key(ws_id, key_epoch);
  let raw = decrypt_envelope(
    key.as_bytes(),
    key_epoch,
    link,
    &aad_epoch_link(ws_id, key_epoch),
  )?;
  WorkspaceMasterKey::from_slice(&raw)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_link_opens_only_with_its_own_key_workspace_and_epoch() {
    let ws = Uuid::new_v4();
    let (old, new) = (
      WorkspaceMasterKey::generate(),
      WorkspaceMasterKey::generate(),
    );
    let link = seal_epoch_link(ws, 2, &new, &old).unwrap();
    assert_eq!(link.len(), EPOCH_LINK_LEN);
    assert_eq!(
      open_epoch_link(ws, 2, &new, &link).unwrap().as_bytes(),
      old.as_bytes()
    );

    assert!(open_epoch_link(ws, 2, &old, &link).is_err());
    assert!(open_epoch_link(Uuid::new_v4(), 2, &new, &link).is_err());
    assert!(open_epoch_link(ws, 3, &new, &link).is_err());
    let mut tampered = link.clone();
    tampered[40] ^= 1;
    assert!(open_epoch_link(ws, 2, &new, &tampered).is_err());
    assert!(seal_epoch_link(ws, 1, &new, &old).is_err());
  }
}
