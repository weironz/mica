use super::*;
use chrono::Utc;

fn make_view(ws: Uuid, doc: Uuid, name: &str, kind: &str, parent: Option<Uuid>, pos: &str) -> View {
  let now = Utc::now();
  View {
    id: Uuid::new_v4(),
    workspace_id: ws,
    parent_view_id: parent,
    object_id: doc,
    object_type: kind.to_string(),
    name: name.to_string(),
    icon: None,
    position: pos.to_string(),
    is_deleted: false,
    created_by: Uuid::new_v4(),
    created_at: now,
    updated_at: now,
    state_bytes: None,
    encrypted_meta: None,
  }
}

#[test]
fn markdown_and_board_round_trip_in_memory() {
  let vault = VaultStore::in_memory();
  assert_eq!(vault.origin(), DEFAULT_ORIGIN);
  let doc_id = Uuid::new_v4();
  let md = "# Title\n\nParagraph with **bold** and `code`.\n\n- Item 1\n- Item 2";
  vault.save_markdown(vault.origin(), doc_id, md).unwrap();
  let loaded = vault.load_markdown(vault.origin(), doc_id).unwrap();
  assert!(loaded.contains("# Title") && loaded.contains("**bold**") && loaded.contains("- Item 2"));

  let board_json = r#"{"nodes":[{"id":"n1","text":"Mica Board"}],"edges":[]}"#;
  vault
    .save_board_json(vault.origin(), "main-board", board_json)
    .unwrap();
  assert_eq!(
    vault
      .load_board_json(vault.origin(), "main-board")
      .as_deref(),
    Some(board_json)
  );
}

#[test]
fn views_enforce_folder_parent_and_purge() {
  let vault = VaultStore::in_memory();
  let ws = Uuid::new_v4();
  let folder = make_view(ws, Uuid::new_v4(), "Docs", "folder", None, "a");
  let page = make_view(ws, Uuid::new_v4(), "Note", "page", Some(folder.id), "b");
  let invalid_child = make_view(ws, Uuid::new_v4(), "Bad", "page", Some(page.id), "c");

  vault.save_view("local", &folder).unwrap();
  vault.save_view("local", &page).unwrap();
  assert!(vault.save_view("local", &invalid_child).is_err());

  let listed = vault.list_views("local");
  assert_eq!(listed.len(), 2);
  assert_eq!((listed[0].id, listed[1].id), (folder.id, page.id));

  vault.purge_view("local", page.id).unwrap();
  assert_eq!(vault.list_views("local").len(), 1);
}

#[test]
fn version_snapshots_increment_count_and_load_readonly_markdown() {
  let vault = VaultStore::in_memory();
  let doc_id = Uuid::new_v4();
  assert_eq!(vault.list_version_count("local", doc_id), 0);
  assert!(
    vault
      .create_version_snapshot("local", doc_id, Some("v1"))
      .is_err()
  );

  vault.save_markdown("local", doc_id, "# Draft 1").unwrap();
  let after_save = vault.list_version_count("local", doc_id);
  assert!(after_save >= 1);

  vault
    .create_version_snapshot("local", doc_id, Some("Checkpoint 1"))
    .unwrap();
  assert_eq!(vault.list_version_count("local", doc_id), after_save + 1);

  let cp_id = vault
    .list_versions("local", doc_id)
    .into_iter()
    .find(|(_, lbl, _)| lbl == "Checkpoint 1")
    .map(|(id, _, _)| id)
    .unwrap();

  vault.save_markdown("local", doc_id, "# Draft 2").unwrap();
  // Non-mutating version preview MUST NOT alter the live doc.
  assert!(
    vault
      .load_version_markdown("local", doc_id, &cp_id)
      .unwrap()
      .contains("# Draft 1")
  );
  assert!(
    vault
      .load_markdown("local", doc_id)
      .unwrap()
      .contains("# Draft 2")
  );

  assert!(
    vault
      .restore_version_markdown("local", doc_id, &cp_id)
      .unwrap()
      .contains("# Draft 1")
  );
  vault
    .create_version_snapshot("local", doc_id, None)
    .unwrap();
  assert!(vault.list_version_count("local", doc_id) >= after_save + 2);
}

#[test]
fn prefs_round_trip_and_persist_to_json_file() {
  let dir = std::env::temp_dir().join(format!("mica_prefs_test_{}", Uuid::new_v4()));
  let db_str = dir.join("vault.sqlite").to_str().unwrap().to_string();
  let (ws_id, fav_a, fav_b, view_id) = (
    Uuid::new_v4(),
    Uuid::new_v4(),
    Uuid::new_v4(),
    Uuid::new_v4(),
  );

  {
    let vault = VaultStore::open_at(&db_str).unwrap();
    assert_eq!((vault.page_width(), vault.sidebar_width()), (800.0, 280.0));
    assert_eq!(vault.active_origin(), DEFAULT_ORIGIN);
    assert!(vault.bool_pref("showLineNumbers", true));
    assert!(!vault.bool_pref("showLineNumbers", false));

    vault.set_page_width(920.0).unwrap();
    vault.set_sidebar_width(310.0).unwrap();
    vault
      .set_favorites_for(ws_id, &[fav_a, fav_b, fav_a])
      .unwrap();
    vault.set_view_icon(view_id, Some("📘")).unwrap();
    vault
      .set_known_servers(&[
        "https://notes.mica.dev/".into(),
        "https://notes.mica.dev".into(),
        "http://localhost:8080/".into(),
      ])
      .unwrap();
    vault
      .save_server_credential("https://notes.mica.dev/", "alice@mica.dev", "tok-abc")
      .unwrap();
    vault.set_active_origin("https://notes.mica.dev/").unwrap();
    vault.set_bool_pref("focusMode", true).unwrap();
  }

  assert!(dir.join(PREFS_FILENAME).exists());
  {
    let reopened = VaultStore::open_at(&db_str).unwrap();
    assert_eq!(
      (reopened.page_width(), reopened.sidebar_width()),
      (920.0, 310.0)
    );
    assert_eq!(reopened.favorites_for(ws_id), vec![fav_a, fav_b]);
    assert_eq!(reopened.view_icon(view_id).as_deref(), Some("📘"));
    assert_eq!(
      reopened.known_servers(),
      vec![
        "https://notes.mica.dev".to_string(),
        "http://localhost:8080".to_string()
      ]
    );
    assert_eq!(
      reopened.saved_server_credentials(),
      vec![(
        "https://notes.mica.dev".into(),
        "alice@mica.dev".into(),
        "tok-abc".into()
      )]
    );
    assert_eq!(reopened.active_origin(), "https://notes.mica.dev");
    assert!(reopened.bool_pref("focusMode", false));
    assert_eq!(
      reopened
        .snapshot_prefs()
        .entries
        .get("focusMode")
        .map(String::as_str),
      Some("true")
    );

    reopened
      .clear_server_credential("https://notes.mica.dev")
      .unwrap();
    assert!(reopened.saved_server_credentials().is_empty());
    reopened.set_view_icon(view_id, None).unwrap();
    assert!(reopened.view_icon(view_id).is_none());
    reopened.remove_pref("focusMode").unwrap();
    assert!(!reopened.bool_pref("focusMode", false));
  }
  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reorder_views_renumbers_reparents_and_enforces_tree_rules() {
  let vault = VaultStore::in_memory();
  let ws = Uuid::new_v4();
  let folder_a = make_view(ws, Uuid::new_v4(), "Folder A", "folder", None, "0000000010");
  let folder_b = make_view(
    ws,
    Uuid::new_v4(),
    "Folder B",
    "folder",
    Some(folder_a.id),
    "0000000010",
  );
  let page_1 = make_view(ws, Uuid::new_v4(), "Page 1", "page", None, "0000000020");
  let page_2 = make_view(ws, Uuid::new_v4(), "Page 2", "page", None, "0000000030");
  for v in [&folder_a, &folder_b, &page_1, &page_2] {
    vault.save_view(DEFAULT_ORIGIN, v).unwrap();
  }

  vault
    .reorder_views(DEFAULT_ORIGIN, Some(folder_a.id), &[page_2.id, page_1.id])
    .unwrap();
  let views = vault.list_views(DEFAULT_ORIGIN);
  let p2 = views.iter().find(|v| v.id == page_2.id).unwrap();
  let p1 = views.iter().find(|v| v.id == page_1.id).unwrap();
  assert_eq!(
    (p2.parent_view_id, p2.position.as_str()),
    (Some(folder_a.id), "0000000010")
  );
  assert_eq!(
    (p1.parent_view_id, p1.position.as_str()),
    (Some(folder_a.id), "0000000020")
  );

  assert!(
    vault
      .reorder_views(DEFAULT_ORIGIN, Some(page_1.id), &[page_2.id])
      .is_err()
  );
  assert!(
    vault
      .reorder_views(DEFAULT_ORIGIN, Some(folder_b.id), &[folder_a.id])
      .is_err()
  );
}

#[test]
fn trash_restore_promote_purge_and_build_trash_entries() {
  let vault = VaultStore::in_memory();
  let ws = Uuid::new_v4();
  let live_parent = make_view(ws, Uuid::new_v4(), "Projects", "folder", None, "0000000010");
  let folder = make_view(
    ws,
    Uuid::new_v4(),
    "Archive",
    "folder",
    Some(live_parent.id),
    "0000000010",
  );
  let sub_folder = make_view(
    ws,
    Uuid::new_v4(),
    "Old",
    "folder",
    Some(folder.id),
    "0000000010",
  );
  let (doc_id, standalone_doc) = (Uuid::new_v4(), Uuid::new_v4());
  let leaf_page = make_view(
    ws,
    doc_id,
    "Spec",
    "page",
    Some(sub_folder.id),
    "0000000010",
  );
  let standalone = make_view(ws, standalone_doc, "Scratch", "page", None, "0000000020");

  for v in [&live_parent, &folder, &sub_folder, &leaf_page, &standalone] {
    vault.save_view(DEFAULT_ORIGIN, v).unwrap();
  }
  vault
    .save_markdown(DEFAULT_ORIGIN, doc_id, "Spec body")
    .unwrap();
  vault
    .save_markdown(DEFAULT_ORIGIN, standalone_doc, "Scratch body")
    .unwrap();

  let trashed = vault.trash_view_subtree(DEFAULT_ORIGIN, folder.id).unwrap();
  assert_eq!(trashed.len(), 3);

  let entries = vault.build_trash_entries(&vault.list_views(DEFAULT_ORIGIN));
  assert_eq!(entries.len(), 1);
  assert_eq!(entries[0].view.id, folder.id);
  assert_eq!(entries[0].original_path, "Projects");
  assert_eq!((entries[0].child_folders, entries[0].child_pages), (1, 1));
  assert!(!entries[0].deleted_label.is_empty());

  // Restoring a child whose parent is still deleted promotes child to root.
  assert_eq!(
    vault
      .restore_view_subtree(DEFAULT_ORIGIN, leaf_page.id)
      .unwrap(),
    vec![leaf_page.id]
  );
  let leaf_after = vault
    .list_views(DEFAULT_ORIGIN)
    .into_iter()
    .find(|v| v.id == leaf_page.id)
    .unwrap();
  assert!(!leaf_after.is_deleted && leaf_after.parent_view_id.is_none());

  assert_eq!(
    vault
      .restore_view_subtree(DEFAULT_ORIGIN, folder.id)
      .unwrap()
      .len(),
    2
  );
  assert!(
    vault
      .list_views(DEFAULT_ORIGIN)
      .iter()
      .all(|v| !v.is_deleted)
  );

  vault.trash_view_subtree(DEFAULT_ORIGIN, folder.id).unwrap();
  vault
    .trash_view_subtree(DEFAULT_ORIGIN, standalone.id)
    .unwrap();
  assert_eq!(vault.purge_all_trash(DEFAULT_ORIGIN, ws).unwrap(), 3);
  assert!(
    vault
      .load_markdown(DEFAULT_ORIGIN, standalone_doc)
      .is_none()
  );
}

#[test]
fn clone_view_copies_page_and_folder_subtrees_and_workspace_crud() {
  let vault = VaultStore::in_memory();
  let ws = Uuid::new_v4();
  vault
    .save_workspace_name(DEFAULT_ORIGIN, ws, "Engineering")
    .unwrap();
  assert!(
    vault
      .list_workspaces(DEFAULT_ORIGIN)
      .iter()
      .any(|(id, n)| *id == ws && n == "Engineering")
  );
  vault
    .save_workspace_name(DEFAULT_ORIGIN, ws, "Core Eng")
    .unwrap();
  assert!(
    vault
      .list_workspaces(DEFAULT_ORIGIN)
      .iter()
      .any(|(id, n)| *id == ws && n == "Core Eng")
  );

  let folder = make_view(ws, Uuid::new_v4(), "Guides", "folder", None, "0000000010");
  let doc_id = Uuid::new_v4();
  let page = make_view(
    ws,
    doc_id,
    "Onboarding",
    "page",
    Some(folder.id),
    "0000000010",
  );
  vault.save_view(DEFAULT_ORIGIN, &folder).unwrap();
  vault.save_view(DEFAULT_ORIGIN, &page).unwrap();
  vault
    .save_markdown(DEFAULT_ORIGIN, doc_id, "# Welcome\n\nStep one.")
    .unwrap();
  vault.set_view_icon(page.id, Some("🧭")).unwrap();

  let cloned_folder = vault
    .clone_view(DEFAULT_ORIGIN, folder.id, "Guides")
    .unwrap();
  assert_ne!(cloned_folder.id, folder.id);
  assert_ne!(cloned_folder.name, "Guides");
  let cloned_child = vault
    .list_views(DEFAULT_ORIGIN)
    .into_iter()
    .find(|v| v.parent_view_id == Some(cloned_folder.id))
    .expect("cloned child page");
  assert_ne!(cloned_child.id, page.id);
  assert_eq!(cloned_child.icon.as_deref(), Some("🧭"));
  assert!(
    vault
      .load_markdown(DEFAULT_ORIGIN, cloned_child.object_id)
      .unwrap()
      .contains("Step one.")
  );

  vault.delete_workspace(DEFAULT_ORIGIN, ws).unwrap();
  assert!(
    vault
      .list_views(DEFAULT_ORIGIN)
      .into_iter()
      .all(|v| v.workspace_id != ws)
  );
  assert!(vault.load_markdown(DEFAULT_ORIGIN, doc_id).is_none());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn default_vault_path_adopts_legacy_store_db_and_preserves_early_rust_fallback() {
  let root = std::env::temp_dir().join(format!("mica_vault_path_test_{}", Uuid::new_v4()));
  let legacy_db = root
    .join("roaming")
    .join("mica")
    .join("local")
    .join("store.db");
  let early_db = root.join("local").join("mica").join("vault.sqlite");
  let custom_dir = root.join("custom");

  // 1. MICA_DATA_DIR always takes precedence.
  assert_eq!(
    resolve_default_vault_path(
      Some(custom_dir.to_str().unwrap()),
      Some(legacy_db.clone()),
      Some(early_db.clone()),
    ),
    Some(custom_dir.join("store.db"))
  );

  // 2. Fresh install (neither exists) defaults to canonical legacy path `store.db`.
  assert_eq!(
    resolve_default_vault_path(None, Some(legacy_db.clone()), Some(early_db.clone())),
    Some(legacy_db.clone())
  );

  // 3. Early pure-Rust install (`vault.sqlite` exists, `store.db` does not) is preserved.
  std::fs::create_dir_all(early_db.parent().unwrap()).unwrap();
  std::fs::write(&early_db, b"").unwrap();
  assert_eq!(
    resolve_default_vault_path(None, Some(legacy_db.clone()), Some(early_db.clone())),
    Some(early_db.clone())
  );

  // 4. Legacy Flutter `store.db` takes precedence once present.
  std::fs::create_dir_all(legacy_db.parent().unwrap()).unwrap();
  std::fs::write(&legacy_db, b"").unwrap();
  assert_eq!(
    resolve_default_vault_path(None, Some(legacy_db.clone()), Some(early_db.clone())),
    Some(legacy_db.clone())
  );

  let _ = std::fs::remove_dir_all(&root);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn opening_legacy_local_store_db_preserves_notes_folders_and_snapshots() {
  let root = std::env::temp_dir().join(format!("mica_legacy_db_test_{}", Uuid::new_v4()));
  let legacy_db = root.join("mica").join("local").join("store.db");
  std::fs::create_dir_all(legacy_db.parent().unwrap()).unwrap();
  let db_str = legacy_db.to_str().unwrap().to_string();

  let ws_id = Uuid::new_v4();
  let folder_id = Uuid::new_v4();
  let doc_id = Uuid::new_v4();
  let page_id = Uuid::new_v4();

  // Seed directly with `mica_core::LocalStore` (exact engine used by legacy Flutter FFI).
  {
    let store = LocalStore::open(&db_str).unwrap();
    store
      .save_workspace(&LocalWorkspace {
        id: ws_id.to_string(),
        name: "旧版 Flutter 本地工作区".to_string(),
        position: "0000000010".to_string(),
        origin: DEFAULT_ORIGIN.to_string(),
        role: "owner".to_string(),
      })
      .unwrap();
    store
      .save_view(&LocalView {
        id: folder_id.to_string(),
        workspace_id: ws_id.to_string(),
        parent_id: None,
        object_id: folder_id.to_string(),
        object_type: "folder".to_string(),
        name: "历史笔记".to_string(),
        position: "0000000010".to_string(),
        trashed: false,
        origin: DEFAULT_ORIGIN.to_string(),
      })
      .unwrap();
    store
      .save_view(&LocalView {
        id: page_id.to_string(),
        workspace_id: ws_id.to_string(),
        parent_id: Some(folder_id.to_string()),
        object_id: doc_id.to_string(),
        object_type: "page".to_string(),
        name: "重要记录".to_string(),
        position: "0000000010".to_string(),
        trashed: false,
        origin: DEFAULT_ORIGIN.to_string(),
      })
      .unwrap();
    let doc = doc_from_markdown(
      "# 旧版标题\n\n这段内容来自 v0.14.11 Flutter 本地库。",
      Some(1),
    );
    store
      .save_doc(DEFAULT_ORIGIN, &doc_id.to_string(), &doc)
      .unwrap();
    store
      .create_local_version(DEFAULT_ORIGIN, &doc_id.to_string(), "v0.14.11 快照")
      .unwrap();
  }

  // Reopen through pure-Rust `VaultStore` and confirm zero-migration readability.
  {
    let vault = VaultStore::open_at(&db_str).unwrap();
    let workspaces = vault.list_workspaces(DEFAULT_ORIGIN);
    assert!(
      workspaces
        .iter()
        .any(|(id, name)| *id == ws_id && name == "旧版 Flutter 本地工作区")
    );
    let views = vault.list_views(DEFAULT_ORIGIN);
    assert_eq!(views.len(), 2);
    assert!(
      views
        .iter()
        .any(|v| v.id == page_id && v.parent_view_id == Some(folder_id))
    );
    let md = vault.load_markdown(DEFAULT_ORIGIN, doc_id).unwrap();
    assert!(md.contains("这段内容来自 v0.14.11 Flutter 本地库。"));
    let versions = vault.list_versions(DEFAULT_ORIGIN, doc_id);
    assert!(
      versions
        .iter()
        .any(|(_, label, _)| label == "v0.14.11 快照")
    );
  }

  let _ = std::fs::remove_dir_all(&root);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn legacy_prefs_seed_imports_only_non_secret_ui_fields() {
  let root = std::env::temp_dir().join(format!("mica_legacy_prefs_test_{}", Uuid::new_v4()));
  std::fs::create_dir_all(&root).unwrap();
  let legacy_json = root.join("prefs.json");
  std::fs::write(
    &legacy_json,
    r#"{
      "darkMode": true,
      "pageWidth": 960,
      "sidebarWidth": 320,
      "knownServers": ["https://notes.mica.dev/", "https://notes.mica.dev"],
      "serverCredentials": "[{\"token\":\"secret-should-not-import\"}]",
      "accessToken": "secret-jwt",
      "refreshToken": "secret-refresh"
    }"#,
  )
  .unwrap();

  let seeded = seed_non_secret_prefs_from_legacy(&legacy_json);
  assert_eq!(seeded.get("darkMode").map(String::as_str), Some("true"));
  assert_eq!(seeded.get(PREF_PAGE_WIDTH).map(String::as_str), Some("960"));
  assert_eq!(
    seeded.get(PREF_SIDEBAR_WIDTH).map(String::as_str),
    Some("320")
  );
  assert_eq!(
    seeded.get(PREF_KNOWN_SERVERS).map(String::as_str),
    Some(r#"["https://notes.mica.dev"]"#)
  );
  assert!(!seeded.contains_key(PREF_SERVER_CREDENTIALS));
  assert!(!seeded.contains_key("accessToken"));
  assert!(!seeded.contains_key("refreshToken"));

  let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn strip_web_secret_prefs_removes_credentials_while_keeping_ui_prefs() {
  let mut entries = BTreeMap::new();
  entries.insert("darkMode".to_string(), "true".to_string());
  entries.insert(PREF_PAGE_WIDTH.to_string(), "880".to_string());
  entries.insert(
    PREF_SERVER_CREDENTIALS.to_string(),
    r#"[{"origin":"https://mica.example.com","email":"a@b.c","token":"jwt","refresh_token":"rt"}]"#
      .to_string(),
  );

  assert!(strip_web_secret_prefs(&mut entries));
  assert!(!entries.contains_key(PREF_SERVER_CREDENTIALS));
  assert_eq!(entries.get("darkMode").map(String::as_str), Some("true"));
  assert_eq!(
    entries.get(PREF_PAGE_WIDTH).map(String::as_str),
    Some("880")
  );
  assert!(!strip_web_secret_prefs(&mut entries));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn cloud_cache_origin_isolates_accounts_quarantines_legacy_rows_and_replays_flutter_outbox() {
  use mica_sync::{SyncConfig, SyncEffect, SyncEngine, SyncEvent};

  let root = std::env::temp_dir().join(format!("mica_p0_1_isolation_{}", Uuid::new_v4()));
  let db_path = root.join("local").join("store.db");
  std::fs::create_dir_all(db_path.parent().unwrap()).unwrap();
  let db_str = db_path.to_str().unwrap().to_string();

  let server_raw = "https://Mica.Example.com:443/app/";
  let server_norm = crate::normalize_server_url(server_raw).unwrap();
  let key_a = crate::cloud_cache_origin(server_raw, "user-a").unwrap();
  let key_b = crate::cloud_cache_origin("https://mica.example.com/app", "user-b").unwrap();
  let legacy_bare = crate::legacy_cloud_cache_origin(server_raw).unwrap();
  assert_eq!(server_norm, "https://mica.example.com/app");
  assert_eq!(key_a, r#"["https://mica.example.com/app","user-a"]"#);

  let ws_a = Uuid::new_v4();
  let ws_b = Uuid::new_v4();
  let doc_a = Uuid::new_v4();
  let doc_b = Uuid::new_v4();
  let doc_legacy = Uuid::new_v4();

  // Seed as Flutter 0.14.11 (`LocalStore` directly):
  // - Account A has a page + an unpushed offline CRDT edit in `doc_update` outbox.
  // - Account B has its own separate page.
  // - A pre-#111 bare-URL row sits quarantined in the same DB.
  {
    let store = LocalStore::open(&db_str).unwrap();
    let mut base_a = doc_from_markdown("# Account A", Some(10));
    let sv0 = base_a.state_vector();
    let b_id = base_a
      .to_blocks()
      .into_iter()
      .find(|b| b.kind != "page")
      .unwrap()
      .id;
    base_a.text_insert(&b_id, 9, " offline edit");
    let offline_diff = base_a.encode_diff(&sv0).unwrap();

    store.save_doc(&key_a, &doc_a.to_string(), &base_a).unwrap();
    store
      .append_update(&key_a, &doc_a.to_string(), &offline_diff)
      .unwrap();

    let doc_b_state = doc_from_markdown("# Account B Secret", Some(20));
    store
      .save_doc(&key_b, &doc_b.to_string(), &doc_b_state)
      .unwrap();

    let legacy_doc = doc_from_markdown("# Pre-111 Quarantined", Some(30));
    store
      .save_doc(&legacy_bare, &doc_legacy.to_string(), &legacy_doc)
      .unwrap();
  }

  // Reopen through pure-Rust `VaultStore`:
  let vault = VaultStore::open_at(&db_str).unwrap();
  vault
    .save_view(
      &key_a,
      &make_view(ws_a, doc_a, "A Private", "page", None, "0000000010"),
    )
    .unwrap();
  vault
    .save_view(
      &key_b,
      &make_view(ws_b, doc_b, "B Private", "page", None, "0000000010"),
    )
    .unwrap();
  vault
    .save_view(
      &legacy_bare,
      &make_view(ws_a, doc_legacy, "Legacy Row", "page", None, "0000000010"),
    )
    .unwrap();

  // 1. Account A sees ONLY A's views/docs, never B's or quarantined legacy rows.
  let views_a = vault.list_views(&key_a);
  assert_eq!(views_a.len(), 1);
  assert_eq!(views_a[0].name, "A Private");
  assert!(vault.load_markdown(&key_a, doc_b).is_none());
  assert!(vault.load_markdown(&key_a, doc_legacy).is_none());

  // 2. Account B sees ONLY B's views/docs, never A's or quarantined legacy rows.
  let views_b = vault.list_views(&key_b);
  assert_eq!(views_b.len(), 1);
  assert_eq!(views_b[0].name, "B Private");
  assert!(vault.load_markdown(&key_b, doc_a).is_none());
  assert!(vault.load_markdown(&key_b, doc_legacy).is_none());

  // 3. `SyncEngine` created via `vault.create_sync_storage(&key_a, &doc_a)`
  //    seeds Account A's Flutter doc AND finds the pending offline outbox edit!
  let storage = vault.create_sync_storage(&key_a, &doc_a.to_string());
  let mut engine = SyncEngine::new(
    SyncConfig {
      client_id: Some(vault.client_id()),
      self_name: Some("Alice".into()),
      document_id: Some(doc_a.to_string()),
      restore_unacked: Vec::new(),
    },
    Some(storage),
  );
  let effects = engine.handle_event(SyncEvent::Connect);
  assert!(
    effects
      .iter()
      .any(|e| matches!(e, SyncEffect::Ready { .. }))
  );
  assert!(
    !engine.outbox_empty(),
    "Flutter 0.14.11 unpushed outbox edit must be queued for replay"
  );
  assert!(engine.all_blocks_json().contains("offline edit"));

  let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn sort_order_and_last_visited_persist_without_touching_manual_positions() {
  let vault = VaultStore::in_memory();
  let ws = Uuid::new_v4();
  let a = Uuid::new_v4();
  let b = Uuid::new_v4();
  let c = Uuid::new_v4();

  vault
    .save_view(
      DEFAULT_ORIGIN,
      &make_view(ws, c, "Gamma", "document", None, "0000000010"),
    )
    .unwrap();
  vault
    .save_view(
      DEFAULT_ORIGIN,
      &make_view(ws, a, "Alpha", "document", None, "0000000020"),
    )
    .unwrap();
  vault
    .save_view(
      DEFAULT_ORIGIN,
      &make_view(ws, b, "Beta", "document", None, "0000000030"),
    )
    .unwrap();

  // Default sort order is Manual.
  assert_eq!(vault.tree_sort_order(), crate::TreeSortOrder::manual());

  // Switch persisted sort order to Title asc, then Updated desc, then back to Manual.
  let title_asc = crate::TreeSortOrder::default_for(crate::TreeSortMode::Title);
  vault.set_tree_sort_order(title_asc).unwrap();
  assert_eq!(vault.tree_sort_order(), title_asc);

  // Record visit timestamps.
  vault.record_last_visited(b, 1_700_000_002_000).unwrap();
  vault.record_last_visited(a, 1_700_000_001_000).unwrap();
  let visited = vault.last_visited_map();
  assert_eq!(visited.get(&b), Some(&1_700_000_002_000));
  assert_eq!(visited.get(&a), Some(&1_700_000_001_000));

  // Persisted SQLite manual positions and real dates are intact!
  let listed = vault.list_workspace_views(DEFAULT_ORIGIN, ws);
  let names_by_pos: Vec<(&str, &str)> = listed
    .iter()
    .map(|v| (v.name.as_str(), v.position.as_str()))
    .collect();
  assert_eq!(
    names_by_pos,
    vec![
      ("Gamma", "0000000010"),
      ("Alpha", "0000000020"),
      ("Beta", "0000000030"),
    ]
  );
  assert!(
    listed.iter().all(|v| v.created_at != DateTime::UNIX_EPOCH),
    "list_views should populate real SQLite creation timestamps"
  );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn unsynced_edits_are_reported_until_the_server_confirms_them() {
  let vault = VaultStore::in_memory();
  let doc = Uuid::new_v4();
  assert!(!vault.has_unsynced_edits("o", doc));
  let mut edited = doc_from_markdown("Page", Some(10));
  let before = edited.state_vector();
  let block = edited.to_blocks().into_iter().find(|b| b.kind != "page");
  edited.text_insert(&block.unwrap().id, 4, " offline");
  let diff = edited.encode_diff(&before).unwrap();
  let mut storage = vault.create_sync_storage("o", &doc.to_string());
  let clock = storage.append_outbox(&diff).unwrap();
  assert!(vault.has_unsynced_edits("o", doc));
  assert!(!vault.has_unsynced_edits("other account", doc));
  storage.advance_cursor(None, Some(clock)).unwrap();
  assert!(!vault.has_unsynced_edits("o", doc));
}
