//! Document comments for cloud pages: load, add from a text selection, reply,
//! resolve / reopen, delete, and jump to the commented text.
//!
//! The right sidebar's 「评论」 tab renders [`CommentsController::threads`];
//! the body context menu's 「添加评论」 opens the composer via
//! [`CommentsController::begin_add`]. Every request runs on the app owner with
//! transparent 401 refresh, and a result is applied only if the user is still on
//! the same server, workspace and document it was fetched for.

use crate::i18n::{t, tf};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use mica_editor::{DocPosition, DocSelection};
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::cloud_sync::{self, CloudSessionHandles, with_auto_refresh};
use crate::net::{CloudConnector, CommentThread};
use crate::right_sidebar::{CommentItem, CommentThreadEntry};

/// `(start_block, start_offset, end_block, end_offset)` in UTF-16 units — the
/// unit both the editor and the yrs document (`OffsetKind::Utf16`) use.
pub(crate) type CommentAnchor = (String, u32, String, u32);

#[derive(Clone)]
pub(crate) struct CommentsController {
  cs: CloudSessionHandles,
  pub threads: Signal<Vec<CommentThreadEntry>>,
  pub composer_open: Signal<bool>,
  pub composer_quote: Signal<String>,
  pending_anchor: Rc<RefCell<Option<CommentAnchor>>>,
  /// Server-resolved anchor of each loaded thread, for [`Self::focus`].
  anchors: Rc<RefCell<HashMap<String, CommentAnchor>>>,
  /// Bumped on every reload so an older list never overwrites a newer one.
  load_gen: Rc<Cell<u64>>,
}

/// Where a request was issued; results for any other context are dropped.
#[derive(Clone, PartialEq)]
struct Target {
  auth_epoch: Option<u64>,
  origin: String,
  ws: Uuid,
  doc: Uuid,
}

impl CommentsController {
  pub(crate) fn new(cs: CloudSessionHandles) -> Self {
    let ctl = Self {
      cs,
      threads: signal(Vec::new()),
      composer_open: signal(false),
      composer_quote: signal(String::new()),
      pending_anchor: Rc::new(RefCell::new(None)),
      anchors: Rc::new(RefCell::new(HashMap::new())),
      load_gen: Rc::new(Cell::new(0)),
    };
    // Follow the active page / sign-in state.
    let watch = ctl.clone();
    effect(move || {
      let _ = watch.cs.active_doc.get();
      let _ = watch.cs.active_workspace_id.get();
      let _ = watch.cs.is_cloud_signed_in.get();
      let _ = watch.cs.active_origin.get();
      let _ = watch.cs.active_auth_epoch.get();
      watch.reload();
    });
    ctl
  }

  fn target(&self) -> Option<Target> {
    let origin = self.cs.active_origin.get_untracked();
    if !cloud_sync::is_cloud_origin(&origin) || !self.cs.is_cloud_signed_in.get_untracked() {
      return None;
    }
    let ws = self.cs.active_workspace_id.get_untracked();
    let doc = self.cs.active_doc.get_untracked()?;
    (!ws.is_nil()).then_some(Target {
      auth_epoch: self.cs.active_auth_epoch.get_untracked(),
      origin,
      ws,
      doc,
    })
  }

  fn still_on(&self, t: &Target) -> bool {
    self.target().as_ref() == Some(t)
  }

  /// Re-fetch the active page's threads (clears them off cloud pages).
  pub(crate) fn reload(&self) {
    let generation = self.load_gen.get().wrapping_add(1);
    self.load_gen.set(generation);
    let Some(t) = self.target() else {
      self.anchors.borrow_mut().clear();
      self.threads.set(Vec::new());
      return;
    };
    let me = self.clone();
    let mut conn = self.cs.cloud_connector.borrow().clone();
    self.cs.spawn_on_app(async move {
      let (ws, doc) = (t.ws, t.doc);
      // The list endpoint carries author ids only; names come from the
      // workspace member list (best effort — a failure leaves the fallback).
      let res = with_auto_refresh(&mut conn, move |c| async move {
        let threads = c.list_comments(ws, doc).await?;
        let names: HashMap<String, String> = c
          .list_members(ws)
          .await
          .unwrap_or_default()
          .into_iter()
          .map(|m| {
            let name = if m.display_name.trim().is_empty() {
              m.email
            } else {
              m.display_name
            };
            (m.user_id, name)
          })
          .collect();
        Ok((threads, names))
      })
      .await;
      if me.load_gen.get() != generation || !me.still_on(&t) {
        return;
      }
      match res {
        Ok(((list, names), _)) => {
          let account = me.cs.account_id.get_untracked();
          *me.anchors.borrow_mut() = list
            .iter()
            .filter_map(|th| Some((th.id.clone(), thread_anchor(th)?)))
            .collect();
          me.threads.set(
            list
              .iter()
              .map(|th| thread_to_entry(th, &account, &names))
              .collect(),
          );
        }
        Err(err) => me.report(conn.base_url(), t!("加载评论"), &err),
      }
    });
  }

  /// Open the composer for the current text selection.
  pub(crate) fn begin_add(&self) {
    let bridge = &self.cs.bridge;
    let Some(anchor) = bridge
      .selection()
      .and_then(|sel| selection_anchor(&sel, |i| bridge.block_at(i).map(|b| b.id)))
    else {
      bridge.set_status_flash(t!("请先选中要评论的文字"));
      return;
    };
    *self.pending_anchor.borrow_mut() = Some(anchor);
    self.composer_quote.set(bridge.selected_text());
    self.composer_open.set(true);
  }

  pub(crate) fn close_composer(&self) {
    self.composer_open.set(false);
    self.pending_anchor.borrow_mut().take();
  }

  /// Create a thread on the anchored selection with `body`.
  pub(crate) fn submit(&self, body: String) {
    let anchor = self.pending_anchor.borrow_mut().take();
    let quote = self.composer_quote.get_untracked();
    self.composer_open.set(false);
    let (Some((sb, so, eb, eo)), Some(t)) = (anchor, self.target()) else {
      return;
    };
    self.mutate(t, "添加评论", move |c, ws, doc| {
      let (sb, eb, quote, body) = (sb.clone(), eb.clone(), quote.clone(), body.clone());
      async move {
        c.create_comment(ws, doc, &sb, so, &eb, eo, &quote, &body)
          .await
          .map(|_| ())
      }
    });
  }

  pub(crate) fn reply(&self, thread_id: String, body: String) {
    let (Some(t), Ok(tid)) = (self.target(), Uuid::parse_str(&thread_id)) else {
      return;
    };
    self.mutate(t, "回复评论", move |c, ws, doc| {
      let body = body.clone();
      async move { c.reply_comment(ws, doc, tid, &body).await.map(|_| ()) }
    });
  }

  pub(crate) fn set_resolved(&self, thread_id: String, resolved: bool) {
    let (Some(t), Ok(tid)) = (self.target(), Uuid::parse_str(&thread_id)) else {
      return;
    };
    self.mutate(t, "更新评论状态", move |c, ws, doc| async move {
      c.resolve_comment(ws, doc, tid, resolved).await
    });
  }

  pub(crate) fn delete(&self, thread_id: String) {
    let (Some(t), Ok(tid)) = (self.target(), Uuid::parse_str(&thread_id)) else {
      return;
    };
    self.mutate(t, "删除评论", move |c, ws, doc| async move {
      c.delete_comment(ws, doc, tid).await
    });
  }

  /// Select the commented range in the editor.
  pub(crate) fn focus(&self, thread_id: &str) {
    let Some(anchor) = self.anchors.borrow().get(thread_id).cloned() else {
      return;
    };
    let bridge = &self.cs.bridge;
    if let Some(sel) = anchor_selection(&anchor, |id| bridge.index_of_block_id(id)) {
      bridge.set_selection(sel);
    }
  }

  fn mutate<F, Fut>(&self, t: Target, label: &'static str, op: F)
  where
    F: Fn(CloudConnector, Uuid, Uuid) -> Fut + 'static,
    Fut: std::future::Future<Output = Result<(), String>> + 'static,
  {
    let me = self.clone();
    let mut conn = self.cs.cloud_connector.borrow().clone();
    self.cs.spawn_on_app(async move {
      let (ws, doc) = (t.ws, t.doc);
      let res = with_auto_refresh(&mut conn, move |c| op(c, ws, doc)).await;
      if !me.still_on(&t) {
        return;
      }
      match res {
        Ok(_) => me.reload(),
        Err(err) => me.report(conn.base_url(), t!(label), &err),
      }
    });
  }

  fn report(&self, server: &str, label: &str, err: &str) {
    if cloud_sync::is_session_expired_error(err) {
      self.cs.mark_cloud_session_expired(server, false);
    } else {
      self
        .cs
        .bridge
        .set_status_flash(tf!("{label}失败：{err}", "{label} failed: {err}"));
    }
  }
}

/// Map a server thread to the sidebar's view model. Only the author may delete.
/// `names` maps user ids to display names (the API sends author ids only).
pub(crate) fn thread_to_entry(
  th: &CommentThread,
  account_id: &str,
  names: &HashMap<String, String>,
) -> CommentThreadEntry {
  let now = chrono::Utc::now();
  CommentThreadEntry {
    id: th.id.clone(),
    quote: th.quote.clone(),
    is_resolved: th.resolved || th.status == "resolved",
    is_orphaned: th.status == "orphaned" || th.start_block.is_none(),
    can_delete: !account_id.is_empty() && th.created_by == account_id,
    comments: th
      .comments
      .iter()
      .map(|c| CommentItem {
        id: c.id.clone(),
        author: names
          .get(&c.author_id)
          .filter(|n| !n.trim().is_empty())
          .cloned()
          .or_else(|| (!c.author_name.trim().is_empty()).then(|| c.author_name.clone()))
          .unwrap_or_else(|| t!("成员").to_string()),
        body: c.body.clone(),
        created_at: chrono::DateTime::parse_from_rfc3339(&c.created_at)
          .map(|t| crate::settings_view::format_relative_time(t.with_timezone(&chrono::Utc), now))
          .unwrap_or_else(|_| c.created_at.clone()),
      })
      .collect(),
  }
}

/// A thread's resolved range, when the server could still place it.
fn thread_anchor(th: &CommentThread) -> Option<CommentAnchor> {
  Some((
    th.start_block.clone()?,
    th.start_offset?,
    th.end_block.clone()?,
    th.end_offset?,
  ))
}

/// The anchor for a non-empty text selection (`None` for carets, whole-block
/// atoms and table cells, which carry no comment-able text range).
pub(crate) fn selection_anchor(
  sel: &DocSelection,
  block_id: impl Fn(usize) -> Option<String>,
) -> Option<CommentAnchor> {
  let (start, end) = match *sel {
    DocSelection::TextRange {
      block_index,
      anchor,
      focus,
    } if anchor != focus => (
      DocPosition::new(block_index, anchor.min(focus)),
      DocPosition::new(block_index, anchor.max(focus)),
    ),
    DocSelection::CrossBlock { .. } if !sel.is_collapsed() => (sel.start_pos(), sel.end_pos()),
    _ => return None,
  };
  Some((
    block_id(start.node)?,
    start.offset,
    block_id(end.node)?,
    end.offset,
  ))
}

/// The editor selection covering `anchor`, if both blocks still exist.
pub(crate) fn anchor_selection(
  anchor: &CommentAnchor,
  index_of: impl Fn(&str) -> Option<usize>,
) -> Option<DocSelection> {
  let (sb, so, eb, eo) = anchor;
  let (si, ei) = (index_of(sb)?, index_of(eb)?);
  Some(if si == ei {
    DocSelection::TextRange {
      block_index: si,
      anchor: *so,
      focus: *eo,
    }
  } else {
    DocSelection::CrossBlock {
      anchor: DocPosition::new(si, *so),
      focus: DocPosition::new(ei, *eo),
    }
  })
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::net::CommentItem as NetComment;

  fn ids(i: usize) -> Option<String> {
    ["b0", "b1", "b2"].get(i).map(|s| s.to_string())
  }

  #[test]
  fn only_text_selections_become_anchors_in_ascending_order() {
    let backwards = DocSelection::TextRange {
      block_index: 1,
      anchor: 9,
      focus: 3,
    };
    assert_eq!(
      selection_anchor(&backwards, ids),
      Some(("b1".into(), 3, "b1".into(), 9))
    );
    let cross = DocSelection::CrossBlock {
      anchor: DocPosition::new(2, 1),
      focus: DocPosition::new(0, 4),
    };
    assert_eq!(
      selection_anchor(&cross, ids),
      Some(("b0".into(), 4, "b2".into(), 1))
    );
    for none in [
      DocSelection::Caret {
        block_index: 0,
        offset: 2,
      },
      DocSelection::TextRange {
        block_index: 0,
        anchor: 2,
        focus: 2,
      },
      DocSelection::BlockAtom { block_index: 1 },
    ] {
      assert_eq!(selection_anchor(&none, ids), None);
    }
  }

  #[test]
  fn anchors_map_back_to_editor_selections_while_blocks_exist() {
    let idx = |id: &str| ["b0", "b1", "b2"].iter().position(|b| *b == id);
    assert_eq!(
      anchor_selection(&("b1".into(), 3, "b1".into(), 9), idx),
      Some(DocSelection::TextRange {
        block_index: 1,
        anchor: 3,
        focus: 9
      })
    );
    assert_eq!(
      anchor_selection(&("b0".into(), 4, "b2".into(), 1), idx),
      Some(DocSelection::CrossBlock {
        anchor: DocPosition::new(0, 4),
        focus: DocPosition::new(2, 1)
      })
    );
    assert_eq!(
      anchor_selection(&("gone".into(), 0, "b1".into(), 1), idx),
      None
    );
  }

  #[test]
  fn server_threads_map_to_sidebar_entries() {
    let th = CommentThread {
      id: "t1".into(),
      status: "orphaned".into(),
      quote: "q".into(),
      created_by: "u1".into(),
      comments: vec![
        NetComment {
          id: "c1".into(),
          author_name: " ".into(),
          body: "hi".into(),
          created_at: "2026-11-29T20:28:52.408599+00:00".into(),
          ..Default::default()
        },
        NetComment {
          id: "c2".into(),
          author_id: "u2".into(),
          body: "named".into(),
          ..Default::default()
        },
      ],
      ..Default::default()
    };
    let names = HashMap::from([("u2".to_string(), "Bob".to_string())]);
    let mine = thread_to_entry(&th, "u1", &names);
    assert!(mine.is_orphaned && mine.can_delete && !mine.is_resolved);
    assert_eq!(mine.comments[0].author, "成员", "unknown author falls back");
    assert_eq!(
      mine.comments[1].author, "Bob",
      "author id resolved via members"
    );
    assert!(
      !mine.comments[0].created_at.contains('T'),
      "timestamp shown relative, not raw RFC 3339: {}",
      mine.comments[0].created_at
    );
    assert!(!thread_to_entry(&th, "u2", &names).can_delete);
    assert!(!thread_to_entry(&th, "", &names).can_delete);
    let resolved = CommentThread {
      resolved: true,
      start_block: Some("b0".into()),
      ..th
    };
    let e = thread_to_entry(&resolved, "u1", &names);
    assert!(
      e.is_resolved && e.is_orphaned,
      "status orphaned wins over a stale anchor"
    );
  }
}
