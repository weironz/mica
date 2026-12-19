//! Vault path resolution, doc/board conversion, and memory-vault tree helpers.

use super::*;

#[cfg(target_os = "windows")]
pub(super) fn env_dir(name: &str) -> Option<PathBuf> {
  std::env::var_os(name)
    .filter(|v| !v.is_empty())
    .map(PathBuf::from)
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn desktop_roaming_config_dir() -> Option<PathBuf> {
  // On Windows, `dirs_next::config_dir()` queries `SHGetKnownFolderPath` and
  // ignores `%APPDATA%` overrides used by isolated smoke tests (#179). Honor an
  // explicit `APPDATA` override first so `VaultStore` matches `single_instance`.
  #[cfg(target_os = "windows")]
  if let Some(dir) = env_dir("APPDATA") {
    return Some(dir);
  }
  dirs_next::config_dir()
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn desktop_local_data_dir() -> Option<PathBuf> {
  #[cfg(target_os = "windows")]
  if let Some(dir) = env_dir("LOCALAPPDATA") {
    return Some(dir);
  }
  dirs_next::data_local_dir()
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn legacy_flutter_db_path() -> Option<PathBuf> {
  #[cfg(any(target_os = "windows", target_os = "macos"))]
  let base = desktop_roaming_config_dir()?;
  #[cfg(not(any(target_os = "windows", target_os = "macos")))]
  let base = dirs_next::data_dir()?;
  Some(base.join("mica").join("local").join("store.db"))
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn early_rust_db_path() -> Option<PathBuf> {
  Some(desktop_local_data_dir()?.join("mica").join("vault.sqlite"))
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn legacy_flutter_prefs_path() -> Option<PathBuf> {
  Some(
    desktop_roaming_config_dir()?
      .join("mica")
      .join("prefs.json"),
  )
}

/// Pure, testable desktop SQLite vault path resolution:
/// 1. `MICA_DATA_DIR` override -> `<MICA_DATA_DIR>/store.db`
/// 2. Existing canonical legacy Flutter DB (`<app_dir>/mica/local/store.db`)
/// 3. Existing early pure-Rust DB (`<data_local_dir>/mica/vault.sqlite`)
/// 4. Fresh install default -> canonical `<app_dir>/mica/local/store.db`
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn resolve_default_vault_path(
  env_override: Option<&str>,
  legacy_db: Option<PathBuf>,
  early_rust_db: Option<PathBuf>,
) -> Option<PathBuf> {
  if let Some(dir) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
    return Some(PathBuf::from(dir).join("store.db"));
  }
  if let Some(ref legacy) = legacy_db
    && legacy.exists()
  {
    return Some(legacy.clone());
  }
  if let Some(ref early) = early_rust_db
    && early.exists()
  {
    return Some(early.clone());
  }
  legacy_db.or(early_rust_db)
}

/// One-time import of allowlisted, strictly non-secret UI preferences from
/// legacy Flutter `<config_dir>/mica/prefs.json`. Never reads or migrates
/// tokens, credentials, or auth secrets.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn seed_non_secret_prefs_from_legacy(legacy_path: &Path) -> BTreeMap<String, String> {
  let mut out = BTreeMap::new();
  let Ok(raw) = std::fs::read_to_string(legacy_path) else {
    return out;
  };
  let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(&raw) else {
    return out;
  };
  if let Some(b) = map.get("darkMode").and_then(serde_json::Value::as_bool) {
    out.insert(
      "darkMode".to_string(),
      if b { "true" } else { "false" }.to_string(),
    );
  }
  if let Some(w) = map.get(PREF_PAGE_WIDTH).and_then(serde_json::Value::as_f64)
    && w.is_finite()
    && (400.0..=2400.0).contains(&w)
  {
    out.insert(PREF_PAGE_WIDTH.to_string(), w.to_string());
  }
  if let Some(w) = map
    .get(PREF_SIDEBAR_WIDTH)
    .and_then(serde_json::Value::as_f64)
    && w.is_finite()
    && (180.0..=640.0).contains(&w)
  {
    out.insert(PREF_SIDEBAR_WIDTH.to_string(), w.to_string());
  }
  if let Some(arr) = map
    .get(PREF_KNOWN_SERVERS)
    .and_then(serde_json::Value::as_array)
  {
    let mut servers = Vec::new();
    for item in arr {
      if let Some(s) = item.as_str() {
        let norm = normalize_origin(s);
        if !norm.is_empty() && !servers.iter().any(|x| x == &norm) {
          servers.push(norm);
        }
      }
    }
    if !servers.is_empty()
      && let Ok(encoded) = serde_json::to_string(&servers)
    {
      out.insert(PREF_KNOWN_SERVERS.to_string(), encoded);
    }
  }
  out
}

pub(super) fn canonical_cred_origin(origin: &str) -> String {
  crate::normalize_server_url(origin).unwrap_or_else(|_| normalize_origin(origin))
}

pub(super) fn normalize_origin(origin: &str) -> String {
  origin.trim().trim_end_matches('/').to_string()
}

pub(super) fn next_sibling_position(
  all_views: &[View],
  workspace_id: Uuid,
  parent_view_id: Option<Uuid>,
) -> String {
  let max = all_views
    .iter()
    .filter(|v| {
      !v.is_deleted && v.workspace_id == workspace_id && v.parent_view_id == parent_view_id
    })
    .filter_map(|v| v.position.parse::<i64>().ok())
    .max()
    .unwrap_or(0);
  format!("{:010}", max + 10)
}

pub(super) fn live_ancestor_path(view: &View, live_by_id: &HashMap<Uuid, &View>) -> String {
  let mut names = Vec::new();
  let mut seen = HashSet::from([view.id]);
  let mut cursor = view.parent_view_id;
  while let Some(pid) = cursor {
    if !seen.insert(pid) {
      break;
    }
    let Some(parent) = live_by_id.get(&pid) else {
      break;
    };
    names.push(parent.name.as_str());
    cursor = parent.parent_view_id;
  }
  names.reverse();
  names.join(" / ")
}

pub(super) fn format_deleted_label(view: &View) -> String {
  if view.updated_at != DateTime::UNIX_EPOCH {
    view.updated_at.format("%Y-%m-%d %H:%M").to_string()
  } else {
    "已删除".to_string()
  }
}

pub(super) fn board_doc_key(board_id: &str) -> Result<String, String> {
  let trimmed = board_id.trim();
  if trimmed.is_empty() {
    return Err("board_id must not be empty".to_string());
  }
  Ok(format!("{BOARD_DOC_PREFIX}{trimmed}"))
}

pub(super) fn doc_from_markdown(markdown: &str, client_id: Option<u64>) -> MicaDoc {
  let body_blocks = parse_body(markdown, ParseMode::Document);
  let child_ids: Vec<String> = body_blocks.iter().map(|b| b.id.clone()).collect();
  let mut all_blocks = Vec::with_capacity(body_blocks.len() + 1);
  all_blocks.push(Block::new(ROOT_BLOCK_ID, "page").with_children(child_ids));
  all_blocks.extend(body_blocks);
  MicaDoc::from_blocks_with_client_id(ROOT_BLOCK_ID, &all_blocks, client_id)
}

pub(super) fn markdown_from_doc(doc: &MicaDoc) -> String {
  let root_id = doc.root_block_id();
  let body: Vec<Block> = doc
    .to_blocks()
    .into_iter()
    .filter(|b| !(b.id == root_id && b.kind == "page"))
    .collect();
  if body.is_empty() {
    return String::new();
  }
  serialize_body(&body, &SerializeOptions::default())
}

pub(super) fn doc_from_board_json(
  board_id: &str,
  board_json: &str,
  client_id: Option<u64>,
) -> MicaDoc {
  let blocks = vec![
    Block::new(ROOT_BLOCK_ID, "page").with_children(vec![BOARD_BLOCK_ID.to_string()]),
    Block::new(BOARD_BLOCK_ID, "board")
      .with_text(board_json)
      .with_data(json!({ "board_id": board_id })),
  ];
  MicaDoc::from_blocks_with_client_id(ROOT_BLOCK_ID, &blocks, client_id)
}

pub(super) fn board_json_from_doc(doc: &MicaDoc) -> Option<String> {
  doc
    .to_blocks()
    .into_iter()
    .find(|b| b.kind == "board" || b.id == BOARD_BLOCK_ID)
    .map(|b| b.text)
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn api_view_to_local_view(origin: &str, view: &View) -> LocalView {
  LocalView {
    id: view.id.to_string(),
    workspace_id: view.workspace_id.to_string(),
    parent_id: view.parent_view_id.map(|pid| pid.to_string()),
    object_id: view.object_id.to_string(),
    name: view.name.clone(),
    position: view.position.clone(),
    trashed: view.is_deleted,
    origin: origin.to_string(),
    object_type: view.object_type.clone(),
  }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn local_view_to_api_view(lv: LocalView) -> Option<View> {
  let id = Uuid::parse_str(&lv.id).ok()?;
  let object_id = Uuid::parse_str(&lv.object_id).ok()?;
  let workspace_id = Uuid::parse_str(&lv.workspace_id).unwrap_or_else(|_| Uuid::nil());
  let parent_view_id = lv
    .parent_id
    .as_deref()
    .and_then(|s| Uuid::parse_str(s).ok());
  Some(View {
    id,
    workspace_id,
    parent_view_id,
    object_id,
    object_type: lv.object_type,
    name: lv.name,
    icon: None,
    position: lv.position,
    is_deleted: lv.trashed,
    created_by: Uuid::nil(),
    created_at: DateTime::UNIX_EPOCH,
    updated_at: DateTime::UNIX_EPOCH,
    state_bytes: None,
    encrypted_meta: None,
  })
}

#[cfg(target_arch = "wasm32")]
pub(super) fn collect_memory_subtree(
  views: &HashMap<(String, Uuid), View>,
  origin: &str,
  root_id: Uuid,
  live_only: bool,
) -> Vec<Uuid> {
  let mut children_of: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
  for ((orig, id), v) in views {
    if orig == origin
      && (!live_only || !v.is_deleted)
      && let Some(pid) = v.parent_view_id
    {
      children_of.entry(pid).or_default().push(*id);
    }
  }
  if live_only
    && views
      .get(&(origin.to_string(), root_id))
      .is_none_or(|r| r.is_deleted)
  {
    return Vec::new();
  }
  let mut out = Vec::new();
  let mut seen = HashSet::from([root_id]);
  let mut queue = VecDeque::from([root_id]);
  while let Some(curr) = queue.pop_front() {
    if views.contains_key(&(origin.to_string(), curr)) {
      out.push(curr);
    }
    if let Some(kids) = children_of.get(&curr) {
      for &kid in kids {
        if seen.insert(kid) {
          queue.push_back(kid);
        }
      }
    }
  }
  out
}

#[cfg(target_arch = "wasm32")]
pub(super) fn validate_memory_parent(
  views: &HashMap<(String, Uuid), View>,
  origin: &str,
  view_id: Uuid,
  parent_id: Option<Uuid>,
) -> Result<(), String> {
  let Some(pid) = parent_id else {
    return Ok(());
  };
  let lookup = match views.get(&(origin.to_string(), pid)) {
    None => ParentLookup::Missing,
    Some(p) if p.object_type == "folder" => ParentLookup::Folder,
    Some(_) => ParentLookup::NotFolder,
  };
  judge_parent(view_id == pid, lookup, MissingParent::Accept)
    .map_err(|why| format!("view {view_id} cannot live under {pid}: {why:?}"))?;

  let mut cursor = Some(pid);
  let mut seen = HashSet::new();
  while let Some(curr) = cursor {
    if curr == view_id {
      return Err(format!("view {view_id} cannot live under {pid}: cycle"));
    }
    if !seen.insert(curr) {
      break;
    }
    cursor = views
      .get(&(origin.to_string(), curr))
      .and_then(|v| v.parent_view_id);
  }
  Ok(())
}
