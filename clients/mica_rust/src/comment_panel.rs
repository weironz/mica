//! 「添加评论」 composer modal (the thread list itself is the right sidebar's
//! 评论 tab; loading and mutations live in `comments.rs`).

use crate::i18n::{text, ui};
use std::rc::Rc;

use nsh_base::{button, input};
use nsh_core::{
  geometry::{px, relative},
  prelude::*,
};

use crate::{mica_icons, mica_theme::palette};

/// Centered modal composer for adding a new comment on selected text.
///
/// Renders nothing when `!open.get()`.
pub fn add_comment_modal(
  open: Signal<bool>,
  quote: Signal<String>,
  dark_mode: Signal<bool>,
  on_submit: Rc<dyn Fn(String)>,
  on_close: Rc<dyn Fn()>,
) -> impl IntoElement {
  let body_draft = signal(String::new());

  when(
    move || open.get(),
    move || {
      let close_bg = on_close.clone();
      let close_x = on_close.clone();
      let close_cancel = on_close.clone();
      let close_key = on_close.clone();
      let close_submit = on_close.clone();
      let submit_btn = on_submit.clone();

      view()
        .test_id("add-comment-modal-backdrop")
        .absolute()
        .inset_0()
        .z_index(55)
        .items_center()
        .justify_center()
        .bg(move || palette(dark_mode.get()).backdrop)
        .child(
          button()
            .test_id("add-comment-backdrop-dismiss")
            .accessibility_label(ui("关闭添加评论弹窗"))
            .absolute()
            .inset_0()
            .on_press(move || {
              body_draft.set(String::new());
              close_bg();
            }),
        )
        .child(
          view()
            .test_id("add-comment-modal")
            .w(px(420.0))
            .max_w(relative(0.92))
            .rounded(px(12.0))
            .border_1()
            .border_color(move || palette(dark_mode.get()).border_normal)
            .bg(move || palette(dark_mode.get()).surface_overlay)
            .overflow_hidden()
            .z_index(56)
            .child(
              // Header
              view()
                .px_5()
                .py_3()
                .flex_row()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(move || palette(dark_mode.get()).border_subtle)
                .child(
                  text("添加评论")
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || palette(dark_mode.get()).text_primary),
                )
                .child(
                  button()
                    .test_id("add-comment-close-btn")
                    .accessibility_label(ui("关闭"))
                    .w(px(26.0))
                    .h(px(26.0))
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                    .on_press(move || {
                      body_draft.set(String::new());
                      close_x();
                    })
                    .child(dynamic(move || {
                      mica_icons::close_sm(palette(dark_mode.get()).text_faint_hex)
                    })),
                ),
            )
            .child(
              // Body: quote preview + multiline input
              view()
                .px_5()
                .py_4()
                .gap_3()
                .child(when(
                  move || !quote.get().trim().is_empty(),
                  move || {
                    view()
                      .test_id("add-comment-quote-preview")
                      .w_full()
                      .px_3()
                      .py_2()
                      .rounded(px(6.0))
                      .bg(move || palette(dark_mode.get()).comment_highlight)
                      .child(
                        text(move || quote.get())
                          .text_size(px(12.0))
                          .text_color(move || palette(dark_mode.get()).text_muted)
                          .number_of_lines(3),
                      )
                  },
                ))
                .child(
                  input()
                    .test_id("add-comment-body-input")
                    .auto_focus(true)
                    .multiline(true)
                    .placeholder(ui("写下评论… 输入 @ 可提及成员"))
                    .w_full()
                    .h(px(96.0))
                    .px_3()
                    .py_2()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(move || palette(dark_mode.get()).border_normal)
                    .bg(move || palette(dark_mode.get()).surface_base)
                    .text_size(px(13.0))
                    .text_color(move || palette(dark_mode.get()).text_primary)
                    .value(move || body_draft.get())
                    .on_change(move |v: &str| body_draft.set(v.to_owned()))
                    .on_key_press(move |k: &str| {
                      if k == "Escape" {
                        body_draft.set(String::new());
                        close_key();
                      }
                    }),
                )
                .child(crate::notifications_panel::mention_picker_view(
                  body_draft, dark_mode,
                )),
            )
            .child(
              // Footer actions
              view()
                .px_5()
                .py_3()
                .flex_row()
                .justify_end()
                .gap_2()
                .border_t_1()
                .border_color(move || palette(dark_mode.get()).border_subtle)
                .child(
                  button()
                    .test_id("add-comment-cancel-btn")
                    .px_3()
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                    .on_press(move || {
                      body_draft.set(String::new());
                      close_cancel();
                    })
                    .child(
                      text("取消")
                        .text_size(px(13.0))
                        .text_color(move || palette(dark_mode.get()).text_muted),
                    ),
                )
                .child(
                  button()
                    .test_id("add-comment-submit-btn")
                    .px_4()
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .bg(move || palette(dark_mode.get()).accent)
                    .hover(move |s| s.bg(palette(dark_mode.get_untracked()).accent_hover))
                    .on_press(move || {
                      let trimmed = body_draft.get_untracked().trim().to_string();
                      if trimmed.is_empty() {
                        return;
                      }
                      body_draft.set(String::new());
                      submit_btn(trimmed);
                      close_submit();
                    })
                    .child(
                      text("评论")
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || palette(dark_mode.get()).on_primary),
                    ),
                ),
            ),
        )
    },
  )
}
