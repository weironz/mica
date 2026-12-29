//! The account's encryption identity as the user sees it: its safety code, the
//! backup code, and what to do when this device does not have it.

use crate::i18n::{t, text, ui};
use std::cell::RefCell;
use std::rc::Rc;

use nsh_base::{button, input};
use nsh_core::{SubmitBehavior, element::set_clipboard_text, geometry::px, prelude::*};

use crate::e2ee_views::E2eeAppState;
use crate::mica_theme::{MicaPalette, palette};

/// How this device stands towards the account's registered identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityStatus {
  /// Not signed in, or the server has not been asked yet.
  Unknown,
  /// This device holds it. `kept`: it survives this session somewhere.
  Ready { kept: bool, has_backup: bool },
  /// It exists, but only on another device or in a backup.
  NeedsLink { has_backup: bool },
}

impl IdentityStatus {
  /// Whether a locked workspace's screen should show the identity card: it is
  /// what stands between the user and automatic unlocking.
  pub fn needs_attention_when_locked(self, is_web: bool) -> bool {
    match self {
      Self::Unknown => false,
      Self::Ready { kept, .. } => is_web && !kept,
      Self::NeedsLink { .. } => true,
    }
  }
}

#[derive(Clone)]
pub struct IdentityActions {
  pub on_create_backup: Rc<dyn Fn()>,
  pub on_restore: Rc<dyn Fn(String)>,
  pub on_reset: Rc<dyn Fn()>,
}

/// Installed by the app shell; the card is also rendered without one in tests.
pub type IdentityActionsSlot = Rc<RefCell<Option<IdentityActions>>>;

/// A small button; `filled` marks the recommended choice.
pub(crate) fn small_button(
  test_id: &str,
  label: &str,
  p: MicaPalette,
  filled: bool,
  on_press: impl Fn() + 'static,
) -> View {
  view().child(
    button()
      .test_id(test_id)
      .px_3()
      .h(px(28.0))
      .items_center()
      .justify_center()
      .rounded(px(6.0))
      .border_1()
      .border_color(if filled { p.accent } else { p.border_normal })
      .bg(if filled { p.accent } else { p.surface_base })
      .on_press(on_press)
      .child(
        text(label.to_string())
          .text_size(px(12.0))
          .text_color(if filled { p.on_primary } else { p.text_primary }),
      ),
  )
}

pub(crate) fn note(content: impl Into<String>, p: MicaPalette) -> View {
  view().child(
    text(content.into())
      .text_size(px(11.5))
      .text_color(p.text_muted),
  )
}

/// The identity card, shown in workspace settings and on the lock screen.
pub fn identity_card(state: E2eeAppState, dark_mode: Signal<bool>) -> impl IntoElement {
  view().w_full().child(dynamic(move || {
    let p = palette(dark_mode.get());
    let status = state.identity_status.get();
    let mut card = view()
      .test_id("e2ee-identity-card")
      .w_full()
      .p(px(12.0))
      .rounded(px(8.0))
      .border_1()
      .border_color(p.border_subtle)
      .bg(p.surface_base)
      .gap(px(8.0))
      .child(
        text("🪪 账号加密身份")
          .text_size(px(12.5))
          .font_weight(FontWeight::SEMIBOLD)
          .text_color(p.text_primary),
      );
    card = match status {
      IdentityStatus::Unknown => card.child(note(t!("正在与服务器核对账号加密身份…"), p)),
      IdentityStatus::Ready { kept, has_backup } => {
        ready_section(card, &state, kept, has_backup, p)
      }
      IdentityStatus::NeedsLink { has_backup } => link_section(card, &state, has_backup, p),
    };
    if state.identity_busy.get() {
      card = card.child(note(t!("处理中…"), p));
    }
    if let Some((message, is_err)) = state.identity_feedback.get() {
      card = card.child(
        text(message)
          .test_id("e2ee-identity-feedback")
          .text_size(px(12.0))
          .text_color(if is_err { p.danger } else { p.accent }),
      );
    }
    card
  }))
}

fn ready_section(
  mut card: View,
  state: &E2eeAppState,
  kept: bool,
  has_backup: bool,
  p: MicaPalette,
) -> View {
  if let Some(code) = state.identity_safety_code.get() {
    card = card
      .child(note(
        t!("你的安全码。对方给你分发密钥前，请通过电话或当面把它念给对方核对："),
        p,
      ))
      .child(
        text(code)
          .test_id("e2ee-identity-safety-code")
          .text_size(px(14.0))
          .font_weight(FontWeight::SEMIBOLD)
          .text_color(p.text_primary),
      );
  }
  card = card.child(note(
    match (kept, has_backup) {
      (_, true) => t!("已设置账号加密备份码：没有其他设备时，可以凭它在新设备上恢复。"),
      (true, false) => t!("身份保存在你的设备上。再设置一个备份码，设备全部丢失时也能恢复。"),
      (false, false) => {
        t!("这个身份只存在于当前页面，刷新或关闭后就会失效，到时需要对方重新分发密钥。设置备份码后即可长期使用。")
      }
    },
    p,
  ));
  if let Some(code) = state.identity_backup_code.get() {
    let copy = code.clone();
    let st = state.clone();
    return card.child(
      view()
        .w_full()
        .p(px(10.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(p.accent)
        .bg(p.surface_sunken)
        .gap(px(6.0))
        .child(note(
          t!("账号加密备份码（只显示这一次，请立即保存；旧备份码已失效）："),
          p,
        ))
        .child(
          text(code)
            .test_id("e2ee-identity-backup-code")
            .text_size(px(12.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.text_primary),
        )
        .child(
          view()
            .flex_row()
            .gap_2()
            .child(small_button(
              "e2ee-identity-backup-copy",
              t!("复制备份码"),
              p,
              true,
              move || {
                let copy = copy.clone();
                spawn(async move {
                  let _ = set_clipboard_text(&copy).await;
                });
              },
            ))
            .child(small_button(
              "e2ee-identity-backup-saved",
              t!("我已保存"),
              p,
              false,
              move || st.identity_backup_code.set(None),
            )),
        ),
    );
  }
  let st = state.clone();
  card.child(view().flex_row().child(small_button(
    "e2ee-identity-create-backup",
    if has_backup {
      t!("更换备份码")
    } else {
      t!("创建备份码")
    },
    p,
    !has_backup,
    move || {
      if let Some(actions) = st.identity_actions.borrow().clone() {
        (actions.on_create_backup)();
      }
    },
  )))
}

fn link_section(mut card: View, state: &E2eeAppState, has_backup: bool, p: MicaPalette) -> View {
  let is_web = state.is_web_client.get();
  card = card.child(note(
    if is_web {
      t!("这个账号的加密身份保存在你的其他设备上，此浏览器还没有它，因此不能自动解锁分享给你的加密工作区。")
    } else {
      t!("这个账号的加密身份保存在你的其他设备上。从那台设备配对，身份会一并交给这台设备。")
    },
    p,
  ));
  if has_backup {
    let (st_value, st_change) = (state.clone(), state.clone());
    let (st_submit, st_press) = (state.clone(), state.clone());
    let restore = |st: &E2eeAppState, code: String| {
      if let Some(actions) = st.identity_actions.borrow().clone() {
        (actions.on_restore)(code);
      }
    };
    card = card
      .child(
        input()
          .test_id("e2ee-identity-restore-input")
          .submit_behavior(SubmitBehavior::Submit)
          .placeholder(ui("输入账号加密备份码"))
          .w_full()
          .h(px(34.0))
          .px_3()
          .rounded(px(6.0))
          .border_1()
          .border_color(p.border_normal)
          .bg(p.surface_sunken)
          .text_size(px(12.5))
          .text_color(p.text_primary)
          .value(move || st_value.identity_code_input.get())
          .on_change(move |v: &str| st_change.identity_code_input.set(v.to_owned()))
          .on_submit(move |v: &str| restore(&st_submit, v.to_string())),
      )
      .child(view().flex_row().child(small_button(
        "e2ee-identity-restore-btn",
        t!("用备份码恢复"),
        p,
        true,
        move || restore(&st_press, st_press.identity_code_input.get_untracked()),
      )));
    if is_web {
      card = card.child(note(
        t!(
          "在浏览器里输入备份码，等于信任服务器此刻发给你的网页代码；更稳妥的做法是在桌面端恢复。"
        ),
        p,
      ));
    }
  }
  let (st_arm, st_reset, st_cancel) = (state.clone(), state.clone(), state.clone());
  if !state.identity_reset_armed.get() {
    return card.child(view().flex_row().child(small_button(
      "e2ee-identity-reset-btn",
      t!("都找不到了，重置身份…"),
      p,
      false,
      move || st_arm.identity_reset_armed.set(true),
    )));
  }
  card
    .child(
      text("重置后旧身份和旧备份码作废，其他设备也要重新配对；别人分享给你的加密工作区需要对方重新核对安全码并分发密钥。")
        .text_size(px(11.5))
        .text_color(p.danger),
    )
    .child(
      view()
        .flex_row()
        .gap_2()
        .child(small_button(
          "e2ee-identity-reset-confirm",
          t!("确认重置"),
          p,
          true,
          move || {
            if let Some(actions) = st_reset.identity_actions.borrow().clone() {
              (actions.on_reset)();
            }
          },
        ))
        .child(small_button(
          "e2ee-identity-reset-cancel",
          t!("取消"),
          p,
          false,
          move || st_cancel.identity_reset_armed.set(false),
        )),
    )
}
