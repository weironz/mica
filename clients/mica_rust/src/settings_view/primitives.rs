//! Shared Settings UI Controls & Primitives.

use super::*;

// ── Shared Controls & Primitives ─────────────────────────────────────────────

pub(super) fn tr_setting(zh: &'static str) -> &'static str {
  if crate::mica_theme::is_locale_zh() {
    return zh;
  }
  match zh {
    "界面" => "Interface",
    "语言" => "Language",
    "跟随系统" => "System",
    "主题" => "Theme",
    "浅色" => "Light",
    "深色" => "Dark",
    "界面字号" => "UI Size",
    "小" => "Small",
    "标准" => "Standard",
    "大" => "Large",
    "正文编辑" => "Editor",
    "页宽" => "Page Width",
    "字号" => "Font Size",
    "字体" => "Font",
    "系统" => "System",
    "格式工具栏" => "Format Toolbar",
    "页面标题" => "Page Title",
    "粘贴与图片" => "Paste & Images",
    "转存网络图片" => "Rehost Remote Images",
    "启动时" => "On Startup",
    "继续之前的操作" => "Continue where you left off",
    "我的默认页面" => "My default page",
    "默认页面" => "Default Page",
    "上次访问的页面" => "Last visited page",
    "侧边栏中的第一页" => "First page in sidebar",
    "工作区首页" => "Workspace home",
    "关闭窗口时" => "When Closing Window",
    _ => zh,
  }
}

pub(super) fn pref_group_heading(label: &'static str, dm: Signal<bool>) -> impl IntoElement {
  view().pt_2().child(
    text(move || tr_setting(label))
      .text_size(move || px((14.0 * crate::mica_theme::ui_scale_factor()).round()))
      .font_weight(FontWeight::MEDIUM)
      .text_color(move || palette(dm.get()).text_primary),
  )
}

pub(super) fn pref_row(
  label: &'static str,
  dm: Signal<bool>,
  control: impl IntoElement,
) -> impl IntoElement {
  let is_compact = use_context::<SettingsCompact>().is_some_and(|c| c.0.get_untracked());
  let row = view().w_full().py_1();
  if is_compact {
    row
      .flex_col()
      .items_stretch()
      .gap_2()
      .child(
        text(move || tr_setting(label))
          .text_size(move || px((13.0 * crate::mica_theme::ui_scale_factor()).round()))
          .text_color(move || palette(dm.get()).text_primary),
      )
      .child(view().w_full().min_w(px(0.0)).child(control))
  } else {
    row
      .flex_row()
      .items_center()
      .gap_4()
      .child(
        view().w(px(112.0)).flex_shrink_0().child(
          text(move || tr_setting(label))
            .text_size(move || px((13.0 * crate::mica_theme::ui_scale_factor()).round()))
            .text_color(move || palette(dm.get()).text_primary),
        ),
      )
      .child(view().flex_1().min_w(px(0.0)).child(control))
  }
}

pub(super) fn labeled_box(
  label: &'static str,
  dm: Signal<bool>,
  child: impl IntoElement,
) -> impl IntoElement {
  view()
    .w_full()
    .gap_1()
    .child(
      text(move || tr_setting(label))
        .text_size(move || px((12.0 * crate::mica_theme::ui_scale_factor()).round()))
        .text_color(move || palette(dm.get()).text_muted),
    )
    .child(child)
}

pub(super) fn segment_group(dm: Signal<bool>) -> View {
  view()
    .flex_row()
    .items_center()
    .gap_1()
    .p_1()
    .rounded(px(8.0))
    .bg(move || palette(dm.get()).surface_sunken)
}

pub(super) fn segment_btn(
  tid: &'static str,
  label: &'static str,
  selected: impl Fn() -> bool + Copy + 'static,
  dm: Signal<bool>,
  on_press: impl Fn() + 'static,
) -> impl IntoElement {
  button()
    .test_id(tid)
    .accessibility_label(label)
    .px_3()
    .py_1()
    .rounded(px(6.0))
    .bg(move || {
      let p = palette(dm.get());
      if selected() {
        p.surface_base
      } else {
        p.surface_sunken
      }
    })
    .on_press(on_press)
    .child(
      text(move || tr_setting(label))
        .text_size(move || px((12.5 * crate::mica_theme::ui_scale_factor()).round()))
        .font_weight(FontWeight::MEDIUM)
        .text_color(move || {
          let p = palette(dm.get());
          if selected() {
            p.text_primary
          } else {
            p.text_muted
          }
        }),
    )
}

pub(super) fn step_btn(
  tid: &'static str,
  glyph: &'static str,
  a11y: &'static str,
  dm: Signal<bool>,
  on_press: impl Fn() + 'static,
) -> impl IntoElement {
  button()
    .test_id(tid)
    .accessibility_label(a11y)
    .w(px(26.0))
    .h(px(26.0))
    .items_center()
    .justify_center()
    .rounded(px(6.0))
    .border_1()
    .border_color(move || palette(dm.get()).border_normal)
    .bg(move || palette(dm.get()).surface_base)
    .on_press(on_press)
    .child(
      text(glyph)
        .text_size(px(13.0))
        .text_color(move || palette(dm.get()).text_primary),
    )
}

pub(super) fn switch_row(
  tid: &'static str,
  title: &'static str,
  subtitle: &'static str,
  value: Signal<bool>,
  dm: Signal<bool>,
) -> impl IntoElement {
  button()
    .test_id(tid)
    .accessibility_label(title)
    .w_full()
    .py_2()
    .flex_row()
    .items_center()
    .justify_between()
    .gap_4()
    .on_press(move || value.set(!value.get_untracked()))
    .child(
      view()
        .flex_1()
        .gap_1()
        .child(
          text(move || tr_setting(title))
            .text_size(move || px((13.5 * crate::mica_theme::ui_scale_factor()).round()))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || palette(dm.get()).text_primary),
        )
        .child(
          text(subtitle)
            .text_size(move || px((12.0 * crate::mica_theme::ui_scale_factor()).round()))
            .text_color(move || palette(dm.get()).text_muted),
        ),
    )
    .child(
      view()
        .w(px(40.0))
        .h(px(22.0))
        .p(px(2.0))
        .rounded(px(11.0))
        .flex_row()
        .items_center()
        .justify_between()
        .bg(move || {
          let p = palette(dm.get());
          if value.get() {
            p.accent
          } else {
            p.border_strong
          }
        })
        .child(when(move || value.get(), move || view().w(px(18.0))))
        .child(
          view()
            .w(px(18.0))
            .h(px(18.0))
            .rounded(px(9.0))
            .bg(nsh_core::color::white()),
        )
        .child(when(move || !value.get(), move || view().w(px(18.0)))),
    )
}

pub(super) fn radio_row(
  tid: &'static str,
  title: &'static str,
  subtitle: &'static str,
  selected: impl Fn() -> bool + Copy + 'static,
  dm: Signal<bool>,
  on_select: impl Fn() + 'static,
) -> impl IntoElement {
  button()
    .test_id(tid)
    .accessibility_label(title)
    .w_full()
    .p_3()
    .rounded(px(8.0))
    .border_1()
    .border_color(move || {
      let p = palette(dm.get());
      if selected() {
        p.accent
      } else {
        p.border_normal
      }
    })
    .bg(move || palette(dm.get()).surface_raised)
    .flex_row()
    .items_center()
    .gap_3()
    .on_press(on_select)
    .child(
      view()
        .w(px(16.0))
        .h(px(16.0))
        .rounded(px(8.0))
        .border_2()
        .border_color(move || {
          let p = palette(dm.get());
          if selected() {
            p.accent
          } else {
            p.border_strong
          }
        })
        .items_center()
        .justify_center()
        .child(when(selected, move || {
          view()
            .w(px(8.0))
            .h(px(8.0))
            .rounded(px(4.0))
            .bg(move || palette(dm.get()).accent)
        })),
    )
    .child(
      view()
        .flex_1()
        .gap_1()
        .child(
          text(title)
            .text_size(px(13.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || palette(dm.get()).text_primary),
        )
        .child(
          text(subtitle)
            .text_size(px(12.0))
            .text_color(move || palette(dm.get()).text_muted),
        ),
    )
}

pub(super) fn inline_danger_confirm(
  prompt: impl Into<String>,
  confirm_label: &'static str,
  dm: Signal<bool>,
  on_cancel: impl Fn() + 'static,
  on_confirm: impl Fn() + 'static,
) -> impl IntoElement {
  let msg = prompt.into();
  view()
    .p_2()
    .rounded(px(6.0))
    .bg(move || palette(dm.get()).danger_wash)
    .border_1()
    .border_color(move || palette(dm.get()).danger)
    .flex_row()
    .items_center()
    .justify_between()
    .gap_2()
    .child(
      text(msg)
        .flex_1()
        .text_size(px(11.5))
        .text_color(move || palette(dm.get()).danger),
    )
    .child(
      view()
        .flex_row()
        .gap_1()
        .child(action_pill("confirm-cancel", "取消", dm, on_cancel))
        .child(danger_solid_btn(
          "confirm-ok",
          confirm_label,
          dm,
          on_confirm,
        )),
    )
}

pub(super) fn styled_input(dm: Signal<bool>) -> Input {
  input()
    .px_3()
    .py_2()
    .border_1()
    .border_color(move || palette(dm.get()).border_normal)
    .rounded(px(6.0))
    .text_size(px(13.0))
    .text_color(move || palette(dm.get()).text_primary)
    .bg(move || palette(dm.get()).surface_base)
}

pub(super) fn setting_card(dm: Signal<bool>) -> View {
  view()
    .w_full()
    .p_4()
    .rounded(px(8.0))
    .border_1()
    .border_color(move || palette(dm.get()).border_normal)
    .bg(move || palette(dm.get()).surface_raised)
}

pub(super) fn action_pill(
  tid: &'static str,
  label: &'static str,
  dm: Signal<bool>,
  on_click: impl Fn() + 'static,
) -> impl IntoElement {
  button()
    .test_id(tid)
    .accessibility_label(label)
    .px_3()
    .py_1()
    .rounded(px(6.0))
    .border_1()
    .border_color(move || palette(dm.get()).border_normal)
    .bg(move || palette(dm.get()).surface_base)
    .hover(move |s| s.bg(palette(dm.get_untracked()).surface_hover))
    .on_press(on_click)
    .child(
      text(label)
        .text_size(px(12.5))
        .text_color(move || palette(dm.get()).text_primary),
    )
}

pub(super) fn primary_btn(
  tid: &'static str,
  label: &'static str,
  dm: Signal<bool>,
  on_click: impl Fn() + 'static,
) -> impl IntoElement {
  button()
    .test_id(tid)
    .accessibility_label(label)
    .px_4()
    .py_2()
    .rounded(px(6.0))
    .bg(move || palette(dm.get()).accent)
    .on_press(on_click)
    .child(
      text(label)
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(nsh_core::color::white()),
    )
}

pub(super) fn danger_outline_btn(
  tid: &'static str,
  label: &'static str,
  dm: Signal<bool>,
  on_click: impl Fn() + 'static,
) -> impl IntoElement {
  button()
    .test_id(tid)
    .accessibility_label(label)
    .px_3()
    .py_1()
    .rounded(px(6.0))
    .border_1()
    .border_color(move || palette(dm.get()).danger)
    .hover(move |s| s.bg(palette(dm.get_untracked()).danger_wash))
    .on_press(on_click)
    .child(
      text(label)
        .text_size(px(12.0))
        .text_color(move || palette(dm.get()).danger),
    )
}

pub(super) fn danger_solid_btn(
  tid: &'static str,
  label: &'static str,
  dm: Signal<bool>,
  on_click: impl Fn() + 'static,
) -> impl IntoElement {
  button()
    .test_id(tid)
    .accessibility_label(label)
    .px_3()
    .py_1()
    .rounded(px(6.0))
    .bg(move || palette(dm.get()).danger)
    .on_press(on_click)
    .child(
      text(label)
        .text_size(px(12.0))
        .text_color(nsh_core::color::white()),
    )
}
