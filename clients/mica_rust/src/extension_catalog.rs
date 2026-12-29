use super::{Panel, action, open_store};
use crate::i18n::{text, tf};
use crate::mica_theme::tr;
use mica_client::extension_packages::{
  InstalledPackage,
  catalog::{Catalog, CatalogEntry, UpdatePlan},
};
use nsh_core::prelude::*;

#[derive(Clone, Copy)]
struct State {
  parent: Panel,
  entries: Signal<Vec<CatalogEntry>>,
  sample: Signal<bool>,
  disabled: Signal<Option<bool>>,
  pending: Signal<Option<UpdatePlan>>,
  backups: Signal<Vec<(InstalledPackage, String)>>,
  busy: Signal<bool>,
}
enum Action {
  Load,
  Preview(String),
  Apply(UpdatePlan),
  Recovery(bool),
  Rollback(InstalledPackage),
}

impl State {
  fn submit(self, command: Action) {
    if self.busy.get_untracked() {
      return;
    }
    self.busy.set(true);
    self.pending.set(None);
    self.parent.error.set(String::new());
    let host =
      use_context::<crate::extension_access::Host>().and_then(|h| h.session.get_untracked());
    let commands = use_context::<crate::extension_commands::Registry>();
    self.parent.owner.run(|| {
      spawn(async move {
        let work = async {
          let store = open_store().await?;
          // Recovery controls remain reachable if a distributed catalog is damaged.
          let disabled = store.execution_disabled().await?;
          let _ = self.disabled.try_set(Some(disabled));
          match command {
            Action::Load => {
              let _ = self.backups.try_set(store.available_rollbacks().await?);
              let catalog = Catalog::bundled().await?;
              let _ = self.sample.try_set(catalog.channel == "sample");
              let _ = self.entries.try_set(catalog.entries().cloned().collect());
              return Ok(());
            }
            Action::Preview(id) => {
              let plan = Catalog::bundled()
                .await?
                .preview(&store, &id)
                .await
                .map_err(|e| tf!("{id}：{e}", "{id}: {e}"))?;
              let _ = self.pending.try_set(Some(plan));
              return Ok(());
            }
            Action::Apply(plan) => {
              let id = plan.entry.id.clone();
              Catalog::bundled()
                .await?
                .apply(&store, &plan, true)
                .await
                .map_err(|e| tf!("{id}：{e}", "{id}: {e}"))?;
              if let Some(host) = &host {
                host.cancel_package(&id);
              }
            }
            Action::Recovery(on) => {
              store.set_execution_disabled(on).await?;
              if let Some(host) = &host {
                for old in self.parent.packages.try_get().unwrap_or_default() {
                  host.cancel_package(&old.id);
                }
              }
              let _ = self.disabled.try_set(Some(on));
            }
            Action::Rollback(old) => {
              store
                .rollback_release(&old)
                .await
                .map_err(|e| tf!("{}：{e}", "{}: {e}", old.id))?;
              if let Some(host) = &host {
                host.cancel_package(&old.id);
              }
            }
          };
          let installed = store.list().await?;
          let _ = self.backups.try_set(store.available_rollbacks().await?);
          let _ = self.parent.packages.try_set(installed);
          if let Some(commands) = commands {
            commands.refresh();
          }
          crate::extension_themes::refresh();
          Ok::<(), String>(())
        }
        .await;
        if let Err(error) = work {
          let _ = self.parent.error.try_set(error);
        }
        let _ = self.busy.try_set(false);
      })
    });
  }
}

pub(super) fn view_catalog(parent: Panel, dm: Signal<bool>) -> impl IntoElement {
  let state = State {
    parent,
    entries: signal(Vec::new()),
    sample: signal(false),
    disabled: signal(None),
    pending: signal(None),
    backups: signal(Vec::new()),
    busy: signal(false),
  };
  state.submit(Action::Load);
  dynamic(move || {
    let mut content = view()
      .w_full()
      .flex_col()
      .gap_2()
      .test_id("extension-catalog");
    if let Some(disabled) = state.disabled.get() {
      let label = if disabled {
        tr("恢复可执行扩展", "Resume executable extensions")
      } else {
        tr("停用所有可执行扩展", "Disable all executable extensions")
      };
      content = content.child(action("extension-recovery", label, dm, move || {
        state.submit(Action::Recovery(!disabled))
      }));
    }
    let installed = parent.packages.get();
    let heading = if state.sample.get() {
      tr("随版示例目录", "Bundled sample catalog")
    } else {
      tr("精选扩展目录", "Curated extensions")
    };
    content = content.child(text(heading));
    for entry in state.entries.get() {
      let id = entry.id.clone();
      let previous = installed.iter().find(|item| item.id == id);
      let current = previous.is_some_and(|p| {
        p.version == entry.version && p.source == mica_client::extension_packages::Source::Catalog
      });
      let compatible = entry
        .platforms
        .contains(&mica_client::extension_packages::current_platform());
      content = content.child(text(format!(
        "{} · {} · {}",
        entry.name, entry.version, entry.publisher
      )));
      content = content.child(text(
        entry
          .platforms
          .iter()
          .map(|p| format!("{p:?}"))
          .collect::<Vec<_>>()
          .join(" · "),
      ));
      if !entry.permissions.is_empty() {
        content = content.child(text(entry.permissions.join(", ")));
      }
      if compatible && !current {
        let label = if previous.is_some() {
          tr("查看更新", "Review update")
        } else {
          tr("查看安装", "Review installation")
        };
        content = content.child(action(
          &format!("catalog-preview-{id}"),
          label,
          dm,
          move || state.submit(Action::Preview(id.clone())),
        ));
      }
    }
    if let Some(plan) = state.pending.get() {
      let label = if plan.previous_version.is_some() {
        tr("确认更新", "Confirm update")
      } else {
        tr("确认安装", "Confirm install")
      };
      content = content.child(text(format!("{} · {}", plan.entry.id, plan.entry.version)));
      if !plan.added.is_empty() {
        content = content.child(text(format!(
          "{} {}",
          tr("新增能力", "New capabilities"),
          plan.added.join(", ")
        )));
      }
      content = content
        .child(action("catalog-apply", label, dm, move || {
          state.submit(Action::Apply(plan.clone()))
        }))
        .child(action(
          "catalog-cancel",
          tr("取消", "Cancel"),
          dm,
          move || state.pending.set(None),
        ));
    }
    for (old, version) in state.backups.get() {
      content = content
        .child(text(format!("{} · {}", old.id, version)))
        .child(action(
          &format!("catalog-rollback-{}", old.id),
          tr("回滚到上一版", "Roll back to previous version"),
          dm,
          move || state.submit(Action::Rollback(old.clone())),
        ));
    }
    content
  })
}
