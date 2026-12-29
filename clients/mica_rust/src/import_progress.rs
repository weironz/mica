//! Non-blocking floating Import Progress HUD & state controller for folder,
//! ZIP, and multi-file imports (both local SQLite vault and cloud workspaces).
//!
//! Keeps the main UI responsive during disk scanning (offloaded via
//! `mica_client::net::run_blocking`) and chunked writes, while surfacing live
//! progress bars, current file name, cancel button, and completion summary.

use crate::i18n::{t, text, tf, ui};
use std::{cell::Cell, rc::Rc, time::Duration};

use nsh_base::button;
use nsh_core::{
  geometry::{px, relative},
  prelude::*,
};

use crate::mica_theme::palette;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportPhase {
  Idle,
  Scanning {
    label: String,
  },
  Importing {
    label: String,
    completed: usize,
    total: usize,
    current_item: String,
    failed: usize,
  },
  Done {
    label: String,
    imported: usize,
    failed: usize,
    cancelled: bool,
  },
  Error {
    label: String,
    message: String,
  },
}

impl ImportPhase {
  /// Clamped progress ratio in `0.0..=1.0`.
  pub fn ratio(&self) -> f32 {
    match self {
      Self::Idle | Self::Error { .. } => 0.0,
      Self::Scanning { .. } => 0.25,
      Self::Importing {
        completed, total, ..
      } => {
        if *total == 0 {
          0.0
        } else {
          (*completed as f32 / *total as f32).clamp(0.0, 1.0)
        }
      }
      Self::Done { .. } => 1.0,
    }
  }

  /// Integer percentage (`0..=100`) for display.
  pub fn percent(&self) -> u8 {
    (self.ratio() * 100.0).round().clamp(0.0, 100.0) as u8
  }

  pub fn is_active(&self) -> bool {
    matches!(self, Self::Scanning { .. } | Self::Importing { .. })
  }
}

#[derive(Clone)]
pub struct ImportProgressState {
  pub phase: Signal<ImportPhase>,
  cancelled: Rc<Cell<bool>>,
  run_gen: Rc<Cell<u64>>,
}

impl ImportProgressState {
  pub fn new() -> Self {
    Self {
      phase: signal(ImportPhase::Idle),
      cancelled: Rc::new(Cell::new(false)),
      run_gen: Rc::new(Cell::new(0)),
    }
  }

  fn next_gen(&self) -> u64 {
    let g = self.run_gen.get().wrapping_add(1);
    self.run_gen.set(g);
    self.cancelled.set(false);
    g
  }

  pub fn start_scanning(&self, label: impl Into<String>) -> u64 {
    let g = self.next_gen();
    self.phase.set(ImportPhase::Scanning {
      label: label.into(),
    });
    g
  }

  pub fn start_importing(&self, gen_id: u64, label: impl Into<String>, total: usize) {
    if self.run_gen.get() != gen_id {
      return;
    }
    self.phase.set(ImportPhase::Importing {
      label: label.into(),
      completed: 0,
      total,
      current_item: String::new(),
      failed: 0,
    });
  }

  pub fn advance(
    &self,
    gen_id: u64,
    label: &str,
    completed: usize,
    total: usize,
    current_item: impl Into<String>,
    failed: usize,
  ) {
    if self.run_gen.get() != gen_id {
      return;
    }
    self.phase.set(ImportPhase::Importing {
      label: label.to_string(),
      completed: completed.min(total),
      total,
      current_item: current_item.into(),
      failed,
    });
  }

  pub fn finish(
    &self,
    gen_id: u64,
    label: impl Into<String>,
    imported: usize,
    failed: usize,
    cancelled: bool,
    app_owner: Option<Owner>,
  ) {
    if self.run_gen.get() != gen_id {
      return;
    }
    self.phase.set(ImportPhase::Done {
      label: label.into(),
      imported,
      failed,
      cancelled,
    });
    if let Some(owner) = app_owner {
      let this = self.clone();
      owner.run(move || {
        spawn(async move {
          timer(Duration::from_secs(5)).await;
          if this.run_gen.get() == gen_id
            && matches!(this.phase.get_untracked(), ImportPhase::Done { .. })
          {
            this.phase.set(ImportPhase::Idle);
          }
        });
      });
    }
  }

  pub fn fail(&self, gen_id: u64, label: impl Into<String>, message: impl Into<String>) {
    if self.run_gen.get() != gen_id {
      return;
    }
    self.phase.set(ImportPhase::Error {
      label: label.into(),
      message: message.into(),
    });
  }

  pub fn request_cancel(&self) {
    self.cancelled.set(true);
  }

  pub fn is_cancelled(&self, gen_id: u64) -> bool {
    self.run_gen.get() != gen_id || self.cancelled.get()
  }

  pub fn dismiss(&self) {
    let g = self.run_gen.get().wrapping_add(1);
    self.run_gen.set(g);
    self.cancelled.set(false);
    self.phase.set(ImportPhase::Idle);
  }
}

impl Default for ImportProgressState {
  fn default() -> Self {
    Self::new()
  }
}

/// Non-blocking floating import progress HUD anchored bottom-right (`z_index(86)`).
pub fn import_progress_overlay(
  state: ImportProgressState,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  dynamic(move || {
    let phase = state.phase.get();
    if matches!(phase, ImportPhase::Idle) {
      return view().into_element();
    }
    let p = palette(dark_mode.get());
    let ratio = phase.ratio();
    let pct = phase.percent();
    let active = phase.is_active();
    let (icon, title, detail, bar_color) = match &phase {
      ImportPhase::Idle => unreachable!(),
      ImportPhase::Scanning { label } => (
        "📂",
        tf!("正在扫描「{label}」…", "Scanning “{label}”…"),
        t!("后台解析 Markdown 与附件，界面保持可交互").to_string(),
        p.accent,
      ),
      ImportPhase::Importing {
        label,
        completed,
        total,
        current_item,
        failed,
      } => {
        let mut d = if current_item.trim().is_empty() {
          tf!(
            "正在写入（{completed}/{total}）…",
            "Writing ({completed}/{total})…"
          )
        } else {
          format!("({completed}/{total}) {current_item}")
        };
        if *failed > 0 {
          d.push_str(&tf!(" · {failed} 失败", " · {failed} failed"));
        }
        (
          "⏳",
          tf!("正在导入「{label}」", "Importing “{label}”"),
          d,
          p.accent,
        )
      }
      ImportPhase::Done {
        label,
        imported,
        failed,
        cancelled,
      } => {
        let mut d = tf!("已导入 {imported} 篇页面", "Imported {imported} pages");
        if *failed > 0 {
          d.push_str(&tf!("，{failed} 篇失败", ", {failed} failed"));
        }
        if *cancelled {
          d.push_str(t!("（已中止剩余项）"));
        }
        (
          if *failed > 0 || *cancelled {
            "⚠️"
          } else {
            "✅"
          },
          tf!(
            "导入「{label}」{}",
            "Import “{label}”: {}",
            if *cancelled {
              t!("已取消")
            } else {
              t!("完成")
            }
          ),
          d,
          if *failed > 0 || *cancelled {
            p.warning
          } else {
            p.success
          },
        )
      }
      ImportPhase::Error { label, message } => (
        "❌",
        tf!("导入「{label}」失败", "Could not import “{label}”"),
        message.clone(),
        p.danger,
      ),
    };

    let st_cancel = state.clone();
    let st_close = state.clone();
    let pct_text = match &phase {
      ImportPhase::Scanning { .. } => t!("扫描中").to_string(),
      ImportPhase::Error { .. } => t!("失败").to_string(),
      _ => format!("{pct}%"),
    };

    view()
      .test_id("import-progress-card")
      .absolute()
      .right(px(20.0))
      .bottom(px(20.0))
      .w(px(340.0))
      .max_w(relative(0.92))
      .p(px(12.0))
      .rounded(px(10.0))
      .border_1()
      .border_color(p.border_normal)
      .bg(p.surface_overlay)
      .shadow_md()
      .z_index(86)
      .gap(px(8.0))
      .child(
        // Header row
        view()
          .w_full()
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
              .gap(px(6.0))
              .child(text(icon).text_size(px(13.0)))
              .child(
                text(title)
                  .test_id("import-progress-title")
                  .flex_1()
                  .min_w(px(0.0))
                  .text_size(px(12.5))
                  .font_weight(FontWeight::SEMIBOLD)
                  .text_color(p.text_primary)
                  .truncate(),
              ),
          )
          .child(
            view()
              .flex_row()
              .items_center()
              .gap(px(6.0))
              .child(
                text(pct_text)
                  .test_id("import-progress-percent")
                  .text_size(px(11.5))
                  .font_weight(FontWeight::MEDIUM)
                  .text_color(p.text_muted),
              )
              .child(if active {
                button()
                  .test_id("import-progress-cancel-btn")
                  .accessibility_label(ui("取消导入"))
                  .px(px(7.0))
                  .h(px(22.0))
                  .rounded(px(5.0))
                  .bg(p.surface_sunken)
                  .hover(move |s| s.bg(palette(dark_mode.get_untracked()).danger_wash))
                  .items_center()
                  .justify_center()
                  .on_press(move || st_cancel.request_cancel())
                  .child(text("取消").text_size(px(11.0)).text_color(p.text_muted))
                  .into_element()
              } else {
                button()
                  .test_id("import-progress-close-btn")
                  .accessibility_label(ui("关闭导入提示"))
                  .w(px(22.0))
                  .h(px(22.0))
                  .rounded(px(5.0))
                  .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                  .items_center()
                  .justify_center()
                  .on_press(move || st_close.dismiss())
                  .child(text("×").text_size(px(13.0)).text_color(p.text_faint))
                  .into_element()
              }),
          ),
      )
      .child(
        // Progress bar track
        view()
          .w_full()
          .h(px(6.0))
          .rounded(px(999.0))
          .bg(p.surface_sunken)
          .overflow_hidden()
          .child(
            view()
              .test_id("import-progress-bar-fill")
              .h_full()
              .w(relative(ratio))
              .rounded(px(999.0))
              .bg(bar_color),
          ),
      )
      .child(
        // Current item / summary detail
        text(detail)
          .test_id("import-progress-detail")
          .text_size(px(11.5))
          .text_color(p.text_muted)
          .truncate(),
      )
      .into_element()
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn import_progress_tracks_phases_ratios_cancel_and_generation_isolation() {
    let rt = nsh_core::element::Runtime::default();
    let _g = rt.enter();
    let st = ImportProgressState::new();
    assert_eq!(st.phase.get_untracked(), ImportPhase::Idle);

    let g1 = st.start_scanning("知识库文件夹");
    assert!(st.phase.get_untracked().is_active());
    assert!(!st.is_cancelled(g1));

    st.start_importing(g1, "知识库文件夹", 10);
    st.advance(g1, "知识库文件夹", 4, 10, "架构笔记", 0);
    assert_eq!(st.phase.get_untracked().percent(), 40);

    // Starting a newer import invalidates g1 cleanly.
    let g2 = st.start_scanning("新批次");
    assert!(st.is_cancelled(g1));
    assert!(!st.is_cancelled(g2));

    // Stale g1 progress calls must be ignored.
    st.advance(g1, "知识库文件夹", 9, 10, "旧文件", 0);
    assert!(matches!(
      st.phase.get_untracked(),
      ImportPhase::Scanning { ref label } if label == "新批次"
    ));

    st.request_cancel();
    assert!(st.is_cancelled(g2));
    st.finish(g2, "新批次", 3, 0, true, None);
    assert_eq!(st.phase.get_untracked().percent(), 100);
    st.dismiss();
    assert_eq!(st.phase.get_untracked(), ImportPhase::Idle);
  }
}
