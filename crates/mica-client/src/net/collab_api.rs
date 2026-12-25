//! Sharing, comments, API tokens, AI providers, members, invitations, graph, and file APIs.

use super::*;

fn share_update_payload(opts: &ShareUpdateOptions) -> Value {
  let mut obj = serde_json::Map::new();
  if opts.clear_slug {
    obj.insert("clear_slug".to_string(), json!(true));
  } else if let Some(ref s) = opts.slug {
    obj.insert("slug".to_string(), json!(s));
  }
  if opts.clear_password {
    obj.insert("clear_password".to_string(), json!(true));
  } else if let Some(ref p) = opts.password {
    obj.insert("password".to_string(), json!(p));
  }
  if opts.clear_expiry {
    obj.insert("clear_expiry".to_string(), json!(true));
  } else if let Some(days) = opts.expires_in_days {
    obj.insert("expires_in_days".to_string(), json!(days));
  }
  Value::Object(obj)
}

impl CloudConnector {
  // ── Document Sharing ────────────────────────────────────────────────────

  /// Query current public share state for a cloud document.
  pub async fn get_share(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
  ) -> Result<ShareState, String> {
    let body = self
      .authed_get(
        &format!("/api/workspaces/{workspace_id}/documents/{document_id}/share"),
        API_TIMEOUT_SECS,
      )
      .await?;
    parse_share_state(&body, self.endpoints.base_url())
  }

  /// Create or retrieve the active public share link for a cloud document.
  pub async fn create_share(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
  ) -> Result<ShareState, String> {
    let body = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/documents/{document_id}/share"),
        &json!({}),
        API_TIMEOUT_SECS,
      )
      .await?;
    parse_share_state(&body, self.endpoints.base_url())
  }

  /// Update slug / password / expiration on an active document share (`PATCH .../share`).
  pub async fn update_share(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
    opts: &ShareUpdateOptions,
  ) -> Result<ShareState, String> {
    let payload = share_update_payload(opts);
    let body = self
      .authed_patch_json(
        &format!("/api/workspaces/{workspace_id}/documents/{document_id}/share"),
        &payload,
        API_TIMEOUT_SECS,
      )
      .await?;
    parse_share_state(&body, self.endpoints.base_url())
  }

  /// Revoke the active public share link for a cloud document.
  pub async fn delete_share(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
  ) -> Result<ShareState, String> {
    let body = self
      .authed_delete(
        &format!("/api/workspaces/{workspace_id}/documents/{document_id}/share"),
        API_TIMEOUT_SECS,
      )
      .await?;
    if body.trim().is_empty() {
      return Ok(ShareState::default());
    }
    parse_share_state(&body, self.endpoints.base_url())
  }

  /// Update slug / password / expiration on an active folder share (`PATCH .../share`).
  pub async fn update_folder_share(
    &self,
    workspace_id: Uuid,
    view_id: Uuid,
    opts: &ShareUpdateOptions,
  ) -> Result<ShareState, String> {
    let payload = share_update_payload(opts);
    let body = self
      .authed_patch_json(
        &format!("/api/workspaces/{workspace_id}/views/{view_id}/share"),
        &payload,
        API_TIMEOUT_SECS,
      )
      .await?;
    parse_share_state(&body, self.endpoints.base_url())
  }

  /// Query current public share state for a cloud folder view.
  pub async fn get_folder_share(
    &self,
    workspace_id: Uuid,
    view_id: Uuid,
  ) -> Result<ShareState, String> {
    let body = self
      .authed_get(
        &format!("/api/workspaces/{workspace_id}/views/{view_id}/share"),
        API_TIMEOUT_SECS,
      )
      .await?;
    parse_share_state(&body, self.endpoints.base_url())
  }

  /// Create or retrieve the active public share link for a cloud folder view.
  pub async fn create_folder_share(
    &self,
    workspace_id: Uuid,
    view_id: Uuid,
  ) -> Result<ShareState, String> {
    let body = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/views/{view_id}/share"),
        &json!({}),
        API_TIMEOUT_SECS,
      )
      .await?;
    parse_share_state(&body, self.endpoints.base_url())
  }

  /// Revoke the active public share link for a cloud folder view.
  pub async fn delete_folder_share(
    &self,
    workspace_id: Uuid,
    view_id: Uuid,
  ) -> Result<ShareState, String> {
    let body = self
      .authed_delete(
        &format!("/api/workspaces/{workspace_id}/views/{view_id}/share"),
        API_TIMEOUT_SECS,
      )
      .await?;
    if body.trim().is_empty() {
      return Ok(ShareState::default());
    }
    parse_share_state(&body, self.endpoints.base_url())
  }

  // ── Document Comments ───────────────────────────────────────────────────

  /// List comment threads for a cloud document.
  pub async fn list_comments(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
  ) -> Result<Vec<CommentThread>, String> {
    let body = self
      .authed_get(
        &format!("/api/workspaces/{workspace_id}/documents/{document_id}/comments"),
        API_TIMEOUT_SECS,
      )
      .await?;
    parse_comment_threads(&body)
  }

  /// Create a new anchored comment thread on a cloud document.
  #[allow(clippy::too_many_arguments)]
  pub async fn create_comment(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
    start_block: &str,
    start_offset: u32,
    end_block: &str,
    end_offset: u32,
    quote: &str,
    body: &str,
  ) -> Result<CommentThread, String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
      return Err("comment body cannot be empty".to_string());
    }
    let payload = json!({
      "start_block": start_block, "start_offset": start_offset,
      "end_block": end_block, "end_offset": end_offset,
      "quote": quote, "body": trimmed,
    });
    let resp = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/documents/{document_id}/comments"),
        &payload,
        API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value =
      serde_json::from_str(&resp).map_err(|e| format!("invalid create comment response: {e}"))?;
    parse_comment_thread(val.get("thread").unwrap_or(&val))
  }

  /// Reply to an existing comment thread.
  pub async fn reply_comment(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
    thread_id: Uuid,
    body: &str,
  ) -> Result<CommentItem, String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
      return Err("reply body cannot be empty".to_string());
    }
    let resp = self
      .authed_post_json(
        &format!(
          "/api/workspaces/{workspace_id}/documents/{document_id}/comments/{thread_id}/reply"
        ),
        &json!({ "body": trimmed }),
        API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value =
      serde_json::from_str(&resp).map_err(|e| format!("invalid comment reply response: {e}"))?;
    Ok(parse_comment_item(val.get("comment").unwrap_or(&val)))
  }

  /// Mark a comment thread resolved or reopened.
  pub async fn resolve_comment(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
    thread_id: Uuid,
    resolved: bool,
  ) -> Result<(), String> {
    self
      .authed_post_json(
        &format!(
          "/api/workspaces/{workspace_id}/documents/{document_id}/comments/{thread_id}/resolve"
        ),
        &json!({ "resolved": resolved }),
        API_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  /// Delete a comment thread.
  pub async fn delete_comment(
    &self,
    workspace_id: Uuid,
    document_id: Uuid,
    thread_id: Uuid,
  ) -> Result<(), String> {
    self
      .authed_delete(
        &format!("/api/workspaces/{workspace_id}/documents/{document_id}/comments/{thread_id}"),
        API_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  // ── Personal Access Tokens ──────────────────────────────────────────────

  /// List Personal Access Tokens for the signed-in user.
  pub async fn list_tokens(&self) -> Result<Vec<ApiTokenInfo>, String> {
    parse_token_list(
      &self
        .authed_get("/api/auth/tokens", API_TIMEOUT_SECS)
        .await?,
    )
  }

  /// Mint a new Personal Access Token (`POST /api/auth/tokens`).
  pub async fn create_token(
    &self,
    name: &str,
    can_write: bool,
    expires_in_days: Option<i64>,
  ) -> Result<CreatedApiToken, String> {
    self
      .create_token_scoped(name, can_write, expires_in_days, None)
      .await
  }

  /// Mint a new Personal Access Token, optionally restricted to `workspace_ids`.
  pub async fn create_token_scoped(
    &self,
    name: &str,
    can_write: bool,
    expires_in_days: Option<i64>,
    workspace_ids: Option<&[String]>,
  ) -> Result<CreatedApiToken, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
      return Err("token name cannot be empty".to_string());
    }
    let scopes = if can_write {
      vec!["read", "write"]
    } else {
      vec!["read"]
    };
    let mut payload = json!({ "name": trimmed, "scopes": scopes });
    if let Some(days) = expires_in_days {
      payload["expires_in_days"] = json!(days);
    }
    if let Some(ws_ids) = workspace_ids {
      payload["workspace_ids"] = json!(ws_ids);
    }
    parse_created_token(
      &self
        .authed_post_json("/api/auth/tokens", &payload, API_TIMEOUT_SECS)
        .await?,
    )
  }

  /// Update an existing Personal Access Token in place (`PATCH /api/auth/tokens/{id}`)
  /// without rotating its secret.
  pub async fn update_token_scoped(
    &self,
    token_id: &str,
    name: &str,
    can_write: bool,
    workspace_ids: Option<&[String]>,
  ) -> Result<ApiTokenInfo, String> {
    let tid = token_id.trim();
    if tid.is_empty() {
      return Err("token id cannot be empty".to_string());
    }
    let trimmed = name.trim();
    if trimmed.is_empty() {
      return Err("token name cannot be empty".to_string());
    }
    let scopes = if can_write {
      vec!["read", "write"]
    } else {
      vec!["read"]
    };
    let payload = match workspace_ids {
      Some(ids) => json!({ "name": trimmed, "scopes": scopes, "workspace_ids": ids }),
      None => json!({ "name": trimmed, "scopes": scopes, "clear_workspace_ids": true }),
    };
    parse_single_token(
      &self
        .authed_patch_json(
          &format!("/api/auth/tokens/{tid}"),
          &payload,
          API_TIMEOUT_SECS,
        )
        .await?,
    )
  }

  /// Revoke an existing Personal Access Token (`DELETE /api/auth/tokens/{id}`).
  pub async fn revoke_token(&self, token_id: &str) -> Result<(), String> {
    let trimmed = token_id.trim();
    if trimmed.is_empty() {
      return Err("token id cannot be empty".to_string());
    }
    self
      .authed_delete(&format!("/api/auth/tokens/{trimmed}"), API_TIMEOUT_SECS)
      .await?;
    Ok(())
  }

  /// Query current account TOTP 2FA status (`GET /api/auth/totp`).
  pub async fn get_totp_status(&self) -> Result<TotpStatus, String> {
    let raw = self.authed_get("/api/auth/totp", API_TIMEOUT_SECS).await?;
    serde_json::from_str(raw.trim()).map_err(|e| format!("invalid totp status: {e}"))
  }

  /// Start TOTP 2FA enrollment (`POST /api/auth/totp/setup`).
  pub async fn setup_totp(&self) -> Result<TotpSetup, String> {
    let raw = self
      .authed_post_json("/api/auth/totp/setup", &json!({}), API_TIMEOUT_SECS)
      .await?;
    serde_json::from_str(raw.trim()).map_err(|e| format!("invalid totp setup: {e}"))
  }

  /// Verify a 6-digit TOTP code and activate 2FA (`POST /api/auth/totp/verify`).
  pub async fn verify_totp(&self, code: &str) -> Result<TotpStatus, String> {
    let raw = self
      .authed_post_json(
        "/api/auth/totp/verify",
        &json!({ "code": code.trim() }),
        API_TIMEOUT_SECS,
      )
      .await?;
    serde_json::from_str(raw.trim()).map_err(|e| format!("invalid totp verify: {e}"))
  }

  /// Disable TOTP 2FA (`DELETE /api/auth/totp`).
  pub async fn disable_totp(&self, password: &str, code: &str) -> Result<(), String> {
    self
      .authed_delete_json(
        "/api/auth/totp",
        &json!({ "password": password, "code": code.trim() }),
        API_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  /// List active signed-in device sessions (`GET /api/auth/sessions`).
  pub async fn list_sessions(&self) -> Result<Vec<ActiveSession>, String> {
    let raw = self
      .authed_get("/api/auth/sessions", API_TIMEOUT_SECS)
      .await?;
    let val: Value =
      serde_json::from_str(raw.trim()).map_err(|e| format!("invalid sessions response: {e}"))?;
    let sessions = val
      .get("sessions")
      .cloned()
      .unwrap_or_else(|| Value::Array(Vec::new()));
    serde_json::from_value(sessions).map_err(|e| format!("invalid sessions list: {e}"))
  }

  /// Remotely sign out a single device session family (`DELETE /api/auth/sessions/{family_id}`).
  pub async fn revoke_session(&self, family_id: &str) -> Result<(), String> {
    let trimmed = family_id.trim();
    if trimmed.is_empty() {
      return Err("family_id cannot be empty".to_string());
    }
    self
      .authed_delete(&format!("/api/auth/sessions/{trimmed}"), API_TIMEOUT_SECS)
      .await?;
    Ok(())
  }

  // ── AI Settings & Completion ────────────────────────────────────────────

  /// List configured AI providers from `GET /api/ai/settings`.
  pub async fn list_ai_providers(&self) -> Result<Vec<AiProviderConfig>, String> {
    parse_ai_providers(
      &self
        .authed_get("/api/ai/settings", API_TIMEOUT_SECS)
        .await?,
    )
  }

  /// Save or activate an AI provider via `PATCH /api/ai/settings`.
  pub async fn save_ai_provider(
    &self,
    config: &AiProviderConfig,
    api_key: Option<&str>,
  ) -> Result<Vec<AiProviderConfig>, String> {
    let mut payload = json!({
      "provider_id": config.id,
      "provider": config.protocol,
      "base_url": config.base_url,
      "model": config.model,
    });
    if let Some(key) = api_key {
      payload["api_key"] = json!(key);
    }
    parse_ai_providers(
      &self
        .authed_patch_json("/api/ai/settings", &payload, API_TIMEOUT_SECS)
        .await?,
    )
  }

  /// Delete a configured AI provider via `DELETE /api/ai/providers/{id}`.
  pub async fn delete_ai_provider(
    &self,
    provider_id: &str,
  ) -> Result<Vec<AiProviderConfig>, String> {
    let trimmed = provider_id.trim();
    if trimmed.is_empty() {
      return Err("provider_id cannot be empty".to_string());
    }
    parse_ai_providers(
      &self
        .authed_delete(&format!("/api/ai/providers/{trimmed}"), API_TIMEOUT_SECS)
        .await?,
    )
  }

  /// Fetch live available models from an AI provider via `POST /api/ai/models`.
  pub async fn fetch_ai_models(
    &self,
    provider_id: Option<&str>,
    base_url: &str,
    protocol: &str,
    api_key: Option<&str>,
  ) -> Result<Vec<String>, String> {
    let mut payload = json!({ "base_url": base_url.trim(), "provider": protocol.trim() });
    if let Some(pid) = provider_id.map(str::trim).filter(|s| !s.is_empty()) {
      payload["provider_id"] = json!(pid);
    }
    if let Some(key) = api_key.map(str::trim).filter(|s| !s.is_empty()) {
      payload["api_key"] = json!(key);
    }
    let body = self
      .authed_post_json("/api/ai/models", &payload, API_TIMEOUT_SECS)
      .await?;
    let val: Value =
      serde_json::from_str(&body).map_err(|e| format!("invalid AI models response: {e}"))?;
    Ok(
      val
        .get("models")
        .and_then(Value::as_array)
        .map(|arr| {
          arr
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect()
        })
        .unwrap_or_default(),
    )
  }

  /// Execute an AI writing prompt against the cloud server (`POST /api/ai/complete`),
  /// cleanly returning an error when offline, unauthenticated, or unconfigured.
  pub async fn stream_ai_prompt(&self, system: &str, prompt: &str) -> Result<String, String> {
    let prompt_t = prompt.trim();
    if prompt_t.is_empty() {
      return Err("prompt cannot be empty".to_string());
    }
    if self.endpoints.base_url().is_empty() || !self.is_authenticated() {
      return Err("AI assistant requires a signed-in cloud connection".to_string());
    }
    let mut payload = json!({ "prompt": prompt_t });
    if !system.trim().is_empty() {
      payload["system"] = json!(system.trim());
    }
    let body = self
      .authed_post_json("/api/ai/complete", &payload, AI_TIMEOUT_SECS)
      .await
      .map_err(|e| format!("AI request unavailable: {e}"))?;
    let val: Value =
      serde_json::from_str(&body).map_err(|e| format!("invalid AI completion response: {e}"))?;
    let text = val
      .get("text")
      .and_then(Value::as_str)
      .ok_or_else(|| "AI completion response missing text".to_string())?;
    if text.trim().is_empty() {
      return Err("AI returned an empty response".to_string());
    }
    Ok(text.to_string())
  }

  // ── Usage Statistics ─────────────────────────────────────────────────────

  /// Fetch global & per-workspace usage statistics (`GET /api/stats/overview`).
  pub async fn get_usage_overview(&self) -> Result<mica_core::UsageStatsOverview, String> {
    let body = self
      .authed_get("/api/stats/overview", API_TIMEOUT_SECS)
      .await?;
    serde_json::from_str(&body).map_err(|e| format!("invalid usage stats overview response: {e}"))
  }

  // ── Collaboration Notifications & Activity Feed ──────────────────────────

  /// `GET /api/workspaces/{ws}/notifications`
  pub async fn list_notifications(&self, workspace_id: Uuid) -> Result<NotificationsFeed, String> {
    let body = self
      .authed_get(
        &format!("/api/workspaces/{workspace_id}/notifications"),
        API_TIMEOUT_SECS,
      )
      .await?;
    serde_json::from_str(&body).map_err(|e| format!("invalid notifications json: {e}"))
  }

  /// `POST /api/workspaces/{ws}/notifications/read`
  pub async fn mark_notifications_read(
    &self,
    workspace_id: Uuid,
    notification_id: Option<Uuid>,
  ) -> Result<i64, String> {
    let body = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/notifications/read"),
        &json!({ "notification_id": notification_id }),
        API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value =
      serde_json::from_str(&body).map_err(|e| format!("invalid mark_read json: {e}"))?;
    Ok(val.get("unread_count").and_then(Value::as_i64).unwrap_or(0))
  }

  /// `GET /api/workspaces/{ws}/activity`
  pub async fn list_workspace_activity(
    &self,
    workspace_id: Uuid,
  ) -> Result<Vec<WorkspaceActivityItem>, String> {
    let body = self
      .authed_get(
        &format!("/api/workspaces/{workspace_id}/activity"),
        API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value =
      serde_json::from_str(&body).map_err(|e| format!("invalid activity json: {e}"))?;
    let items_val = val
      .get("items")
      .cloned()
      .unwrap_or_else(|| Value::Array(Vec::new()));
    serde_json::from_value(items_val).map_err(|e| format!("invalid activity items: {e}"))
  }

  /// Fetch writing activity trend & 180-day heatmap (`GET /api/stats/activity`).
  pub async fn get_usage_activity(
    &self,
    range: &str,
    tz_offset_minutes: i32,
    workspace_id: Option<&str>,
    include_imports: bool,
  ) -> Result<mica_core::UsageStatsActivity, String> {
    let mut path = format!(
      "/api/stats/activity?range={range}&tz_offset={tz_offset_minutes}&include_imports={include_imports}"
    );
    if let Some(ws_id) = workspace_id.filter(|s| !s.trim().is_empty()) {
      path.push_str("&workspace_id=");
      path.push_str(ws_id.trim());
    }
    let body = self.authed_get(&path, API_TIMEOUT_SECS).await?;
    serde_json::from_str(&body).map_err(|e| format!("invalid usage stats activity response: {e}"))
  }

  // ── Workspace Members & Invitations ─────────────────────────────────────

  /// List members of `workspace_id` (`GET /api/workspaces/{ws}/members`).
  pub async fn list_members(&self, workspace_id: Uuid) -> Result<Vec<WorkspaceMemberInfo>, String> {
    parse_member_list(
      &self
        .authed_get(
          &format!("/api/workspaces/{workspace_id}/members"),
          API_TIMEOUT_SECS,
        )
        .await?,
    )
  }

  /// Invite a user by email into `workspace_id` (`POST /api/workspaces/{ws}/members`).
  pub async fn invite_member(
    &self,
    workspace_id: Uuid,
    email: &str,
    role: &str,
  ) -> Result<WorkspaceInvitationInfo, String> {
    let email_t = email.trim();
    if email_t.is_empty() {
      return Err("email is required".to_string());
    }
    let role_t = if role.trim().is_empty() {
      "editor"
    } else {
      role.trim()
    };
    let body = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/members"),
        &json!({ "email": email_t, "role": role_t }),
        API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value =
      serde_json::from_str(&body).map_err(|e| format!("invalid invite response: {e}"))?;
    Ok(parse_invitation(val.get("invitation").unwrap_or(&val)))
  }

  /// List pending invitations sent for `workspace_id` (`GET /api/workspaces/{ws}/invitations`).
  pub async fn list_invitations(
    &self,
    workspace_id: Uuid,
  ) -> Result<Vec<WorkspaceInvitationInfo>, String> {
    parse_invitation_list(
      &self
        .authed_get(
          &format!("/api/workspaces/{workspace_id}/invitations"),
          API_TIMEOUT_SECS,
        )
        .await?,
    )
  }

  /// Fetch workspace storage usage `(bytes_used, quota_bytes)` (`GET /api/workspaces/{ws}/usage`).
  pub async fn workspace_usage(&self, workspace_id: Uuid) -> Result<(u64, u64), String> {
    let body = self
      .authed_get(
        &format!("/api/workspaces/{workspace_id}/usage"),
        API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value =
      serde_json::from_str(body.trim()).map_err(|e| format!("invalid usage response: {e}"))?;
    let used = val.get("bytes_used").and_then(Value::as_u64).unwrap_or(0);
    let quota = val.get("quota_bytes").and_then(Value::as_u64).unwrap_or(0);
    Ok((used, quota))
  }

  /// Revoke a pending workspace invitation (`DELETE /api/workspaces/{ws}/invitations/{id}`).
  pub async fn revoke_invitation(
    &self,
    workspace_id: Uuid,
    invitation_id: &str,
  ) -> Result<(), String> {
    self
      .authed_delete(
        &format!("/api/workspaces/{workspace_id}/invitations/{invitation_id}"),
        API_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  /// Change a workspace member's role (`PATCH /api/workspaces/{ws}/members/{user_id}`).
  pub async fn update_member_role(
    &self,
    workspace_id: Uuid,
    user_id: &str,
    role: &str,
  ) -> Result<(), String> {
    self
      .authed_patch_json(
        &format!("/api/workspaces/{workspace_id}/members/{user_id}"),
        &json!({ "role": role }),
        API_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  /// Remove a member from a workspace (`DELETE /api/workspaces/{ws}/members/{user_id}`).
  pub async fn remove_member(&self, workspace_id: Uuid, user_id: &str) -> Result<(), String> {
    self
      .authed_delete(
        &format!("/api/workspaces/{workspace_id}/members/{user_id}"),
        API_TIMEOUT_SECS,
      )
      .await?;
    Ok(())
  }

  /// List pending invitations addressed to the signed-in user (`GET /api/invitations`).
  pub async fn list_received_invitations(&self) -> Result<Vec<WorkspaceInvitationInfo>, String> {
    parse_invitation_list(
      &self
        .authed_get("/api/invitations", API_TIMEOUT_SECS)
        .await?,
    )
  }

  // ── Knowledge Graph ─────────────────────────────────────────────────────

  /// Fetch the page-link graph for `workspace_id` (`GET /api/workspaces/{ws}/graph`).
  pub async fn fetch_graph(&self, workspace_id: Uuid) -> Result<CloudGraphPayload, String> {
    parse_graph_payload(
      &self
        .authed_get(
          &format!("/api/workspaces/{workspace_id}/graph"),
          API_TIMEOUT_SECS,
        )
        .await?,
    )
  }

  // ── Cloud Files / Images ────────────────────────────────────────────────

  /// Build the permanent capability blob URL for `file_id` on this connector's server.
  pub fn file_blob_url(&self, workspace_id: Uuid, file_id: &str, name: Option<&str>) -> String {
    build_file_blob_url(self.endpoints.base_url(), workspace_id, file_id, name)
  }

  /// Upload image bytes to `workspace_id` using the server's 3-step presign/PUT/complete
  /// flow (`POST /files/presign` → `PUT <signed>` → `POST /files/complete`), handling
  /// SHA-256 deduplication (`existing`) and write-once retry (`HTTP 412`).
  pub async fn upload_image(
    &self,
    workspace_id: Uuid,
    file_name: &str,
    mime_type: &str,
    bytes: &[u8],
  ) -> Result<UploadedFile, String> {
    if bytes.is_empty() {
      return Err("image bytes are empty".to_string());
    }
    let clean_name = if file_name.trim().is_empty() {
      "image.png"
    } else {
      file_name.trim()
    };
    let hash = sha256_hex(bytes);
    let presign_raw = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/files/presign"),
        &json!({
          "file_name": clean_name,
          "mime_type": mime_type,
          "byte_size": bytes.len() as i64,
          "content_hash": hash,
        }),
        API_TIMEOUT_SECS,
      )
      .await?;
    let presign_val: Value =
      serde_json::from_str(&presign_raw).map_err(|e| format!("invalid presign response: {e}"))?;

    if let Some(existing) = presign_val.get("existing").filter(|v| v.is_object()) {
      return parse_uploaded_file_value(existing, clean_name);
    }

    let object_key = presign_val
      .get("object_key")
      .and_then(Value::as_str)
      .ok_or_else(|| "presign response missing object_key".to_string())?;
    let upload = presign_val
      .get("upload")
      .and_then(Value::as_object)
      .ok_or_else(|| "presign response missing upload details".to_string())?;
    let upload_url = upload
      .get("upload_url")
      .and_then(Value::as_str)
      .ok_or_else(|| "presign response missing upload_url".to_string())?;
    let content_type = upload
      .get("content_type")
      .and_then(Value::as_str)
      .unwrap_or(mime_type);
    let if_none_match = upload
      .get("if_none_match")
      .and_then(Value::as_str)
      .unwrap_or("*");
    let checksum_sha256 = upload
      .get("checksum_sha256")
      .and_then(Value::as_str)
      .unwrap_or("");

    let mut headers = vec![
      ("Content-Type", content_type),
      ("If-None-Match", if_none_match),
    ];
    if !checksum_sha256.is_empty() {
      headers.push(("x-amz-checksum-sha256", checksum_sha256));
    }
    let status = put_presigned_bytes(upload_url, &headers, bytes, 60).await?;
    if !(200..300).contains(&status) && status != 412 {
      return Err(format!("image storage upload failed (HTTP {status})"));
    }

    let complete_raw = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/files/complete"),
        &json!({
          "object_key": object_key,
          "file_name": clean_name,
          "mime_type": mime_type,
          "byte_size": bytes.len() as i64,
        }),
        API_TIMEOUT_SECS,
      )
      .await?;
    let complete_val: Value =
      serde_json::from_str(&complete_raw).map_err(|e| format!("invalid complete response: {e}"))?;
    parse_uploaded_file_value(&complete_val, clean_name)
  }

  /// Re-host an external image URL into `workspace_id` server-side
  /// (`POST /api/workspaces/{ws}/files/import-url`).
  pub async fn import_image_url(
    &self,
    workspace_id: Uuid,
    url: &str,
  ) -> Result<UploadedFile, String> {
    let trimmed = url.trim();
    if let Some((ws, file_id, name)) = parse_mica_blob_link(trimmed, self.endpoints.base_url())
      && ws == workspace_id
    {
      return Ok(UploadedFile {
        file_id: file_id.clone(),
        name: name.unwrap_or_else(|| "image.png".to_string()),
        download_url: self.file_blob_url(workspace_id, &file_id, None),
      });
    }
    let raw = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/files/import-url"),
        &json!({ "url": trimmed }),
        API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value =
      serde_json::from_str(&raw).map_err(|e| format!("invalid import-url response: {e}"))?;
    parse_uploaded_file_value(&val, "image.png")
  }

  /// List attachments stored in `workspace_id` along with their reverse page
  /// references (`GET /api/workspaces/{ws}/files`).
  pub async fn list_workspace_files(
    &self,
    workspace_id: Uuid,
  ) -> Result<WorkspaceFileList, String> {
    let raw = self
      .authed_get(
        &format!("/api/workspaces/{workspace_id}/files?limit=200"),
        API_TIMEOUT_SECS,
      )
      .await?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid files list response: {e}"))
  }

  /// Delete a stored attachment (`DELETE /api/workspaces/{ws}/files/{file_id}`).
  /// Refused by the server with 409 if any page still references it unless
  /// `force` is true.
  pub async fn delete_workspace_file(
    &self,
    workspace_id: Uuid,
    file_id: &str,
    force: bool,
  ) -> Result<(), String> {
    let path = if force {
      format!("/api/workspaces/{workspace_id}/files/{file_id}?force=true")
    } else {
      format!("/api/workspaces/{workspace_id}/files/{file_id}")
    };
    self.authed_delete(&path, API_TIMEOUT_SECS).await?;
    Ok(())
  }

  /// Resolve a batch of `file_id`s to fresh signed download URLs
  /// (`POST /api/workspaces/{ws}/files/resolve`).
  pub async fn resolve_files(
    &self,
    workspace_id: Uuid,
    file_ids: &[String],
  ) -> Result<std::collections::HashMap<String, String>, String> {
    if file_ids.is_empty() {
      return Ok(std::collections::HashMap::new());
    }
    let raw = self
      .authed_post_json(
        &format!("/api/workspaces/{workspace_id}/files/resolve"),
        &json!({ "ids": file_ids }),
        API_TIMEOUT_SECS,
      )
      .await?;
    let val: Value =
      serde_json::from_str(&raw).map_err(|e| format!("invalid resolve response: {e}"))?;
    let mut out = std::collections::HashMap::new();
    if let Some(arr) = val.get("files").and_then(Value::as_array) {
      for item in arr {
        let id = item
          .get("file")
          .and_then(|f| f.get("id"))
          .and_then(Value::as_str);
        let url = item.get("download_url").and_then(Value::as_str);
        if let (Some(id), Some(url)) = (id, url) {
          out.insert(id.to_string(), url.to_string());
        }
      }
    }
    Ok(out)
  }

  // ── Session & SyncEngine Lifecycle ──────────────────────────────────────

  /// Clear stored credentials and advance [`ClaimTracker`] back to [`WorldOrigin::Local`].
  pub fn logout(&mut self) {
    self.session = Arc::default();
    self.config.access_token = None;
    self.user_id = None;
    self.display_name = None;
    self.avatar_version = None;
    self.refresh_token = None;
    self.config.email = None;
    self.phase = SyncPhase::Offline;
    self.claims.switch_account(WorldOrigin::Local);
  }

  /// Forward a JSON-RPC 2.0 MCP call to `url` with a Bearer token (used by
  /// Desktop ACP's ephemeral per-turn loopback proxy).
  #[cfg(not(target_arch = "wasm32"))]
  pub fn forward_mcp_jsonrpc_blocking(
    url: &str,
    bearer_token: &str,
    json_body: &Value,
  ) -> Result<String, String> {
    http::send_http_blocking("POST", url, Some(bearer_token), Some(json_body), 120)
  }

  /// Update the target server URL. Clears auth if the host changed so tokens
  /// never leak across servers.
  pub fn set_server_url(&mut self, server_url: impl Into<String>) {
    let next_endpoints = ApiEndpoints::new(server_url.into().trim());
    let changed = next_endpoints.base_url() != self.endpoints.base_url();
    self.endpoints = next_endpoints;
    self.config.server_url = self.endpoints.base_url().to_string();
    if changed && (self.is_authenticated() || self.refresh_token.is_some()) {
      self.logout();
    }
  }

  /// Current derived sync status label for UI chrome.
  pub fn sync_phase_label(&self) -> String {
    if !self.is_authenticated() {
      return if cfg!(target_arch = "wasm32") {
        "Offline".to_string()
      } else {
        "Local Only".to_string()
      };
    }
    match self.phase {
      SyncPhase::Synced => "Synced".to_string(),
      SyncPhase::Syncing => "Syncing".to_string(),
      SyncPhase::Offline => "Offline".to_string(),
    }
  }

  /// Current [`SyncPhase`] tracked by this connector.
  pub fn sync_phase(&self) -> SyncPhase {
    self.phase
  }

  /// Update the connector's tracked [`SyncPhase`].
  pub fn set_sync_phase(&mut self, phase: SyncPhase) {
    self.phase = phase;
  }

  /// Construct a Sans-I/O [`SyncEngine`] for `doc_id` backed by [`MemoryMirrorStorage`].
  pub fn create_doc_sync(&self, doc_id: &str, client_id: u64, self_name: &str) -> SyncEngine {
    self.create_doc_sync_with_storage(
      doc_id,
      client_id,
      self_name,
      Box::new(MemoryMirrorStorage::new()),
    )
  }

  /// Construct a Sans-I/O [`SyncEngine`] for `doc_id` with a caller-supplied [`SyncStorage`].
  pub fn create_doc_sync_with_storage(
    &self,
    doc_id: &str,
    client_id: u64,
    self_name: &str,
    storage: Box<dyn SyncStorage>,
  ) -> SyncEngine {
    let name_opt = if self_name.trim().is_empty() {
      self
        .config
        .email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
    } else {
      Some(self_name.trim().to_string())
    };
    SyncEngine::new(
      SyncConfig {
        client_id: Some(client_id),
        self_name: name_opt,
        document_id: Some(doc_id.to_string()),
        restore_unacked: Vec::new(),
      },
      Some(storage),
    )
  }

  /// Feed a local CRDT update into a Sans-I/O [`SyncEngine`] and return [`SyncEffect`]s.
  pub fn push_local_update(engine: &mut SyncEngine, update: Vec<u8>) -> Vec<SyncEffect> {
    engine.handle_event(SyncEvent::ApplyLocalDiff(update))
  }
}
