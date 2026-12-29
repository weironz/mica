//! Local host authorization. The persistent decision is taken inside the package
//! storage transaction. UI delivery has a separate, synchronous session check.
pub mod creation;
pub mod guest;
#[path = "access/summaries.rs"]
pub mod summaries;
use crate::t;
use std::future::{Future, poll_fn};
use std::sync::{Arc, Mutex, Weak};
use std::task::{Poll, Waker};

use mica_plugin_protocol::manifest::Permission;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{PackageStore, Record, bundle};
use crate::{SessionClaim, WorldOrigin, cloud_cache_origin, normalize_server_url};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Account {
  Local,
  Cloud { server: String, user: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessContext {
  account: Account,
  workspace: Uuid,
}

impl AccessContext {
  pub fn local(workspace: Uuid) -> Self {
    Self {
      account: Account::Local,
      workspace,
    }
  }
  pub fn cloud(server: &str, user: &str, workspace: Uuid) -> Result<Self, String> {
    cloud_cache_origin(server, user).map_err(|e| e.to_string())?;
    Ok(Self {
      account: Account::Cloud {
        server: normalize_server_url(server).map_err(|e| e.to_string())?,
        user: user.trim().into(),
      },
      workspace,
    })
  }
  fn matches(&self, claim: &SessionClaim) -> bool {
    claim.workspace_id == Some(self.workspace)
      && match (&self.account, &claim.origin) {
        (Account::Local, WorldOrigin::Local) => true,
        (Account::Cloud { server, .. }, WorldOrigin::Cloud { server_url }) => {
          normalize_server_url(server_url).as_ref() == Ok(server)
        }
        _ => false,
      }
  }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderScope {
  Workspace,
  Folder(Uuid),
}

/// A host-owned target resolved from the workspace tree, never supplied by a guest.
pub struct AccessTarget {
  workspace: Uuid,
  folders: Vec<Uuid>,
}

impl AccessTarget {
  /// The synchronous UI preflight uses the same folder rule as the commit check.
  pub fn includes_scope(&self, scope: FolderScope) -> bool {
    scope.permits(&self.folders)
  }

  pub fn workspace(workspace: Uuid) -> Self {
    Self {
      workspace,
      folders: Vec::new(),
    }
  }

  pub fn from_tree(
    tree: &crate::PageTreeModel,
    workspace: Uuid,
    view_id: Uuid,
  ) -> Result<Self, String> {
    let mut visited = std::collections::HashSet::new();
    let mut folders = Vec::new();
    let mut next = Some(view_id);
    while let Some(id) = next {
      let view = tree.get(id).ok_or(t!("目标或上级目录不存在"))?;
      if view.is_deleted || view.workspace_id != workspace || !visited.insert(id) {
        return Err(t!("目标目录已删除、跨工作区或存在循环").into());
      }
      if view.object_type == "folder" {
        folders.push(id);
      } else if id != view_id {
        return Err(t!("页面不能作为上级目录").into());
      }
      next = view.parent_view_id;
    }
    Ok(Self { workspace, folders })
  }
}

impl FolderScope {
  fn permits(self, folders: &[Uuid]) -> bool {
    match self {
      Self::Workspace => true,
      Self::Folder(folder) => folders.contains(&folder),
    }
  }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantInfo {
  pub contribution: String,
  pub permission: Permission,
  pub scope: FolderScope,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct StoredGrant {
  context: AccessContext,
  info: GrantInfo,
  revision: Uuid,
}

impl StoredGrant {
  pub(super) fn still_declared(&self, manifest: &mica_plugin_protocol::manifest::Manifest) -> bool {
    manifest
      .available_on(super::current_platform())
      .any(|c| c.id == self.info.contribution && c.permissions.contains(&self.info.permission))
  }
  pub(super) fn invalidate_calls(&mut self) {
    self.revision = Uuid::new_v4();
  }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Operation {
  package: String,
  contribution: String,
  // None identifies an intrinsic, data-free guest invocation.
  permission: Option<Permission>,
}

impl Operation {
  fn new(package: &str, contribution: &str, permission: Permission) -> Self {
    Self {
      package: package.into(),
      contribution: contribution.into(),
      permission: Some(permission),
    }
  }
  fn matches(&self, grant: &StoredGrant, ctx: &AccessContext) -> bool {
    grant.context == *ctx
      && self.contribution == grant.info.contribution
      && self.permission == Some(grant.info.permission)
  }
}

struct Pending {
  op: Operation,
  view: Option<Uuid>,
  cancel: Weak<Mutex<CancelState>>,
}

#[derive(Default)]
struct CancelState {
  revoked: bool,
  waker: Option<Waker>,
}

#[derive(Clone)]
pub struct Cancellation(Arc<Mutex<CancelState>>);

impl Cancellation {
  /// The host can race ongoing I/O against this future and release resources
  /// immediately on logout, view closure or local revocation.
  pub fn cancelled(&self) -> impl Future<Output = ()> + '_ {
    poll_fn(|cx| {
      let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
      if state.revoked {
        Poll::Ready(())
      } else {
        state.waker = Some(cx.waker().clone());
        Poll::Pending
      }
    })
  }
  fn check(&self) -> Result<(), String> {
    if self.0.lock().unwrap_or_else(|e| e.into_inner()).revoked {
      Err(t!("插件调用已取消").into())
    } else {
      Ok(())
    }
  }
}

#[derive(Clone, PartialEq, Eq)]
struct Owner {
  context: AccessContext,
  claim: SessionClaim,
  generation: Uuid,
}

struct Session {
  views: std::collections::HashSet<Uuid>,
  owner: Option<Owner>,
  pending: Vec<Pending>,
}

impl Session {
  fn invalidate_matching(&mut self, matches: impl Fn(&Pending) -> bool) -> Vec<Waker> {
    let mut wakers = Vec::new();
    self.pending.retain(|p| {
      let Some(state) = p.cancel.upgrade() else {
        return false;
      };
      if !matches(p) {
        return true;
      }
      let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
      guard.revoked = true;
      wakers.extend(guard.waker.take());
      false
    });
    wakers
  }

  fn owner(&self) -> Result<&Owner, String> {
    self
      .owner
      .as_ref()
      .ok_or_else(|| t!("插件会话已关闭").into())
  }
}

#[derive(Clone)]
pub struct SessionAccess(Arc<Mutex<Session>>);

/// Keep this guard with the mounted view. Dropping it cancels the mount's calls.
pub struct ViewLease {
  id: Uuid,
  host: SessionAccess,
}
impl ViewLease {
  pub fn id(&self) -> Uuid {
    self.id
  }
}
impl Drop for ViewLease {
  fn drop(&mut self) {
    self.host.close_view(self.id);
  }
}

pub struct Invocation {
  owner: Owner,
  op: Operation,
  cancel: Cancellation,
  grant_revision: Uuid,
  scope: FolderScope,
}

impl Invocation {
  pub fn cancellation(&self) -> Cancellation {
    self.cancel.clone()
  }
  /// Bound queries to this grant before requesting any records.
  pub fn scope(&self) -> FolderScope {
    self.scope
  }
}

/// Move-only evidence that the authoritative registry accepted this operation.
/// It cannot apply writes to the document store.
pub struct AcceptedInvocation(Invocation);

impl SessionAccess {
  pub fn new(context: AccessContext, claim: SessionClaim) -> Result<Self, String> {
    let this = Self(Arc::new(Mutex::new(Session {
      owner: None,
      pending: Vec::new(),
      views: Default::default(),
    })));
    this.switch(context, claim)?;
    Ok(this)
  }
  fn lock(&self) -> std::sync::MutexGuard<'_, Session> {
    self.0.lock().unwrap_or_else(|e| e.into_inner())
  }
  pub fn switch(&self, context: AccessContext, claim: SessionClaim) -> Result<(), String> {
    if !context.matches(&claim) {
      self.invalidate();
      return Err(t!("账号或工作区与插件会话不匹配").into());
    }
    let mut live = self.lock();
    if live
      .owner
      .as_ref()
      .is_some_and(|old| old.context == context && old.claim == claim)
    {
      return Ok(());
    }
    live.views.clear();
    live.owner = Some(Owner {
      context,
      claim,
      generation: Uuid::new_v4(),
    });
    let wake = live.invalidate_matching(|_| true);
    drop(live);
    for w in wake {
      w.wake();
    }
    Ok(())
  }
  pub fn is_active(&self) -> bool {
    self.lock().owner().is_ok()
  }

  pub fn invalidate(&self) {
    let mut live = self.lock();
    live.views.clear();
    live.owner = None;
    let wake = live.invalidate_matching(|_| true);
    drop(live);
    for w in wake {
      w.wake();
    }
  }
  fn cancel_where(&self, matches: impl Fn(&Pending) -> bool) {
    let wake = self.lock().invalidate_matching(matches);
    for w in wake {
      w.wake();
    }
  }
  /// Allocate a new lifetime for each view mount. A delayed callback from a
  /// closed mount cannot start a new invocation after a view has reopened.
  pub fn open_view(&self) -> Result<ViewLease, String> {
    let mut live = self.lock();
    live.owner()?;
    let id = Uuid::new_v4();
    live.views.insert(id);
    Ok(ViewLease {
      id,
      host: self.clone(),
    })
  }
  pub fn close_view(&self, view: Uuid) {
    let mut live = self.lock();
    live.views.remove(&view);
    let wake = live.invalidate_matching(|p| p.view == Some(view));
    drop(live);
    for w in wake {
      w.wake();
    }
  }
  pub fn cancel_package(&self, pkg: &str) {
    self.cancel_where(|p| p.op.package == pkg);
  }
  fn ensure(&self, owner: &Owner) -> Result<(), String> {
    if self.lock().owner()? != owner {
      return Err(t!("插件调用所属会话已切换").into());
    }
    Ok(())
  }

  pub async fn grants(
    &self,
    store: &PackageStore,
    package: &str,
  ) -> Result<Vec<GrantInfo>, String> {
    let owner = self.lock().owner()?.clone();
    let context = owner.context.clone();
    let pkg = package.to_owned();
    let grants = store
      .backend
      .transact(false, move |reg| {
        let record = reg.packages.get(&pkg).ok_or(t!("扩展不存在"))?;
        Ok(
          record
            .grants
            .iter()
            .filter(|g| g.context == context)
            .map(|g| g.info.clone())
            .collect(),
        )
      })
      .await?;
    self.ensure(&owner)?;
    Ok(grants)
  }

  pub async fn grant(
    &self,
    store: &PackageStore,
    package: &super::InstalledPackage,
    contribution: &str,
    permission: Permission,
    scope: FolderScope,
  ) -> Result<(), String> {
    let owner = self.lock().owner()?.clone();
    let op = Operation::new(&package.id, contribution, permission);
    let installation_id = package.installation_id;
    let guard = self.clone();
    // Re-granting with narrower scope must invalidate already accepted local results.
    self.cancel_where(|p| p.op == op);
    let invalidated = op.clone();
    store
      .backend
      .transact(true, move |reg| {
        let live = guard.lock();
        if live.owner()? != &owner {
          return Err(t!("授权会话已切换").into());
        }
        let record = reg.packages.get_mut(&op.package).ok_or(t!("扩展不存在"))?;
        if record.summary.installation_id != installation_id {
          return Err(t!("扩展已被替换，请重新查看其权限").into());
        }
        if !record.summary.enabled {
          return Err(t!("扩展未启用").into());
        }
        let manifest = bundle::read_manifest(&record.envelope)?;
        let declared = manifest
          .available_on(super::current_platform())
          .any(|c| c.id == op.contribution && c.permissions.contains(&permission));
        if !declared {
          return Err(t!("该贡献未声明此权限或在本平台不可用").into());
        }
        record.grants.retain(|g| !op.matches(g, &owner.context));
        record.grants.push(StoredGrant {
          context: owner.context,
          info: GrantInfo {
            contribution: op.contribution,
            permission,
            scope,
          },
          revision: Uuid::new_v4(),
        });
        Ok(())
      })
      .await?;
    self.cancel_where(|p| p.op == invalidated);
    Ok(())
  }

  pub async fn revoke(
    &self,
    store: &PackageStore,
    package: &str,
    contribution: &str,
    permission: Permission,
  ) -> Result<(), String> {
    let owner = self.lock().owner()?.clone();
    let op = Operation::new(package, contribution, permission);
    self.cancel_where(|p| p.op == op);
    let invalidated = op.clone();
    let guard = self.clone();
    store
      .backend
      .transact(true, move |reg| {
        let live = guard.lock();
        if live.owner()? != &owner {
          return Err(t!("授权会话已切换").into());
        }
        if let Some(record) = reg.packages.get_mut(&op.package) {
          record.grants.retain(|g| !op.matches(g, &owner.context));
        }
        Ok(())
      })
      .await?;
    self.cancel_where(|p| p.op == invalidated);
    Ok(())
  }

  pub async fn begin(
    &self,
    store: &PackageStore,
    package: &str,
    contribution: &str,
    permission: Permission,
    view: Option<Uuid>,
  ) -> Result<Invocation, String> {
    let op = Operation::new(package, contribution, permission);
    let cancel = Cancellation(Arc::new(Mutex::new(CancelState::default())));
    let owner = {
      let mut live = self.lock();
      let owner = live.owner()?.clone();
      if view.is_some_and(|id| !live.views.contains(&id)) {
        return Err(t!("插件视图已关闭").into());
      }
      live.pending.retain(|p| p.cancel.strong_count() != 0);
      live.pending.push(Pending {
        op: op.clone(),
        view,
        cancel: Arc::downgrade(&cancel.0),
      });
      owner
    };
    let context = owner.context.clone();
    let query = op.clone();
    let (grant_revision, scope) = store
      .backend
      .transact(false, move |reg| {
        let g = grant_for(reg.active(&query.package)?, &query, &context)?;
        Ok((g.revision, g.info.scope))
      })
      .await?;
    self.ensure(&owner)?;
    cancel.check()?;
    Ok(Invocation {
      owner,
      op,
      cancel,
      grant_revision,
      scope,
    })
  }

  /// Validate a target resolved by the host from its current workspace tree.
  pub async fn accept(
    &self,
    store: &PackageStore,
    invocation: Invocation,
    target: &AccessTarget,
  ) -> Result<AcceptedInvocation, String> {
    let [accepted] = self.accept_all(store, [invocation], target).await?;
    Ok(accepted)
  }

  /// An action requiring multiple capabilities checks all revisions against
  /// the same registry snapshot and the same resolved target.
  async fn accept_all<const N: usize>(
    &self,
    store: &PackageStore,
    calls: [Invocation; N],
    target: &AccessTarget,
  ) -> Result<[AcceptedInvocation; N], String> {
    let guard = self.clone();
    let workspace = target.workspace;
    let ancestors = target.folders.clone();
    let calls = store
      .backend
      .transact(false, move |reg| {
        let live = guard.lock();
        for call in &calls {
          if live.owner()? != &call.owner || workspace != call.owner.context.workspace {
            return Err(t!("插件调用的会话或目标工作区已变更").into());
          }
          call.cancel.check()?;
          let grant = grant_for(reg.active(&call.op.package)?, &call.op, &call.owner.context)?;
          if grant.revision != call.grant_revision || !grant.info.scope.permits(&ancestors) {
            return Err(t!("插件授权已更新或目标超出授权目录").into());
          }
        }
        Ok(calls)
      })
      .await?;
    let accepted = calls.map(AcceptedInvocation);
    self.validate_accepted(&accepted)?;
    Ok(accepted)
  }

  /// Called immediately in the owning UI turn. The host decides how to
  /// display the result after checking this move-only receipt.
  pub fn consume(&self, accepted: AcceptedInvocation) -> Result<(), String> {
    self.validate_accepted(&[accepted])
  }

  /// Recheck the host's current tree in the same UI turn as navigation or editing.
  pub fn consume_at(
    &self,
    accepted: AcceptedInvocation,
    target: &AccessTarget,
  ) -> Result<(), String> {
    if accepted.0.owner.context.workspace != target.workspace
      || !accepted.0.scope.permits(&target.folders)
    {
      return Err(t!("目标已移出授权范围").into());
    }
    self.consume(accepted)
  }

  fn validate_accepted(&self, accepted: &[AcceptedInvocation]) -> Result<(), String> {
    let live = self.lock();
    for call in accepted {
      if live.owner()? != &call.0.owner {
        return Err(t!("插件调用所属会话已切换").into());
      }
      call.0.cancel.check()?;
    }
    Ok(())
  }
}

fn grant_for<'a>(
  record: &'a Record,
  op: &Operation,
  ctx: &AccessContext,
) -> Result<&'a StoredGrant, String> {
  record
    .grants
    .iter()
    .find(|g| op.matches(g, ctx))
    .ok_or_else(|| t!("该贡献在当前工作区尚未得到此权限").into())
}
