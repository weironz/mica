//! JSON response parsers for cloud REST API payloads.

use super::*;

pub(super) fn j_str(v: &Value, key: &str) -> String {
  v.get(key)
    .and_then(Value::as_str)
    .unwrap_or_default()
    .to_string()
}

pub(super) fn j_opt_str(v: &Value, key: &str) -> Option<String> {
  v.get(key).and_then(Value::as_str).map(String::from)
}

pub(super) fn format_health_summary(raw_body: &str) -> String {
  let trimmed = raw_body.trim();
  if let Ok(val) = serde_json::from_str::<Value>(trimmed)
    && let Some(status) = val.get("status").and_then(Value::as_str)
  {
    return match val.get("version").and_then(Value::as_str) {
      Some(version) => format!("{status} (v{version})"),
      None => status.to_string(),
    };
  }
  if trimmed.is_empty() {
    "ok".to_string()
  } else {
    trimmed.to_string()
  }
}

pub(super) fn parse_probe_meta(raw_body: &str) -> ServerProbeMeta {
  let Ok(val) = serde_json::from_str::<Value>(raw_body.trim()) else {
    return ServerProbeMeta {
      reachable: true,
      version: None,
      registration_open: None,
    };
  };
  ServerProbeMeta {
    reachable: true,
    version: j_opt_str(&val, "version"),
    registration_open: val.get("registration_open").and_then(Value::as_bool),
  }
}

pub(super) fn parse_register_user(raw_body: &str, email: &str, display_name: &str) -> CloudUser {
  let fallback = if display_name.is_empty() {
    email
  } else {
    display_name
  };
  let Ok(val) = serde_json::from_str::<Value>(raw_body.trim()) else {
    return CloudUser {
      id: None,
      email: email.into(),
      display_name: fallback.into(),
      verified: false,
      avatar_version: None,
    };
  };
  if let Some(u) = val.get("user") {
    return CloudUser {
      id: j_opt_str(u, "id"),
      email: j_opt_str(u, "email").unwrap_or_else(|| email.into()),
      display_name: j_opt_str(u, "display_name").unwrap_or_else(|| fallback.into()),
      verified: val.get("verified").and_then(Value::as_bool).unwrap_or(true),
      avatar_version: j_opt_str(u, "avatar_version")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty()),
    };
  }
  CloudUser {
    id: j_opt_str(&val, "id"),
    email: j_opt_str(&val, "email").unwrap_or_else(|| email.into()),
    display_name: j_opt_str(&val, "display_name").unwrap_or_else(|| fallback.into()),
    verified: val
      .get("verified")
      .and_then(Value::as_bool)
      .unwrap_or(false),
    avatar_version: j_opt_str(&val, "avatar_version")
      .map(|s| s.trim().to_string())
      .filter(|s| !s.is_empty()),
  }
}

pub(super) fn parse_share_state(raw_body: &str, base_url: &str) -> Result<ShareState, String> {
  let val: Value =
    serde_json::from_str(raw_body.trim()).map_err(|e| format!("invalid share response: {e}"))?;
  let shared = val.get("shared").and_then(Value::as_bool).unwrap_or(false);
  let token = j_opt_str(&val, "token")
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty());
  let slug = j_opt_str(&val, "slug")
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty());
  let has_password = val
    .get("has_password")
    .and_then(Value::as_bool)
    .unwrap_or(false);
  let expires_at = j_opt_str(&val, "expires_at")
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty());
  let url = j_opt_str(&val, "url")
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty())
    .or_else(|| {
      shared
        .then(|| {
          slug
            .as_deref()
            .or(token.as_deref())
            .map(|t| format!("{}/s/{t}", base_url.trim_end_matches('/')))
        })
        .flatten()
    });
  Ok(ShareState {
    shared,
    token,
    url,
    slug,
    has_password,
    expires_at,
  })
}

pub(super) fn parse_comment_item(val: &Value) -> CommentItem {
  CommentItem {
    id: j_str(val, "id"),
    author_id: j_str(val, "author_id"),
    author_name: j_str(val, "author_name"),
    body: j_str(val, "body"),
    created_at: j_str(val, "created_at"),
    edited_at: j_opt_str(val, "edited_at"),
  }
}

pub(super) fn parse_comment_thread(val: &Value) -> Result<CommentThread, String> {
  let status = j_opt_str(val, "status").unwrap_or_else(|| "open".into());
  let resolved = val
    .get("resolved")
    .and_then(Value::as_bool)
    .unwrap_or_else(|| status.eq_ignore_ascii_case("resolved"));
  let anchor = val.get("anchor");
  let a_str = |k: &str| {
    anchor
      .and_then(|a| a.get(k))
      .or_else(|| val.get(k))
      .and_then(Value::as_str)
      .map(String::from)
  };
  let a_u32 = |k: &str| {
    anchor
      .and_then(|a| a.get(k))
      .or_else(|| val.get(k))
      .and_then(Value::as_u64)
      .map(|n| n as u32)
  };
  let comments = val
    .get("comments")
    .and_then(Value::as_array)
    .map(|arr| arr.iter().map(parse_comment_item).collect())
    .unwrap_or_default();

  Ok(CommentThread {
    id: j_str(val, "id"),
    status,
    quote: j_str(val, "quote"),
    created_by: j_str(val, "created_by"),
    created_at: j_str(val, "created_at"),
    resolved,
    resolved_by: j_opt_str(val, "resolved_by"),
    resolved_at: j_opt_str(val, "resolved_at"),
    start_block: a_str("start_block"),
    start_offset: a_u32("start_offset"),
    end_block: a_str("end_block"),
    end_offset: a_u32("end_offset"),
    comments,
  })
}

pub(super) fn parse_comment_threads(raw_body: &str) -> Result<Vec<CommentThread>, String> {
  let val: Value =
    serde_json::from_str(raw_body.trim()).map_err(|e| format!("invalid comments response: {e}"))?;
  let arr = val
    .get("threads")
    .and_then(Value::as_array)
    .or_else(|| val.as_array())
    .ok_or_else(|| "comments response missing threads array".to_string())?;
  arr.iter().map(parse_comment_thread).collect()
}

pub(super) fn parse_token_info(val: &Value) -> ApiTokenInfo {
  let can_write = val
    .get("can_write")
    .and_then(Value::as_bool)
    .unwrap_or_else(|| {
      val
        .get("scopes")
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().any(|s| s.as_str() == Some("write")))
    });
  let workspace_ids = val
    .get("workspace_ids")
    .and_then(Value::as_array)
    .map(|arr| {
      arr
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect::<Vec<_>>()
    });
  ApiTokenInfo {
    id: j_str(val, "id"),
    name: j_str(val, "name"),
    can_write,
    workspace_ids,
    created_at: j_str(val, "created_at"),
    expires_at: j_opt_str(val, "expires_at"),
    last_used_at: j_opt_str(val, "last_used_at"),
  }
}

pub(super) fn parse_token_list(raw_body: &str) -> Result<Vec<ApiTokenInfo>, String> {
  let val: Value =
    serde_json::from_str(raw_body.trim()).map_err(|e| format!("invalid token list: {e}"))?;
  let arr = val
    .get("tokens")
    .and_then(Value::as_array)
    .or_else(|| val.as_array())
    .ok_or_else(|| "token list response missing tokens array".to_string())?;
  Ok(arr.iter().map(parse_token_info).collect())
}

pub(super) fn parse_single_token(raw_body: &str) -> Result<ApiTokenInfo, String> {
  let val: Value =
    serde_json::from_str(raw_body.trim()).map_err(|e| format!("invalid token response: {e}"))?;
  Ok(parse_token_info(&val))
}

pub(super) fn parse_created_token(raw_body: &str) -> Result<CreatedApiToken, String> {
  let val: Value =
    serde_json::from_str(raw_body.trim()).map_err(|e| format!("invalid created token: {e}"))?;
  Ok(CreatedApiToken {
    info: parse_token_info(&val),
    token: j_str(&val, "token"),
  })
}

pub(super) fn parse_ai_providers(raw_body: &str) -> Result<Vec<AiProviderConfig>, String> {
  let val: Value = serde_json::from_str(raw_body.trim())
    .map_err(|e| format!("invalid AI settings response: {e}"))?;
  let active_id = j_str(&val, "provider_id");
  let active_hint = j_str(&val, "key_hint");

  if let Some(arr) = val
    .get("configured_providers")
    .and_then(Value::as_array)
    .filter(|a| !a.is_empty())
  {
    return Ok(
      arr
        .iter()
        .map(|item| {
          let id = j_opt_str(item, "provider_id")
            .or_else(|| j_opt_str(item, "id"))
            .unwrap_or_default();
          let name = j_opt_str(item, "name")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| id.clone());
          let active = item
            .get("active")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| !active_id.is_empty() && id == active_id);
          let key_tail = j_opt_str(item, "key_tail")
            .or_else(|| j_opt_str(item, "key_hint"))
            .unwrap_or_else(|| {
              if active {
                active_hint.clone()
              } else {
                String::new()
              }
            });
          AiProviderConfig {
            id,
            name,
            base_url: j_str(item, "base_url"),
            protocol: j_opt_str(item, "protocol")
              .or_else(|| j_opt_str(item, "provider"))
              .unwrap_or_else(|| "openai".into()),
            has_key: item
              .get("has_key")
              .and_then(Value::as_bool)
              .unwrap_or(false),
            key_tail,
            model: j_str(item, "model"),
            active,
          }
        })
        .collect(),
    );
  }

  if val
    .get("configured")
    .and_then(Value::as_bool)
    .unwrap_or(false)
    && !active_id.is_empty()
  {
    return Ok(vec![AiProviderConfig {
      id: active_id.clone(),
      name: active_id,
      base_url: j_str(&val, "base_url"),
      protocol: j_opt_str(&val, "provider").unwrap_or_else(|| "openai".into()),
      has_key: val.get("has_key").and_then(Value::as_bool).unwrap_or(false),
      key_tail: active_hint,
      model: j_str(&val, "model"),
      active: true,
    }]);
  }
  Ok(Vec::new())
}

pub(super) fn parse_member_list(raw_body: &str) -> Result<Vec<WorkspaceMemberInfo>, String> {
  let val: Value =
    serde_json::from_str(raw_body.trim()).map_err(|e| format!("invalid members response: {e}"))?;
  let arr = val
    .get("members")
    .and_then(Value::as_array)
    .or_else(|| val.as_array())
    .ok_or_else(|| "members response missing members array".to_string())?;
  Ok(
    arr
      .iter()
      .map(|m| WorkspaceMemberInfo {
        user_id: j_str(m, "user_id"),
        email: j_str(m, "email"),
        display_name: j_str(m, "display_name"),
        role: j_opt_str(m, "role").unwrap_or_else(|| "viewer".into()),
        joined_at: j_str(m, "joined_at"),
        avatar_version: j_opt_str(m, "avatar_version"),
      })
      .collect(),
  )
}

pub(super) fn parse_invitation(val: &Value) -> WorkspaceInvitationInfo {
  WorkspaceInvitationInfo {
    id: j_str(val, "id"),
    workspace_id: j_str(val, "workspace_id"),
    workspace_name: j_opt_str(val, "workspace_name"),
    email: j_opt_str(val, "email"),
    role: j_opt_str(val, "role").unwrap_or_else(|| "viewer".into()),
    invited_by: j_opt_str(val, "invited_by_name").or_else(|| j_opt_str(val, "invited_by")),
    created_at: j_str(val, "created_at"),
  }
}

pub(super) fn parse_invitation_list(
  raw_body: &str,
) -> Result<Vec<WorkspaceInvitationInfo>, String> {
  let val: Value = serde_json::from_str(raw_body.trim())
    .map_err(|e| format!("invalid invitations response: {e}"))?;
  let arr = val
    .get("invitations")
    .and_then(Value::as_array)
    .or_else(|| val.as_array())
    .ok_or_else(|| "invitations response missing invitations array".to_string())?;
  Ok(arr.iter().map(parse_invitation).collect())
}

pub(super) fn parse_graph_payload(raw_body: &str) -> Result<CloudGraphPayload, String> {
  let val: Value =
    serde_json::from_str(raw_body.trim()).map_err(|e| format!("invalid graph response: {e}"))?;
  let nodes = val
    .get("nodes")
    .and_then(Value::as_array)
    .map(|arr| {
      arr
        .iter()
        .map(|n| CloudGraphNode {
          view_id: j_str(n, "view_id"),
          name: j_str(n, "name"),
          degree: n.get("degree").and_then(Value::as_i64).unwrap_or(0),
        })
        .collect()
    })
    .unwrap_or_default();
  let edges = val
    .get("edges")
    .and_then(Value::as_array)
    .map(|arr| {
      arr
        .iter()
        .map(|e| CloudGraphEdge {
          source: j_str(e, "source"),
          target: j_str(e, "target"),
        })
        .collect()
    })
    .unwrap_or_default();
  Ok(CloudGraphPayload {
    nodes,
    edges,
    unlinked: val.get("unlinked").and_then(Value::as_i64).unwrap_or(0),
  })
}
