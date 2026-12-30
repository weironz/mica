//! Who gets a key, and what the user has to confirm first.

use std::rc::Rc;

use mica_api_types::e2ee::{E2eeMemberKeyStatus, PairingRecord};
use mica_client::E2eeKeyManager;
use mica_crypto::{MemberIdentityKeypair, RecoveryKdfParams, member_safety_code};
use mica_rust::clipboard_platform::encode_base64;
use mica_rust::e2ee_identity_views::{IdentityActions, IdentityStatus};
use mica_rust::e2ee_pairing::{PairingApprovalActions, e2ee_pairing_approval_modal};
use mica_rust::e2ee_rotation::RotationReview;
use mica_rust::e2ee_views::{
  E2eeAppState, E2eeSettingsHooks, E2eeWorkspaceUiMeta, PendingPairingItem, e2ee_locked_gate_pane,
  e2ee_workspace_settings_section,
};
use nsh_core::geometry::{px, size};
use nsh_core::prelude::*;
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, windowed_root};
use uuid::Uuid;

const ORIGIN: &str = "https://cloud.mica.test";

fn start<C: Component<Props = ()>>() -> Headless {
  let mut config = EngineConfig::new(windowed_root::<C>());
  config.viewport = size(px(1000.0), px(1500.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  Headless::start(config).unwrap()
}

fn member(public: &MemberIdentityKeypair) -> E2eeMemberKeyStatus {
  E2eeMemberKeyStatus {
    user_id: Uuid::new_v4(),
    display_name: "Bob".to_string(),
    email: "bob@mica.test".to_string(),
    role: "editor".to_string(),
    has_identity_key: true,
    has_current_epoch_wrap: false,
    pk_x25519_b64: Some(encode_base64(&public.public_bundle().pk_x25519)),
    pk_mlkem_b64: Some(encode_base64(&public.public_bundle().pk_mlkem768)),
    wrapped_epoch: Some(1),
    recipient_key_id_b64: None,
    approval_tag_b64: None,
  }
}

struct MemberKeyHarness;

impl Component for MemberKeyHarness {
  type Props = ();
  type Event = NoEvent;

  fn view(_: (), _: Scope<NoEvent>) -> impl IntoElement {
    let (req, _, wmk) =
      E2eeKeyManager::prepare_create_workspace("机密", true, &RecoveryKdfParams::fast_for_test())
        .unwrap();
    let ws_id = req.workspace_id;
    let state = E2eeAppState::new(E2eeKeyManager::in_memory());
    state
      .key_manager
      .install_key(ORIGIN, ws_id, 1, wmk, false)
      .unwrap();
    state.register_encrypted_workspace(E2eeWorkspaceUiMeta {
      workspace_id: ws_id,
      key_epoch: 1,
      allow_web_unlock: true,
      encrypted_name_b64: req.encrypted_name_b64,
      key_info: None,
    });
    let identity = MemberIdentityKeypair::generate();
    let bob = member(&identity);
    state.e2ee_members.set(vec![bob.clone()]);
    let log = signal("无操作".to_string());
    let expected = member_safety_code(identity.public_bundle());

    let hooks = E2eeSettingsHooks {
      state: state.clone(),
      active_origin: signal(ORIGIN.to_string()),
      active_workspace_id: signal(ws_id),
      workspace_name: signal("机密".to_string()),
      on_toggle_web_unlock: Rc::new(|_, _| {}),
      on_toggle_keychain_remember: Rc::new(|_, _| {}),
      on_rotate_recovery: Rc::new(|_| {}),
      on_verify_recovery: Rc::new(|_, _| {}),
      on_lock_now: Rc::new(|_| {}),
      on_open_pairings: Rc::new(|| {}),
      on_refresh_members: Rc::new(|_| {}),
      on_grant_member_wrap: Rc::new(move |_, m| log.set(format!("已分发给 {}", m.display_name))),
      on_rotate_epoch: Rc::new(|_, _| {}),
      on_confirm_rotation: Rc::new(move |include| log.set(format!("轮换，含待核对成员={include}"))),
    };
    let recipients = state
      .key_manager
      .rotation_recipients(ORIGIN, ws_id, None, &[bob], None)
      .unwrap();
    view()
      .size_full()
      .child(text(move || log.get()))
      .child(text(format!("应为 {expected}")))
      .child(
        nsh_base::button()
          .test_id("test-hold-rotation")
          .h(px(30.0))
          .on_press(move || {
            state.grant_review.set(None);
            state.rotation_review.set(Some(RotationReview {
              workspace_id: ws_id,
              revoke_user_id: None,
              recipients: recipients.clone(),
            }));
          })
          .child(text("模拟轮换")),
      )
      .child(e2ee_workspace_settings_section(hooks, signal(false)))
  }
}

fn expected_code(app: &Headless) -> String {
  app
    .screen()
    .texts()
    .into_iter()
    .find_map(|t| t.strip_prefix("应为 ").map(str::to_string))
    .unwrap()
}

#[test]
fn e2ee_first_grant_needs_a_compared_safety_code() {
  let mut app = start::<MemberKeyHarness>();
  app.wait_for("id:e2ee-member-grant-wrap-0").unwrap();
  let code = expected_code(&app);
  app.wait_for(&format!("安全码 {code}")).unwrap();

  app.press("id:e2ee-member-grant-wrap-0").unwrap();
  app.wait_for("id:e2ee-grant-review").unwrap();
  assert!(app.shows(&code), "the code to compare is on screen");
  assert!(app.shows("无操作"), "asking must not grant");
  app.press("id:e2ee-grant-confirm").unwrap();
  app.wait_for("已分发给 Bob").unwrap();
}

#[test]
fn e2ee_rotation_waits_for_a_decision_about_unapproved_members() {
  for (button, outcome) in [
    ("id:e2ee-rotation-review-include", "轮换，含待核对成员=true"),
    (
      "id:e2ee-rotation-review-exclude",
      "轮换，含待核对成员=false",
    ),
  ] {
    let mut app = start::<MemberKeyHarness>();
    app.wait_for("id:test-hold-rotation").unwrap();
    app.press("id:test-hold-rotation").unwrap();
    app.wait_for("id:e2ee-rotation-review").unwrap();
    assert!(app.shows(&expected_code(&app)));
    app.press(button).unwrap();
    app.wait_for(outcome).unwrap();
  }
}

struct IdentityHarness;

impl Component for IdentityHarness {
  type Props = ();
  type Event = NoEvent;

  fn view(_: (), _: Scope<NoEvent>) -> impl IntoElement {
    let ws_id = Uuid::new_v4();
    let state = E2eeAppState::new(E2eeKeyManager::in_memory());
    state.is_web_client.set(true);
    state.register_encrypted_workspace(E2eeWorkspaceUiMeta {
      workspace_id: ws_id,
      key_epoch: 1,
      allow_web_unlock: true,
      encrypted_name_b64: String::new(),
      key_info: None,
    });
    let log = signal("无操作".to_string());
    *state.identity_actions.borrow_mut() = Some(IdentityActions {
      on_create_backup: Rc::new(move || log.set("创建备份码".into())),
      on_restore: Rc::new(move |code| log.set(format!("恢复 {code}"))),
      on_reset: Rc::new(move || log.set("已重置".into())),
    });
    let set = |id: &'static str, status: IdentityStatus| {
      let state = state.clone();
      nsh_base::button()
        .test_id(id)
        .h(px(30.0))
        .on_press(move || state.identity_status.set(status))
        .child(text(id))
    };
    view()
      .size_full()
      .child(text(move || log.get()))
      .child(set(
        "test-elsewhere",
        IdentityStatus::NeedsLink { has_backup: true },
      ))
      .child(set(
        "test-session-only",
        IdentityStatus::Ready {
          kept: false,
          has_backup: false,
        },
      ))
      .child(set(
        "test-kept",
        IdentityStatus::Ready {
          kept: true,
          has_backup: true,
        },
      ))
      .child(e2ee_locked_gate_pane(
        state,
        ws_id,
        signal(false),
        Rc::new(|_, _| {}),
        Rc::new(|_| {}),
      ))
  }
}

#[test]
fn e2ee_lock_screen_offers_the_backup_code_when_the_identity_is_elsewhere() {
  let mut app = start::<IdentityHarness>();
  app.wait_for("id:e2ee-locked-pane").unwrap();
  assert!(
    !app.screen().matches("id:e2ee-identity-card").unwrap(),
    "nothing known yet"
  );

  app.press("id:test-elsewhere").unwrap();
  app.wait_for("id:e2ee-identity-restore-input").unwrap();
  app
    .type_text("id:e2ee-identity-restore-input", "AAAA-BBBB")
    .unwrap();
  app.press("id:e2ee-identity-restore-btn").unwrap();
  app.wait_for("恢复 AAAA-BBBB").unwrap();

  // Resetting invalidates every other device, so one press is not enough.
  app.press("id:e2ee-identity-reset-btn").unwrap();
  app.wait_for("id:e2ee-identity-reset-confirm").unwrap();
  assert!(app.shows("恢复 AAAA-BBBB"));
  app.press("id:e2ee-identity-reset-confirm").unwrap();
  app.wait_for("已重置").unwrap();

  app.press("id:test-session-only").unwrap();
  app.wait_for("id:e2ee-identity-create-backup").unwrap();
  app.press("id:e2ee-identity-create-backup").unwrap();
  app.wait_for("创建备份码").unwrap();

  app.press("id:test-kept").unwrap();
  app
    .wait_for_gone("id:e2ee-identity-card", std::time::Duration::from_secs(1))
    .unwrap();
}

struct ApprovalHarness;

impl Component for ApprovalHarness {
  type Props = ();
  type Event = NoEvent;

  fn view(_: (), _: Scope<NoEvent>) -> impl IntoElement {
    let state = E2eeAppState::new(E2eeKeyManager::in_memory());
    let (_, req) = E2eeKeyManager::start_pairing(Uuid::new_v4(), true);
    let now = chrono::Utc::now();
    let record = PairingRecord {
      pairing_id: Uuid::new_v4(),
      workspace_id: req.workspace_id,
      status: "pending".into(),
      new_pk_x25519_b64: req.new_pk_x25519_b64,
      new_pk_mlkem_b64: req.new_pk_mlkem_b64,
      commitment_b64: req.commitment_b64,
      wants_identity: true,
      old_pk_x25519_b64: None,
      old_nonce_b64: None,
      new_nonce_b64: None,
      ct_kem_b64: None,
      wrapped_wmk_b64: None,
      wrapped_identity_b64: None,
      created_at: now,
      expires_at: now,
    };
    state.pending_approvals.set(vec![PendingPairingItem {
      record,
      sas_code: None,
    }]);
    state.approval_modal_open.set(true);
    let log = signal("无操作".to_string());
    let items = state.pending_approvals;
    let actions = PairingApprovalActions {
      on_check: Rc::new(move |_| {
        items.update(|list| list[0].sas_code = Some("482917".into()));
      }),
      on_approve: Rc::new(move |_| log.set("已允许".into())),
      on_reject: Rc::new(move |_| log.set("已拒绝".into())),
    };
    view()
      .size_full()
      .child(text(move || log.get()))
      .child(e2ee_pairing_approval_modal(state, signal(false), actions))
  }
}

#[test]
fn e2ee_a_pairing_can_only_be_approved_once_its_code_is_known() {
  for (button, outcome) in [
    ("id:e2ee-approve-confirm", "已允许"),
    ("id:e2ee-approve-reject", "已拒绝"),
  ] {
    let mut app = start::<ApprovalHarness>();
    app.wait_for("id:e2ee-approve-check-0").unwrap();
    assert!(!app.screen().matches("id:e2ee-approve-confirm").unwrap());
    app.press("id:e2ee-approve-check-0").unwrap();
    app.wait_for("482 - 917").unwrap();
    assert!(
      app.shows(
        "授权后，新设备会得到这个工作区的密钥和你的账号加密身份（可自动解锁你的其他加密工作区）。"
      ),
      "say what else the new device will receive"
    );
    app.press(button).unwrap();
    app.wait_for(outcome).unwrap();
  }
}
