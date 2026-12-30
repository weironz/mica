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
    !app.screen().matches("id:ws-create-e2ee-trigger").unwrap(),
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

  // 6. Toggle browser unlock policy, desktop keychain persistence, rotate recovery code,
  //    verify rotated code offline (without locking), and check .txt download button.
  app.press("id:e2ee-settings-web-unlock-toggle").unwrap();
  app.wait_for("已禁止在浏览器中解锁此工作区").unwrap();
  app.wait_for("id:e2ee-settings-keychain-toggle").unwrap();
  app.press("id:e2ee-settings-keychain-toggle").unwrap();
  app.press("id:e2ee-settings-rotate-btn").unwrap();
  app.wait_for("id:e2ee-rotated-recovery-display").unwrap();
  app.wait_for("id:e2ee-download-rotated-btn").unwrap();
  let rotated_code = app
    .screen()
    .texts()
    .into_iter()
    .find(|t| t.split('-').count() >= 8 && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
    .expect("rotated recovery code must be rendered on screen")
    .to_string();
  app
    .type_text("id:e2ee-verify-recovery-input", &rotated_code)
    .unwrap();
  app.press("id:e2ee-verify-recovery-btn").unwrap();
  app.wait_for("✓ 恢复码校验通过，备份有效").unwrap();

  // 7. Lock workspace immediately -> locked gate pane & desktop keychain checkbox must appear.
  app.press("id:e2ee-settings-lock-btn").unwrap();
  app.wait_for("id:e2ee-locked-pane").unwrap();
  app.wait_for("id:e2ee-remember-keychain-toggle").unwrap();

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
      epoch_links: vec![],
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

  // Enable Web unlock -> recovery form appears (WITHOUT desktop keychain checkbox!) and unlocks.
  app.press("id:test-allow-web-unlock").unwrap();
  app.wait_for("id:e2ee-unlock-submit").unwrap();
  assert!(
    !app
      .screen()
      .matches("id:e2ee-remember-keychain-toggle")
      .unwrap(),
    "Web clients must never show the desktop OS keychain remember toggle"
  );
  app.press("id:test-fill-valid-code").unwrap();
  app.press("id:e2ee-unlock-submit").unwrap();
  app.wait_for("id:test-unlocked-ok").unwrap();
}

#[test]
fn e2ee_mcef_image_block_pipeline_stores_only_ciphertext_in_cas_and_purges_on_lock() {
  struct McefImageHarness;
  impl Component for McefImageHarness {
    type Props = ();
    type Event = NoEvent;
    fn view(_props: Self::Props, _scope: Scope<Self::Event>) -> impl IntoElement {
      let origin = signal("local".to_string());
      let kdf = RecoveryKdfParams::fast_for_test();
      let (req, _code, wmk) =
        E2eeKeyManager::prepare_create_workspace("加密图片测试", true, &kdf).unwrap();
      let ws_id = req.workspace_id;
      let e2ee = E2eeAppState::new(E2eeKeyManager::in_memory());
      e2ee
        .key_manager
        .install_key("local", ws_id, 1, wmk, false)
        .unwrap();
      e2ee.register_encrypted_workspace(E2eeWorkspaceUiMeta {
        workspace_id: ws_id,
        key_epoch: 1,
        allow_web_unlock: true,
        encrypted_name_b64: req.encrypted_name_b64,
        key_info: None,
      });

      let bridge = mica_rust::editor_bridge::MicaDocumentBridge::from_markdown("hello");
      let img_ctx = mica_rust::image_blocks::ImageContext::new(
        signal(false),
        signal(String::new()),
        signal(ws_id),
        signal(Some(Uuid::new_v4())),
        Rc::new(std::cell::RefCell::new(
          mica_rust::net::CloudConnector::new(Default::default()),
        )),
        signal(true),
      )
      .with_e2ee_state(e2ee.clone(), origin);

      let png_payload = b"\x89PNG\r\n\x1a\nmcef-secret-image-body".repeat(64);
      let status = signal("idle".to_string());

      let br_run = bridge.clone();
      let ctx_run = img_ctx.clone();
      let ctx_eff = img_ctx.clone();
      let e2_eff = e2ee.clone();
      let png_run = png_payload.clone();
      let png_eff = png_payload.clone();
      let ctx_check = img_ctx.clone();
      let awaiting_restore = signal(false);
      let br_eff = bridge.clone();
      effect(move || {
        let _ = ctx_eff.decrypted_e2ee_rev.get();
        if !awaiting_restore.get() {
          return;
        }
        let Some(img_blk) = (0..br_eff.block_len())
          .filter_map(|i| br_eff.block_at(i))
          .find(|b| b.kind == "image")
        else {
          return;
        };
        let restored = mica_rust::image_blocks::resolve_image_block(&img_blk, &ctx_eff);
        if restored.display_uri.is_empty() {
          return;
        }
        let (_mime, plain) = mica_rust::clipboard_platform::decode_data_uri(&restored.display_uri)
          .expect("restored data URI decodes cleanly");
        assert_eq!(plain, png_eff);
        awaiting_restore.set(false);
        // Locking the workspace must immediately purge in-memory decrypted images.
        e2_eff.lock_workspace("local", ws_id);
        status.set("mcef-ok".to_string());
      });
      view()
        .size_full()
        .child(
          nsh_base::button()
            .test_id("run-mcef-image-test")
            .w(px(180.0))
            .h(px(36.0))
            .on_press(move || {
              mica_rust::image_blocks::insert_image_from_bytes(
                br_run.clone(),
                ctx_run.clone(),
                png_run.clone(),
                "secret.png".into(),
                "image/png".into(),
                "机密架构图".into(),
              );
              let img_blk = (0..br_run.block_len())
                .filter_map(|i| br_run.block_at(i))
                .find(|b| b.kind == "image")
                .expect("encrypted image block must be inserted");
              let resolved = mica_rust::image_blocks::resolve_image_block(&img_blk, &ctx_run);
              let fid = resolved.file_id.clone().expect("file_id present");
              let meta = resolved
                .e2ee_file
                .clone()
                .expect("e2ee_file metadata present");
              assert_eq!(meta.name, "secret.png");
              assert!(resolved.display_uri.starts_with("data:image/png;base64,"));

              // Verify Desktop CAS on disk contains ONLY MCEF ciphertext, NEVER raw PNG!
              let cas_bytes = mica_rust::image_blocks::cas_read_blob(&fid)
                .expect("MCEF ciphertext mirrored in Desktop CAS");
              assert_eq!(&cas_bytes[..4], b"MCEF");
              assert_ne!(&cas_bytes[..4], b"\x89PNG");

              // Drop memory cache -> decrypt asynchronously off UI thread from CAS MCEF ciphertext.
              ctx_run.clear_decrypted_e2ee_cache();
              assert!(
                mica_rust::image_blocks::resolve_image_block(&img_blk, &ctx_run)
                  .display_uri
                  .is_empty()
              );
              awaiting_restore.set(true);
              mica_rust::image_blocks::ensure_e2ee_image_decrypted(
                ctx_run.clone(),
                ws_id,
                fid.clone(),
                meta,
              );
            })
            .child(text(move || status.get())),
        )
        .child(text(move || {
          let _ = ctx_check.decrypted_e2ee_rev.get();
          if status.get() == "mcef-ok" && ctx_check.decrypted_e2ee_images.borrow().is_empty() {
            "cache-purged".to_string()
          } else {
            "cache-active".to_string()
          }
        }))
    }
  }

  let mut config = EngineConfig::new(windowed_root::<McefImageHarness>());
  config.viewport = size(px(640.0), px(400.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:run-mcef-image-test").unwrap();
  app.press("id:run-mcef-image-test").unwrap();
  app.wait_for("mcef-ok").unwrap();
  app.wait_for("cache-purged").unwrap();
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

#[test]
fn e2ee_mobile_viewport_pairing_layout_grouped_sas_and_copy() {
  struct MobilePairingHarness;
  impl Component for MobilePairingHarness {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl IntoElement {
      let ws_id = Uuid::new_v4();
      let e2ee = E2eeAppState::new(E2eeKeyManager::in_memory());
      e2ee.register_encrypted_workspace(E2eeWorkspaceUiMeta {
        workspace_id: ws_id,
        key_epoch: 1,
        allow_web_unlock: true,
        encrypted_name_b64: String::new(),
        key_info: None,
      });
      let dm = signal(false);
      let e2_pair = e2ee.clone();
      mica_rust::e2ee_views::e2ee_locked_gate_pane(
        e2ee,
        ws_id,
        dm,
        Rc::new(|_, _| {}),
        Rc::new(move |_| {
          e2_pair.active_pairing_id.set(Some(Uuid::new_v4()));
          e2_pair.active_pairing_sas.set(Some("482917".to_string()));
        }),
      )
    }
  }

  let mut config = EngineConfig::new(windowed_root::<MobilePairingHarness>());
  // iPhone / compact Android phone viewport
  config.viewport = size(px(390.0), px(844.0));
  config.environment.os = nsh_core::platform::Os::Android;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("id:e2ee-locked-pane").unwrap();
  app.wait_for("id:e2ee-unlock-tab-pairing").unwrap();

  // Switch to trusted-device pairing tab and start pairing on phone viewport.
  app.press("id:e2ee-unlock-tab-pairing").unwrap();
  app.wait_for("id:e2ee-start-pairing-btn").unwrap();
  app.press("id:e2ee-start-pairing-btn").unwrap();
  app.wait_for("id:e2ee-pairing-sas-code").unwrap();
  app.wait_for("482 - 917").unwrap();
  app.wait_for("id:e2ee-copy-sas-btn").unwrap();
}

#[test]
fn e2ee_rotation_top_banner_and_missing_identity_member_hint() {
  use std::time::Duration;

  struct E2eeUxPolishHarness;
  impl Component for E2eeUxPolishHarness {
    type Props = ();
    type Event = NoEvent;
    fn view(_props: Self::Props, _scope: Scope<Self::Event>) -> impl IntoElement {
      let origin = signal("https://cloud.mica.test".to_string());
      let kdf = RecoveryKdfParams::fast_for_test();
      let (req, _code, wmk) =
        E2eeKeyManager::prepare_create_workspace("机密协作空间", true, &kdf).unwrap();
      let ws_id = req.workspace_id;
      let ws_sig = signal(ws_id);
      let ws_name = signal("机密协作空间".to_string());
      let dm = signal(false);

      let e2ee = E2eeAppState::new(E2eeKeyManager::in_memory());
      e2ee
        .key_manager
        .install_key("https://cloud.mica.test", ws_id, 1, wmk, false)
        .unwrap();
      e2ee.register_encrypted_workspace(E2eeWorkspaceUiMeta {
        workspace_id: ws_id,
        key_epoch: 1,
        allow_web_unlock: true,
        encrypted_name_b64: req.encrypted_name_b64,
        key_info: None,
      });
      e2ee.e2ee_rotation_required.set(true);
      e2ee
        .e2ee_members
        .set(vec![mica_api_types::e2ee::E2eeMemberKeyStatus {
          user_id: Uuid::new_v4(),
          display_name: "Bob 新成员".to_string(),
          email: "bob@mica.test".to_string(),
          role: "editor".to_string(),
          has_identity_key: false,
          has_current_epoch_wrap: false,
          pk_x25519_b64: None,
          pk_mlkem_b64: None,
          wrapped_epoch: None,
          recipient_key_id_b64: None,
          approval_tag_b64: None,
        }]);

      let rotated_flag = signal(false);
      let e2_rot = e2ee.clone();
      let on_rotate: Rc<dyn Fn(Uuid, Option<Uuid>)> = Rc::new(move |_ws, _revoke| {
        e2_rot.e2ee_rotation_required.set(false);
        rotated_flag.set(true);
      });
      let hooks = mica_rust::e2ee_views::E2eeSettingsHooks {
        state: e2ee.clone(),
        active_origin: origin,
        active_workspace_id: ws_sig,
        workspace_name: ws_name,
        on_toggle_web_unlock: Rc::new(|_, _| {}),
        on_toggle_keychain_remember: Rc::new(|_, _| {}),
        on_rotate_recovery: Rc::new(|_| {}),
        on_verify_recovery: Rc::new(|_, _| {}),
        on_lock_now: Rc::new(|_| {}),
        on_open_pairings: Rc::new(|| {}),
        on_refresh_members: Rc::new(|_| {}),
        on_grant_member_wrap: Rc::new(|_, _| {}),
        on_rotate_epoch: on_rotate.clone(),
        on_confirm_rotation: Rc::new(|_| {}),
      };
      view()
        .size_full()
        .flex_col()
        .child(mica_rust::e2ee_views::e2ee_workspace_rotation_banner(
          e2ee,
          origin,
          ws_sig,
          dm,
          on_rotate,
          Rc::new(|| {}),
        ))
        .child(scroll().flex_1().p_4().child(
          mica_rust::e2ee_views::e2ee_workspace_settings_section(hooks, dm),
        ))
    }
  }

  let mut config = EngineConfig::new(windowed_root::<E2eeUxPolishHarness>());
  config.viewport = size(px(1080.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  // 1. Top workspace rotation banner & missing-identity guidance + copy button appear.
  app.wait_for("id:e2ee-workspace-rotation-banner").unwrap();
  app.wait_for("id:e2ee-missing-identity-hint").unwrap();
  app.wait_for("id:e2ee-member-copy-invite-hint-0").unwrap();

  // 2. Clicking `复制激活提醒` gives immediate feedback to the owner.
  app.press("id:e2ee-member-copy-invite-hint-0").unwrap();
  app
    .wait_for(
      "已复制加密身份激活提醒（Bob 新成员），对方登录最新版 Mica 后点击「刷新成员」即可分发密钥",
    )
    .unwrap();

  // 3. Clicking `立即轮换至 v2` in the top banner clears the warning banner cleanly.
  app.press("id:e2ee-banner-rotate-now-btn").unwrap();
  app
    .wait_for_gone(
      "id:e2ee-workspace-rotation-banner",
      Duration::from_millis(600),
    )
    .unwrap();
}

#[test]
fn regression_e2ee_workspace_blocks_workspace_ai_qa_zero_knowledge() {
  use std::{cell::RefCell, collections::HashMap, rc::Rc};

  #[derive(Default)]
  struct E2eeAiQaGuardHarness;

  impl Component for E2eeAiQaGuardHarness {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl IntoElement {
      let dm = signal(false);
      let ws_id = Uuid::new_v4();
      let origin = signal("https://cloud.mica.test".to_string());
      let ws_sig = signal(ws_id);
      let e2ee = mica_rust::e2ee_views::E2eeAppState::new(mica_client::E2eeKeyManager::in_memory());
      e2ee.register_encrypted_workspace(mica_rust::e2ee_views::E2eeWorkspaceUiMeta {
        workspace_id: ws_id,
        key_epoch: 1,
        allow_web_unlock: true,
        encrypted_name_b64: String::new(),
        key_info: None,
      });

      let qa_state = mica_rust::workspace_ai_qa::WorkspaceAiQaState::new();
      qa_state.open.set(true);

      let vault = Rc::new(mica_client::storage::VaultStore::in_memory());
      let cc = Rc::new(RefCell::new(mica_rust::net::CloudConnector::new(
        mica_rust::net::CloudConfig {
          server_url: "https://cloud.mica.test".to_string(),
          access_token: None,
          email: None,
        },
      )));
      let tree = Rc::new(RefCell::new(mica_client::PageTreeModel::default()));
      let docs = Rc::new(RefCell::new(HashMap::new()));

      mica_rust::workspace_ai_qa::workspace_ai_qa_modal(
        mica_rust::workspace_ai_qa::WorkspaceAiQaProps {
          state: qa_state,
          app_owner: Owner::current(),
          tree,
          docs_store: docs,
          vault,
          cloud_connector: cc,
          e2ee_state: e2ee,
          active_origin: origin,
          active_workspace_id: ws_sig,
          overview_folder: signal(None),
          is_cloud_signed_in: signal(true),
          dark_mode: dm,
          on_open_doc: Rc::new(|_, _| {}),
          on_create_summary_page: None,
        },
      )
    }
  }

  let mut config = EngineConfig::new(windowed_root::<E2eeAiQaGuardHarness>());
  config.viewport = size(px(1080.0), px(820.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();

  // Must display the zero-knowledge E2EE block banner and hide all AI input/submission controls.
  app.wait_for("id:workspace-ai-qa-modal").unwrap();
  app.wait_for("id:ai-qa-e2ee-blocked-banner").unwrap();
  assert!(
    !app.screen().matches("id:ai-qa-input").unwrap(),
    "e2ee_v1 workspace must never render Workspace AI Q&A prompt input"
  );
  assert!(
    !app.screen().matches("id:ai-qa-submit-btn").unwrap(),
    "e2ee_v1 workspace must never render Workspace AI Q&A submit button"
  );
}
