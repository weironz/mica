//! Persistent client preferences and saved server credentials on VaultStore.

use super::*;
use crate::page_edit::UnsentPage;

const PREF_UNSENT_PAGES: &str = "mica_unsent_pages_v1";
pub const OTHER_TAB_GRACE_MS: i64 = 30_000;

/// Who keeps unsent edits: one run of the app in one browser tab.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnsentOwner {
  /// Survives a reload of the tab. Empty on desktop, which runs one instance.
  pub tab: String,
  pub run: Uuid,
}

impl UnsentOwner {
  pub fn this_run() -> Self {
    Self {
      tab: crate::web_runtime::tab_id(),
      run: Uuid::new_v4(),
    }
  }
}

#[derive(Serialize, Deserialize)]
struct KeptPage {
  owner: UnsentOwner,
  saved_at_ms: i64,
  page: UnsentPage,
}

impl VaultStore {
  // ── Persistent Client Preferences (`AppPrefs`) ──────────────────────────

  /// Read a raw string preference by key.
  pub fn get_pref(&self, key: &str) -> Option<String> {
    self.prefs.lock().ok()?.entries.get(key).cloned()
  }

  /// Persist a string preference by key.
  pub fn set_pref(&self, key: &str, value: &str) -> Result<(), String> {
    let mut prefs = self.lock_prefs()?;
    prefs.entries.insert(key.to_string(), value.to_string());
    prefs.flush()
  }

  /// Replace what this run of the app keeps of its unsent edits. Plaintext: never
  /// pass pages of an encrypted workspace.
  pub fn keep_unsent_pages(
    &self,
    owner: &UnsentOwner,
    now_ms: i64,
    pages: Vec<UnsentPage>,
  ) -> Result<(), String> {
    let mut all = self.unsent_pages();
    all.retain(|kept| kept.owner.run != owner.run);
    all.extend(pages.into_iter().map(|page| KeptPage {
      owner: owner.clone(),
      saved_at_ms: now_ms,
      page,
    }));
    self.write_unsent_pages(&all)
  }

  /// The edits an earlier run left for `origin`, now kept by `owner`: they stay
  /// stored until its next [`Self::keep_unsent_pages`].
  ///
  /// Another tab may still be open and send its own. A fresh entry of a tab other
  /// than this one is left alone for [`OTHER_TAB_GRACE_MS`].
  pub fn claim_unsent_pages(
    &self,
    owner: &UnsentOwner,
    now_ms: i64,
    origin: &str,
  ) -> Vec<UnsentPage> {
    let mut all = self.unsent_pages();
    let mut claimed = Vec::new();
    for kept in &mut all {
      let left_behind =
        kept.owner.tab == owner.tab || now_ms - kept.saved_at_ms >= OTHER_TAB_GRACE_MS;
      if kept.page.origin == origin && kept.owner.run != owner.run && left_behind {
        kept.owner = owner.clone();
        claimed.push(kept.page.clone());
      }
    }
    if !claimed.is_empty() {
      let _ = self.write_unsent_pages(&all);
    }
    claimed
  }

  fn unsent_pages(&self) -> Vec<KeptPage> {
    #[cfg(target_arch = "wasm32")]
    let raw = crate::web_runtime::local_storage_get(PREF_UNSENT_PAGES);
    #[cfg(not(target_arch = "wasm32"))]
    let raw = self.get_pref(PREF_UNSENT_PAGES);
    raw
      .and_then(|raw| serde_json::from_str(&raw).ok())
      .unwrap_or_default()
  }

  /// The web keeps these apart from the other preferences: every tab writes back
  /// its own copy of those, and would drop what a closed tab left here.
  fn write_unsent_pages(&self, pages: &[KeptPage]) -> Result<(), String> {
    let raw = serde_json::to_string(pages).map_err(|e| e.to_string())?;
    #[cfg(target_arch = "wasm32")]
    return crate::web_runtime::local_storage_set(PREF_UNSENT_PAGES, &raw);
    #[cfg(not(target_arch = "wasm32"))]
    self.set_pref(PREF_UNSENT_PAGES, &raw)
  }

  /// Remove a stored preference key.
  pub fn remove_pref(&self, key: &str) -> Result<(), String> {
    let mut prefs = self.lock_prefs()?;
    prefs.entries.remove(key);
    prefs.flush()
  }

  /// Export a snapshot of all stored preferences.
  pub fn snapshot_prefs(&self) -> AppPrefs {
    self
      .prefs
      .lock()
      .map(|p| AppPrefs {
        entries: p.entries.clone(),
      })
      .unwrap_or_default()
  }

  /// Persisted editor page width in logical pixels (default `800.0`).
  pub fn page_width(&self) -> f32 {
    self
      .get_pref(PREF_PAGE_WIDTH)
      .and_then(|s| s.trim().parse::<f32>().ok())
      .filter(|w| w.is_finite() && *w > 0.0)
      .unwrap_or(DEFAULT_PAGE_WIDTH)
  }

  /// Persist editor page width in logical pixels.
  pub fn set_page_width(&self, w: f32) -> Result<(), String> {
    if !w.is_finite() || w <= 0.0 {
      return Err("page width must be a positive finite number".to_string());
    }
    self.set_pref(PREF_PAGE_WIDTH, &format!("{w:.1}"))
  }

  /// Persisted sidebar width in logical pixels (default `280.0`).
  pub fn sidebar_width(&self) -> f32 {
    self
      .get_pref(PREF_SIDEBAR_WIDTH)
      .and_then(|s| s.trim().parse::<f32>().ok())
      .filter(|w| w.is_finite() && *w > 0.0)
      .unwrap_or(DEFAULT_SIDEBAR_WIDTH)
  }

  /// Persist sidebar width in logical pixels.
  pub fn set_sidebar_width(&self, w: f32) -> Result<(), String> {
    if !w.is_finite() || w <= 0.0 {
      return Err("sidebar width must be a positive finite number".to_string());
    }
    self.set_pref(PREF_SIDEBAR_WIDTH, &format!("{w:.1}"))
  }

  /// Starred page IDs for `ws_id` in starring order (`favoritePages:{ws_id}`).
  pub fn favorites_for(&self, ws_id: Uuid) -> Vec<Uuid> {
    let Some(raw) = self.get_pref(&format!("favoritePages:{ws_id}")) else {
      return Vec::new();
    };
    let Ok(items) = serde_json::from_str::<Vec<String>>(&raw) else {
      return Vec::new();
    };
    let mut out = Vec::with_capacity(items.len());
    let mut seen = HashSet::new();
    for item in items {
      if let Ok(id) = Uuid::parse_str(item.trim())
        && seen.insert(id)
      {
        out.push(id);
      }
    }
    out
  }

  /// Persist starred page IDs for `ws_id` (`favoritePages:{ws_id}`).
  pub fn set_favorites_for(&self, ws_id: Uuid, ids: &[Uuid]) -> Result<(), String> {
    let mut deduped = Vec::with_capacity(ids.len());
    let mut seen = HashSet::new();
    for &id in ids {
      if seen.insert(id) {
        deduped.push(id.to_string());
      }
    }
    let encoded =
      serde_json::to_string(&deduped).map_err(|e| format!("failed to encode favorites: {e}"))?;
    self.set_pref(&format!("favoritePages:{ws_id}"), &encoded)
  }

  /// Custom emoji / icon assigned to `view_id` (`viewIcon:{view_id}`).
  pub fn view_icon(&self, view_id: Uuid) -> Option<String> {
    self
      .get_pref(&format!("viewIcon:{view_id}"))
      .map(|s| s.trim().to_string())
      .filter(|s| !s.is_empty())
  }

  /// Set or clear the custom emoji / icon for `view_id` (`viewIcon:{view_id}`).
  pub fn set_view_icon(&self, view_id: Uuid, icon: Option<&str>) -> Result<(), String> {
    let key = format!("viewIcon:{view_id}");
    match icon.map(str::trim).filter(|s| !s.is_empty()) {
      Some(value) => self.set_pref(&key, value),
      None => self.remove_pref(&key),
    }
  }

  /// List of previously used cloud server base URLs.
  pub fn known_servers(&self) -> Vec<String> {
    let Some(raw) = self.get_pref(PREF_KNOWN_SERVERS) else {
      return Vec::new();
    };
    serde_json::from_str::<Vec<String>>(&raw)
      .unwrap_or_default()
      .into_iter()
      .map(|s| normalize_origin(&s))
      .filter(|s| !s.is_empty())
      .collect()
  }

  /// Persist list of known cloud server base URLs (deduplicated, normalized).
  pub fn set_known_servers(&self, servers: &[String]) -> Result<(), String> {
    let mut deduped = Vec::new();
    let mut seen = HashSet::new();
    for s in servers {
      let norm = normalize_origin(s);
      if !norm.is_empty() && seen.insert(norm.clone()) {
        deduped.push(norm);
      }
    }
    let encoded = serde_json::to_string(&deduped)
      .map_err(|e| format!("failed to encode known servers: {e}"))?;
    self.set_pref(PREF_KNOWN_SERVERS, &encoded)
  }

  /// Saved server sessions as `(origin, email, token)` tuples.
  pub fn saved_server_credentials(&self) -> Vec<(String, String, String)> {
    self
      .get_pref(PREF_SERVER_CREDENTIALS)
      .and_then(|raw| serde_json::from_str::<Vec<StoredServerCredential>>(&raw).ok())
      .unwrap_or_default()
      .into_iter()
      .map(|c| (c.origin, c.email, c.token))
      .collect()
  }

  /// Look up the full saved credential `(email, access_token, refresh_token)` for `origin`.
  pub fn saved_server_credential_full(&self, origin: &str) -> Option<(String, String, String)> {
    self
      .saved_server_credential_record(origin)
      .map(|(email, _account_id, token, refresh)| (email, token, refresh))
  }

  /// Look up `(email, account_id, access_token, refresh_token)` for `origin`.
  pub fn saved_server_credential_record(
    &self,
    origin: &str,
  ) -> Option<(String, String, String, String)> {
    let norm_origin = canonical_cred_origin(origin);
    self
      .get_pref(PREF_SERVER_CREDENTIALS)
      .and_then(|raw| serde_json::from_str::<Vec<StoredServerCredential>>(&raw).ok())
      .unwrap_or_default()
      .into_iter()
      .find(|c| canonical_cred_origin(&c.origin) == norm_origin)
      .map(|c| (c.email, c.account_id, c.token, c.refresh_token))
  }

  /// Upsert saved credentials `(origin, email, token)` for a cloud server.
  pub fn save_server_credential(
    &self,
    origin: &str,
    email: &str,
    token: &str,
  ) -> Result<(), String> {
    self.save_server_credential_with_refresh(origin, email, token, "")
  }

  /// Upsert saved credentials `(origin, email, access_token, refresh_token)`,
  /// preserving any previously stored `account_id` for that server.
  pub fn save_server_credential_with_refresh(
    &self,
    origin: &str,
    email: &str,
    token: &str,
    refresh_token: &str,
  ) -> Result<(), String> {
    let prev_account_id = self
      .saved_server_credential_record(origin)
      .map(|(_, aid, _, _)| aid)
      .unwrap_or_default();
    self.save_server_credential_full(origin, email, &prev_account_id, token, refresh_token)
  }

  /// Upsert full saved credentials including authoritative server `account_id`.
  pub fn save_server_credential_full(
    &self,
    origin: &str,
    email: &str,
    account_id: &str,
    token: &str,
    refresh_token: &str,
  ) -> Result<(), String> {
    let norm_origin = canonical_cred_origin(origin);
    if norm_origin.is_empty() {
      return Err("server origin must not be empty".to_string());
    }
    let mut entries: Vec<StoredServerCredential> = self
      .get_pref(PREF_SERVER_CREDENTIALS)
      .and_then(|raw| serde_json::from_str(&raw).ok())
      .unwrap_or_default();
    let updated = StoredServerCredential {
      origin: norm_origin.clone(),
      email: email.trim().to_string(),
      account_id: account_id.trim().to_string(),
      token: token.to_string(),
      refresh_token: refresh_token.to_string(),
    };
    if let Some(existing) = entries
      .iter_mut()
      .find(|c| canonical_cred_origin(&c.origin) == norm_origin)
    {
      *existing = updated;
    } else {
      entries.push(updated);
    }
    let encoded = serde_json::to_string(&entries)
      .map_err(|e| format!("failed to encode server credentials: {e}"))?;
    self.set_pref(PREF_SERVER_CREDENTIALS, &encoded)
  }

  /// Clear saved credentials for `origin`.
  pub fn clear_server_credential(&self, origin: &str) -> Result<(), String> {
    let norm_origin = canonical_cred_origin(origin);
    let mut entries: Vec<StoredServerCredential> = self
      .get_pref(PREF_SERVER_CREDENTIALS)
      .and_then(|raw| serde_json::from_str(&raw).ok())
      .unwrap_or_default();
    entries.retain(|c| canonical_cred_origin(&c.origin) != norm_origin);
    let encoded = serde_json::to_string(&entries)
      .map_err(|e| format!("failed to encode server credentials: {e}"))?;
    self.set_pref(PREF_SERVER_CREDENTIALS, &encoded)
  }

  /// Last active origin (`"local"` or a cloud server URL).
  pub fn active_origin(&self) -> String {
    self
      .get_pref(PREF_ACTIVE_ORIGIN)
      .map(|s| normalize_origin(&s))
      .filter(|s| !s.is_empty())
      .unwrap_or_else(|| DEFAULT_ORIGIN.to_string())
  }

  /// Persist active origin (`"local"` or a cloud server URL).
  pub fn set_active_origin(&self, origin: &str) -> Result<(), String> {
    let norm = normalize_origin(origin);
    self.set_pref(
      PREF_ACTIVE_ORIGIN,
      if norm.is_empty() {
        DEFAULT_ORIGIN
      } else {
        &norm
      },
    )
  }

  /// Read a boolean preference with fallback `default`.
  pub fn bool_pref(&self, key: &str, default: bool) -> bool {
    match self.get_pref(key).as_deref().map(str::trim) {
      Some("true" | "1" | "yes") => true,
      Some("false" | "0" | "no") => false,
      _ => default,
    }
  }

  /// Persist a boolean preference.
  pub fn set_bool_pref(&self, key: &str, val: bool) -> Result<(), String> {
    self.set_pref(key, if val { "true" } else { "false" })
  }

  /// Persisted page-tree & overview sort order (defaults to `Manual`).
  pub fn tree_sort_order(&self) -> crate::TreeSortOrder {
    self
      .get_pref(PREF_TREE_SORT_ORDER)
      .map(|raw| crate::TreeSortOrder::decode(&raw))
      .unwrap_or_default()
  }

  /// Persist page-tree & overview sort order (never alters persisted manual
  /// `views.position` order).
  pub fn set_tree_sort_order(&self, order: crate::TreeSortOrder) -> Result<(), String> {
    self.set_pref(PREF_TREE_SORT_ORDER, &order.encode())
  }

  /// Persisted map of `view_id -> last_visited_timestamp_ms`.
  pub fn last_visited_map(&self) -> HashMap<Uuid, i64> {
    let Some(raw) = self.get_pref(PREF_LAST_VISITED_MS) else {
      return HashMap::new();
    };
    let Ok(entries) = serde_json::from_str::<BTreeMap<String, i64>>(&raw) else {
      return HashMap::new();
    };
    let mut out = HashMap::with_capacity(entries.len());
    for (id_str, ts_ms) in entries {
      if let Ok(id) = Uuid::parse_str(id_str.trim())
        && ts_ms > 0
      {
        out.insert(id, ts_ms);
      }
    }
    out
  }

  /// Record a visit timestamp (epoch milliseconds) for `view_id`, pruning the
  /// oldest entries if the map exceeds `MAX_LAST_VISITED_ENTRIES`.
  pub fn record_last_visited(&self, view_id: Uuid, ts_ms: i64) -> Result<(), String> {
    if ts_ms <= 0 {
      return Ok(());
    }
    let mut map = self.last_visited_map();
    map.insert(view_id, ts_ms);
    if map.len() > MAX_LAST_VISITED_ENTRIES {
      let mut by_age: Vec<(Uuid, i64)> = map.into_iter().collect();
      by_age.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
      by_age.truncate(MAX_LAST_VISITED_ENTRIES);
      map = by_age.into_iter().collect();
    }
    let encoded_map: BTreeMap<String, i64> = map
      .into_iter()
      .map(|(id, ts)| (id.to_string(), ts))
      .collect();
    let encoded = serde_json::to_string(&encoded_map)
      .map_err(|e| format!("failed to encode last visited map: {e}"))?;
    self.set_pref(PREF_LAST_VISITED_MS, &encoded)
  }
}
