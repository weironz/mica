use super::*;
use crate::extension_components::{self, Action};
use crate::i18n::{t, text};
use mica_api_types::page_summaries::{Cursor, Query};
use mica_client::{
  extension_packages::access::{
    AccessTarget, SessionAccess, ViewLease,
    guest::{GuestCall, GuestInput, GuestOutput, Navigation, ViewDirective, ViewRequest},
    summaries::SummarySource,
  },
  plugins::wire::ViewNode,
};

#[derive(Clone)]
struct Pane {
  host: Views,
  entry: Entry,
  session: SessionAccess,
  lease: Uuid,
  owner: Owner,
  revision: Signal<u64>,
  current: Signal<Option<ViewNode>>,
  message: Signal<String>,
  failed: Signal<bool>,
  cache_only: Signal<bool>,
  nav: Signal<Navigation>,
  cursor: Rc<RefCell<Option<Cursor>>>,
  nav_key: String,
}

impl Pane {
  fn live(&self, serial: u64) -> Result<(), String> {
    if self.revision.try_get() != Some(serial) {
      return Err(t!("视图调用已结束").into());
    }
    Ok(())
  }
  fn submit(&self, action: Option<String>, value: Option<String>) {
    if let Some(key) = &action
      && !self
        .current
        .get_untracked()
        .is_some_and(|root| has_action(&root, key, value.as_deref()))
    {
      return;
    }
    let serial = self.revision.get_untracked().wrapping_add(1);
    self.revision.set(serial);
    self.current.set(None);
    self.failed.set(false);
    self.message.set(tr("加载中…", "Loading…").into());
    let this = self.clone();
    self.owner.run(move || {
      spawn(async move {
        let result = this.invoke(serial, action, value).await;
        if this.live(serial).is_ok()
          && let Err(error) = result
        {
          this.message.set(error);
          this.failed.set(true);
        }
      })
    });
  }
  async fn invoke(
    &self,
    serial: u64,
    action: Option<String>,
    value: Option<String>,
  ) -> Result<(), String> {
    let user_action = action.is_some();
    let store = open_store().await?;
    self.live(serial)?;
    let id = &self.entry.id;
    let target = AccessTarget::workspace(self.host.workspace.get_untracked());
    let input = ViewRequest {
      action,
      value,
      navigation: self.nav.get_untracked(),
      today: chrono::Local::now().format("%Y-%m-%d").to_string(),
      ..Default::default()
    };
    let reply = self
      .session
      .run_guest(
        &store,
        GuestCall {
          package: &id.package,
          contribution: &id.contribution,
          view: Some(self.lease),
          target: &target,
          input: GuestInput::View(input.clone()),
        },
      )
      .await?;
    self.live(serial)?;
    let mut output = self.session.take_guest_result(reply)?;
    let cloud = self.host.cloud.borrow().clone();
    let cloud_account = crate::cloud_sync::is_cloud_origin(&self.host.origin.get_untracked());
    let source = if cloud_account && !self.cache_only.get_untracked() {
      SummarySource::Online(&cloud)
    } else {
      SummarySource::Device(&self.host.vault)
    };
    if let GuestOutput::ViewDirective(ViewDirective::QueryPages {
      mut filter,
      from_local,
      until_local,
      limit,
      next,
      navigation,
    }) = output
    {
      if let Some(day) = from_local {
        filter.from = Some(local_day_start(day)?);
      }
      if let Some(day) = until_local {
        filter.until = Some(local_day_start(day)?);
      }
      let cursor = if next {
        Some(self.cursor.borrow().clone().ok_or(t!("没有下一页"))?)
      } else {
        None
      };
      let query = Query {
        filter,
        limit,
        cursor,
      };
      let (reply, cursor) = self
        .session
        .run_view_page(
          &store,
          mica_client::extension_packages::access::guest::ViewPageCall {
            package: &id.package,
            contribution: &id.contribution,
            mount: self.lease,
            source,
            query,
            input: ViewRequest {
              navigation,
              ..input
            },
          },
        )
        .await?;
      self.live(serial)?;
      output = self.session.take_guest_result(reply)?;
      if !matches!(
        &output,
        GuestOutput::View(_) | GuestOutput::ViewDirective(ViewDirective::Present { .. })
      ) {
        return Err(t!("视图读取页面后须返回组件").into());
      }
      *self.cursor.borrow_mut() = cursor;
    }
    match output {
      GuestOutput::View(root) => self.current.set(Some(root)),
      GuestOutput::ViewDirective(ViewDirective::Present { root, navigation }) => {
        self.nav.set(navigation.clone());
        let _ = self.host.vault.set_pref(
          &self.nav_key,
          &serde_json::to_string(&navigation).map_err(|e| e.to_string())?,
        );
        self.current.set(Some(root));
      }
      GuestOutput::ViewDirective(ViewDirective::OpenPage { page_id }) => {
        if !user_action {
          return Err(t!("打开笔记需要用户操作").into());
        }
        let view_id = self
          .session
          .resolve_summary_page(
            &store,
            &id.package,
            &id.contribution,
            Some(self.lease),
            source,
            page_id,
          )
          .await?;
        self.live(serial)?;
        let (doc, title) = {
          let tree = self.host.tree.borrow();
          let row = tree.get(view_id).ok_or(t!("页面尚未载入当前导航树"))?;
          if row.workspace_id != self.host.workspace.get_untracked()
            || row.is_deleted
            || !row.is_note_page()
          {
            return Err(t!("页面已不可用").into());
          }
          (row.object_id, row.name.clone())
        };
        (self.host.open)(doc, title);
        if self.live(serial).is_ok() {
          self.submit(None, None);
        }
        return Ok(());
      }
      GuestOutput::ViewDirective(ViewDirective::RunCommand { command }) => {
        if !user_action {
          return Err(t!("运行命令需要用户操作").into());
        }
        let editor_visible = self.entry.placement == Placement::Sidebar
          && self.host.mode.get_untracked() == crate::MODE_DOC;
        self
          .host
          .commands
          .run_from_view(&id.package, &command, editor_visible)?;
        if self.live(serial).is_ok() {
          self.submit(None, None);
        }
        return Ok(());
      }
      _ => return Err(t!("视图响应类型无效").into()),
    }
    self.message.set(String::new());
    Ok(())
  }
}

fn has_action(node: &ViewNode, key: &str, value: Option<&str>) -> bool {
  match node {
    ViewNode::Button { action, .. } => action == key && value.is_none(),
    ViewNode::Select {
      action, options, ..
    } => action == key && options.iter().any(|o| Some(o.value.as_str()) == value),
    ViewNode::Grid { children, .. }
    | ViewNode::List { children }
    | ViewNode::Row { children }
    | ViewNode::Column { children } => children.iter().any(|child| has_action(child, key, value)),
    _ => false,
  }
}

fn local_day_start(day: chrono::NaiveDate) -> Result<chrono::DateTime<chrono::Utc>, String> {
  use chrono::TimeZone;
  // The earliest representable minute handles zones that skip local midnight.
  for minute in 0..1440 {
    let t = day
      .and_hms_opt(minute / 60, minute % 60, 0)
      .ok_or(t!("无效本地日期"))?;
    if let Some(start) = chrono::Local.from_local_datetime(&t).earliest() {
      return Ok(start.to_utc());
    }
  }
  Err(t!("本地时区中没有此日期").into())
}

pub(super) fn render(host: Views, entry: Entry, dm: Signal<bool>) -> AnyElement {
  let Some(session) = host.access.session.get() else {
    return text(tr("请打开工作区", "Open a workspace")).into_element();
  };
  let mount: ViewLease = match session.open_view() {
    Ok(v) => v,
    Err(e) => return text(e).into_element(),
  };
  let lease = mount.id();
  cleanup(move || drop(mount));
  let nav_key = format!(
    "{}:{}:{}:{}",
    host.scope.get_untracked(),
    entry.id.package,
    entry.id.contribution,
    entry.install
  );
  let nav = host
    .vault
    .get_pref(&nav_key)
    .and_then(|v| serde_json::from_str(&v).ok())
    .unwrap_or_default();
  let h = Pane {
    host,
    entry,
    session,
    lease,
    owner: Owner::current(),
    revision: signal(0),
    current: signal(None),
    message: signal(String::new()),
    failed: signal(false),
    cache_only: signal(false),
    nav: signal(nav),
    cursor: Default::default(),
    nav_key,
  };
  h.submit(None, None);
  let sender = h.clone();
  let action: Action = Rc::new(move |key, value| sender.submit(Some(key), value));
  let mut col = view()
    .test_id("plugin-view-pane")
    .w_full()
    .flex_col()
    .gap_2()
    .p_2();
  if crate::cloud_sync::is_cloud_origin(&h.host.origin.get_untracked()) {
    let toggle = h.clone();
    col = col.child(dynamic(move || {
      let v = toggle.clone();
      let cached = v.cache_only.get();
      control(
        if cached {
          tr("设备缓存 · 切换到联机", "Device cache · Go online")
        } else {
          tr("联机工作区 · 查看设备缓存", "Online · Use device cache")
        }
        .into(),
        dm,
        move || {
          v.cache_only.set(!cached);
          v.cursor.borrow_mut().take();
          v.submit(None, None);
        },
      )
    }));
  }
  col
    .child(dynamic(move || match h.current.get() {
      Some(node) => extension_components::render(node, dm, Some(action.clone())),
      None if h.failed.get() => {
        let retry = h.clone();
        view()
          .flex_col()
          .child(text(h.message.get()))
          .child(control(
            tr("重新加载视图", "Reload view").into(),
            dm,
            move || retry.submit(None, None),
          ))
          .into_element()
      }
      None => text(h.message.get()).into_element(),
    }))
    .into_element()
}
