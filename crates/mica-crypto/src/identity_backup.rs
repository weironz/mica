//! Account backup code: the member identity's private key sealed with a
//! generated 256-bit code, so a device with no storage of its own (a browser)
//! can bring the same identity back instead of making a new one each session.

use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
  CryptoError, MemberIdentityKeypair, MemberPublicKeyBundle, RecoveryCode, RecoveryKdfParams,
  envelope::{aad_identity_backup, decrypt_envelope, encrypt_envelope},
};

/// The backup is not tied to a workspace epoch; the envelope format needs one.
const BACKUP_EPOCH: u32 = 1;

/// Seal `identity` with the user's account backup code.
pub fn seal_identity_backup(
  user_id: Uuid,
  identity: &MemberIdentityKeypair,
  code: &RecoveryCode,
  params: &RecoveryKdfParams,
) -> Result<Vec<u8>, CryptoError> {
  let key = params.derive_wrap_key(code)?;
  let aad = aad_identity_backup(user_id, identity.public_bundle());
  encrypt_envelope(&key, BACKUP_EPOCH, &identity.to_raw_bytes(), &aad)
}

/// Open a backup and check it holds the private half of `expected`, the public
/// key registered for the account.
pub fn open_identity_backup(
  user_id: Uuid,
  expected: &MemberPublicKeyBundle,
  sealed: &[u8],
  code: &RecoveryCode,
  params: &RecoveryKdfParams,
) -> Result<MemberIdentityKeypair, CryptoError> {
  let key = params.derive_wrap_key(code)?;
  let aad = aad_identity_backup(user_id, expected);
  let raw = Zeroizing::new(decrypt_envelope(&key, BACKUP_EPOCH, sealed, &aad)?);
  let identity = MemberIdentityKeypair::from_raw_bytes(&raw)?;
  if identity.public_bundle() != expected {
    return Err(CryptoError::KeyCheckFailed);
  }
  Ok(identity)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn only_the_right_code_user_and_key_open_a_backup() {
    let user = Uuid::new_v4();
    let identity = MemberIdentityKeypair::generate();
    let code = RecoveryCode::generate();
    let params = RecoveryKdfParams::fast_for_test();
    let sealed = seal_identity_backup(user, &identity, &code, &params).unwrap();
    let public = identity.public_bundle();

    let typed = RecoveryCode::parse(&code.to_formatted_string().to_lowercase()).unwrap();
    let restored = open_identity_backup(user, public, &sealed, &typed, &params).unwrap();
    assert_eq!(restored.to_secret_bytes(), identity.to_secret_bytes());

    let wrong = RecoveryCode::generate();
    assert!(open_identity_backup(user, public, &sealed, &wrong, &params).is_err());
    assert!(open_identity_backup(Uuid::new_v4(), public, &sealed, &code, &params).is_err());
    let other = MemberIdentityKeypair::generate();
    assert!(open_identity_backup(user, other.public_bundle(), &sealed, &code, &params).is_err());
  }
}
