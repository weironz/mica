//! The standalone board is bound to an account-scoped workspace. Its poll task
//! belongs to that workspace's reactive owner, so switching accounts cancels it.
use std::{
  cell::{Cell, RefCell},
  rc::Rc,
  time::Duration,
};

use mica_board::{BoardSession, BoardSnapshot, session::GestureState};
use mica_client::{
  net::CloudConnector,
  workspace_board::{BoardCache, BoardCacheStore, WorkspaceBoard},
};
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::{
  MODE_BOARD, MODE_DOC, board_view,
  cloud_sync::{self, CloudSessionHandles, with_auto_refresh},
};

#[derive(Clone, PartialEq, Eq)]
struct Target {
  origin: String,
  server: String,
  ws: Uuid,
  account: String,
  generation: Option<u64>,
  signed_in: bool,
}

impl Target {
  fn from(cs: &CloudSessionHandles) -> Self {
    Self {
      origin: cs.active_origin.get(),
      server: cs.server_url.get(),
      ws: cs.active_workspace_id.get(),
      account: cs.account_id.get(),
      generation: cs.active_auth_epoch.get(),
      signed_in: cs.is_cloud_signed_in.get(),
    }
  }
  fn cloud(&self) -> bool {
    cloud_sync::is_cloud_origin(&self.origin)
  }
  fn available(&self) -> bool {
    !self.ws.is_nil()
      && (!self.cloud()
        || self.signed_in
          && mica_client::cloud_cache_origin(&self.server, &self.account)
            .is_ok_and(|o| o == self.origin))
  }
}

/// Allows incoming room changes to refresh chrome without remounting the canvas
/// or replacing a user's unsubmitted title.
#[derive(Clone, Copy)]
pub(crate) struct RemoteBoardTitle(pub Signal<Option<(String, String)>>);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
  Loading,
  Read,
  Edit,
}

struct Room {
  cs: CloudSessionHandles,
  target: Target,
  owner: Owner,
  legacy_local_ws: Uuid,
  store: BoardCacheStore,
  #[cfg(target_arch = "wasm32")]
  cache_queue: RefCell<Option<BoardCache>>,
  #[cfg(target_arch = "wasm32")]
  writing: Cell<bool>,
  board: RefCell<Option<WorkspaceBoard>>,
  session: Rc<RefCell<BoardSession>>,
  rev: Signal<u64>,
  remote_title: RemoteBoardTitle,
  access: Signal<Access>,
  status: Signal<String>,
  initialized: Cell<bool>,
  running: Cell<bool>,
  disk_error: Cell<bool>,
}

impl Room {
  fn current(&self) -> bool {
    self.owner.is_live() && nsh_core::element::untracked(|| Target::from(&self.cs)) == self.target
  }

  fn access(&self, access: Access) {
    if self.access.get_untracked() != access {
      self.access.set(access);
    }
  }

  async fn initialize(&self) -> Result<(), String> {
    if !self.target.cloud() {
      let key = self.target.ws.to_string();
      let local = self
        .cs
        .vault
        .load_board_json(&self.target.origin, &key)
        .or_else(|| {
          (self.target.ws == self.legacy_local_ws)
            .then(|| {
              self
                .cs
                .vault
                .load_board_json(&self.target.origin, crate::DEFAULT_BOARD_ID)
            })
            .flatten()
        })
        .unwrap_or_else(|| mica_board::starter_board_json("mindmap"));
      *self.session.borrow_mut() =
        BoardSession::new(BoardSnapshot::parse_json(&local).map_err(|e| e.to_string())?);
      self.access(Access::Edit);
      return Ok(());
    }
    let cache = self.store.load(&self.cs.vault).await?;
    if !self.current() {
      return Ok(());
    }
    if let Some(cache) = cache {
      let board = WorkspaceBoard::open(&cache.update, cache.dirty)?;
      self.install(board.snapshot());
      *self.board.borrow_mut() = Some(board);
      self.access(if cache.editable {
        Access::Edit
      } else {
        Access::Read
      });
    }
    Ok(())
  }

  fn install(&self, next: BoardSnapshot) {
    let old_title = self.session.borrow().snapshot().title.clone();
    let new_title = next.title.clone();
    let mut session = self.session.borrow_mut();
    if session.snapshot() == &next {
      return;
    }
    session.apply_remote_snapshot(next);
    drop(session);
    self.remote_title.0.set(Some((old_title, new_title)));
    self.rev.update(|v| *v = v.wrapping_add(1));
  }

  fn save_cache(self: &Rc<Self>, writable: bool) -> Result<(), String> {
    let board = self.board.borrow();
    let Some(b) = board.as_ref() else {
      return Ok(());
    };
    let cache = BoardCache {
      update: b.update(),
      dirty: b.dirty(),
      editable: writable,
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
      let result = self.store.save(&self.cs.vault, &cache);
      self.disk_error.set(result.is_err());
      result
    }
    #[cfg(target_arch = "wasm32")]
    {
      // Each full state includes all earlier edits. Finish writes on the app
      // owner even after a tab/workspace switch, using the captured cache key.
      *self.cache_queue.borrow_mut() = Some(cache);
      if !self.writing.replace(true) {
        let room = self.clone();
        self.cs.spawn_on_app(async move {
          loop {
            let next = room.cache_queue.borrow_mut().take();
            let Some(cache) = next else {
              break;
            };
            let saved = room.store.save(cache).await;
            room.disk_error.set(saved.is_err());
            if let Err(err) = saved
              && room.current()
            {
              room.status.set(format!("本机画板缓存写入失败：{err}"));
            }
          }
          room.writing.set(false);
        });
      }
      Ok(())
    }
  }

  fn edit(self: &Rc<Self>, json: String) -> Result<(), String> {
    if !self.current() || self.access.get_untracked() != Access::Edit {
      return Ok(());
    }
    if !self.target.cloud() {
      return self.cs.vault.save_board_json(
        &self.target.origin,
        &self.target.ws.to_string(),
        &json,
      );
    }
    let snap = BoardSnapshot::parse_json(&json).map_err(|e| e.to_string())?;
    {
      let mut slot = self.board.borrow_mut();
      let b = slot.as_mut().ok_or("画板尚未就绪")?;
      if b.snapshot() == snap {
        return Ok(());
      }
      b.edit(&snap);
    }
    self.save_cache(true)?;
    self.status.set("更改等待同步".to_string());
    Ok(())
  }

  fn open(self: &Rc<Self>) {
    if self.running.replace(true) {
      return;
    }
    let room = self.clone();
    self.owner.run(move || {
      spawn(async move {
        if !room.initialized.get() {
          if let Err(err) = room.initialize().await {
            if room.current() {
              room.status.set(format!("读取本机画板失败：{err}"));
              room.running.set(false);
            }
            return;
          }
          room.initialized.set(true);
        }
        if !room.current() || !room.target.cloud() {
          room.running.set(false);
          return;
        }
        let mut failures = 0u32;
        loop {
          if !room.current() {
            break;
          }
          let visible = room.cs.active_mode.get_untracked() == MODE_BOARD;
          let pending = room.board.borrow().as_ref().is_some_and(|b| b.dirty())
            && room.access.get_untracked() == Access::Edit;
          if !visible && !pending {
            break;
          }
          match room.exchange().await {
            Ok(()) => failures = 0,
            Err(err) => {
              if !room.current() {
                break;
              }
              if cloud_sync::is_session_expired_error(&err) {
                room
                  .cs
                  .mark_cloud_session_expired(&room.target.server, false);
                break;
              }
              room.status.set(format!("画板同步失败：{err}"));
              failures = (failures + 1).min(4);
            }
          }
          timer(Duration::from_secs(2 << failures)).await;
        }
        room.running.set(false);
      })
    });
  }

  async fn exchange(self: &Rc<Self>) -> Result<(), String> {
    let (ack, send) = self
      .board
      .borrow()
      .as_ref()
      .filter(|b| b.dirty() && self.access.get_untracked() == Access::Edit)
      .map(|b| (Some(b.revision()), Some(b.update())))
      .unwrap_or_default();
    let ws = self.target.ws;
    let mut connector = self.cs.cloud_connector.borrow().clone();
    let res = with_auto_refresh(&mut connector, move |c| {
      let send = send.clone();
      async move { c.sync_workspace_board(ws, send).await }
    })
    .await;
    if !self.current() {
      return Ok(());
    }
    let (state, _) = match res {
      Err(err) if matches!(CloudConnector::error_http_status(&err), Some(403 | 404)) => {
        self.access(Access::Loading);
        return Err(err);
      }
      other => other?,
    };
    // During a live gesture the canvas may contain a transient draft. Re-fetch
    // after the gesture finishes; replaying a submitted Yrs update is idempotent.
    {
      let s = self.session.borrow();
      if !matches!(s.gesture(), GestureState::Idle)
        || s.editing_node_id().is_some()
        || s.editing_edge_id().is_some()
      {
        return Ok(());
      }
    }
    let (snap, changed, pending) = {
      let mut slot = self.board.borrow_mut();
      let old_edit = self.access.get_untracked() == Access::Edit;
      let changed = match slot.as_mut() {
        Some(b) => {
          let old = b.update();
          b.received(&state.update, ack)?;
          old != b.update() || ack.is_some() || old_edit != state.can_write
        }
        None => {
          *slot = Some(WorkspaceBoard::open(&state.update, false)?);
          true
        }
      };
      let b = slot.as_ref().unwrap();
      (b.snapshot(), changed, b.dirty())
    };
    self.install(snap);
    self.access(if state.can_write {
      Access::Edit
    } else {
      Access::Read
    });
    if changed || self.disk_error.get() {
      self.save_cache(state.can_write)?;
    }
    self.status.set(if pending {
      "本机仍有待同步的更改".into()
    } else if !state.can_write {
      "只读画板".into()
    } else {
      String::new()
    });
    Ok(())
  }
  fn board_view(self: &Rc<Self>, dark: Signal<bool>) -> AnyElement {
    let access = self.access;
    let status = self.status;
    let r = self.clone();
    let mode = self.cs.active_mode;
    view()
      .flex_1()
      .w_full()
      .h_full()
      .child(when(
        move || !status.get().is_empty(),
        move || text(move || status.get()),
      ))
      .child(when(
        move || access.get() != Access::Edit,
        move || {
          nsh_base::button()
            .test_id("workspace-board-back")
            .on_press(move || mode.set(MODE_DOC))
            .child(text("返回"))
        },
      ))
      .child(dynamic(move || match access.get() {
        Access::Loading => text("等待工作区画板").into_element(),
        Access::Read => {
          let rev = r.rev;
          let session = r.session.clone();
          let size = signal((800.0, 600.0));
          canvas(move || {
            rev.get();
            board_view::paint_board_preview(
              &session.borrow().export_compact_json(),
              dark.get(),
              size.get(),
            )
          })
          .w_full()
          .h_full()
          .on_layout(
            move |b: &nsh_core::geometry::Bounds<nsh_core::geometry::Points>| {
              size.set((b.size.width.0, b.size.height.0))
            },
          )
          .into_element()
        }
        Access::Edit => {
          provide_context(r.remote_title);
          let save = r.clone();
          board_view::board_view_with_rev_and_close(
            r.session.clone(),
            r.rev,
            dark,
            Rc::new(move |json| {
              if let Err(err) = save.edit(json) {
                save.status.set(format!("保存画板失败：{err}"));
              }
            }),
            Some(Rc::new(move || mode.set(MODE_DOC))),
          )
          .into_element()
        }
      }))
      .into_element()
  }
}

pub(crate) fn panel(
  cs: CloudSessionHandles,
  dark: Signal<bool>,
  legacy_local_ws: Uuid,
) -> impl IntoElement {
  let for_target = cs.clone();
  let target = computed(move || Target::from(&for_target));
  dynamic(move || {
    let t = target.get();
    let store = BoardCacheStore::new(&t.origin, t.ws);
    let mut initial_session = BoardSession::new(BoardSnapshot::template_whiteboard());
    initial_session.set_replica_id(Uuid::new_v4().as_u128());
    let room = Rc::new(Room {
      cs: cs.clone(),
      target: t,
      owner: Owner::current(),
      legacy_local_ws,
      store,
      #[cfg(target_arch = "wasm32")]
      cache_queue: RefCell::new(None),
      #[cfg(target_arch = "wasm32")]
      writing: Cell::new(false),
      board: RefCell::new(None),
      session: Rc::new(RefCell::new(initial_session)),
      rev: signal(0),
      remote_title: RemoteBoardTitle(signal(None)),
      access: signal(Access::Loading),
      status: signal(String::new()),
      initialized: Cell::new(false),
      running: Cell::new(false),
      disk_error: Cell::new(false),
    });
    let mode = cs.active_mode;
    when(
      move || mode.get() == MODE_BOARD,
      move || {
        if room.target.available() {
          room.open();
        } else {
          room.status.set("请先打开工作区".into());
        }
        let r = room.clone();
        if room.target.cloud() && room.target.available() {
          with_legacy_board(
            room.cs.vault.clone(),
            room.target.origin.clone(),
            dark,
            move || r.board_view(dark),
          )
        } else {
          room.board_view(dark)
        }
      },
    )
    .into_element()
  })
}

/// The previous standalone board was local to an origin. Its workspace is
/// unknown; keep its original key and editor/export surface available.
fn with_legacy_board(
  vault: Rc<crate::storage::VaultStore>,
  origin: String,
  dark: Signal<bool>,
  primary: impl Fn() -> AnyElement + 'static,
) -> AnyElement {
  if vault
    .load_board_json(&origin, crate::DEFAULT_BOARD_ID)
    .is_none()
  {
    return primary();
  }
  let old_open = signal(false);
  dynamic(move || {
    if old_open.get() {
      let raw = vault
        .load_board_json(&origin, crate::DEFAULT_BOARD_ID)
        .unwrap_or_default();
      let Ok(old) = BoardSnapshot::parse_json(&raw) else {
        return view()
          .child(text("旧本机白板读取失败"))
          .child(
            nsh_base::button()
              .on_press(move || old_open.set(false))
              .child(text("返回")),
          )
          .into_element();
      };
      let save = vault.clone();
      let key = origin.clone();
      let status = signal(String::new());
      view()
        .flex_1()
        .w_full()
        .h_full()
        .child(text("旧本机白板 · 仅保存在此设备"))
        .child(when(
          move || !status.get().is_empty(),
          move || text(move || status.get()),
        ))
        .child(board_view::board_view_with_rev_and_close(
          Rc::new(RefCell::new(BoardSession::new(old))),
          signal(0),
          dark,
          Rc::new(move |json| {
            if let Err(err) = save.save_board_json(&key, crate::DEFAULT_BOARD_ID, &json) {
              status.set(format!("旧本机白板保存失败：{err}"));
            }
          }),
          Some(Rc::new(move || old_open.set(false))),
        ))
        .into_element()
    } else {
      view()
        .flex_1()
        .h_full()
        .w_full()
        .child(
          nsh_base::button()
            .test_id("open-legacy-board")
            .on_press(move || old_open.set(true))
            .child(text("查看旧本机白板")),
        )
        .child(primary())
        .into_element()
    }
  })
  .into_element()
}

#[cfg(test)]
mod tests {
  use super::*;
  use nsh_engine::EngineConfig;
  use nsh_testing::{Headless, windowed_root};

  #[nsh_core::prelude::component]
  fn LegacyHarness() -> impl IntoElement {
    let vault = Rc::new(crate::storage::VaultStore::in_memory());
    let origin = "https://board.example/account/a";
    let b = BoardSnapshot::template_mindmap();
    vault
      .save_board_json(origin, crate::DEFAULT_BOARD_ID, &b.to_compact_json())
      .unwrap();
    let v = vault.clone();
    with_legacy_board(vault, origin.into(), signal(false), move || {
      let old =
        BoardSnapshot::parse_json(&v.load_board_json(origin, crate::DEFAULT_BOARD_ID).unwrap())
          .unwrap();
      text(format!("旧键：{}", old.title)).into_element()
    })
  }

  #[test]
  fn legacy_board_can_open_export_and_save_only_to_its_original_key() {
    let mut config = EngineConfig::new(windowed_root::<LegacyHarness>());
    config.viewport = nsh_core::geometry::size(
      nsh_core::geometry::px(1280.0),
      nsh_core::geometry::px(820.0),
    );
    let mut app = Headless::start(config).unwrap();
    app.wait_for("id:open-legacy-board").unwrap();
    app.press("id:open-legacy-board").unwrap();
    app.wait_for("旧本机白板 · 仅保存在此设备").unwrap();
    app.press("id:board-export-btn").unwrap();
    app.wait_for("id:board-export-json").unwrap();
    app.press("id:board-export-btn").unwrap();
    app.type_text("id:board-title-input", "LegacyEdit").unwrap();
    app.press("id:board-done-btn").unwrap();
    app.wait_for("id:open-legacy-board").unwrap();
    assert!(
      app
        .screen()
        .texts()
        .iter()
        .any(|s| s.starts_with("旧键：") && s.contains("LegacyEdit"))
    );
  }
}
