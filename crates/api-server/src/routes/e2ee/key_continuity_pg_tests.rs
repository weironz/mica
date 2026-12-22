//! Real-PostgreSQL tests of migration `0046_e2ee_key_continuity.sql` and the
//! rules built on it: the epoch key chain, the order of the pairing steps, when
//! an account identity may be replaced, and what a member wrap has to match.

use axum::{
  Json,
  extract::{Path, State},
  http::{HeaderMap, header::AUTHORIZATION},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use mica_api_types::e2ee::{
  ApprovePairingRequest, ChallengePairingRequest, E2eeEpochLink, E2eeMemberKeyStatus,
  E2eeUserIdentityResponse, GrantE2eeMemberWrapRequest, RegisterE2eeIdentityRequest,
  RevealPairingRequest, RotateE2eeEpochRequest, StartPairingRequest, StoreE2eeEpochLinksRequest,
  UpdateE2eeWorkspaceRequest,
};
use mica_app_core::AppState;
use mica_crypto::{
  MemberIdentityKeypair, PairingApprover, PairingChallenge, PairingSession, RecoveryCode,
  RecoveryKdfParams, WorkspaceMasterKey, member_approval_tag, member_key_id, open_epoch_link,
  prepare_epoch_rotation, seal_epoch_link, seal_identity_backup, unwrap_wmk_with_recovery,
  wrap_wmk_for_member, wrap_wmk_with_recovery,
};
use mica_infra::{ApiError, ApiResult, Environment, LogMailer};
use uuid::Uuid;

use super::pg_tests::{setup_e2ee_workspace, setup_user};
use crate::routes::ws::error_code;

const JWT_SECRET: &str = "e2ee-key-continuity-pg-test-secret";

struct Ctx {
  state: AppState,
  owner: Uuid,
  ws: Uuid,
  wmk: WorkspaceMasterKey,
  users: Vec<Uuid>,
}

impl Ctx {
  async fn new() -> Option<Self> {
    let url = mica_infra::test_database_url()?;
    let db = sqlx::PgPool::connect(&url).await.unwrap();
    mica_infra::run_migrations(&db).await.unwrap();
    let mut config = mica_infra::AppConfig::from_env().unwrap();
    config.jwt_secret = JWT_SECRET.into();
    config.environment = Environment::Test;
    let state = AppState::new(config, db, std::sync::Arc::new(LogMailer));
    let owner = setup_user(&state.db).await;
    let (ws, wmk) = setup_e2ee_workspace(&state.db, owner).await;
    Some(Self {
      state,
      owner,
      ws,
      wmk,
      users: vec![owner],
    })
  }

  async fn member(&mut self, role: &str) -> Uuid {
    let user = setup_user(&self.state.db).await;
    sqlx::query(
      "INSERT INTO workspace_members(workspace_id, user_id, role, position) VALUES($1, $2, $3::text::workspace_role, '0000000020')",
    )
    .bind(self.ws)
    .bind(user)
    .bind(role)
    .execute(&self.state.db)
    .await
    .unwrap();
    self.users.push(user);
    user
  }

  async fn cleanup(self) {
    sqlx::query("DELETE FROM workspaces WHERE id = $1")
      .bind(self.ws)
      .execute(&self.state.db)
      .await
      .unwrap();
    sqlx::query("DELETE FROM users WHERE id = ANY($1)")
      .bind(&self.users)
      .execute(&self.state.db)
      .await
      .unwrap();
  }

  fn state(&self) -> State<AppState> {
    State(self.state.clone())
  }

  async fn register(
    &self,
    user: Uuid,
    req: RegisterE2eeIdentityRequest,
  ) -> ApiResult<E2eeUserIdentityResponse> {
    super::register_identity(self.state(), bearer(user), Json(req))
      .await
      .map(|Json(r)| r)
  }

  async fn listed(&self, user: Uuid) -> E2eeMemberKeyStatus {
    let Json(list) = super::list_e2ee_members(self.state(), bearer(self.owner), Path(self.ws))
      .await
      .unwrap();
    list
      .members
      .into_iter()
      .find(|m| m.user_id == user)
      .unwrap()
  }

  async fn grant(&self, actor: Uuid, to: Uuid, req: GrantE2eeMemberWrapRequest) -> ApiResult<()> {
    super::grant_member_wrap(self.state(), bearer(actor), Path((self.ws, to)), Json(req))
      .await
      .map(|_| ())
  }

  async fn store_links(&self, actor: Uuid, links: Vec<E2eeEpochLink>) -> ApiResult<()> {
    super::store_epoch_links(
      self.state(),
      bearer(actor),
      Path(self.ws),
      Json(StoreE2eeEpochLinksRequest { links }),
    )
    .await
    .map(|_| ())
  }
}

fn bearer(user: Uuid) -> HeaderMap {
  #[derive(serde::Serialize)]
  struct Claims {
    sub: String,
    exp: usize,
  }
  let token = jsonwebtoken::encode(
    &jsonwebtoken::Header::default(),
    &Claims {
      sub: user.to_string(),
      exp: (chrono::Utc::now() + chrono::Duration::hours(1)).timestamp() as usize,
    },
    &jsonwebtoken::EncodingKey::from_secret(JWT_SECRET.as_bytes()),
  )
  .unwrap();
  let mut headers = HeaderMap::new();
  headers.insert(AUTHORIZATION, format!("Bearer {token}").parse().unwrap());
  headers
}

fn code<T>(result: ApiResult<T>) -> &'static str {
  error_code(&result.err().expect("the request must be refused"))
}

/// A rotation to `epoch` that hands the new key to nobody.
fn rotation(
  ws: Uuid,
  epoch: u32,
  current: &WorkspaceMasterKey,
) -> (RotateE2eeEpochRequest, WorkspaceMasterKey, RecoveryCode) {
  let recovery = RecoveryCode::generate();
  let kdf = RecoveryKdfParams::fast_for_test();
  let rot = prepare_epoch_rotation(ws, epoch, current, "机密库", &recovery, kdf, &[]).unwrap();
  let req = RotateE2eeEpochRequest {
    expected_current_epoch: epoch as i32 - 1,
    revoke_user_id: None,
    new_kcv_b64: STANDARD.encode(rot.new_kcv),
    new_encrypted_name_b64: STANDARD.encode(&rot.new_encrypted_name),
    new_recovery_wrap_b64: STANDARD.encode(&rot.new_recovery_wrap),
    new_recovery_kdf: serde_json::to_value(&rot.new_recovery_kdf).unwrap(),
    epoch_link_b64: Some(STANDARD.encode(&rot.epoch_link)),
    member_wraps: vec![],
  };
  (req, rot.new_wmk, recovery)
}

fn link(
  ws: Uuid,
  epoch: u32,
  wmk: &WorkspaceMasterKey,
  prev: &WorkspaceMasterKey,
) -> E2eeEpochLink {
  E2eeEpochLink {
    key_epoch: epoch as i32,
    link_b64: STANDARD.encode(seal_epoch_link(ws, epoch, wmk, prev).unwrap()),
  }
}

fn identity_request(kp: &MemberIdentityKeypair, durable: bool) -> RegisterE2eeIdentityRequest {
  RegisterE2eeIdentityRequest {
    pk_x25519_b64: STANDARD.encode(&kp.public_bundle().pk_x25519),
    pk_mlkem_b64: STANDARD.encode(&kp.public_bundle().pk_mlkem768),
    encrypted_sk_b64: None,
    kdf_params: None,
    durable,
    replace_key_id_b64: None,
  }
}

fn with_backup(
  mut req: RegisterE2eeIdentityRequest,
  user: Uuid,
  kp: &MemberIdentityKeypair,
) -> RegisterE2eeIdentityRequest {
  let kdf = RecoveryKdfParams::fast_for_test();
  let sealed = seal_identity_backup(user, kp, &RecoveryCode::generate(), &kdf).unwrap();
  req.encrypted_sk_b64 = Some(STANDARD.encode(sealed));
  req.kdf_params = Some(serde_json::to_value(&kdf).unwrap());
  req
}

fn wrap_for(
  ws: Uuid,
  user: Uuid,
  epoch: u32,
  wmk: &WorkspaceMasterKey,
  kp: &MemberIdentityKeypair,
) -> GrantE2eeMemberWrapRequest {
  let wrap = wrap_wmk_for_member(ws, user, epoch, wmk, kp.public_bundle()).unwrap();
  let key_id = member_key_id(kp.public_bundle());
  GrantE2eeMemberWrapRequest {
    key_epoch: epoch as i32,
    ephemeral_pk_x25519_b64: STANDARD.encode(&wrap.ephemeral_pk_x25519),
    ct_kem_b64: STANDARD.encode(&wrap.ct_mlkem768),
    wrapped_wmk_b64: STANDARD.encode(&wrap.wrapped_wmk),
    recipient_key_id_b64: Some(STANDARD.encode(key_id)),
    approval_tag_b64: Some(STANDARD.encode(member_approval_tag(wmk, ws, epoch, user, &key_id))),
  }
}

#[tokio::test]
async fn e2ee_pg_rotation_requires_a_link_and_serves_it_to_every_way_of_unlocking() {
  let Some(mut ctx) = Ctx::new().await else {
    return;
  };
  let ws = ctx.ws;
  let member = ctx.member("viewer").await;
  let rotate = |req| super::rotate_epoch(ctx.state(), bearer(ctx.owner), Path(ws), Json(req));

  // A client that predates the chain would strand every new device.
  let (mut old_client, _, _) = rotation(ws, 2, &ctx.wmk);
  old_client.epoch_link_b64 = None;
  let refused = rotate(old_client).await;
  assert!(matches!(refused, Err(ApiError::UpgradeRequired(..))));
  // A link for some other epoch is not accepted either.
  let (mut misfiled, _, _) = rotation(ws, 2, &ctx.wmk);
  misfiled.epoch_link_b64 = Some(link(ws, 3, &ctx.wmk, &ctx.wmk).link_b64);
  assert!(rotate(misfiled).await.is_err());

  let (req, wmk2, _) = rotation(ws, 2, &ctx.wmk);
  assert_eq!(rotate(req).await.unwrap().0.new_epoch, 2);
  let (req, wmk3, _) = rotation(ws, 3, &wmk2);
  assert_eq!(rotate(req).await.unwrap().0.new_epoch, 3);

  let Json(info) = super::get_key_info(ctx.state(), bearer(ctx.owner), Path(ws))
    .await
    .unwrap();
  let Json(wraps) = super::get_my_wraps(ctx.state(), bearer(member), Path(ws))
    .await
    .unwrap();
  assert_eq!(info.epoch_links, wraps.epoch_links);
  let open = |epoch: u32, wmk: &WorkspaceMasterKey| {
    let row = info
      .epoch_links
      .iter()
      .find(|l| l.key_epoch == epoch as i32)
      .unwrap();
    open_epoch_link(ws, epoch, wmk, &STANDARD.decode(&row.link_b64).unwrap()).unwrap()
  };
  let opened2 = open(3, &wmk3);
  assert_eq!(opened2.as_bytes(), wmk2.as_bytes());
  assert_eq!(open(2, &opened2).as_bytes(), ctx.wmk.as_bytes());
  ctx.cleanup().await;
}

#[tokio::test]
async fn e2ee_pg_links_can_be_filled_in_but_only_the_owner_replaces_them() {
  let Some(mut ctx) = Ctx::new().await else {
    return;
  };
  let ws = ctx.ws;
  let editor = ctx.member("editor").await;
  let viewer = ctx.member("viewer").await;
  let outsider = setup_user(&ctx.state.db).await;
  ctx.users.push(outsider);
  let wmk2 = WorkspaceMasterKey::generate();
  let good = link(ws, 2, &wmk2, &ctx.wmk);
  let other = link(ws, 2, &wmk2, &wmk2);

  // The workspace is still at epoch 1: there is nothing to link to yet.
  assert!(
    ctx
      .store_links(ctx.owner, vec![good.clone()])
      .await
      .is_err()
  );
  sqlx::query("UPDATE workspaces SET e2ee_key_epoch = 2 WHERE id = $1")
    .bind(ws)
    .execute(&ctx.state.db)
    .await
    .unwrap();

  assert!(ctx.store_links(viewer, vec![good.clone()]).await.is_err());
  assert!(ctx.store_links(outsider, vec![good.clone()]).await.is_err());
  let stored = async || super::epoch_links::load(&ctx.state.db, ws).await.unwrap();
  assert_eq!(stored().await, vec![]);

  ctx.store_links(editor, vec![good.clone()]).await.unwrap();
  ctx.store_links(editor, vec![other.clone()]).await.unwrap();
  assert_eq!(stored().await, vec![good]);
  ctx
    .store_links(ctx.owner, vec![other.clone()])
    .await
    .unwrap();
  assert_eq!(stored().await, vec![other]);
  ctx.cleanup().await;
}

#[tokio::test]
async fn e2ee_pg_a_recovery_code_change_racing_a_rotation_never_strands_the_workspace() {
  let Some(ctx) = Ctx::new().await else {
    return;
  };
  let (ws, kdf) = (ctx.ws, RecoveryKdfParams::fast_for_test());
  let mut current = ctx.wmk.clone();
  for epoch in 1..=8u32 {
    let new_code = RecoveryCode::generate();
    let wrap = wrap_wmk_with_recovery(&current, ws, epoch, &new_code, &kdf).unwrap();
    let change = super::update_workspace(
      ctx.state(),
      bearer(ctx.owner),
      Path(ws),
      Json(UpdateE2eeWorkspaceRequest {
        encrypted_name_b64: None,
        allow_web_unlock: None,
        recovery_wrap_b64: Some(STANDARD.encode(wrap)),
        recovery_kdf: Some(serde_json::to_value(&kdf).unwrap()),
      }),
    );
    let (req, next, rotation_code) = rotation(ws, epoch + 1, &current);
    let rotate = super::rotate_epoch(ctx.state(), bearer(ctx.owner), Path(ws), Json(req));
    let (changed, rotated) = tokio::join!(change, rotate);
    let _ = rotated.unwrap();
    if let Err(err) = changed {
      assert_eq!(error_code(&err), "key_epoch_mismatch");
    }
    // Whoever came first, the code from the rotation opens the current key.
    let Json(info) = super::get_key_info(ctx.state(), bearer(ctx.owner), Path(ws))
      .await
      .unwrap();
    let opened = unwrap_wmk_with_recovery(
      &STANDARD.decode(&info.recovery_wrap_b64).unwrap(),
      ws,
      epoch + 1,
      &STANDARD.decode(&info.kcv_b64).unwrap(),
      &rotation_code,
      &serde_json::from_value(info.recovery_kdf.clone()).unwrap(),
    )
    .unwrap();
    assert_eq!(opened.as_bytes(), next.as_bytes());
    current = next;
  }
  ctx.cleanup().await;
}

#[tokio::test]
async fn e2ee_pg_an_identity_is_replaced_only_when_nothing_is_lost_or_on_request() {
  let Some(mut ctx) = Ctx::new().await else {
    return;
  };
  let user = ctx.member("editor").await;
  let [first, second, third, fourth] = std::array::from_fn(|_| MemberIdentityKeypair::generate());
  let pk = |kp: &MemberIdentityKeypair| STANDARD.encode(&kp.public_bundle().pk_x25519);

  // None yet: stored. Session-only: replaced by whoever signs in next.
  let row = ctx.register(user, identity_request(&first, false)).await;
  assert!(!row.unwrap().durable);
  let row = ctx.register(user, identity_request(&second, false)).await;
  assert_eq!(row.unwrap().pk_x25519_b64, pk(&second));

  // Same key: gains a backup and becomes durable; a later plain sign-in with the
  // same key takes neither away.
  let backed_up = with_backup(identity_request(&second, false), user, &second);
  let row = ctx.register(user, backed_up.clone()).await.unwrap();
  assert!(row.durable);
  let row = ctx
    .register(user, identity_request(&second, false))
    .await
    .unwrap();
  assert!(row.durable);
  assert_eq!(row.encrypted_sk_b64, backed_up.encrypted_sk_b64);
  assert_eq!(row.kdf_params, backed_up.kdf_params);

  // Durable: another key is refused, however durable it claims to be itself.
  for durable in [false, true] {
    let refused = ctx.register(user, identity_request(&third, durable)).await;
    assert_eq!(code(refused), "identity_exists");
  }
  // An explicit reset must name the key it replaces …
  let mut reset = identity_request(&third, true);
  reset.replace_key_id_b64 = Some(STANDARD.encode(member_key_id(first.public_bundle())));
  assert_eq!(
    code(ctx.register(user, reset.clone()).await),
    "identity_exists"
  );
  // … and drops the backup of the old one.
  reset.replace_key_id_b64 = Some(STANDARD.encode(member_key_id(second.public_bundle())));
  let row = ctx.register(user, reset).await.unwrap();
  assert_eq!(row.pk_x25519_b64, pk(&third));
  assert_eq!((row.encrypted_sk_b64, row.kdf_params), (None, None));

  // A backup without its KDF parameters could never be opened.
  let mut half = with_backup(identity_request(&fourth, true), user, &fourth);
  half.kdf_params = None;
  assert!(ctx.register(user, half).await.is_err());

  // Others see the public key, never the backup.
  let Json(seen) = super::get_user_identity(ctx.state(), bearer(ctx.owner), Path(user))
    .await
    .unwrap();
  assert_eq!((seen.encrypted_sk_b64, seen.kdf_params), (None, None));
  ctx.cleanup().await;
}

#[tokio::test]
async fn e2ee_pg_two_devices_registering_at_once_leave_one_durable_identity() {
  let Some(mut ctx) = Ctx::new().await else {
    return;
  };
  let user = ctx.member("editor").await;
  let (a, b) = (
    MemberIdentityKeypair::generate(),
    MemberIdentityKeypair::generate(),
  );
  let (ra, rb) = tokio::join!(
    ctx.register(user, identity_request(&a, true)),
    ctx.register(user, identity_request(&b, true)),
  );
  // The loser is told, so it can ask for the winner's identity instead of
  // believing its own is registered.
  assert_eq!([ra.is_ok(), rb.is_ok()].iter().filter(|ok| **ok).count(), 1);
  assert_eq!(code(if ra.is_ok() { rb } else { ra }), "identity_exists");
  ctx.cleanup().await;
}

#[tokio::test]
async fn e2ee_pg_a_wrap_counts_as_access_only_for_the_key_registered_now() {
  let Some(mut ctx) = Ctx::new().await else {
    return;
  };
  let ws = ctx.ws;
  let member = ctx.member("viewer").await;
  let other = ctx.member("editor").await;
  let (old, new) = (
    MemberIdentityKeypair::generate(),
    MemberIdentityKeypair::generate(),
  );
  let wrap = |kp: &MemberIdentityKeypair| wrap_for(ws, member, 1, &ctx.wmk, kp);
  ctx
    .register(member, identity_request(&old, false))
    .await
    .unwrap();

  // A wrap from an earlier version does not say which key it is for.
  let mut legacy = wrap(&old);
  legacy.recipient_key_id_b64 = None;
  ctx.grant(ctx.owner, member, legacy).await.unwrap();
  assert!(!ctx.listed(member).await.has_current_epoch_wrap);
  ctx.grant(ctx.owner, member, wrap(&old)).await.unwrap();
  let listed = ctx.listed(member).await;
  assert!(listed.has_current_epoch_wrap);
  assert_eq!(listed.approval_tag_b64, wrap(&old).approval_tag_b64);

  // Once the member's key changes, the grant is open again, and a grant made
  // from a stale member list is refused rather than stored unreadable.
  ctx
    .register(member, identity_request(&new, false))
    .await
    .unwrap();
  assert!(!ctx.listed(member).await.has_current_epoch_wrap);
  let stale = ctx.grant(ctx.owner, member, wrap(&old)).await;
  assert_eq!(code(stale), "identity_changed");
  let (mut req, _, _) = rotation(ws, 2, &ctx.wmk);
  let for_two = wrap_for(ws, member, 2, &ctx.wmk, &old);
  req.member_wraps = vec![mica_api_types::e2ee::E2eeMemberWrapPayload {
    user_id: member,
    ephemeral_pk_x25519_b64: for_two.ephemeral_pk_x25519_b64,
    ct_kem_b64: for_two.ct_kem_b64,
    wrapped_wmk_b64: for_two.wrapped_wmk_b64,
    recipient_key_id_b64: for_two.recipient_key_id_b64,
    approval_tag_b64: for_two.approval_tag_b64,
  }];
  let stale = super::rotate_epoch(ctx.state(), bearer(ctx.owner), Path(ws), Json(req)).await;
  assert_eq!(code(stale), "identity_changed");
  let Json(info) = super::get_key_info(ctx.state(), bearer(ctx.owner), Path(ws))
    .await
    .unwrap();
  assert_eq!((info.key_epoch, info.epoch_links), (1, vec![]));

  // A member stores their own wrap, whatever their role, but nobody else's.
  ctx.grant(member, member, wrap(&new)).await.unwrap();
  assert!(ctx.listed(member).await.has_current_epoch_wrap);
  let foreign = ctx.grant(other, member, wrap(&new)).await;
  assert!(matches!(foreign, Err(ApiError::Forbidden)));
  ctx.cleanup().await;
}

#[tokio::test]
async fn e2ee_pg_pairing_steps_happen_once_and_in_order() {
  let Some(mut ctx) = Ctx::new().await else {
    return;
  };
  let ws = ctx.ws;
  let owner = || bearer(ctx.owner);
  let (mut session, offer) = PairingSession::start(ws, false);
  let start = StartPairingRequest {
    workspace_id: ws,
    new_pk_x25519_b64: STANDARD.encode(&offer.public.pk_x25519),
    new_pk_mlkem_b64: STANDARD.encode(&offer.public.pk_mlkem768),
    commitment_b64: Some(STANDARD.encode(offer.commitment)),
    wants_identity: false,
  };

  let mut old_client = start.clone();
  old_client.commitment_b64 = None;
  let refused = super::start_pairing(ctx.state(), owner(), Json(old_client)).await;
  assert!(matches!(refused, Err(ApiError::UpgradeRequired(..))));

  let Json(started) = super::start_pairing(ctx.state(), owner(), Json(start))
    .await
    .unwrap();
  let id = started.pairing_id;
  let challenge = |headers, c: &PairingChallenge| {
    let req = ChallengePairingRequest {
      old_pk_x25519_b64: STANDARD.encode(c.pk_x25519),
      old_nonce_b64: STANDARD.encode(c.nonce),
    };
    super::challenge_pairing(ctx.state(), headers, Path(id), Json(req))
  };
  let reveal = |nonce: [u8; 32]| {
    let req = RevealPairingRequest {
      new_nonce_b64: STANDARD.encode(nonce),
    };
    super::reveal_pairing(ctx.state(), owner(), Path(id), Json(req))
  };
  let approve = |req| super::approve_pairing(ctx.state(), owner(), Path(id), Json(req));

  let (mut approver, answer) = PairingApprover::challenge(ws, offer).unwrap();
  let (nonce, new_code) = session.accept_challenge(&answer).unwrap();
  let old_code = approver.verify_reveal(&nonce).unwrap();
  assert_eq!(new_code, old_code);
  let approval = approver.approve(id, 1, &ctx.wmk, None).unwrap();
  let approval = ApprovePairingRequest {
    ct_kem_b64: STANDARD.encode(&approval.ct_mlkem768),
    wrapped_wmk_b64: STANDARD.encode(&approval.wrapped_wmk),
    wrapped_identity_b64: None,
  };

  // Nothing skips ahead: no reveal before the answer, no approval before the reveal.
  assert_eq!(code(reveal(nonce).await), "conflict");
  assert_eq!(code(approve(approval.clone()).await), "conflict");
  // Another account cannot answer.
  let stranger = setup_user(&ctx.state.db).await;
  assert!(challenge(bearer(stranger), &answer).await.is_err());

  for _ in 0..2 {
    let _ = challenge(owner(), &answer)
      .await
      .expect("a retry is harmless");
  }
  let mut second = answer.clone();
  second.nonce[0] ^= 1;
  assert_eq!(code(challenge(owner(), &second).await), "conflict");
  assert_eq!(code(approve(approval.clone()).await), "conflict");

  for _ in 0..2 {
    let _ = reveal(nonce).await.expect("a retry is harmless");
  }
  let mut other = nonce;
  other[0] ^= 1;
  assert_eq!(code(reveal(other).await), "conflict");

  let Json(record) = approve(approval).await.unwrap();
  assert_eq!(record.status, "approved");
  assert_eq!(record.new_nonce_b64, Some(STANDARD.encode(nonce)));
  ctx.users.push(stranger);
  ctx.cleanup().await;
}
