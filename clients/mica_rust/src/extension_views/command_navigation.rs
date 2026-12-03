use super::{Id, Views};
use mica_client::{
  extension_packages::{
    PackageStore,
    access::{AccessTarget, SessionAccess},
  },
  plugins::manifest::Permission,
};
use uuid::Uuid;

impl Views {
  pub(crate) fn command_target(&self, document: Uuid) -> Result<AccessTarget, String> {
    let tree = self.tree.borrow();
    let ws = self.workspace.get_untracked();
    let page = tree
      .resolve_page_link(ws, document)
      .filter(|view| view.is_note_page())
      .ok_or("目标页面或工作区已失效")?;
    AccessTarget::from_tree(&tree, ws, page.id)
  }

  pub(crate) async fn command_open_page(
    &self,
    session: &SessionAccess,
    store: &PackageStore,
    package: &str,
    contribution: &str,
    id: Uuid,
  ) -> Result<(), String> {
    let operation = session
      .begin(store, package, contribution, Permission::PagesOpen, None)
      .await?;
    let accepted = session
      .accept(store, operation, &self.command_target(id)?)
      .await?;
    let ws = self.workspace.get_untracked();
    let (doc, title) = {
      let tree = self.tree.borrow();
      let v = tree.resolve_page_link(ws, id).ok_or("页面已移动或删除")?;
      (v.object_id, v.name.clone())
    };
    session.consume_at(accepted, &self.command_target(id)?)?;
    (self.open)(doc, title);
    Ok(())
  }

  pub(crate) fn command_open_view(&self, package: &str, contribution: &str) -> Result<(), String> {
    let id = Id {
      package: package.into(),
      contribution: contribution.into(),
    };
    let entry = self
      .entries
      .get_untracked()
      .into_iter()
      .find(|item| item.id == id)
      .ok_or("插件视图不可用")?;
    self.activate(id, entry.placement);
    Ok(())
  }
}

/// Replay persisted creation requests on authentication and document reconnect.
/// A recovered page appears in the tree without stealing keyboard focus.
pub(crate) fn mount_creation_replay(tree_revision: Signal<u64>, status: Signal<String>) {
  let Some(host) = use_context::<Views>() else {
    return;
  };
  provide_context(CreationTreeRevision(tree_revision));
  let owner = Owner::current();
  let serial = signal(0u64);
  effect(move || {
    let _ = status.get();
    let opt = host.access.session.get();
    let next = serial.get_untracked().wrapping_add(1);
    serial.set(next);
    let Some(session) = opt else {
      return;
    };
    let host = host.clone();
    owner.run(|| {
      spawn(async move {
        let Ok(store) = crate::extension_settings::open_store().await else {
          return;
        };
        let Ok(pending) = session.pending_creations(&store).await else {
          return;
        };
        for operation in pending {
          if serial.try_get() != Some(next) {
            return;
          }
          // Network errors keep the intent for the next connection. Disallowed or
          // replaced installations are filtered by the L2 grant check.
          let _ = host
            .submit_created_page(&store, &session, operation, tree_revision)
            .await;
        }
      })
    });
  });
}

use nsh_core::prelude::*;
#[derive(Clone, Copy)]
pub(crate) struct CreationTreeRevision(pub Signal<u64>);

impl Views {
  pub(crate) async fn submit_created_page(
    &self,
    store: &PackageStore,
    session: &SessionAccess,
    operation: Uuid,
    revision: Signal<u64>,
  ) -> Result<(), String> {
    use mica_client::extension_packages::access::creation::CreateSource;
    let origin = self.origin.get_untracked();
    let ws = self.workspace.get_untracked();
    let cloud = self.cloud.borrow().clone();
    let online = crate::cloud_sync::is_cloud_origin(&origin);
    let source = if online {
      CreateSource::Online(&cloud)
    } else {
      CreateSource::Local(&self.vault)
    };
    let outcome = session.retry_creation(store, operation, source).await?;
    let views = if online {
      cloud.list_views(ws).await?
    } else {
      self.vault.list_views(&origin)
    };
    let view = views
      .into_iter()
      .find(|v| {
        v.id == outcome.view_id
          && v.object_id == outcome.document_id
          && v.workspace_id == ws
          && !v.is_deleted
      })
      .ok_or("新建页面未出现在工作区")?;
    if !session.is_active()
      || self.workspace.try_get() != Some(ws)
      || self.origin.try_get().as_deref() != Some(origin.as_str())
    {
      return Err("创建所属会话已切换".into());
    }
    self.tree.borrow_mut().upsert_view(view);
    revision.update(|r| *r = r.wrapping_add(1));
    Ok(())
  }
}
