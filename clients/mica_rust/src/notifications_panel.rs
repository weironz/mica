//! Multi-user collaboration notifications (`@mentions`, unread badge) &
//! workspace activity feed UI, plus `@member` mention autocomplete helpers
//! shared with the comment composer in `right_sidebar.rs`.

use std::{cell::Cell, rc::Rc};

use mica_client::net::{NotificationItem, WorkspaceActivityItem};
use nsh_base::button;
use nsh_core::{
  geometry::{px, relative},
  prelude::*,
};
use uuid::Uuid;

use crate::{
  cloud_sync::{self, CloudSessionHandles, with_auto_refresh},
  mica_theme::palette,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MentionMember {
  pub user_id: String,
  pub display_name: String,
  pub email: String,
}

impl MentionMember {
  pub fn handle_name(&self) -> &str {
    let dn = self.display_name.trim();
    if !dn.is_empty() {
      dn
    } else {
      self.email.split('@').next().unwrap_or(&self.email)
    }
  }
}

/// Detect an active trailing `@query` token at the end of a comment draft.
/// Returns `Some(query)` when the user is currently typing a mention.
pub fn active_mention_query(draft: &str) -> Option<&str> {
  let at_pos = draft.rfind('@')?;
  if at_pos > 0 {
    let prev = draft[..at_pos].chars().next_back()?;
    if prev.is_ascii_alphanumeric() || prev == '_' {
      return None;
    }
  }
  let after = &draft[at_pos + 1..];
  if after.contains(char::is_whitespace) || after.chars().count() > 24 {
    return None;
  }
  Some(after)
}

/// Replace the active trailing `@query` in `draft` with `@display_name `.
pub fn apply_mention_completion(draft: &str, display_name: &str) -> String {
  if let Some(at_pos) = draft.rfind('@') {
    let prefix = &draft[..at_pos];
    format!("{prefix}@{display_name} ")
  } else {
    format!("{draft}@{display_name} ")
  }
}

/// Filter workspace members matching the active `@query` (case-insensitive).
pub fn filter_mention_members(members: &[MentionMember], query: &str) -> Vec<MentionMember> {
  let q = query.trim().to_lowercase();
  members
    .iter()
    .filter(|m| {
      q.is_empty()
        || m.display_name.to_lowercase().contains(&q)
        || m.email.to_lowercase().contains(&q)
    })
    .take(6)
    .cloned()
    .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationsTab {
  Inbox,
  Activity,
}

#[derive(Clone)]
pub struct NotificationsController {
  cs: CloudSessionHandles,
  pub open: Signal<bool>,
  pub tab: Signal<NotificationsTab>,
  pub unread_count: Signal<i64>,
  pub notifications: Signal<Vec<NotificationItem>>,
  pub activities: Signal<Vec<WorkspaceActivityItem>>,
  pub loading: Signal<bool>,
  pub members: Signal<Vec<MentionMember>>,
  fetch_gen: Rc<Cell<u64>>,
}

impl NotificationsController {
  pub(crate) fn new(cs: CloudSessionHandles) -> Self {
    let ctl = Self {
      cs,
      open: signal(false),
      tab: signal(NotificationsTab::Inbox),
      unread_count: signal(0),
      notifications: signal(Vec::new()),
      activities: signal(Vec::new()),
      loading: signal(false),
      members: signal(Vec::new()),
      fetch_gen: Rc::new(Cell::new(0)),
    };
    let watch = ctl.clone();
    effect(move || {
      let _ = watch.cs.active_origin.get();
      let _ = watch.cs.active_workspace_id.get();
      let _ = watch.cs.is_cloud_signed_in.get();
      let _ = watch.cs.active_auth_epoch.get();
      watch.refresh();
    });
    ctl
  }

  pub fn refresh(&self) {
    let gen_n = self.fetch_gen.get().wrapping_add(1);
    self.fetch_gen.set(gen_n);
    let orig = self.cs.active_origin.get_untracked();
    let ws = self.cs.active_workspace_id.get_untracked();
    let signed = self.cs.is_cloud_signed_in.get_untracked();
    let auth_epoch = self.cs.active_auth_epoch.get_untracked();

    if !cloud_sync::is_cloud_origin(&orig) || !signed || ws.is_nil() {
      self.unread_count.set(0);
      self.notifications.set(Vec::new());
      self.members.set(Vec::new());
      // Populate local workspace recent-page activity cleanly from live tree rows.
      let local_items: Vec<WorkspaceActivityItem> = self
        .cs
        .tree
        .borrow()
        .all_live_rows()
        .into_iter()
        .filter(|r| !r.is_folder)
        .take(12)
        .map(|r| WorkspaceActivityItem {
          id: r.view_id,
          action: "local_page".into(),
          actor_id: Uuid::nil(),
          actor_name: "本机".into(),
          target_type: "page".into(),
          target_id: Some(r.object_id),
          target_title: if r.name.trim().is_empty() {
            "未命名".into()
          } else {
            r.name
          },
          detail: "本地离线知识库页面".into(),
          created_at: String::new(),
        })
        .collect();
      self.activities.set(local_items);
      self.loading.set(false);
      return;
    }

    self.loading.set(true);
    let me = self.clone();
    let mut conn = self.cs.cloud_connector.borrow().clone();
    self.cs.spawn_on_app(async move {
      let res = with_auto_refresh(&mut conn, move |c| async move {
        let notif = c.list_notifications(ws).await?;
        let acts = c.list_workspace_activity(ws).await.unwrap_or_default();
        let members = c.list_members(ws).await.unwrap_or_default();
        Ok((notif, acts, members))
      })
      .await;
      if me.fetch_gen.get() != gen_n
        || me.cs.active_origin.get_untracked() != orig
        || me.cs.active_workspace_id.get_untracked() != ws
        || me.cs.active_auth_epoch.get_untracked() != auth_epoch
      {
        return;
      }
      me.loading.set(false);
      if let Ok(((feed, acts, raw_members), _)) = res {
        me.unread_count.set(feed.unread_count);
        me.notifications.set(feed.notifications);
        me.activities.set(acts);
        me.members.set(
          raw_members
            .into_iter()
            .map(|m| MentionMember {
              user_id: m.user_id,
              display_name: m.display_name,
              email: m.email,
            })
            .collect(),
        );
      }
    });
  }

  pub fn mark_read(&self, notification_id: Option<Uuid>) {
    let orig = self.cs.active_origin.get_untracked();
    let ws = self.cs.active_workspace_id.get_untracked();
    if !cloud_sync::is_cloud_origin(&orig)
      || !self.cs.is_cloud_signed_in.get_untracked()
      || ws.is_nil()
    {
      return;
    }
    let auth_epoch = self.cs.active_auth_epoch.get_untracked();
    // Optimistically update local unread state right away.
    self.notifications.update(|list| {
      let now = chrono::Utc::now().to_rfc3339();
      for n in list.iter_mut() {
        if notification_id.is_none() || Some(n.id) == notification_id {
          n.read_at = Some(now.clone());
        }
      }
    });
    let remaining = self
      .notifications
      .get_untracked()
      .iter()
      .filter(|n| n.read_at.is_none())
      .count() as i64;
    self.unread_count.set(remaining);

    let me = self.clone();
    let mut conn = self.cs.cloud_connector.borrow().clone();
    self.cs.spawn_on_app(async move {
      let res = with_auto_refresh(&mut conn, move |c| async move {
        c.mark_notifications_read(ws, notification_id).await
      })
      .await;
      if me.cs.active_origin.get_untracked() != orig
        || me.cs.active_workspace_id.get_untracked() != ws
        || me.cs.active_auth_epoch.get_untracked() != auth_epoch
      {
        return;
      }
      if let Ok((unread, _)) = res {
        me.unread_count.set(unread);
      }
    });
  }
}

fn action_badge_label(action: &str) -> (&'static str, &'static str) {
  match action {
    "create_page" => ("📄", "新建了页面"),
    "create_folder" => ("📁", "新建了文件夹"),
    "comment" => ("💬", "发表了评论"),
    "share" => ("🔗", "开启了公开分享"),
    "rename" => ("✏️", "重命名了"),
    "trash" => ("🗑", "移入了回收站"),
    "local_page" => ("📝", "本地文档"),
    _ => ("✨", "更新了内容"),
  }
}

/// Compact notification bell button with red unread count badge for the sidebar/header.
#[allow(dead_code)]
pub fn notifications_bell_button(
  ctl: NotificationsController,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  let ctl_click = ctl.clone();
  crate::tooltip::with_tooltip(
    button()
      .test_id("notifications-bell-btn")
      .accessibility_label("协作通知与工作区动态")
      .relative()
      .w(px(26.0))
      .h(px(26.0))
      .items_center()
      .justify_center()
      .rounded(px(6.0))
      .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
      .on_press(move || {
        let next = !ctl_click.open.get_untracked();
        ctl_click.open.set(next);
        if next {
          ctl_click.refresh();
        }
      })
      .child(text("🔔").text_size(px(13.0)))
      .child(dynamic(move || {
        let count = ctl.unread_count.get();
        if count <= 0 {
          return view().into_element();
        }
        let p = palette(dark_mode.get());
        let label = if count > 99 {
          "99+".to_string()
        } else {
          count.to_string()
        };
        view()
          .test_id("notifications-unread-badge")
          .absolute()
          .top(px(-2.0))
          .right(px(-2.0))
          .px(px(4.0))
          .h(px(14.0))
          .min_w(px(14.0))
          .rounded(px(999.0))
          .bg(p.danger)
          .items_center()
          .justify_center()
          .child(
            text(label)
              .text_size(px(9.0))
              .font_weight(FontWeight::BOLD)
              .text_color(p.on_primary),
          )
          .into_element()
      })),
    "协作通知与工作区动态",
  )
}

/// Centered/floating `480×540` Collaboration Notifications & Workspace Activity panel.
pub fn notifications_panel_modal(
  ctl: NotificationsController,
  dark_mode: Signal<bool>,
  on_open_doc: Rc<dyn Fn(Uuid, String)>,
) -> impl IntoElement {
  when(
    move || ctl.open.get(),
    move || {
      let p = palette(dark_mode.get());
      let ctl_bg = ctl.clone();
      let ctl_close = ctl.clone();
      let ctl_tabs = ctl.clone();
      let ctl_read_all = ctl.clone();
      let ctl_body = ctl.clone();
      let open_doc = on_open_doc.clone();

      view()
        .test_id("notifications-panel-modal")
        .absolute()
        .inset_0()
        .z_index(80)
        .bg(p.backdrop)
        .items_center()
        .justify_center()
        .p(px(16.0))
        .child(
          button()
            .test_id("notifications-panel-backdrop")
            .absolute()
            .inset_0()
            .on_press(move || ctl_bg.open.set(false)),
        )
        .child(
          view()
            .w(px(480.0))
            .max_w(relative(0.94))
            .h(px(540.0))
            .max_h(relative(0.88))
            .rounded(px(12.0))
            .border_1()
            .border_color(p.border_normal)
            .bg(p.surface_overlay)
            .overflow_hidden()
            .flex_col()
            .child(
              // Header + Tabs
              view()
                .w_full()
                .px(px(16.0))
                .py(px(12.0))
                .border_b_1()
                .border_color(p.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(dynamic(move || {
                  let p_in = palette(dark_mode.get());
                  let active_tab = ctl_tabs.tab.get();
                  let unread = ctl_tabs.unread_count.get();
                  let c1 = ctl_tabs.clone();
                  let c2 = ctl_tabs.clone();
                  view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                      button()
                        .test_id("notif-tab-inbox")
                        .px(px(10.0))
                        .h(px(28.0))
                        .rounded(px(6.0))
                        .bg(if active_tab == NotificationsTab::Inbox {
                          p_in.accent_soft
                        } else {
                          p_in.surface_sunken
                        })
                        .items_center()
                        .justify_center()
                        .on_press(move || c1.tab.set(NotificationsTab::Inbox))
                        .child(
                          text(if unread > 0 {
                            format!("🔔 通知提醒 ({unread})")
                          } else {
                            "🔔 通知提醒".to_string()
                          })
                          .text_size(px(12.0))
                          .font_weight(FontWeight::MEDIUM)
                          .text_color(if active_tab == NotificationsTab::Inbox {
                            p_in.accent
                          } else {
                            p_in.text_muted
                          }),
                        ),
                    )
                    .child(
                      button()
                        .test_id("notif-tab-activity")
                        .px(px(10.0))
                        .h(px(28.0))
                        .rounded(px(6.0))
                        .bg(if active_tab == NotificationsTab::Activity {
                          p_in.accent_soft
                        } else {
                          p_in.surface_sunken
                        })
                        .items_center()
                        .justify_center()
                        .on_press(move || c2.tab.set(NotificationsTab::Activity))
                        .child(
                          text("⚡ 工作区动态")
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if active_tab == NotificationsTab::Activity {
                              p_in.accent
                            } else {
                              p_in.text_muted
                            }),
                        ),
                    )
                }))
                .child(
                  view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                      button()
                        .test_id("notif-mark-all-read-btn")
                        .px(px(8.0))
                        .h(px(26.0))
                        .rounded(px(6.0))
                        .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                        .items_center()
                        .justify_center()
                        .on_press(move || ctl_read_all.mark_read(None))
                        .child(
                          text("全部已读")
                            .text_size(px(11.5))
                            .text_color(p.accent),
                        ),
                    )
                    .child(
                      button()
                        .test_id("notif-close-btn")
                        .w(px(26.0))
                        .h(px(26.0))
                        .rounded(px(6.0))
                        .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                        .items_center()
                        .justify_center()
                        .on_press(move || ctl_close.open.set(false))
                        .child(text("✕").text_size(px(12.0)).text_color(p.text_muted)),
                    ),
                ),
            )
            .child(
              scroll()
                .flex_1()
                .min_h(px(0.0))
                .p(px(12.0))
                .child(dynamic(move || {
                  let p_in = palette(dark_mode.get());
                  let active_tab = ctl_body.tab.get();
                  let loading = ctl_body.loading.get();
                  let mut col = view().w_full().gap(px(8.0));
                  if loading {
                    return col
                      .child(
                        text("正在同步协作通知与动态…")
                          .text_size(px(12.0))
                          .text_color(p_in.text_muted),
                      )
                      .into_element();
                  }

                  match active_tab {
                    NotificationsTab::Inbox => {
                      let items = ctl_body.notifications.get();
                      if items.is_empty() {
                        col = col.child(
                          view()
                            .w_full()
                            .py(px(48.0))
                            .items_center()
                            .justify_center()
                            .gap(px(4.0))
                            .child(
                              text("暂无未读提醒")
                                .text_size(px(13.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p_in.text_primary),
                            )
                            .child(
                              text("在文档评论中键入 @成员 提及协作者或回复评论时，提醒会实时出现在这里。")
                                .text_size(px(11.5))
                                .text_color(p_in.text_muted),
                            ),
                        );
                      } else {
                        for (i, n) in items.into_iter().enumerate() {
                          let is_unread = n.read_at.is_none();
                          let nid = n.id;
                          let doc_opt = n.doc_id;
                          let title_open = n.title.clone();
                          let ctl_item = ctl_body.clone();
                          let open_cb = open_doc.clone();
                          col = col.child(
                            button()
                              .test_id(&format!("notif-item-{i}"))
                              .w_full()
                              .p(px(10.0))
                              .rounded(px(8.0))
                              .border_1()
                              .border_color(if is_unread {
                                p_in.accent
                              } else {
                                p_in.border_subtle
                              })
                              .bg(if is_unread {
                                p_in.accent_soft
                              } else {
                                p_in.surface_sunken
                              })
                              .hover(move |s| {
                                s.bg(palette(dark_mode.get_untracked()).surface_hover)
                              })
                              .on_press(move || {
                                ctl_item.mark_read(Some(nid));
                                if let Some(did) = doc_opt {
                                  ctl_item.open.set(false);
                                  open_cb(did, title_open.clone());
                                }
                              })
                              .child(
                                view()
                                  .w_full()
                                  .gap(px(4.0))
                                  .child(
                                    view()
                                      .w_full()
                                      .flex_row()
                                      .items_center()
                                      .justify_between()
                                      .child(
                                        text(format!("{} · {}", n.actor_name, n.title))
                                          .text_size(px(12.5))
                                          .font_weight(FontWeight::MEDIUM)
                                          .text_color(p_in.text_primary),
                                      )
                                      .child(when(
                                        move || is_unread,
                                        move || {
                                          view()
                                            .w(px(7.0))
                                            .h(px(7.0))
                                            .rounded(px(999.0))
                                            .bg(p_in.danger)
                                        },
                                      )),
                                  )
                                  .child(when(
                                    {
                                      let has_body = !n.body.trim().is_empty();
                                      move || has_body
                                    },
                                    {
                                      let b = n.body.clone();
                                      move || {
                                        text(b.clone())
                                          .text_size(px(11.5))
                                          .text_color(p_in.text_muted)
                                      }
                                    },
                                  )),
                              ),
                          );
                        }
                      }
                    }
                    NotificationsTab::Activity => {
                      let acts = ctl_body.activities.get();
                      if acts.is_empty() {
                        col = col.child(
                          view()
                            .w_full()
                            .py(px(48.0))
                            .items_center()
                            .justify_center()
                            .child(
                              text("暂无工作区动态记录")
                                .text_size(px(13.0))
                                .text_color(p_in.text_muted),
                            ),
                        );
                      } else {
                        for (i, a) in acts.into_iter().enumerate() {
                          let (icon, verb) = action_badge_label(&a.action);
                          let can_jump = a.target_type == "page" && a.target_id.is_some();
                          let target_doc = a.target_id;
                          let target_title = a.target_title.clone();
                          let ctl_a = ctl_body.clone();
                          let open_cb = open_doc.clone();
                          let headline = if a.target_title.trim().is_empty() {
                            format!("{icon} {} {verb}", a.actor_name)
                          } else {
                            format!("{icon} {} {verb}「{}」", a.actor_name, a.target_title)
                          };
                          col = col.child(
                            button()
                              .test_id(&format!("activity-item-{i}"))
                              .w_full()
                              .p(px(10.0))
                              .rounded(px(8.0))
                              .border_1()
                              .border_color(p_in.border_subtle)
                              .bg(p_in.surface_sunken)
                              .hover(move |s| {
                                s.bg(palette(dark_mode.get_untracked()).surface_hover)
                              })
                              .on_press(move || {
                                if can_jump && let Some(did) = target_doc {
                                  ctl_a.open.set(false);
                                  open_cb(did, target_title.clone());
                                }
                              })
                              .child(
                                view()
                                  .w_full()
                                  .gap(px(3.0))
                                  .child(
                                    text(headline)
                                      .text_size(px(12.5))
                                      .font_weight(FontWeight::MEDIUM)
                                      .text_color(p_in.text_primary),
                                  )
                                  .child(when(
                                    {
                                      let has_d = !a.detail.trim().is_empty();
                                      move || has_d
                                    },
                                    {
                                      let d = a.detail.clone();
                                      move || {
                                        text(d.clone())
                                          .text_size(px(11.5))
                                          .text_color(p_in.text_muted)
                                      }
                                    },
                                  )),
                              ),
                          );
                        }
                      }
                    }
                  }
                  col.into_element()
                })),
            ),
        )
    },
  )
}

/// Inline `@成员` autocomplete picker shared by new-comment modal and reply composer.
pub fn mention_picker_view(draft: Signal<String>, dark_mode: Signal<bool>) -> impl IntoElement {
  let ctl = use_context::<NotificationsController>();
  dynamic(move || {
    let Some(ctl) = ctl.clone() else {
      return view().into_element();
    };
    let text_now = draft.get();
    let Some(query) = active_mention_query(&text_now) else {
      return view().into_element();
    };
    let members = ctl.members.get();
    let hits = filter_mention_members(&members, query);
    if hits.is_empty() {
      return view().into_element();
    }
    let p = palette(dark_mode.get());
    let mut box_el = view()
      .test_id("comment-mention-picker")
      .w_full()
      .p(px(4.0))
      .rounded(px(8.0))
      .border_1()
      .border_color(p.border_normal)
      .bg(p.surface_overlay)
      .gap(px(2.0));
    for (idx, m) in hits.into_iter().enumerate() {
      let handle = m.handle_name().to_string();
      let email = m.email.clone();
      box_el = box_el.child(
        button()
          .test_id(&format!("comment-mention-opt-{idx}"))
          .w_full()
          .px(px(8.0))
          .py(px(5.0))
          .rounded(px(6.0))
          .flex_row()
          .items_center()
          .justify_between()
          .gap_2()
          .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
          .on_press({
            let handle = handle.clone();
            move || {
              let next = apply_mention_completion(&draft.get_untracked(), &handle);
              draft.set(next);
            }
          })
          .child(
            text(format!("@{handle}"))
              .text_size(px(12.0))
              .font_weight(FontWeight::MEDIUM)
              .text_color(p.text_primary),
          )
          .child(
            text(email)
              .text_size(px(11.0))
              .text_color(p.text_faint)
              .truncate(),
          ),
      );
    }
    box_el.into_element()
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn mention_query_and_completion_handle_cjk_and_email_boundaries() {
    assert_eq!(active_mention_query("请 @张"), Some("张"));
    assert_eq!(active_mention_query("@ali"), Some("ali"));
    assert_eq!(active_mention_query("mail@example.com"), None);
    assert_eq!(active_mention_query("已完成 @Alice 看一下"), None);
    assert_eq!(apply_mention_completion("请 @张", "张伟"), "请 @张伟 ");

    let members = vec![
      MentionMember {
        user_id: "1".into(),
        display_name: "张伟".into(),
        email: "zhangwei@mica.dev".into(),
      },
      MentionMember {
        user_id: "2".into(),
        display_name: "Alice".into(),
        email: "alice@mica.dev".into(),
      },
    ];
    let hit = filter_mention_members(&members, "张");
    assert_eq!(hit.len(), 1);
    assert_eq!(hit[0].display_name, "张伟");
  }
}
