//! Mount the extension host in the same account and document as the editor.
use crate::i18n::text;
use mica_client::{
  SessionClaim, WorldOrigin, cloud_cache_origin,
  extension_packages::{
    InstalledPackage,
    access::{AccessContext, FolderScope, GrantInfo, SessionAccess},
    current_platform,
  },
  plugins::manifest::Permission,
};
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::extension_settings::{action, open_store};
use crate::mica_theme::{palette, tr};

#[derive(Clone, Copy)]
pub(crate) struct Host {
  pub session: Signal<Option<SessionAccess>>,
  pub folder: Signal<Uuid>,
}

pub(crate) fn mount(
  owner: impl Fn() -> Option<(AccessContext, SessionClaim)> + 'static,
  folder: Signal<Uuid>,
) {
  let session: Signal<Option<SessionAccess>> = signal_with(None, SignalEquals::Never);
  provide_context(Host { session, folder });
  effect(move || {
    let next = owner();
    if let Some(previous) = session.get_untracked() {
      previous.invalidate();
    }
    session.set(next.and_then(|(ctx, claim)| SessionAccess::new(ctx, claim).ok()));
  });
}

pub(crate) fn owner(
  origin: &str,
  cloud: Option<(&str, &str)>,
  local_allowed: bool,
  account_generation: u64,
  workspace: Uuid,
  document: Option<Uuid>,
  document_generation: u64,
) -> Option<(AccessContext, SessionClaim)> {
  if workspace.is_nil() {
    return None;
  }
  let (context, world) = if crate::cloud_sync::is_cloud_origin(origin) {
    let (server, user) = cloud?;
    if cloud_cache_origin(server, user).ok()?.as_str() != origin {
      return None;
    }
    (
      AccessContext::cloud(server, user, workspace).ok()?,
      WorldOrigin::Cloud {
        server_url: server.into(),
      },
    )
  } else if local_allowed && !origin.is_empty() {
    (AccessContext::local(workspace), WorldOrigin::Local)
  } else {
    return None;
  };
  Some((
    context,
    SessionClaim {
      account_generation,
      origin: world,
      workspace_id: Some(workspace),
      document_id: document,
      sync_generation: document_generation,
    },
  ))
}

type Declared = Vec<(String, Permission)>;

async fn permissions(
  session: &SessionAccess,
  package: &InstalledPackage,
) -> Result<(Declared, Vec<GrantInfo>), String> {
  let store = open_store().await?;
  let manifest = store.active_manifest(&package.id).await?;
  let mut declared = Vec::new();
  for contribution in manifest.available_on(current_platform()) {
    for permission in &contribution.permissions {
      declared.push((contribution.id.clone(), *permission));
    }
  }
  Ok((declared, session.grants(&store, &package.id).await?))
}

fn label(permission: Permission) -> &'static str {
  match permission {
    Permission::PagesMetadataRead => tr("读取页面列表和日期", "Read page titles and dates"),
    Permission::PagesOpen => tr("打开页面", "Open pages"),
    Permission::EditorSelectionRead => tr("读取选区", "Read selection"),
    Permission::EditorPageRead => tr("读取当前页", "Read current page"),
    Permission::EditorInsert => tr("插入内容", "Insert content"),
    Permission::EditorReplace => tr("替换选区", "Replace selection"),
    Permission::PagesCreate => tr("创建页面", "Create a page"),
  }
}

#[derive(Clone)]
struct GrantAction {
  session: SessionAccess,
  package: InstalledPackage,
  contribution: String,
  permission: Permission,
  refresh: Signal<u64>,
  registry: Option<crate::extension_commands::Registry>,
  message: Signal<String>,
}

impl GrantAction {
  fn submit(&self, scope: Option<FolderScope>) {
    let op = self.clone();
    spawn(async move {
      let result = async {
        let store = open_store().await?;
        match scope {
          Some(scope) => {
            op.session
              .grant(&store, &op.package, &op.contribution, op.permission, scope)
              .await
          }
          None => {
            op.session
              .revoke(&store, &op.package.id, &op.contribution, op.permission)
              .await
          }
        }
      }
      .await;
      match result {
        Ok(()) => {
          if let Some(registry) = op.registry {
            registry.refresh();
          }
          if let Some(n) = op.refresh.try_get() {
            op.refresh.try_set(n.wrapping_add(1));
          }
        }
        Err(e) => {
          let _ = op.message.try_set(e);
        }
      }
    });
  }
}

pub(crate) fn controls(package: InstalledPackage, dm: Signal<bool>) -> impl IntoElement {
  let Some(host) = use_context::<Host>() else {
    return view().into_element();
  };
  let opened = signal(false);
  let refresh = signal(0u64);
  let id = format!("extension-permissions-{}", package.id);
  view()
    .flex_col()
    .gap_1()
    .child(action(
      &id,
      tr("工作区权限", "Workspace permissions"),
      dm,
      move || opened.set(!opened.get_untracked()),
    ))
    .child(dynamic(move || {
      if !opened.get() {
        return view().into_element();
      }
      let Some(session) = host.session.get() else {
        return text(tr("请先打开工作区", "Open a workspace first")).into_element();
      };
      let _ = refresh.get();
      let folder = host.folder.get();
      let data = signal(None::<(Declared, Vec<GrantInfo>)>);
      let message = signal(String::new());
      let request = session.clone();
      let item = package.clone();
      spawn(async move {
        match permissions(&request, &item).await {
          Ok(value) => {
            let _ = data.try_set(Some(value));
          }
          Err(error) => {
            let _ = message.try_set(error);
          }
        }
      });
      let package = package.clone();
      view()
        .flex_col()
        .child(text(move || message.get()).text_color(move || palette(dm.get()).danger))
        .child(dynamic(move || {
          let mut rows = view().flex_col().gap_1();
          let Some((declared, grants)) = data.get() else {
            return rows;
          };
          if declared.is_empty() {
            return rows.child(text(tr(
              "此扩展无需工作区权限",
              "No workspace permissions requested",
            )));
          }
          for (contribution, permission) in declared {
            let op = GrantAction {
              session: session.clone(),
              package: package.clone(),
              contribution: contribution.clone(),
              permission,
              refresh,
              registry: use_context::<crate::extension_commands::Registry>(),
              message,
            };
            let grant = grants
              .iter()
              .find(|g| g.contribution == contribution && g.permission == permission);
            rows = rows.child(text(format!("{} · {}", contribution, label(permission))));
            if let Some(g) = grant {
              rows = rows
                .child(text(match g.scope {
                  FolderScope::Workspace => {
                    tr("已允许此工作区", "Allowed in this workspace").into()
                  }
                  FolderScope::Folder(id) => {
                    format!("{} {id}", tr("已允许文件夹", "Allowed folder"))
                  }
                }))
                .child(action(
                  &format!(
                    "extension-revoke-{}-{contribution}-{}",
                    package.id,
                    permission.as_str()
                  ),
                  tr("撤销授权", "Revoke"),
                  dm,
                  move || op.submit(None),
                ));
            } else {
              if !folder.is_nil() {
                let scoped = op.clone();
                rows = rows.child(action(
                  &format!(
                    "extension-grant-folder-{}-{contribution}-{}",
                    package.id,
                    permission.as_str()
                  ),
                  tr("允许当前文件夹", "Allow current folder"),
                  dm,
                  move || scoped.submit(Some(FolderScope::Folder(folder))),
                ));
              }
              rows = rows.child(action(
                &format!(
                  "extension-grant-{}-{contribution}-{}",
                  package.id,
                  permission.as_str()
                ),
                tr("允许此工作区", "Allow in this workspace"),
                dm,
                move || op.submit(Some(FolderScope::Workspace)),
              ));
            }
          }
          rows
        }))
        .into_element()
    }))
    .into_element()
}
