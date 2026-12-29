//! Editor `480px` `InlineAiDialog` with 4 rewrite presets.
//!
//! 1:1 parity with `main:clients/mica_flutter/lib/editor/inline_ai_dialog.dart`.

use crate::i18n::{t, text, ui};
use std::rc::Rc;

use nsh_base::{button, input};
use nsh_core::{geometry::px, prelude::*};

use crate::{mica_icons, mica_theme::palette};

/// System prompt for in-place selection rewrites (data-safety rule: no preamble).
pub const K_AI_REWRITE_SYSTEM: &str = "You rewrite a fragment of a Markdown document in place. Output ONLY the \
rewritten Markdown — no preamble, no explanation, no code fence around the \
whole answer, no commentary before or after. Preserve the structure and \
formatting of the input (headings stay headings, list items stay list \
items, tables stay tables) unless the instruction asks otherwise. Keep the \
original language of the text unless asked to translate. If the instruction \
cannot be applied, return the input unchanged rather than explaining why.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiRewritePreset {
  pub id: &'static str,
  pub label: &'static str,
  pub prompt: &'static str,
}

/// 4 built-in inline rewrite presets matching Flutter `app_zh.arb` 1:1.
pub const INLINE_AI_PRESETS: &[AiRewritePreset] = &[
  AiRewritePreset {
    id: "improve",
    label: "改进写作",
    prompt: "改进这段文字的表达，使其更清晰流畅，不改变原意。",
  },
  AiRewritePreset {
    id: "fix",
    label: "修正拼写语法",
    prompt: "修正其中的拼写、标点和语法错误，不做其它改动。",
  },
  AiRewritePreset {
    id: "shorter",
    label: "精简",
    prompt: "在保留全部要点的前提下把这段文字写得更短。",
  },
  AiRewritePreset {
    id: "longer",
    label: "扩写",
    prompt: "展开这段文字，补充必要的细节和说明。",
  },
];

/// Lifecycle for `InlineAiDialog`. Only `Succeeded` permits applying output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineAiPhase {
  Idle,
  Running,
  Succeeded,
  Failed,
  Cancelled,
}

/// State and callbacks for the `480px` Editor `InlineAiDialog`.
#[derive(Clone)]
pub struct InlineAiState {
  pub open: Signal<bool>,
  pub prompt: Signal<String>,
  pub context_text: Signal<String>,
  pub allow_replace: Signal<bool>,
  pub output: Signal<String>,
  pub phase: Signal<InlineAiPhase>,
  pub error: Signal<Option<String>>,
  pub on_generate: Rc<dyn Fn(String, String)>,
  pub on_insert_below: Rc<dyn Fn(String)>,
  pub on_replace_selection: Rc<dyn Fn(String)>,
  pub on_close: Rc<dyn Fn()>,
}

fn important_accent_hex(dark: bool) -> &'static str {
  if dark { "#a371f7" } else { "#8250df" }
}

/// Centered `480px` Editor `InlineAiDialog` modal (`问 AI`) with 4 rewrite presets.
pub fn inline_ai_dialog(state: InlineAiState, dark_mode: Signal<bool>) -> impl IntoElement {
  when(move || state.open.get(), {
    let state = state.clone();
    move || {
      let st_bg = state.clone();
      let st_chips = state.clone();
      let st_prompt = state.clone();
      let st_out_cond = state.clone();
      let st_out_body = state.clone();
      let st_err_cond = state.clone();
      let st_err_body = state.clone();
      let st_actions = state.clone();

      view()
        .test_id("inline-ai-backdrop")
        .absolute()
        .inset_0()
        .z_index(60)
        .items_center()
        .justify_center()
        .bg(move || palette(dark_mode.get()).backdrop)
        .child(
          button()
            .test_id("inline-ai-backdrop-dismiss")
            .accessibility_label(ui("关闭行内问 AI 弹窗"))
            .absolute()
            .inset_0()
            .on_press(move || {
              st_bg.phase.set(InlineAiPhase::Cancelled);
              (st_bg.on_close)();
            }),
        )
        .child(
          view()
            .test_id("inline-ai-dialog")
            .w(px(480.0))
            .max_w(relative(0.92))
            .rounded(px(12.0))
            .border_1()
            .border_color(move || palette(dark_mode.get()).border_normal)
            .bg(move || palette(dark_mode.get()).surface_overlay)
            .p(px(20.0))
            .gap(px(10.0))
            .shadow_md()
            .z_index(61)
            .child(
              // Header: purple sparkle accent + 问 AI
              view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(dynamic(move || {
                  mica_icons::sparkles_icon(important_accent_hex(dark_mode.get()))
                }))
                .child(
                  text("问 AI")
                    .text_size(px(16.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || palette(dark_mode.get()).text_primary),
                ),
            )
            .child(
              // 4 rewrite preset chips (fill the prompt field without firing immediately)
              dynamic(move || {
                let p = palette(dark_mode.get());
                let streaming = st_chips.phase.get() == InlineAiPhase::Running;
                let mut chips = view().flex_row().flex_wrap().items_center().gap(px(6.0));
                for preset in INLINE_AI_PRESETS {
                  let prompt_sig = st_chips.prompt;
                  let preset_prompt = t!(preset.prompt);
                  chips = chips.child(
                    button()
                      .test_id(&format!("inline-ai-preset-{}", preset.id))
                      .accessibility_label(ui(preset.label))
                      .px_2()
                      .py_1()
                      .rounded(px(6.0))
                      .border_1()
                      .border_color(p.border_normal)
                      .bg(p.surface_raised)
                      .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                      .on_press(move || {
                        if !streaming {
                          prompt_sig.set(preset_prompt.to_string());
                        }
                      })
                      .child(
                        text(preset.label)
                          .text_size(px(12.0))
                          .text_color(if streaming {
                            p.text_ghost
                          } else {
                            p.text_primary
                          }),
                      ),
                  );
                }
                chips
              }),
            )
            .child(
              // Prompt input
              input()
                .test_id("inline-ai-prompt")
                .w_full()
                .min_h(px(64.0))
                .max_h(px(120.0))
                .px_3()
                .py_2()
                .rounded(px(8.0))
                .border_1()
                .border_color(move || palette(dark_mode.get()).border_normal)
                .bg(move || palette(dark_mode.get()).surface_base)
                .text_size(px(13.5))
                .text_color(move || palette(dark_mode.get()).text_primary)
                .multiline(true)
                .auto_focus(true)
                .readonly({
                  let phase = st_prompt.phase;
                  move || phase.get() == InlineAiPhase::Running
                })
                .placeholder(ui("输入改写或生成指令…"))
                .value({
                  let p = st_prompt.prompt;
                  move || p.get()
                })
                .on_change({
                  let prompt = st_prompt.prompt;
                  move |v: &str| prompt.set(v.to_owned())
                }),
            )
            .child(when(
              move || {
                !st_out_cond.output.get().is_empty()
                  || st_out_cond.phase.get() == InlineAiPhase::Running
              },
              move || {
                let output_sig = st_out_body.output;
                let phase_sig = st_out_body.phase;
                view()
                  .w_full()
                  .gap(px(6.0))
                  .child(
                    view()
                      .test_id("inline-ai-output")
                      .w_full()
                      .h(px(200.0))
                      .p_3()
                      .rounded(px(8.0))
                      .border_1()
                      .border_color(move || palette(dark_mode.get()).border_normal)
                      .bg(move || palette(dark_mode.get()).surface_raised)
                      .child(
                        scroll().flex_1().min_h(px(0.0)).child(
                          text(move || {
                            let s = output_sig.get();
                            if s.is_empty() { "…".to_string() } else { s }
                          })
                          .text_size(px(13.0))
                          .text_color(move || palette(dark_mode.get()).text_primary),
                        ),
                      ),
                  )
                  .child(when(
                    move || phase_sig.get() == InlineAiPhase::Running,
                    move || {
                      text("生成中…")
                        .text_size(px(12.0))
                        .text_color(move || palette(dark_mode.get()).text_muted)
                    },
                  ))
              },
            ))
            .child(when(
              move || st_err_cond.error.get().is_some(),
              move || {
                let err_sig = st_err_body.error;
                view()
                  .test_id("inline-ai-error")
                  .w_full()
                  .px_3()
                  .py_2()
                  .rounded(px(6.0))
                  .bg(move || palette(dark_mode.get()).danger_wash)
                  .child(
                    text(move || err_sig.get().unwrap_or_default())
                      .text_size(px(12.5))
                      .text_color(move || palette(dark_mode.get()).danger),
                  )
              },
            ))
            .child(
              // Footer actions
              dynamic(move || {
                let p = palette(dark_mode.get());
                let phase = st_actions.phase.get();
                let streaming = phase == InlineAiPhase::Running;
                let applicable = phase == InlineAiPhase::Succeeded;
                let has_output = !st_actions.output.get().is_empty();
                let allow_replace = st_actions.allow_replace.get();

                let st_cancel = st_actions.clone();
                let mut row = view()
                  .w_full()
                  .pt_1()
                  .flex_row()
                  .items_center()
                  .justify_end()
                  .gap_2()
                  .child(ghost_action_btn(
                    "inline-ai-cancel",
                    "取消",
                    true,
                    dark_mode,
                    p,
                    move || {
                      st_cancel.phase.set(InlineAiPhase::Cancelled);
                      (st_cancel.on_close)();
                    },
                  ));

                if !applicable {
                  let st_gen = st_actions.clone();
                  let label = if has_output {
                    t!("重新生成")
                  } else {
                    t!("生成")
                  };
                  row = row.child(primary_action_btn(
                    "inline-ai-generate",
                    label,
                    !streaming,
                    p,
                    move || {
                      let instr = st_gen.prompt.get_untracked().trim().to_string();
                      if !instr.is_empty() {
                        (st_gen.on_generate)(instr, st_gen.context_text.get_untracked());
                      }
                    },
                  ));
                } else {
                  let st_regen = st_actions.clone();
                  let st_below = st_actions.clone();
                  let insert_label = if allow_replace {
                    t!("插到下面")
                  } else {
                    t!("插入")
                  };
                  row = row
                    .child(ghost_action_btn(
                      "inline-ai-regenerate",
                      "重新生成",
                      true,
                      dark_mode,
                      p,
                      move || {
                        let instr = st_regen.prompt.get_untracked().trim().to_string();
                        if !instr.is_empty() {
                          (st_regen.on_generate)(instr, st_regen.context_text.get_untracked());
                        }
                      },
                    ))
                    .child(ghost_action_btn(
                      "inline-ai-insert-below",
                      insert_label,
                      true,
                      dark_mode,
                      p,
                      move || {
                        let out = st_below.output.get_untracked();
                        if !out.is_empty() {
                          (st_below.on_insert_below)(out);
                        }
                      },
                    ));
                  if allow_replace {
                    let st_rep = st_actions.clone();
                    row = row.child(primary_action_btn(
                      "inline-ai-replace",
                      "替换所选",
                      true,
                      p,
                      move || {
                        let out = st_rep.output.get_untracked();
                        if !out.is_empty() {
                          (st_rep.on_replace_selection)(out);
                        }
                      },
                    ));
                  }
                }
                row
              }),
            ),
        )
    }
  })
}

fn ghost_action_btn(
  tid: &'static str,
  label: &'static str,
  enabled: bool,
  dark_mode: Signal<bool>,
  p: crate::mica_theme::MicaPalette,
  on_press: impl Fn() + 'static,
) -> impl IntoElement {
  button()
    .test_id(tid)
    .accessibility_label(ui(label))
    .px_3()
    .py_1()
    .rounded(px(6.0))
    .hover(move |s| {
      if enabled {
        s.bg(palette(dark_mode.get_untracked()).surface_hover)
      } else {
        s
      }
    })
    .on_press(move || {
      if enabled {
        on_press();
      }
    })
    .child(text(label).text_size(px(13.0)).text_color(if enabled {
      p.text_primary
    } else {
      p.text_ghost
    }))
}

fn primary_action_btn(
  tid: &'static str,
  label: &'static str,
  enabled: bool,
  p: crate::mica_theme::MicaPalette,
  on_press: impl Fn() + 'static,
) -> impl IntoElement {
  button()
    .test_id(tid)
    .accessibility_label(ui(label))
    .px_3()
    .py_1()
    .rounded(px(6.0))
    .bg(if enabled { p.accent } else { p.surface_sunken })
    .on_press(move || {
      if enabled {
        on_press();
      }
    })
    .child(
      text(label)
        .text_size(px(13.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if enabled { p.on_primary } else { p.text_ghost }),
    )
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn inline_ai_presets_have_four_chinese_entries() {
    assert_eq!(INLINE_AI_PRESETS.len(), 4);
    let labels: Vec<&str> = INLINE_AI_PRESETS.iter().map(|p| p.label).collect();
    assert_eq!(labels, vec!["改进写作", "修正拼写语法", "精简", "扩写"]);
    for preset in INLINE_AI_PRESETS {
      assert!(!preset.prompt.is_empty());
    }
  }
}
