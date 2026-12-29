mod workflow;
use crate::i18n::{t, text, tf, ui};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

use mica_client::{
  extension_packages::{
    InstalledPackage,
    access::{FolderScope, Invocation, SessionAccess},
    current_platform,
  },
  plugins::{
    manifest::{ContributionKind, Entrypoint, Permission},
    template::Template,
  },
  storage::VaultStore,
};
use mica_editor::{EditorCommand, insertion_target::InsertionTarget};
use nsh_base::{button, input};
use nsh_core::{
  SubmitBehavior,
  element::{KeyOptions, on_key_with},
  geometry::{Bounds, Points, px},
  keymap::When,
  prelude::*,
};
use uuid::Uuid;

use crate::{
  editor_bridge::MicaDocumentBridge,
  extension_access::Host,
  extension_settings::{action, open_store},
  mica_theme::{palette, tr},
};

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Command {
  package: String,
  install: Uuid,
  id: String,
  label: String,
  entries: Vec<Entrypoint>,
  path: Option<String>,
  permissions: std::collections::BTreeSet<Permission>,
  editor_scopes: Vec<FolderScope>,
}

impl Command {
  pub(crate) fn key(&self) -> String {
    format!("{}/{}", self.package, self.id)
  }

  pub(crate) fn label(&self) -> &str {
    &self.label
  }

  pub(crate) fn package(&self) -> &str {
    &self.package
  }
}

type ViewAction = Rc<dyn Fn(&str, &str) -> Result<(), String>>;

#[derive(Clone, Copy)]
pub(crate) struct Registry {
  pub(crate) modal_open: Signal<bool>,
  editor: Signal<Option<(Uuid, ViewAction)>>,
  access: Host,
  writable: Signal<bool>,
  workspace: Signal<Uuid>,
  mode: Signal<u8>,
  document: Signal<Option<Uuid>>,
  pub(crate) revision: Signal<u64>,
  commands: Signal<Vec<Command>>,
  bindings: Signal<BTreeMap<u8, String>>,
}

#[derive(Clone)]
struct BindingVault(Rc<VaultStore>);

impl Registry {
  pub(crate) fn run_from_view(
    &self,
    package: &str,
    command: &str,
    has_editor_target: bool,
  ) -> Result<(), String> {
    if !has_editor_target {
      return Err(t!("请先打开要编辑的页面").into());
    }
    let (_, run) = self
      .editor
      .get_untracked()
      .ok_or(t!("请先打开要编辑的页面"))?;
    run(package, command)
  }
  pub(crate) fn refresh(self) {
    self.revision.update(|v| *v = v.wrapping_add(1));
  }

  fn bind(self, command: &Command, slot: Option<u8>) -> Result<(), String> {
    let key = command.key();
    let mut bindings = self.bindings.get_untracked();
    if let Some(n) = slot
      && bindings.get(&n).is_some_and(|other| other != &key)
    {
      return Err(tf!(
        "快捷键 {n} 已分配给其他命令",
        "Shortcut {n} is already used by another command"
      ));
    }
    bindings.retain(|_, v| v != &key);
    if let Some(n) = slot {
      bindings.insert(n, key);
    }
    let vault = use_context::<BindingVault>().ok_or(t!("设备设置已关闭"))?;
    vault.0.set_pref(
      "extensionCommandShortcuts",
      &serde_json::to_string(&bindings).map_err(|e| e.to_string())?,
    )?;
    self.bindings.set(bindings);
    Ok(())
  }
}

pub(crate) fn mount(
  vault: Rc<VaultStore>,
  workspaces: Signal<Vec<crate::WorkspaceEntry>>,
  origin: Signal<String>,
  workspace: Signal<Uuid>,
  mode: Signal<u8>,
  document: Signal<Option<Uuid>>,
) {
  let Some(access) = use_context::<Host>() else {
    return;
  };
  let writable = signal(false);
  effect(move || {
    let current = workspace.get();
    let account = origin.get();
    writable.set(
      workspaces
        .get()
        .iter()
        .any(|entry| entry.id == current && entry.origin == account && entry.can_write_documents),
    );
  });
  let registry = Registry {
    writable,
    modal_open: signal(false),
    editor: signal_with(None, SignalEquals::Never),
    access,
    workspace,
    mode,
    document,
    revision: signal(0),
    commands: signal(Vec::new()),
    bindings: signal(
      vault
        .get_pref("extensionCommandShortcuts")
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default(),
    ),
  };
  provide_context(registry);
  provide_context(BindingVault(vault));
  let owner = Owner::current();
  let generation = signal(0u64);
  effect(move || {
    let _ = registry.revision.get();
    let session = access.session.get();
    let next = generation.get_untracked().wrapping_add(1);
    generation.set(next);
    registry.commands.set(Vec::new());
    if let Some(session) = session {
      owner.run(|| {
        spawn(async move {
          let result = load_commands(&session).await;
          if generation.try_get() == Some(next) {
            registry.commands.set(result.unwrap_or_default());
          }
        })
      });
    }
  });
}

async fn load_commands(session: &SessionAccess) -> Result<Vec<Command>, String> {
  let store = open_store().await?;
  let mut result = Vec::new();
  for package in store.list().await?.into_iter().filter(|p| p.enabled) {
    let manifest = store.active_manifest(&package.id).await?;
    let grants = session.grants(&store, &package.id).await?;
    for c in manifest.available_on(current_platform()) {
      if let ContributionKind::Command {
        entrypoints,
        template,
      } = &c.kind
      {
        let permissions: std::collections::BTreeSet<_> = grants
          .iter()
          .filter(|g| g.contribution == c.id)
          .map(|g| g.permission)
          .collect();
        if (template.is_some() && !permissions.contains(&Permission::EditorInsert))
          || (template.is_none() && !c.permissions.is_subset(&permissions))
        {
          continue;
        }
        result.push(Command {
          package: package.id.clone(),
          install: package.installation_id,
          id: c.id.clone(),
          label: format!("{} · {}", manifest.name, c.id),
          entries: entrypoints.clone(),
          path: template.clone(),
          editor_scopes: grants
            .iter()
            .filter(|grant| {
              grant.contribution == c.id
                && matches!(
                  grant.permission,
                  Permission::EditorInsert
                    | Permission::EditorReplace
                    | Permission::EditorSelectionRead
                    | Permission::EditorPageRead
                )
            })
            .map(|grant| grant.scope)
            .filter(|scope| *scope != FolderScope::Workspace)
            .collect(),
          permissions,
        });
      }
    }
  }
  result.sort_by_key(|c| c.key());
  Ok(result)
}

struct Form {
  host: crate::extension_views::Views,
  cmd: Command,
  template: Template,
  invocation: RefCell<Option<Invocation>>,
  session: SessionAccess,
  target: InsertionTarget,
  workspace: Uuid,
  document: Uuid,
}

#[derive(Clone, Copy)]
pub(crate) struct Commands {
  registry: Option<Registry>,
  owner: Owner,
  generation: Signal<u64>,
  palette: Signal<bool>,
  message: Signal<String>,
  form: Signal<Option<Rc<Form>>>,
}

impl Commands {
  pub(crate) fn new(bridge: &Rc<MicaDocumentBridge>) -> Self {
    let this = Self {
      registry: use_context::<Registry>(),
      owner: Owner::current(),
      generation: signal(0),
      palette: signal(false),
      message: signal(String::new()),
      form: signal_with(None, SignalEquals::Never),
    };
    provide_context(this);
    if let Some(r) = this.registry {
      let editor_id = Uuid::new_v4();
      let view_bridge = bridge.clone();
      r.editor.set(Some((
        editor_id,
        Rc::new(move |pkg, id| {
          let cmd = this
            .matching(Entrypoint::View, "", &view_bridge)
            .into_iter()
            .find(|c| c.package == pkg && c.id == id)
            .ok_or(t!("命令未授权或不适用于当前视图"))?;
          this.start(&view_bridge, cmd, None);
          Ok(())
        }),
      )));
      cleanup(move || {
        if r
          .editor
          .try_get()
          .flatten()
          .is_some_and(|(id, _)| id == editor_id)
        {
          let _ = r.editor.try_set(None);
        }
      });
      let br = bridge.clone();
      on_key_with(
        "mod+shift+p",
        KeyOptions {
          when: When::Always,
          ..Default::default()
        },
        move |_| {
          // The list refreshes asynchronously when switching notes or granting a command.
          // Open the reactive palette immediately and let its rows follow that refresh.
          if this.editable(&br) {
            this.open_palette();
          }
        },
      );
      for n in 1u8..=9 {
        let br = bridge.clone();
        on_key_with(
          &format!("mod+alt+shift+{n}"),
          KeyOptions {
            when: When::Always,
            ..Default::default()
          },
          move |_| {
            if let Some(key) = r.bindings.get_untracked().get(&n)
              && let Some(c) = this
                .matching(Entrypoint::Palette, "", &br)
                .into_iter()
                .find(|c| &c.key() == key)
            {
              this.start(&br, c, None);
            }
          },
        );
      }
      effect(move || {
        let _ = r.access.session.get();
        let available = r.commands.get();
        let writable = r.writable.get();
        if this
          .form
          .get_untracked()
          .is_some_and(|f| !writable || !available.contains(&f.cmd))
        {
          this.dismiss();
        }
      });
    }
    this
  }

  fn dismiss(self) {
    self.generation.update(|v| *v = v.wrapping_add(1));
    self.message.set(String::new());
    self.form.set(None);
    self.palette.set(false);
  }
  /// Restore body focus after the command control has been detached on the UI tick.
  fn restore_focus(self, bridge: &Rc<MicaDocumentBridge>) {
    let Some(registry) = self.registry else {
      return;
    };
    let document = registry.document.get_untracked();
    let generation = self.generation.get_untracked();
    let bridge = bridge.clone();
    bridge.request_focus();
    self.owner.run(|| {
      spawn(async move {
        timer(std::time::Duration::ZERO).await;
        if registry.document.try_get() == Some(document)
          && self.generation.try_get() == Some(generation)
          && registry.modal_open.try_get() == Some(false)
          && bridge.reading_mode().try_get() == Some(false)
          && registry.mode.try_get() == Some(crate::MODE_DOC)
        {
          bridge.request_focus();
        }
      })
    });
  }

  pub(crate) fn open_palette(self) {
    self.dismiss();
    self.palette.set(true);
  }
  fn editable(self, br: &MicaDocumentBridge) -> bool {
    self.registry.is_some_and(|r| {
      r.writable.get()
        && !r.modal_open.get()
        && r.document.get().is_some()
        && r.mode.get() == crate::MODE_DOC
    }) && !br.reading_mode().get()
      && br.title_selection_start().get().is_none()
      && br.selection().is_some_and(|sel| {
        br.block_at(sel.focus_pos().node)
          .is_some_and(|b| InsertionTarget::capture(b, &sel, None).is_some())
      })
  }

  pub(crate) fn matching(
    self,
    entry: Entrypoint,
    q: &str,
    br: &MicaDocumentBridge,
  ) -> Vec<Command> {
    let Some(r) = self.registry else {
      return Vec::new();
    };
    if !self.editable(br) {
      return Vec::new();
    }
    let q = q.to_lowercase();
    let host = self.owner.run(use_context::<crate::extension_views::Views>);
    let target = || {
      let crate::extension_views::CreationTreeRevision(revision) = self
        .owner
        .run(use_context::<crate::extension_views::CreationTreeRevision>)?;
      revision.get();
      host.as_ref()?.command_target(r.document.get()?).ok()
    };
    r.commands
      .get()
      .into_iter()
      .filter(|c| {
        c.entries.contains(&entry)
          && (c.editor_scopes.is_empty()
            || target().is_some_and(|t| c.editor_scopes.iter().all(|s| t.includes_scope(*s))))
          && (c.label.to_lowercase().contains(&q) || c.package.contains(&q))
      })
      .collect()
  }

  pub(crate) fn start(self, br: &Rc<MicaDocumentBridge>, cmd: Command, slash: Option<String>) {
    let Some(r) = self.registry else {
      return;
    };
    if !self.editable(br) || !r.commands.get_untracked().contains(&cmd) {
      return;
    }
    let Some(session) = r.access.session.get_untracked() else {
      return;
    };
    let Some(document) = r.document.get_untracked() else {
      return;
    };
    let workspace = r.workspace.get_untracked();
    let Some(path) = cmd.path.clone() else {
      self.dismiss();
      workflow::start(self, br.clone(), cmd, session, document, workspace, slash);
      return;
    };
    let Some(target) = br.selection().and_then(|sel| {
      InsertionTarget::capture(br.block_at(sel.focus_pos().node)?, &sel, slash.as_deref())
    }) else {
      return;
    };
    self.dismiss();
    let Some(host) = self.owner.run(use_context::<crate::extension_views::Views>) else {
      br.set_status_flash(t!("当前页面的工作区已关闭"));
      return;
    };
    let generation = self.generation.get_untracked();
    let br = br.clone();
    self.owner.run(|| {
      spawn(async move {
        let prepared = async {
          let store = open_store().await?;
          let invocation = session
            .begin(
              &store,
              &cmd.package,
              &cmd.id,
              Permission::EditorInsert,
              None,
            )
            .await?;
          let source = String::from_utf8(store.resource(&cmd.package, &path).await?)
            .map_err(|e| e.to_string())?;
          let same = |p: &InstalledPackage| {
            p.enabled && p.id == cmd.package && p.installation_id == cmd.install
          };
          if !store.list().await?.iter().any(same) {
            return Err(t!("插件版本已更改").to_string());
          }
          let template = Template::parse(&source)?;
          Ok(Rc::new(Form {
            host,
            cmd,
            session,
            template,
            target,
            invocation: RefCell::new(Some(invocation)),
            workspace,
            document,
          }))
        }
        .await;
        if self.generation.try_get() != Some(generation)
          || r.document.try_get() != Some(Some(document))
        {
          return;
        }
        match prepared {
          Ok(form) if form.template.fields().is_empty() => self.apply(&br, form, BTreeMap::new()),
          Ok(form) => self.form.set(Some(form)),
          Err(e) => br.set_status_flash(e),
        }
      })
    });
  }

  fn apply(self, br: &Rc<MicaDocumentBridge>, form: Rc<Form>, values: BTreeMap<String, String>) {
    let Some(r) = self.registry else {
      return;
    };
    let markdown = match form.template.fill(&values) {
      Ok(s) => s,
      Err(e) => {
        self.message.set(e);
        return;
      }
    };
    let Some(call) = form.invocation.borrow_mut().take() else {
      return;
    };
    let br = br.clone();
    let generation = self.generation.get_untracked();
    self.owner.run(|| {
      spawn(async move {
        let outcome = async {
          let store = open_store().await?;
          let accepted = form
            .session
            .accept(&store, call, &form.host.command_target(form.document)?)
            .await?;
          if self.generation.try_get() != Some(generation)
            || r.workspace.try_get() != Some(form.workspace)
            || r.writable.try_get() != Some(true)
            || r.modal_open.try_get() != Some(false)
            || r.mode.try_get() != Some(crate::MODE_DOC)
            || r.document.try_get() != Some(Some(form.document))
            || br.reading_mode().get_untracked()
          {
            return Err(t!("页面已切换或处于阅读模式").to_string());
          }
          let sel = br
            .index_of_block_id(form.target.block_id())
            .and_then(|i| form.target.resolve(i, &br.block_at(i)?))
            .ok_or(t!("插入位置已更改"))?;
          form
            .session
            .consume_at(accepted, &form.host.command_target(form.document)?)?;
          let target = br
            .with_blocks(|blocks| mica_editor::insertion_target::TextTarget::capture(blocks, &sel))
            .ok_or(t!("插入位置失效"))?;
          let patch = br.dispatch(EditorCommand::PluginMarkdown {
            operation: Uuid::new_v4().to_string(),
            target,
            edit: mica_editor::commands::PluginEdit::Replace,
            markdown,
          });
          if let Some(message) = patch.error {
            return Err(message);
          }
          Ok(())
        }
        .await;
        if self.generation.try_get() == Some(generation) {
          self.dismiss();
          if let Err(e) = outcome {
            br.set_status_flash(e);
          }
          self.restore_focus(&br);
        }
      })
    });
  }

  pub(crate) fn overlay(self, br: Rc<MicaDocumentBridge>, dm: Signal<bool>) -> impl IntoElement {
    dynamic(move || {
      let form = self.form.get();
      if form.is_none() && !self.palette.get() {
        return view().into_element();
      }
      let mut panel = view()
        .test_id("extension-command-panel")
        .absolute()
        .top(px(48.))
        .left(px(12.))
        .right(px(12.))
        .max_h(px(420.))
        .p_3()
        .gap_2()
        .flex_col()
        .rounded(px(8.))
        .bg(move || palette(dm.get()).surface_overlay)
        .shadow_md()
        .z_index(46);
      panel =
        panel.child(text(move || self.message.get()).text_color(move || palette(dm.get()).danger));
      if let Some(form) = form {
        panel = panel.child(text(form.cmd.label.clone()));
        let values = signal(BTreeMap::<String, String>::new());
        for key in form.template.fields() {
          let field = key.clone();
          panel = panel.child(text(key.clone())).child(
            input()
              .test_id(&format!("template-field-{key}"))
              .accessible(true)
              .label(key.clone())
              .on_change(move |v: &str| {
                values.update(|m| {
                  m.insert(field.clone(), v.to_string());
                });
              }),
          );
        }
        let b = br.clone();
        panel = panel.child(action(
          "template-insert",
          tr("插入", "Insert"),
          dm,
          move || self.apply(&b, form.clone(), values.get_untracked()),
        ));
      } else {
        let q = signal(String::new());
        let search_ref = element_ref();
        let did_focus = std::cell::Cell::new(false);
        let b = br.clone();
        panel = panel
          .child(
            input()
              .test_id("command-filter")
              .element_ref(&search_ref)
              .on_layout(move |bounds: &Bounds<Points>| {
                crate::focus_utils::focus_once_after_layout(
                  bounds,
                  &did_focus,
                  search_ref,
                  move || self.palette.try_get() == Some(true),
                )
              })
              .placeholder(ui(tr("搜索插件命令", "Find extension commands")))
              .on_change(move |s: &str| q.set(s.into())),
          )
          .child(scroll().max_h(px(290.)).child(dynamic(move || {
            let mut rows = view().flex_col().gap_1();
            let cmds = self.matching(Entrypoint::Palette, &q.get(), &b);
            if cmds.is_empty() {
              return rows.child(text(tr("没有可用命令", "No commands available")));
            }
            for cmd in cmds {
              let run = cmd.clone();
              let br = b.clone();
              rows = rows.child(row("palette", &cmd, dm, false, move || {
                self.start(&br, run.clone(), None)
              }));
              if let Some(r) = self.registry {
                let key = cmd.key();
                let slot = r
                  .bindings
                  .get()
                  .into_iter()
                  .find_map(|(slot, id)| (id == key).then_some(slot));
                let id = format!("{}-{}", cmd.package, cmd.id);
                rows = rows.child(
                  input()
                    .test_id(&format!("shortcut-{id}"))
                    .accessible(true)
                    .label(tr("快捷键编号", "Shortcut slot"))
                    .placeholder(ui(tr("输入 1–9 后回车", "Enter slot 1–9, then Return")))
                    .submit_behavior(SubmitBehavior::Submit)
                    .value(slot.map(|n| n.to_string()).unwrap_or_default())
                    .on_submit(move |value: &str| {
                      let slot = if value.trim().is_empty() {
                        None
                      } else if let Ok(n @ 1..=9) = value.trim().parse::<u8>() {
                        Some(n)
                      } else {
                        self.message.set(tr("请输入 1–9", "Enter 1–9").into());
                        return;
                      };
                      if let Err(e) = self.owner.run(|| r.bind(&cmd, slot)) {
                        self.message.set(e);
                      }
                    }),
                );
              }
            }
            rows
          })));
      }
      let b = br.clone();
      panel
        .child(action(
          "command-cancel",
          tr("取消", "Cancel"),
          dm,
          move || {
            self.dismiss();
            self.restore_focus(&b);
          },
        ))
        .into_element()
    })
  }
}

pub(crate) fn row(
  prefix: &str,
  cmd: &Command,
  dm: Signal<bool>,
  selected: bool,
  on_press: impl Fn() + 'static,
) -> impl IntoElement {
  let label = cmd.label.clone();
  button()
    .test_id(&format!("ext-{prefix}-{}-{}", cmd.package, cmd.id))
    .accessibility_label(ui(label.clone()))
    .px_2()
    .py_1()
    .bg(move || {
      if selected {
        palette(dm.get()).surface_hover
      } else {
        palette(dm.get()).surface_overlay
      }
    })
    .on_press(on_press)
    .child(text(label).text_color(move || palette(dm.get()).text_primary))
}
