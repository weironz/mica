//! Multi-Window Document Popout (`在新窗口中打开`):
//! - On native desktop (Windows / macOS / Linux), renders each popped-out
//!   document as an independent OS window via NSH 0.9.0 `desktop::window()`,
//!   sharing the same engine, `VaultStore`, `E2eeKeyManager`, and live Signals
//!   with zero SQLite lock or single-instance conflicts.
//! - Each popout window embeds the full WYSIWYG rich block editor
//!   (`secondary_editor::secondary_rich_editor_view`) with real-time
//!   bidirectional sync to the main window & Split View.
//! - On Web (`wasm32`), opens the document in a new browser tab (`#doc=<uuid>`)
//!   without mounting desktop windows inline.

use crate::i18n::{t, text};
use std::rc::Rc;

use nsh_base::button;
use nsh_core::{
  element::desktop,
  geometry::{px, size},
  prelude::*,
};
use uuid::Uuid;

use crate::{
  image_blocks::ImageContext,
  mica_theme::palette,
  secondary_editor::{SecondaryEditorProps, secondary_rich_editor_view},
};

/// State for a single popped-out document window.
#[derive(Clone, PartialEq)]
pub struct PopoutDocWindow {
  pub doc_id: Uuid,
  pub title: Signal<String>,
  pub markdown: Signal<String>,
}

/// Manages the set of open secondary OS document windows.
#[derive(Clone, Copy)]
pub struct PopoutWindowsState {
  pub windows: Signal<Vec<PopoutDocWindow>>,
}

impl Default for PopoutWindowsState {
  fn default() -> Self {
    Self::new()
  }
}

impl PopoutWindowsState {
  pub fn new() -> Self {
    Self {
      windows: signal(Vec::new()),
    }
  }

  /// Open `doc_id` in a dedicated OS window (or refresh its title/content if
  /// already open). On `wasm32`, opens a new browser tab `#doc=<uuid>`.
  pub fn open_doc(&self, doc_id: Uuid, title: String, markdown: String) {
    #[cfg(target_arch = "wasm32")]
    {
      let _ = (&title, &markdown);
      if let Some(win) = web_sys::window() {
        let target = format!("#doc={doc_id}");
        let _ = win.open_with_url_and_target(&target, "_blank");
      }
      return;
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
      let mut list = self.windows.get_untracked();
      if let Some(existing) = list.iter().find(|w| w.doc_id == doc_id) {
        if existing.title.get_untracked() != title {
          existing.title.set(title);
        }
        if existing.markdown.get_untracked() != markdown {
          existing.markdown.set(markdown);
        }
        return;
      }
      list.push(PopoutDocWindow {
        doc_id,
        title: signal(title),
        markdown: signal(markdown),
      });
      self.windows.set(list);
    }
  }

  /// Close the popout window for `doc_id` if currently open.
  pub fn close_doc(&self, doc_id: Uuid) {
    let mut list = self.windows.get_untracked();
    let before = list.len();
    list.retain(|w| w.doc_id != doc_id);
    if list.len() != before {
      self.windows.set(list);
    }
  }

  /// Push live Markdown or title updates from the main window / Split View
  /// into any matching popout window.
  pub fn sync_doc_content(&self, doc_id: Uuid, title: Option<&str>, markdown: &str) {
    let list = self.windows.get_untracked();
    if let Some(win) = list.iter().find(|w| w.doc_id == doc_id) {
      if let Some(t) = title
        && win.title.get_untracked() != t
      {
        win.title.set(t.to_string());
      }
      if win.markdown.get_untracked() != markdown {
        win.markdown.set(markdown.to_string());
      }
    }
  }

  /// Update displayed window title when a popped-out page is renamed elsewhere.
  pub fn sync_title(&self, doc_id: Uuid, title: &str) {
    let list = self.windows.get_untracked();
    if let Some(win) = list.iter().find(|w| w.doc_id == doc_id)
      && win.title.get_untracked() != title
    {
      win.title.set(title.to_string());
    }
  }

  /// Number of currently open secondary windows (useful for UI badges & tests).
  pub fn count(&self) -> usize {
    self.windows.get_untracked().len()
  }
}

/// Declarative desktop multi-window host mounted once in `MicaApp`.
/// On non-desktop targets (`wasm32`, iOS, Android), renders nothing.
pub fn render_popout_windows_host(
  state: PopoutWindowsState,
  dark_mode: Signal<bool>,
  image_ctx: ImageContext,
  on_focus_in_main: Rc<dyn Fn(Uuid, String)>,
  on_save_markdown: crate::split_view::SaveCopy,
) -> impl IntoElement {
  view()
    .test_id("popout-windows-host")
    .w(px(0.0))
    .h(px(0.0))
    .child(dynamic(move || {
      let mut host = view().w(px(0.0)).h(px(0.0));
      if !nsh_core::element::os().is_desktop() {
        return host;
      }
      let wins = state.windows.get();
      for entry in wins {
        let doc_id = entry.doc_id;
        let title_sig = entry.title;
        let md_sig = entry.markdown;
        let img_ctx = image_ctx.clone();
        let on_focus = on_focus_in_main.clone();
        let on_save = on_save_markdown.clone();
        let win_id = format!("mica-popout-{doc_id}");
        host = host.child(
          desktop::window()
            .id(win_id)
            .title(move || {
              let t = title_sig.get();
              if t.trim().is_empty() {
                t!("Mica · 未命名").to_string()
              } else {
                format!("{t} — Mica")
              }
            })
            .default_size(size(px(920.0), px(700.0)))
            .open(true)
            .on_open_change(move |ev| {
              if !ev.open {
                state.close_doc(doc_id);
              }
            })
            .content(move || {
              let on_focus_c = on_focus.clone();
              let on_save_c = on_save.clone();
              let doc_id_sig = signal(Some(doc_id));
              view()
                .test_id(&format!("popout-window-{doc_id}"))
                .w_full()
                .h_full()
                .flex_col()
                .overflow_hidden()
                .bg(move || palette(dark_mode.get()).surface_base)
                .child(
                  // Compact standalone window header
                  view()
                    .w_full()
                    .h(px(40.0))
                    .px(px(14.0))
                    .border_b_1()
                    .border_color(move || palette(dark_mode.get()).border_subtle)
                    .bg(move || palette(dark_mode.get()).surface_sunken)
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                      view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                          text(move || {
                            let t = title_sig.get();
                            if t.trim().is_empty() {
                              t!("未命名").to_string()
                            } else {
                              t
                            }
                          })
                          .text_size(px(13.5))
                          .font_weight(FontWeight::SEMIBOLD)
                          .text_color(move || palette(dark_mode.get()).text_primary)
                          .truncate(),
                        )
                        .child(
                          view()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(move || palette(dark_mode.get()).accent_soft)
                            .child(
                              text("独立窗口 · 实时同步")
                                .text_size(px(10.5))
                                .text_color(move || palette(dark_mode.get()).accent),
                            ),
                        ),
                    )
                    .child(
                      view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                          button()
                            .test_id(&format!("popout-focus-main-{doc_id}"))
                            .px(px(8.0))
                            .h(px(26.0))
                            .items_center()
                            .justify_center()
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(move || palette(dark_mode.get()).border_normal)
                            .bg(move || palette(dark_mode.get()).surface_base)
                            .on_press(move || on_focus_c(doc_id, title_sig.get_untracked()))
                            .child(
                              text("在主窗口定位")
                                .text_size(px(11.5))
                                .text_color(move || palette(dark_mode.get()).text_primary),
                            ),
                        )
                        .child(
                          button()
                            .test_id(&format!("popout-close-{doc_id}"))
                            .px(px(8.0))
                            .h(px(26.0))
                            .items_center()
                            .justify_center()
                            .rounded(px(6.0))
                            .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                            .on_press(move || state.close_doc(doc_id))
                            .child(
                              text("关闭")
                                .text_size(px(11.5))
                                .text_color(move || palette(dark_mode.get()).text_muted),
                            ),
                        ),
                    ),
                )
                .child(secondary_rich_editor_view(SecondaryEditorProps {
                  id_prefix: format!("popout-ed-{doc_id}"),
                  doc_id: doc_id_sig,
                  external_markdown: md_sig,
                  dark_mode,
                  image_ctx: img_ctx.clone(),
                  on_markdown_change: Rc::new(move |did, edit| {
                    md_sig.set(edit.after.clone());
                    on_save_c(did, edit);
                  }),
                }))
            }),
        );
      }
      host
    }))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn popout_window_state_opens_deduplicates_syncs_and_closes_cleanly() {
    let rt = nsh_core::element::Runtime::default();
    let _g = rt.enter();
    let mgr = PopoutWindowsState::new();
    let d1 = Uuid::new_v4();
    let d2 = Uuid::new_v4();
    assert_eq!(mgr.count(), 0);

    mgr.open_doc(d1, "架构设计".into(), "# Hello".into());
    assert_eq!(mgr.count(), 1);
    // Opening same doc refreshes in place without spawning duplicate OS windows.
    mgr.open_doc(d1, "架构设计 v2".into(), "# Updated".into());
    assert_eq!(mgr.count(), 1);
    assert_eq!(
      mgr.windows.get_untracked()[0].title.get_untracked(),
      "架构设计 v2"
    );
    assert_eq!(
      mgr.windows.get_untracked()[0].markdown.get_untracked(),
      "# Updated"
    );

    mgr.open_doc(d2, "会议纪要".into(), "- [ ] Todo".into());
    assert_eq!(mgr.count(), 2);

    mgr.sync_doc_content(d2, Some("周会纪要"), "- [x] Done");
    assert_eq!(
      mgr.windows.get_untracked()[1].title.get_untracked(),
      "周会纪要"
    );
    assert_eq!(
      mgr.windows.get_untracked()[1].markdown.get_untracked(),
      "- [x] Done"
    );

    mgr.close_doc(d1);
    assert_eq!(mgr.count(), 1);
    mgr.close_doc(d2);
    assert_eq!(mgr.count(), 0);
  }
}
