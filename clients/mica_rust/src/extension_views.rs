//! Installed views share the workspace's account identity, document navigator and UI lifetime.
mod command_navigation;
use crate::i18n::{text, tf};
pub(crate) use command_navigation::{CreationTreeRevision, mount_creation_replay};
mod pane;
use crate::{
  extension_access::Host, extension_components::control, extension_settings::open_store,
  mica_theme::tr,
};
use mica_client::{
  PageTreeModel,
  extension_packages::current_platform,
  net::CloudConnector,
  plugins::manifest::{ContributionKind, Placement},
  storage::VaultStore,
};
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};
use std::{cell::RefCell, rc::Rc};
use uuid::Uuid;

pub(crate) const MODE: u8 = 3;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Id {
  package: String,
  contribution: String,
}

#[derive(Clone, PartialEq, Eq)]
struct Entry {
  id: Id,
  label: String,
  install: Uuid,
  placement: Placement,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Routes {
  tabs: Vec<Id>,
  selected: Option<Id>,
  sidebar: Option<Id>,
}

#[derive(Clone)]
pub(crate) struct Views {
  revision: Signal<u64>,
  entries: Signal<Vec<Entry>>,
  routes: Signal<Routes>,
  scope: Signal<String>,
  mode: Signal<u8>,
  workspace: Signal<Uuid>,
  origin: Signal<String>,
  vault: Rc<VaultStore>,
  access: Host,
  commands: crate::extension_commands::Registry,
  tree: Rc<RefCell<PageTreeModel>>,
  cloud: Rc<RefCell<CloudConnector>>,
  open: Rc<dyn Fn(Uuid, String)>,
}

impl Views {
  fn change(&self, f: impl FnOnce(&mut Routes)) {
    let mut routes = self.routes.get_untracked();
    f(&mut routes);
    if let Ok(value) = serde_json::to_string(&routes) {
      let _ = self.vault.set_pref(&self.scope.get_untracked(), &value);
    }
    self.routes.set(routes);
  }
  fn activate(&self, id: Id, placement: Placement) {
    self.change(|r| match placement {
      Placement::Sidebar => {
        r.sidebar = if r.sidebar.as_ref() == Some(&id) {
          None
        } else {
          Some(id)
        };
      }
      Placement::Tab => {
        if !r.tabs.contains(&id) {
          r.tabs.push(id.clone());
        }
        r.selected = Some(id);
      }
    });
    if placement == Placement::Tab {
      self.mode.set(MODE);
    }
  }
  fn close(&self, id: &Id) {
    self.change(|r| {
      r.tabs.retain(|other| other != id);
      if r.selected.as_ref() == Some(id) {
        r.selected = r.tabs.last().cloned();
      }
    });
    if self.routes.get_untracked().selected.is_none() && self.mode.get_untracked() == MODE {
      self.mode.set(crate::MODE_DOC);
    }
  }
}

pub(crate) fn mount(
  mode: Signal<u8>,
  workspace: Signal<Uuid>,
  origin: Signal<String>,
  vault: Rc<VaultStore>,
  tree: Rc<RefCell<PageTreeModel>>,
  cloud: Rc<RefCell<CloudConnector>>,
  open: Rc<dyn Fn(Uuid, String)>,
) {
  let Some(access) = use_context::<Host>() else {
    return;
  };
  let Some(catalog) = use_context::<crate::extension_commands::Registry>() else {
    return;
  };
  let views = Views {
    revision: catalog.revision,
    entries: signal(Vec::new()),
    routes: signal(Routes::default()),
    scope: signal(String::new()),
    mode,
    workspace,
    origin,
    vault,
    access,
    commands: catalog,
    tree,
    cloud,
    open,
  };
  provide_context(views.clone());
  // Declarative commands on every platform resolve the current page through this tree.
  if !cfg!(target_os = "windows") {
    return;
  }
  let h = views.clone();
  effect(move || {
    let scope = format!("plugin-views:{}:{}", origin.get(), workspace.get());
    let routes = h
      .vault
      .get_pref(&scope)
      .and_then(|s| serde_json::from_str::<Routes>(&s).ok())
      .unwrap_or_default();
    if routes.selected.is_some()
      && h.vault.get_pref(&format!("{scope}:active")).as_deref() == Some("1")
    {
      mode.set(MODE);
    } else if mode.get_untracked() == MODE {
      mode.set(crate::MODE_DOC);
    }
    h.routes.set(routes);
    h.scope.set(scope);
  });
  let h = views.clone();
  effect(move || {
    let scope = h.scope.get();
    if !scope.is_empty() {
      let _ = h.vault.set_pref(
        &format!("{scope}:active"),
        if mode.get() == MODE { "1" } else { "0" },
      );
    }
  });
  let owner = Owner::current();
  effect(move || {
    let revision = views.revision.get();
    let h = views.clone();
    h.entries.set(Vec::new());
    owner.run(move || {
      spawn(async move {
        let loaded = entries().await;
        if h.revision.try_get() == Some(revision)
          && let Ok(items) = loaded
        {
          h.entries.set(items);
        }
      })
    });
  });
}

async fn entries() -> Result<Vec<Entry>, String> {
  let store = open_store().await?;
  if store.execution_disabled().await? {
    return Ok(Vec::new());
  }
  let mut items = Vec::new();
  for pkg in store.list().await?.into_iter().filter(|p| p.enabled) {
    let Ok(manifest) = store.active_manifest(&pkg.id).await else {
      continue;
    };
    for c in manifest.available_on(current_platform()) {
      if let ContributionKind::View { placement } = c.kind {
        items.push(Entry {
          id: Id {
            package: pkg.id.clone(),
            contribution: c.id.clone(),
          },
          label: format!("{} · {}", pkg.name, c.id),
          install: pkg.installation_id,
          placement,
        });
      }
    }
  }
  Ok(items)
}

pub(crate) fn close_current(host: Option<&Views>) -> bool {
  let Some(host) = host else {
    return false;
  };
  if host.mode.get_untracked() != MODE {
    return false;
  };
  if let Some(id) = host.routes.get_untracked().selected {
    host.close(&id);
  }
  true
}

/// Traverse the same combined ordering displayed by the title strip.
/// A returned index is a document tab. Plugin tabs activate here.
pub(crate) fn cycle(
  host: Option<&Views>,
  docs: usize,
  current: usize,
  back: bool,
) -> Option<usize> {
  let routes = host.map(|h| h.routes.get_untracked()).unwrap_or_default();
  let total = docs + routes.tabs.len();
  if total <= 1 {
    return None;
  }
  let selected = if host.is_some_and(|h| h.mode.get_untracked() == MODE) {
    routes
      .selected
      .as_ref()
      .and_then(|id| routes.tabs.iter().position(|v| v == id))
      .map(|n| n + docs)
  } else {
    None
  };
  let at = selected.unwrap_or(current.min(docs.saturating_sub(1)));
  let next = if back {
    (at + total - 1) % total
  } else {
    (at + 1) % total
  };
  if next < docs {
    return Some(next);
  }
  if let Some(host) = host {
    host.activate(routes.tabs[next - docs].clone(), Placement::Tab);
  }
  None
}

/// Discover installed contributions from the workspace sidebar.
pub(crate) fn sidebar(dm: Signal<bool>) -> impl IntoElement {
  let Some(host) = use_context::<Views>() else {
    return view().into_element();
  };
  dynamic(move || {
    let mut menu = view().flex_col().w_full();
    for item in host.entries.get() {
      let h = host.clone();
      let entry = item.clone();
      menu = menu.child(crate::extension_components::named_control(
        &format!(
          "extension-view-{}-{}",
          item.id.package, item.id.contribution
        ),
        item.label,
        dm,
        move || h.activate(entry.id.clone(), entry.placement),
      ));
    }
    if let Some(id) = host.routes.get().sidebar
      && let Some(item) = host
        .entries
        .get()
        .into_iter()
        .find(|e| e.id == id && e.placement == Placement::Sidebar)
    {
      menu = menu.child(
        scroll()
          .max_h(px(300.))
          .child(pane::render(host.clone(), item, dm)),
      );
    }
    menu
  })
  .into_element()
}

pub(crate) fn tab_strip(dm: Signal<bool>) -> impl IntoElement {
  let Some(host) = use_context::<Views>() else {
    return view().into_element();
  };
  dynamic(move || {
    let mut row = view().flex_row().gap_1();
    let entries = host.entries.get();
    let routes = host.routes.get();
    for id in routes.tabs {
      let h = host.clone();
      let tab = id.clone();
      let title = entries
        .iter()
        .find(|e| e.id == id)
        .map_or_else(|| id.contribution.clone(), |e| e.label.clone());
      let selected = routes.selected.as_ref() == Some(&id) && host.mode.get() == MODE;
      let mut slot = view().flex_row().items_center();
      if selected {
        slot = slot.bg(crate::mica_theme::palette(dm.get()).surface_base);
      }
      let close = host.clone();
      row = row.child(
        slot
          .child(control(title, dm, move || {
            h.activate(tab.clone(), Placement::Tab)
          }))
          .child(
            nsh_base::button()
              .accessibility_label(tf!("关闭 {}", "Close {}", id.contribution))
              .on_press(move || close.close(&id))
              .child(text("×")),
          ),
      );
    }
    row
  })
  .into_element()
}

pub(crate) fn body(dm: Signal<bool>) -> impl IntoElement {
  let Some(host) = use_context::<Views>() else {
    return view().into_element();
  };
  dynamic(move || {
    if host.mode.get() != MODE {
      return view().into_element();
    }
    let Some(id) = host.routes.get().selected else {
      return view().into_element();
    };
    if let Some(entry) = host
      .entries
      .get()
      .into_iter()
      .find(|e| e.id == id && e.placement == Placement::Tab)
    {
      return scroll()
        .absolute()
        .inset_0()
        .child(pane::render(host.clone(), entry, dm))
        .into_element();
    }
    let h = host.clone();
    view()
      .child(text(tr(
        "此插件视图不可用",
        "This extension view is unavailable",
      )))
      .child(control(
        tr("关闭标签", "Close tab").to_string(),
        dm,
        move || h.close(&id),
      ))
      .into_element()
  })
  .into_element()
}
