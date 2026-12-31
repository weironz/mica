//! Settings Tabs 1-3: Shortcuts, Account, and API Tokens.

use super::*;
use crate::cloud_sync::readable_error;
use crate::i18n::{t, text, tf, ui};

// ── Tab 1: 快捷键 (25 rows in 3 groups) ──────────────────────────────────────

pub(super) fn shortcuts_tab(dm: Signal<bool>, allow_local: bool) -> impl IntoElement {
  const APP_ROWS_DESKTOP: &[(&str, &str)] = &[
    (
      "Ctrl + K / Ctrl + Shift + K",
      "全局命令面板（模糊跳转页面与快捷命令）",
    ),
    ("Ctrl + N", "新建页面"),
    ("Ctrl + \\", "打开 / 关闭同窗口右侧双栏分屏"),
    ("Ctrl + Alt + R", "切换阅读模式（专注只读浏览）"),
    ("Ctrl + F", "页内查找"),
    ("Ctrl + Shift + P", "插件命令面板"),
    ("Ctrl + Alt + Shift + 1…9", "已绑定的插件命令"),
    ("F3 / Shift + F3", "查找下一个 / 上一个（在查找栏内）"),
    ("Ctrl + Shift + F", "搜索工作区"),
    ("Ctrl + ,", "打开设置"),
    ("F2", "重命名选中的页面/文件夹"),
    ("Ctrl + T", "在新标签页打开页面"),
    ("Ctrl + W", "关闭当前标签页"),
    ("Ctrl + Tab / Ctrl + Shift + Tab", "下一个 / 上一个标签页"),
    ("Ctrl + Click", "侧栏：把这一行加进多选／取出"),
    ("Shift + Click", "侧栏：选中同一父级下的一段连续行"),
    ("Esc", "侧栏：清空多选（点侧栏外任意处同样清空）"),
    ("Ctrl + 滚轮 / Ctrl + = / - / 0", "缩放界面 / 重置缩放"),
  ];
  const APP_ROWS_WEB: &[(&str, &str)] = &[
    (
      "Ctrl + K / Ctrl + Shift + K",
      "全局命令面板（模糊跳转页面与快捷命令）",
    ),
    ("Ctrl + \\", "打开 / 关闭同窗口右侧双栏分屏"),
    ("Ctrl + Alt + R", "切换阅读模式（专注只读浏览）"),
    ("Ctrl + F", "页内查找"),
    ("Ctrl + Shift + P", "插件命令面板"),
    ("Ctrl + Alt + Shift + 1…9", "已绑定的插件命令"),
    ("F3 / Shift + F3", "查找下一个 / 上一个（在查找栏内）"),
    ("Ctrl + Shift + F", "搜索工作区"),
    ("Ctrl + ,", "打开设置"),
    ("F2", "重命名选中的页面/文件夹"),
    ("Ctrl + Click", "侧栏：把这一行加进多选／取出"),
    ("Shift + Click", "侧栏：选中同一父级下的一段连续行"),
    ("Esc", "侧栏：清空多选（点侧栏外任意处同样清空）"),
    ("Ctrl + 滚轮 / Ctrl + = / - / 0", "缩放界面 / 重置缩放"),
  ];
  const FMT_ROWS: &[(&str, &str)] = &[
    ("Ctrl + B", "加粗"),
    ("Ctrl + I", "斜体"),
    ("Ctrl + Shift + S", "删除线"),
    ("Ctrl + Shift + H", "高亮"),
    ("Ctrl + E", "行内代码"),
    ("Ctrl + K", "选中文本时插入链接"),
    ("Ctrl + Alt + 1…6", "一至六级标题"),
    ("Ctrl + Alt + 0", "转为正文（段落）"),
    ("Tab / Shift + Tab", "增加 / 减少列表或代码缩进"),
  ];
  const EDIT_ROWS: &[(&str, &str)] = &[
    ("Ctrl + Z", "撤销"),
    ("Ctrl + Shift + Z", "重做"),
    ("Ctrl + A", "全选"),
    ("Ctrl + C / X / V", "复制 / 剪切 / 粘贴"),
    ("Ctrl + Shift + V", "粘贴为纯文本"),
    ("/", "斜杠命令菜单"),
  ];

  let app_rows = if allow_local {
    APP_ROWS_DESKTOP
  } else {
    APP_ROWS_WEB
  };
  let footer_note = if allow_local {
    t!(
      "在 macOS 上用 ⌘ 代替 Ctrl。标题快捷键遵循 Notion/Word 约定（Ctrl+Alt+N）。\n注意：Ctrl+, 可能被中文输入法吞掉（标点切换）；若无响应，请切换到英文输入。"
    )
  } else {
    t!(
      "在 macOS 上用 ⌘ 代替 Ctrl。标题快捷键遵循 Notion/Word 约定（Ctrl+Alt+N）—— 浏览器会拦截 Ctrl+N/T/W/Tab。\n注意：Ctrl+, 可能被中文输入法吞掉（标点切换）；若无响应，请切换到英文输入。"
    )
  };

  view()
    .w_full()
    .gap_4()
    .child(
      text("常用快捷键")
        .text_size(px(13.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(move || palette(dm.get()).text_primary),
    )
    .child(shortcut_group("应用", app_rows, dm))
    .child(shortcut_group("编辑器 —— 格式", FMT_ROWS, dm))
    .child(shortcut_group("编辑器 —— 编辑", EDIT_ROWS, dm))
    .child(
      text(footer_note)
        .text_size(px(12.0))
        .text_color(move || palette(dm.get()).text_faint),
    )
}

fn shortcut_group(
  title: &'static str,
  rows: &[(&'static str, &'static str)],
  dm: Signal<bool>,
) -> impl IntoElement {
  let mut col = setting_card(dm).gap_2().child(
    text(title)
      .text_size(px(12.5))
      .font_weight(FontWeight::MEDIUM)
      .text_color(move || palette(dm.get()).text_muted),
  );
  for &(keys, desc) in rows {
    col = col.child(
      view()
        .w_full()
        .py_1()
        .flex_row()
        .items_center()
        .gap_4()
        .child(
          view()
            .px_2()
            .py_1()
            .rounded(px(6.0))
            .bg(move || palette(dm.get()).surface_sunken)
            .border_1()
            .border_color(move || palette(dm.get()).border_strong)
            .child(
              text(keys)
                .text_size(px(11.5))
                .font_family("Consolas")
                .text_color(move || palette(dm.get()).text_primary),
            ),
        )
        .child(
          text(desc)
            .flex_1()
            .text_size(px(13.0))
            .text_color(move || palette(dm.get()).text_primary),
        ),
    );
  }
  col
}

// ── Tab 2: 账户 ──────────────────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
pub(super) fn account_tab(
  props: Rc<SettingsViewProps>,
  email_draft: LinkedSignal<String>,
  password_draft: Signal<String>,
  display_name_draft: LinkedSignal<String>,
  cur_pass_draft: Signal<String>,
  new_pass_draft: Signal<String>,
  account_msg: Signal<String>,
  account_msg_err: Signal<bool>,
  delete_confirm_open: Signal<bool>,
  delete_pass_draft: Signal<String>,
) -> impl IntoElement {
  let signed = props.is_cloud_signed_in;
  let (p1, p2) = (props.clone(), props);
  view()
    .w_full()
    .gap_4()
    .child(when(
      move || !signed.get(),
      move || cloud_login_card(p1.clone(), email_draft, password_draft),
    ))
    .child(when(
      move || signed.get(),
      move || {
        cloud_signed_in_section(
          p2.clone(),
          password_draft,
          display_name_draft,
          cur_pass_draft,
          new_pass_draft,
          account_msg,
          account_msg_err,
          delete_confirm_open,
          delete_pass_draft,
        )
      },
    ))
}

fn cloud_login_card(
  props: Rc<SettingsViewProps>,
  email_draft: LinkedSignal<String>,
  password_draft: Signal<String>,
) -> impl IntoElement {
  let dm = props.dark_mode;
  let server_url = props.server_url;
  let cloud_status = props.cloud_status;
  let on_check = props.on_check_server.clone();
  let on_login_btn = props.on_cloud_login.clone();
  let on_login_sub = props.on_cloud_login.clone();

  setting_card(dm)
    .gap_3()
    .child(
      view()
        .gap_1()
        .child(
          text("登录 Mica 云端账号")
            .text_size(px(14.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || palette(dm.get()).text_primary),
        )
        .child(
          text("连接自托管或官方 Mica 同步服务，在多设备间实时同步 CRDT 文档")
            .text_size(px(12.0))
            .text_color(move || palette(dm.get()).text_muted),
        ),
    )
    .child(labeled_box(
      "服务器地址",
      dm,
      view()
        .flex_row()
        .items_center()
        .gap_2()
        .child(if props.allow_local {
          styled_input(dm)
            .test_id("settings-server-url")
            .placeholder("https://your-mica-server.example.com")
            .flex_1()
            .value(move || server_url.get())
            .on_change(move |v: &str| server_url.set(v.to_owned()))
            .into_element()
        } else {
          view()
            .test_id("settings-server-url-readonly")
            .flex_1()
            .px_3()
            .py_2()
            .rounded(px(6.0))
            .border_1()
            .border_color(move || palette(dm.get()).border_subtle)
            .bg(move || palette(dm.get()).surface_sunken)
            .child(
              text(move || server_url.get())
                .text_size(px(12.5))
                .text_color(move || palette(dm.get()).text_muted)
                .truncate(),
            )
            .into_element()
        })
        .child(action_pill(
          "settings-check-server",
          "检测连接",
          dm,
          move || {
            on_check(server_url.get_untracked());
          },
        )),
    ))
    .child(labeled_box(
      "账号邮箱",
      dm,
      styled_input(dm)
        .test_id("settings-email-input")
        .placeholder("you@example.com")
        .w_full()
        .value(move || email_draft.get())
        .on_change(move |v: &str| email_draft.set(v.to_owned())),
    ))
    .child(labeled_box(
      "登录密码",
      dm,
      styled_input(dm)
        .test_id("settings-password-input")
        .placeholder(ui("输入账号密码"))
        .masked(true)
        .submit_behavior(SubmitBehavior::Submit)
        .w_full()
        .value(move || password_draft.get())
        .on_change(move |v: &str| password_draft.set(v.to_owned()))
        .on_submit(move |_: &str| {
          on_login_sub(
            server_url.get_untracked(),
            email_draft.get_untracked(),
            password_draft.get_untracked(),
          );
        }),
    ))
    .child(
      view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_3()
        .child(primary_btn(
          "settings-login-btn",
          "登录并启用同步",
          dm,
          move || {
            on_login_btn(
              server_url.get_untracked(),
              email_draft.get_untracked(),
              password_draft.get_untracked(),
            );
          },
        ))
        .child(
          text(move || crate::i18n::stored_label(&cloud_status.get()))
            .flex_1()
            .text_size(px(12.0))
            .text_color(move || palette(dm.get()).text_muted)
            .truncate(),
        ),
    )
}

#[allow(clippy::too_many_arguments)]
fn cloud_signed_in_section(
  props: Rc<SettingsViewProps>,
  password_draft: Signal<String>,
  display_name_draft: LinkedSignal<String>,
  cur_pass_draft: Signal<String>,
  new_pass_draft: Signal<String>,
  account_msg: Signal<String>,
  account_msg_err: Signal<bool>,
  delete_confirm_open: Signal<bool>,
  delete_pass_draft: Signal<String>,
) -> impl IntoElement {
  let dm = props.dark_mode;
  let email = props.account_email;
  let name = props.account_name;
  let avatar_url = props.avatar_url;
  let avatar_busy = props.avatar_busy;
  let server_url = props.server_url;
  let cloud_status = props.cloud_status;
  let on_sync = props.on_sync_now.clone();
  let on_logout = props.on_cloud_logout.clone();
  let on_up_av = props.on_upload_avatar.clone();
  let on_del_av = props.on_delete_avatar.clone();
  let on_prof = props.on_update_profile.clone();
  let on_pass = props.on_change_password.clone();
  let on_del = props.on_delete_account.clone();

  view()
    .w_full()
    .gap_4()
    .child(
      setting_card(dm)
        .gap_3()
        .child(
          view()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
              view()
                .flex_row()
                .items_center()
                .gap_3()
                .child(crate::user_avatar::user_avatar(
                  dm,
                  avatar_url,
                  name,
                  email,
                  44.0,
                  18.0,
                  Some(palette(dm.get_untracked()).accent_soft),
                ))
                .child(
                  view()
                    .gap_1()
                    .child(
                      text(move || {
                        let e = email.get();
                        if e.trim().is_empty() {
                          t!("已登录云端账号").into()
                        } else {
                          e
                        }
                      })
                      .text_size(px(14.0))
                      .font_weight(FontWeight::SEMIBOLD)
                      .text_color(move || palette(dm.get()).text_primary),
                    )
                    .child(
                      text(move || tf!("服务器：{}", "Server: {}", server_url.get()))
                        .text_size(px(12.0))
                        .text_color(move || palette(dm.get()).text_muted),
                    ),
                ),
            )
            .child(
              view()
                .px_2()
                .py_1()
                .rounded(px(6.0))
                .bg(move || palette(dm.get()).success_wash)
                .child(
                  text("云端已连接")
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || palette(dm.get()).success),
                ),
            ),
        )
        .child(
          view()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(action_pill(
              "settings-change-avatar-btn",
              "更换头像",
              dm,
              move || {
                if avatar_busy.get_untracked() {
                  return;
                }
                if let Some(cb) = &on_up_av {
                  cb(Rc::new(move |res| match res {
                    Ok(()) => {
                      account_msg.set(t!("头像已更新").into());
                      account_msg_err.set(false);
                    }
                    Err(e) => {
                      account_msg.set(readable_error(e));
                      account_msg_err.set(true);
                    }
                  }));
                } else {
                  account_msg.set(t!("当前环境不支持修改头像").into());
                  account_msg_err.set(true);
                }
              },
            ))
            .child(when(move || avatar_url.get().is_some(), {
              let del_cb = on_del_av.clone();
              move || {
                let dcb = del_cb.clone();
                danger_outline_btn(
                  "settings-remove-avatar-btn",
                  "移除头像",
                  dm,
                  move || {
                    if avatar_busy.get_untracked() {
                      return;
                    }
                    if let Some(cb) = &dcb {
                      cb(Rc::new(move |res| match res {
                        Ok(()) => {
                          account_msg.set(t!("头像已移除").into());
                          account_msg_err.set(false);
                        }
                        Err(e) => {
                          account_msg.set(readable_error(e));
                          account_msg_err.set(true);
                        }
                      }));
                    }
                  },
                )
              }
            }))
            .child(when(
              move || avatar_busy.get(),
              move || {
                text("正在上传头像…")
                  .text_size(px(12.0))
                  .text_color(move || palette(dm.get()).text_muted)
              },
            )),
        )
        .child(
          view()
            .px_3()
            .py_2()
            .rounded(px(6.0))
            .bg(move || palette(dm.get()).surface_base)
            .border_1()
            .border_color(move || palette(dm.get()).border_subtle)
            .child(
              text(move || crate::i18n::stored_label(&cloud_status.get()))
                .text_size(px(12.0))
                .text_color(move || palette(dm.get()).text_muted),
            ),
        )
        .child(
          view()
            .flex_row()
            .items_center()
            .gap_2()
            .child(primary_btn(
              "settings-sync-now-btn",
              "立即同步",
              dm,
              move || on_sync(),
            ))
            .child(danger_outline_btn(
              "settings-logout-btn",
              "退出登录",
              dm,
              move || {
                password_draft.set(String::new());
                on_logout();
              },
            )),
        ),
    )
    .child(
      setting_card(dm)
        .gap_3()
        .child(labeled_box(
          "显示名称",
          dm,
          view()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
              styled_input(dm)
                .test_id("settings-display-name-input")
                .placeholder(ui("输入显示名称"))
                .flex_1()
                .value(move || display_name_draft.get())
                .on_change(move |v: &str| display_name_draft.set(v.to_owned())),
            )
            .child(action_pill(
              "settings-save-profile-btn",
              "保存名称",
              dm,
              move || {
                let next = display_name_draft.get_untracked().trim().to_string();
                if next.is_empty() {
                  account_msg.set(t!("显示名称不能为空").into());
                  account_msg_err.set(true);
                  return;
                }
                if let Some(cb) = &on_prof {
                  cb(
                    next,
                    Rc::new(move |res| match res {
                      Ok(()) => {
                        account_msg.set(t!("已保存").into());
                        account_msg_err.set(false);
                      }
                      Err(e) => {
                        account_msg.set(readable_error(e));
                        account_msg_err.set(true);
                      }
                    }),
                  );
                } else {
                  account_msg.set(t!("需要连接云端账号后才能修改个人资料").into());
                  account_msg_err.set(true);
                }
              },
            )),
        ))
        .child(
          view()
            .gap_2()
            .pt_2()
            .border_t_1()
            .border_color(move || palette(dm.get()).border_subtle)
            .child(
              text("修改密码")
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || palette(dm.get()).text_primary),
            )
            .child(
              styled_input(dm)
                .test_id("settings-cur-password-input")
                .placeholder(ui("当前密码"))
                .masked(true)
                .w_full()
                .value(move || cur_pass_draft.get())
                .on_change(move |v: &str| cur_pass_draft.set(v.to_owned())),
            )
            .child(
              styled_input(dm)
                .test_id("settings-new-password-input")
                .placeholder(ui("新密码（至少 8 位）"))
                .masked(true)
                .w_full()
                .value(move || new_pass_draft.get())
                .on_change(move |v: &str| new_pass_draft.set(v.to_owned())),
            )
            .child(action_pill(
              "settings-change-password-btn",
              "修改密码",
              dm,
              move || {
                let np = new_pass_draft.get_untracked();
                if np.len() < 8 {
                  account_msg.set(t!("新密码至少需要 8 个字符").into());
                  account_msg_err.set(true);
                  return;
                }
                if let Some(cb) = &on_pass {
                  cb(
                    cur_pass_draft.get_untracked(),
                    np,
                    Rc::new(move |res| match res {
                      Ok(()) => {
                        cur_pass_draft.set(String::new());
                        new_pass_draft.set(String::new());
                        account_msg.set(t!("密码已修改，请重新登录所有设备").into());
                        account_msg_err.set(false);
                      }
                      Err(e) => {
                        account_msg.set(readable_error(e));
                        account_msg_err.set(true);
                      }
                    }),
                  );
                } else {
                  account_msg.set(t!("需要连接云端账号后才能修改密码").into());
                  account_msg_err.set(true);
                }
              },
            )),
        )
        .child(when(
          move || !account_msg.get().is_empty(),
          move || {
            text(move || account_msg.get())
              .text_size(px(12.0))
              .text_color(move || {
                let p = palette(dm.get());
                if account_msg_err.get() {
                  p.danger
                } else {
                  p.success
                }
              })
          },
        )),
    )
    .child(totp_and_sessions_cards(
      props.clone(),
      account_msg,
      account_msg_err,
    ))
    .child(
      setting_card(dm)
        .gap_2()
        .child(
          view()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
              text("危险操作")
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || palette(dm.get()).danger),
            )
            .child(danger_outline_btn(
              "settings-delete-account-btn",
              "注销账号",
              dm,
              move || {
                delete_confirm_open.set(!delete_confirm_open.get_untracked());
              },
            )),
        )
        .child(when(
          move || delete_confirm_open.get(),
          move || {
            let del_cb = on_del.clone();
            view()
              .p_3()
              .rounded(px(6.0))
              .bg(move || palette(dm.get()).danger_wash)
              .gap_2()
              .child(
                text("此操作不可撤销，请输入当前密码确认永久注销账号：")
                  .text_size(px(12.0))
                  .text_color(move || palette(dm.get()).danger),
              )
              .child(
                view()
                  .flex_row()
                  .items_center()
                  .gap_2()
                  .child(
                    styled_input(dm)
                      .test_id("settings-delete-account-pass")
                      .placeholder(ui("输入当前密码确认"))
                      .masked(true)
                      .flex_1()
                      .value(move || delete_pass_draft.get())
                      .on_change(move |v: &str| delete_pass_draft.set(v.to_owned())),
                  )
                  .child(danger_solid_btn(
                    "settings-delete-account-confirm",
                    "确认注销",
                    dm,
                    move || {
                      if let Some(cb) = &del_cb {
                        cb(
                          delete_pass_draft.get_untracked(),
                          Rc::new(move |res| match res {
                            Ok(()) => {
                              delete_pass_draft.set(String::new());
                              delete_confirm_open.set(false);
                            }
                            Err(e) => {
                              account_msg.set(readable_error(e));
                              account_msg_err.set(true);
                            }
                          }),
                        );
                      } else {
                        account_msg.set(t!("需要连接云端账号后才能执行注销操作").into());
                        account_msg_err.set(true);
                      }
                    },
                  )),
              )
          },
        )),
    )
}

fn totp_and_sessions_cards(
  props: Rc<SettingsViewProps>,
  account_msg: Signal<String>,
  account_msg_err: Signal<bool>,
) -> impl IntoElement {
  let dm = props.dark_mode;
  let totp_status = props.totp_status;
  let totp_setup = props.totp_setup;
  let active_sessions = props.active_sessions;
  let on_start_totp = props.on_start_totp_setup.clone();
  let on_verify_totp = props.on_verify_totp.clone();
  let on_disable_totp = props.on_disable_totp.clone();
  let on_revoke_session = props.on_revoke_session.clone();

  let verify_code_draft = signal(String::new());
  let disable_open = signal(false);
  let disable_pw_draft = signal(String::new());
  let disable_code_draft = signal(String::new());

  view()
    .w_full()
    .gap_4()
    .child(
      setting_card(dm)
        .test_id("settings-totp-card")
        .gap_3()
        .child(dynamic(move || {
          let st = totp_status.get();
          let setup_opt = totp_setup.get();
          let p = palette(dm.get());
          let start_cb = on_start_totp.clone();
          let verify_cb = on_verify_totp.clone();
          let disable_cb = on_disable_totp.clone();

          let mut card = view().w_full().gap_2().child(
            view()
              .flex_row()
              .items_center()
              .justify_between()
              .child(
                view()
                  .gap(px(2.0))
                  .child(
                    text("两步验证（TOTP 2FA）")
                      .text_size(px(13.0))
                      .font_weight(FontWeight::MEDIUM)
                      .text_color(p.text_primary),
                  )
                  .child(
                    text(if st.enabled {
                      tf!("已启用 · 剩余 {} 个一次性恢复码", "On · {} one-time recovery codes left", st.recovery_codes_remaining)
                    } else {
                      t!("使用身份验证器 App（Google Authenticator / 1Password / Bitwarden）保护登录安全").to_string()
                    })
                    .text_size(px(11.5))
                    .text_color(p.text_muted),
                  ),
              )
              .child(if st.enabled {
                danger_outline_btn("settings-totp-disable-toggle", "关闭 2FA", dm, move || {
                  disable_open.set(!disable_open.get_untracked());
                })
                .into_element()
              } else {
                action_pill("settings-totp-setup-btn", "开启两步验证", dm, move || {
                  if let Some(cb) = &start_cb {
                    cb(Rc::new(move |res| {
                      if let Err(e) = res {
                        account_msg.set(readable_error(e));
                        account_msg_err.set(true);
                      }
                    }));
                  }
                })
                .into_element()
              }),
          );

          if let Some(setup) = setup_opt {
            let secret_copy = setup.secret.clone();
            let uri_copy = setup.otpauth_uri.clone();
            let codes_joined = setup.recovery_codes.join("  ");
            let codes_copy = setup.recovery_codes.join("\n");
            card = card.child(
              view()
                .w_full()
                .p_3()
                .rounded(px(8.0))
                .bg(p.surface_sunken)
                .border_1()
                .border_color(p.border_subtle)
                .gap_2()
                .child(
                  text("1. 在身份验证器中添加下方密钥（或导入 otpauth URI）：")
                    .text_size(px(12.0))
                    .text_color(p.text_primary),
                )
                .child(
                  view()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                      text(setup.secret.clone())
                        .flex_1()
                        .selectable(true)
                        .text_size(px(12.0))
                        .font_family("Consolas")
                        .text_color(p.text_primary),
                    )
                    .child(action_pill("settings-totp-copy-secret", "复制密钥", dm, move || {
                      drop(set_clipboard_text(secret_copy.clone()));
                    }))
                    .child(action_pill("settings-totp-copy-uri", "复制 URI", dm, move || {
                      drop(set_clipboard_text(uri_copy.clone()));
                    })),
                )
                .child(
                  text("2. 妥善保存一次性恢复码（仅此显示一次）：")
                    .text_size(px(12.0))
                    .text_color(p.text_muted),
                )
                .child(
                  view()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                      text(codes_joined)
                        .flex_1()
                        .selectable(true)
                        .text_size(px(11.5))
                        .font_family("Consolas")
                        .text_color(p.text_primary),
                    )
                    .child(action_pill("settings-totp-copy-codes", "复制恢复码", dm, move || {
                      drop(set_clipboard_text(codes_copy.clone()));
                    })),
                )
                .child(
                  view()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                      styled_input(dm)
                        .test_id("settings-totp-verify-input")
                        .placeholder(ui("输入 6 位动态验证码完成激活"))
                        .flex_1()
                        .value(move || verify_code_draft.get())
                        .on_change(move |v: &str| verify_code_draft.set(v.to_owned())),
                    )
                    .child(primary_btn(
                      "settings-totp-verify-btn",
                      "验证并启用",
                      dm,
                      move || {
                        let code = verify_code_draft.get_untracked().trim().to_string();
                        if code.is_empty() {
                          return;
                        }
                        if let Some(cb) = &verify_cb {
                          cb(
                            code,
                            Rc::new(move |res| match res {
                              Ok(()) => {
                                verify_code_draft.set(String::new());
                                account_msg.set(t!("两步验证已启用").into());
                                account_msg_err.set(false);
                              }
                              Err(e) => {
                                account_msg.set(readable_error(e));
                                account_msg_err.set(true);
                              }
                            }),
                          );
                        }
                      },
                    )),
                ),
            );
          }

          if st.enabled && disable_open.get() {
            card = card.child(
              view()
                .w_full()
                .p_3()
                .rounded(px(8.0))
                .bg(p.danger_wash)
                .gap_2()
                .child(
                  styled_input(dm)
                    .test_id("settings-totp-disable-pw")
                    .placeholder(ui("当前密码"))
                    .masked(true)
                    .w_full()
                    .value(move || disable_pw_draft.get())
                    .on_change(move |v: &str| disable_pw_draft.set(v.to_owned())),
                )
                .child(
                  view()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                      styled_input(dm)
                        .test_id("settings-totp-disable-code")
                        .placeholder(ui("6 位验证码或恢复码"))
                        .flex_1()
                        .value(move || disable_code_draft.get())
                        .on_change(move |v: &str| disable_code_draft.set(v.to_owned())),
                    )
                    .child(danger_solid_btn(
                      "settings-totp-disable-confirm",
                      "确认关闭",
                      dm,
                      move || {
                        if let Some(cb) = &disable_cb {
                          cb(
                            disable_pw_draft.get_untracked(),
                            disable_code_draft.get_untracked(),
                            Rc::new(move |res| match res {
                              Ok(()) => {
                                disable_pw_draft.set(String::new());
                                disable_code_draft.set(String::new());
                                disable_open.set(false);
                                account_msg.set(t!("已关闭两步验证").into());
                                account_msg_err.set(false);
                              }
                              Err(e) => {
                                account_msg.set(readable_error(e));
                                account_msg_err.set(true);
                              }
                            }),
                          );
                        }
                      },
                    )),
                ),
            );
          }

          card
        })),
    )
    .child(
      setting_card(dm)
        .test_id("settings-sessions-card")
        .gap_2()
        .child(
          text("已登录设备")
            .text_size(px(13.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || palette(dm.get()).text_primary),
        )
        .child(dynamic(move || {
          let sessions = active_sessions.get();
          let p = palette(dm.get());
          if sessions.is_empty() {
            return view().child(
              text("暂无可列出的活跃设备会话")
                .text_size(px(12.0))
                .text_color(p.text_faint),
            );
          }
          let mut col = view().w_full().gap_2();
          for sess in sessions {
            let fid = sess.family_id.clone();
            let revoke_cb = on_revoke_session.clone();
            let last_seen = sess
              .last_used_at
              .get(..16)
              .unwrap_or(&sess.last_used_at)
              .replace('T', " ");
            col = col.child(
              view()
                .w_full()
                .py_1()
                .border_b_1()
                .border_color(p.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                  view()
                    .flex_1()
                    .gap(px(2.0))
                    .child(
                      text(if sess.is_current {
                        tf!("{}（当前设备）", "{} (this device)", device_label(&sess.device_label))
                      } else {
                        device_label(&sess.device_label)
                      })
                      .text_size(px(12.5))
                      .font_weight(FontWeight::MEDIUM)
                      .text_color(p.text_primary),
                    )
                    .child(
                      text(tf!("最近活跃：{last_seen}", "Last active: {last_seen}"))
                        .text_size(px(11.0))
                        .text_color(p.text_faint),
                    ),
                )
                .child(danger_outline_btn(
                  "settings-session-revoke",
                  "下线",
                  dm,
                  move || {
                    if let Some(cb) = &revoke_cb {
                      cb(
                        fid.clone(),
                        Rc::new(move |res| match res {
                          Ok(()) => {
                            account_msg.set(t!("已远程下线该设备").into());
                            account_msg_err.set(false);
                          }
                          Err(e) => {
                            account_msg.set(readable_error(e));
                            account_msg_err.set(true);
                          }
                        }),
                      );
                    }
                  },
                )),
            );
          }
          col
        })),
    )
}

// ── Tab 3: API 令牌 ──────────────────────────────────────────────────────────

fn mcp_http_endpoint_url(server_url: &str) -> String {
  let base = server_url.trim().trim_end_matches('/');
  if base.is_empty() {
    "https://your-mica-server/mcp".to_string()
  } else {
    format!("{base}/mcp")
  }
}

fn mcp_http_config_snippet(server_url: &str, secret: &str) -> String {
  let url = mcp_http_endpoint_url(server_url);
  serde_json::json!({
    "mcpServers": {
      "mica": {
        "type": "http",
        "url": url,
        "headers": {
          "Authorization": format!("Bearer {secret}")
        }
      }
    }
  })
  .to_string()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn tokens_tab(
  props: Rc<SettingsViewProps>,
  name_draft: Signal<String>,
  write_draft: Signal<bool>,
  expiry_days: Signal<Option<u32>>,
  scope_restricted: Signal<bool>,
  selected_workspaces: Signal<Vec<String>>,
  token_err: Signal<String>,
  created_secret: Signal<Option<String>>,
  confirm_revoke_id: Signal<Option<String>>,
) -> impl IntoElement {
  let dm = props.dark_mode;
  let tokens = props.tokens;
  let token_workspaces = props.token_workspaces;
  let server_url = props.server_url;
  let on_create = props.on_create_token.clone();
  let on_update = props.on_update_token.clone();
  let on_revoke = props.on_revoke_token.clone();
  let editing_token_id: Signal<Option<String>> = signal(None);
  let edit_name_draft: Signal<String> = signal(String::new());
  let edit_write_draft: Signal<bool> = signal(false);
  let edit_restricted_draft: Signal<bool> = signal(false);
  let edit_workspaces_draft: Signal<Vec<String>> = signal(Vec::new());

  view()
    .w_full()
    .gap_4()
    .child(
      text(move || {
        tf!(
          "用于 API、CLI、定时备份与远程 HTTP MCP（{}）的长期令牌。密钥只显示一次 —— 请当场复制。默认只读。", "Long-lived tokens for the API, CLI, scheduled backups and remote HTTP MCP ({}). The key is shown only once, so copy it right away. Read-only by default.",
          mcp_http_endpoint_url(&server_url.get())
        )
      })
      .text_size(px(12.5))
      .text_color(move || palette(dm.get()).text_muted),
    )
    .child(
      setting_card(dm)
        .gap_3()
        .child(labeled_box(
          "名称",
          dm,
          styled_input(dm)
            .test_id("settings-token-name-input")
            .placeholder(ui("例如 backup"))
            .w_full()
            .value(move || name_draft.get())
            .on_change(move |v: &str| name_draft.set(v.to_owned())),
        ))
        .child(
          view()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
              view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                  text("权限")
                    .text_size(px(12.5))
                    .text_color(move || palette(dm.get()).text_muted),
                )
                .child(
                  segment_group(dm)
                    .child(segment_btn(
                      "token-scope-read",
                      "只读",
                      move || !write_draft.get(),
                      dm,
                      move || write_draft.set(false),
                    ))
                    .child(segment_btn(
                      "token-scope-write",
                      "读写",
                      move || write_draft.get(),
                      dm,
                      move || write_draft.set(true),
                    )),
                ),
            )
            .child(
              view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                  text("有效期")
                    .text_size(px(12.5))
                    .text_color(move || palette(dm.get()).text_muted),
                )
                .child(
                  segment_group(dm)
                    .child(segment_btn(
                      "token-exp-never",
                      "永不",
                      move || expiry_days.get().is_none(),
                      dm,
                      move || expiry_days.set(None),
                    ))
                    .child(segment_btn(
                      "token-exp-30",
                      "30 天",
                      move || expiry_days.get() == Some(30),
                      dm,
                      move || expiry_days.set(Some(30)),
                    ))
                    .child(segment_btn(
                      "token-exp-90",
                      "90 天",
                      move || expiry_days.get() == Some(90),
                      dm,
                      move || expiry_days.set(Some(90)),
                    ))
                    .child(segment_btn(
                      "token-exp-365",
                      "365 天",
                      move || expiry_days.get() == Some(365),
                      dm,
                      move || expiry_days.set(Some(365)),
                    )),
                ),
            ),
        )
        .child(
          view()
            .w_full()
            .gap_2()
            .child(
              view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                  text("工作区范围")
                    .text_size(px(12.5))
                    .text_color(move || palette(dm.get()).text_muted),
                )
                .child(
                  segment_group(dm)
                    .child(segment_btn(
                      "token-ws-scope-all",
                      "全部工作区",
                      move || !scope_restricted.get(),
                      dm,
                      move || scope_restricted.set(false),
                    ))
                    .child(segment_btn(
                      "token-ws-scope-restricted",
                      "限定工作区",
                      move || scope_restricted.get(),
                      dm,
                      move || scope_restricted.set(true),
                    )),
                ),
            )
            .child(when(
              move || scope_restricted.get(),
              move || {
                dynamic(move || {
                  let workspaces = token_workspaces.get();
                  let chosen = selected_workspaces.get();
                  let p = palette(dm.get());
                  if workspaces.is_empty() {
                    return view().child(
                      text("当前无可选云端工作区")
                        .text_size(px(12.0))
                        .text_color(p.text_faint),
                    );
                  }
                  let mut row = view().w_full().flex_row().flex_wrap().gap_2();
                  for (ws_id, ws_name) in workspaces {
                    let is_sel = chosen.iter().any(|x| x == &ws_id);
                    let id_click = ws_id.clone();
                    row = row.child(
                      button()
                        .test_id(&format!("token-ws-chip-{ws_id}"))
                        .px_2p5()
                        .py_1()
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(if is_sel { p.accent } else { p.border_normal })
                        .bg(if is_sel { p.accent_soft } else { p.surface_base })
                        .on_press(move || {
                          let mut next = selected_workspaces.get_untracked();
                          if let Some(pos) = next.iter().position(|x| x == &id_click) {
                            next.remove(pos);
                          } else {
                            next.push(id_click.clone());
                          }
                          selected_workspaces.set(next);
                        })
                        .child(
                          text(if is_sel {
                            format!("✓ {ws_name}")
                          } else {
                            ws_name
                          })
                          .text_size(px(12.0))
                          .text_color(if is_sel { p.accent } else { p.text_primary }),
                        ),
                    );
                  }
                  row
                })
              },
            )),
        )
        .child(primary_btn(
          "settings-token-create-btn",
          "创建令牌",
          dm,
          move || {
            let name = name_draft.get_untracked().trim().to_string();
            if name.is_empty() {
              token_err.set(t!("名称不能为空").into());
              return;
            }
            let ws_ids = if scope_restricted.get_untracked() {
              let chosen = selected_workspaces.get_untracked();
              if chosen.is_empty() {
                token_err.set(t!("请至少选择一个允许访问的工作区").into());
                return;
              }
              Some(chosen)
            } else {
              None
            };
            token_err.set(String::new());
            let (w, exp) = (write_draft.get_untracked(), expiry_days.get_untracked());
            if let Some(cb) = &on_create {
              cb(
                name,
                w,
                exp,
                ws_ids,
                Rc::new(move |res| match res {
                  Ok(sec) => {
                    name_draft.set(String::new());
                    write_draft.set(false);
                    scope_restricted.set(false);
                    selected_workspaces.set(Vec::new());
                    created_secret.set(Some(sec));
                  }
                  Err(e) => token_err.set(readable_error(e)),
                }),
              );
            } else {
              token_err.set(t!("请先登录云端账号后创建 API 令牌").into());
            }
          },
        ))
        .child(when(
          move || !token_err.get().is_empty(),
          move || {
            text(move || token_err.get())
              .text_size(px(12.0))
              .text_color(move || palette(dm.get()).danger)
          },
        )),
    )
    .child(when(
      move || created_secret.get().is_some(),
      move || {
        view()
          .test_id("settings-token-secret-box")
          .w_full()
          .p_4()
          .rounded(px(8.0))
          .bg(move || palette(dm.get()).success_wash)
          .border_1()
          .border_color(move || palette(dm.get()).success)
          .gap_2()
          .child(
            text("令牌已创建 · 立即复制 —— 密钥不会再次显示。")
              .text_size(px(12.5))
              .font_weight(FontWeight::MEDIUM)
              .text_color(move || palette(dm.get()).success),
          )
          .child(
            view()
              .w_full()
              .px_3()
              .py_2()
              .rounded(px(6.0))
              .bg(move || palette(dm.get()).surface_base)
              .border_1()
              .border_color(move || palette(dm.get()).border_normal)
              .child(
                text(move || created_secret.get().unwrap_or_default())
                  .text_size(px(12.5))
                  .font_family("Consolas")
                  .text_color(move || palette(dm.get()).text_primary),
              ),
          )
          .child(
            view()
              .flex_row()
              .gap_2()
              .child(action_pill(
                "settings-token-copy",
                "复制密钥",
                dm,
                move || {
                  if let Some(sec) = created_secret.get_untracked() {
                    drop(set_clipboard_text(sec));
                  }
                },
              ))
              .child(action_pill(
                "settings-token-copy-mcp",
                "复制 HTTP MCP 配置",
                dm,
                move || {
                  if let Some(sec) = created_secret.get_untracked() {
                    let snippet = mcp_http_config_snippet(&server_url.get_untracked(), &sec);
                    drop(set_clipboard_text(snippet));
                  }
                },
              ))
              .child(action_pill(
                "settings-token-done",
                "完成",
                dm,
                move || created_secret.set(None),
              )),
          )
      },
    ))
    .child(dynamic(move || {
      let list = tokens.get();
      let p = palette(dm.get());
      let confirming = confirm_revoke_id.get();
      let editing = editing_token_id.get();
      if list.is_empty() {
        return setting_card(dm)
          .items_center()
          .py_6()
          .gap_1()
          .child(
            text("还没有令牌。")
              .text_size(px(13.5))
              .font_weight(FontWeight::MEDIUM)
              .text_color(p.text_primary),
          )
          .child(
            text("创建一个只读令牌，就能用 CLI 定时备份这个云端工作区的全部内容。")
              .text_size(px(12.0))
              .text_color(p.text_muted),
          );
      }
      let mut col = setting_card(dm).gap_2();
      for tok in list {
        let tid = tok.id.clone();
        let is_conf = confirming.as_deref() == Some(tid.as_str());
        let is_edit = editing.as_deref() == Some(tid.as_str());
        let (tid_ask, tid_do, rcb) = (tid.clone(), tid.clone(), on_revoke.clone());
        let (tid_edit_open, tid_edit_save, ucb) = (tid.clone(), tid.clone(), on_update.clone());
        let tok_name_init = tok.name.clone();
        let tok_write_init = tok.can_write;
        let tok_ws_init = tok.workspace_ids.clone();
        col = col.child(
          view()
            .w_full()
            .py_2()
            .border_b_1()
            .border_color(p.border_subtle)
            .gap_2()
            .child(
              view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                  view()
                    .flex_1()
                    .gap_1()
                    .child(
                      view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                          text(if tok.name.is_empty() {
                            t!("(未命名)").into()
                          } else {
                            tok.name.clone()
                          })
                          .text_size(px(13.0))
                          .font_weight(FontWeight::MEDIUM)
                          .text_color(if tok.expired {
                            p.text_faint
                          } else {
                            p.text_primary
                          }),
                        )
                        .child(
                          view()
                            .px_2()
                            .py_1()
                            .rounded(px(6.0))
                            .bg(if tok.can_write {
                              p.warning_wash
                            } else {
                              p.surface_hover
                            })
                            .child(
                              text(if tok.can_write { "读写" } else { "只读" })
                                .text_size(px(11.0))
                                .text_color(if tok.can_write {
                                  p.warning
                                } else {
                                  p.text_muted
                                }),
                            ),
                        )
                        .child(
                          view()
                            .px_2()
                            .py_1()
                            .rounded(px(6.0))
                            .bg(p.surface_hover)
                            .child(
                              text(tok.workspace_scope_label.clone())
                                .text_size(px(11.0))
                                .text_color(p.text_muted),
                            ),
                        ),
                    )
                    .child(
                      text(tf!(
                        "最近使用 {}  ·  过期 {}", "Last used {}  ·  Expires {}",
                        tok.last_used_label, tok.expires_label
                      ))
                      .text_size(px(11.5))
                      .text_color(p.text_faint),
                    ),
                )
                .child(
                  view()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(action_pill(
                      "settings-token-edit",
                      "编辑",
                      dm,
                      move || {
                        edit_name_draft.set(tok_name_init.clone());
                        edit_write_draft.set(tok_write_init);
                        if let Some(ids) = tok_ws_init.clone() {
                          edit_restricted_draft.set(true);
                          edit_workspaces_draft.set(ids);
                        } else {
                          edit_restricted_draft.set(false);
                          edit_workspaces_draft.set(Vec::new());
                        }
                        confirm_revoke_id.set(None);
                        editing_token_id.set(Some(tid_edit_open.clone()));
                      },
                    ))
                    .child(danger_outline_btn(
                      "settings-token-revoke",
                      "吊销",
                      dm,
                      move || {
                        editing_token_id.set(None);
                        confirm_revoke_id.set(Some(tid_ask.clone()));
                      },
                    )),
                ),
            )
            .child(when(
              move || is_edit,
              move || {
                let (ucb2, tid_save) = (ucb.clone(), tid_edit_save.clone());
                view()
                  .w_full()
                  .p_3()
                  .rounded(px(8.0))
                  .bg(move || palette(dm.get()).surface_sunken)
                  .border_1()
                  .border_color(move || palette(dm.get()).border_subtle)
                  .gap_2()
                  .child(
                    text("原地修改令牌（密钥不变，下次请求生效）")
                      .text_size(px(11.5))
                      .text_color(move || palette(dm.get()).text_muted),
                  )
                  .child(
                    styled_input(dm)
                      .test_id("settings-token-edit-name")
                      .w_full()
                      .value(move || edit_name_draft.get())
                      .on_change(move |v: &str| edit_name_draft.set(v.to_owned())),
                  )
                  .child(
                    view()
                      .flex_row()
                      .flex_wrap()
                      .items_center()
                      .gap_3()
                      .child(
                        segment_group(dm)
                          .child(segment_btn(
                            "token-edit-read",
                            "只读",
                            move || !edit_write_draft.get(),
                            dm,
                            move || edit_write_draft.set(false),
                          ))
                          .child(segment_btn(
                            "token-edit-write",
                            "读写",
                            move || edit_write_draft.get(),
                            dm,
                            move || edit_write_draft.set(true),
                          )),
                      )
                      .child(
                        segment_group(dm)
                          .child(segment_btn(
                            "token-edit-ws-all",
                            "全部工作区",
                            move || !edit_restricted_draft.get(),
                            dm,
                            move || edit_restricted_draft.set(false),
                          ))
                          .child(segment_btn(
                            "token-edit-ws-some",
                            "限定工作区",
                            move || edit_restricted_draft.get(),
                            dm,
                            move || edit_restricted_draft.set(true),
                          )),
                      ),
                  )
                  .child(when(
                    move || edit_restricted_draft.get(),
                    move || {
                      dynamic(move || {
                        let workspaces = token_workspaces.get();
                        let chosen = edit_workspaces_draft.get();
                        let p = palette(dm.get());
                        let mut row = view().w_full().flex_row().flex_wrap().gap_1();
                        for (ws_id, ws_name) in workspaces {
                          let is_sel = chosen.iter().any(|x| x == &ws_id);
                          let id_click = ws_id.clone();
                          row = row.child(
                            button()
                              .px_2()
                              .py_1()
                              .rounded(px(6.0))
                              .border_1()
                              .border_color(if is_sel { p.accent } else { p.border_normal })
                              .bg(if is_sel { p.accent_soft } else { p.surface_base })
                              .on_press(move || {
                                let mut next = edit_workspaces_draft.get_untracked();
                                if let Some(pos) = next.iter().position(|x| x == &id_click) {
                                  next.remove(pos);
                                } else {
                                  next.push(id_click.clone());
                                }
                                edit_workspaces_draft.set(next);
                              })
                              .child(
                                text(if is_sel { format!("✓ {ws_name}") } else { ws_name })
                                  .text_size(px(11.5))
                                  .text_color(if is_sel { p.accent } else { p.text_primary }),
                              ),
                          );
                        }
                        row
                      })
                    },
                  ))
                  .child(
                    view()
                      .flex_row()
                      .gap_2()
                      .child(primary_btn(
                        "settings-token-edit-save",
                        "保存修改",
                        dm,
                        move || {
                          let next_name = edit_name_draft.get_untracked().trim().to_string();
                          if next_name.is_empty() {
                            token_err.set(t!("名称不能为空").into());
                            return;
                          }
                          let ws_ids = if edit_restricted_draft.get_untracked() {
                            let chosen = edit_workspaces_draft.get_untracked();
                            if chosen.is_empty() {
                              token_err.set(t!("请至少选择一个允许访问的工作区").into());
                              return;
                            }
                            Some(chosen)
                          } else {
                            None
                          };
                          token_err.set(String::new());
                          if let Some(cb) = &ucb2 {
                            cb(
                              tid_save.clone(),
                              next_name,
                              edit_write_draft.get_untracked(),
                              ws_ids,
                              Rc::new(move |res| match res {
                                Ok(()) => editing_token_id.set(None),
                                Err(e) => token_err.set(readable_error(e)),
                              }),
                            );
                          }
                        },
                      ))
                      .child(action_pill(
                        "settings-token-edit-cancel",
                        "取消",
                        dm,
                        move || editing_token_id.set(None),
                      )),
                  )
              },
            ))
            .child(when(
              move || is_conf,
              move || {
                let (rcb2, tdo2) = (rcb.clone(), tid_do.clone());
                inline_danger_confirm(
                  t!("使用这个令牌的脚本会立刻开始失败（401），不可撤销。"),
                  "确认吊销",
                  dm,
                  move || confirm_revoke_id.set(None),
                  move || {
                    if let Some(cb) = &rcb2 {
                      cb(
                        tdo2.clone(),
                        Rc::new(move |res| {
                          if let Err(e) = res {
                            token_err.set(readable_error(e));
                          }
                        }),
                      );
                    } else {
                      let mut next = tokens.get_untracked();
                      next.retain(|x| x.id != tdo2);
                      tokens.set(next);
                    }
                    confirm_revoke_id.set(None);
                  },
                )
              },
            )),
        );
      }
      col
    }))
}
/// The server names a device `system · app`, with Chinese words for unknown ones.
fn device_label(stored: &str) -> String {
  let parts: Vec<String> = stored.split(" · ").map(crate::i18n::stored_label).collect();
  parts.join(" · ")
}
