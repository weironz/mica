//! Scoped metadata reads. Guest code cannot supply an account, grant root or credentials.
use super::{AccessTarget, Account, FolderScope, Permission, SessionAccess};
use crate::extension_packages::PackageStore;
use crate::t;
use crate::{cloud_cache_origin, net::CloudConnector, normalize_server_url, storage::VaultStore};
use mica_api_types::page_summaries::{Filter, Page, Query, Request};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "summary_tests.rs"]
mod tests;

#[derive(Clone, Copy)]
pub enum SummarySource<'a> {
  /// On a local account this reads the authoritative vault; on a cloud account
  /// it lists only the account-bound metadata already held on the device.
  Device(&'a VaultStore),
  Online(&'a CloudConnector),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Coverage {
  LocalVault,
  CloudWorkspace,
  CachedOnly,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SummaryResult {
  pub page: Page,
  pub coverage: Coverage,
}

impl SessionAccess {
  pub async fn page_summaries(
    &self,
    store: &PackageStore,
    package: &str,
    contribution: &str,
    view: Option<Uuid>,
    source: SummarySource<'_>,
    query: Query,
  ) -> Result<SummaryResult, String> {
    let call = self
      .begin(
        store,
        package,
        contribution,
        Permission::PagesMetadataRead,
        view,
      )
      .await?;
    let (result, target) = self.summary_read(&call, source, query).await?;
    self.consume(self.accept(store, call, &target).await?)?;
    Ok(result)
  }

  /// A click may use an old calendar row. Resolve the ID again under both its
  /// original listing grant and the current navigation grant.
  pub async fn resolve_summary_page(
    &self,
    store: &PackageStore,
    package: &str,
    contribution: &str,
    view: Option<Uuid>,
    source: SummarySource<'_>,
    page_id: Uuid,
  ) -> Result<Uuid, String> {
    let listing = self
      .begin(
        store,
        package,
        contribution,
        Permission::PagesMetadataRead,
        view,
      )
      .await?;
    let listed_folder = match listing.scope() {
      FolderScope::Workspace => None,
      FolderScope::Folder(folder) => Some(folder),
    };
    let query = Query {
      filter: Filter {
        page_id: Some(page_id),
        folder: listed_folder,
        ..Filter::default()
      },
      limit: 1,
      cursor: None,
    };
    let nav = self
      .begin(store, package, contribution, Permission::PagesOpen, view)
      .await?;
    let (result, mut target) = self.summary_read(&nav, source, query).await?;
    let id = result
      .page
      .items
      .first()
      .ok_or(t!("页面已移出授权范围或已删除"))?
      .id;
    target.folders.extend(listed_folder);
    let accepted = self.accept_all(store, [listing, nav], &target).await?;
    self.validate_accepted(&accepted)?;
    Ok(id)
  }

  pub(super) async fn summary_read(
    &self,
    call: &super::Invocation,
    source: SummarySource<'_>,
    query: Query,
  ) -> Result<(SummaryResult, AccessTarget), String> {
    let ctx = &call.owner.context;
    let workspace = ctx.workspace;
    let granted_folder = match call.scope() {
      FolderScope::Workspace => None,
      FolderScope::Folder(id) => Some(id),
    };
    query.validate(workspace, granted_folder)?;
    let (page, coverage) = match source {
      SummarySource::Device(vault) => {
        let (origin, coverage) = match &ctx.account {
          Account::Local => ("local".to_owned(), Coverage::LocalVault),
          Account::Cloud { server, user } => (
            cloud_cache_origin(server, user).map_err(|e| e.to_string())?,
            Coverage::CachedOnly,
          ),
        };
        #[cfg(not(target_arch = "wasm32"))]
        let page = {
          let vault = vault.clone();
          crate::net::run_blocking(move || {
            let rows = vault.summary_views(&origin, workspace)?;
            query.project(workspace, granted_folder, &rows)
          })
          .await?
        };
        #[cfg(target_arch = "wasm32")]
        let page = query.project(
          workspace,
          granted_folder,
          &vault.summary_views(&origin, workspace)?,
        )?;
        (page, coverage)
      }
      SummarySource::Online(connector) => {
        let Account::Cloud { server, user } = &ctx.account else {
          return Err(t!("本地库没有云端连接").into());
        };
        if connector.user_id() != Some(user.as_str())
          || normalize_server_url(connector.server_url()).as_ref() != Ok(server)
        {
          return Err(t!("账号或服务器已切换").into());
        }
        let expected_user = Uuid::parse_str(user).map_err(|_| t!("云端账号标识无效"))?;
        (
          connector
            .page_summaries(
              workspace,
              &Request {
                expected_user,
                granted_folder,
                query,
              },
            )
            .await?,
          Coverage::CloudWorkspace,
        )
      }
    };
    // Both sources applied the grant root *and* the requested nested filter.
    // Revoke/regrant, remounting or an account switch invalidates the response.
    let target = AccessTarget {
      workspace,
      folders: granted_folder.into_iter().collect(),
    };
    Ok((SummaryResult { page, coverage }, target))
  }
}
