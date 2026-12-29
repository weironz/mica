//! Settings Tab 0: Appearance (theme, language, fonts, page width, preview).

use super::*;
use crate::i18n::{text, tf, ui};

// ── Tab 0: 外观 ──────────────────────────────────────────────────────────────

pub(super) fn appearance_tab(
  props: Rc<SettingsViewProps>,
  theme_choice: Signal<ThemeChoice>,
  lang_choice: Signal<LanguageChoice>,
) -> impl IntoElement {
  let dm = props.dark_mode;
  let locale_zh = props.locale_zh;
  let page_width = props.page_width_px;
  let font_px = props.editor_font_px;
  let font_family = props.editor_font_family;
  let ui_scale = props.ui_font_scale;
  let on_toggle_theme = props.on_toggle_theme.clone();
  let on_toggle_locale = props.on_toggle_locale.clone();
  let (set_dark_s, set_dark_l, set_dark_d) = (
    props.on_set_dark_mode.clone(),
    props.on_set_dark_mode.clone(),
    props.on_set_dark_mode.clone(),
  );
  let (set_zh_s, set_zh_c, set_zh_e) = (
    props.on_set_locale_zh.clone(),
    props.on_set_locale_zh.clone(),
    props.on_set_locale_zh.clone(),
  );

  #[allow(unused_mut)]
  let mut col = view()
    .w_full()
    .gap_4()
    .child(crate::extension_themes::panel(dm))
    .child(pref_group_heading("界面", dm))
    .child(pref_row(
      "语言",
      dm,
      view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(
          segment_group(dm)
            .child(segment_btn(
              "lang-system",
              "跟随系统",
              move || lang_choice.get() == LanguageChoice::System,
              dm,
              move || {
                lang_choice.set(LanguageChoice::System);
                set_zh_s(true);
              },
            ))
            .child(segment_btn(
              "lang-zh",
              "中文",
              move || lang_choice.get() == LanguageChoice::Chinese && locale_zh.get(),
              dm,
              move || {
                lang_choice.set(LanguageChoice::Chinese);
                set_zh_c(true);
              },
            ))
            .child(segment_btn(
              "lang-en",
              "English",
              move || lang_choice.get() == LanguageChoice::English || !locale_zh.get(),
              dm,
              move || {
                lang_choice.set(LanguageChoice::English);
                set_zh_e(false);
              },
            )),
        )
        .child(
          button()
            .test_id("settings-toggle-locale")
            .accessibility_label(ui("切换界面语言"))
            .px_3()
            .py_1()
            .rounded(px(6.0))
            .border_1()
            .border_color(move || palette(dm.get()).border_normal)
            .bg(move || palette(dm.get()).surface_sunken)
            .hover(move |s| s.bg(palette(dm.get_untracked()).surface_hover))
            .on_press(move || {
              on_toggle_locale();
              lang_choice.set(if locale_zh.get_untracked() {
                LanguageChoice::Chinese
              } else {
                LanguageChoice::English
              });
            })
            .child(
              text(move || {
                if locale_zh.get() {
                  "语言：简体中文"
                } else {
                  "Language: English"
                }
              })
              .text_size(px(12.0))
              .text_color(move || palette(dm.get()).text_primary),
            ),
        ),
    ))
    .child(pref_row(
      "主题",
      dm,
      view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(
          segment_group(dm)
            .child(segment_btn(
              "theme-system",
              "跟随系统",
              move || theme_choice.get() == ThemeChoice::System,
              dm,
              move || {
                theme_choice.set(ThemeChoice::System);
                set_dark_s(false);
              },
            ))
            .child(segment_btn(
              "theme-light",
              "浅色",
              move || theme_choice.get() == ThemeChoice::Light && !dm.get(),
              dm,
              move || {
                theme_choice.set(ThemeChoice::Light);
                set_dark_l(false);
              },
            ))
            .child(segment_btn(
              "theme-dark",
              "深色",
              move || theme_choice.get() == ThemeChoice::Dark || dm.get(),
              dm,
              move || {
                theme_choice.set(ThemeChoice::Dark);
                set_dark_d(true);
              },
            )),
        )
        .child(
          button()
            .test_id("settings-toggle-theme")
            .accessibility_label(ui("切换浅色或深色主题"))
            .px_3()
            .py_1()
            .rounded(px(6.0))
            .border_1()
            .border_color(move || palette(dm.get()).border_normal)
            .bg(move || palette(dm.get()).surface_sunken)
            .hover(move |s| s.bg(palette(dm.get_untracked()).surface_hover))
            .on_press(move || {
              on_toggle_theme();
              theme_choice.set(if dm.get_untracked() {
                ThemeChoice::Dark
              } else {
                ThemeChoice::Light
              });
            })
            .child(
              text(move || {
                if dm.get() {
                  "当前：深色模式"
                } else {
                  "当前：浅色模式"
                }
              })
              .text_size(px(12.0))
              .text_color(move || palette(dm.get()).text_primary),
            ),
        ),
    ))
    .child(switch_row(
      "settings-switch-system-accent",
      "跟随系统强调色",
      "启用后自动同步操作系统强调色；关闭时使用 Mica 默认强调色。",
      props.follow_system_accent,
      dm,
    ))
    .child(pref_row(
      "界面字号",
      dm,
      segment_group(dm)
        .child(segment_btn(
          "ui-font-small",
          "小",
          move || ui_scale.get() == UiFontScale::Small,
          dm,
          move || ui_scale.set(UiFontScale::Small),
        ))
        .child(segment_btn(
          "ui-font-standard",
          "标准",
          move || ui_scale.get() == UiFontScale::Standard,
          dm,
          move || ui_scale.set(UiFontScale::Standard),
        ))
        .child(segment_btn(
          "ui-font-large",
          "大",
          move || ui_scale.get() == UiFontScale::Large,
          dm,
          move || ui_scale.set(UiFontScale::Large),
        )),
    ))
    .child(pref_group_heading("正文编辑", dm))
    .child(page_width_control_row(
      page_width,
      props.editor_available_width_px,
      dm,
    ))
    .child(editor_font_size_row(font_px, dm))
    .child(pref_row(
      "字体",
      dm,
      segment_group(dm)
        .child(segment_btn(
          "font-family-system",
          "系统",
          move || font_family.get() == EditorFontFamily::System,
          dm,
          move || font_family.set(EditorFontFamily::System),
        ))
        .child(segment_btn(
          "font-family-theme",
          "随主题",
          move || font_family.get() == EditorFontFamily::Theme,
          dm,
          move || font_family.set(EditorFontFamily::Theme),
        ))
        .child(segment_btn(
          "font-family-serif",
          "Serif",
          move || font_family.get() == EditorFontFamily::Serif,
          dm,
          move || font_family.set(EditorFontFamily::Serif),
        ))
        .child(segment_btn(
          "font-family-mono",
          "Mono",
          move || font_family.get() == EditorFontFamily::Mono,
          dm,
          move || font_family.set(EditorFontFamily::Mono),
        )),
    ))
    .child(pref_row("行高", dm, {
      let lh = props.editor_line_height;
      segment_group(dm)
        .child(segment_btn(
          "settings-line-height-compact",
          "紧凑",
          move || lh.get() == EditorLineHeight::Compact,
          dm,
          move || lh.set(EditorLineHeight::Compact),
        ))
        .child(segment_btn(
          "settings-line-height-standard",
          "标准",
          move || lh.get() == EditorLineHeight::Standard,
          dm,
          move || lh.set(EditorLineHeight::Standard),
        ))
        .child(segment_btn(
          "settings-line-height-relaxed",
          "宽松",
          move || lh.get() == EditorLineHeight::Relaxed,
          dm,
          move || lh.set(EditorLineHeight::Relaxed),
        ))
    }))
    .child(pref_row("段间距", dm, {
      let ps = props.editor_paragraph_spacing;
      segment_group(dm)
        .child(segment_btn(
          "settings-para-spacing-compact",
          "紧凑",
          move || ps.get() == EditorParagraphSpacing::Compact,
          dm,
          move || ps.set(EditorParagraphSpacing::Compact),
        ))
        .child(segment_btn(
          "settings-para-spacing-standard",
          "标准",
          move || ps.get() == EditorParagraphSpacing::Standard,
          dm,
          move || ps.set(EditorParagraphSpacing::Standard),
        ))
        .child(segment_btn(
          "settings-para-spacing-relaxed",
          "宽松",
          move || ps.get() == EditorParagraphSpacing::Relaxed,
          dm,
          move || ps.set(EditorParagraphSpacing::Relaxed),
        ))
    }))
    .child(pref_row("文档大纲", dm, {
      let od = props.outline_dock;
      segment_group(dm)
        .child(segment_btn(
          "settings-outline-dock-left",
          "左侧",
          move || od.get() == OutlineDockPosition::Left,
          dm,
          move || od.set(OutlineDockPosition::Left),
        ))
        .child(segment_btn(
          "settings-outline-dock-right",
          "右侧",
          move || od.get() == OutlineDockPosition::Right,
          dm,
          move || od.set(OutlineDockPosition::Right),
        ))
        .child(segment_btn(
          "settings-outline-dock-off",
          "关闭",
          move || od.get() == OutlineDockPosition::Off,
          dm,
          move || od.set(OutlineDockPosition::Off),
        ))
    }))
    .child(switch_row(
      "settings-switch-format-bar",
      "格式工具栏",
      "在页面上方显示常用 Markdown 操作的工具栏。",
      props.show_format_bar,
      dm,
    ))
    .child(switch_row(
      "settings-switch-page-title",
      "页面标题",
      "在页面顶部显示页面标题。隐藏后，页面直接从第一行开始。",
      props.show_page_title,
      dm,
    ))
    .child(switch_row(
      "settings-switch-doc-info",
      "文档信息",
      "在标题下方显示文档的创建时间与最近修改时间。",
      props.show_doc_info,
      dm,
    ))
    .child(appearance_preview_card(
      page_width,
      font_px,
      font_family,
      dm,
    ))
    .child(pref_group_heading("粘贴与图片", dm))
    .child(switch_row(
      "settings-switch-rehost-images",
      "转存网络图片",
      "粘贴的图片链接会被保存到 Mica 存储中。关闭时：保留为标准的外部 Markdown 链接。",
      props.rehost_images,
      dm,
    ))
    .child(pref_group_heading("启动时", dm))
    .child({
      let sb = props.startup_behavior;
      view()
        .w_full()
        .gap_2()
        .child(radio_row(
          "settings-startup-continue",
          "继续之前的操作",
          "启动 Mica 时自动恢复上次打开的工作区、标签页与页面",
          move || sb.get() == StartupBehavior::ContinuePrevious,
          dm,
          move || sb.set(StartupBehavior::ContinuePrevious),
        ))
        .child(radio_row(
          "settings-startup-default-page",
          "我的默认页面",
          "启动时不恢复旧标签页，按下方默认页面设置打开",
          move || sb.get() == StartupBehavior::DefaultPage,
          dm,
          move || sb.set(StartupBehavior::DefaultPage),
        ))
    })
    .child(pref_group_heading("默认页面", dm))
    .child({
      let dp = props.default_page;
      view()
        .w_full()
        .gap_2()
        .child(radio_row(
          "settings-default-page-last",
          "上次访问的页面",
          "切换工作区或按默认页面启动时，打开上次访问的页面",
          move || dp.get() == DefaultPageChoice::LastVisited,
          dm,
          move || dp.set(DefaultPageChoice::LastVisited),
        ))
        .child(radio_row(
          "settings-default-page-first",
          "侧边栏中的第一页",
          "始终定位到侧边栏目录中的第一个页面",
          move || dp.get() == DefaultPageChoice::FirstInSidebar,
          dm,
          move || dp.set(DefaultPageChoice::FirstInSidebar),
        ))
        .child(radio_row(
          "settings-default-page-home",
          "工作区首页",
          "打开工作区欢迎首页，不自动定位到具体页面",
          move || dp.get() == DefaultPageChoice::WorkspaceHome,
          dm,
          move || dp.set(DefaultPageChoice::WorkspaceHome),
        ))
    });

  if props.allow_local {
    let cb = props.close_behavior;
    col = col.child(pref_group_heading("关闭窗口时", dm)).child(
      view()
        .w_full()
        .gap_2()
        .child(radio_row(
          "close-behavior-quit",
          "退出 Mica",
          "关闭主窗口时直接退出应用",
          move || cb.get() == WindowCloseBehavior::Quit,
          dm,
          move || cb.set(WindowCloseBehavior::Quit),
        ))
        .child(radio_row(
          "close-behavior-tray",
          "最小化到系统托盘",
          "关闭主窗口时隐藏到系统托盘，保持后台同步",
          move || cb.get() == WindowCloseBehavior::MinimizeToTray,
          dm,
          move || cb.set(WindowCloseBehavior::MinimizeToTray),
        )),
    );
  }
  col
}

fn page_width_control_row(
  page_width: Signal<u32>,
  editor_avail_px: Signal<u32>,
  dm: Signal<bool>,
) -> impl IntoElement {
  use crate::page_width::{
    PAGE_WIDTH_COMPACT, PAGE_WIDTH_CUSTOM_MAX, PAGE_WIDTH_MIN, PAGE_WIDTH_STANDARD,
    PAGE_WIDTH_WIDE, PageWidthPreset, page_width_clamp_hint, parse_custom_page_width,
  };
  let min_px = PAGE_WIDTH_MIN as u32;
  let custom_open = signal(matches!(
    PageWidthPreset::from_px(page_width.get_untracked()),
    PageWidthPreset::Custom(_)
  ));
  let custom_draft = signal({
    let cur = page_width.get_untracked();
    if crate::page_width::is_full_width(cur as f32) {
      "960".to_string()
    } else {
      cur.to_string()
    }
  });

  let is_custom_active = computed(move || {
    custom_open.get()
      || matches!(
        PageWidthPreset::from_px(page_width.get()),
        PageWidthPreset::Custom(_)
      )
  });

  let commit_custom = move |raw: &str| {
    if let Some(parsed) = parse_custom_page_width(raw) {
      page_width.set(parsed);
      custom_draft.set(parsed.to_string());
      custom_open.set(matches!(
        PageWidthPreset::from_px(parsed),
        PageWidthPreset::Custom(_)
      ));
    } else {
      let cur = page_width.get_untracked();
      if !crate::page_width::is_full_width(cur as f32) {
        custom_draft.set(cur.to_string());
      }
    }
  };

  let step_custom = move |delta: i32| {
    let cur = page_width.get_untracked();
    let base = if crate::page_width::is_full_width(cur as f32) {
      PAGE_WIDTH_WIDE
    } else {
      cur
    };
    let next = (base as i32 + delta).clamp(min_px as i32, PAGE_WIDTH_CUSTOM_MAX as i32) as u32;
    page_width.set(next);
    custom_draft.set(next.to_string());
    custom_open.set(true);
  };

  let presets = segment_group(dm)
    .child(segment_btn(
      "settings-page-width-compact",
      "紧凑",
      move || {
        !custom_open.get() && PageWidthPreset::from_px(page_width.get()) == PageWidthPreset::Compact
      },
      dm,
      move || {
        custom_open.set(false);
        page_width.set(PAGE_WIDTH_COMPACT);
        custom_draft.set(PAGE_WIDTH_COMPACT.to_string());
      },
    ))
    .child(segment_btn(
      "settings-page-width-standard",
      "标准",
      move || {
        !custom_open.get()
          && PageWidthPreset::from_px(page_width.get()) == PageWidthPreset::Standard
      },
      dm,
      move || {
        custom_open.set(false);
        page_width.set(PAGE_WIDTH_STANDARD);
        custom_draft.set(PAGE_WIDTH_STANDARD.to_string());
      },
    ))
    .child(segment_btn(
      "settings-page-width-wide",
      "宽",
      move || {
        !custom_open.get() && PageWidthPreset::from_px(page_width.get()) == PageWidthPreset::Wide
      },
      dm,
      move || {
        custom_open.set(false);
        page_width.set(PAGE_WIDTH_WIDE);
        custom_draft.set(PAGE_WIDTH_WIDE.to_string());
      },
    ))
    .child(segment_btn(
      "settings-page-width-full",
      "全宽",
      move || {
        !custom_open.get() && PageWidthPreset::from_px(page_width.get()) == PageWidthPreset::Full
      },
      dm,
      move || {
        custom_open.set(false);
        page_width.set(PAGE_WIDTH_FULL);
      },
    ))
    .child(segment_btn(
      "settings-page-width-custom",
      "自定义",
      move || is_custom_active.get(),
      dm,
      move || {
        let cur = page_width.get_untracked();
        let seed = if crate::page_width::is_full_width(cur as f32) {
          960
        } else {
          cur
        };
        custom_draft.set(seed.to_string());
        custom_open.set(true);
      },
    ));

  pref_row(
    "页面宽度",
    dm,
    view()
      .w_full()
      .gap_2()
      .child(
        view()
          .w_full()
          .flex_row()
          .flex_wrap()
          .items_center()
          .gap_2()
          .child(presets)
          .child(
            text(move || format_page_width_label(page_width.get()))
              .test_id("settings-page-width-label")
              .text_size(px(12.0))
              .text_color(move || palette(dm.get()).text_muted),
          ),
      )
      .child(when(
        move || is_custom_active.get(),
        move || {
          view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(step_btn(
              "settings-page-width-dec",
              "−",
              "减小自定义页面宽度",
              dm,
              move || step_custom(-40),
            ))
            .child(
              input()
                .test_id("settings-page-width-custom-input")
                .submit_behavior(SubmitBehavior::Submit)
                .w(px(76.0))
                .h(px(28.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(move || palette(dm.get()).border_normal)
                .bg(move || palette(dm.get()).surface_base)
                .text_size(px(12.5))
                .text_color(move || palette(dm.get()).text_primary)
                .placeholder("800")
                .value(move || custom_draft.get())
                .on_change(move |v: &str| {
                  custom_draft.set(v.to_owned());
                })
                .on_submit(move |v: &str| {
                  commit_custom(v);
                })
                .on_blur(move || {
                  let draft = custom_draft.get_untracked();
                  commit_custom(&draft);
                }),
            )
            .child(
              text("px")
                .text_size(px(12.0))
                .text_color(move || palette(dm.get()).text_muted),
            )
            .child(step_btn(
              "settings-page-width-inc",
              "+",
              "增大自定义页面宽度",
              dm,
              move || step_custom(40),
            ))
            .child(
              text(format!("{min_px} – {PAGE_WIDTH_CUSTOM_MAX} px"))
                .text_size(px(11.5))
                .text_color(move || palette(dm.get()).text_faint),
            )
            .child(action_pill(
              "settings-page-width-reset",
              "重置",
              dm,
              move || {
                custom_open.set(false);
                page_width.set(PAGE_WIDTH_DEFAULT);
                custom_draft.set(PAGE_WIDTH_DEFAULT.to_string());
              },
            ))
        },
      ))
      .child(dynamic(move || {
        let stored = page_width.get();
        let avail = editor_avail_px.get();
        let p = palette(dm.get());
        if let Some(hint) = page_width_clamp_hint(stored, avail) {
          text(hint)
            .test_id("settings-page-width-clamp-hint")
            .text_size(px(11.5))
            .text_color(p.warning)
            .into_element()
        } else if avail > 0 {
          let caption = if crate::page_width::is_full_width(stored as f32) {
            tf!(
              "当前编辑区可用约 {avail} px · 已全宽铺满",
              "About {avail} px is available · filled"
            )
          } else {
            tf!(
              "当前编辑区可用约 {avail} px",
              "About {avail} px is available"
            )
          };
          text(caption)
            .test_id("settings-page-width-avail-info")
            .text_size(px(11.5))
            .text_color(p.text_faint)
            .into_element()
        } else {
          view().into_element()
        }
      })),
  )
}

fn editor_font_size_row(font_px: Signal<u32>, dm: Signal<bool>) -> impl IntoElement {
  let mut track = view().flex_1().flex_row().items_center().gap_1();
  for sz in EDITOR_FONT_PX_MIN..=EDITOR_FONT_PX_MAX {
    let is_default_stop = sz == EDITOR_FONT_PX_DEFAULT;
    track = track.child(
      button()
        .test_id(&format!("settings-font-px-{sz}"))
        .accessibility_label(ui(move || {
          if is_default_stop {
            tf!("正文字号 {sz} px（标准）", "Text size {sz} px (standard)")
          } else {
            tf!("正文字号 {sz} px", "Text size {sz} px")
          }
        }))
        .flex_1()
        .h(px(22.0))
        .items_center()
        .justify_center()
        .on_press(move || font_px.set(sz))
        .child(
          view()
            .w_full()
            .h(px(if is_default_stop { 9.0 } else { 6.0 }))
            .rounded(px(3.0))
            .bg(move || {
              let p = palette(dm.get());
              if font_px.get() >= sz {
                p.accent
              } else {
                p.border_normal
              }
            }),
        ),
    );
  }
  pref_row(
    "字号",
    dm,
    view()
      .w_full()
      .gap_1()
      .child(
        view()
          .w_full()
          .flex_row()
          .items_center()
          .gap_2()
          .child(step_btn(
            "settings-font-px-dec",
            "−",
            "减小正文字号",
            dm,
            move || {
              let cur = font_px.get_untracked();
              if cur > EDITOR_FONT_PX_MIN {
                font_px.set(cur - 1);
              }
            },
          ))
          .child(track)
          .child(step_btn(
            "settings-font-px-inc",
            "+",
            "增大正文字号",
            dm,
            move || {
              let cur = font_px.get_untracked();
              if cur < EDITOR_FONT_PX_MAX {
                font_px.set(cur + 1);
              }
            },
          ))
          .child(
            view().min_w(px(74.0)).items_end().child(
              text(move || format_editor_font_size_label(font_px.get()))
                .test_id("settings-font-px-label")
                .text_size(px(12.5))
                .text_color(move || palette(dm.get()).text_muted),
            ),
          )
          .child(action_pill(
            "settings-font-px-reset",
            "重置",
            dm,
            move || {
              font_px.set(EDITOR_FONT_PX_DEFAULT);
            },
          )),
      )
      .child(
        text("默认标准 16 px（紧凑 14 px · 标准 16 px · 大 18 px）")
          .text_size(px(11.5))
          .text_color(move || palette(dm.get()).text_faint),
      ),
  )
}

fn appearance_preview_card(
  page_width: Signal<u32>,
  font_px: Signal<u32>,
  font_family: Signal<EditorFontFamily>,
  dm: Signal<bool>,
) -> impl IntoElement {
  view()
    .test_id("settings-appearance-preview")
    .w_full()
    .p_4()
    .rounded(px(8.0))
    .border_1()
    .border_color(move || palette(dm.get()).border_normal)
    .bg(move || palette(dm.get()).surface_base)
    .gap_4()
    .child(
      text(move || {
        tf!("排版预览 · {} · {} px", "Preview · {} · {} px", format_page_width_label(page_width.get()), font_px.get())
      })
      .text_size(px(12.0))
      .text_color(move || palette(dm.get()).text_muted),
    )
    .child(view().w_full().items_center().child(dynamic(move || {
      let p = palette(dm.get());
      let base = font_px.get() as f32;
      let frac = crate::page_width::preview_width_fraction(page_width.get());
      let family = |heading| match font_family.get() {
        EditorFontFamily::Theme => {
          let stack = crate::extension_themes::font_stack(heading);
          if stack.is_empty() { "system-ui".to_owned() } else { stack }
        }
        EditorFontFamily::System => "system-ui".to_owned(),
        EditorFontFamily::Serif => "Georgia".to_owned(),
        EditorFontFamily::Mono => "Consolas".to_owned(),
      };
      view()
        .w(relative(frac))
        .gap_3()
        .child(
          text("让想法自然展开")
            .text_size(px((base * 1.45).round()))
            .font_weight(FontWeight::SEMIBOLD)
            .font_family(family(true))
            .text_color(p.text_primary),
        )
        .child(
          text("清晰的文字与从容的留白，让阅读和记录更轻松。Keep your ideas clear, one paragraph at a time.")
            .text_size(px(base))
            .font_family(family(false))
            .text_color(p.text_primary),
        )
        .child(
          view().w_full().p_3().rounded(px(8.0)).bg(p.code_bg).child(
            text("")
              .child(text("const ").text_color(p.code_keyword))
              .child(text("idea = ").text_color(p.text_primary))
              .child(text(r#""Hello, Mica""#).text_color(p.code_string))
              .child(text(";").text_color(p.code_punctuation))
              .text_size(px((base - 1.5).max(11.5)))
              .font_family("Consolas")
              .text_color(p.text_primary),
          ),
        )
        .child(view().flex_row().flex_wrap().items_center().gap_3()
          .child(text(crate::mica_theme::tr("选区", "Selection")).px_2().bg(p.selection_bg).text_color(p.text_primary))
          .child(text(crate::mica_theme::tr("键盘焦点", "Keyboard focus")).px_2().border_1().border_color(p.accent).text_color(p.text_primary))
          .child(text(crate::mica_theme::tr("错误提示", "Error")).text_color(p.danger)))
    })))
}
