//! Device-scoped package management. The registry owns validation and durable changes.
#[path = "extension_catalog.rs"]
mod catalog;

use crate::i18n::{text, tf, ui};
use mica_client::extension_packages::{InstalledPackage, MAX_PACKAGE_BYTES, PackageStore};
use nsh_base::button;
use nsh_core::prelude::*;

use crate::mica_theme::{palette, tr};

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_package(reader: impl std::io::Read) -> Result<String, String> {
  use std::io::Read;
  let mut bytes = Vec::new();
  reader
    .take(MAX_PACKAGE_BYTES as u64 + 1)
    .read_to_end(&mut bytes)
    .map_err(|e| e.to_string())?;
  if bytes.len() > MAX_PACKAGE_BYTES {
    return Err(tf!(
      "文件超过 {MAX_PACKAGE_BYTES} 字节上限",
      "The file is over the {MAX_PACKAGE_BYTES}-byte limit"
    ));
  }
  String::from_utf8(bytes).map_err(|e| e.to_string())
}

async fn pick_package() -> Result<Option<String>, String> {
  #[cfg(target_os = "android")]
  {
    crate::android::pick_extension_file().await
  }
  #[cfg(target_arch = "wasm32")]
  {
    let files = mica_client::web_runtime::web_pick_files_with_limit(
      ".micaext",
      false,
      Some(MAX_PACKAGE_BYTES),
    )
    .await?;
    files
      .into_iter()
      .next()
      .map(|(_, bytes)| String::from_utf8(bytes).map_err(|e| e.to_string()))
      .transpose()
  }
  #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
  {
    let Some(path) = crate::transfer::pick_import_files("Mica extension", &["micaext"], false)
      .await?
      .into_iter()
      .next()
    else {
      return Ok(None);
    };
    crate::net::run_blocking(move || {
      let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
      read_package(file).map(Some)
    })
    .await
  }
}

enum Operation {
  Refresh,
  Install,
  #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
  LoadDirectory,
  SetEnabled(String, bool),
  Uninstall(String, bool),
}

pub(crate) async fn open_store() -> Result<PackageStore, String> {
  #[cfg(target_os = "android")]
  {
    PackageStore::open_at(&crate::android::profile_dir()?).await
  }
  #[cfg(not(target_os = "android"))]
  {
    PackageStore::open().await
  }
}

async fn run(operation: Operation) -> Result<Vec<InstalledPackage>, String> {
  // Open the picker before an asynchronous store operation to preserve the
  // browser's user activation for file selection.
  let package = if matches!(operation, Operation::Install) {
    pick_package().await?
  } else {
    None
  };
  let store = open_store().await?;
  match operation {
    Operation::Refresh => {}
    Operation::Install => {
      if let Some(data) = package {
        store.install(&data).await?;
      }
    }
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    Operation::LoadDirectory => {
      if let Some(path) = crate::transfer::pick_import_folder().await? {
        store.install_directory(&path).await?;
      }
    }
    Operation::SetEnabled(id, enabled) => store.set_enabled(&id, enabled).await?,
    Operation::Uninstall(id, clear_settings) => store.uninstall(&id, clear_settings).await?,
  }
  store.list().await
}

#[derive(Clone, Copy)]
struct Panel {
  owner: Owner,
  packages: Signal<Vec<InstalledPackage>>,
  busy: Signal<bool>,
  error: Signal<String>,
  confirm: Signal<Option<String>>,
}

impl Panel {
  fn action(
    self,
    id: &str,
    label: &'static str,
    dm: Signal<bool>,
    on_press: impl Fn() + 'static,
  ) -> impl IntoElement {
    action_when_idle(id, label, dm, move || self.busy.get(), on_press)
  }

  fn submit(self, operation: Operation) {
    if self.busy.get_untracked() {
      return;
    }
    let access =
      use_context::<crate::extension_access::Host>().and_then(|host| host.session.get_untracked());
    if let Some(session) = &access {
      match &operation {
        Operation::SetEnabled(id, false) | Operation::Uninstall(id, _) => {
          session.cancel_package(id)
        }
        _ => {}
      }
    }
    let commands = use_context::<crate::extension_commands::Registry>();
    let refresh_themes = !matches!(&operation, Operation::Refresh);
    self.busy.set(true);
    self.error.set(String::new());
    self.confirm.set(None);
    // Confirmation buttons disappear as soon as a mutation starts. Keep its
    // task alive until the enclosing settings panel closes.
    self.owner.run(|| {
      spawn(async move {
        match run(operation).await {
          Ok(list) => {
            if refresh_themes && let Some(commands) = commands {
              commands.refresh();
            }
            if refresh_themes {
              crate::extension_themes::refresh();
            }
            if let Some(session) = &access
              && let Some(old) = self.packages.try_get()
            {
              for previous in old {
                if list
                  .iter()
                  .all(|now| now.installation_id != previous.installation_id)
                {
                  session.cancel_package(&previous.id);
                }
              }
            }
            let _ = self.packages.try_set(list);
          }
          Err(error) => {
            let _ = self.error.try_set(error);
          }
        }
        let _ = self.busy.try_set(false);
      });
    });
  }
}

pub(crate) fn action(
  id: &str,
  label: &'static str,
  dm: Signal<bool>,
  on_press: impl Fn() + 'static,
) -> impl IntoElement {
  action_when_idle(id, label, dm, || false, on_press)
}

fn action_when_idle(
  id: &str,
  label: &'static str,
  dm: Signal<bool>,
  busy: impl Fn() -> bool + Copy + 'static,
  on_press: impl Fn() + 'static,
) -> impl IntoElement {
  button()
    .disabled(busy)
    .test_id(id)
    .accessibility_label(ui(label))
    .px_3()
    .py_1()
    .rounded(px(6.0))
    .border_1()
    .border_color(move || palette(dm.get()).border_normal)
    .on_press(on_press)
    .child(text(label).text_color(move || {
      let colors = palette(dm.get());
      if busy() {
        colors.text_muted
      } else {
        colors.text_primary
      }
    }))
}

pub(crate) fn panel(dm: Signal<bool>, allow_local: bool) -> impl IntoElement {
  let panel = Panel {
    owner: Owner::current(),
    packages: signal(Vec::new()),
    busy: signal(false),
    error: signal(String::new()),
    confirm: signal(None),
  };
  panel.submit(Operation::Refresh);
  let controls = view().flex_col().gap_2().child(panel.action(
    "extension-import",
    tr("导入扩展包", "Import extension package"),
    dm,
    move || panel.submit(Operation::Install),
  ));
  #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
  let controls = if allow_local {
    controls.child(panel.action(
      "extension-load-directory",
      tr("开发：加载本地目录", "Development: load directory"),
      dm,
      move || panel.submit(Operation::LoadDirectory),
    ))
  } else {
    controls
  };
  #[cfg(any(target_arch = "wasm32", target_os = "android"))]
  let _ = allow_local;

  view()
    .test_id("extension-manager")
    .w_full()
    .flex_col()
    .gap_3()
    .child(controls)
    .child(catalog::view_catalog(panel, dm))
    .child(when(
      move || panel.busy.get(),
      move || text(tr("处理中…", "Working…")),
    ))
    .child(when(
      move || !panel.error.get().is_empty(),
      move || text(move || panel.error.get()).text_color(move || palette(dm.get()).danger),
    ))
    .child(dynamic(move || {
      let list = panel.packages.get();
      let mut rows = view().w_full().flex_col().gap_2();
      if list.is_empty() && !panel.busy.get() && panel.error.get().is_empty() {
        rows = rows.child(
          text(tr("尚未安装扩展", "No extensions installed"))
            .text_color(palette(dm.get()).text_muted),
        );
      }
      for item in list {
        let id = item.id.clone();
        let target = id.clone();
        let remove = id.clone();
        let title = format!("{} · {}", item.name, item.version);
        let available = if item.contributions.is_empty() {
          tr(
            "本平台暂无可用贡献",
            "No contributions available on this platform",
          )
          .to_owned()
        } else {
          item.contributions.join(", ")
        };
        let status = if item.enabled {
          tr("已启用", "Enabled")
        } else {
          tr("已停用", "Disabled")
        };
        use mica_client::extension_packages::Source;
        let source = match item.source {
          Source::LocalPackage => tr("本地安装包", "Local package").to_owned(),
          Source::DevelopmentDirectory => tr("开发目录", "Development directory").to_owned(),
          Source::Catalog => format!(
            "{} · {}",
            tr("签名目录", "Signed catalog"),
            item.publisher.as_deref().unwrap_or_default()
          ),
        };
        let toggle = if item.enabled {
          tr("停用", "Disable")
        } else {
          tr("启用", "Enable")
        };
        let mut row = view()
          .test_id(&format!("extension-{id}"))
          .flex_col()
          .gap_1()
          .p_3()
          .rounded(px(8.0))
          .bg(palette(dm.get()).surface_raised)
          .child(text(title).text_color(palette(dm.get()).text_primary))
          .child(text(format!("{id} · {status}")).text_color(palette(dm.get()).text_muted))
          .child(text(source).text_color(palette(dm.get()).text_muted))
          .child(text(available).text_color(palette(dm.get()).text_muted));
        row = row.child(
          panel.action(&format!("extension-toggle-{id}"), toggle, dm, move || {
            panel.submit(Operation::SetEnabled(target.clone(), !item.enabled))
          }),
        );
        if item.enabled {
          row = row
            .child(crate::extension_settings_fields::panel(item.clone(), dm))
            .child(crate::extension_access::controls(item, dm));
        }
        if panel.confirm.get().as_deref() == Some(&id) {
          let keep = id.clone();
          row = row
            .child(panel.action(
              "extension-uninstall-keep",
              tr("卸载并保留设置", "Uninstall and keep settings"),
              dm,
              move || panel.submit(Operation::Uninstall(keep.clone(), false)),
            ))
            .child(panel.action(
              "extension-uninstall-clear",
              tr("卸载并清除设置", "Uninstall and clear settings"),
              dm,
              move || panel.submit(Operation::Uninstall(remove.clone(), true)),
            ))
            .child(panel.action(
              "extension-uninstall-cancel",
              tr("取消", "Cancel"),
              dm,
              move || panel.confirm.set(None),
            ));
        } else {
          row = row.child(panel.action(
            &format!("extension-remove-{id}"),
            tr("卸载", "Uninstall"),
            dm,
            move || panel.confirm.set(Some(remove.clone())),
          ));
        }
        rows = rows.child(row);
      }
      rows
    }))
}
