//! Invoke one installed contribution through its versioned JSON interface.
//! Bind returned proposals to the original session before publishing them.
use mica_plugin_protocol::{
  manifest::{ContributionKind, Permission},
  wire::{CommandRequest, CommandResult, RenderRequest, RenderResult, ViewNode},
};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::{
  AcceptedInvocation, AccessTarget, CancelState, Cancellation, Operation, Owner, Pending,
  SessionAccess,
};
use crate::extension_packages::{PackageStore, bundle, current_platform};
use uuid::Uuid;

#[cfg(all(test, target_os = "windows"))]
mod tests;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub(crate) use windows::validate_release_module;

/// A bounded worker pool is at capacity. Clients may retry after an active call finishes.
pub const WORKER_BUSY: &str = "插件后台执行器忙，请重试";

const MAX_MESSAGE_BYTES: usize = 256 * 1024;

/// Host-projected metadata from a P07 query already bounded to the requested target.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PageSummary {
  pub id: Uuid,
  pub title: String,
  pub created_at: Option<chrono::DateTime<chrono::Utc>>,
  pub updated_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct ViewRequest {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub action: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub value: Option<String>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub pages: Vec<PageSummary>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", content = "input", rename_all = "snake_case")]
pub enum GuestInput {
  Command(CommandRequest),
  Render(RenderRequest),
  View(ViewRequest),
}
pub enum GuestOutput {
  Command(CommandResult),
  Render(RenderResult),
  View(ViewNode),
}
pub struct GuestCall<'a> {
  pub package: &'a str,
  pub contribution: &'a str,
  pub view: Option<Uuid>,
  pub target: &'a AccessTarget,
  pub input: GuestInput,
}

/// Keep the result private until the caller has re-entered the owning UI turn.
pub struct GuestReply {
  output: GuestOutput,
  owner: Owner,
  pending: Cancellation,
  reads: Vec<AcceptedInvocation>,
}

impl GuestInput {
  fn matches(&self, id: &str, kind: &ContributionKind) -> bool {
    match (self, kind) {
      (Self::Command(c), ContributionKind::Command { template: None, .. }) => c.command == id,
      (Self::Render(r), ContributionKind::Renderer { fence }) => &r.fence == fence,
      (Self::View(_), ContributionKind::View { .. }) => true,
      _ => false,
    }
  }
  fn data_permissions(&self) -> Vec<Permission> {
    let mut permissions = Vec::new();
    match self {
      Self::Command(c) => {
        if c.selection_markdown.is_some() {
          permissions.push(Permission::EditorSelectionRead);
        }
        if c.page_markdown.is_some() {
          permissions.push(Permission::EditorPageRead);
        }
      }
      Self::View(v) if !v.pages.is_empty() => permissions.push(Permission::PagesMetadataRead),
      _ => {}
    }
    permissions
  }
  fn decode(&self, data: &[u8]) -> Result<GuestOutput, String> {
    let output = match self {
      Self::Command(_) => serde_json::from_slice(data).map(GuestOutput::Command),
      Self::View(_) => serde_json::from_slice(data).map(GuestOutput::View),
      Self::Render(_) => serde_json::from_slice(data).map(GuestOutput::Render),
    }
    .map_err(|e| format!("插件响应 JSON 无效：{e}"))?;
    match &output {
      GuestOutput::View(root) => check_tree(root)?,
      GuestOutput::Render(RenderResult::View { root }) => check_tree(root.as_node())?,
      _ => {}
    }
    Ok(output)
  }
}

fn check_tree(root: &ViewNode) -> Result<(), String> {
  let mut remaining = 2048usize;
  let mut stack = vec![(root, 1)];
  while let Some((node, depth)) = stack.pop() {
    remaining = remaining.checked_sub(1).ok_or("插件组件数超过限额")?;
    if depth > 16 {
      return Err("插件组件嵌套超过限额".into());
    }
    let children = match node {
      ViewNode::Row { children }
      | ViewNode::Column { children }
      | ViewNode::List { children }
      | ViewNode::Grid { children, .. } => children,
      _ => continue,
    };
    if children.len() + stack.len() > remaining {
      return Err("插件组件数超过限额".into());
    }
    stack.extend(children.iter().map(|child| (child, depth + 1)));
  }
  Ok(())
}

#[derive(Serialize)]
struct Request<'a> {
  api_version: u32,
  contribution: &'a str,
  #[serde(flatten)]
  input: &'a GuestInput,
}

struct Abandon(Arc<AtomicBool>);
impl Drop for Abandon {
  fn drop(&mut self) {
    self.0.store(true, Ordering::Release);
  }
}

impl SessionAccess {
  /// Only permission-checked snapshots enter the guest. Output remains a proposal:
  /// a mutating command must acquire its own write grant in the authoritative write path.
  pub async fn run_guest(
    &self,
    store: &PackageStore,
    call: GuestCall<'_>,
  ) -> Result<GuestReply, String> {
    let pending = Cancellation(Arc::new(Mutex::new(CancelState::default())));
    let owner = {
      let mut live = self.lock();
      let owner = live.owner()?.clone();
      if call.target.workspace != owner.context.workspace {
        return Err("插件输入目标属于其他工作区".into());
      }
      if call.view.is_some_and(|id| !live.views.contains(&id)) {
        return Err("插件视图已关闭".into());
      }
      live.pending.retain(|p| p.cancel.strong_count() != 0);
      live.pending.push(Pending {
        op: Operation {
          package: call.package.into(),
          contribution: call.contribution.into(),
          permission: None,
        },
        view: call.view,
        cancel: Arc::downgrade(&pending.0),
      });
      owner
    };
    let mut reads = Vec::new();
    for permission in call.input.data_permissions() {
      let op = self
        .begin(
          store,
          call.package,
          call.contribution,
          permission,
          call.view,
        )
        .await?;
      reads.push(self.accept(store, op, call.target).await?);
    }
    // Check the grants against the same record from which the module is read.
    // A replacement installed between two async transactions cannot inherit a snapshot.
    let grants: Vec<_> = reads
      .iter()
      .map(|read| (read.0.op.clone(), read.0.grant_revision))
      .collect();
    let context = owner.context.clone();
    let folders = call.target.folders.clone();
    let pkg = call.package.to_owned();
    let id = call.contribution.to_owned();
    let (installation, kind, module) = store
      .backend
      .transact(false, move |reg| {
        let record = reg.executable(&pkg)?;
        for (op, revision) in &grants {
          let grant = super::grant_for(record, op, &context)?;
          if grant.revision != *revision || !grant.info.scope.permits(&folders) {
            return Err("插件授权已更新或目标超出授权目录".into());
          }
        }
        let manifest = bundle::read_manifest(&record.envelope)?;
        let contribution = manifest
          .available_on(current_platform())
          .find(|c| c.id == id && c.kind.needs_module())
          .ok_or("动态贡献未启用或平台不支持")?;
        let module = manifest.module.as_deref().ok_or("缺少插件模块")?;
        Ok((
          record.summary.installation_id,
          contribution.kind.clone(),
          bundle::read_resource(&record.envelope, module)?,
        ))
      })
      .await?;
    self.ensure(&owner)?;
    pending.check()?;
    if !call.input.matches(call.contribution, &kind) {
      return Err("调用类型与注册贡献不符".into());
    }
    let input = serialize_bounded(&Request {
      api_version: 1,
      contribution: call.contribution,
      input: &call.input,
    })?;
    let cancellations: Vec<_> = std::iter::once(pending.clone())
      .chain(reads.iter().map(|r| r.0.cancellation()))
      .collect();
    let abandoned = Abandon(Arc::new(AtomicBool::new(false)));
    let stop = abandoned.0.clone();
    let bytes = execute(module, input, move || {
      if stop.load(Ordering::Acquire) {
        return Err("插件调用已取消".into());
      }
      cancellations.iter().try_for_each(|cancel| cancel.check())
    })
    .await?;
    let output = call.input.decode(&bytes)?;
    // Re-check the exact installation and each grant at the point of delivery.
    let pkg = call.package.to_owned();
    store
      .backend
      .transact(false, move |reg| {
        if reg.executable(&pkg)?.summary.installation_id != installation {
          return Err("插件安装版本已变化".into());
        }
        Ok(())
      })
      .await?;
    let mut checked = Vec::new();
    for read in reads {
      checked.push(self.accept(store, read.0, call.target).await?);
    }
    self.ensure(&owner)?;
    pending.check()?;
    Ok(GuestReply {
      output,
      owner,
      pending,
      reads: checked,
    })
  }

  pub fn take_guest_result(&self, reply: GuestReply) -> Result<GuestOutput, String> {
    self.ensure(&reply.owner)?;
    reply.pending.check()?;
    for read in reply.reads {
      self.consume(read)?;
    }
    Ok(reply.output)
  }
}

fn serialize_bounded(value: &impl Serialize) -> Result<Vec<u8>, String> {
  struct Buffer(Vec<u8>);
  impl std::io::Write for Buffer {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
      if data.len() > MAX_MESSAGE_BYTES - self.0.len() {
        return Err(std::io::Error::other("插件输入超过限额"));
      }
      self.0.extend_from_slice(data);
      Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
      Ok(())
    }
  }
  let mut out = Buffer(Vec::new());
  serde_json::to_writer(&mut out, value).map_err(|e| e.to_string())?;
  Ok(out.0)
}

#[cfg(target_os = "windows")]
async fn execute(
  module: Vec<u8>,
  input: Vec<u8>,
  check: impl Fn() -> Result<(), String> + Send + 'static,
) -> Result<Vec<u8>, String> {
  let permit = windows::WorkerPermit::acquire()?;
  let (sender, receiver) = futures_channel::oneshot::channel();
  std::thread::Builder::new()
    .name("mica-plugin".into())
    .spawn(move || {
      let result = windows::execute(&module, &input, check);
      drop(permit);
      let _ = sender.send(result);
    })
    .map_err(|e| format!("无法启动插件工作线程：{e}"))?;
  receiver.await.map_err(|_| "插件工作线程意外退出")?
}
#[cfg(not(target_os = "windows"))]
async fn execute(
  _: Vec<u8>,
  _: Vec<u8>,
  _: impl Fn() -> Result<(), String> + Send + 'static,
) -> Result<Vec<u8>, String> {
  Err("此平台仅支持声明式扩展".into())
}
