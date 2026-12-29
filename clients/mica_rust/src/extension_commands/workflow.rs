use super::{Command, Commands};
use crate::i18n::t;
use crate::{
  editor_bridge::MicaDocumentBridge, extension_settings::open_store, extension_views::Views,
};
use mica_client::{
  extension_packages::access::{
    SessionAccess,
    guest::{GuestCall, GuestInput, GuestOutput},
  },
  plugins::{
    manifest::Permission,
    wire::{CommandRequest, CommandResult},
  },
};
use mica_editor::{
  EditorCommand,
  commands::PluginEdit,
  insertion_target::{InsertionTarget, TextTarget},
};
use nsh_core::prelude::*;
use std::{collections::BTreeMap, rc::Rc};
use uuid::Uuid;

struct Snapshot {
  session: SessionAccess,
  host: Views,
  tree_revision: Signal<u64>,
  command: Command,
  document: Uuid,
  workspace: Uuid,
  operation: Uuid,
  handle: String,
  folder_handle: Option<String>,
  folder: Option<Uuid>,
  selection: TextTarget,
  slash: bool,
  generation: u64,
}

pub(super) fn start(
  commands: Commands,
  bridge: Rc<MicaDocumentBridge>,
  command: Command,
  session: SessionAccess,
  document: Uuid,
  workspace: Uuid,
  slash: Option<String>,
) {
  let Some(crate::extension_views::CreationTreeRevision(tree_revision)) =
    commands.owner.run(use_context)
  else {
    return;
  };
  let Some(host) = commands.owner.run(use_context::<Views>) else {
    return;
  };
  let Some(registry) = commands.registry else {
    return;
  };
  let Some(selection) = bridge.selection() else {
    return;
  };
  let selected = if command
    .permissions
    .contains(&Permission::EditorSelectionRead)
  {
    if selection.is_collapsed() {
      Some(String::new())
    } else {
      let text = bridge.with_blocks(|blocks| {
        mica_editor::build_clipboard_payload(blocks, &selection, &BTreeMap::new())
          .map(|payload| payload.markdown)
      });
      if text.is_none() {
        bridge.set_status_flash(t!("无法读取当前选区"));
        return;
      }
      text
    }
  } else {
    None
  };
  let page = command
    .permissions
    .contains(&Permission::EditorPageRead)
    .then(|| bridge.export_markdown());
  let range = if let Some(token) = &slash {
    let i = selection.focus_node();
    let Some(b) = bridge.block_at(i) else {
      return;
    };
    let Some(range) =
      InsertionTarget::capture(b.clone(), &selection, Some(token)).and_then(|t| t.resolve(i, &b))
    else {
      return;
    };
    range
  } else {
    selection
  };
  let Some(target) = bridge.with_blocks(|body| TextTarget::capture(body, &range)) else {
    bridge.set_status_flash(t!("此选区无法用于插件命令"));
    return;
  };
  let folder = registry.access.folder.get_untracked();
  let folder = (!folder.is_nil()).then_some(folder);
  let snap = Snapshot {
    session,
    host,
    tree_revision,
    command,
    document,
    workspace,
    operation: Uuid::new_v4(),
    handle: Uuid::new_v4().to_string(),
    folder_handle: folder.map(|_| Uuid::new_v4().to_string()),
    folder,
    selection: target,
    slash: slash.is_some(),
    generation: commands.generation.get_untracked(),
  };
  let request = CommandRequest {
    command: snap.command.id.clone(),
    target: Some(snap.handle.clone()),
    folder: snap.folder_handle.clone(),
    selection_markdown: selected,
    page_markdown: page,
    fields: BTreeMap::new(),
  };
  commands.owner.run(|| {
    spawn(async move {
      if let Err(e) = snap.execute(commands, &bridge, request).await
        && snap.live(commands, &bridge).is_ok()
      {
        bridge.set_status_flash(e);
      }
    })
  });
}

impl Snapshot {
  fn live(&self, commands: Commands, br: &MicaDocumentBridge) -> Result<(), String> {
    let r = commands.registry.ok_or(t!("编辑器已关闭"))?;
    if commands.generation.try_get() != Some(self.generation)
      || r.writable.try_get() != Some(true)
      || r.modal_open.try_get() != Some(false)
      || r.mode.try_get() != Some(crate::MODE_DOC)
      || r.document.try_get() != Some(Some(self.document))
      || r.workspace.try_get() != Some(self.workspace)
      || br.reading_mode().try_get() != Some(false)
    {
      return Err(t!("命令所属页面已更改").into());
    }
    if !self.command.editor_scopes.is_empty() {
      let target = self.host.command_target(self.document)?;
      if !self
        .command
        .editor_scopes
        .iter()
        .all(|scope| target.includes_scope(*scope))
      {
        return Err(t!("页面已移出命令的授权目录").into());
      }
    }
    Ok(())
  }
  async fn execute(
    &self,
    commands: Commands,
    br: &Rc<MicaDocumentBridge>,
    input: CommandRequest,
  ) -> Result<(), String> {
    let store = open_store().await?;
    let target = self.host.command_target(self.document)?;
    if !store.list().await?.iter().any(|p| {
      p.id == self.command.package && p.installation_id == self.command.install && p.enabled
    }) {
      return Err(t!("插件已更新或停用").into());
    }
    self.live(commands, br)?;
    let reply = self
      .session
      .run_guest(
        &store,
        GuestCall {
          package: &self.command.package,
          contribution: &self.command.id,
          view: None,
          target: &target,
          input: GuestInput::Command(input),
        },
      )
      .await?;
    self.live(commands, br)?;
    let GuestOutput::Command(result) = self.session.take_guest_result(reply)? else {
      return Err(t!("需要命令结果").into());
    };
    let (handle, markdown, permission, mode) = match result {
      CommandResult::Cancelled => return Ok(()),
      CommandResult::Error { message } => return Err(message),
      CommandResult::OpenPage { page_id } => {
        return self
          .host
          .command_open_page(
            &self.session,
            &store,
            &self.command.package,
            &self.command.id,
            page_id.parse().map_err(|_| t!("页面 ID 无效"))?,
          )
          .await;
      }
      CommandResult::OpenView { view_id } => {
        return self.host.command_open_view(&self.command.package, &view_id);
      }
      CommandResult::CreatePage {
        folder,
        title,
        markdown,
      } => {
        if self.folder.is_none() || self.folder_handle.as_ref() != Some(&folder) {
          return Err(t!("请先选择目标文件夹").into());
        }
        use mica_client::extension_packages::access::creation::NewPage;
        self
          .session
          .prepare_creation(
            &store,
            &self.command.package,
            &self.command.id,
            None,
            NewPage {
              operation: self.operation,
              folder: self.folder,
              title,
              markdown,
            },
          )
          .await?;
        self.live(commands, br)?;
        self
          .host
          .submit_created_page(&store, &self.session, self.operation, self.tree_revision)
          .await?;
        if self.live(commands, br).is_ok() {
          br.set_status_flash(t!("已创建页面"));
        }
        return Ok(());
      }
      CommandResult::InsertMarkdown { target, markdown } => (
        target,
        markdown,
        Permission::EditorInsert,
        if self.slash {
          PluginEdit::Replace
        } else {
          PluginEdit::Insert
        },
      ),
      CommandResult::AppendMarkdown { target, markdown } => (
        target,
        markdown,
        Permission::EditorInsert,
        PluginEdit::Append,
      ),
      CommandResult::ReplaceSelection { target, markdown } => (
        target,
        markdown,
        Permission::EditorReplace,
        PluginEdit::Replace,
      ),
    };
    if handle != self.handle {
      return Err(t!("插件返回了其他调用的目标").into());
    }
    let call = self
      .session
      .begin(
        &store,
        &self.command.package,
        &self.command.id,
        permission,
        None,
      )
      .await?;
    let accepted = self
      .session
      .accept(&store, call, &self.host.command_target(self.document)?)
      .await?;
    self.live(commands, br)?;
    self
      .session
      .consume_at(accepted, &self.host.command_target(self.document)?)?;
    let patch = br.dispatch(EditorCommand::PluginMarkdown {
      operation: self.operation.to_string(),
      target: self.selection.clone(),
      edit: mode,
      markdown,
    });
    if let Some(e) = patch.error {
      return Err(e);
    }
    commands.restore_focus(br);
    Ok(())
  }
}
