//! Whole-journey tests of key continuity: several devices, a stand-in for what
//! the server stores, and rotations in between.

use chrono::Utc;
use mica_api_types::e2ee::{
  E2eeMemberKeyStatus, E2eeMemberWrapRecord, E2eeMyWrapsResponse, E2eeUserIdentityResponse,
  GrantE2eeMemberWrapRequest, PairingRecord, RegisterE2eeIdentityRequest, RotateE2eeEpochRequest,
};

use super::tests::SharedPersistence;
use super::*;

const ORIGIN: &str = "https://mica.test::u1";

fn kdf() -> RecoveryKdfParams {
  RecoveryKdfParams::fast_for_test()
}

/// What the server keeps for one workspace.
struct Server {
  info: E2eeWorkspaceKeyInfo,
  wraps: Vec<E2eeMemberWrapRecord>,
}

impl Server {
  fn create(owner: &E2eeKeyManager) -> (Self, String) {
    let (req, code, wmk) =
      E2eeKeyManager::prepare_create_workspace("机密库", true, &kdf()).unwrap();
    owner
      .install_key(ORIGIN, req.workspace_id, 1, wmk, true)
      .unwrap();
    let info = E2eeWorkspaceKeyInfo {
      workspace_id: req.workspace_id,
      encryption_mode: "e2ee_v1".into(),
      key_epoch: 1,
      kcv_b64: req.kcv_b64,
      recovery_wrap_b64: req.recovery_wrap_b64,
      recovery_kdf: req.recovery_kdf,
      encrypted_name_b64: req.encrypted_name_b64,
      allow_web_unlock: true,
      epoch_links: vec![],
    };
    let wraps = vec![];
    (Self { info, wraps }, code.to_formatted_string())
  }

  fn ws(&self) -> Uuid {
    self.info.workspace_id
  }

  fn grant(&mut self, user_id: Uuid, req: GrantE2eeMemberWrapRequest) {
    self
      .wraps
      .retain(|w| w.user_id != user_id || w.key_epoch != req.key_epoch);
    self.wraps.push(E2eeMemberWrapRecord {
      workspace_id: self.ws(),
      user_id,
      key_epoch: req.key_epoch,
      granter_user_id: user_id,
      ephemeral_pk_x25519_b64: req.ephemeral_pk_x25519_b64,
      ct_kem_b64: req.ct_kem_b64,
      wrapped_wmk_b64: req.wrapped_wmk_b64,
      recipient_key_id_b64: req.recipient_key_id_b64,
      approval_tag_b64: req.approval_tag_b64,
      created_at: Utc::now(),
    });
  }

  fn my_wraps(&self, user_id: Uuid) -> E2eeMyWrapsResponse {
    E2eeMyWrapsResponse {
      workspace_id: self.ws(),
      current_epoch: self.info.key_epoch,
      kcv_b64: self.info.kcv_b64.clone(),
      wraps: self
        .wraps
        .iter()
        .filter(|w| w.user_id == user_id)
        .cloned()
        .collect(),
      epoch_links: self.info.epoch_links.clone(),
    }
  }

  /// The member as the server lists them: whatever key is registered now, next to
  /// what the current wrap says.
  fn member(&self, user_id: Uuid, registered: &MemberIdentityKeypair) -> E2eeMemberKeyStatus {
    let mine: Vec<_> = self.wraps.iter().filter(|w| w.user_id == user_id).collect();
    let current = mine.iter().find(|w| w.key_epoch == self.info.key_epoch);
    E2eeMemberKeyStatus {
      user_id,
      email: String::new(),
      display_name: String::new(),
      role: "editor".into(),
      has_identity_key: true,
      pk_x25519_b64: Some(STANDARD.encode(&registered.public_bundle().pk_x25519)),
      pk_mlkem_b64: Some(STANDARD.encode(&registered.public_bundle().pk_mlkem768)),
      has_current_epoch_wrap: current.is_some(),
      wrapped_epoch: mine.iter().map(|w| w.key_epoch).max(),
      recipient_key_id_b64: current.and_then(|w| w.recipient_key_id_b64.clone()),
      approval_tag_b64: current.and_then(|w| w.approval_tag_b64.clone()),
    }
  }

  fn rotate(&mut self, req: RotateE2eeEpochRequest) {
    assert_eq!(self.info.key_epoch, req.expected_current_epoch);
    self.info = E2eeKeyManager::key_info_after_rotation(self.info.clone(), &req);
    for w in req.member_wraps {
      self.grant(
        w.user_id,
        GrantE2eeMemberWrapRequest {
          key_epoch: req.expected_current_epoch + 1,
          ephemeral_pk_x25519_b64: w.ephemeral_pk_x25519_b64,
          ct_kem_b64: w.ct_kem_b64,
          wrapped_wmk_b64: w.wrapped_wmk_b64,
          recipient_key_id_b64: w.recipient_key_id_b64,
          approval_tag_b64: w.approval_tag_b64,
        },
      );
    }
  }
}

/// Rotate for `members` and return the new recovery code.
fn rotate(server: &mut Server, owner: &E2eeKeyManager, members: &[E2eeMemberKeyStatus]) -> String {
  let recipients = owner
    .rotation_recipients(ORIGIN, server.ws(), None, members, None)
    .unwrap();
  assert_eq!(recipients.needs_review, vec![]);
  let (req, code, wmk, epoch) = owner
    .prepare_rotate_epoch_request(
      ORIGIN,
      server.ws(),
      "机密库",
      None,
      &recipients.approved,
      kdf(),
    )
    .unwrap();
  assert!(!E2eeKeyManager::rotation_took_effect(&req, &server.info));
  server.rotate(req.clone());
  assert!(E2eeKeyManager::rotation_took_effect(&req, &server.info));
  owner
    .install_key(ORIGIN, server.ws(), epoch, wmk, true)
    .unwrap();
  code.to_formatted_string()
}

fn title(km: &E2eeKeyManager, ws: Uuid, view: Uuid, sealed: &str) -> Option<String> {
  let meta = km.decrypt_view_meta(ORIGIN, ws, view, sealed).ok()?;
  Some(meta.name)
}

/// Run the exchange between two devices up to the point where both show a code.
fn pair(
  server: &Server,
  trusted: &E2eeKeyManager,
  user: Uuid,
  new: &E2eeKeyManager,
) -> Option<MemberIdentityKeypair> {
  let (mut session, start) = E2eeKeyManager::start_pairing(server.ws(), true);
  let mut record = PairingRecord {
    pairing_id: Uuid::new_v4(),
    workspace_id: server.ws(),
    status: "pending".into(),
    new_pk_x25519_b64: start.new_pk_x25519_b64,
    new_pk_mlkem_b64: start.new_pk_mlkem_b64,
    commitment_b64: start.commitment_b64,
    wants_identity: start.wants_identity,
    old_pk_x25519_b64: None,
    old_nonce_b64: None,
    new_nonce_b64: None,
    ct_kem_b64: None,
    wrapped_wmk_b64: None,
    wrapped_identity_b64: None,
    created_at: Utc::now(),
    expires_at: Utc::now(),
  };
  assert!(
    E2eeKeyManager::accept_pairing_challenge(&mut session, &record)
      .unwrap()
      .is_none()
  );
  let (mut approver, challenge) = E2eeKeyManager::challenge_pairing(&record).unwrap();
  assert!(
    E2eeKeyManager::verify_pairing_reveal(&mut approver, &record)
      .unwrap()
      .is_none()
  );
  record.old_pk_x25519_b64 = Some(challenge.old_pk_x25519_b64);
  record.old_nonce_b64 = Some(challenge.old_nonce_b64);
  let (reveal, new_code) = E2eeKeyManager::accept_pairing_challenge(&mut session, &record)
    .unwrap()
    .unwrap();
  record.new_nonce_b64 = Some(reveal.new_nonce_b64);
  let trusted_code = E2eeKeyManager::verify_pairing_reveal(&mut approver, &record)
    .unwrap()
    .unwrap();
  assert_eq!(new_code, trusted_code);

  let approval = trusted
    .approve_pairing(ORIGIN, Some(user), &approver, &record)
    .unwrap();
  record.ct_kem_b64 = Some(approval.ct_kem_b64);
  record.wrapped_wmk_b64 = Some(approval.wrapped_wmk_b64);
  record.wrapped_identity_b64 = approval.wrapped_identity_b64;
  let (name, identity) = new
    .finish_pairing(ORIGIN, session, &record, &server.info, false)
    .unwrap();
  assert_eq!(name, "机密库");
  identity
}

#[test]
fn every_way_of_unlocking_a_new_device_opens_what_was_written_before_two_rotations() {
  let owner = E2eeKeyManager::in_memory();
  let (mut server, _) = Server::create(&owner);
  let ws = server.ws();
  let view = Uuid::new_v4();
  let old_title = owner
    .encrypt_view_meta(ORIGIN, ws, view, "第一版", None)
    .unwrap();

  // A member who joins only now, so no wrap of theirs covers epoch 1.
  let mut code = String::new();
  let member = Uuid::new_v4();
  let member_identity = MemberIdentityKeypair::generate();
  for _ in 0..2 {
    code = rotate(&mut server, &owner, &[]);
  }
  let grant = owner
    .prepare_member_wrap_request(ORIGIN, ws, member, member_identity.public_bundle())
    .unwrap();
  server.grant(member, grant);

  let by_code = E2eeKeyManager::in_memory();
  by_code
    .unlock_with_recovery_code(ORIGIN, &server.info, &code, false)
    .unwrap();
  let by_wrap = E2eeKeyManager::in_memory();
  let my_wraps = server.my_wraps(member);
  by_wrap
    .unlock_with_member_wraps(ORIGIN, member, Some(&member_identity), &my_wraps, false)
    .unwrap();
  let by_pairing = E2eeKeyManager::in_memory();
  pair(&server, &by_code, member, &by_pairing);

  for km in [&by_code, &by_wrap, &by_pairing] {
    assert_eq!(km.get_key(ORIGIN, ws).unwrap().0, 3);
    assert_eq!(
      title(km, ws, view, &old_title).as_deref(),
      Some("第一版"),
      "a new device must read content older than the last rotation"
    );
  }
}

#[test]
fn a_broken_link_hides_only_what_is_older_and_a_holder_repairs_it() {
  let owner = E2eeKeyManager::in_memory();
  let (mut server, _) = Server::create(&owner);
  let ws = server.ws();
  let mut titles = vec![];
  let mut code = String::new();
  for epoch in 1..=4 {
    let view = Uuid::new_v4();
    titles.push((
      view,
      owner
        .encrypt_view_meta(ORIGIN, ws, view, &format!("v{epoch}"), None)
        .unwrap(),
    ));
    if epoch < 4 {
      code = rotate(&mut server, &owner, &[]);
    }
  }
  let readable = |server: &Server| -> Vec<bool> {
    let km = E2eeKeyManager::in_memory();
    km.unlock_with_recovery_code(ORIGIN, &server.info, &code, false)
      .unwrap();
    titles
      .iter()
      .map(|(view, sealed)| title(&km, ws, *view, sealed).is_some())
      .collect()
  };
  assert_eq!(readable(&server), [true; 4]);

  // The link into epoch 2 is lost: 3 and 4 still open.
  let intact = server.info.epoch_links.clone();
  server.info.epoch_links.retain(|l| l.key_epoch != 3);
  assert_eq!(readable(&server), [false, false, true, true]);

  // A device that kept all keys can restore it, and nothing else needs sending.
  let missing = owner
    .prepare_missing_epoch_links(ORIGIN, ws, &server.info.epoch_links)
    .unwrap();
  assert_eq!(missing.iter().map(|l| l.key_epoch).collect::<Vec<_>>(), [3]);
  server.info.epoch_links.extend(missing);
  assert_eq!(readable(&server), [true; 4]);

  // So is a link that is present but leads nowhere.
  server.info.epoch_links = intact;
  server.info.epoch_links[0].link_b64 = server.info.epoch_links[1].link_b64.clone();
  assert_eq!(readable(&server), [false, true, true, true]);
  let repaired = owner
    .prepare_missing_epoch_links(ORIGIN, ws, &server.info.epoch_links)
    .unwrap();
  assert_eq!(
    repaired.iter().map(|l| l.key_epoch).collect::<Vec<_>>(),
    [2]
  );
}

#[test]
fn earlier_keys_found_through_the_chain_survive_a_restart() {
  let owner = E2eeKeyManager::in_memory();
  let (mut server, _) = Server::create(&owner);
  let code = rotate(&mut server, &owner, &[]);
  let store = Arc::new(SharedPersistence::default());
  E2eeKeyManager::with_persistence(store.clone())
    .unlock_with_recovery_code(ORIGIN, &server.info, &code, true)
    .unwrap();
  let restarted = E2eeKeyManager::with_persistence(store);
  assert_eq!(restarted.epoch_keys(ORIGIN, server.ws()).len(), 2);
}

#[test]
fn a_swapped_member_key_never_receives_the_next_key_without_review() {
  let owner = E2eeKeyManager::in_memory();
  let (mut server, _) = Server::create(&owner);
  let ws = server.ws();
  let member = Uuid::new_v4();
  let identity = MemberIdentityKeypair::generate();
  let recipients = |server: &Server, listed: &E2eeMemberKeyStatus| {
    owner
      .rotation_recipients(
        ORIGIN,
        server.ws(),
        None,
        std::slice::from_ref(listed),
        None,
      )
      .unwrap()
  };

  // Registered but never granted: rotation does not hand out access by itself.
  let listed = server.member(member, &identity);
  assert_eq!(recipients(&server, &listed), RotationRecipients::default());

  let grant = owner
    .prepare_member_wrap_request(ORIGIN, ws, member, identity.public_bundle())
    .unwrap();
  server.grant(member, grant);
  let listed = server.member(member, &identity);
  assert_eq!(recipients(&server, &listed).approved.len(), 1);

  // The approval carries over a rotation, so the next one is automatic too.
  rotate(&mut server, &owner, &[listed]);
  assert_eq!(
    recipients(&server, &server.member(member, &identity))
      .approved
      .len(),
    1
  );

  // A different registered key, even with a doctored fingerprint next to it.
  let swapped = MemberIdentityKeypair::generate();
  let mut listed = server.member(member, &swapped);
  assert_eq!(recipients(&server, &listed).approved, vec![]);
  assert_eq!(recipients(&server, &listed).needs_review.len(), 1);
  listed.recipient_key_id_b64 =
    Some(STANDARD.encode(mica_crypto::member_key_id(swapped.public_bundle())));
  assert_eq!(recipients(&server, &listed).needs_review.len(), 1);
  assert_ne!(
    owner.member_safety_code(ORIGIN, None, &listed),
    owner.member_safety_code(ORIGIN, None, &server.member(member, &identity))
  );

  // Once a person has confirmed it, it is included.
  let confirmed = E2eeKeyManager::confirm_reviewed_recipients(recipients(&server, &listed));
  assert_eq!(confirmed, vec![(member, swapped.public_bundle().clone())]);
}

#[test]
fn an_unlocked_member_vouches_for_their_own_key_once() {
  let owner = E2eeKeyManager::in_memory();
  let (mut server, code) = Server::create(&owner);
  let ws = server.ws();
  let member = Uuid::new_v4();
  let identity = MemberIdentityKeypair::generate();

  // A grant written by an earlier version carries neither fingerprint nor tag.
  let mut legacy = owner
    .prepare_member_wrap_request(ORIGIN, ws, member, identity.public_bundle())
    .unwrap();
  legacy.recipient_key_id_b64 = None;
  legacy.approval_tag_b64 = None;
  server.grant(member, legacy);
  let review = |server: &Server| {
    owner
      .rotation_recipients(ORIGIN, ws, None, &[server.member(member, &identity)], None)
      .unwrap()
      .needs_review
      .len()
  };
  assert_eq!(review(&server), 1);

  let device = E2eeKeyManager::in_memory();
  let own = |device: &E2eeKeyManager, server: &Server| {
    device
      .prepare_own_wrap_if_missing(ORIGIN, member, &identity, &server.my_wraps(member))
      .unwrap()
  };
  assert!(
    own(&device, &server).is_none(),
    "a locked device cannot vouch"
  );
  device
    .unlock_with_recovery_code(ORIGIN, &server.info, &code, false)
    .unwrap();
  let req = own(&device, &server).expect("the legacy wrap is replaced");
  server.grant(member, req);
  assert!(own(&device, &server).is_none(), "nothing left to do");
  assert_eq!(review(&server), 0);
}

fn registered(user_id: Uuid, req: &RegisterE2eeIdentityRequest) -> E2eeUserIdentityResponse {
  E2eeUserIdentityResponse {
    user_id,
    pk_x25519_b64: req.pk_x25519_b64.clone(),
    pk_mlkem_b64: req.pk_mlkem_b64.clone(),
    encrypted_sk_b64: req.encrypted_sk_b64.clone(),
    kdf_params: req.kdf_params.clone(),
    durable: req.durable,
    updated_at: Utc::now(),
  }
}

fn plan(km: &E2eeKeyManager, user: Uuid, reg: Option<&E2eeUserIdentityResponse>) -> IdentityPlan {
  km.plan_identity_sync(ORIGIN, user, reg).unwrap()
}

#[test]
fn a_browser_never_replaces_a_kept_identity_and_restores_it_with_the_backup_code() {
  let user = Uuid::new_v4();

  // First sign-in anywhere is a browser: its identity lives for the session.
  let first = E2eeKeyManager::in_memory();
  let IdentityPlan::Register(req) = plan(&first, user, None) else {
    panic!("an account without an identity gets one");
  };
  assert!(!req.durable);
  let transient = registered(user, &req);
  assert_eq!(plan(&first, user, Some(&transient)), IdentityPlan::Ready);

  // Another browser session may replace it, exactly as before.
  let second = E2eeKeyManager::in_memory();
  let IdentityPlan::Register(req) = plan(&second, user, Some(&transient)) else {
    panic!("a session-only identity is replaceable");
  };
  assert_ne!(req.pk_x25519_b64, transient.pk_x25519_b64);

  // With a backup it is kept: the next browser asks for the code instead.
  let (backup, code) = second
    .prepare_identity_backup(ORIGIN, user, &kdf())
    .unwrap();
  let kept = registered(user, &backup);
  assert!(kept.durable);
  let third = E2eeKeyManager::in_memory();
  assert_eq!(plan(&third, user, Some(&kept)), IdentityPlan::NeedsLink);
  assert!(third.get_member_identity(ORIGIN, user).is_none());
  let wrong = RecoveryCode::generate().to_formatted_string();
  assert!(
    third
      .restore_identity_from_backup(ORIGIN, user, &kept, &wrong)
      .is_err()
  );
  assert_eq!(plan(&third, user, Some(&kept)), IdentityPlan::NeedsLink);
  third
    .restore_identity_from_backup(ORIGIN, user, &kept, &code.to_formatted_string())
    .unwrap();
  assert_eq!(plan(&third, user, Some(&kept)), IdentityPlan::Ready);
}

#[test]
fn pairing_hands_over_the_registered_identity_and_nothing_else() {
  let user = Uuid::new_v4();
  let trusted = E2eeKeyManager::in_memory();
  let (server, _) = Server::create(&trusted);
  let IdentityPlan::Register(req) = plan(&trusted, user, None) else {
    panic!("expected a new identity");
  };
  let mut reg = registered(user, &req);
  reg.durable = true;

  let new = E2eeKeyManager::in_memory();
  let identity = pair(&server, &trusted, user, &new).expect("asked for the identity");
  new
    .install_paired_identity(ORIGIN, user, &reg, identity)
    .unwrap();
  assert_eq!(plan(&new, user, Some(&reg)), IdentityPlan::Ready);

  let stranger = E2eeKeyManager::in_memory();
  assert!(
    stranger
      .install_paired_identity(ORIGIN, user, &reg, MemberIdentityKeypair::generate())
      .is_err()
  );
}
