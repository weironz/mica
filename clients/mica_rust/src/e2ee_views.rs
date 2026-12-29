//! End-to-end encrypted workspace (`e2ee_v1`) L3 UI components & reactive state.
//!
//! Houses all Phase 1 E2EE UI surfaces in a dedicated module so root shell files
//! stay compact:
//! - [`create_e2ee_workspace_modal`]: Create encrypted workspace wizard with
//!   Web unlock toggle, 256-bit recovery code display, copy action, and
//!   mandatory "saved recovery code" confirmation checkbox.
//! - [`e2ee_locked_gate_pane`]: Main-pane unlock gate shown for locked `e2ee_v1`
//!   workspaces (Recovery Code tab + Hybrid X25519+ML-KEM-768 Device Pairing
//!   tab + browser unlock policy block banner).
//! - [`e2ee_workspace_settings_section`]: Workspace Settings E2EE controls
//!   (badge, browser unlock policy toggle, recovery code rotation, lock now,
//!   pairing approvals, and Phase 1 feature boundary notice).

use crate::i18n::{t, text, tf, ui};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use mica_api_types::e2ee::{
  CreateE2eeWorkspaceRequest, E2eeFileBlockMeta, E2eeMemberKeyStatus, E2eeWorkspaceKeyInfo,
  PairingRecord,
};
use mica_client::E2eeKeyManager;
use mica_crypto::{PairingApprover, RecoveryKdfParams, WorkspaceMasterKey};
use nsh_base::{button, input};
use nsh_core::{
  SubmitBehavior,
  element::set_clipboard_text,
  geometry::{px, relative},
  prelude::*,
};
use uuid::Uuid;

use crate::{
  cloud_sync::TaskError,
  e2ee_identity_views::{IdentityActionsSlot, IdentityStatus, identity_card},
  e2ee_pairing::PairingApprovalActions,
  e2ee_rotation::{RotationReview, grant_review_card, rotation_review_card},
  mica_icons,
  mica_theme::palette,
};

/// Cached E2EE metadata for a workspace known to the L3 shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct E2eeWorkspaceUiMeta {
  pub workspace_id: Uuid,
  pub key_epoch: i32,
  pub allow_web_unlock: bool,
  pub encrypted_name_b64: String,
  pub key_info: Option<E2eeWorkspaceKeyInfo>,
}

/// A pending device pairing item rendered in the trusted-device approval modal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingPairingItem {
  pub record: PairingRecord,
  /// Set once the new device has answered and both sides can show a code.
  pub sas_code: Option<String>,
}

/// Shared slot holding the root-installed pending-pairings refresh callback.
pub type RefreshPairingsSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

#[cfg(test)]
thread_local! {
  /// Key manager for the next app this test thread starts.
  pub(crate) static TEST_KEYS: std::cell::RefCell<Option<E2eeKeyManager>> =
    const { std::cell::RefCell::new(None) };
}

/// Reactive state & L2 key manager handle for `e2ee_v1` workspaces.
#[derive(Clone)]
pub struct E2eeAppState {
  pub key_manager: E2eeKeyManager,
  pub encrypted_workspaces: Signal<HashMap<Uuid, E2eeWorkspaceUiMeta>>,
  /// Incremented on every lock/unlock/register transition to drive reactive views.
  pub unlock_rev: Signal<u64>,
  /// Whether this instance should enforce Web browser unlock policies.
  pub is_web_client: Signal<bool>,

  // Create Encrypted Workspace wizard state
  pub create_modal_open: Signal<bool>,
  pub create_name: Signal<String>,
  pub create_allow_web_unlock: Signal<bool>,
  /// `0` = enter name & options, `1` = save generated recovery code & confirm.
  pub create_step: Signal<u8>,
  pub create_recovery_code: Signal<String>,
  pub create_recovery_copied: Signal<bool>,
  pub create_saved_confirmed: Signal<bool>,
  pub create_error: Signal<String>,
  pub create_busy: Signal<bool>,
  pub pending_create: Rc<RefCell<Option<(CreateE2eeWorkspaceRequest, WorkspaceMasterKey, String)>>>,

  // Locked gate state
  /// `0` = recovery code unlock, `1` = trusted device pairing.
  pub unlock_tab: Signal<u8>,
  pub unlock_code_input: Signal<String>,
  pub unlock_error: Signal<String>,
  pub unlock_busy: Signal<bool>,
  /// Desktop-only preference: persist unlocked WMK in OS keychain (`Windows 凭据管理器`
  /// / `macOS 钥匙串` / `Linux 系统钥匙串`). Ignored & always false on Web (`wasm32`).
  pub remember_on_device: Signal<bool>,
  pub active_pairing_id: Signal<Option<Uuid>>,
  pub active_pairing_sas: Signal<Option<String>>,

  // Trusted-device pairing approval modal
  pub approval_modal_open: Signal<bool>,
  pub pending_approvals: Signal<Vec<PendingPairingItem>>,
  pub approval_status: Signal<String>,
  /// The one request being checked right now, and once its code is known the
  /// approver that can seal the keys for it.
  pub checking_pairing: Signal<Option<Uuid>>,
  pub verified_approver: Rc<RefCell<Option<(Uuid, PairingApprover)>>>,
  pub on_refresh_pairings: RefreshPairingsSlot,

  // Workspace Settings E2EE feedback & offline recovery verification
  pub rotated_recovery_code: Signal<Option<String>>,
  /// The code above may or may not have taken effect: the server's answer was lost.
  pub rotated_recovery_unconfirmed: Signal<bool>,
  pub settings_feedback: Signal<Option<(String, bool)>>,
  pub verify_code_input: Signal<String>,
  pub verify_feedback: Signal<Option<(String, bool)>>,

  // Phase 3 Multi-Member E2EE Collaboration & Epoch Rotation
  pub e2ee_members: Signal<Vec<E2eeMemberKeyStatus>>,
  pub e2ee_rotation_required: Signal<bool>,
  pub member_action_busy: Signal<bool>,
  /// Member whose safety code is being compared before the first grant.
  pub grant_review: Signal<Option<E2eeMemberKeyStatus>>,
  /// A rotation waiting for a person to check changed member keys.
  pub rotation_review: Signal<Option<RotationReview>>,

  // The account's long-term identity on this device
  pub account_user_id: Signal<Option<Uuid>>,
  pub identity_status: Signal<IdentityStatus>,
  /// What others compare before trusting this account's key.
  pub identity_safety_code: Signal<Option<String>>,
  pub identity_busy: Signal<bool>,
  pub identity_backup_code: Signal<Option<String>>,
  pub identity_code_input: Signal<String>,
  pub identity_feedback: Signal<Option<(String, bool)>>,
  pub identity_reset_armed: Signal<bool>,
  pub identity_actions: IdentityActionsSlot,
}

impl E2eeAppState {
  pub fn new(key_manager: E2eeKeyManager) -> Self {
    Self {
      key_manager,
      encrypted_workspaces: signal(HashMap::new()),
      unlock_rev: signal(0),
      is_web_client: signal(cfg!(target_arch = "wasm32")),
      create_modal_open: signal(false),
      create_name: signal(String::new()),
      create_allow_web_unlock: signal(true),
      create_step: signal(0),
      create_recovery_code: signal(String::new()),
      create_recovery_copied: signal(false),
      create_saved_confirmed: signal(false),
      create_error: signal(String::new()),
      create_busy: signal(false),
      pending_create: Rc::new(RefCell::new(None)),
      unlock_tab: signal(0),
      unlock_code_input: signal(String::new()),
      unlock_error: signal(String::new()),
      unlock_busy: signal(false),
      remember_on_device: signal(!cfg!(target_arch = "wasm32")),
      active_pairing_id: signal(None),
      active_pairing_sas: signal(None),
      approval_modal_open: signal(false),
      pending_approvals: signal(Vec::new()),
      approval_status: signal(String::new()),
      checking_pairing: signal(None),
      verified_approver: Rc::new(RefCell::new(None)),
      on_refresh_pairings: Rc::new(RefCell::new(None)),
      rotated_recovery_code: signal(None),
      rotated_recovery_unconfirmed: signal(false),
      settings_feedback: signal(None),
      verify_code_input: signal(String::new()),
      verify_feedback: signal(None),
      e2ee_members: signal(Vec::new()),
      e2ee_rotation_required: signal(false),
      member_action_busy: signal(false),
      grant_review: signal(None),
      rotation_review: signal(None),
      account_user_id: signal(None),
      identity_status: signal(IdentityStatus::Unknown),
      identity_safety_code: signal(None),
      identity_busy: signal(false),
      identity_backup_code: signal(None),
      identity_code_input: signal(String::new()),
      identity_feedback: signal(None),
      identity_reset_armed: signal(false),
      identity_actions: Rc::new(RefCell::new(None)),
    }
  }

  /// Forget everything shown on behalf of one account.
  pub(crate) fn reset_account(&self, user_id: Option<Uuid>) {
    self.account_user_id.set(user_id);
    self.identity_status.set(IdentityStatus::Unknown);
    self.identity_safety_code.set(None);
    self.identity_busy.set(false);
    self.identity_backup_code.set(None);
    self.identity_code_input.set(String::new());
    self.identity_feedback.set(None);
    self.identity_reset_armed.set(false);
    self.active_pairing_id.set(None);
    self.active_pairing_sas.set(None);
    self.pending_approvals.set(Vec::new());
    self.approval_status.set(String::new());
    self.checking_pairing.set(None);
    *self.verified_approver.borrow_mut() = None;
    self.rotated_recovery_code.set(None);
    self.rotated_recovery_unconfirmed.set(false);
    self.e2ee_members.set(Vec::new());
    self.member_action_busy.set(false);
    self.grant_review.set(None);
    self.rotation_review.set(None);
  }

  /// Update what is known about a workspace from fresh key info.
  pub(crate) fn remember_key_info(&self, key_info: &E2eeWorkspaceKeyInfo) {
    self.register_encrypted_workspace(E2eeWorkspaceUiMeta {
      workspace_id: key_info.workspace_id,
      key_epoch: key_info.key_epoch,
      allow_web_unlock: key_info.allow_web_unlock,
      encrypted_name_b64: key_info.encrypted_name_b64.clone(),
      key_info: Some(key_info.clone()),
    });
  }

  /// The server is at `epoch`: with only an older key the workspace is locked.
  pub(crate) fn note_current_epoch(&self, ws_id: Uuid, epoch: i32) {
    if let Some(mut meta) = self.workspace_meta(ws_id)
      && meta.key_epoch < epoch
    {
      meta.key_epoch = epoch;
      meta.key_info = None;
      self.register_encrypted_workspace(meta);
    }
  }

  /// Human-readable name of the active desktop keychain / persistence backend.
  pub fn persistence_backend_label(&self) -> &'static str {
    if self.is_web_client.get_untracked() {
      t!("仅内存")
    } else {
      self.key_manager.persistence_backend_label()
    }
  }

  /// True when Desktop should persist the WMK in the OS keychain for this session.
  pub fn should_persist_key(&self) -> bool {
    !self.is_web_client.get_untracked() && self.remember_on_device.get_untracked()
  }

  /// True when an entry for `(origin, ws_id)` is stored in the OS keychain.
  pub fn is_workspace_remembered(&self, origin: &str, ws_id: Uuid) -> bool {
    let _ = self.unlock_rev.get();
    if self.is_web_client.get_untracked() {
      return false;
    }
    self.key_manager.has_persisted_key(origin, ws_id)
  }

  pub fn bump_rev(&self) {
    self.unlock_rev.update(|n| *n = n.wrapping_add(1));
  }

  pub fn is_workspace_encrypted(&self, ws_id: Uuid) -> bool {
    let _ = self.unlock_rev.get();
    self.encrypted_workspaces.get().contains_key(&ws_id)
  }

  pub fn is_workspace_locked(&self, origin: &str, ws_id: Uuid) -> bool {
    let _ = self.unlock_rev.get();
    if !self.encrypted_workspaces.get().contains_key(&ws_id) {
      return false;
    }
    // Holding only an older epoch's key (the workspace was rotated elsewhere)
    // is locked too: nothing new can be read, and nothing written is accepted.
    let current = self
      .encrypted_workspaces
      .get()
      .get(&ws_id)
      .map_or(1, |meta| meta.key_epoch.max(1) as u32);
    self
      .key_manager
      .get_key(origin, ws_id)
      .is_none_or(|(held, _)| held < current)
  }

  pub fn workspace_meta(&self, ws_id: Uuid) -> Option<E2eeWorkspaceUiMeta> {
    let _ = self.unlock_rev.get();
    self.encrypted_workspaces.get().get(&ws_id).cloned()
  }

  pub fn open_create_wizard_with_name(&self, initial_name: String) {
    self.create_name.set(initial_name);
    self.create_allow_web_unlock.set(true);
    self.create_step.set(0);
    self.create_recovery_code.set(String::new());
    self.create_recovery_copied.set(false);
    self.create_saved_confirmed.set(false);
    self.create_error.set(String::new());
    self.create_busy.set(false);
    *self.pending_create.borrow_mut() = None;
    self.create_modal_open.set(true);
  }

  pub fn close_create_wizard(&self) {
    self.create_modal_open.set(false);
    self.create_recovery_code.set(String::new());
    *self.pending_create.borrow_mut() = None;
  }

  /// Generate `WMK`, 256-bit recovery code, and `CreateE2eeWorkspaceRequest`,
  /// advancing the wizard from Step 0 to Step 1 (recovery code backup screen).
  pub fn generate_wizard_keys(&self, fast_kdf: bool) -> Result<(), String> {
    let trimmed = self.create_name.get_untracked().trim().to_string();
    if trimmed.is_empty() {
      self.create_error.set(t!("请输入工作区名称").to_string());
      return Err("empty workspace name".to_string());
    }
    let allow_web = self.create_allow_web_unlock.get_untracked();
    let kdf = if fast_kdf {
      RecoveryKdfParams::fast_for_test()
    } else {
      RecoveryKdfParams::standard()
    };
    let (req, code, wmk) = E2eeKeyManager::prepare_create_workspace(&trimmed, allow_web, &kdf)
      .map_err(|e| e.to_string())?;
    self.create_recovery_code.set(code.to_formatted_string());
    self.create_recovery_copied.set(false);
    self.create_saved_confirmed.set(false);
    self.create_error.set(String::new());
    *self.pending_create.borrow_mut() = Some((req, wmk, trimmed));
    self.create_step.set(1);
    Ok(())
  }

  /// Register a newly-created or discovered encrypted workspace's metadata.
  pub fn register_encrypted_workspace(&self, meta: E2eeWorkspaceUiMeta) {
    self.encrypted_workspaces.update(|m| {
      m.insert(meta.workspace_id, meta);
    });
    self.bump_rev();
  }

  /// Lock an encrypted workspace immediately in memory (and forget persisted key).
  pub fn lock_workspace(&self, origin: &str, ws_id: Uuid) {
    self.key_manager.lock_workspace(origin, ws_id, true);
    self.unlock_code_input.set(String::new());
    self.unlock_error.set(String::new());
    self.active_pairing_id.set(None);
    self.active_pairing_sas.set(None);
    self.bump_rev();
  }

  /// Update the local cached `allow_web_unlock` flag for a workspace.
  pub fn set_local_allow_web_unlock(&self, ws_id: Uuid, allow: bool) {
    self.encrypted_workspaces.update(|m| {
      if let Some(entry) = m.get_mut(&ws_id) {
        entry.allow_web_unlock = allow;
        if let Some(ki) = entry.key_info.as_mut() {
          ki.allow_web_unlock = allow;
        }
      }
    });
    self.bump_rev();
  }
}

/// Encrypt image bytes for an `e2ee_v1` workspace image block.
pub fn encrypt_image_for_e2ee_block(
  workspace_id: Uuid,
  file_id: Uuid,
  plain_bytes: &[u8],
  file_name: &str,
  mime_type: &str,
) -> Result<(Vec<u8>, E2eeFileBlockMeta), String> {
  E2eeKeyManager::encrypt_file_for_upload(workspace_id, file_id, plain_bytes, file_name, mime_type)
    .map_err(|e| e.to_string())
}

/// Decrypt an `MCEF` image blob downloaded for an `e2ee_v1` workspace image block.
pub fn decrypt_image_from_e2ee_block(
  workspace_id: Uuid,
  file_id: Uuid,
  mcef_bytes: &[u8],
  meta: &E2eeFileBlockMeta,
) -> Result<Vec<u8>, String> {
  E2eeKeyManager::decrypt_downloaded_file(workspace_id, file_id, mcef_bytes, meta)
    .map_err(|e| e.to_string())
}

// ============================================================================
// 1. Create Encrypted Workspace Wizard Modal
// ============================================================================

/// Two-step modal for creating an `e2ee_v1` encrypted workspace.
///
/// `fast_kdf` should be `false` in production (Argon2id 64 MiB / t=3) and may be
/// `true` in headless UI tests to keep test runs fast.
pub fn create_e2ee_workspace_modal(
  state: E2eeAppState,
  dark_mode: Signal<bool>,
  fast_kdf: bool,
  on_commit: Rc<dyn Fn(CreateE2eeWorkspaceRequest, WorkspaceMasterKey, String)>,
) -> impl IntoElement {
  when(
    {
      let s = state.clone();
      move || s.create_modal_open.get()
    },
    {
      let state = state.clone();
      let on_commit = on_commit.clone();
      move || {
        let st_bg = state.clone();
        let st_close = state.clone();
        let st_body = state.clone();
        let commit_cb = on_commit.clone();

        view()
          .test_id("e2ee-create-backdrop")
          .absolute()
          .inset_0()
          .z_index(70)
          .items_center()
          .justify_center()
          .bg(move || palette(dark_mode.get()).backdrop)
          .child(
            button()
              .test_id("e2ee-create-backdrop-dismiss")
              .accessibility_label(ui("关闭新建加密工作区"))
              .absolute()
              .inset_0()
              .on_press(move || st_bg.close_create_wizard()),
          )
          .child(
            view()
              .test_id("e2ee-create-modal")
              .w(px(460.0))
              .max_w(relative(0.92))
              .rounded(px(12.0))
              .border_1()
              .border_color(move || palette(dark_mode.get()).border_normal)
              .bg(move || palette(dark_mode.get()).surface_overlay)
              .overflow_hidden()
              .shadow_md()
              .z_index(71)
              .child(
                view()
                  .h(px(50.0))
                  .px(px(20.0))
                  .flex_row()
                  .items_center()
                  .justify_between()
                  .border_b_1()
                  .border_color(move || palette(dark_mode.get()).border_subtle)
                  .child(
                    text("🔒 新建端到端加密工作区")
                      .text_size(px(15.5))
                      .font_weight(FontWeight::SEMIBOLD)
                      .text_color(move || palette(dark_mode.get()).text_primary),
                  )
                  .child(
                    button()
                      .test_id("e2ee-create-close")
                      .accessibility_label(ui("关闭"))
                      .w(px(26.0))
                      .h(px(26.0))
                      .items_center()
                      .justify_center()
                      .rounded(px(6.0))
                      .on_press(move || st_close.close_create_wizard())
                      .child(dynamic(move || {
                        mica_icons::close_sm(palette(dark_mode.get()).text_faint_hex)
                      })),
                  ),
              )
              .child(dynamic(move || {
                let p = palette(dark_mode.get());
                let step = st_body.create_step.get();
                if step == 0 {
                  render_create_step_zero(st_body.clone(), dark_mode, fast_kdf, p)
                } else {
                  render_create_step_one(st_body.clone(), dark_mode, commit_cb.clone(), p)
                }
              })),
          )
      }
    },
  )
}

fn render_create_step_zero(
  st: E2eeAppState,
  dark_mode: Signal<bool>,
  fast_kdf: bool,
  p: crate::mica_theme::MicaPalette,
) -> View {
  let st_in = st.clone();
  let st_in_val = st.clone();
  let st_toggle = st.clone();
  let st_gen = st.clone();
  let st_cancel = st.clone();
  let allow_web = st.create_allow_web_unlock.get();
  let err = st.create_error.get();

  let mut body = view()
    .w_full()
    .p(px(20.0))
    .gap(px(14.0))
    .child(
      view()
        .w_full()
        .p(px(12.0))
        .rounded(px(8.0))
        .bg(p.surface_sunken)
        .gap(px(4.0))
        .child(
          text("零知识端到端加密（e2ee_v1）")
            .text_size(px(13.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.text_primary),
        )
        .child(
          text(
            "所有文档、标题与图片均在您的设备本地加密后上传，服务器无法解密或查看内容。目前只支持自己在多台设备上使用，不支持邀请成员、公开分享与云端 AI；请务必保存恢复码，丢失后无法找回。",
          )
          .text_size(px(12.0))
          .text_color(p.text_muted),
        ),
    )
    .child(
      view()
        .w_full()
        .gap(px(6.0))
        .child(
          text("工作区名称")
            .text_size(px(12.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.text_muted),
        )
        .child(
          input()
            .test_id("e2ee-create-name-input")
            .auto_focus(true)
            .submit_behavior(SubmitBehavior::Submit)
            .placeholder(ui("例如：个人隐私保险库"))
            .w_full()
            .h(px(36.0))
            .px_3()
            .rounded(px(6.0))
            .border_1()
            .border_color(p.border_normal)
            .bg(p.surface_base)
            .text_size(px(13.5))
            .text_color(p.text_primary)
            .value(move || st_in_val.create_name.get())
            .on_change(move |v: &str| {
              st_in.create_name.set(v.to_owned());
              st_in.create_error.set(String::new());
            }),
        ),
    )
    .child(
      button()
        .test_id("e2ee-create-web-unlock-toggle")
        .accessibility_label(ui("允许在浏览器中解锁"))
        .w_full()
        .p(px(10.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.surface_base)
        .flex_row()
        .items_center()
        .justify_between()
        .on_press(move || {
          st_toggle.create_allow_web_unlock.update(|b| *b = !*b);
        })
        .child(
          view()
            .flex_1()
            .gap(px(2.0))
            .child(
              text("允许在浏览器（Web）中解锁")
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_primary),
            )
            .child(
              text("关闭后仅允许桌面端/移动端解锁；开启时 Web 端密钥仅驻留内存，不落盘。")
                .text_size(px(11.5))
                .text_color(p.text_muted),
            ),
        )
        .child(
          text(if allow_web { "已开启" } else { "已禁止" })
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if allow_web { p.accent } else { p.text_faint }),
        ),
    );

  if !err.is_empty() {
    body = body.child(
      text(err)
        .test_id("e2ee-create-error")
        .text_size(px(12.0))
        .text_color(p.danger),
    );
  }

  let _ = dark_mode;
  body.child(
    view()
      .w_full()
      .pt(px(4.0))
      .flex_row()
      .items_center()
      .justify_end()
      .gap_2()
      .child(
        button()
          .test_id("e2ee-create-cancel")
          .px_3()
          .h(px(34.0))
          .items_center()
          .justify_center()
          .rounded(px(6.0))
          .on_press(move || st_cancel.close_create_wizard())
          .child(text("取消").text_size(px(13.0)).text_color(p.text_muted)),
      )
      .child(
        button()
          .test_id("e2ee-create-next")
          .px_4()
          .h(px(34.0))
          .items_center()
          .justify_center()
          .rounded(px(6.0))
          .bg(p.accent)
          .on_press(move || {
            let _ = st_gen.generate_wizard_keys(fast_kdf);
          })
          .child(
            text("下一步：生成恢复码")
              .text_size(px(13.0))
              .font_weight(FontWeight::MEDIUM)
              .text_color(p.on_primary),
          ),
      ),
  )
}

/// Format a human-readable offline recovery key backup file (`.txt`) for Step 1
/// of the Create Encrypted Workspace wizard.
pub fn format_recovery_code_backup_txt(workspace_name: &str, recovery_code: &str) -> String {
  let ws = if workspace_name.trim().is_empty() {
    t!("Mica 加密工作区")
  } else {
    workspace_name.trim()
  };
  tf!(
    "Mica 端到端加密工作区恢复码（e2ee_v1）\n\
     ========================================\n\
     工作区名称：{ws}\n\
     256-bit 恢复码：{recovery_code}\n\
     \n\
     重要安全提示：\n\
     1. 请将此文件离线保存至加密盘、纸质备份或密码管理器，并及时删除临时下载副本。\n\
     2. Mica 服务器不持有任何明文密钥；若丢失所有已授权设备且遗失恢复码，数据将无法恢复。\n\
     3. 您可随时在「工作区设置 → 端到端加密」中轮换新的恢复码（旧恢复码立即失效）。\n",
    "Mica encrypted workspace recovery code (e2ee_v1)\n========================================\nWorkspace: {ws}\n256-bit recovery code: {recovery_code}\n\nImportant:\n1. Keep this file offline on an encrypted drive, on paper or in a password manager, and delete the downloaded copy.\n2. The Mica server holds no plaintext keys. If you lose every approved device and this code, the data can't be recovered.\n3. You can replace the recovery code at any time in Workspace settings → End-to-end encryption (the old one stops working immediately).\n"
  )
}

fn render_create_step_one(
  st: E2eeAppState,
  _dark_mode: Signal<bool>,
  on_commit: Rc<dyn Fn(CreateE2eeWorkspaceRequest, WorkspaceMasterKey, String)>,
  p: crate::mica_theme::MicaPalette,
) -> View {
  let code = st.create_recovery_code.get();
  let ws_name_snap = st.create_name.get();
  let copied = st.create_recovery_copied.get();
  let confirmed = st.create_saved_confirmed.get();
  let code_copy = code.clone();
  let code_dl = code.clone();
  let st_copy = st.clone();
  let st_check = st.clone();
  let st_back = st.clone();
  let st_confirm = st.clone();

  view()
    .w_full()
    .p(px(20.0))
    .gap(px(14.0))
    .child(
      text("请立即妥善保存您的 256-bit 恢复码")
        .text_size(px(14.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_primary),
    )
    .child(
      text("此恢复码仅显示一次。若您丢失所有已授权设备且未保存恢复码，服务器无法帮您恢复数据。")
        .text_size(px(12.0))
        .text_color(p.danger),
    )
    .child(
      view()
        .w_full()
        .p(px(14.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(p.border_normal)
        .bg(p.surface_sunken)
        .gap(px(8.0))
        .child(
          text(code)
            .test_id("e2ee-recovery-code-display")
            .text_size(px(13.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.text_primary),
        )
        .child(
          view()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
              button()
                .test_id("e2ee-copy-recovery-btn")
                .px_3()
                .h(px(28.0))
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .border_1()
                .border_color(p.border_normal)
                .bg(p.surface_base)
                .on_press(move || {
                  let txt = code_copy.clone();
                  spawn(async move {
                    let _ = set_clipboard_text(&txt).await;
                  });
                  st_copy.create_recovery_copied.set(true);
                })
                .child(
                  text(if copied {
                    "已复制恢复码 ✓"
                  } else {
                    "复制恢复码"
                  })
                  .text_size(px(12.0))
                  .text_color(p.text_primary),
                ),
            )
            .child(
              button()
                .test_id("e2ee-download-recovery-btn")
                .accessibility_label(ui("下载恢复码文本文件"))
                .px_3()
                .h(px(28.0))
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .border_1()
                .border_color(p.border_normal)
                .bg(p.surface_base)
                .on_press(move || {
                  let ws_clean =
                    crate::transfer::sanitize_filename(&ws_name_snap, "mica-e2ee-workspace");
                  let suggested = format!("mica-recovery-{ws_clean}.txt");
                  let bytes = format_recovery_code_backup_txt(&ws_name_snap, &code_dl).into_bytes();
                  spawn(async move {
                    let _ = crate::transfer::save_bytes_with_dialog(
                      &suggested,
                      "Text File",
                      &["txt"],
                      &bytes,
                    )
                    .await;
                  });
                })
                .child(
                  text("下载恢复码 (.txt)")
                    .text_size(px(12.0))
                    .text_color(p.text_primary),
                ),
            ),
        ),
    )
    .child(
      button()
        .test_id("e2ee-recovery-saved-checkbox")
        .accessibility_label(ui("我已妥善保存恢复码"))
        .w_full()
        .p(px(10.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(if confirmed { p.accent } else { p.border_subtle })
        .bg(p.surface_base)
        .flex_row()
        .items_center()
        .gap_2()
        .on_press(move || {
          st_check.create_saved_confirmed.update(|b| *b = !*b);
        })
        .child(
          text(if confirmed { "☑" } else { "☐" })
            .text_size(px(14.0))
            .text_color(if confirmed { p.accent } else { p.text_muted }),
        )
        .child(
          text("我已将恢复码安全保存在离线介质或密码管理器中")
            .text_size(px(12.5))
            .text_color(p.text_primary),
        ),
    )
    .child(
      view()
        .w_full()
        .pt(px(4.0))
        .flex_row()
        .items_center()
        .justify_between()
        .child(
          button()
            .test_id("e2ee-create-back")
            .px_3()
            .h(px(34.0))
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .on_press(move || st_back.create_step.set(0))
            .child(text("上一步").text_size(px(13.0)).text_color(p.text_muted)),
        )
        .child(
          button()
            .test_id("e2ee-create-confirm")
            .px_4()
            .h(px(34.0))
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .bg(if confirmed {
              p.accent
            } else {
              p.surface_sunken
            })
            .on_press(move || {
              if !st_confirm.create_saved_confirmed.get_untracked() {
                return;
              }
              let taken = st_confirm.pending_create.borrow_mut().take();
              if let Some((req, wmk, name)) = taken {
                st_confirm.close_create_wizard();
                on_commit(req, wmk, name);
              }
            })
            .child(
              text("确认创建加密工作区")
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if confirmed {
                  p.on_primary
                } else {
                  p.text_faint
                }),
            ),
        ),
    )
}

// ============================================================================
// 2. Locked Workspace Gate Pane (Recovery Code + Hybrid Pairing + Web Policy)
// ============================================================================

/// Full main-pane unlock gate rendered when the active workspace is `e2ee_v1`
/// and locked on the current device.
pub fn e2ee_locked_gate_pane(
  state: E2eeAppState,
  workspace_id: Uuid,
  dark_mode: Signal<bool>,
  on_unlock_recovery: Rc<dyn Fn(Uuid, String)>,
  on_start_pairing: Rc<dyn Fn(Uuid)>,
) -> View {
  let gate_width = signal(1024.0_f32);
  view()
    .test_id("e2ee-locked-pane")
    .w_full()
    .flex_1()
    .bg(move || palette(dark_mode.get()).surface_base)
    .on_layout(
      move |b: &nsh_core::geometry::Bounds<nsh_core::geometry::Points>| {
        let w = b.size.width.0;
        if w > 0.0 && (gate_width.get_untracked() - w).abs() > 2.0 {
          gate_width.set(w);
        }
      },
    )
    .child(
      scroll().w_full().h_full().child(
        view()
          .w_full()
          .min_h(px(420.0))
          .items_center()
          .justify_center()
          .p(px(16.0))
          // Room for the button that opens the sidebar.
          .pt(px(48.0))
          .child(dynamic(move || {
      let p = palette(dark_mode.get());
      let meta = state.workspace_meta(workspace_id);
      let is_web = state.is_web_client.get();
      let allow_web = meta.as_ref().map(|m| m.allow_web_unlock).unwrap_or(true);

      if is_web && !allow_web {
        return view().w_full().items_center().child(
          view()
          .test_id("e2ee-web-unlock-blocked")
          .w(px(420.0))
          .max_w(relative(0.92))
          .p(px(24.0))
          .rounded(px(12.0))
          .border_1()
          .border_color(p.border_normal)
          .bg(p.surface_overlay)
          .gap(px(10.0))
          .child(
            text("🔒 已禁止在浏览器中解锁")
              .text_size(px(16.0))
              .font_weight(FontWeight::SEMIBOLD)
              .text_color(p.text_primary),
          )
          .child(
            text("该端到端加密工作区在设置中关闭了「允许在浏览器中解锁」。请使用已签名的 Mica 桌面端或移动端客户端访问此工作区。")
              .text_size(px(13.0))
              .text_color(p.text_muted),
          ),
        );
      }

      let tab = state.unlock_tab.get();
      let err = state.unlock_error.get();
      let sas = state.active_pairing_sas.get();
      let waiting = state.active_pairing_id.get().is_some();
      let st_cancel = state.clone();
      let st_tab0 = state.clone();
      let st_tab1 = state.clone();
      let st_in = state.clone();
      let st_in_val = state.clone();
      let st_submit = state.clone();
      let on_unlock_btn = on_unlock_recovery.clone();
      let on_unlock_sub = on_unlock_recovery.clone();
      let on_pair = on_start_pairing.clone();

      let is_compact_mobile = gate_width.get() < 768.0;
      let mut card = view()
        .w(px(440.0))
        .max_w(relative(0.94))
        .p(px(if is_compact_mobile { 16.0 } else { 24.0 }))
        .rounded(px(12.0))
        .border_1()
        .border_color(p.border_normal)
        .bg(p.surface_overlay)
        .gap(px(14.0))
        .child(
          view()
            .gap(px(4.0))
            .child(
              text("🔒 端到端加密工作区已锁定")
                .text_size(px(16.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_primary),
            )
            .child(
              text(if is_web {
                "浏览器端密钥仅驻留当前页面内存，刷新或关闭标签页后自动清除。"
              } else {
                "请通过已信任设备配对授权，或输入 256-bit 恢复码在本地解密。"
              })
              .text_size(px(12.5))
              .text_color(p.text_muted),
            ),
        )
        .child(
          view()
            .w_full()
            .flex_row()
            .gap_2()
            .child(
              button()
                .test_id("e2ee-unlock-tab-recovery")
                .flex_1()
                .h(px(if is_compact_mobile { 40.0 } else { 32.0 }))
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .bg(if tab == 0 { p.accent } else { p.surface_sunken })
                .on_press(move || st_tab0.unlock_tab.set(0))
                .child(
                  text("输入恢复码解锁")
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if tab == 0 { p.on_primary } else { p.text_primary }),
                ),
            )
            .child(
              button()
                .test_id("e2ee-unlock-tab-pairing")
                .flex_1()
                .h(px(if is_compact_mobile { 40.0 } else { 32.0 }))
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .bg(if tab == 1 { p.accent } else { p.surface_sunken })
                .on_press(move || st_tab1.unlock_tab.set(1))
                .child(
                  text("从已信任设备配对")
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if tab == 1 { p.on_primary } else { p.text_primary }),
                ),
            ),
        );

      if tab == 0 {
        let remember_now = state.remember_on_device.get();
        let backend_lbl = state.persistence_backend_label();
        let st_rem = state.clone();
        card = card.child(
          input()
            .test_id("e2ee-unlock-recovery-input")
            .auto_focus(!is_compact_mobile)
            .submit_behavior(SubmitBehavior::Submit)
            .placeholder(ui("输入分组恢复码，如 XXXX-XXXX-…"))
            .w_full()
            .h(px(if is_compact_mobile { 42.0 } else { 36.0 }))
            .px_3()
            .rounded(px(6.0))
            .border_1()
            .border_color(p.border_normal)
            .bg(p.surface_base)
            .text_size(px(13.0))
            .text_color(p.text_primary)
            .value(move || st_in_val.unlock_code_input.get())
            .on_change(move |v: &str| {
              st_in.unlock_code_input.set(v.to_owned());
              st_in.unlock_error.set(String::new());
            })
            .on_submit(move |v: &str| {
              on_unlock_sub(workspace_id, v.to_string());
            }),
        );
        if !is_web {
          card = card.child(
            button()
              .test_id("e2ee-remember-keychain-toggle")
              .accessibility_label(ui("在此设备上通过系统钥匙串记住解锁状态"))
              .w_full()
              .px_2()
              .py(px(6.0))
              .rounded(px(6.0))
              .flex_row()
              .items_center()
              .gap_2()
              .on_press(move || st_rem.remember_on_device.update(|b| *b = !*b))
              .child(
                text(if remember_now { "☑" } else { "☐" })
                  .text_size(px(13.5))
                  .text_color(if remember_now { p.accent } else { p.text_muted }),
              )
              .child(
                text(tf!("在此设备上记住解锁状态（{backend_lbl}）", "Keep unlocked on this device ({backend_lbl})"))
                  .text_size(px(12.0))
                  .text_color(p.text_muted),
              ),
          );
        }
        card = card.child(
          button()
            .test_id("e2ee-unlock-submit")
            .w_full()
            .h(px(36.0))
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .bg(p.accent)
            .on_press(move || {
              let code = st_submit.unlock_code_input.get_untracked();
              on_unlock_btn(workspace_id, code);
            })
            .child(
              text("解锁工作区")
                .text_size(px(13.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.on_primary),
            ),
        );
      } else {
        card = card.child(
          view()
            .w_full()
            .p(px(14.0))
            .rounded(px(8.0))
            .bg(p.surface_sunken)
            .gap(px(8.0))
            .child(
              text("抗量子混合设备配对（X25519 + ML-KEM-768）")
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_primary),
            )
            .child(if let Some(code) = sas {
              let grouped = format_sas_display(&code);
              let copy_sas = code.clone();
              view()
                .gap(px(8.0))
                .child(
                  text("请确认已解锁设备上显示的是同一组 6 位安全码，一致才点「允许授权」：")
                    .text_size(px(12.0))
                    .text_color(p.text_muted),
                )
                .child(
                  view()
                    .w_full()
                    .py(px(10.0))
                    .px(px(12.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(p.border_normal)
                    .bg(p.surface_base)
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                      text(grouped)
                        .test_id("e2ee-pairing-sas-code")
                        .text_size(px(26.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.accent),
                    )
                    .child(
                      button()
                        .test_id("e2ee-copy-sas-btn")
                        .px_3()
                        .h(px(32.0))
                        .items_center()
                        .justify_center()
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(p.border_subtle)
                        .bg(p.surface_sunken)
                        .on_press(move || {
                          let txt = copy_sas.clone();
                          spawn(async move {
                            let _ = set_clipboard_text(&txt).await;
                          });
                        })
                        .child(text("复制").text_size(px(12.0)).text_color(p.text_primary)),
                    ),
                )
                .child(
                  text("配对中，已自动每 2 秒等待授权回传…")
                    .text_size(px(11.5))
                    .text_color(p.text_muted),
                )
            } else if waiting {
              view()
                .test_id("e2ee-pairing-waiting")
                .gap(px(8.0))
                .child(
                  text("已发起配对。请在已解锁的设备上打开「工作区设置 → 设备配对授权」；那台设备应答后，两端会显示同一组 6 位安全码。")
                    .text_size(px(12.0))
                    .text_color(p.text_muted),
                )
                .child(
                  button()
                    .test_id("e2ee-cancel-pairing-btn")
                    .on_press(move || st_cancel.active_pairing_id.set(None))
                    .child(text("取消").text_size(px(12.0)).text_color(p.accent)),
                )
            } else {
              view().child(
                button()
                  .test_id("e2ee-start-pairing-btn")
                  .w_full()
                  .h(px(if is_compact_mobile { 42.0 } else { 34.0 }))
                  .items_center()
                  .justify_center()
                  .rounded(px(6.0))
                  .bg(p.accent)
                  .on_press(move || on_pair(workspace_id))
                  .child(
                    text("发起设备配对")
                      .text_size(px(13.0))
                      .font_weight(FontWeight::MEDIUM)
                      .text_color(p.on_primary),
                  ),
              )
            }),
        );
      }

      if !err.is_empty() {
        card = card.child(
          text(err)
            .test_id("e2ee-unlock-error")
            .text_size(px(12.5))
            .text_color(p.danger),
        );
      }

      view()
        .w_full()
        .items_center()
        .gap(px(14.0))
        .child(card)
        .children(
          state
            .identity_status
            .get()
            .needs_attention_when_locked(is_web)
            .then(|| {
              view()
                .w(px(440.0))
                .max_w(relative(0.94))
                .child(identity_card(state.clone(), dark_mode))
            }),
        )
          })),
      ),
    )
}

// ============================================================================
// 4. Workspace Settings E2EE Security Section
// ============================================================================

/// Hooks passed into [`e2ee_workspace_settings_section`] from `lib.rs` / tests.
#[derive(Clone)]
pub struct E2eeSettingsHooks {
  pub state: E2eeAppState,
  pub active_origin: Signal<String>,
  pub active_workspace_id: Signal<Uuid>,
  pub workspace_name: Signal<String>,
  pub on_toggle_web_unlock: Rc<dyn Fn(Uuid, bool)>,
  pub on_toggle_keychain_remember: Rc<dyn Fn(Uuid, bool)>,
  pub on_rotate_recovery: Rc<dyn Fn(Uuid)>,
  pub on_verify_recovery: Rc<dyn Fn(Uuid, String)>,
  pub on_lock_now: Rc<dyn Fn(Uuid)>,
  pub on_open_pairings: Rc<dyn Fn()>,
  pub on_refresh_members: Rc<dyn Fn(Uuid)>,
  pub on_grant_member_wrap: Rc<dyn Fn(Uuid, E2eeMemberKeyStatus)>,
  pub on_rotate_epoch: Rc<dyn Fn(Uuid, Option<Uuid>)>,
  /// Go on with [`E2eeAppState::rotation_review`], with (`true`) or without the
  /// members under review.
  pub on_confirm_rotation: Rc<dyn Fn(bool)>,
}

/// Embedded inside Workspace Settings when the active workspace is `e2ee_v1`.
pub fn e2ee_workspace_settings_section(
  hooks: E2eeSettingsHooks,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  view().w_full().child(dynamic(move || {
    let p = palette(dark_mode.get());
    let orig = hooks.active_origin.get();
    let ws_id = hooks.active_workspace_id.get();
    let ws_name_cur = hooks.workspace_name.get();
    let meta = hooks.state.workspace_meta(ws_id);
    let allow_web = meta.as_ref().map(|m| m.allow_web_unlock).unwrap_or(true);
    let is_web = hooks.state.is_web_client.get();
    let is_remembered = hooks.state.is_workspace_remembered(&orig, ws_id);
    let backend_lbl = hooks.state.persistence_backend_label();
    let rotated = hooks.state.rotated_recovery_code.get();
    let rotated_unconfirmed = hooks.state.rotated_recovery_unconfirmed.get();
    let feedback = hooks.state.settings_feedback.get();
    let verify_fb = hooks.state.verify_feedback.get();

    let on_toggle = hooks.on_toggle_web_unlock.clone();
    let on_toggle_kc = hooks.on_toggle_keychain_remember.clone();
    let on_rotate = hooks.on_rotate_recovery.clone();
    let on_verify = hooks.on_verify_recovery.clone();
    let on_verify_sub = hooks.on_verify_recovery.clone();
    let on_lock = hooks.on_lock_now.clone();
    let on_pair = hooks.on_open_pairings.clone();
    let on_ref_m = hooks.on_refresh_members.clone();
    let on_rot_ep = hooks.on_rotate_epoch.clone();
    let on_rot_ep_manual = hooks.on_rotate_epoch.clone();
    let cur_epoch = meta.as_ref().map(|m| m.key_epoch).unwrap_or(1);
    let members_list = hooks.state.e2ee_members.get();
    let rot_required = hooks.state.e2ee_rotation_required.get();
    let member_busy = hooks.state.member_action_busy.get();
    let st_v_in = hooks.state.clone();
    let st_v_val = hooks.state.clone();
    let st_v_btn = hooks.state.clone();

    let mut col = view()
      .test_id("e2ee-workspace-settings-section")
      .w_full()
      .gap(px(12.0))
      .child(
        view()
          .w_full()
          .p(px(12.0))
          .rounded(px(8.0))
          .bg(p.surface_sunken)
          .gap(px(4.0))
          .child(
            text(tf!("🔒 端到端加密工作区（e2ee_v1 · Key Epoch v{cur_epoch}）", "🔒 End-to-end encrypted workspace (e2ee_v1 · key epoch v{cur_epoch})"))
              .text_size(px(13.0))
              .font_weight(FontWeight::SEMIBOLD)
              .text_color(p.text_primary),
          )
          .child(
            text("文档、标题与图片均在本地加密（MCEF / MCE1），暂不支持邀请成员，需要多人协作请用普通工作区；公开分享与云端 AI 已停用，搜索与导出仅在本地解密后运行。")
              .test_id("e2ee-members-disabled-notice")
              .text_size(px(12.0))
              .text_color(p.text_muted),
          ),
      )
      .child(
        button()
          .test_id("e2ee-settings-web-unlock-toggle")
          .w_full()
          .p(px(10.0))
          .rounded(px(8.0))
          .border_1()
          .border_color(p.border_subtle)
          .bg(p.surface_base)
          .flex_row()
          .items_center()
          .justify_between()
          .on_press(move || on_toggle(ws_id, !allow_web))
          .child(
            text("允许在浏览器（Web）中解锁")
              .text_size(px(13.0))
              .text_color(p.text_primary),
          )
          .child(
            text(if allow_web { "已开启" } else { "已禁止" })
              .text_size(px(12.5))
              .font_weight(FontWeight::SEMIBOLD)
              .text_color(if allow_web { p.accent } else { p.danger }),
          ),
      );

    if !is_web {
      col = col.child(
        button()
          .test_id("e2ee-settings-keychain-toggle")
          .w_full()
          .p(px(10.0))
          .rounded(px(8.0))
          .border_1()
          .border_color(p.border_subtle)
          .bg(p.surface_base)
          .flex_row()
          .items_center()
          .justify_between()
          .on_press(move || on_toggle_kc(ws_id, !is_remembered))
          .child(
            view()
              .flex_1()
              .gap(px(2.0))
              .child(
                text("本机记住解锁状态")
                  .text_size(px(13.0))
                  .text_color(p.text_primary),
              )
              .child(
                text(tf!("托管于系统钥匙串：{backend_lbl}", "Kept in the system keychain: {backend_lbl}"))
                  .text_size(px(11.5))
                  .text_color(p.text_muted),
              ),
          )
          .child(
            text(if is_remembered {
              "已记住"
            } else {
              "仅本次会话"
            })
            .text_size(px(12.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if is_remembered { p.accent } else { p.text_muted }),
          ),
      );
    }

    col = col
      .child(
        view()
          .w_full()
          .flex_row()
          .gap_2()
          .child(
            button()
              .test_id("e2ee-settings-rotate-btn")
              .flex_1()
              .h(px(32.0))
              .items_center()
              .justify_center()
              .rounded(px(6.0))
              .border_1()
              .border_color(p.border_normal)
              .bg(p.surface_base)
              .on_press(move || on_rotate(ws_id))
              .child(
                text("轮换恢复码")
                  .text_size(px(12.5))
                  .text_color(p.text_primary),
              ),
          )
          .child(
            button()
              .test_id("e2ee-settings-pairings-btn")
              .flex_1()
              .h(px(32.0))
              .items_center()
              .justify_center()
              .rounded(px(6.0))
              .border_1()
              .border_color(p.border_normal)
              .bg(p.surface_base)
              .on_press(move || on_pair())
              .child(
                text("设备配对授权")
                  .text_size(px(12.5))
                  .text_color(p.text_primary),
              ),
          ),
      )
      .child(
        button()
          .test_id("e2ee-settings-lock-btn")
          .w_full()
          .h(px(32.0))
          .items_center()
          .justify_center()
          .rounded(px(6.0))
          .border_1()
          .border_color(p.border_normal)
          .bg(p.surface_base)
          .on_press(move || on_lock(ws_id))
          .child(
            text("立即锁定并清除本机密钥")
              .text_size(px(12.5))
              .font_weight(FontWeight::MEDIUM)
              .text_color(p.danger),
          ),
      )
      .child(
        view()
          .w_full()
          .p(px(10.0))
          .rounded(px(8.0))
          .border_1()
          .border_color(p.border_subtle)
          .bg(p.surface_base)
          .gap(px(6.0))
          .child(
            text("验证已备份的恢复码（不锁定工作区）")
              .text_size(px(12.0))
              .font_weight(FontWeight::MEDIUM)
              .text_color(p.text_muted),
          )
          .child(
            view()
              .w_full()
              .flex_row()
              .items_center()
              .gap_2()
              .child(
                input()
                  .test_id("e2ee-verify-recovery-input")
                  .submit_behavior(SubmitBehavior::Submit)
                  .placeholder(ui("粘贴恢复码以核验备份是否有效"))
                  .flex_1()
                  .h(px(30.0))
                  .px_2()
                  .rounded(px(6.0))
                  .border_1()
                  .border_color(p.border_normal)
                  .bg(p.surface_sunken)
                  .text_size(px(12.0))
                  .text_color(p.text_primary)
                  .value(move || st_v_val.verify_code_input.get())
                  .on_change(move |v: &str| {
                    st_v_in.verify_code_input.set(v.to_owned());
                    st_v_in.verify_feedback.set(None);
                  })
                  .on_submit(move |v: &str| {
                    on_verify_sub(ws_id, v.to_string());
                  }),
              )
              .child(
                button()
                  .test_id("e2ee-verify-recovery-btn")
                  .px_3()
                  .h(px(30.0))
                  .items_center()
                  .justify_center()
                  .rounded(px(6.0))
                  .border_1()
                  .border_color(p.border_normal)
                  .bg(p.surface_sunken)
                  .on_press(move || {
                    let code = st_v_btn.verify_code_input.get_untracked();
                    on_verify(ws_id, code);
                  })
                  .child(
                    text("校验")
                      .text_size(px(12.0))
                      .text_color(p.text_primary),
                  ),
              ),
          )
          .child(when(
            {
              let has = verify_fb.is_some();
              move || has
            },
            move || {
              let (msg, is_err) = verify_fb.clone().unwrap_or_default();
              text(msg)
                .test_id("e2ee-verify-recovery-feedback")
                .text_size(px(11.5))
                .text_color(if is_err { p.danger } else { p.accent })
            },
          )),
      );

    if let Some(code) = rotated {
      let c_copy = code.clone();
      let c_dl = code.clone();
      let ws_dl_name = ws_name_cur.clone();
      col = col.child(
        view()
          .w_full()
          .p(px(10.0))
          .rounded(px(8.0))
          .border_1()
          .border_color(p.accent)
          .bg(p.surface_sunken)
          .gap(px(6.0))
          .child(
            text(if rotated_unconfirmed {
              "没能确认服务器是否已采用这个新恢复码。请把新旧两个都保存好，联网后用「校验」确认哪个有效："
            } else {
              "新恢复码（请立即保存，旧恢复码已失效）："
            })
            .text_size(px(12.0))
            .text_color(if rotated_unconfirmed { p.danger } else { p.text_muted }),
          )
          .child(
            text(code)
              .test_id("e2ee-rotated-recovery-display")
              .text_size(px(12.5))
              .font_weight(FontWeight::SEMIBOLD)
              .text_color(p.text_primary),
          )
          .child(
            view()
              .flex_row()
              .items_center()
              .gap_2()
              .child(
                button()
                  .test_id("e2ee-copy-rotated-btn")
                  .px_3()
                  .h(px(26.0))
                  .items_center()
                  .justify_center()
                  .rounded(px(6.0))
                  .bg(p.accent)
                  .on_press(move || {
                    let txt = c_copy.clone();
                    spawn(async move {
                      let _ = set_clipboard_text(&txt).await;
                    });
                  })
                  .child(text("复制新恢复码").text_size(px(11.5)).text_color(p.on_primary)),
              )
              .child(
                button()
                  .test_id("e2ee-download-rotated-btn")
                  .px_3()
                  .h(px(26.0))
                  .items_center()
                  .justify_center()
                  .rounded(px(6.0))
                  .border_1()
                  .border_color(p.border_normal)
                  .bg(p.surface_base)
                  .on_press(move || {
                    let ws_clean =
                      crate::transfer::sanitize_filename(&ws_dl_name, "mica-e2ee-workspace");
                    let suggested = format!("mica-recovery-{ws_clean}.txt");
                    let bytes =
                      format_recovery_code_backup_txt(&ws_dl_name, &c_dl).into_bytes();
                    spawn(async move {
                      let _ = crate::transfer::save_bytes_with_dialog(
                        &suggested,
                        "Text File",
                        &["txt"],
                        &bytes,
                      )
                      .await;
                    });
                  })
                  .child(
                    text("下载恢复码 (.txt)")
                      .text_size(px(11.5))
                      .text_color(p.text_primary),
                  ),
              ),
          ),
      );
    }

    if let Some((msg, is_err)) = feedback {
      col = col.child(
        text(msg)
          .text_size(px(12.0))
          .text_color(if is_err { p.danger } else { p.accent }),
      );
    }

    // Phase 3 Multi-Member Collaboration & Atomic `key_epoch + 1` Rotation Card
    let mut member_card = view()
      .test_id("e2ee-multi-member-panel")
      .w_full()
      .p(px(12.0))
      .rounded(px(8.0))
      .border_1()
      .border_color(if rot_required { p.danger } else { p.border_subtle })
      .bg(p.surface_base)
      .gap(px(8.0))
      .child(
        view()
          .w_full()
          .flex_row()
          .items_center()
          .justify_between()
          .child(
            text(tf!("👥 成员与密钥 · Epoch v{cur_epoch}", "👥 Members and keys · epoch v{cur_epoch}"))
              .text_size(px(12.5))
              .font_weight(FontWeight::SEMIBOLD)
              .text_color(p.text_primary),
          )
          .child(
            button()
              .test_id("e2ee-members-refresh-btn")
              .px_2()
              .h(px(24.0))
              .items_center()
              .justify_center()
              .rounded(px(6.0))
              .border_1()
              .border_color(p.border_subtle)
              .on_press(move || on_ref_m(ws_id))
              .child(text("刷新成员").text_size(px(11.5)).text_color(p.text_muted)),
          ),
      );

    if rot_required {
      member_card = member_card.child(
        text("⚠ 检测到有成员退出或被移除，请立即轮换密钥（Epoch + 1）以撤销旧密钥的后续解密权限。")
          .test_id("e2ee-rotation-required-banner")
          .text_size(px(11.5))
          .text_color(p.danger),
      );
    }

    if members_list.is_empty() {
      member_card = member_card.child(
        text("目前只能自己使用，可在多台设备上解锁。")
          .text_size(px(11.5))
          .text_color(p.text_muted),
      );
    } else {
      let missing_identity_count = members_list.iter().filter(|m| !m.has_identity_key).count();
      if missing_identity_count > 0 {
        member_card = member_card.child(
          view()
            .test_id("e2ee-missing-identity-hint")
            .w_full()
            .p(px(8.0))
            .rounded(px(6.0))
            .bg(p.surface_sunken)
            .border_1()
            .border_color(p.border_normal)
            .child(
              text(tf!(
                "提示：有 {missing_identity_count} 位成员尚未注册混合后量子身份公钥，暂无法分发密钥包裹。请点击右侧「复制激活提醒」通知对方打开最新版 Mica 登录一次，再点击「刷新成员」。", "{missing_identity_count} members haven't set up encryption yet, so they can't be sent the key. Click “Copy reminder” on the right and ask them to sign in once with the latest Mica, then click “Refresh members”."
              ))
              .text_size(px(11.0))
              .text_color(p.text_muted),
            ),
        );
      }
      for (idx, m) in members_list.iter().enumerate() {
        let m_grant = m.clone();
        let st_grant = hooks.state.clone();
        let safety_code = hooks.state.key_manager.member_safety_code(
          &orig,
          hooks.state.account_user_id.get(),
          m,
        );
        let rot_cb = on_rot_ep.clone();
        let target_uid = m.user_id;
        let is_owner_row = m.role == "owner";
        let status_label = if m.has_current_epoch_wrap {
          tf!("已授权 v{cur_epoch}", "Approved v{cur_epoch}")
        } else if m.has_identity_key {
          t!("待分发密钥包裹").to_string()
        } else {
          t!("尚未登录激活加密身份（无公钥）").to_string()
        };
        let mut row = view()
          .w_full()
          .py(px(6.0))
          .px(px(8.0))
          .rounded(px(6.0))
          .bg(p.surface_sunken)
          .flex_row()
          .items_center()
          .justify_between()
          .gap_2()
          .child(
            view()
              .flex_1()
              .min_w(px(0.0))
              .child(
                text(format!("{} ({})", m.display_name, m.role))
                  .text_size(px(12.0))
                  .font_weight(FontWeight::MEDIUM)
                  .text_color(p.text_primary),
              )
              .child(
                text(format!("{} · {status_label}", m.email))
                  .text_size(px(11.0))
                  .text_color(if !m.has_identity_key {
                    p.accent
                  } else {
                    p.text_muted
                  }),
              )
              .children(safety_code.map(|code| {
                text(tf!("安全码 {code}", "Safety number {code}"))
                  .test_id(&format!("e2ee-member-safety-code-{idx}"))
                  .text_size(px(11.0))
                  .text_color(p.text_faint)
              })),
          );
        let mut acts = view().flex_row().items_center().gap(px(4.0));
        if !m.has_identity_key {
          let hint_txt = format_member_identity_activation_hint(
            &ws_name_cur,
            &m.display_name,
            &m.email,
          );
          let st_fb = hooks.state.clone();
          let target_name = m.display_name.clone();
          acts = acts.child(
            button()
              .test_id(&format!("e2ee-member-copy-invite-hint-{idx}"))
              .px_2()
              .h(px(24.0))
              .items_center()
              .justify_center()
              .rounded(px(5.0))
              .border_1()
              .border_color(p.accent)
              .bg(p.surface_base)
              .on_press(move || {
                let txt = hint_txt.clone();
                let name = target_name.clone();
                let st = st_fb.clone();
                st.settings_feedback.set(Some((
                  tf!("已复制加密身份激活提醒（{name}），对方登录最新版 Mica 后点击「刷新成员」即可分发密钥", "Reminder copied ({name}). After they sign in with the latest Mica, click “Refresh members” to send the key"),
                  false,
                )));
                spawn(async move {
                  let _ = set_clipboard_text(&txt).await;
                });
              })
              .child(text("复制激活提醒").text_size(px(11.0)).text_color(p.accent)),
          );
        }
        if m.has_identity_key && !m.has_current_epoch_wrap && !member_busy {
          acts = acts.child(
            button()
              .test_id(&format!("e2ee-member-grant-wrap-{idx}"))
              .px_2()
              .h(px(24.0))
              .items_center()
              .justify_center()
              .rounded(px(5.0))
              .bg(p.accent)
              .on_press(move || st_grant.grant_review.set(Some(m_grant.clone())))
              .child(text("分发密钥").text_size(px(11.0)).text_color(p.on_primary)),
          );
        }
        if !is_owner_row && !member_busy {
          acts = acts.child(
            button()
              .test_id(&format!("e2ee-member-revoke-rotate-{idx}"))
              .px_2()
              .h(px(24.0))
              .items_center()
              .justify_center()
              .rounded(px(5.0))
              .border_1()
              .border_color(p.danger)
              .on_press(move || rot_cb(ws_id, Some(target_uid)))
              .child(text("移除并轮换").text_size(px(11.0)).text_color(p.danger)),
          );
        }
        row = row.child(acts);
        member_card = member_card.child(row);
      }
    }

    member_card = member_card
      .children(grant_review_card(&hooks, &orig, ws_id, p))
      .children(rotation_review_card(&hooks, &orig, ws_id, p));
    member_card = member_card.child(
      button()
        .test_id("e2ee-rotate-epoch-btn")
        .w_full()
        .h(px(30.0))
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .border_1()
        .border_color(if rot_required { p.danger } else { p.border_normal })
        .bg(if rot_required { p.danger } else { p.surface_sunken })
        .on_press(move || {
          if !member_busy {
            on_rot_ep_manual(ws_id, None);
          }
        })
        .child(
          text(tf!("轮换工作区主密钥（升级至 Epoch v{}）", "Replace the workspace key (move to epoch v{})", cur_epoch + 1))
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(if rot_required { p.on_primary } else { p.text_primary }),
        ),
    );
    col = col.child(member_card);
    if crate::cloud_sync::is_cloud_origin(&orig) {
      col = col.child(identity_card(hooks.state.clone(), dark_mode));
    }

    col
  }))
}

/// Format a ready-to-send Chinese reminder prompting a collaborator without a
/// registered `X25519 + ML-KEM-768` identity bundle to open Mica once so the
/// owner can distribute their per-member wrapped workspace key.
pub fn format_member_identity_activation_hint(
  workspace_name: &str,
  display_name: &str,
  email: &str,
) -> String {
  let ws = if workspace_name.trim().is_empty() {
    t!("端到端加密工作区")
  } else {
    workspace_name.trim()
  };
  let who = if display_name.trim().is_empty() {
    email.trim()
  } else {
    display_name.trim()
  };
  tf!(
    "你好 {who}，已邀请你加入端到端加密工作区「{ws}」。请先打开最新版 Mica 并登录你的账号（{email}），客户端会自动生成并上传你的混合后量子身份公钥；完成后告诉我，我将为你分发加密密钥，届时你无需恢复码即可自动解锁。",
    "Hi {who}, I've invited you to the end-to-end encrypted workspace “{ws}”. Please open the latest Mica and sign in to your account ({email}); it will set up your encryption key automatically. Let me know when that's done and I'll send you the workspace key, so you can open it without a recovery code."
  )
}

/// Top-of-workspace warning banner rendered when an unlocked `e2ee_v1` workspace
/// has `e2ee_rotation_required = true` (e.g. after a member leaves or is removed).
pub fn e2ee_workspace_rotation_banner(
  e2ee_state: E2eeAppState,
  active_origin: Signal<String>,
  active_workspace_id: Signal<Uuid>,
  dark_mode: Signal<bool>,
  on_rotate_now: Rc<dyn Fn(Uuid, Option<Uuid>)>,
  on_open_workspace_settings: Rc<dyn Fn()>,
) -> impl IntoElement {
  when(
    {
      let e2 = e2ee_state.clone();
      move || {
        let _ = e2.unlock_rev.get();
        let orig = active_origin.get();
        let ws_id = active_workspace_id.get();
        e2.e2ee_rotation_required.get()
          && e2.is_workspace_encrypted(ws_id)
          && !e2.is_workspace_locked(&orig, ws_id)
      }
    },
    move || {
      let e2_inner = e2ee_state.clone();
      let on_rot = on_rotate_now.clone();
      let on_set = on_open_workspace_settings.clone();
      view()
        .test_id("e2ee-workspace-rotation-banner")
        .w_full()
        .px(px(14.0))
        .py(px(8.0))
        .border_b_1()
        .border_color(move || palette(dark_mode.get()).danger)
        .bg(move || palette(dark_mode.get()).surface_sunken)
        .flex_row()
        .items_center()
        .justify_between()
        .gap_3()
        .child(dynamic(move || {
          let p = palette(dark_mode.get());
          let ws_id = active_workspace_id.get();
          let cur_epoch = e2_inner
            .workspace_meta(ws_id)
            .map(|m| m.key_epoch)
            .unwrap_or(1);
          let busy = e2_inner.member_action_busy.get();
          let rot_cb = on_rot.clone();
          let set_cb = on_set.clone();
          view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
              text(tf!(
                "⚠ 检测到加密工作区成员变动，建议立即轮换主密钥（Epoch v{cur_epoch} → v{}），防止旧密钥继续解密新内容。", "⚠ Members of this encrypted workspace have changed. Replace the key now (epoch v{cur_epoch} → v{}) so the old one can't decrypt anything new.",
                cur_epoch + 1
              ))
              .flex_1()
              .min_w(px(0.0))
              .text_size(px(12.0))
              .font_weight(FontWeight::MEDIUM)
              .text_color(p.danger),
            )
            .child(
              view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .child(
                  button()
                    .test_id("e2ee-banner-open-settings-btn")
                    .px(px(10.0))
                    .h(px(26.0))
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(p.border_normal)
                    .bg(p.surface_base)
                    .on_press(move || set_cb())
                    .child(
                      text("查看成员密钥")
                        .text_size(px(11.5))
                        .text_color(p.text_primary),
                    ),
                )
                .child(
                  button()
                    .test_id("e2ee-banner-rotate-now-btn")
                    .px(px(10.0))
                    .h(px(26.0))
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .bg(p.danger)
                    .on_press(move || {
                      if !busy {
                        rot_cb(ws_id, None);
                      }
                    })
                    .child(
                      text(if busy {
                        t!("轮换中…").to_string()
                      } else {
                        tf!("立即轮换至 v{}", "Replace now (v{})", cur_epoch + 1)
                      })
                      .text_size(px(11.5))
                      .font_weight(FontWeight::MEDIUM)
                      .text_color(p.on_primary),
                    ),
                ),
            )
        }))
    },
  )
}

/// Group a 6-digit SAS code as `"123 - 456"` for clear phone-to-desktop comparison.
pub(crate) fn format_sas_display(raw: &str) -> String {
  let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
  if digits.len() == 6 {
    format!("{} - {}", &digits[..3], &digits[3..])
  } else {
    raw.to_string()
  }
}

// ============================================================================
// 5. App-Level E2EE Wiring Helpers (keeps `lib.rs` diff minimal)
// ============================================================================

/// Bundles the root-app callbacks for E2EE workspace creation, unlock, pairing,
/// rotation, and locking. Works seamlessly against both Cloud API (`CloudConnector`)
/// and local/offline test vaults.
pub struct E2eeAppCallbacks {
  pub settings_hooks: E2eeSettingsHooks,
  pub on_commit_create: Rc<dyn Fn(CreateE2eeWorkspaceRequest, WorkspaceMasterKey, String)>,
  pub on_unlock_recovery: Rc<dyn Fn(Uuid, String)>,
  pub on_start_pairing: Rc<dyn Fn(Uuid)>,
  pub pairing_actions: PairingApprovalActions,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_e2ee_app_callbacks(
  e2ee: E2eeAppState,
  app_owner: Owner,
  vault: Rc<mica_client::storage::VaultStore>,
  cloud_session: crate::cloud_sync::CloudSessionHandles,
  active_origin: Signal<String>,
  active_workspace_id: Signal<Uuid>,
  workspaces: Signal<Vec<crate::WorkspaceEntry>>,
  is_cloud_signed_in: Signal<bool>,
  workspace_settings_open: Signal<bool>,
  on_switch_workspace: Rc<dyn Fn(crate::WorkspaceEntry)>,
  toast_host: crate::toast::ToastHost,
  fast_kdf: bool,
) -> E2eeAppCallbacks {
  // Hydrate & sync desktop keychain remember preference from VaultStore.
  if !e2ee.is_web_client.get_untracked() {
    let init_rem = vault.bool_pref("e2eeRememberOnDevice", true);
    e2ee.remember_on_device.set(init_rem);
    let v_rem = vault.clone();
    let rem_sig = e2ee.remember_on_device;
    app_owner.run(move || {
      effect(move || {
        let on = rem_sig.get();
        if v_rem.bool_pref("e2eeRememberOnDevice", !on) != on {
          let _ = v_rem.set_bool_pref("e2eeRememberOnDevice", on);
        }
      });
    });
  } else {
    e2ee.remember_on_device.set(false);
  }

  cloud_session.install_identity_actions(toast_host);
  let pairing = crate::e2ee_pairing::build_pairing_callbacks(&cloud_session, toast_host);
  *e2ee.on_refresh_pairings.borrow_mut() = Some(pairing.on_refresh.clone());
  let rotation = crate::e2ee_rotation::build_rotation_callbacks(
    &cloud_session,
    workspace_settings_open,
    toast_host,
    fast_kdf,
  );

  let on_commit_create: Rc<dyn Fn(CreateE2eeWorkspaceRequest, WorkspaceMasterKey, String)> = {
    let e2 = e2ee.clone();
    let v = vault.clone();
    let cs = cloud_session.clone();
    let sw = on_switch_workspace.clone();
    let th = toast_host;
    Rc::new(move |req, wmk, name| {
      let orig = active_origin.get_untracked();
      let ws_id = req.workspace_id;
      let key_info = E2eeWorkspaceKeyInfo {
        workspace_id: ws_id,
        encryption_mode: mica_api_types::e2ee::ENCRYPTION_MODE_E2EE_V1.to_string(),
        key_epoch: 1,
        kcv_b64: req.kcv_b64.clone(),
        recovery_wrap_b64: req.recovery_wrap_b64.clone(),
        recovery_kdf: req.recovery_kdf.clone(),
        encrypted_name_b64: req.encrypted_name_b64.clone(),
        allow_web_unlock: req.allow_web_unlock,
        epoch_links: Vec::new(),
      };
      let persist = e2.should_persist_key();
      if crate::cloud_sync::is_cloud_origin(&orig) && is_cloud_signed_in.get_untracked() {
        let req_cloud = req.clone();
        let e2_a = e2.clone();
        let v_a = v.clone();
        let sw_a = sw.clone();
        let th_a = th;
        let orig_a = orig.clone();
        let name_a = name.clone();
        let mut conn = cs.cloud_connector.borrow().clone();
        let cs_a = cs.clone();
        app_owner.run(move || {
          spawn(async move {
            let res = crate::cloud_sync::with_auto_refresh(&mut conn, move |c| {
              let r = req_cloud.clone();
              async move { c.create_e2ee_workspace(&r).await }
            })
            .await;
            match res {
              Ok(_) => {
                let _ = e2_a
                  .key_manager
                  .install_key(&orig_a, ws_id, 1, wmk, persist);
                e2_a.register_encrypted_workspace(E2eeWorkspaceUiMeta {
                  workspace_id: ws_id,
                  key_epoch: 1,
                  allow_web_unlock: req.allow_web_unlock,
                  encrypted_name_b64: req.encrypted_name_b64.clone(),
                  key_info: Some(key_info),
                });
                let _ = v_a.save_workspace_name(&orig_a, ws_id, &name_a);
                let entry = crate::WorkspaceEntry {
                  id: ws_id,
                  name: name_a.clone(),
                  origin: orig_a.clone(),
                  page_count: Some(0),
                  can_write_documents: true,
                };
                let mut all = workspaces.get_untracked();
                if !all.iter().any(|w| w.id == ws_id) {
                  all.push(entry.clone());
                  workspaces.set(all);
                }
                sw_a(entry);
                // Leaves the owner a wrap of their own for their next device.
                cs_a.sync_e2ee_account(orig_a, vec![ws_id]);
                th_a.show(tf!(
                  "🔒 已创建端到端加密工作区「{name_a}」",
                  "🔒 Encrypted workspace “{name_a}” created"
                ));
              }
              Err(err) => {
                th_a.show(tf!(
                  "创建云端加密工作区失败：{err}",
                  "Could not create the encrypted cloud workspace: {err}"
                ));
              }
            }
          });
        });
        return;
      }

      let _ = e2.key_manager.install_key(&orig, ws_id, 1, wmk, persist);
      e2.register_encrypted_workspace(E2eeWorkspaceUiMeta {
        workspace_id: ws_id,
        key_epoch: 1,
        allow_web_unlock: req.allow_web_unlock,
        encrypted_name_b64: req.encrypted_name_b64.clone(),
        key_info: Some(key_info),
      });

      let _ = v.save_workspace_name(&orig, ws_id, &name);
      let entry = crate::WorkspaceEntry {
        id: ws_id,
        name: name.clone(),
        origin: orig.clone(),
        page_count: Some(0),
        can_write_documents: true,
      };
      let mut all = workspaces.get_untracked();
      if !all.iter().any(|w| w.id == ws_id) {
        all.push(entry.clone());
        workspaces.set(all);
      }
      sw(entry);
      th.show(tf!(
        "🔒 已创建端到端加密工作区「{name}」",
        "🔒 Encrypted workspace “{name}” created"
      ));
    })
  };

  let on_unlock_recovery: Rc<dyn Fn(Uuid, String)> = {
    let cs = cloud_session.clone();
    let th = toast_host;
    Rc::new(move |ws_id, code_input| {
      let orig = active_origin.get_untracked();
      let h = cs.clone();
      cs.spawn_on_app(async move {
        let e2 = h.e2ee_state.clone();
        let ki = match h.latest_e2ee_key_info(&orig, ws_id).await {
          Ok(ki) => ki,
          Err(TaskError::Stale) => return,
          Err(TaskError::Failed(err)) => {
            e2.unlock_error.set(tf!(
              "获取密钥信息失败：{err}",
              "Could not get the key information: {err}"
            ));
            return;
          }
        };
        if e2.is_web_client.get_untracked() && !ki.allow_web_unlock {
          e2.unlock_error
            .set(t!("此加密工作区已禁止在浏览器中解锁").to_string());
          return;
        }
        let persist = e2.should_persist_key();
        match e2
          .key_manager
          .unlock_with_recovery_code(&orig, &ki, &code_input, persist)
        {
          Ok(ws_name) => {
            e2.unlock_code_input.set(String::new());
            h.finish_explicit_unlock(orig, ws_id);
            th.show(tf!(
              "🔓 已解锁工作区「{ws_name}」",
              "🔓 Workspace “{ws_name}” unlocked"
            ));
          }
          Err(_) => e2
            .unlock_error
            .set(t!("恢复码错误或校验失败，请检查后重试").to_string()),
        }
      });
    })
  };

  let settings_hooks = E2eeSettingsHooks {
    state: e2ee.clone(),
    active_origin,
    active_workspace_id,
    workspace_name: cloud_session.workspace_name,
    on_toggle_web_unlock: {
      let e2 = e2ee.clone();
      let cs = cloud_session.clone();
      Rc::new(move |ws_id, allow| {
        e2.set_local_allow_web_unlock(ws_id, allow);
        e2.settings_feedback.set(Some((
          if allow {
            t!("已允许在浏览器中解锁（仅内存会话）").to_string()
          } else {
            t!("已禁止在浏览器中解锁此工作区").to_string()
          },
          false,
        )));
        let orig = active_origin.get_untracked();
        if crate::cloud_sync::is_cloud_origin(&orig) && is_cloud_signed_in.get_untracked() {
          cs.spawn_cloud_op("更新 Web 解锁策略", move |c| async move {
            c.update_e2ee_workspace(
              ws_id,
              &mica_api_types::e2ee::UpdateE2eeWorkspaceRequest {
                encrypted_name_b64: None,
                allow_web_unlock: Some(allow),
                recovery_wrap_b64: None,
                recovery_kdf: None,
              },
            )
            .await
            .map(|_| ())
          });
        }
      })
    },
    on_toggle_keychain_remember: {
      let e2 = e2ee.clone();
      let cs = cloud_session.clone();
      Rc::new(move |ws_id, remember| {
        let orig = active_origin.get_untracked();
        e2.remember_on_device.set(remember);
        match e2.key_manager.set_key_persisted(&orig, ws_id, remember) {
          Ok(()) => {
            cs.set_explicit_unlock(ws_id, !remember);
            let lbl = e2.persistence_backend_label();
            e2.bump_rev();
            e2.settings_feedback.set(Some((
              if remember {
                tf!(
                  "已将本工作区密钥保存至系统钥匙串（{lbl}）",
                  "This workspace's key was saved to the system keychain ({lbl})"
                )
              } else {
                t!("已从本机系统钥匙串移除，下次重启需重新解锁").to_string()
              },
              false,
            )));
          }
          Err(err) => {
            e2.settings_feedback.set(Some((
              tf!(
                "更新系统钥匙串失败：{err}",
                "Could not update the system keychain: {err}"
              ),
              true,
            )));
          }
        }
      })
    },
    on_rotate_recovery: rotation.on_rotate_recovery,
    on_verify_recovery: rotation.on_verify_recovery,
    on_lock_now: {
      let e2 = e2ee.clone();
      let cs = cloud_session.clone();
      let th = toast_host;
      Rc::new(move |ws_id| {
        let orig = active_origin.get_untracked();
        cs.set_explicit_unlock(ws_id, true);
        e2.lock_workspace(&orig, ws_id);
        workspace_settings_open.set(false);
        th.show(t!("🔒 已锁定加密工作区并清除本机密钥"));
      })
    },
    on_open_pairings: {
      let e2 = e2ee.clone();
      let refresh = pairing.on_refresh.clone();
      Rc::new(move || {
        workspace_settings_open.set(false);
        e2.approval_status.set(String::new());
        e2.approval_modal_open.set(true);
        refresh();
      })
    },
    on_refresh_members: rotation.on_refresh_members,
    on_grant_member_wrap: rotation.on_grant_member_wrap,
    on_rotate_epoch: rotation.on_rotate_epoch,
    on_confirm_rotation: rotation.on_confirm_rotation,
  };

  E2eeAppCallbacks {
    settings_hooks,
    on_commit_create,
    on_unlock_recovery,
    on_start_pairing: pairing.on_start,
    pairing_actions: pairing.actions,
  }
}
