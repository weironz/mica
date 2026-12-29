//! Device pairing as the user drives it, on the locked device and on the trusted
//! one. The protocol and its reasons are in `mica_crypto::pairing`; what matters
//! here is that the trusted device answers ONE request per user action. Each
//! answer gives a tampering server one guess at a matching code, so answering
//! whatever is listed, again and again, would let it guess until it succeeds.

use crate::i18n::{t, text, tf, ui};
use std::rc::Rc;
use std::time::Duration;

use mica_api_types::e2ee::PairingRecord;
use mica_client::E2eeKeyManager;
use nsh_base::button;
use nsh_core::{
  geometry::{px, relative},
  prelude::*,
};
use uuid::Uuid;

use crate::cloud_sync::{CloudSessionHandles, E2eeTask, TaskError, is_cloud_origin};
use crate::e2ee_identity_views::{note, small_button};
use crate::e2ee_views::{E2eeAppState, PendingPairingItem, format_sas_display};
use crate::mica_icons;
use crate::mica_theme::palette;
use crate::toast::ToastHost;

/// Matches the server's five-minute lifetime of a pairing request.
const PAIRING_LIFETIME: Duration = Duration::from_secs(300);
const POLL_INTERVAL: Duration = Duration::from_secs(1);

fn polls() -> std::ops::Range<u64> {
  0..PAIRING_LIFETIME.as_secs() / POLL_INTERVAL.as_secs()
}

/// What the trusted device's dialog can do with a listed request.
#[derive(Clone)]
pub struct PairingApprovalActions {
  pub on_check: Rc<dyn Fn(PairingRecord)>,
  pub on_approve: Rc<dyn Fn(PairingRecord)>,
  pub on_reject: Rc<dyn Fn(PairingRecord)>,
}

pub(crate) struct PairingCallbacks {
  pub(crate) on_start: Rc<dyn Fn(Uuid)>,
  pub(crate) on_refresh: Rc<dyn Fn()>,
  pub(crate) actions: PairingApprovalActions,
}

pub(crate) fn build_pairing_callbacks(
  cs: &CloudSessionHandles,
  toast: ToastHost,
) -> PairingCallbacks {
  let signed_in = |cs: &CloudSessionHandles| {
    is_cloud_origin(&cs.active_origin.get_untracked()) && cs.is_cloud_signed_in.get_untracked()
  };
  let (start, refresh) = (cs.clone(), cs.clone());
  let (check, approve, reject) = (cs.clone(), cs.clone(), cs.clone());
  PairingCallbacks {
    on_start: Rc::new(move |ws_id| {
      start.e2ee_state.unlock_error.set(String::new());
      if signed_in(&start) {
        let h = start.clone();
        start.spawn_on_app(async move { unlock_by_pairing(h, ws_id, toast).await });
      } else {
        preview_pairing(&start.e2ee_state, ws_id);
      }
    }),
    on_refresh: Rc::new(move || {
      if signed_in(&refresh) {
        let h = refresh.clone();
        refresh.spawn_on_app(async move { list_requests(h).await });
      }
    }),
    actions: PairingApprovalActions {
      on_check: Rc::new(move |record| {
        let h = check.clone();
        check.spawn_on_app(async move { check_request(h, record).await });
      }),
      on_approve: Rc::new(move |record| {
        if signed_in(&approve) {
          let h = approve.clone();
          approve.spawn_on_app(async move { approve_request(h, record, toast).await });
        } else {
          approve.e2ee_state.drop_request(record.pairing_id);
          toast.show(t!("已批准设备配对授权"));
        }
      }),
      on_reject: Rc::new(move |record| {
        let id = record.pairing_id;
        reject.e2ee_state.drop_request(id);
        reject
          .e2ee_state
          .approval_status
          .set(t!("已拒绝。请在新设备上重新发起配对").to_string());
        reject.spawn_cloud_op("拒绝设备配对", move |c| async move {
          c.consume_e2ee_pairing(id).await
        });
      }),
    },
  }
}

impl E2eeAppState {
  /// Stop dealing with a request: approved, rejected, expired or tampered with.
  fn drop_request(&self, pairing_id: Uuid) {
    self
      .pending_approvals
      .update(|list| list.retain(|item| item.record.pairing_id != pairing_id));
    if self.checking_pairing.get_untracked() == Some(pairing_id) {
      self.checking_pairing.set(None);
      *self.verified_approver.borrow_mut() = None;
    }
  }

  fn end_pairing(&self, error: impl Into<String>) {
    self.active_pairing_id.set(None);
    self.active_pairing_sas.set(None);
    self.unlock_error.set(error.into());
  }
}

/// Locked device: request, compare, and install what the trusted device sends.
async fn unlock_by_pairing(cs: CloudSessionHandles, ws_id: Uuid, toast: ToastHost) {
  let e2 = cs.e2ee_state.clone();
  let origin = cs.active_origin.get_untracked();
  let Some(mut task) = E2eeTask::begin(&cs, origin.clone()) else {
    return;
  };
  // A browser cannot keep an identity, so it does not ask for one.
  let wants_identity = !e2.is_web_client.get_untracked();
  let (mut session, start_req) = E2eeKeyManager::start_pairing(ws_id, wants_identity);
  let started = task
    .call(move |c| {
      let req = start_req.clone();
      async move { c.start_e2ee_pairing(&req).await }
    })
    .await;
  let id = match started {
    Ok(resp) => resp.pairing_id,
    Err(TaskError::Stale) => return,
    Err(TaskError::Failed(err)) => {
      return e2.end_pairing(tf!("发起配对失败：{err}", "Could not start pairing: {err}"));
    }
  };
  e2.active_pairing_sas.set(None);
  e2.active_pairing_id.set(Some(id));

  let mut code = None;
  let mut revealed = false;
  for _ in polls() {
    timer(POLL_INTERVAL).await;
    if !task.is_current() || e2.active_pairing_id.get_untracked() != Some(id) {
      return;
    }
    if !e2.is_workspace_locked(&origin, ws_id) {
      return e2.end_pairing("");
    }
    let record = match task
      .call(move |c| async move { c.get_e2ee_pairing(id).await })
      .await
    {
      Ok(record) => record,
      Err(TaskError::Stale) => return,
      Err(err) if err.status() == Some(404) => {
        return e2.end_pairing(t!("已信任设备拒绝了这次配对，请重新发起"));
      }
      Err(TaskError::Failed(_)) => continue,
    };
    if e2.active_pairing_id.get_untracked() != Some(id) {
      return;
    }
    if record.status != "pending" && record.status != "approved" {
      return e2.end_pairing(t!("配对请求已过期，请重新发起"));
    }
    if code.is_none() {
      code = match E2eeKeyManager::accept_pairing_challenge(&mut session, &record) {
        Ok(answer) => answer,
        Err(err) => {
          return e2.end_pairing(tf!(
            "配对校验失败，请重新发起：{err}",
            "Pairing check failed. Start again: {err}"
          ));
        }
      };
    }
    let Some((reveal, sas)) = code.clone() else {
      continue;
    };
    if !revealed {
      match task
        .call(move |c| {
          let reveal = reveal.clone();
          async move { c.reveal_e2ee_pairing(id, &reveal).await }
        })
        .await
      {
        Ok(_) => {
          revealed = true;
          if e2.active_pairing_id.get_untracked() == Some(id) {
            e2.active_pairing_sas.set(Some(sas));
          }
        }
        Err(TaskError::Stale) => return,
        Err(TaskError::Failed(_)) => {}
      }
      continue;
    }
    if record.status != "approved" {
      continue;
    }

    // Always the current key info: the workspace may have been rotated since the
    // cached copy was read, and the approval is for the current key.
    let key_info = match task
      .call(move |c| async move { c.get_e2ee_key_info(ws_id).await })
      .await
    {
      Ok(info) => info,
      Err(TaskError::Stale) => return,
      Err(TaskError::Failed(_)) => continue,
    };
    e2.remember_key_info(&key_info);
    let persist = e2.should_persist_key();
    let finished = e2
      .key_manager
      .finish_pairing(&origin, session, &record, &key_info, persist);
    let (name, identity) = match finished {
      Ok(done) => done,
      Err(err) => {
        return e2.end_pairing(tf!(
          "配对密钥解封或校验失败，请重新发起：{err}",
          "The pairing key could not be opened or checked. Start again: {err}"
        ));
      }
    };
    e2.end_pairing("");
    cs.finish_explicit_unlock(origin, ws_id);
    toast.show(tf!(
      "🔓 配对成功，已解锁工作区「{name}」",
      "🔓 Paired. Workspace “{name}” is unlocked"
    ));
    if let Some(identity) = identity
      && cs.adopt_paired_identity(&mut task, identity).await == Err(TaskError::Stale)
    {
      return;
    }
    let _ = task
      .call(move |c| async move { c.consume_e2ee_pairing(id).await })
      .await;
    return;
  }
  if e2.active_pairing_id.get_untracked() == Some(id) {
    e2.end_pairing(t!("配对请求已过期，请重新发起"));
  }
}

/// Trusted device: list open requests, and answer the request if it is the only
/// one. Among several the user picks theirs.
async fn list_requests(cs: CloudSessionHandles) {
  let e2 = cs.e2ee_state.clone();
  let origin = cs.active_origin.get_untracked();
  let Some(mut task) = E2eeTask::begin(&cs, origin.clone()) else {
    return;
  };
  e2.approval_status
    .set(t!("正在拉取待授权配对请求…").to_string());
  let records = match task
    .call(|c| async move { c.list_e2ee_pairings().await })
    .await
  {
    Ok(records) => records,
    Err(TaskError::Stale) => return,
    Err(TaskError::Failed(err)) => {
      e2.approval_status.set(tf!(
        "拉取配对请求失败：{err}",
        "Could not load pairing requests: {err}"
      ));
      return;
    }
  };
  let known = e2.pending_approvals.get_untracked();
  let items: Vec<PendingPairingItem> = records
    .into_iter()
    .filter(|record| {
      record.status == "pending"
        && !e2.is_workspace_locked(&origin, record.workspace_id)
        && e2.key_manager.is_unlocked(&origin, record.workspace_id)
    })
    .map(|record| PendingPairingItem {
      sas_code: known
        .iter()
        .find(|item| item.record.pairing_id == record.pairing_id)
        .and_then(|item| item.sas_code.clone()),
      record,
    })
    .collect();
  e2.pending_approvals.set(items.clone());
  e2.approval_status.set(String::new());
  let checking = e2.checking_pairing.get_untracked();
  if let [only] = items.as_slice()
    && only.record.old_nonce_b64.is_none()
    && checking != Some(only.record.pairing_id)
  {
    check_request(cs, only.record.clone()).await;
  }
}

/// Trusted device: answer one request and wait for the code to compare.
async fn check_request(cs: CloudSessionHandles, record: PairingRecord) {
  let e2 = cs.e2ee_state.clone();
  let id = record.pairing_id;
  let Some(mut task) = E2eeTask::begin(&cs, cs.active_origin.get_untracked()) else {
    return;
  };
  let fail = |message: &str| {
    e2.drop_request(id);
    e2.approval_status.set(message.to_string());
  };
  const START_AGAIN: &str = "这次配对已失效，请在新设备上重新发起";
  let Ok((mut approver, answer)) = E2eeKeyManager::challenge_pairing(&record) else {
    return fail(t!(START_AGAIN));
  };
  *e2.verified_approver.borrow_mut() = None;
  e2.checking_pairing.set(Some(id));
  match task
    .call(move |c| {
      let answer = answer.clone();
      async move { c.challenge_e2ee_pairing(id, &answer).await }
    })
    .await
  {
    Ok(_) => {}
    Err(TaskError::Stale) => return,
    Err(err) if err.status() == Some(409) => return fail(t!(START_AGAIN)),
    Err(TaskError::Failed(err)) => {
      return fail(&tf!(
        "应答配对请求失败：{err}",
        "Could not answer the pairing request: {err}"
      ));
    }
  }
  for _ in polls() {
    if e2.checking_pairing.get_untracked() != Some(id) {
      return;
    }
    match task
      .call(move |c| async move { c.get_e2ee_pairing(id).await })
      .await
    {
      Err(TaskError::Stale) => return,
      Err(err) if err.status() == Some(404) => return fail(t!(START_AGAIN)),
      Err(TaskError::Failed(_)) => {}
      Ok(current) if current.status != "pending" => return fail(t!(START_AGAIN)),
      Ok(current) => match E2eeKeyManager::verify_pairing_reveal(&mut approver, &current) {
        Ok(None) => {}
        Ok(Some(code)) => {
          if e2.checking_pairing.get_untracked() != Some(id) {
            return;
          }
          *e2.verified_approver.borrow_mut() = Some((id, approver));
          e2.pending_approvals.update(|list| {
            if let Some(item) = list.iter_mut().find(|i| i.record.pairing_id == id) {
              item.sas_code = Some(code);
            }
          });
          return;
        }
        // The new device committed to something else than it revealed: somebody
        // in between changed the exchange. Never retried by itself.
        Err(_) => {
          return fail("⚠ 这次配对的内容在途中被改动，已中止。请检查网络与服务器后再重新发起");
        }
      },
    }
    timer(POLL_INTERVAL).await;
  }
  if e2.checking_pairing.get_untracked() == Some(id) {
    fail(t!(START_AGAIN));
  }
}

/// Trusted device: the user confirmed the code.
async fn approve_request(cs: CloudSessionHandles, record: PairingRecord, toast: ToastHost) {
  let e2 = cs.e2ee_state.clone();
  let id = record.pairing_id;
  let Some(mut task) = E2eeTask::begin(&cs, cs.active_origin.get_untracked()) else {
    return;
  };
  let sealed = match e2.verified_approver.borrow().as_ref() {
    Some((verified, approver)) if *verified == id => e2
      .key_manager
      .approve_pairing(&task.origin, Some(task.user_id), approver, &record)
      .map_err(|err| err.to_string()),
    _ => Err(t!("请先核对安全码").to_string()),
  };
  let approval = match sealed {
    Ok(approval) => approval,
    Err(err) => {
      e2.approval_status
        .set(tf!("授权失败：{err}", "Could not approve: {err}"));
      return;
    }
  };
  match task
    .call(move |c| {
      let approval = approval.clone();
      async move { c.approve_e2ee_pairing(id, &approval).await }
    })
    .await
  {
    Ok(_) => {
      e2.drop_request(id);
      e2.approval_status.set(t!("已授权新设备 ✓").to_string());
      toast.show(t!("已批准设备配对授权"));
    }
    Err(TaskError::Stale) => {}
    Err(TaskError::Failed(err)) => e2
      .approval_status
      .set(tf!("授权失败：{err}", "Could not approve: {err}")),
  }
}

/// Without a server both ends are this device: run the exchange in place so the
/// screens can be seen.
fn preview_pairing(e2: &E2eeAppState, ws_id: Uuid) {
  let (mut session, req) = E2eeKeyManager::start_pairing(ws_id, false);
  let now = chrono::Utc::now();
  let mut record = PairingRecord {
    pairing_id: Uuid::new_v4(),
    workspace_id: ws_id,
    status: "pending".to_string(),
    new_pk_x25519_b64: req.new_pk_x25519_b64,
    new_pk_mlkem_b64: req.new_pk_mlkem_b64,
    commitment_b64: req.commitment_b64,
    wants_identity: false,
    old_pk_x25519_b64: None,
    old_nonce_b64: None,
    new_nonce_b64: None,
    ct_kem_b64: None,
    wrapped_wmk_b64: None,
    wrapped_identity_b64: None,
    created_at: now,
    expires_at: now + chrono::Duration::seconds(PAIRING_LIFETIME.as_secs() as i64),
  };
  let Ok((_, answer)) = E2eeKeyManager::challenge_pairing(&record) else {
    return;
  };
  record.old_pk_x25519_b64 = Some(answer.old_pk_x25519_b64);
  record.old_nonce_b64 = Some(answer.old_nonce_b64);
  if let Ok(Some((_, code))) = E2eeKeyManager::accept_pairing_challenge(&mut session, &record) {
    e2.active_pairing_id.set(Some(record.pairing_id));
    e2.active_pairing_sas.set(Some(code.clone()));
    e2.pending_approvals.update(|list| {
      list.push(PendingPairingItem {
        record,
        sas_code: Some(code),
      });
    });
  }
}

/// Dialog on an unlocked device to compare codes with a new device and hand over
/// the keys.
pub fn e2ee_pairing_approval_modal(
  state: E2eeAppState,
  dark_mode: Signal<bool>,
  actions: PairingApprovalActions,
) -> impl IntoElement {
  when(
    {
      let s = state.clone();
      move || s.approval_modal_open.get()
    },
    move || {
      let (st_bg, st_close, st_refresh, st_body) =
        (state.clone(), state.clone(), state.clone(), state.clone());
      let actions = actions.clone();
      view()
        .test_id("e2ee-pairing-approval-modal")
        .absolute()
        .inset_0()
        .z_index(72)
        .items_center()
        .justify_center()
        .bg(move || palette(dark_mode.get()).backdrop)
        .child(
          button()
            .accessibility_label(ui("关闭设备配对授权"))
            .absolute()
            .inset_0()
            .on_press(move || st_bg.approval_modal_open.set(false)),
        )
        .child(
          view()
            .w(px(420.0))
            .max_w(relative(0.92))
            .p(px(20.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(move || palette(dark_mode.get()).border_normal)
            .bg(move || palette(dark_mode.get()).surface_overlay)
            .gap(px(12.0))
            .z_index(73)
            .child(
              view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                  text("设备配对授权")
                    .text_size(px(15.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || palette(dark_mode.get()).text_primary),
                )
                .child(
                  view()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(dynamic(move || {
                      let st = st_refresh.clone();
                      view().child(small_button(
                        "e2ee-approval-refresh-btn",
                        t!("刷新"),
                        palette(dark_mode.get()),
                        false,
                        move || {
                          if let Some(refresh) = st.on_refresh_pairings.borrow().clone() {
                            refresh();
                          }
                        },
                      ))
                    }))
                    .child(
                      button()
                        .test_id("e2ee-approval-close")
                        .accessibility_label(ui("关闭"))
                        .w(px(26.0))
                        .h(px(26.0))
                        .items_center()
                        .justify_center()
                        .rounded(px(6.0))
                        .on_press(move || st_close.approval_modal_open.set(false))
                        .child(dynamic(move || {
                          mica_icons::close_sm(palette(dark_mode.get()).text_faint_hex)
                        })),
                    ),
                ),
            )
            .child(dynamic(move || {
              let p = palette(dark_mode.get());
              let items = st_body.pending_approvals.get();
              let status = st_body.approval_status.get();
              let checking = st_body.checking_pairing.get();
              let mut col = view().w_full().gap(px(10.0));
              if items.is_empty() && status.is_empty() {
                col = col.child(note(
                  t!(
                    "当前没有待授权的设备配对请求。请先在新设备上点「发起设备配对」，再点「刷新」。"
                  ),
                  p,
                ));
              }
              for (idx, item) in items.into_iter().enumerate() {
                col = col.child(request_card(idx, item, checking, &actions, p));
              }
              if !status.is_empty() {
                col = col.child(
                  text(status)
                    .test_id("e2ee-approval-status")
                    .text_size(px(12.0))
                    .text_color(p.accent),
                );
              }
              col
            })),
        )
    },
  )
}

fn request_card(
  idx: usize,
  item: PendingPairingItem,
  checking: Option<Uuid>,
  actions: &PairingApprovalActions,
  p: crate::mica_theme::MicaPalette,
) -> View {
  let record = item.record;
  let started = record.created_at.with_timezone(&chrono::Local);
  let mut card = view()
    .w_full()
    .p(px(12.0))
    .rounded(px(8.0))
    .bg(p.surface_sunken)
    .gap(px(8.0))
    .child(note(
      tf!(
        "新设备 · {} 发起",
        "New device · started {}",
        started.format("%H:%M:%S")
      ),
      p,
    ));
  let Some(code) = item.sas_code else {
    if checking == Some(record.pairing_id) {
      return card.child(note(t!("正在等待新设备应答…"), p));
    }
    if record.old_nonce_b64.is_some() {
      return card.child(note(t!("这个请求正由另一台设备核对。"), p));
    }
    let on_check = actions.on_check.clone();
    return card.child(view().flex_row().child(small_button(
      &format!("e2ee-approve-check-{idx}"),
      t!("核对这台设备"),
      p,
      true,
      move || on_check(record.clone()),
    )));
  };
  card = card
    .child(note(
      t!("请看新设备的屏幕，两边的 6 位安全码必须完全相同："),
      p,
    ))
    .child(
      text(format_sas_display(&code))
        .test_id("e2ee-approve-sas-code")
        .text_size(px(22.0))
        .font_weight(FontWeight::BOLD)
        .text_color(p.accent),
    )
    .child(note(
      if record.wants_identity {
        t!(
          "授权后，新设备会得到这个工作区的密钥和你的账号加密身份（可自动解锁你的其他加密工作区）。"
        )
      } else {
        t!("授权后，新设备会得到这个工作区的密钥。")
      },
      p,
    ));
  let (on_approve, on_reject) = (actions.on_approve.clone(), actions.on_reject.clone());
  let rejected = record.clone();
  card.child(
    view()
      .flex_row()
      .gap_2()
      .child(small_button(
        "e2ee-approve-confirm",
        t!("核对一致，允许授权"),
        p,
        true,
        move || on_approve(record.clone()),
      ))
      .child(small_button(
        "e2ee-approve-reject",
        t!("不一致，拒绝"),
        p,
        false,
        move || on_reject(rejected.clone()),
      )),
  )
}
