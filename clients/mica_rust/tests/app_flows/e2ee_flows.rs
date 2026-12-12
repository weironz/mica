use std::rc::Rc;

use mica_api_types::e2ee::E2eeWorkspaceKeyInfo;
use mica_client::E2eeKeyManager;
use mica_crypto::RecoveryKdfParams;
use mica_rust::e2ee_views::{
  E2eeAppState, E2eeWorkspaceUiMeta, decrypt_image_from_e2ee_block, e2ee_locked_gate_pane,
  encrypt_image_for_e2ee_block,
};
use nsh_core::geometry::{px, size};
use nsh_core::prelude::*;
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, windowed_root};
use uuid::Uuid;

#[test]
fn e2ee_create_workspace_wizard_settings_lock_and_pairing_sas_flow() {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1280.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  app.wait_for("欢迎使用 Mica").unwrap();

  // 1. Open workspace switcher: no standalone encrypted menu row; instead open
  //    "新建工作区", type name, check "启用端到端加密", and advance into the wizard.
  app.press("id:workspace-switcher-btn").unwrap();
  app.wait_for("id:ws-create-trigger").unwrap();
  assert!(
    !app.shows("id:ws-create-e2ee-trigger"),
    "standalone encrypted workspace menu row must be unified into ws-create flow"
  );
  app.press("id:ws-create-trigger").unwrap();
  app.wait_for("id:ws-create-input").unwrap();
  app.type_text("id:ws-create-input", "隐私保险库").unwrap();
  app.wait_for("id:ws-create-e2ee-toggle").unwrap();
  app.press("id:ws-create-e2ee-toggle").unwrap();
  app.wait_for("下一步").unwrap();
  app.press("id:ws-create-confirm").unwrap();
  app.wait_for("id:e2ee-create-modal").unwrap();

  // 2. Step 0: workspace name is pre-filled from the switcher input; advance to Step 1
  //    (generates 256-bit recovery code).
  assert_eq!(
    app
      .screen()
      .input_text("id:e2ee-create-name-input")
      .unwrap(),
    Some("隐私保险库"),
    "wizard must prefill workspace name entered in ws-create-input"
  );
  app.press("id:e2ee-create-next").unwrap();
  app.wait_for("id:e2ee-recovery-code-display").unwrap();

  // 3. Mandatory backup guard: confirm before checking box must keep modal open.
  app.press("id:e2ee-create-confirm").unwrap();
  app.wait_for("id:e2ee-recovery-code-display").unwrap();

  // 4. Copy recovery code (download .txt button also visible), check confirmation checkbox, and create encrypted workspace.
  app.wait_for("id:e2ee-download-recovery-btn").unwrap();
  app.press("id:e2ee-copy-recovery-btn").unwrap();
  app.wait_for("已复制恢复码 ✓").unwrap();
  app.press("id:e2ee-recovery-saved-checkbox").unwrap();
  app.press("id:e2ee-create-confirm").unwrap();
  app.wait_for("隐私保险库").unwrap();

  // 5. Open Workspace Settings -> Members/Invitations must be replaced by E2EE security panel.
  app.press("id:open-ws-settings-btn").unwrap();
  app.wait_for("id:e2ee-workspace-settings-section").unwrap();
  app.wait_for("id:e2ee-members-disabled-notice").unwrap();

  // 6. Toggle browser unlock policy & rotate recovery code without re-encrypting docs.
  app.press("id:e2ee-settings-web-unlock-toggle").unwrap();
  app.wait_for("已禁止在浏览器中解锁此工作区").unwrap();
  app.press("id:e2ee-settings-rotate-btn").unwrap();
  app.wait_for("id:e2ee-rotated-recovery-display").unwrap();

  // 7. Lock workspace immediately -> locked gate pane must appear over main area.
  app.press("id:e2ee-settings-lock-btn").unwrap();
  app.wait_for("id:e2ee-locked-pane").unwrap();

  // 8. Wrong recovery code must be rejected and stay locked.
  app
    .type_text("id:e2ee-unlock-recovery-input", "INVALID-CODE-0000")
    .unwrap();
  app.press("id:e2ee-unlock-submit").unwrap();
  app.wait_for("id:e2ee-unlock-error").unwrap();

  // 9. Switch to Hybrid Pairing tab and generate 6-digit SAS code.
  app.press("id:e2ee-unlock-tab-pairing").unwrap();
  app.wait_for("id:e2ee-start-pairing-btn").unwrap();
  app.press("id:e2ee-start-pairing-btn").unwrap();
  app.wait_for("id:e2ee-pairing-sas-code").unwrap();
}

struct WebBlockHarness;

impl Component for WebBlockHarness {
  type Props = ();
  type Event = NoEvent;

  fn view(_props: Self::Props, _scope: Scope<Self::Event>) -> impl IntoElement {
    let origin = "https://mica.test";
    let kdf = RecoveryKdfParams::fast_for_test();
    let (req, code, _wmk) =
      E2eeKeyManager::prepare_create_workspace("Web策略测试", false, &kdf).unwrap();
    let ws_id = req.workspace_id;
    let key_info = E2eeWorkspaceKeyInfo {
      workspace_id: ws_id,
      encryption_mode: "e2ee_v1".into(),
      key_epoch: 1,
      kcv_b64: req.kcv_b64.clone(),
      recovery_wrap_b64: req.recovery_wrap_b64.clone(),
      recovery_kdf: req.recovery_kdf.clone(),
      encrypted_name_b64: req.encrypted_name_b64.clone(),
      allow_web_unlock: false,
    };

    let state = E2eeAppState::new(E2eeKeyManager::in_memory());
    state.is_web_client.set(true);
    state.register_encrypted_workspace(E2eeWorkspaceUiMeta {
      workspace_id: ws_id,
      key_epoch: 1,
      allow_web_unlock: false,
      encrypted_name_b64: req.encrypted_name_b64,
      key_info: Some(key_info.clone()),
    });

    let dark_mode = signal(false);
    let st_flip = state.clone();
    let st_unlock = state.clone();
    let st_done = state.clone();
    let valid_code = code.to_formatted_string();

    view()
      .size_full()
      .child(
        nsh_base::button()
          .test_id("test-allow-web-unlock")
          .h(px(30.0))
          .on_press(move || st_flip.set_local_allow_web_unlock(ws_id, true))
          .child(text("允许Web解锁")),
      )
      .child(
        nsh_base::button()
          .test_id("test-fill-valid-code")
          .h(px(30.0))
          .on_press(move || st_unlock.unlock_code_input.set(valid_code.clone()))
          .child(text("填入恢复码")),
      )
      .child(dynamic(move || {
        let _ = st_done.unlock_rev.get();
        if st_done.key_manager.is_unlocked(origin, ws_id) {
          return view()
            .test_id("test-unlocked-ok")
            .child(text("已成功解锁 Web策略测试"));
        }
        let st_cb = st_done.clone();
        let ki = key_info.clone();
        e2ee_locked_gate_pane(
          st_done.clone(),
          ws_id,
          dark_mode,
          Rc::new(move |_id, input| {
            let mut ki2 = ki.clone();
            ki2.allow_web_unlock = true;
            match st_cb
              .key_manager
              .unlock_with_recovery_code(origin, &ki2, &input, false)
            {
              Ok(_) => st_cb.bump_rev(),
              Err(_) => st_cb.unlock_error.set("恢复码错误".into()),
            }
          }),
          Rc::new(|_| {}),
        )
      }))
  }
}

#[test]
fn e2ee_web_unlock_disabled_blocks_browser_and_enabling_allows_recovery_unlock() {
  let mut config = EngineConfig::new(windowed_root::<WebBlockHarness>());
  config.viewport = size(px(900.0), px(700.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  // Initially Web unlock is disabled -> blocked banner shown, recovery input absent.
  app.wait_for("id:e2ee-web-unlock-blocked").unwrap();
  assert!(app.press("id:e2ee-unlock-submit").is_err());

  // Enable Web unlock -> recovery form appears and unlocks with valid recovery code.
  app.press("id:test-allow-web-unlock").unwrap();
  app.wait_for("id:e2ee-unlock-submit").unwrap();
  app.press("id:test-fill-valid-code").unwrap();
  app.press("id:e2ee-unlock-submit").unwrap();
  app.wait_for("id:test-unlocked-ok").unwrap();
}

#[test]
fn e2ee_encrypted_image_block_roundtrip_and_tamper_rejection() {
  let ws_id = Uuid::new_v4();
  let file_id = Uuid::new_v4();
  let fake_png = b"\x89PNG\r\n\x1a\nsecret-diagram-pixels".repeat(512);
  let (mut mcef, meta) =
    encrypt_image_for_e2ee_block(ws_id, file_id, &fake_png, "arch.png", "image/png").unwrap();
  assert_eq!(&mcef[..4], b"MCEF");
  assert_eq!(meta.name, "arch.png");
  assert_eq!(meta.mime, "image/png");
  assert_eq!(meta.plain_size, fake_png.len() as u64);

  let decrypted = decrypt_image_from_e2ee_block(ws_id, file_id, &mcef, &meta).unwrap();
  assert_eq!(decrypted, fake_png);

  // Tampering a single bit must fail AEAD verification.
  mcef[20] ^= 0x80;
  assert!(decrypt_image_from_e2ee_block(ws_id, file_id, &mcef, &meta).is_err());
}
