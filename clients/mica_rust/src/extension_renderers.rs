//! A visible code cell owns the guest lease, cached reply and request generation.
use crate::i18n::{t, text};
use std::{collections::BTreeMap, rc::Rc};

use crate::{
  block_views::BlockRenderEnv,
  extension_access::Host,
  extension_commands::Registry,
  extension_settings::{action, open_store},
  mica_theme::{palette, tr},
};
use mica_client::{
  extension_packages::{
    access::{
      AccessTarget,
      guest::{GuestCall, GuestInput, GuestOutput},
    },
    current_platform,
  },
  plugins::{
    manifest::ContributionKind,
    wire::{Appearance, Color, RenderRequest, RenderResult, ViewNode},
  },
};
use nsh_core::{element::Position, prelude::*};
use uuid::Uuid;

#[derive(Clone, PartialEq, Eq)]
struct Entry {
  package: String,
  contribution: String,
  installation: Uuid,
  version: String,
}

#[derive(Clone, Copy)]
struct Renderers {
  entries: Signal<BTreeMap<String, Entry>>,
  workspace: Signal<Uuid>,
  document: Signal<Option<Uuid>>,
  revision: Signal<u64>,
  access: Host,
  running: Signal<u8>,
}

// Keep capacity for workspace views and commands when a long page first mounts.
struct RenderSlot(Signal<u8>);
impl Drop for RenderSlot {
  fn drop(&mut self) {
    // The executor can also drop its remaining futures after the engine and
    // therefore the entire host queue have been torn down.
    if nsh_core::element::try_global::<()>().is_some()
      && let Some(n) = self.0.try_get()
    {
      self.0.try_set(n.saturating_sub(1));
    }
  }
}

pub(crate) fn mount(workspace: Signal<Uuid>, document: Signal<Option<Uuid>>) {
  let (Some(registry), Some(access)) = (use_context::<Registry>(), use_context::<Host>()) else {
    return;
  };
  let host = Renderers {
    entries: signal(BTreeMap::new()),
    workspace,
    document,
    revision: registry.revision,
    access,
    running: signal(0),
  };
  provide_context(host);
  let owner = Owner::current();
  effect(move || {
    let rev = host.revision.get();
    owner.run(|| {
      spawn(async move {
        let entries = load().await.unwrap_or_default();
        if host.revision.try_get() == Some(rev) {
          host.entries.set(entries);
        }
      })
    });
  });
}

async fn load() -> Result<BTreeMap<String, Entry>, String> {
  let store = open_store().await?;
  let mut entries = BTreeMap::new();
  if store.execution_disabled().await? {
    return Ok(entries);
  }
  for pkg in store.list().await?.into_iter().filter(|p| p.enabled) {
    let Ok(m) = store.active_manifest(&pkg.id).await else {
      continue;
    };
    for c in m.available_on(current_platform()) {
      if let ContributionKind::Renderer { fence } = &c.kind {
        entries.insert(
          fence.clone(),
          Entry {
            package: pkg.id.clone(),
            contribution: c.id.clone(),
            version: pkg.version.clone(),
            installation: pkg.installation_id,
          },
        );
      }
    }
  }
  Ok(entries)
}

pub(crate) fn block(
  env: &BlockRenderEnv,
  at: Position,
  id: String,
  revision: Signal<u64>,
) -> AnyElement {
  let source_env = env.clone();
  let source_id = id.clone();
  let source: Rc<dyn Fn() -> AnyElement> = Rc::new(move || {
    crate::block_code::render_code_block_view(&source_env, at, source_id.clone(), revision)
      .into_element()
  });
  let Some(host) = use_context::<Renderers>() else {
    return source();
  };
  let bridge = env.bridge.clone();
  let fence_id = id.clone();
  let selected = computed(move || {
    if host.entries.with(BTreeMap::is_empty) {
      return None;
    }
    revision.get();
    let lang = bridge
      .block_by_id(&fence_id)?
      .data
      .get("language")?
      .as_str()?
      .split_whitespace()
      .next()?
      .to_owned();
    host
      .entries
      .with(|entries| entries.get(lang.trim()).cloned().map(|entry| (lang, entry)))
  });
  let env = env.clone();
  dynamic(move || match selected.get() {
    Some((fence, entry)) => preview(
      &env,
      host,
      fence,
      entry,
      id.clone(),
      revision,
      source.clone(),
    ),
    None => source(),
  })
  .into_element()
}

#[derive(Clone, PartialEq, Eq)]
struct Key {
  document: Uuid,
  workspace: Uuid,
  session_generation: u64,
  revision: u64,
  package_revision: u64,
  installation: Uuid,
  version: String,
  width: u32,
  appearance: Appearance,
  theme: Option<String>,
  colors: BTreeMap<String, Color>,
}

fn colors(dark: bool) -> BTreeMap<String, Color> {
  let p = palette(dark);
  [
    ("surface", p.surface_base),
    ("sidebar", p.surface_raised),
    ("overlay", p.surface_overlay),
    ("text", p.text_primary),
    ("text_muted", p.text_muted),
    ("border", p.border_normal),
    ("focus", p.accent),
    ("selection", p.selection_bg),
    ("link", p.link),
    ("quote", p.quote_bar),
    ("code_background", p.code_bg),
    ("success", p.success),
    ("error", p.danger),
  ]
  .into_iter()
  .map(|(key, c)| {
    (
      key.into(),
      Color::try_from(c.to_hsla().to_hex()).expect("sRGB hex"),
    )
  })
  .collect()
}

fn preview(
  env: &BlockRenderEnv,
  host: Renderers,
  fence: String,
  entry: Entry,
  id: String,
  revision: Signal<u64>,
  source: Rc<dyn Fn() -> AnyElement>,
) -> AnyElement {
  let toggle_id = format!("extension-renderer-toggle-{id}");
  let show_source = signal(false);
  let session_generation = signal(0u64);
  effect(move || {
    host.access.session.get();
    session_generation.update(|n| *n = n.wrapping_add(1));
  });
  let retry = signal(0u64);
  let measured_width = signal(0u32);
  let generation = signal(0u64);
  let result: Signal<Option<Result<ViewNode, String>>> = signal(None);
  let cached: Signal<Option<(Key, ViewNode)>> = signal(None);
  let dark = env.dark_mode;
  let bridge = env.bridge.clone();
  effect(move || {
    retry.get();
    let serial = generation.get_untracked().wrapping_add(1);
    generation.set(serial);
    if show_source.get() {
      return;
    }
    let width = measured_width.get();
    let Some(document) = host.document.get() else {
      return;
    };
    if width == 0 {
      return;
    }
    let appearance = if dark.get() {
      Appearance::Dark
    } else {
      Appearance::Light
    };
    let key = Key {
      document,
      workspace: host.workspace.get(),
      session_generation: session_generation.get(),
      revision: revision.get(),
      package_revision: host.revision.get(),
      installation: entry.installation,
      version: entry.version.clone(),
      width,
      appearance,
      theme: crate::extension_themes::identity(),
      colors: colors(dark.get()),
    };
    let Some(session) = host.access.session.get() else {
      result.set(Some(Err(tr("请打开工作区", "Open a workspace").into())));
      return;
    };
    if let Some((previous, view)) = cached.get_untracked()
      && previous == key
    {
      result.set(Some(Ok(view)));
      return;
    }
    result.set(None);
    let Some(block) = bridge.block_by_id(&id) else {
      return;
    };
    let n = host.running.get_untracked();
    if n >= 2 {
      host.running.get();
      return;
    }
    host.running.set(n + 1);
    let slot = RenderSlot(host.running);
    let mount = match session.open_view() {
      Ok(v) => v,
      Err(error) => {
        result.set(Some(Err(error)));
        return;
      }
    };
    let lease = mount.id();
    cleanup(move || drop(mount));
    #[cfg(all(test, target_os = "windows"))]
    let trace_id = id.clone();
    #[cfg(all(test, target_os = "windows"))]
    let structure_revision = bridge.structure_rev_signal().get_untracked();
    let entry = entry.clone();
    let request = RenderRequest {
      fence: fence.clone(),
      source: block.text,
      width_px: width,
      appearance,
      colors: key.colors.clone(),
    };
    let target = AccessTarget::workspace(host.workspace.get());
    spawn(async move {
      let _slot = slot;
      let mut overloaded = false;
      let read = async {
        let store = open_store().await?;
        #[cfg(all(test, target_os = "windows"))]
        tests::record(&trace_id, &request.source, structure_revision);
        let reply = session
          .run_guest(
            &store,
            GuestCall {
              package: &entry.package,
              contribution: &entry.contribution,
              view: Some(lease),
              target: &target,
              input: GuestInput::Render(request),
            },
          )
          .await
          .inspect_err(|err| {
            overloaded = crate::i18n::is_message(
              err,
              mica_client::extension_packages::access::guest::WORKER_BUSY,
            );
          })?;
        match session.take_guest_result(reply)? {
          GuestOutput::Render(RenderResult::View { root }) => Ok(root.as_node().clone()),
          GuestOutput::Render(RenderResult::Error { message }) => Err(message),
          _ => Err(t!("扩展返回了错误的结果类型").into()),
        }
      }
      .await;
      #[cfg(all(test, target_os = "windows"))]
      let read = if tests::delay_delivery(&trace_id, || {
        result.set(Some(Err("测试已挂起时间线回送".into())));
      })
      .await
      {
        Err(t!("测试检测到已失效的回送").into())
      } else {
        read
      };
      if generation.try_get() != Some(serial)
        || measured_width.try_get() != Some(key.width)
        || dark.try_get() != Some(key.appearance == Appearance::Dark)
        || crate::extension_themes::identity() != key.theme
        || revision.try_get() != Some(key.revision)
        || host.revision.try_get() != Some(key.package_revision)
        || host.workspace.try_get() != Some(key.workspace)
        || host.document.try_get() != Some(Some(key.document))
        || session_generation.try_get() != Some(key.session_generation)
      {
        return;
      }
      if overloaded {
        drop(set_timeout(
          std::time::Duration::from_millis(100),
          move || {
            if generation.try_get() == Some(serial) {
              retry.update(|v| *v = v.wrapping_add(1));
            }
          },
        ));
        return;
      }
      if let Ok(root) = &read {
        cached.set(Some((key, root.clone())));
      }
      result.set(Some(read));
    });
  });
  view()
    .w_full()
    .test_id("extension-renderer-cell")
    .on_layout(move |bounds: &Bounds<Points>| {
      let w = bounds.size.width.0.round().max(0.0) as u32;
      if measured_width.get_untracked() != w {
        measured_width.set(w);
      }
    })
    .child(dynamic(move || {
      action(
        &toggle_id,
        if show_source.get() {
          tr("查看预览", "Preview")
        } else {
          tr("编辑源码", "Edit source")
        },
        dark,
        move || show_source.update(|v| *v = !*v),
      )
      .into_element()
    }))
    .child(dynamic(move || {
      if show_source.get() {
        return source();
      }
      match result.get() {
        Some(Ok(root)) => crate::extension_components::render(root, dark, None),
        Some(Err(error)) => text(error)
          .text_color(move || palette(dark.get()).danger)
          .into_element(),
        None => text(tr("正在生成预览…", "Rendering preview…"))
          .text_color(move || palette(dark.get()).text_muted)
          .into_element(),
      }
    }))
    .into_element()
}

#[cfg(all(test, target_os = "windows"))]
mod tests;
