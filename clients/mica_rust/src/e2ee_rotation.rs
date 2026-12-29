//! Workspace key administration: changing the recovery code, granting the key to
//! members, and rotating it. Every step that decides who can read the workspace
//! is confirmed by the server before the user is told it happened.

use crate::i18n::{t, text, tf};
use std::rc::Rc;
use std::time::Duration;

use mica_api_types::e2ee::{E2eeMemberKeyStatus, E2eeWorkspaceKeyInfo};
use mica_client::{E2eeKeyManager, RotationRecipients};
use mica_crypto::{MemberPublicKeyBundle, RecoveryKdfParams};
use nsh_core::{geometry::px, prelude::*};
use uuid::Uuid;

use crate::cloud_sync::{CloudSessionHandles, E2eeTask, TaskError, is_cloud_origin};
use crate::e2ee_identity_views::{note, small_button};
use crate::e2ee_views::{E2eeAppState, E2eeSettingsHooks};
use crate::mica_theme::MicaPalette;
use crate::toast::ToastHost;

/// A rotation that stopped because members' keys need checking. It keeps the
/// exact keys whose safety codes are on screen: the confirmation must not apply
/// to anything fetched later.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RotationReview {
  pub workspace_id: Uuid,
  pub revoke_user_id: Option<Uuid>,
  pub recipients: RotationRecipients,
}

pub(crate) struct RotationCallbacks {
  pub(crate) on_rotate_recovery: Rc<dyn Fn(Uuid)>,
  pub(crate) on_verify_recovery: Rc<dyn Fn(Uuid, String)>,
  pub(crate) on_refresh_members: Rc<dyn Fn(Uuid)>,
  pub(crate) on_grant_member_wrap: Rc<dyn Fn(Uuid, E2eeMemberKeyStatus)>,
  pub(crate) on_rotate_epoch: Rc<dyn Fn(Uuid, Option<Uuid>)>,
  pub(crate) on_confirm_rotation: Rc<dyn Fn(bool)>,
}

#[derive(Clone)]
struct Admin {
  cs: CloudSessionHandles,
  settings_open: Signal<bool>,
  toast: ToastHost,
  fast_kdf: bool,
}

/// What became of a request whose own answer was lost.
enum Outcome {
  Applied,
  NotApplied,
  Unknown,
}

pub(crate) fn build_rotation_callbacks(
  cs: &CloudSessionHandles,
  settings_open: Signal<bool>,
  toast: ToastHost,
  fast_kdf: bool,
) -> RotationCallbacks {
  let admin = Admin {
    cs: cs.clone(),
    settings_open,
    toast,
    fast_kdf,
  };
  let (a1, a2, a3) = (admin.clone(), admin.clone(), admin.clone());
  let (a4, a5, a6) = (admin.clone(), admin.clone(), admin);
  RotationCallbacks {
    on_rotate_recovery: Rc::new(move |ws_id| {
      a1.exclusive(|a| async move { a.change_recovery_code(ws_id).await });
    }),
    on_verify_recovery: Rc::new(move |ws_id, code| a2.verify_recovery_code(ws_id, code)),
    on_refresh_members: Rc::new(move |ws_id| {
      let a = a3.clone();
      a3.cs.spawn_on_app(async move {
        if let Some(mut task) = a.task()
          && a.refresh_members(&mut task, ws_id).await == Ok(())
        {
          a.cs.e2ee_state.settings_feedback.set(None);
        }
      });
    }),
    on_grant_member_wrap: Rc::new(move |ws_id, member| {
      a4.exclusive(|a| async move { a.grant(ws_id, member).await });
    }),
    on_rotate_epoch: Rc::new(move |ws_id, revoke| {
      a5.exclusive(|a| async move { a.start_rotation(ws_id, revoke).await });
    }),
    on_confirm_rotation: Rc::new(move |include_reviewed| {
      let Some(review) = a6.cs.e2ee_state.rotation_review.get_untracked() else {
        return;
      };
      a6.exclusive(|a| async move {
        a.cs.e2ee_state.rotation_review.set(None);
        let recipients = if include_reviewed {
          E2eeKeyManager::confirm_reviewed_recipients(review.recipients)
        } else {
          review.recipients.approved
        };
        a.rotate(review.workspace_id, review.revoke_user_id, recipients)
          .await;
      });
    }),
  }
}

impl Admin {
  fn state(&self) -> &E2eeAppState {
    &self.cs.e2ee_state
  }

  fn origin(&self) -> String {
    self.cs.active_origin.get_untracked()
  }

  fn is_cloud(&self) -> bool {
    is_cloud_origin(&self.origin()) && self.cs.is_cloud_signed_in.get_untracked()
  }

  fn task(&self) -> Option<E2eeTask> {
    E2eeTask::begin(&self.cs, self.origin())
  }

  fn kdf(&self) -> RecoveryKdfParams {
    if self.fast_kdf {
      RecoveryKdfParams::fast_for_test()
    } else {
      RecoveryKdfParams::standard()
    }
  }

  fn feedback(&self, message: impl Into<String>, is_error: bool) {
    self
      .state()
      .settings_feedback
      .set(Some((message.into(), is_error)));
  }

  /// Run one administrative action at a time: two rotations started together
  /// would each show a recovery code, and only one of them would work.
  fn exclusive<Fut>(&self, action: impl FnOnce(Admin) -> Fut)
  where
    Fut: Future<Output = ()> + 'static,
  {
    let busy = self.state().member_action_busy;
    if busy.get_untracked() {
      return;
    }
    busy.set(true);
    let auth_epoch = self.cs.active_auth_epoch;
    let started_in = auth_epoch.get_untracked();
    let work = action(self.clone());
    self.cs.spawn_on_app(async move {
      work.await;
      // After a sign-out the flag belongs to whatever the next account does.
      if auth_epoch.get_untracked() == started_in {
        busy.set(false);
      }
    });
  }

  async fn refresh_members(&self, task: &mut E2eeTask, ws_id: Uuid) -> Result<(), TaskError> {
    match task
      .call(move |c| async move { c.list_e2ee_members(ws_id).await })
      .await
    {
      Ok(resp) => {
        self.state().e2ee_members.set(resp.members);
        self
          .state()
          .e2ee_rotation_required
          .set(resp.rotation_required);
        Ok(())
      }
      Err(err) => {
        if let TaskError::Failed(message) = &err {
          self.feedback(
            tf!(
              "拉取加密成员列表失败：{message}",
              "Could not load the encrypted members: {message}"
            ),
            true,
          );
        }
        Err(err)
      }
    }
  }

  /// Ask the server whether a request that failed without an answer was applied.
  async fn settle(
    &self,
    task: &mut E2eeTask,
    ws_id: Uuid,
    err: &TaskError,
    applied: impl Fn(&E2eeWorkspaceKeyInfo) -> bool,
  ) -> Result<Outcome, TaskError> {
    if err.status().is_some_and(|status| status < 500) {
      return Ok(Outcome::NotApplied);
    }
    for attempt in 1..=4u64 {
      timer(Duration::from_secs(attempt)).await;
      match task
        .call(move |c| async move { c.get_e2ee_key_info(ws_id).await })
        .await
      {
        Ok(info) if applied(&info) => return Ok(Outcome::Applied),
        // It may still be on its way; only the last look is taken as final.
        Ok(_) if attempt == 4 => return Ok(Outcome::NotApplied),
        Err(TaskError::Stale) => return Err(TaskError::Stale),
        _ => {}
      }
    }
    Ok(Outcome::Unknown)
  }

  fn show_recovery_code(&self, code: String, unconfirmed: bool) {
    self.state().rotated_recovery_unconfirmed.set(unconfirmed);
    self.state().rotated_recovery_code.set(Some(code));
  }

  async fn change_recovery_code(&self, ws_id: Uuid) {
    let e2 = self.state();
    let origin = self.origin();
    let (req, code) = match e2
      .key_manager
      .prepare_rotate_recovery_code(&origin, ws_id, &self.kdf())
    {
      Ok(prepared) => prepared,
      Err(err) => {
        return self.feedback(
          tf!(
            "轮换恢复码失败：{err}",
            "Could not replace the recovery code: {err}"
          ),
          true,
        );
      }
    };
    if self.is_cloud() {
      let Some(mut task) = self.task() else {
        return;
      };
      let body = req.clone();
      let sent = task
        .call(move |c| {
          let body = body.clone();
          async move { c.update_e2ee_workspace(ws_id, &body).await }
        })
        .await;
      if let Err(err) = sent {
        let wrap = req.recovery_wrap_b64.clone();
        let applied =
          move |info: &E2eeWorkspaceKeyInfo| Some(&info.recovery_wrap_b64) == wrap.as_ref();
        match self.settle(&mut task, ws_id, &err, applied).await {
          Err(_) => return,
          Ok(Outcome::Applied) => {}
          Ok(Outcome::NotApplied) => {
            let reason = match err {
              TaskError::Failed(reason) => reason,
              TaskError::Stale => return,
            };
            return self.feedback(
              tf!(
                "轮换恢复码失败，原恢复码仍然有效：{reason}",
                "Could not replace the recovery code. The old one still works: {reason}"
              ),
              true,
            );
          }
          Ok(Outcome::Unknown) => {
            self.show_recovery_code(code.to_formatted_string(), true);
            return self.feedback(t!("网络中断，未能确认恢复码是否已更换"), true);
          }
        }
      }
    }
    if let Some(mut meta) = e2.workspace_meta(ws_id) {
      if let Some(info) = meta.key_info.as_mut() {
        if let Some(wrap) = req.recovery_wrap_b64 {
          info.recovery_wrap_b64 = wrap;
        }
        if let Some(kdf) = req.recovery_kdf {
          info.recovery_kdf = kdf;
        }
      }
      e2.register_encrypted_workspace(meta);
    }
    self.show_recovery_code(code.to_formatted_string(), false);
    self.feedback(t!("恢复码已轮换，旧恢复码已失效"), false);
  }

  fn verify_recovery_code(&self, ws_id: Uuid, code: String) {
    let feedback = self.state().verify_feedback;
    if code.trim().is_empty() {
      feedback.set(Some((t!("请先粘贴恢复码再校验").to_string(), true)));
      return;
    }
    let cs = self.cs.clone();
    let origin = self.origin();
    self.cs.spawn_on_app(async move {
      let info = match cs.latest_e2ee_key_info(&origin, ws_id).await {
        Ok(info) => info,
        Err(TaskError::Stale) => return,
        Err(TaskError::Failed(err)) => {
          feedback.set(Some((
            tf!(
              "拉取密钥信息失败：{err}",
              "Could not load the key information: {err}"
            ),
            true,
          )));
          return;
        }
      };
      feedback.set(Some(
        match E2eeKeyManager::verify_recovery_code(&info, &code) {
          Ok(()) => {
            cs.e2ee_state.verify_code_input.set(String::new());
            (t!("✓ 恢复码校验通过，备份有效").to_string(), false)
          }
          Err(_) => (t!("恢复码错误或已失效，请重新核对").to_string(), true),
        },
      ));
    });
  }

  /// The user compared `member`'s safety code; hand over the current key.
  async fn grant(&self, ws_id: Uuid, member: E2eeMemberKeyStatus) {
    let e2 = self.state();
    e2.grant_review.set(None);
    let (Some(mut task), Some(public)) = (self.task(), E2eeKeyManager::member_public_key(&member))
    else {
      return self.feedback(t!("该成员尚未上传 E2EE 身份公钥"), true);
    };
    let user_id = member.user_id;
    let req =
      match e2
        .key_manager
        .prepare_member_wrap_request(&task.origin, ws_id, user_id, &public)
      {
        Ok(req) => req,
        Err(err) => {
          return self.feedback(
            tf!(
              "封装成员密钥失败：{err}",
              "Could not encrypt the key for the member: {err}"
            ),
            true,
          );
        }
      };
    let result = task
      .call(move |c| {
        let req = req.clone();
        async move { c.grant_e2ee_member_wrap(ws_id, user_id, &req).await }
      })
      .await;
    match result {
      Ok(_) => self.toast.show(t!("🔐 已为协作者分发加密密钥包裹")),
      Err(TaskError::Stale) => return,
      Err(err) if err.status() == Some(409) => self.feedback(
        t!("对方刚更换了加密身份，安全码已改变。请按列表中的新安全码重新核对后再分发"),
        true,
      ),
      Err(TaskError::Failed(err)) => self.feedback(
        tf!(
          "分发成员密钥失败：{err}",
          "Could not send the key to the member: {err}"
        ),
        true,
      ),
    }
    let _ = self.refresh_members(&mut task, ws_id).await;
  }

  /// Rotate at once when every member's key is already approved; otherwise stop
  /// and show the codes to compare.
  async fn start_rotation(&self, ws_id: Uuid, revoke_user_id: Option<Uuid>) {
    let e2 = self.state();
    e2.rotation_review.set(None);
    let mut my_user_id = None;
    if self.is_cloud() {
      let Some(mut task) = self.task() else {
        return;
      };
      my_user_id = Some(task.user_id);
      // Not the list on screen: it may be from before somebody joined.
      if self.refresh_members(&mut task, ws_id).await.is_err() {
        return;
      }
    }
    let recipients = match e2.key_manager.rotation_recipients(
      &self.origin(),
      ws_id,
      my_user_id,
      &e2.e2ee_members.get_untracked(),
      revoke_user_id,
    ) {
      Ok(recipients) => recipients,
      Err(err) => {
        return self.feedback(
          tf!(
            "生成轮换密钥失败：{err}",
            "Could not create a new key: {err}"
          ),
          true,
        );
      }
    };
    if !recipients.needs_review.is_empty() {
      e2.rotation_review.set(Some(RotationReview {
        workspace_id: ws_id,
        revoke_user_id,
        recipients,
      }));
      self.settings_open.set(true);
      return self.feedback(t!("有成员的加密身份需要先核对，见下方"), true);
    }
    self
      .rotate(ws_id, revoke_user_id, recipients.approved)
      .await;
  }

  async fn rotate(
    &self,
    ws_id: Uuid,
    revoke_user_id: Option<Uuid>,
    recipients: Vec<(Uuid, MemberPublicKeyBundle)>,
  ) {
    let e2 = self.state();
    let origin = self.origin();
    let name = self
      .cs
      .workspaces
      .get_untracked()
      .into_iter()
      .find(|w| w.id == ws_id)
      .map_or_else(|| t!("加密工作区").to_string(), |w| w.name);
    let (req, code, wmk, epoch) = match e2.key_manager.prepare_rotate_epoch_request(
      &origin,
      ws_id,
      &name,
      revoke_user_id,
      &recipients,
      self.kdf(),
    ) {
      Ok(prepared) => prepared,
      Err(err) => {
        return self.feedback(
          tf!(
            "生成轮换密钥失败：{err}",
            "Could not create a new key: {err}"
          ),
          true,
        );
      }
    };
    let code = code.to_formatted_string();
    let req = Rc::new(req);
    let mut task = None;
    if self.is_cloud() {
      let Some(mut running) = self.task() else {
        return;
      };
      let body = req.clone();
      let sent = running
        .call(move |c| {
          let body = body.clone();
          async move { c.rotate_e2ee_epoch(ws_id, &body).await }
        })
        .await;
      if let Err(err) = sent {
        let check = req.clone();
        let applied =
          move |info: &E2eeWorkspaceKeyInfo| E2eeKeyManager::rotation_took_effect(&check, info);
        match self.settle(&mut running, ws_id, &err, applied).await {
          Err(_) => return,
          Ok(Outcome::Applied) => {}
          Ok(Outcome::NotApplied) => {
            let reason = match err {
              TaskError::Stale => return,
              err if err.status() == Some(409) => {
                t!("成员或密钥版本刚发生变化，请刷新成员后重试").to_string()
              }
              TaskError::Failed(reason) => reason,
            };
            return self.feedback(
              tf!(
                "轮换密钥失败，原密钥仍然有效：{reason}",
                "Could not replace the key. The old one still works: {reason}"
              ),
              true,
            );
          }
          Ok(Outcome::Unknown) => {
            self.show_recovery_code(code, true);
            self.settings_open.set(true);
            return self.feedback(t!("网络中断，未能确认工作区密钥是否已轮换"), true);
          }
        }
      }
      task = Some(running);
    }

    // Remember it on this device only if the workspace was remembered before.
    let persist = e2.key_manager.has_persisted_key(&origin, ws_id);
    if let Err(err) = e2
      .key_manager
      .install_key(&origin, ws_id, epoch, wmk.clone(), persist)
    {
      // The server already uses the new key: hold it at least for this session.
      let _ = e2
        .key_manager
        .install_key(&origin, ws_id, epoch, wmk, false);
      self.toast.show(tf!(
        "新密钥未能存入系统钥匙串：{err}",
        "The new key could not be saved to the system keychain: {err}"
      ));
    }
    if let Some(mut meta) = e2.workspace_meta(ws_id) {
      meta.key_epoch = epoch as i32;
      meta.encrypted_name_b64 = req.new_encrypted_name_b64.clone();
      meta.key_info = meta
        .key_info
        .map(|info| E2eeKeyManager::key_info_after_rotation(info, &req));
      e2.register_encrypted_workspace(meta);
    }
    self.cs.doc_sync.install_e2ee_keys(&origin, ws_id);
    e2.e2ee_rotation_required.set(false);
    self.show_recovery_code(code, false);
    self.settings_open.set(true);
    self.feedback(
      tf!(
        "✓ 已轮换至 Key Epoch v{epoch}",
        "✓ Now on key epoch v{epoch}"
      ),
      false,
    );
    self.toast.show(tf!(
      "🔐 已轮换工作区主密钥至 Epoch v{epoch}",
      "🔐 Workspace key replaced (epoch v{epoch})"
    ));
    if let Some(mut task) = task {
      let _ = self.refresh_members(&mut task, ws_id).await;
    }
  }
}

fn review_box(test_id: &str, title: &str, p: MicaPalette) -> View {
  view()
    .test_id(test_id)
    .w_full()
    .p(px(10.0))
    .rounded(px(8.0))
    .border_1()
    .border_color(p.accent)
    .bg(p.surface_sunken)
    .gap(px(6.0))
    .child(
      text(title.to_string())
        .text_size(px(12.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_primary),
    )
}

fn safety_code_line(
  state: &E2eeAppState,
  origin: &str,
  member: &E2eeMemberKeyStatus,
  p: MicaPalette,
) -> View {
  let code = state
    .key_manager
    .member_safety_code(origin, state.account_user_id.get_untracked(), member)
    .unwrap_or_default();
  view()
    .child(note(
      tf!("{}（{}）", "{} ({})", member.display_name, member.email),
      p,
    ))
    .child(
      text(code)
        .test_id("e2ee-review-safety-code")
        .text_size(px(13.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_primary),
    )
}

/// Compare the safety code before a member gets the key for the first time.
pub(crate) fn grant_review_card(
  hooks: &E2eeSettingsHooks,
  origin: &str,
  ws_id: Uuid,
  p: MicaPalette,
) -> Option<View> {
  let member = hooks.state.grant_review.get()?;
  let grant = hooks.on_grant_member_wrap.clone();
  let review = hooks.state.grant_review;
  Some(
    review_box("e2ee-grant-review", t!("先核对对方的安全码"), p)
      .child(safety_code_line(&hooks.state, origin, &member, p))
      .child(note(
        t!("请打电话或当面让对方念出「账号加密身份」里显示的安全码，与上面完全一致才分发。不要只通过 Mica 或邮件核对。"),
        p,
      ))
      .child(
        view()
          .flex_row()
          .gap_2()
          .child(small_button(
            "e2ee-grant-confirm",
            t!("已核对，分发"),
            p,
            true,
            move || grant(ws_id, member.clone()),
          ))
          .child(small_button("e2ee-grant-cancel", t!("取消"), p, false, move || {
            review.set(None)
          })),
      ),
  )
}

/// Members whose key changed or was never approved, holding up a rotation.
pub(crate) fn rotation_review_card(
  hooks: &E2eeSettingsHooks,
  origin: &str,
  ws_id: Uuid,
  p: MicaPalette,
) -> Option<View> {
  let review = hooks
    .state
    .rotation_review
    .get()
    .filter(|review| review.workspace_id == ws_id)?;
  let (with, without) = (
    hooks.on_confirm_rotation.clone(),
    hooks.on_confirm_rotation.clone(),
  );
  let slot = hooks.state.rotation_review;
  let mut card = review_box("e2ee-rotation-review", t!("轮换前请核对这些成员的安全码"), p).child(note(
    t!("他们的加密身份与上次授权时不同，或还没有核对过。可能是对方换了设备，也可能是有人在冒充；请打电话或当面核对。"),
    p,
  ));
  for member in &review.recipients.needs_review {
    card = card.child(safety_code_line(&hooks.state, origin, member, p));
  }
  Some(
    card
      .child(small_button(
        "e2ee-rotation-review-include",
        t!("已核对，一并授权并轮换"),
        p,
        true,
        move || with(true),
      ))
      .child(small_button(
        "e2ee-rotation-review-exclude",
        t!("先轮换，暂不授权他们"),
        p,
        false,
        move || without(false),
      ))
      .child(small_button(
        "e2ee-rotation-review-cancel",
        t!("取消"),
        p,
        false,
        move || slot.set(None),
      )),
  )
}
