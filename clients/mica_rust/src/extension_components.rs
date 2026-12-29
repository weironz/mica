//! Native components shared by extension views and read-only fence previews.
use crate::i18n::{text, ui};
use mica_client::plugins::wire::ViewNode;
use nsh_base::button;
use nsh_core::prelude::*;
use std::rc::Rc;

use crate::{mica_icons, mica_theme::palette};

pub(crate) type Action = Rc<dyn Fn(String, Option<String>)>;

pub(crate) fn render(node: ViewNode, dm: Signal<bool>, action: Option<Action>) -> AnyElement {
  let label = |s: String| text(s).text_color(move || palette(dm.get()).text_primary);
  match node {
    ViewNode::Text { text: value } => label(value).into_element(),
    ViewNode::Empty { message } => text(message)
      .py_2()
      .text_color(move || palette(dm.get()).text_muted)
      .into_element(),
    ViewNode::Divider => view()
      .h(px(1.))
      .w_full()
      .bg(move || palette(dm.get()).border_subtle)
      .into_element(),
    ViewNode::Icon {
      name,
      label: description,
    } => view()
      .accessible(true)
      .label(description)
      .child(dynamic(move || {
        let color = palette(dm.get()).text_muted_hex;
        match name.as_str() {
          "folder" => mica_icons::folder(color),
          "list" => mica_icons::list_bullet(color),
          "calendar" => mica_icons::table_icon(color),
          "clock" => mica_icons::history_icon(color),
          "star" => mica_icons::star_icon(color),
          "file" => mica_icons::file_doc(color),
          _ => mica_icons::info_icon(color),
        }
      }))
      .into_element(),
    ViewNode::Row { children } => children
      .into_iter()
      .fold(view().flex_row().gap_2().min_w(px(0.)), |row, n| {
        row.child(render(n, dm, action.clone()))
      })
      .into_element(),
    ViewNode::Column { children } => children
      .into_iter()
      .fold(view().flex_col().gap_2(), |col, n| {
        col.child(render(n, dm, action.clone()))
      })
      .into_element(),
    ViewNode::Grid { columns, children } => {
      let cols = usize::from(columns.get()).min(12);
      let mut grid = view().flex_col().gap_1();
      let mut nodes = children.into_iter().peekable();
      while nodes.peek().is_some() {
        let mut row = view().w_full().flex_row().gap_1();
        for _ in 0..cols {
          let mut cell = view().flex_1().min_w(px(0.));
          if let Some(n) = nodes.next() {
            cell = cell.child(render(n, dm, action.clone()));
          }
          row = row.child(cell);
        }
        grid = grid.child(row);
      }
      grid.into_element()
    }
    ViewNode::List { children } => {
      let count = children.len();
      list(
        move || count,
        move |at: Position| {
          children
            .get(at.index())
            .map(|n| render(n.clone(), dm, action.clone()))
            .unwrap_or_else(|| view().into_element())
        },
      )
      .estimated_item_size(px(32.))
      .h(px((32. * count as f32).min(360.)))
      .w_full()
      .into_element()
    }
    ViewNode::Button { label, action: id } => {
      named_control(&format!("extension-action-{id}"), label, dm, move || {
        if let Some(cb) = &action {
          cb(id.clone(), None)
        }
      })
    }
    ViewNode::Select {
      label: title,
      action: id,
      options,
      selected,
    } => {
      let expanded = signal(false);
      let current = options
        .iter()
        .find(|item| Some(&item.value) == selected.as_ref())
        .map(|item| item.label.as_str());
      let title = current.map_or_else(|| title.clone(), |s| format!("{title} · {s}"));
      view()
        .flex_col()
        .child(named_control(
          &format!("extension-action-{id}"),
          title,
          dm,
          move || expanded.set(!expanded.get_untracked()),
        ))
        .child(dynamic(move || {
          let mut rows = view().flex_col();
          if expanded.get() {
            for item in &options {
              let (cb, key, value) = (action.clone(), id.clone(), item.value.clone());
              rows = rows.child(named_control(
                &format!("extension-option-{key}-{value}"),
                item.label.clone(),
                dm,
                move || {
                  expanded.set(false);
                  if let Some(cb) = &cb {
                    cb(key.clone(), Some(value.clone()));
                  }
                },
              ));
            }
          }
          rows
        }))
        .into_element()
    }
  }
}

pub(crate) fn control(label: String, dm: Signal<bool>, cb: impl Fn() + 'static) -> AnyElement {
  named_control("", label, dm, cb)
}

pub(crate) fn named_control(
  id: &str,
  label: String,
  dm: Signal<bool>,
  cb: impl Fn() + 'static,
) -> AnyElement {
  let mut button = button();
  if !id.is_empty() {
    button = button.test_id(id);
  }
  button
    .accessibility_label(ui(label.clone()))
    .px_2()
    .py_1()
    .rounded(px(4.))
    .hover(move |s| s.bg(palette(dm.get_untracked()).surface_hover))
    .on_press(cb)
    .child(text(label).text_color(move || palette(dm.get()).text_primary))
    .into_element()
}

#[cfg(test)]
mod tests {
  use super::*;
  use nsh_engine::EngineConfig;
  use nsh_testing::{Headless, windowed_root};

  #[nsh_core::prelude::component]
  fn KeyboardView() -> impl IntoElement {
    let selected = signal(String::new());
    let page = ViewNode::Button {
      label: "打开笔记".into(),
      action: "open:note".into(),
    };
    let send: Action = Rc::new(move |id, _| selected.set(id));
    view()
      .flex_col()
      .child(render(page, signal(false), Some(send)))
      .child(dynamic(move || text(selected.get())))
  }

  #[test]
  fn extension_view_button_accepts_keyboard_focus_and_enter() {
    let mut cfg = EngineConfig::new(windowed_root::<KeyboardView>());
    cfg.environment.os = nsh_core::platform::Os::Windows;
    cfg.environment.idiom = nsh_core::platform::Idiom::Desktop;
    let mut ui = Headless::start(cfg).unwrap();
    ui.wait_for("role:button[打开笔记]").unwrap();
    ui.press_key("tab").unwrap();
    ui.press_key("enter").unwrap();
    ui.wait_for("text:open:note").unwrap();
  }
}
