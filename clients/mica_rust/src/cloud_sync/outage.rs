//! Sitting out a server restart or a lost connection in the middle of an import,
//! instead of losing the pages that fall into it.

use std::{cell::Cell, future::Future, time::Duration};

use mica_api_types::View;
use nsh_core::prelude::*;
use uuid::Uuid;

use super::{CloudConnector, refresh_gate::refresh_now_ms, with_auto_refresh};

/// How long an import waits for the server before it gives up. A deploy with a
/// database backup in front of it takes a few minutes.
const PATIENCE_MS: u64 = 5 * 60 * 1000;

type Answer<T> = Result<(T, Option<(String, String)>), String>;

/// What an import does while the server is away.
pub(super) struct Outage<'a> {
  /// The user cancelled, or went elsewhere.
  pub stopped: &'a dyn Fn() -> bool,
  /// Called when the waiting starts.
  pub waiting: &'a dyn Fn(),
  /// The server stayed away: there is no point in trying the next page.
  pub gave_up: Cell<bool>,
}

/// Whether the server could not be reached, as opposed to having refused.
/// 502 to 504 come from the proxy in front of a server that is not up.
fn is_outage(err: &str) -> bool {
  match CloudConnector::error_http_status(err) {
    Some(code) => matches!(code, 502..=504),
    // A request that got no answer at all; other errors are about its content.
    None => err
      .split_once(": ")
      .is_some_and(|(context, _)| context.ends_with(" failed")),
  }
}

impl Outage<'_> {
  /// [`with_auto_refresh`], repeated until the server is back. `op` must be safe
  /// to repeat: an answer may be lost after the work was done.
  pub async fn ride_out<T, F, Fut>(&self, conn: &mut CloudConnector, op: F) -> Answer<T>
  where
    F: Fn(CloudConnector) -> Fut,
    Fut: Future<Output = Result<T, String>>,
  {
    let mut since = None;
    loop {
      let err = match with_auto_refresh(conn, &op).await {
        Err(err) if is_outage(&err) => err,
        answer => return answer,
      };
      if since.is_none() {
        (self.waiting)();
      }
      if refresh_now_ms() - *since.get_or_insert_with(refresh_now_ms) >= PATIENCE_MS {
        self.gave_up.set(true);
        return Err(err);
      }
      for _ in 0..4 {
        if (self.stopped)() {
          return Err(err);
        }
        timer(Duration::from_millis(500)).await;
      }
    }
  }

  /// Create a page or folder under an id chosen here. When a first attempt got
  /// no answer, look whether it worked after all before sending it again.
  pub async fn create<F, Fut>(
    &self,
    conn: &mut CloudConnector,
    ws_id: Uuid,
    view_id: Uuid,
    op: F,
  ) -> Answer<View>
  where
    F: Fn(CloudConnector) -> Fut,
    Fut: Future<Output = Result<View, String>>,
  {
    let sent = Cell::new(false);
    let (op, sent) = (&op, &sent);
    self
      .ride_out(conn, move |c| async move {
        if sent.replace(true) {
          let views = c.list_views(ws_id).await?;
          if let Some(view) = views.into_iter().find(|v| v.id == view_id) {
            return Ok(view);
          }
        }
        op(c).await
      })
      .await
  }
}

#[cfg(test)]
mod tests {
  use super::is_outage;

  #[test]
  fn only_an_unreachable_server_is_waited_for() {
    let post = "POST /api/workspaces/502/documents failed: ";
    for away in [
      "HTTP 502",
      "HTTP 503: starting",
      "HTTP 504",
      "io: Connection refused",
      "POST http://x network error: JsValue(TypeError: Failed to fetch)",
      "timed out after 15s",
    ] {
      assert!(is_outage(&format!("{post}{away}")), "{away}");
    }
    assert!(is_outage("token refresh failed: io: Connection refused"));
    for refused in ["HTTP 403: forbidden", "HTTP 409", "HTTP 500", "HTTP 401"] {
      assert!(!is_outage(&format!("{post}{refused}")), "{refused}");
    }
    assert!(!is_outage("invalid create document response: EOF"));
    assert!(!is_outage("image bytes are empty"));
  }
}
