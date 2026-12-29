//! Durable creation intent. An operation ID names an effect; authorization is
//! obtained from the current installation, session and grant on every dispatch.
use super::{AccessContext, Account, FolderScope, Operation, Permission, SessionAccess, grant_for};
use crate::extension_packages::PackageStore;
use crate::t;
use crate::{net::CloudConnector, normalize_server_url, storage::VaultStore};
pub use mica_api_types::page_creation::{CreateOutcome, NewPage};
use mica_api_types::{View, page_creation::CreateRequest};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[cfg(all(test, target_os = "windows"))]
#[path = "creation_tests.rs"]
mod tests;

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct PendingCreation {
  context: AccessContext,
  pub(crate) package: String,
  contribution: String,
  installation: Uuid,
  revision: Uuid,
  page: NewPage,
  digest: String,
}
#[derive(Clone, Copy)]
pub enum CreateSource<'a> {
  Local(&'a VaultStore),
  Online(&'a CloudConnector),
}
impl SessionAccess {
  pub async fn prepare_creation(
    &self,
    store: &PackageStore,
    package: &str,
    contribution: &str,
    view: Option<Uuid>,
    page: NewPage,
  ) -> Result<(), String> {
    page.validate()?;
    let call = self
      .begin(store, package, contribution, Permission::PagesCreate, view)
      .await?;
    let host = self.clone();
    let context = call.owner.context.clone();
    let digest = crate::sha256_hex(&serde_json::to_vec(&page).map_err(|e| e.to_string())?);
    store
      .backend
      .transact(true, move |reg| {
        let live = host.lock();
        if live.owner()? != &call.owner {
          return Err(t!("创建会话已切换").into());
        }
        call.cancel.check()?;
        let record = reg.executable(&call.op.package)?;
        let grant = grant_for(record, &call.op, &context)?;
        if grant.revision != call.grant_revision {
          return Err(t!("创建授权已改变").into());
        }
        let intent = PendingCreation {
          context,
          package: call.op.package,
          contribution: call.op.contribution,
          installation: record.summary.installation_id,
          revision: grant.revision,
          page,
          digest,
        };
        if let Some(prior) = reg.creations.get(&intent.page.operation) {
          if prior.context != intent.context
            || prior.installation != intent.installation
            || prior.revision != intent.revision
            || prior.contribution != intent.contribution
            || prior.package != intent.package
            || prior.digest != intent.digest
          {
            return Err(t!("操作 ID 已绑定其他工作流或内容").into());
          }
          return Ok(());
        }
        if reg.creations.len() >= 256 {
          return Err(t!("待创建页面过多").into());
        }
        reg.creations.insert(intent.page.operation, intent);
        Ok(())
      })
      .await
  }
  pub async fn pending_creations(&self, store: &PackageStore) -> Result<Vec<Uuid>, String> {
    let owner = self.lock().owner()?.clone();
    let host = self.clone();
    let expected = owner.clone();
    let pending = store
      .backend
      .transact(false, move |reg| {
        host.ensure(&expected)?;
        Ok(
          reg
            .creations
            .iter()
            .filter(|(_, p)| p.context == expected.context)
            .map(|(id, _)| *id)
            .collect(),
        )
      })
      .await?;
    self.ensure(&owner)?;
    Ok(pending)
  }
  pub async fn discard_creation(
    &self,
    store: &PackageStore,
    operation: Uuid,
  ) -> Result<(), String> {
    let owner = self.lock().owner()?.clone();
    let host = self.clone();
    store
      .backend
      .transact(true, move |reg| {
        let live = host.lock();
        if live.owner()? != &owner {
          return Err(t!("创建会话已变更").into());
        }
        if reg
          .creations
          .get(&operation)
          .is_some_and(|i| i.context == owner.context)
        {
          reg.creations.remove(&operation);
        }
        Ok(())
      })
      .await
  }
  pub async fn retry_creation(
    &self,
    store: &PackageStore,
    operation: Uuid,
    source: CreateSource<'_>,
  ) -> Result<CreateOutcome, String> {
    let view = self.retry_created_view(store, operation, source).await?;
    Ok(CreateOutcome {
      view_id: view.id,
      document_id: view.object_id,
    })
  }

  /// Obtain the authoritative sidebar row before acknowledging the durable intent.
  /// If projection fails after the write, reconnect replays the same operation.
  pub async fn retry_created_view(
    &self,
    store: &PackageStore,
    operation: Uuid,
    source: CreateSource<'_>,
  ) -> Result<View, String> {
    let owner = self.lock().owner()?.clone();
    let host = self.clone();
    let selected = owner.clone();
    let intent = store
      .backend
      .transact(false, move |reg| {
        let live = host.lock();
        if live.owner()? != &selected {
          return Err(t!("创建会话已变更").into());
        }
        let intent = reg
          .creations
          .get(&operation)
          .filter(|i| i.context == selected.context)
          .ok_or(t!("当前账号没有此待创建页面"))?;
        let contents = serde_json::to_vec(&intent.page).map_err(|e| e.to_string())?;
        if intent.page.operation != operation || crate::sha256_hex(&contents) != intent.digest {
          return Err(t!("待创建页面的操作 ID 或内容摘要不匹配").into());
        }
        let record = reg.executable(&intent.package)?;
        let op = Operation::new(
          &intent.package,
          &intent.contribution,
          Permission::PagesCreate,
        );
        let grant = grant_for(record, &op, &intent.context)?;
        if record.summary.installation_id != intent.installation
          || grant.revision != intent.revision
        {
          return Err(t!("创建授权已失效").into());
        }
        Ok(intent.clone())
      })
      .await?;
    let invocation = self
      .begin(
        store,
        &intent.package,
        &intent.contribution,
        Permission::PagesCreate,
        None,
      )
      .await?;
    if invocation.owner != owner || invocation.grant_revision != intent.revision {
      return Err(t!("创建授权或会话已切换").into());
    }
    let ws = owner.context.workspace;
    let scope = match invocation.scope() {
      FolderScope::Folder(f) => Some(f),
      FolderScope::Workspace => None,
    };
    let cancellation = invocation.cancellation();
    let accepted = self
      .accept(
        store,
        invocation,
        &super::AccessTarget {
          workspace: ws,
          folders: scope.into_iter().collect(),
        },
      )
      .await?;
    let (receipt, views) = match source {
      CreateSource::Local(vault) => {
        if owner.context.account != Account::Local {
          return Err(t!("云端待创建页面需要原账号连接").into());
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
          let page = intent.page.clone();
          let digest = intent.digest.clone();
          let host = self.clone();
          let vault = vault.clone();
          let registry = store.clone();
          crate::net::run_blocking(move || {
            let receipt = vault.create_plugin_page(ws, scope, &page, &digest, |tx| {
              host.commit_local_creation(&registry, &accepted, tx)
            })?;
            Ok::<_, String>((receipt, vault.list_workspace_views("local", ws)))
          })
          .await?
        }
        #[cfg(target_arch = "wasm32")]
        {
          let _ = (vault, accepted);
          return Err(t!("当前平台没有本地可执行工作流").into());
        }
      }
      CreateSource::Online(connector) => {
        let Account::Cloud { server, user } = &owner.context.account else {
          return Err(t!("本地库不能创建云端页面").into());
        };
        if normalize_server_url(connector.server_url()).as_ref() != Ok(server)
          || connector.user_id() != Some(user.as_str())
        {
          return Err(t!("创建操作的账号或服务器已切换").into());
        }
        self.consume(accepted)?;
        let expected_user = user.parse().map_err(|_| t!("无效的云端账号"))?;
        let receipt = connector
          .create_plugin_page(
            ws,
            &CreateRequest {
              expected_user,
              granted_folder: scope,
              page: intent.page.clone(),
            },
          )
          .await?;
        self.ensure(&owner)?;
        cancellation.check()?;
        (receipt, connector.list_views(ws).await?)
      }
    };
    let view = views
      .into_iter()
      .find(|view| {
        view.id == receipt.view_id
          && view.object_id == receipt.document_id
          && view.workspace_id == ws
          && !view.is_deleted
          && view.is_note_page()
      })
      .ok_or(t!("新建页面未出现在工作区"))?;
    self.ensure(&owner)?;
    cancellation.check()?;
    let still_permitted = store
      .backend
      .transact(true, move |reg| {
        if reg.creations.get(&operation).is_some_and(|p| {
          p.context == intent.context
            && p.package == intent.package
            && p.installation == intent.installation
            && p.revision == intent.revision
            && p.digest == intent.digest
        }) {
          reg.creations.remove(&operation);
        }
        let op = Operation::new(
          &intent.package,
          &intent.contribution,
          Permission::PagesCreate,
        );
        Ok(reg.executable(&intent.package).is_ok_and(|record| {
          record.summary.installation_id == intent.installation
            && grant_for(record, &op, &intent.context)
              .is_ok_and(|grant| grant.revision == intent.revision)
        }))
      })
      .await?;
    self.ensure(&owner)?;
    cancellation.check()?;
    if !still_permitted {
      return Err(t!("页面创建已提交，授权已变更").into());
    }
    Ok(view)
  }
  #[cfg(not(target_arch = "wasm32"))]
  fn commit_local_creation(
    &self,
    store: &PackageStore,
    accepted: &super::AcceptedInvocation,
    tx: rusqlite::Transaction<'_>,
  ) -> Result<(), String> {
    // Wait for the vault writer and build the document without the session
    // lock. Only the final COMMIT serializes with a concurrent view closure or
    // account switch. A refused receipt drops the whole vault transaction.
    store.backend.with_locked_snapshot(|registry| {
      let live = self.lock();
      let call = &accepted.0;
      if live.owner()? != &call.owner {
        return Err(t!("创建会话已变更").into());
      }
      call.cancel.check()?;
      let record = registry.executable(&call.op.package)?;
      if grant_for(record, &call.op, &call.owner.context)?.revision != call.grant_revision {
        return Err(t!("创建授权已失效").into());
      }
      tx.commit().map_err(|e| e.to_string())
    })
  }
}
