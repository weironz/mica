//! Keeping this device, the account's identity and the encrypted workspaces'
//! keys in step with the server: on sign-in, after an unlock, and when an open
//! page meets a key it does not have.

use crate::i18n::{t, tf};
use std::rc::Rc;
use std::sync::Arc;

use mica_api_types::e2ee::{
  E2eeUserIdentityResponse, E2eeWorkspaceKeyInfo, StoreE2eeEpochLinksRequest,
};
use mica_client::{E2eeKeyManager, IdentityPlan};
use mica_crypto::{MemberIdentityKeypair, RecoveryKdfParams, member_safety_code};
use uuid::Uuid;

use super::{CloudSessionHandles, is_cloud_origin, with_auto_refresh};
use crate::e2ee_identity_views::{IdentityActions, IdentityStatus};
use crate::net::CloudConnector;
use crate::toast::ToastHost;

/// Why a request made by an [`E2eeTask`] has no usable answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TaskError {
  /// The account signed out or changed meanwhile: touch nothing.
  Stale,
  Failed(String),
}

impl TaskError {
  /// The status, if the server did answer. Without one the request may have
  /// taken effect all the same.
  pub(crate) fn status(&self) -> Option<u16> {
    match self {
      Self::Stale => None,
      Self::Failed(err) => CloudConnector::error_http_status(err),
    }
  }
}

/// Async key work tied to the account and session it was started for.
pub(crate) struct E2eeTask {
  cs: CloudSessionHandles,
  conn: CloudConnector,
  auth_epoch: Option<u64>,
  pub(crate) origin: String,
  pub(crate) user_id: Uuid,
}

impl E2eeTask {
  /// `None` when no account is signed in for `origin`.
  pub(crate) fn begin(cs: &CloudSessionHandles, origin: String) -> Option<Self> {
    let user_id = Uuid::parse_str(cs.account_id.get_untracked().trim()).ok()?;
    let auth_epoch = cs.active_auth_epoch.get_untracked();
    (is_cloud_origin(&origin) && auth_epoch.is_some()).then(|| Self {
      conn: cs.cloud_connector.borrow().clone(),
      cs: cs.clone(),
      auth_epoch,
      origin,
      user_id,
    })
  }

  pub(crate) fn is_current(&self) -> bool {
    self.cs.active_auth_epoch.get_untracked() == self.auth_epoch
  }

  pub(crate) async fn call<T, F, Fut>(&mut self, op: F) -> Result<T, TaskError>
  where
    F: Fn(CloudConnector) -> Fut,
    Fut: Future<Output = Result<T, String>>,
  {
    let result = with_auto_refresh(&mut self.conn, op).await;
    if !self.is_current() {
      return Err(TaskError::Stale);
    }
    result.map(|(value, _)| value).map_err(TaskError::Failed)
  }

  async fn registered_identity(&mut self) -> Result<Option<E2eeUserIdentityResponse>, TaskError> {
    let user_id = self.user_id;
    match self
      .call(move |c| async move { c.get_user_e2ee_identity(user_id).await })
      .await
    {
      Ok(identity) => Ok(Some(identity)),
      Err(err) if err.status() == Some(404) => Ok(None),
      Err(err) => Err(err),
    }
  }
}

impl CloudSessionHandles {
  /// Whether the user asked for this workspace to stay locked on this device
  /// until they unlock it: they locked it, or chose not to have it remembered.
  /// The account identity could open it by itself.
  fn requires_explicit_unlock(&self, ws_id: Uuid) -> bool {
    self
      .vault
      .bool_pref(&format!("e2eeExplicitUnlock:{ws_id}"), false)
  }

  pub(crate) fn set_explicit_unlock(&self, ws_id: Uuid, required: bool) {
    if self.requires_explicit_unlock(ws_id) != required {
      let _ = self
        .vault
        .set_bool_pref(&format!("e2eeExplicitUnlock:{ws_id}"), required);
    }
  }

  /// Bring the account identity and the keys of `workspaces` up to date.
  pub(crate) fn sync_e2ee_account(&self, cache_origin: String, workspaces: Vec<Uuid>) {
    let Some(mut task) = E2eeTask::begin(self, cache_origin) else {
      return;
    };
    if self.e2ee_state.account_user_id.get_untracked() != Some(task.user_id) {
      self.e2ee_state.reset_account(Some(task.user_id));
    }
    // Most accounts have no encrypted workspace: they need no identity either.
    if workspaces.is_empty() {
      return;
    }
    let h = self.clone();
    self.spawn_on_app(async move {
      let Ok((identity, kept)) = h.sync_identity(&mut task).await else {
        return;
      };
      for ws_id in workspaces {
        if h
          .sync_workspace_keys(&mut task, identity.as_deref(), kept, ws_id)
          .await
          .is_err()
        {
          return;
        }
      }
      h.refresh_active_member_status(&mut task).await;
    });
  }

  /// Every encrypted workspace of `cache_origin`, after the identity changed.
  fn sync_all_e2ee(&self, cache_origin: &str) {
    let workspaces = self
      .workspaces
      .get_untracked()
      .into_iter()
      .filter(|w| w.origin == cache_origin && self.e2ee_state.is_workspace_encrypted(w.id))
      .map(|w| w.id)
      .collect();
    self.sync_e2ee_account(cache_origin.to_string(), workspaces);
  }

  /// Returns the identity on this device, and whether it is the registered one
  /// and kept somewhere that outlives this session.
  async fn sync_identity(
    &self,
    task: &mut E2eeTask,
  ) -> Result<(Option<Arc<MemberIdentityKeypair>>, bool), TaskError> {
    let e2 = &self.e2ee_state;
    let km = &e2.key_manager;
    let (origin, user_id) = (task.origin.clone(), task.user_id);
    let mut registered = match task.registered_identity().await {
      Ok(registered) => registered,
      Err(TaskError::Stale) => return Err(TaskError::Stale),
      // Without knowing what is registered, registering could replace it.
      Err(TaskError::Failed(_)) => return Ok((km.get_member_identity(&origin, user_id), false)),
    };
    // Registering may lose a race with another device; its answer is then
    // looked at like any other registered identity.
    for _ in 0..4 {
      let plan = km.plan_identity_sync(&origin, user_id, registered.as_ref());
      match (plan, &registered) {
        (Ok(IdentityPlan::Ready), Some(row)) => {
          let identity = km.get_member_identity(&origin, user_id);
          e2.identity_safety_code.set(
            identity
              .as_ref()
              .map(|identity| member_safety_code(identity.public_bundle())),
          );
          e2.identity_status.set(IdentityStatus::Ready {
            kept: row.durable,
            has_backup: row.encrypted_sk_b64.is_some(),
          });
          return Ok((identity, row.durable));
        }
        (Ok(IdentityPlan::NeedsLink), Some(row)) => {
          e2.identity_status.set(IdentityStatus::NeedsLink {
            has_backup: row.encrypted_sk_b64.is_some(),
          });
          break;
        }
        (Ok(IdentityPlan::Register(req)), _) => {
          let answer = task
            .call(move |c| {
              let req = req.clone();
              async move { c.register_e2ee_identity(&req).await }
            })
            .await;
          registered = match answer {
            Ok(row) => Some(row),
            Err(TaskError::Stale) => return Err(TaskError::Stale),
            Err(err) if err.status() == Some(409) => match task.registered_identity().await {
              Ok(row) => row,
              Err(TaskError::Stale) => return Err(TaskError::Stale),
              Err(_) => break,
            },
            Err(_) => break,
          };
        }
        _ => break,
      }
    }
    // An identity that is not the registered one still opens older wraps.
    Ok((km.get_member_identity(&origin, user_id), false))
  }

  /// Unlock `ws_id` if this account was granted its key, pick up earlier keys,
  /// and leave behind what the account's other devices need to do the same.
  async fn sync_workspace_keys(
    &self,
    task: &mut E2eeTask,
    identity: Option<&MemberIdentityKeypair>,
    identity_kept: bool,
    ws_id: Uuid,
  ) -> Result<(), TaskError> {
    let e2 = &self.e2ee_state;
    let km = &e2.key_manager;
    let origin = task.origin.clone();
    let web_blocked = e2.is_web_client.get_untracked()
      && e2
        .workspace_meta(ws_id)
        .is_some_and(|m| !m.allow_web_unlock);
    let may_open = || {
      km.is_unlocked(&origin, ws_id)
        || (identity.is_some() && !web_blocked && !self.requires_explicit_unlock(ws_id))
    };
    if !may_open() {
      return Ok(());
    }
    let wraps = match task
      .call(move |c| async move { c.get_my_e2ee_wraps(ws_id).await })
      .await
    {
      Ok(wraps) => wraps,
      Err(TaskError::Stale) => return Err(TaskError::Stale),
      Err(TaskError::Failed(_)) => return Ok(()),
    };
    e2.note_current_epoch(ws_id, wraps.current_epoch);
    // The user may have locked it while the request was under way.
    if !may_open() {
      return Ok(());
    }
    let was_locked = e2.is_workspace_locked(&origin, ws_id);
    let held_before = km.epoch_keys(&origin, ws_id).len();
    let persist = if held_before > 0 {
      km.has_persisted_key(&origin, ws_id)
    } else {
      e2.should_persist_key()
    };
    let opened = km
      .unlock_with_member_wraps(&origin, task.user_id, identity, &wraps, persist)
      .is_ok();
    if km.epoch_keys(&origin, ws_id).len() > held_before {
      e2.bump_rev();
      if was_locked && opened {
        self.show_unlocked_workspace(&origin, ws_id);
      } else {
        self.doc_sync.install_e2ee_keys(&origin, ws_id);
      }
    }
    if !opened {
      return Ok(());
    }

    let can_write = self
      .workspaces
      .get_untracked()
      .iter()
      .any(|w| w.id == ws_id && w.can_write_documents);
    if can_write
      && let Ok(links) = km.prepare_missing_epoch_links(&origin, ws_id, &wraps.epoch_links)
      && !links.is_empty()
    {
      let req = Rc::new(StoreE2eeEpochLinksRequest { links });
      let stored = task
        .call(move |c| {
          let req = req.clone();
          async move { c.store_e2ee_epoch_links(ws_id, &req).await }
        })
        .await;
      if stored == Err(TaskError::Stale) {
        return Err(TaskError::Stale);
      }
    }
    if let Some(identity) = identity.filter(|_| identity_kept)
      && let Ok(Some(req)) = km.prepare_own_wrap_if_missing(&origin, task.user_id, identity, &wraps)
    {
      let user_id = task.user_id;
      let req = Rc::new(req);
      if let Err(TaskError::Stale) = task
        .call(move |c| {
          let req = req.clone();
          async move { c.grant_e2ee_member_wrap(ws_id, user_id, &req).await }
        })
        .await
      {
        return Err(TaskError::Stale);
      }
    }
    Ok(())
  }

  /// Show the decrypted name everywhere and reload the workspace if it is open.
  fn show_unlocked_workspace(&self, origin: &str, ws_id: Uuid) {
    let name = self
      .e2ee_state
      .workspace_meta(ws_id)
      .and_then(|meta| {
        self
          .e2ee_state
          .key_manager
          .decrypt_workspace_name(origin, ws_id, &meta.encrypted_name_b64)
          .ok()
      })
      .unwrap_or_else(|| t!("加密工作区").to_string());
    self.workspaces.update(|list| {
      if let Some(entry) = list.iter_mut().find(|e| e.id == ws_id) {
        entry.name = name.clone();
      }
    });
    if self.active_origin.get_untracked() == origin
      && self.active_workspace_id.get_untracked() == ws_id
    {
      self.workspace_name.set(name.clone());
      self.refresh_after_e2ee_unlock(origin.to_string(), ws_id, name);
    }
  }

  /// The user unlocked `ws_id` with a code or another device.
  pub(crate) fn finish_explicit_unlock(&self, origin: String, ws_id: Uuid) {
    let e2 = &self.e2ee_state;
    self.set_explicit_unlock(
      ws_id,
      !e2.is_web_client.get_untracked() && !e2.should_persist_key(),
    );
    e2.unlock_error.set(String::new());
    e2.bump_rev();
    self.show_unlocked_workspace(&origin, ws_id);
    self.sync_e2ee_account(origin, vec![ws_id]);
  }

  /// Member status and `e2ee_rotation_required` of the open workspace, so that the
  /// rotation banner appears without visiting the settings.
  async fn refresh_active_member_status(&self, task: &mut E2eeTask) {
    let e2 = &self.e2ee_state;
    let ws_id = self.active_workspace_id.get_untracked();
    if self.active_origin.get_untracked() != task.origin
      || !e2.is_workspace_encrypted(ws_id)
      || e2.is_workspace_locked(&task.origin, ws_id)
    {
      return;
    }
    if let Ok(resp) = task
      .call(move |c| async move { c.list_e2ee_members(ws_id).await })
      .await
      && self.active_workspace_id.get_untracked() == ws_id
    {
      e2.e2ee_members.set(resp.members);
      e2.e2ee_rotation_required.set(resp.rotation_required);
    }
  }

  /// The open encrypted page needs the key of `epoch`: fetch the wraps granted to
  /// this account and the key chain, and hand the page what they lead to.
  pub(crate) fn fetch_missing_e2ee_key(&self, cache_origin: String, ws_id: Uuid, epoch: u32) {
    let Some(mut task) = E2eeTask::begin(self, cache_origin) else {
      return;
    };
    let h = self.clone();
    self.spawn_on_app(async move {
      let km = h.e2ee_state.key_manager.clone();
      // Only what this device already has: a fetch must never register anything.
      let identity = km.get_member_identity(&task.origin, task.user_id);
      if h
        .sync_workspace_keys(&mut task, identity.as_deref(), false, ws_id)
        .await
        .is_err()
      {
        return;
      }
      let origin = &task.origin;
      if km.get_key_for_epoch(origin, ws_id, epoch).is_some() {
        h.e2ee_state.bump_rev();
        h.doc_sync.install_e2ee_keys(origin, ws_id);
        return;
      }
      if km
        .get_key(origin, ws_id)
        .is_none_or(|(held, _)| epoch > held)
      {
        // Rotated elsewhere and not (yet) granted to this account: record the new
        // epoch so the unlock screen appears.
        h.e2ee_state.note_current_epoch(ws_id, epoch as i32);
      }
      h.doc_sync.report_missing_e2ee_key(
        origin,
        ws_id,
        &tf!("缺少第 {epoch} 版工作区密钥，部分加密内容暂时无法解密或上传", "Version {epoch} of the workspace key is missing, so some encrypted content can't be decrypted or uploaded for now"),
      );
    });
  }

  /// Key info as the server has it now, or what was last seen when it cannot be
  /// reached. A cached copy may predate a rotation made on another device.
  pub(crate) async fn latest_e2ee_key_info(
    &self,
    origin: &str,
    ws_id: Uuid,
  ) -> Result<E2eeWorkspaceKeyInfo, TaskError> {
    let cached = || {
      self
        .e2ee_state
        .workspace_meta(ws_id)
        .and_then(|meta| meta.key_info)
    };
    let Some(mut task) = E2eeTask::begin(self, origin.to_string()) else {
      return cached().ok_or_else(|| TaskError::Failed(t!("未登录").to_string()));
    };
    match task
      .call(move |c| async move { c.get_e2ee_key_info(ws_id).await })
      .await
    {
      Ok(info) => {
        self.e2ee_state.remember_key_info(&info);
        Ok(info)
      }
      Err(TaskError::Stale) => Err(TaskError::Stale),
      Err(err) => match cached().filter(|_| err.status().is_none()) {
        Some(info) => Ok(info),
        None => Err(err),
      },
    }
  }

  /// Adopt the identity a paired device handed over, then open everything else
  /// it was granted.
  pub(crate) async fn adopt_paired_identity(
    &self,
    task: &mut E2eeTask,
    identity: MemberIdentityKeypair,
  ) -> Result<(), TaskError> {
    let Some(registered) = task.registered_identity().await? else {
      return Ok(());
    };
    let km = &self.e2ee_state.key_manager;
    if km
      .install_paired_identity(&task.origin, task.user_id, &registered, identity)
      .is_ok()
    {
      self.sync_all_e2ee(&task.origin);
    }
    Ok(())
  }

  /// Provide the buttons of the identity card.
  pub(crate) fn install_identity_actions(&self, toast: ToastHost) {
    let run = move |cs: &CloudSessionHandles, action: IdentityAction| {
      let h = cs.clone();
      let origin = h.active_origin.get_untracked();
      let Some(mut task) = E2eeTask::begin(&h, origin) else {
        return;
      };
      if h.e2ee_state.identity_busy.get_untracked() {
        return;
      }
      h.e2ee_state.identity_busy.set(true);
      h.e2ee_state.identity_feedback.set(None);
      cs.spawn_on_app(async move {
        let result = h.run_identity_action(&mut task, action).await;
        if !task.is_current() {
          return;
        }
        h.e2ee_state.identity_busy.set(false);
        match result {
          Ok(message) => {
            h.e2ee_state
              .identity_feedback
              .set(Some((message.to_string(), false)));
            toast.show(message);
            h.sync_all_e2ee(&task.origin);
          }
          Err(message) => h.e2ee_state.identity_feedback.set(Some((message, true))),
        }
      });
    };
    let (backup, restore, reset) = (self.clone(), self.clone(), self.clone());
    *self.e2ee_state.identity_actions.borrow_mut() = Some(IdentityActions {
      on_create_backup: Rc::new(move || run(&backup, IdentityAction::Backup)),
      on_restore: Rc::new(move |code| run(&restore, IdentityAction::Restore(code))),
      on_reset: Rc::new(move || run(&reset, IdentityAction::Reset)),
    });
  }

  async fn run_identity_action(
    &self,
    task: &mut E2eeTask,
    action: IdentityAction,
  ) -> Result<&'static str, String> {
    let e2 = &self.e2ee_state;
    let km = &e2.key_manager;
    let (origin, user_id) = (task.origin.clone(), task.user_id);
    if let IdentityAction::Backup = action {
      let (req, code) = km
        .prepare_identity_backup(&origin, user_id, &RecoveryKdfParams::standard())
        .map_err(|e| {
          tf!(
            "生成备份码失败：{e}",
            "Could not create the backup code: {e}"
          )
        })?;
      put_identity(task, req).await?;
      e2.identity_backup_code
        .set(Some(code.to_formatted_string()));
      return Ok(t!("已创建账号加密备份码，请立即保存"));
    }
    let registered = match task.registered_identity().await {
      Ok(Some(registered)) => registered,
      Ok(None) => return Err(t!("服务器上没有账号加密身份").to_string()),
      Err(TaskError::Stale) => return Err(String::new()),
      Err(TaskError::Failed(err)) => {
        return Err(tf!(
          "读取账号加密身份失败：{err}",
          "Could not read the account encryption identity: {err}"
        ));
      }
    };
    match action {
      IdentityAction::Restore(code) => {
        km.restore_identity_from_backup(&origin, user_id, &registered, &code)
          .map_err(|_| t!("备份码错误或已被更换，请检查后重试").to_string())?;
        e2.identity_code_input.set(String::new());
        Ok(t!("已恢复账号加密身份"))
      }
      _ => {
        let (identity, req) =
          E2eeKeyManager::prepare_identity_reset(&registered).map_err(|e| e.to_string())?;
        put_identity(task, req).await?;
        km.install_member_identity(&origin, user_id, identity);
        e2.identity_reset_armed.set(false);
        e2.identity_backup_code.set(None);
        Ok(t!(
          "已重置账号加密身份；他人分享给你的加密工作区需要对方重新分发密钥"
        ))
      }
    }
  }
}

enum IdentityAction {
  Backup,
  Restore(String),
  Reset,
}

async fn put_identity(
  task: &mut E2eeTask,
  req: mica_api_types::e2ee::RegisterE2eeIdentityRequest,
) -> Result<(), String> {
  let answer = task
    .call(move |c| {
      let req = req.clone();
      async move { c.register_e2ee_identity(&req).await }
    })
    .await;
  match answer {
    Ok(_) => Ok(()),
    Err(err) if err.status() == Some(409) => {
      Err(t!("账号加密身份刚在另一台设备上改变，请刷新后重试").to_string())
    }
    Err(TaskError::Stale) => Err(String::new()),
    Err(TaskError::Failed(err)) => Err(tf!(
      "保存账号加密身份失败：{err}",
      "Could not save the account encryption identity: {err}"
    )),
  }
}
