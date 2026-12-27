//! Deciding whether a member's public key is the one a person already approved.
//!
//! Public keys arrive through the server, so a key is only trusted when either a
//! person compared its safety code, or a device holding the workspace key vouched
//! for it with an approval tag. Without this, whoever controls the server could
//! swap in a key of their own and receive the next workspace key.

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{MemberPublicKeyBundle, WorkspaceMasterKey};

/// Length of [`member_key_id`] and [`member_approval_tag`].
pub const MEMBER_KEY_ID_LEN: usize = 32;

/// Fingerprint of a member's public key bundle.
pub fn member_key_id(bundle: &MemberPublicKeyBundle) -> [u8; MEMBER_KEY_ID_LEN] {
  let mut hasher = Sha256::new();
  hasher.update(b"mica-e2ee-v1/member-key-id/");
  hasher.update((bundle.pk_x25519.len() as u32).to_be_bytes());
  hasher.update(&bundle.pk_x25519);
  hasher.update((bundle.pk_mlkem768.len() as u32).to_be_bytes());
  hasher.update(&bundle.pk_mlkem768);
  hasher.finalize().into()
}

/// The fingerprint in a form two people can read to each other: six groups of
/// five digits (about 99 bits), so a matching forgery cannot be searched for.
pub fn member_safety_code(bundle: &MemberPublicKeyBundle) -> String {
  let id = member_key_id(bundle);
  id.as_chunks::<5>()
    .0
    .iter()
    .take(6)
    .map(|chunk| {
      let value = chunk.iter().fold(0u64, |acc, b| (acc << 8) | u64::from(*b));
      format!("{:05}", value % 100_000)
    })
    .collect::<Vec<_>>()
    .join(" ")
}

fn approval_mac(
  wmk: &WorkspaceMasterKey,
  ws_id: Uuid,
  key_epoch: u32,
  user_id: Uuid,
  key_id: &[u8; MEMBER_KEY_ID_LEN],
) -> Hmac<Sha256> {
  let key = wmk.derive_member_approval_key(ws_id, key_epoch);
  let mut mac =
    <Hmac<Sha256> as KeyInit>::new_from_slice(key.as_bytes()).expect("HMAC accepts 32-byte keys");
  mac.update(user_id.as_bytes());
  mac.update(key_id);
  mac
}

/// Proof that a holder of the workspace key approved `key_id` for `user_id`.
pub fn member_approval_tag(
  wmk: &WorkspaceMasterKey,
  ws_id: Uuid,
  key_epoch: u32,
  user_id: Uuid,
  key_id: &[u8; MEMBER_KEY_ID_LEN],
) -> [u8; 32] {
  approval_mac(wmk, ws_id, key_epoch, user_id, key_id)
    .finalize()
    .into_bytes()
    .into()
}

/// Constant-time check of a stored [`member_approval_tag`].
pub fn verify_member_approval_tag(
  wmk: &WorkspaceMasterKey,
  ws_id: Uuid,
  key_epoch: u32,
  user_id: Uuid,
  key_id: &[u8; MEMBER_KEY_ID_LEN],
  tag: &[u8],
) -> bool {
  approval_mac(wmk, ws_id, key_epoch, user_id, key_id)
    .verify_slice(tag)
    .is_ok()
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::MemberIdentityKeypair;

  #[test]
  fn approval_covers_exactly_one_key_user_workspace_and_epoch() {
    let (ws, user) = (Uuid::new_v4(), Uuid::new_v4());
    let wmk = WorkspaceMasterKey::generate();
    let id = member_key_id(MemberIdentityKeypair::generate().public_bundle());
    let other = member_key_id(MemberIdentityKeypair::generate().public_bundle());
    let tag = member_approval_tag(&wmk, ws, 2, user, &id);

    assert!(verify_member_approval_tag(&wmk, ws, 2, user, &id, &tag));
    assert!(!verify_member_approval_tag(&wmk, ws, 2, user, &other, &tag));
    assert!(!verify_member_approval_tag(
      &wmk,
      ws,
      2,
      Uuid::new_v4(),
      &id,
      &tag
    ));
    assert!(!verify_member_approval_tag(
      &wmk,
      Uuid::new_v4(),
      2,
      user,
      &id,
      &tag
    ));
    assert!(!verify_member_approval_tag(&wmk, ws, 3, user, &id, &tag));
    let unrelated = WorkspaceMasterKey::generate();
    assert!(!verify_member_approval_tag(
      &unrelated, ws, 2, user, &id, &tag
    ));
    assert!(!verify_member_approval_tag(&wmk, ws, 2, user, &id, &[]));
  }

  #[test]
  fn safety_code_is_six_groups_of_five_digits_and_follows_the_key() {
    let (a, b) = (
      MemberIdentityKeypair::generate(),
      MemberIdentityKeypair::generate(),
    );
    let code = member_safety_code(a.public_bundle());
    let groups: Vec<_> = code.split(' ').collect();
    assert_eq!(groups.len(), 6);
    assert!(
      groups
        .iter()
        .all(|g| g.len() == 5 && g.chars().all(|c| c.is_ascii_digit()))
    );
    assert_eq!(code, member_safety_code(a.public_bundle()));
    assert_ne!(code, member_safety_code(b.public_bundle()));
  }
}
