//! Multi-user collaboration notifications (`@mentions`, comment replies, unread
//! badge) and workspace activity feed (`workspace_activities`).
//!
//! Security & privacy invariant:
//! - Every endpoint enforces workspace membership (`ensure_workspace_member`).
//! - For `e2ee_v1` workspaces, plaintext titles and comment snippets are NEVER
//!   persisted into `workspace_notifications` or `workspace_activities`.

use std::collections::HashSet;

use axum::{
  Json,
  extract::{Path, State},
  http::HeaderMap,
};
use chrono::{DateTime, Utc};
use mica_app_core::AppState;
use mica_infra::ApiResult;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::routes::auth::user_id_from_headers;
use crate::routes::documents::ensure_workspace_member;

#[derive(Debug, Clone)]
pub struct MentionCandidate {
  pub user_id: Uuid,
  pub display_name: String,
  pub email: String,
}

#[derive(Debug, Serialize)]
pub struct NotificationItemDto {
  pub id: Uuid,
  pub kind: String,
  pub actor_id: Uuid,
  pub actor_name: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub doc_id: Option<Uuid>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub comment_id: Option<Uuid>,
  pub title: String,
  pub body: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub read_at: Option<String>,
  pub created_at: String,
}

#[derive(Debug, Serialize)]
pub struct NotificationsResponse {
  pub unread_count: i64,
  pub notifications: Vec<NotificationItemDto>,
}

#[derive(Debug, Default, Deserialize)]
pub struct MarkReadRequest {
  /// When `Some(id)`, mark that single notification read; when `None`, mark all read.
  #[serde(default)]
  pub notification_id: Option<Uuid>,
}

#[derive(Debug, Serialize)]
pub struct ActivityItemDto {
  pub id: Uuid,
  pub action: String,
  pub actor_id: Uuid,
  pub actor_name: String,
  pub target_type: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub target_id: Option<Uuid>,
  pub target_title: String,
  pub detail: String,
  pub created_at: String,
}

#[derive(Debug, Serialize)]
pub struct ActivityFeedResponse {
  pub items: Vec<ActivityItemDto>,
}

#[derive(Debug, FromRow)]
struct NotificationRow {
  id: Uuid,
  kind: String,
  actor_id: Uuid,
  actor_name: String,
  doc_id: Option<Uuid>,
  comment_id: Option<Uuid>,
  title: String,
  body: String,
  read_at: Option<DateTime<Utc>>,
  created_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct ActivityRow {
  id: Uuid,
  action: String,
  actor_id: Uuid,
  actor_name: String,
  target_type: String,
  target_id: Option<Uuid>,
  target_title: String,
  detail: String,
  created_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct MemberRow {
  user_id: Uuid,
  display_name: String,
  email: String,
}

/// Pure `@mention` extractor matching explicit `mentioned_user_ids` plus inline
/// `@DisplayName` / `@email_local` tokens against workspace members.
/// Always deduplicates and excludes `actor_id`.
pub fn extract_mentioned_user_ids(
  body: &str,
  members: &[MentionCandidate],
  explicit: &[Uuid],
  actor_id: Uuid,
) -> Vec<Uuid> {
  let valid_ids: HashSet<Uuid> = members.iter().map(|m| m.user_id).collect();
  let mut out: Vec<Uuid> = Vec::new();
  let mut seen: HashSet<Uuid> = HashSet::new();
  seen.insert(actor_id);

  for &uid in explicit {
    if valid_ids.contains(&uid) && seen.insert(uid) {
      out.push(uid);
    }
  }

  let body_low = body.to_lowercase();
  if !body_low.contains('@') {
    return out;
  }

  for m in members {
    if seen.contains(&m.user_id) {
      continue;
    }
    let mut handles: Vec<String> = Vec::new();
    let dn = m.display_name.trim();
    if !dn.is_empty() {
      handles.push(format!("@{}", dn.to_lowercase()));
    }
    if let Some(local) = m.email.split('@').next() {
      let l = local.trim();
      if !l.is_empty() {
        handles.push(format!("@{}", l.to_lowercase()));
      }
    }
    let email_trim = m.email.trim();
    if !email_trim.is_empty() {
      handles.push(format!("@{}", email_trim.to_lowercase()));
    }
    let matched = handles.iter().any(|needle| {
      body_low.match_indices(needle.as_str()).any(|(pos, _)| {
        let before_ok = pos == 0
          || !body_low[..pos]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let after_pos = pos + needle.len();
        let after_ok = after_pos >= body_low.len()
          || !body_low[after_pos..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        before_ok && after_ok
      })
    });
    if matched && seen.insert(m.user_id) {
      out.push(m.user_id);
    }
  }
  out
}

/// A failed lookup counts as encrypted: the callers store plaintext otherwise.
async fn is_e2ee_workspace(db: &PgPool, workspace_id: Uuid) -> bool {
  sqlx::query_scalar::<_, String>("SELECT encryption_mode FROM workspaces WHERE id = $1")
    .bind(workspace_id)
    .fetch_optional(db)
    .await
    .map_or(true, |mode| mode.is_some_and(|m| m == "e2ee_v1"))
}

/// Best-effort workspace activity recorder. For `e2ee_v1` workspaces, scrubs
/// plaintext titles and details to preserve zero-knowledge boundaries.
#[allow(clippy::too_many_arguments)]
pub async fn record_workspace_activity(
  db: &PgPool,
  workspace_id: Uuid,
  actor_id: Uuid,
  action: &str,
  target_type: &str,
  target_id: Option<Uuid>,
  target_title: &str,
  detail: &str,
) {
  let encrypted = is_e2ee_workspace(db, workspace_id).await;
  let safe_title = if encrypted {
    String::new()
  } else {
    target_title.chars().take(120).collect()
  };
  let safe_detail = if encrypted {
    String::new()
  } else {
    detail.chars().take(240).collect()
  };
  let _ = sqlx::query(
    r#"
      INSERT INTO workspace_activities (
        workspace_id, actor_user_id, action, target_type, target_id, target_title, detail
      )
      VALUES ($1, $2, $3, $4, $5, $6, $7)
    "#,
  )
  .bind(workspace_id)
  .bind(actor_id)
  .bind(action)
  .bind(target_type)
  .bind(target_id)
  .bind(&safe_title)
  .bind(&safe_detail)
  .execute(db)
  .await;
}

/// Dispatch `@mention` and thread-reply notifications plus a workspace activity
/// event when a comment or reply is posted.
#[allow(clippy::too_many_arguments)]
pub async fn notify_comment_events(
  db: &PgPool,
  workspace_id: Uuid,
  actor_id: Uuid,
  doc_id: Uuid,
  comment_id: Uuid,
  body: &str,
  explicit_mentions: &[Uuid],
  thread_participants: &[Uuid],
) {
  if is_e2ee_workspace(db, workspace_id).await {
    record_workspace_activity(
      db,
      workspace_id,
      actor_id,
      "comment",
      "page",
      Some(doc_id),
      "",
      "",
    )
    .await;
    return;
  }

  let doc_title: String = sqlx::query_scalar(
    "SELECT name FROM views WHERE workspace_id = $1 AND object_id = $2 AND is_deleted = false LIMIT 1",
  )
  .bind(workspace_id)
  .bind(doc_id)
  .fetch_optional(db)
  .await
  .ok()
  .flatten()
  .unwrap_or_else(|| "页面".to_string());

  let members: Vec<MentionCandidate> = sqlx::query_as::<_, MemberRow>(
    r#"
      SELECT wm.user_id, COALESCE(u.display_name, '') AS display_name, u.email
      FROM workspace_members wm
      JOIN users u ON u.id = wm.user_id
      WHERE wm.workspace_id = $1
    "#,
  )
  .bind(workspace_id)
  .fetch_all(db)
  .await
  .unwrap_or_default()
  .into_iter()
  .map(|r| MentionCandidate {
    user_id: r.user_id,
    display_name: r.display_name,
    email: r.email,
  })
  .collect();

  let mentioned = extract_mentioned_user_ids(body, &members, explicit_mentions, actor_id);
  let snippet: String = body.trim().chars().take(180).collect();

  let mut notified: HashSet<Uuid> = HashSet::new();
  notified.insert(actor_id);

  let mut recipient_ids: Vec<Uuid> = Vec::new();
  let mut kinds: Vec<&'static str> = Vec::new();
  let mut titles: Vec<String> = Vec::new();
  let mention_title = format!("在「{doc_title}」中提到了你");
  let reply_title = format!("回复了「{doc_title}」中的评论");

  for recipient_id in mentioned {
    if !notified.insert(recipient_id) {
      continue;
    }
    recipient_ids.push(recipient_id);
    kinds.push("mention");
    titles.push(mention_title.clone());
  }

  let valid_members: HashSet<Uuid> = members.iter().map(|m| m.user_id).collect();
  for &participant_id in thread_participants {
    if !valid_members.contains(&participant_id) || !notified.insert(participant_id) {
      continue;
    }
    recipient_ids.push(participant_id);
    kinds.push("comment_reply");
    titles.push(reply_title.clone());
  }

  if !recipient_ids.is_empty() {
    let _ = sqlx::query(
      r#"
        INSERT INTO workspace_notifications (
          workspace_id, recipient_user_id, actor_user_id, kind, doc_id, comment_id, title, body
        )
        SELECT $1, u.recipient_user_id, $2, u.kind, $3, $4, u.title, $5
        FROM UNNEST($6::uuid[], $7::text[], $8::text[])
          AS u(recipient_user_id, kind, title)
      "#,
    )
    .bind(workspace_id)
    .bind(actor_id)
    .bind(doc_id)
    .bind(comment_id)
    .bind(&snippet)
    .bind(&recipient_ids)
    .bind(&kinds)
    .bind(&titles)
    .execute(db)
    .await;
  }

  record_workspace_activity(
    db,
    workspace_id,
    actor_id,
    "comment",
    "page",
    Some(doc_id),
    &doc_title,
    &snippet,
  )
  .await;
}

/// `GET /api/workspaces/{workspace_id}/notifications`
pub async fn list_notifications(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(workspace_id): Path<Uuid>,
) -> ApiResult<Json<NotificationsResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_member(&state.db, workspace_id, user_id).await?;

  let unread_count: i64 = sqlx::query_scalar(
    "SELECT COUNT(*) FROM workspace_notifications \
     WHERE workspace_id = $1 AND recipient_user_id = $2 AND read_at IS NULL",
  )
  .bind(workspace_id)
  .bind(user_id)
  .fetch_one(&state.db)
  .await?;

  let rows: Vec<NotificationRow> = sqlx::query_as::<_, NotificationRow>(
    r#"
      SELECT n.id, n.kind, n.actor_user_id AS actor_id,
             COALESCE(NULLIF(TRIM(u.display_name), ''), u.email) AS actor_name,
             n.doc_id, n.comment_id, n.title, n.body, n.read_at, n.created_at
      FROM workspace_notifications n
      JOIN users u ON u.id = n.actor_user_id
      WHERE n.workspace_id = $1 AND n.recipient_user_id = $2
      ORDER BY n.created_at DESC
      LIMIT 50
    "#,
  )
  .bind(workspace_id)
  .bind(user_id)
  .fetch_all(&state.db)
  .await?;

  let notifications = rows
    .into_iter()
    .map(|r| NotificationItemDto {
      id: r.id,
      kind: r.kind,
      actor_id: r.actor_id,
      actor_name: r.actor_name,
      doc_id: r.doc_id,
      comment_id: r.comment_id,
      title: r.title,
      body: r.body,
      read_at: r.read_at.map(|t| t.to_rfc3339()),
      created_at: r.created_at.to_rfc3339(),
    })
    .collect();

  Ok(Json(NotificationsResponse {
    unread_count,
    notifications,
  }))
}

/// `POST /api/workspaces/{workspace_id}/notifications/read`
pub async fn mark_notifications_read(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(workspace_id): Path<Uuid>,
  Json(req): Json<MarkReadRequest>,
) -> ApiResult<Json<serde_json::Value>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_member(&state.db, workspace_id, user_id).await?;

  if let Some(nid) = req.notification_id {
    sqlx::query(
      "UPDATE workspace_notifications SET read_at = now() \
       WHERE id = $1 AND workspace_id = $2 AND recipient_user_id = $3 AND read_at IS NULL",
    )
    .bind(nid)
    .bind(workspace_id)
    .bind(user_id)
    .execute(&state.db)
    .await?;
  } else {
    sqlx::query(
      "UPDATE workspace_notifications SET read_at = now() \
       WHERE workspace_id = $1 AND recipient_user_id = $2 AND read_at IS NULL",
    )
    .bind(workspace_id)
    .bind(user_id)
    .execute(&state.db)
    .await?;
  }

  let unread_count: i64 = sqlx::query_scalar(
    "SELECT COUNT(*) FROM workspace_notifications \
     WHERE workspace_id = $1 AND recipient_user_id = $2 AND read_at IS NULL",
  )
  .bind(workspace_id)
  .bind(user_id)
  .fetch_one(&state.db)
  .await?;

  Ok(Json(serde_json::json!({ "unread_count": unread_count })))
}

/// `GET /api/workspaces/{workspace_id}/activity`
pub async fn list_workspace_activity(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(workspace_id): Path<Uuid>,
) -> ApiResult<Json<ActivityFeedResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  ensure_workspace_member(&state.db, workspace_id, user_id).await?;

  let rows: Vec<ActivityRow> = sqlx::query_as::<_, ActivityRow>(
    r#"
      SELECT a.id, a.action, a.actor_user_id AS actor_id,
             COALESCE(NULLIF(TRIM(u.display_name), ''), u.email) AS actor_name,
             a.target_type, a.target_id, a.target_title, a.detail, a.created_at
      FROM workspace_activities a
      JOIN users u ON u.id = a.actor_user_id
      WHERE a.workspace_id = $1
      ORDER BY a.created_at DESC
      LIMIT 50
    "#,
  )
  .bind(workspace_id)
  .fetch_all(&state.db)
  .await?;

  let items = rows
    .into_iter()
    .map(|r| ActivityItemDto {
      id: r.id,
      action: r.action,
      actor_id: r.actor_id,
      actor_name: r.actor_name,
      target_type: r.target_type,
      target_id: r.target_id,
      target_title: r.target_title,
      detail: r.detail,
      created_at: r.created_at.to_rfc3339(),
    })
    .collect();

  Ok(Json(ActivityFeedResponse { items }))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn extract_mentioned_user_ids_matches_cjk_names_email_prefixes_and_skips_self() {
    let alice = Uuid::new_v4();
    let bob = Uuid::new_v4();
    let carol = Uuid::new_v4();
    let outsider = Uuid::new_v4();
    let members = vec![
      MentionCandidate {
        user_id: alice,
        display_name: "Alice".into(),
        email: "alice@mica.dev".into(),
      },
      MentionCandidate {
        user_id: bob,
        display_name: "张伟".into(),
        email: "zhangwei@mica.dev".into(),
      },
      MentionCandidate {
        user_id: carol,
        display_name: "Carol".into(),
        email: "carol.chen@mica.dev".into(),
      },
    ];

    // Alice mentions `@张伟`, `@carol.chen`, self `@Alice`, plus explicit outsider (must be ignored).
    let ids = extract_mentioned_user_ids(
      "请 @张伟 和 @carol.chen 评审，顺便 @Alice 自己看下",
      &members,
      &[outsider],
      alice,
    );
    assert_eq!(ids, vec![bob, carol]);
  }
}
