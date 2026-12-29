use crate::i18n::{text, tf, ui};
use std::rc::Rc;

use mica_client::{
  extension_packages::InstalledPackage,
  plugins::settings::{SettingField, SettingKind},
};
use nsh_base::{button, input};
use nsh_core::{SubmitBehavior, prelude::*};
use serde_json::Value;

use crate::{
  extension_settings::open_store,
  mica_theme::{palette, tr},
};

pub(super) fn panel(package: InstalledPackage, dm: Signal<bool>) -> impl IntoElement {
  let state = signal(Vec::<(SettingField, Value)>::new());
  let panel_owner = Owner::current();
  let error = signal(String::new());
  let open = signal(false);
  let installed = package.clone();
  spawn(async move {
    let loaded = async { open_store().await?.declared_settings(&installed).await }.await;
    match loaded {
      Ok(value) => {
        let _ = state.try_set(value);
      }
      Err(e) => {
        let _ = error.try_set(e);
      }
    }
  });
  dynamic(move || {
    let mut panel = view().flex_col().gap_1();
    let fields = state.get();
    if !error.get().is_empty() {
      panel = panel.child(text(move || error.get()).text_color(move || palette(dm.get()).danger));
    }
    if fields.is_empty() {
      return panel;
    }
    panel = panel.child(crate::extension_settings::action(
      &format!("extension-config-{}", package.id),
      tr("插件设置", "Extension settings"),
      dm,
      move || open.set(!open.get_untracked()),
    ));
    if open.get() {
      for (field, current) in fields {
        panel = panel.child(field_editor(
          &package,
          field,
          current,
          state,
          panel_owner,
          dm,
        ));
      }
    }
    panel
  })
}

fn field_editor(
  package: &InstalledPackage,
  field: SettingField,
  current: Value,
  state: Signal<Vec<(SettingField, Value)>>,
  owner: Owner,
  dm: Signal<bool>,
) -> impl IntoElement {
  let saved = signal(current.clone());
  let error = signal(String::new());
  let pending = signal(false);
  let id = format!("plugin-setting-{}-{}", package.id, field.id);
  let commands = owner.run(use_context::<crate::extension_commands::Registry>);
  let package = package.clone();
  let key = field.id.clone();
  let change: Rc<dyn Fn(Value)> = Rc::new(move |value| {
    if pending.get_untracked() {
      return;
    }
    pending.set(true);
    let p = package.clone();
    let key = key.clone();
    owner.run(|| {
      spawn(async move {
        let result = async {
          open_store()
            .await?
            .set_declared_setting(&p, &key, value.clone())
            .await
        }
        .await;
        match result {
          Ok(()) => {
            if let Some(commands) = commands {
              commands.refresh();
            }
            let _ = saved.try_set(value.clone());
            let _ = error.try_set(String::new());
            if let Some(mut all) = state.try_get()
              && let Some((_, v)) = all.iter_mut().find(|(f, _)| f.id == key)
            {
              *v = value;
              let _ = state.try_set(all);
            }
          }
          Err(e) => {
            let _ = error.try_set(e);
          }
        }
        let _ = pending.try_set(false);
      })
    });
  });
  let row = view().flex_col().gap_1().child(text(field.label.clone()));
  let row = match field.kind {
    SettingKind::Boolean => row.child(
      button()
        .test_id(&id)
        .accessibility_label(ui(field.label))
        .on_press(move || {
          change(Value::Bool(
            !saved.get_untracked().as_bool().unwrap_or(false),
          ))
        })
        .child(text(move || {
          if saved.get().as_bool() == Some(true) {
            tr("开启", "On")
          } else {
            tr("关闭", "Off")
          }
        })),
    ),
    SettingKind::Choice { options } => {
      let mut choices = view().flex_row().gap_1();
      for option in options {
        let write = change.clone();
        let selected = option.clone();
        let value = option.clone();
        choices = choices.child(
          button()
            .test_id(&format!("{}-{}", id, option))
            .accessibility_label(ui(option.clone()))
            .on_press(move || write(Value::String(value.clone())))
            .child(text(move || {
              if saved.get().as_str() == Some(&selected) {
                format!("✓ {option}")
              } else {
                option.clone()
              }
            })),
        );
      }
      row.child(choices)
    }
    kind => {
      let draft = signal(
        current
          .as_str()
          .map(str::to_owned)
          .unwrap_or_else(|| current.to_string()),
      );
      let save = Rc::new(move || {
        let raw = draft.get_untracked();
        if let SettingKind::Integer { min, max } = &kind {
          if let Ok(n) = raw.parse::<i64>()
            && (*min..=*max).contains(&n)
          {
            change(Value::from(n));
          } else {
            error.set(tf!(
              "请输入 {min}–{max} 之间的整数",
              "Enter a whole number between {min} and {max}"
            ));
          }
        } else {
          change(Value::String(raw));
        }
      });
      let submit = save.clone();
      row
        .child(
          input()
            .test_id(&id)
            .accessible(true)
            .label(field.label.clone())
            .placeholder(ui(field.label))
            .submit_behavior(SubmitBehavior::Submit)
            .value(move || draft.get())
            .on_change(move |v: &str| draft.set(v.into()))
            .on_submit(move |_: &str| submit()),
        )
        .child(crate::extension_settings::action(
          &format!("{id}-save"),
          tr("保存", "Save"),
          dm,
          move || save(),
        ))
    }
  };
  row.child(text(move || error.get()).text_color(move || palette(dm.get()).danger))
}
