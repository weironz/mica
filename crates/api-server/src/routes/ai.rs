use axum::{Json, extract::State, http::HeaderMap};
use mica_app_core::AppState;
use mica_infra::{AiConfig, AiProvider, ApiError, ApiResult};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::routes::auth::{
  admin_id_from_headers, existing_user_id_from_headers, user_id_from_headers,
};

#[derive(Debug, Deserialize)]
pub struct AiCompleteRequest {
  prompt: String,
  /// Optional system instruction overriding the default.
  system: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct AiCompleteResponse {
  text: String,
}

#[derive(Debug, Serialize)]
pub struct AiSettingsResponse {
  configured: bool,
  /// The VENDOR in use (`deepseek`, `zhipu`, …). What the dropdown selects.
  provider_id: String,
  /// Every vendor that has a stored config, so the dropdown can mark them.
  /// The single-row schema could not answer this, which is how the screen came
  /// to show "key configured" for a provider that had never had one.
  configured_providers: Vec<ConfiguredProvider>,
  /// Whether the CALLER may change these settings. The dialog uses it to show
  /// the fields read-only instead of letting someone fill in a key and then
  /// eat a 403 on save.
  #[serde(default)]
  can_edit: bool,
  provider: String,
  base_url: String,
  model: String,
  max_tokens: u32,
  has_key: bool,
  /// Last 4 characters of the stored key, or empty. Enough to tell "already
  /// configured, and it is the key I think it is" apart from "never set" —
  /// which a bare boolean rendered as a row of dots could not do.
  key_hint: String,
}

/// One stored provider, as the settings list renders it.
///
/// No display name is stored, and none is needed: `provider_id` IS the name for
/// anything the operator adds — it is a free-text primary key, so
/// "nvidia-glm5.2" is a perfectly good id — while the built-in presets are
/// labelled from the client's own table. A `label` column would have to be kept
/// in step with both and would earn nothing.
#[derive(Debug, Serialize)]
pub struct ConfiguredProvider {
  provider_id: String,
  has_key: bool,
  model: String,
  base_url: String,
  protocol: String,
  active: bool,
}

#[derive(Debug, Deserialize)]
pub struct UpdateAiSettingsRequest {
  /// The vendor this write is about. Switching providers is a write with only
  /// this field: the server answers with THAT vendor's stored config.
  provider_id: Option<String>,
  provider: Option<String>,
  /// The provider endpoint. Honoured again now that this route is admin-only —
  /// see `update_settings` for why it used to be discarded and what changed.
  base_url: Option<String>,
  model: Option<String>,
  /// Write-only; omit to keep the existing key, send "" to clear it.
  api_key: Option<String>,
  max_tokens: Option<u32>,
}

pub(crate) const DEFAULT_SYSTEM: &str = "You are a writing assistant inside a Markdown document editor. \
Respond with clean GitHub-Flavored Markdown only — no preamble, no code fences around the whole \
answer, no commentary. Use headings, lists, and tables where helpful.";

/// The JSON body of one completion call, shared by this route (one-shot) and
/// the WS route (`ai_ws.rs`, streamed) — the two had written every field of
/// both provider shapes out twice.
///
/// `stream` is written verbatim for the OpenAI shape either way (the one-shot
/// body has always carried `"stream": false`), while the Anthropic body only
/// carries the field when it is true — the REST body never had it, and adding
/// it now would change a wire shape for no reason.
pub(crate) fn build_request(
  config: &AiConfig,
  system: &str,
  prompt: &str,
  stream: bool,
) -> serde_json::Value {
  match config.provider {
    AiProvider::Anthropic => {
      let mut body = json!({
        "model": config.model,
        "max_tokens": config.max_tokens,
        "system": system,
        "messages": [ { "role": "user", "content": prompt } ],
      });
      if stream {
        body["stream"] = json!(true);
      }
      body
    }
    AiProvider::OpenAi => json!({
      "model": config.model,
      "max_tokens": config.max_tokens,
      "stream": stream,
      "messages": [
        { "role": "system", "content": system },
        { "role": "user", "content": prompt },
      ],
    }),
  }
}

/// `POST /api/ai/complete` — generate Markdown from a prompt. Requires a signed-in
/// user; returns 503 when the server has no AI provider configured.
pub async fn complete(
  State(state): State<AppState>,
  headers: HeaderMap,
  Json(payload): Json<AiCompleteRequest>,
) -> ApiResult<Json<AiCompleteResponse>> {
  // `existing_user_id_…`, not the plain one: this endpoint spends the operator's
  // AI credit, and an access token outlives the account it was minted for (a
  // stateless JWT cannot be revoked). See the helper for why only the spending
  // paths pay for the extra lookup.
  let _user_id = existing_user_id_from_headers(&state, &headers).await?;

  let config = state
    .ai
    .read()
    .await
    .clone()
    .ok_or_else(|| ApiError::Unavailable("AI is not configured on this server".to_string()))?;

  let prompt = payload.prompt.trim();
  if prompt.is_empty() {
    return Err(ApiError::BadRequest("prompt cannot be empty".to_string()));
  }

  let system = payload
    .system
    .as_deref()
    .map(str::trim)
    .filter(|value| !value.is_empty())
    .unwrap_or(DEFAULT_SYSTEM);

  let text = generate(&config, system, prompt).await?;
  Ok(Json(AiCompleteResponse { text }))
}

/// `GET /api/ai/settings` — current AI configuration (never returns the key).
///
/// The full shape is for admins; a plain signed-in user learns only whether
/// the operator has configured AI at all (#35). The endpoint, model, key hint
/// and stored-vendor list describe infrastructure the operator did not choose
/// to publish — on an open-registration instance "signed in" includes
/// strangers, and `base_url` alone is worth a targeted attack.
pub async fn get_settings(
  State(state): State<AppState>,
  headers: HeaderMap,
) -> ApiResult<Json<AiSettingsResponse>> {
  let user_id = user_id_from_headers(&state, &headers).await?;
  let config = state.ai.read().await.clone();
  let can_edit = sqlx::query_scalar::<_, bool>("SELECT is_admin FROM users WHERE id = $1")
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?
    .unwrap_or(false);
  if !can_edit {
    return Ok(Json(AiSettingsResponse::for_non_admin(config.is_some())));
  }
  let mut response = settings_response(config.as_ref());
  response.can_edit = true;
  response.configured_providers = configured_providers(&state).await;
  Ok(Json(response))
}

/// `PATCH /api/ai/settings` — choose the provider / base URL / model / key.
pub async fn update_settings(
  State(state): State<AppState>,
  headers: HeaderMap,
  Json(payload): Json<UpdateAiSettingsRequest>,
) -> ApiResult<Json<AiSettingsResponse>> {
  // Instance-wide settings holding the operator's provider key — being signed
  // in is not enough. See `admin_id_from_headers`.
  let admin_id = admin_id_from_headers(&state, &headers).await?;

  // Serialize admin mutations with a dedicated lock so DB reads/writes never
  // hold `state.ai.write()` across `.await` points (keeping concurrent readers
  // on `/ai/complete`, `/ws/ai`, and `/ai/settings` unblocked).
  let _write_guard = state.ai_write_lock.lock().await;
  let current = state.ai.read().await.clone();

  // Which vendor this write is about. Absent means "the one in use" — an older
  // client that only ever knew about a single config.
  let provider_id = payload
    .provider_id
    .map(|value| value.trim().to_lowercase())
    .filter(|value| !value.is_empty())
    .or_else(|| current.as_ref().map(|c| c.provider_id.clone()))
    .unwrap_or_else(|| "custom".to_string());

  // The BASELINE is that vendor's own stored row — not whatever is running.
  // Getting this wrong is the whole bug 0022 exists for: inheriting the active
  // config meant selecting Zhipu handed it DeepSeek's key, and the screen then
  // reported a configured key for a provider that had never had one.
  let stored = mica_infra::AiConfig::load_provider(&state.db, &provider_id).await;
  let base = stored
    .as_ref()
    .or_else(|| current.as_ref().filter(|c| c.provider_id == provider_id));

  let provider = match payload.provider.as_deref() {
    Some(value) => AiProvider::parse(value)
      .ok_or_else(|| ApiError::BadRequest(format!("unknown AI protocol: {value}")))?,
    None => base.map(|c| c.provider).unwrap_or(AiProvider::OpenAi),
  };

  let base_url = payload
    .base_url
    .map(|value| value.trim().to_string())
    .filter(|value| !value.is_empty())
    .or_else(|| base.map(|c| c.base_url.clone()))
    .unwrap_or_else(|| default_base_url(provider));

  // An EMPTY model is treated as "not provided", not as "clear it". A provider
  // switch used to send `model: ""` and this wrote it, silently wiping the
  // model that provider already had — so every switch cost you the model you
  // had picked, and the screen simply showed an empty field. Nothing in the UI
  // clears a model on purpose, so the permissive reading has no use to lose.
  let model = payload
    .model
    .map(|value| value.trim().to_string())
    .filter(|value| !value.is_empty())
    .or_else(|| base.map(|c| c.model.clone()))
    .unwrap_or_default();

  // Absent keeps this vendor's key; "" clears it. It can never pick up another
  // vendor's key, because `base` is scoped to this vendor.
  let api_key = payload
    .api_key
    .map(|value| value.trim().to_string())
    .or_else(|| base.map(|c| c.api_key.clone()))
    .unwrap_or_default();

  let max_tokens = payload
    .max_tokens
    .or_else(|| base.map(|c| c.max_tokens))
    .unwrap_or(2048);

  let config = AiConfig {
    provider_id,
    provider,
    api_key,
    model,
    base_url,
    max_tokens,
    anthropic_version: match provider {
      AiProvider::Anthropic => "2023-06-01".to_string(),
      AiProvider::OpenAi => String::new(),
    },
  };
  config.save(&state.db, Some(admin_id)).await?;
  let mut response = settings_response(Some(&config));
  response.can_edit = true;
  {
    *state.ai.write().await = Some(config);
  }
  drop(_write_guard);
  response.configured_providers = configured_providers(&state).await;
  Ok(Json(response))
}

/// The stored providers, for the dropdown. `has_key` is per VENDOR here, which
/// is the point: it used to be a property of the instance and therefore said
/// "configured" no matter which provider was selected.
async fn configured_providers(state: &AppState) -> Vec<ConfiguredProvider> {
  mica_infra::AiConfig::list(&state.db)
    .await
    .into_iter()
    .map(
      |(provider_id, model, api_key, active, _label, base_url, protocol)| ConfiguredProvider {
        provider_id,
        has_key: !api_key.trim().is_empty(),
        model,
        base_url,
        protocol,
        active,
      },
    )
    .collect()
}

/// `DELETE /api/ai/providers/{id}` — forget one provider's config entirely.
///
/// Removing the ACTIVE one leaves the instance with nothing selected. That is a
/// state the settings screen already renders (unconfigured), not an error, so
/// this does not refuse it or silently promote another provider — either would
/// be the server deciding something the operator is standing right there to
/// decide.
pub async fn delete_provider(
  State(state): State<AppState>,
  headers: HeaderMap,
  axum::extract::Path(provider_id): axum::extract::Path<String>,
) -> ApiResult<Json<AiSettingsResponse>> {
  admin_id_from_headers(&state, &headers).await?;
  let _write_guard = state.ai_write_lock.lock().await;
  if !AiConfig::delete(&state.db, &provider_id).await? {
    return Err(ApiError::NotFound);
  }
  // Re-read rather than mutate in place: the row that is active now is whatever
  // the database says, and after deleting the active one that is nobody.
  let active = AiConfig::load(&state.db).await;
  let mut response = settings_response(active.as_ref());
  response.can_edit = true;
  {
    *state.ai.write().await = active;
  }
  drop(_write_guard);
  response.configured_providers = configured_providers(&state).await;
  Ok(Json(response))
}

impl AiSettingsResponse {
  /// The everything-scrubbed shape a non-admin gets (#35): `configured` answers
  /// "may I offer the AI buttons", `can_edit` stays false, and nothing else
  /// the operator set is visible.
  fn for_non_admin(configured: bool) -> Self {
    AiSettingsResponse {
      configured,
      can_edit: false,
      provider: String::new(),
      ..settings_response(None)
    }
  }
}

fn settings_response(config: Option<&AiConfig>) -> AiSettingsResponse {
  match config {
    Some(config) => AiSettingsResponse {
      configured: true,
      provider: config.provider.as_str().to_string(),
      base_url: config.base_url.clone(),
      model: config.model.clone(),
      max_tokens: config.max_tokens,
      has_key: config.has_key(),
      key_hint: key_hint(&config.api_key),
      can_edit: false,
      provider_id: config.provider_id.clone(),
      configured_providers: Vec::new(),
    },
    None => AiSettingsResponse {
      configured: false,
      provider: AiProvider::OpenAi.as_str().to_string(),
      base_url: String::new(),
      model: String::new(),
      max_tokens: 2048,
      has_key: false,
      key_hint: String::new(),
      can_edit: false,
      provider_id: String::new(),
      configured_providers: Vec::new(),
    },
  }
}

/// The tail of a key, for recognising it without revealing it. Short keys get
/// nothing rather than most of themselves.
fn key_hint(key: &str) -> String {
  let key = key.trim();
  if key.chars().count() < 8 {
    return String::new();
  }
  key
    .chars()
    .rev()
    .take(4)
    .collect::<Vec<_>>()
    .into_iter()
    .rev()
    .collect()
}

fn default_base_url(provider: AiProvider) -> String {
  match provider {
    AiProvider::Anthropic => "https://api.anthropic.com".to_string(),
    AiProvider::OpenAi => "https://api.deepseek.com".to_string(),
  }
}

async fn generate(config: &AiConfig, system: &str, prompt: &str) -> ApiResult<String> {
  match config.provider {
    AiProvider::Anthropic => generate_anthropic(config, system, prompt).await,
    AiProvider::OpenAi => generate_openai(config, system, prompt).await,
  }
}

async fn generate_anthropic(config: &AiConfig, system: &str, prompt: &str) -> ApiResult<String> {
  let body = build_request(config, system, prompt, false);

  let payload = send(
    crate::http_client::ai_client()
      .post(config.endpoint())
      .header("x-api-key", &config.api_key)
      .header("anthropic-version", &config.anthropic_version)
      .header("content-type", "application/json")
      .json(&body),
  )
  .await?;

  // { content: [ { type: "text", text: "..." }, ... ] }
  let text = payload
    .get("content")
    .and_then(|content| content.as_array())
    .map(|blocks| {
      blocks
        .iter()
        .filter(|block| block.get("type").and_then(|t| t.as_str()) == Some("text"))
        .filter_map(|block| block.get("text").and_then(|t| t.as_str()))
        .collect::<Vec<_>>()
        .join("")
    })
    .unwrap_or_default();

  finish(text)
}

async fn generate_openai(config: &AiConfig, system: &str, prompt: &str) -> ApiResult<String> {
  let body = build_request(config, system, prompt, false);

  let mut request = crate::http_client::ai_client()
    .post(config.endpoint())
    .header("content-type", "application/json")
    .json(&body);
  if config.has_key() {
    request = request.header("authorization", format!("Bearer {}", config.api_key));
  }

  let payload = send(request).await?;

  // { choices: [ { message: { content: "..." } } ] }
  let text = payload
    .get("choices")
    .and_then(|choices| choices.as_array())
    .and_then(|choices| choices.first())
    .and_then(|choice| choice.get("message"))
    .and_then(|message| message.get("content"))
    .and_then(|content| content.as_str())
    .unwrap_or_default()
    .to_string();

  finish(text)
}

async fn send(request: reqwest::RequestBuilder) -> ApiResult<serde_json::Value> {
  let response = request.send().await.map_err(|error| {
    let sanitized = error.without_url();
    tracing::warn!(error = %sanitized, "AI request transport failed");
    ApiError::Unavailable(format!("AI request failed: {sanitized}"))
  })?;
  let status = response.status();
  let payload: serde_json::Value = response
    .json()
    .await
    .map_err(|error| ApiError::Internal(format!("invalid AI response: {}", error.without_url())))?;

  if !status.is_success() {
    let message = payload
      .get("error")
      .and_then(|error| error.get("message").or(Some(error)))
      .and_then(|message| message.as_str())
      .unwrap_or("AI provider returned an error");
    return Err(ApiError::Unavailable(format!(
      "AI provider error ({status}): {message}"
    )));
  }
  Ok(payload)
}

fn finish(text: String) -> ApiResult<String> {
  if text.trim().is_empty() {
    return Err(ApiError::Internal(
      "AI returned an empty response".to_string(),
    ));
  }
  Ok(text)
}

/// Whether a stored key may be sent to `requested`: only to the URL it was
/// saved with. The probe takes the URL from the caller, so without this a
/// stored key would follow whatever URL was typed into the form.
fn same_base_url(stored: &str, requested: &str) -> bool {
  let norm = |url: &str| url.trim().trim_end_matches('/').to_ascii_lowercase();
  norm(stored) == norm(requested)
}

/// Candidate URLs for a provider's OpenAI-compatible model list, tried in order.
///
/// Ported from cc-switch (`src-tauri/src/services/model_fetch.rs`,
/// `build_models_url_candidates`), which is the one project I found that had
/// already paid for this knowledge. The reason it is a PROBE and not a per-
/// provider path table is the interesting part: the table is unmaintainable.
/// Every vendor's OpenAI-compatible surface sits at a slightly different depth
/// — some at the root, some already carrying a version segment, some behind an
/// Anthropic-compat sub-path — and the set of vendors changes faster than
/// anyone updates a table. Deriving the candidates from the base URL means a
/// provider nobody has heard of still works.
///
/// The rules, each of which exists because a real endpoint needed it:
///   * a base already ending in a version segment (`/v1`, Zhipu's
///     `/api/coding/paas/v4`) takes `{base}/models` — appending `/v1` again
///     gives `.../paas/v4/v1/models`, a 404;
///   * a non-`/v1` version segment keeps `{base}/v1/models` as a second guess;
///   * anything else takes `{base}/v1/models`;
///   * a base ending in a known Anthropic-compat sub-path also tries the root
///     without it, longest suffix first (`/api/anthropic` must not match as
///     `/anthropic` and leave a stranded `/api`).
fn models_url_candidates(base_url: &str) -> Vec<String> {
  /// Longest first, so the longer path wins the match.
  const COMPAT_SUFFIXES: &[&str] = &[
    "/api/claudecode",
    "/api/anthropic",
    "/apps/anthropic",
    "/api/coding",
    "/claudecode",
    "/anthropic",
    "/coding",
    "/claude",
  ];

  let base = base_url.trim().trim_end_matches('/');
  if base.is_empty() {
    return Vec::new();
  }

  let ends_with_version = base
    .rsplit('/')
    .next()
    .and_then(|last| last.strip_prefix('v'))
    .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));

  let mut out: Vec<String> = Vec::new();
  if ends_with_version {
    out.push(format!("{base}/models"));
    if !base.ends_with("/v1") {
      out.push(format!("{base}/v1/models"));
    }
  } else {
    out.push(format!("{base}/v1/models"));
  }

  if let Some(root) = COMPAT_SUFFIXES
    .iter()
    .find_map(|suffix| base.strip_suffix(*suffix))
  {
    let root = root.trim_end_matches('/');
    if root.contains("://") {
      out.push(format!("{root}/v1/models"));
      out.push(format!("{root}/models"));
    }
  }

  out.dedup();
  out
}

#[derive(Debug, Deserialize)]
pub struct ListModelsRequest {
  /// Probe THESE settings instead of the saved ones, so an admin can pick a
  /// provider and see its models before committing the change. Omitted fields
  /// fall back to what is stored.
  base_url: Option<String>,
  /// In the BODY, never the query string (#30): a URL lands in nginx access
  /// logs and every request-logging layer along the way, and a key in it is a
  /// key leaked to everyone who can read logs.
  api_key: Option<String>,
  provider: Option<String>,
  /// Which stored vendor the form is showing. Its row — not whichever vendor
  /// is ACTIVE — is where an omitted key comes from.
  provider_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ListModelsResponse {
  models: Vec<String>,
  /// Which candidate answered. Shown in the UI because "it worked, but against
  /// a URL you did not expect" is a real outcome of probing.
  endpoint: String,
}

/// `POST /api/ai/models` — the provider's own model list.
///
/// Admin-only, and not merely because it is a settings screen: the probe spends
/// the operator's key against a URL the caller supplies. That is also why the
/// model list is never hardcoded — every vendor renames and retires models on
/// its own schedule, and a list baked into this binary is wrong the day after
/// it ships. Asking the provider is the only answer that stays true.
///
/// POST with a JSON body (#30), not GET with a query string: the body carries
/// the API key, and a key in a URL is a key in the access log.
pub async fn list_models(
  State(state): State<AppState>,
  headers: HeaderMap,
  Json(query): Json<ListModelsRequest>,
) -> ApiResult<Json<ListModelsResponse>> {
  admin_id_from_headers(&state, &headers).await?;
  // The fallback is the vendor the form is ABOUT. Falling back to the active
  // config is the bug 0022 fixed in `update_settings` and this route kept:
  // with Zhipu selected and the key field empty (it always is — keys are never
  // sent back), the active DeepSeek key went to Zhipu's URL. That leaked one
  // vendor's secret to another and then reported "key rejected" for a vendor
  // that had a perfectly good key of its own.
  let saved = match query
    .provider_id
    .as_deref()
    .map(|id| id.trim().to_lowercase())
    .filter(|id| !id.is_empty())
  {
    Some(id) => AiConfig::load_provider(&state.db, &id).await,
    None => state.ai.read().await.clone(),
  };

  let base_url = query
    .base_url
    .map(|value| value.trim().to_string())
    .filter(|value| !value.is_empty())
    .or_else(|| saved.as_ref().map(|c| c.base_url.clone()))
    .unwrap_or_default();
  let api_key = query
    .api_key
    .map(|value| value.trim().to_string())
    .filter(|value| !value.is_empty())
    .or_else(|| {
      saved
        .as_ref()
        .filter(|c| same_base_url(&c.base_url, &base_url))
        .map(|c| c.api_key.clone())
    })
    .unwrap_or_default();
  let provider = query
    .provider
    .as_deref()
    .and_then(AiProvider::parse)
    .or_else(|| saved.as_ref().map(|c| c.provider))
    .unwrap_or(AiProvider::OpenAi);

  if base_url.is_empty() {
    return Err(ApiError::BadRequest(
      "set a base URL before fetching models".to_string(),
    ));
  }

  let candidates = models_url_candidates(&base_url);
  if candidates.is_empty() {
    return Err(ApiError::BadRequest(format!(
      "cannot derive a model-list endpoint from {base_url}"
    )));
  }

  let client = crate::http_client::ai_client();
  let mut last_status: Option<String> = None;
  for url in &candidates {
    let mut request = client.get(url).timeout(std::time::Duration::from_secs(15));
    if !api_key.is_empty() {
      request = match provider {
        AiProvider::Anthropic => request.header("x-api-key", &api_key),
        AiProvider::OpenAi => request.header("authorization", format!("Bearer {api_key}")),
      };
    }
    let response = match request.send().await {
      Ok(response) => response,
      // A transport error is about the host, not the path — trying the next
      // candidate would just wait out the same timeout again.
      Err(error) => {
        return Err(ApiError::Unavailable(format!(
          "could not reach {base_url}: {error}"
        )));
      }
    };

    let status = response.status();
    if status.is_success() {
      let body: serde_json::Value = response
        .json()
        .await
        .map_err(|error| ApiError::Unavailable(format!("unreadable model list: {error}")))?;
      let mut models: Vec<String> = body
        .get("data")
        .and_then(|data| data.as_array())
        .map(|entries| {
          entries
            .iter()
            .filter_map(|entry| entry.get("id").and_then(|id| id.as_str()))
            .map(str::to_string)
            .collect()
        })
        .unwrap_or_default();
      models.sort();
      models.dedup();
      return Ok(Json(ListModelsResponse {
        models,
        endpoint: url.clone(),
      }));
    }

    // Only a missing path is worth another guess. A 401 means the key is wrong
    // and every remaining candidate would say the same thing more slowly.
    if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::METHOD_NOT_ALLOWED
    {
      last_status = Some(status.to_string());
      continue;
    }
    return Err(ApiError::Unavailable(format!("{url} answered {status}")));
  }

  Err(ApiError::Unavailable(format!(
    "no model list at {} ({})",
    candidates.join(", "),
    last_status.unwrap_or_else(|| "no candidates".to_string())
  )))
}

#[cfg(test)]
mod models_endpoint_tests {
  use super::{AiSettingsResponse, models_url_candidates, same_base_url};

  /// The plain case: a bare host takes the OpenAI convention.
  #[test]
  fn a_bare_host_gets_v1_models() {
    assert_eq!(
      models_url_candidates("https://api.deepseek.com"),
      vec!["https://api.deepseek.com/v1/models"]
    );
    // A trailing slash must not produce a double slash.
    assert_eq!(
      models_url_candidates("https://api.deepseek.com/"),
      vec!["https://api.deepseek.com/v1/models"]
    );
  }

  /// A base that already carries its version must not get a second one:
  /// `.../paas/v4/v1/models` is a 404, and it was the reported failure that put
  /// this rule in cc-switch in the first place.
  #[test]
  fn a_versioned_base_takes_models_directly() {
    assert_eq!(
      models_url_candidates("https://open.bigmodel.cn/api/coding/paas/v4"),
      vec![
        "https://open.bigmodel.cn/api/coding/paas/v4/models",
        // Kept as a second guess only because /v4 is not /v1 — some gateways
        // really do nest a /v1 under their own version.
        "https://open.bigmodel.cn/api/coding/paas/v4/v1/models",
      ]
    );
    // /v1 needs no second guess: it would be the same URL.
    assert_eq!(
      models_url_candidates("https://api.moonshot.cn/v1"),
      vec!["https://api.moonshot.cn/v1/models"]
    );
  }

  /// An Anthropic-compat sub-path usually has no model list of its own, so the
  /// root is worth trying too.
  #[test]
  fn a_compat_subpath_also_probes_the_root() {
    assert_eq!(
      models_url_candidates("https://api.deepseek.com/anthropic"),
      vec![
        "https://api.deepseek.com/anthropic/v1/models",
        "https://api.deepseek.com/v1/models",
        "https://api.deepseek.com/models",
      ]
    );
  }

  /// Longest suffix first — matching `/anthropic` inside `/api/anthropic` would
  /// leave a stranded `https://host/api` root and probe a URL nobody serves.
  #[test]
  fn the_longest_compat_suffix_wins() {
    assert_eq!(
      models_url_candidates("https://api.z.ai/api/anthropic"),
      vec![
        "https://api.z.ai/api/anthropic/v1/models",
        "https://api.z.ai/v1/models",
        "https://api.z.ai/models",
      ]
    );
  }

  /// A local model server is a first-class case, not an edge one.
  #[test]
  fn a_local_endpoint_works_like_any_other() {
    assert_eq!(
      models_url_candidates("http://localhost:11434/v1"),
      vec!["http://localhost:11434/v1/models"]
    );
  }

  /// A stored key only ever goes back to the URL it was stored with.
  #[test]
  fn a_stored_key_only_follows_its_own_url() {
    assert!(same_base_url(
      "https://api.deepseek.com/",
      "https://API.deepseek.com"
    ));
    assert!(!same_base_url(
      "https://api.deepseek.com",
      "https://open.bigmodel.cn/api/paas/v4"
    ));
  }

  #[test]
  fn an_empty_base_has_no_candidates() {
    assert!(models_url_candidates("   ").is_empty());
  }

  /// #35: the non-admin shape must not carry a single byte of the operator's
  /// config — assert it on the SERIALIZED response, because a field scrubbed in
  /// Rust but still named in JSON is leaked by a later refactor.
  #[test]
  fn non_admin_settings_reveal_only_whether_ai_is_configured() {
    for configured in [true, false] {
      let json = serde_json::to_value(AiSettingsResponse::for_non_admin(configured)).unwrap();
      assert_eq!(json["configured"], configured);
      assert_eq!(json["can_edit"], false);
      assert_eq!(json["has_key"], false);
      for field in ["provider_id", "provider", "base_url", "model", "key_hint"] {
        assert_eq!(json[field], "", "{field} must be scrubbed");
      }
      // Only the hardcoded default — nothing the operator ever set.
      assert_eq!(json["max_tokens"], 2048);
      assert_eq!(
        json["configured_providers"],
        serde_json::json!([]),
        "the stored-vendor list is admin-only"
      );
    }
  }
}
