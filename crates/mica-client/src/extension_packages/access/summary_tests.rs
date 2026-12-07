use super::*;
use crate::extension_packages::tests::Temp;
use mica_api_types::View;
use serde_json::json;

fn row(workspace: Uuid, kind: &str, name: &str, parent: Option<Uuid>) -> View {
  let id = Uuid::new_v4();
  serde_json::from_value(json!({
    "id": id, "workspace_id": workspace, "object_id": id, "object_type": kind,
    "parent_view_id": parent, "name": name, "position":"01",
    "created_at":"2026-01-01T01:02:03.001001Z", "updated_at":"2026-02-01T01:02:03.002002Z"
  }))
  .unwrap()
}

#[test]
fn page_summaries_sqlite_keeps_unknown_historical_dates_and_real_cloud_dates() {
  let root = Temp::new();
  let path = root.0.join("dates.sqlite");
  let vault = VaultStore::open_at(path.to_str().unwrap()).unwrap();
  let ws = Uuid::new_v4();
  let mut old = row(ws, "document", "Legacy", None);
  vault.save_view("local", &old).unwrap();
  let fresh = row(ws, "document", "Fresh", None);
  vault.save_view("local", &fresh).unwrap();
  let sql = rusqlite::Connection::open(&path).unwrap();
  sql
    .execute(
      "DELETE FROM local_view_dates WHERE origin='local' AND id=?1",
      [old.id.to_string()],
    )
    .unwrap();
  let query = Query::default();
  let read = |origin| {
    query
      .project(ws, None, &vault.summary_views(origin, ws).unwrap())
      .unwrap()
      .items
  };
  let rows = read("local");
  assert_eq!(rows.len(), 2);
  assert_eq!(rows[0].id, fresh.id);
  assert!(rows[0].created_at.is_some() && rows[0].updated_at.is_some());
  assert!(rows[1].created_at.is_none() && rows[1].updated_at.is_none());
  vault
    .save_markdown("local", old.object_id, "private body")
    .unwrap();
  let saved = read("local").into_iter().find(|x| x.id == old.id).unwrap();
  assert!(saved.created_at.is_none() && saved.updated_at.is_some());
  assert!(
    !serde_json::to_string(&saved)
      .unwrap()
      .contains("private body")
  );
  old.name = "Renamed".into();
  vault.save_view("local", &old).unwrap();
  let changed = read("local").into_iter().find(|x| x.id == old.id).unwrap();
  assert!(changed.created_at.is_none() && changed.updated_at.is_some());
  let origin = crate::cloud_cache_origin("https://example.test", "first").unwrap();
  vault.save_view(&origin, &old).unwrap();
  let remote = &read(&origin)[0];
  assert_eq!(remote.created_at, Some(old.created_at));
  assert_eq!(remote.updated_at, Some(old.updated_at));
  let different = crate::cloud_cache_origin("https://example.test", "second").unwrap();
  assert!(read(&different).is_empty());
}

#[cfg(windows)]
#[test]
fn page_summaries_host_rechecks_scopes_after_move_click_and_revoke() {
  use crate::extension_packages::access::AccessContext;
  use crate::extension_packages::tests::run;
  use crate::{ClaimTracker, WorldOrigin};
  use base64::Engine;
  let root = Temp::new();
  let packages = run(PackageStore::open_at(&root.0)).unwrap();
  let manifest = "id='example.calendar'\nname='Calendar'\nversion='1.0.0'\napi_version=1\nmodule='calendar.wasm'\n[[views]]\nid='calendar'\nplacement='tab'\npermissions=['pages.metadata.read','pages.open']";
  let module = b"\0asm\x01\0\0\0";
  let raw = json!({"manifest":manifest,"manifest_sha256":crate::sha256_hex(manifest.as_bytes()),"resources":{
    "calendar.wasm":{"base64":base64::engine::general_purpose::STANDARD.encode(module),"sha256":crate::sha256_hex(module)}
  }});
  run(packages.install(&raw.to_string())).unwrap();
  let id = "example.calendar";
  run(packages.set_enabled(id, true)).unwrap();
  let pkg = run(packages.list()).unwrap().pop().unwrap();

  let ws = Uuid::new_v4();
  let server = "https://mica.example";
  let user = "first";
  let origin = crate::cloud_cache_origin(server, user).unwrap();
  let vault = VaultStore::in_memory();
  let allowed = row(ws, "folder", "Allowed", None);
  let other = row(ws, "folder", "Outside", None);
  let child = row(ws, "folder", "Nested", Some(allowed.id));
  let mut a = row(ws, "page", "A", Some(child.id));
  let b = row(ws, "document", "B", Some(child.id));
  let outside = row(ws, "document", "Secret", Some(other.id));
  let mut deleted = row(ws, "document", "Trashed", Some(child.id));
  deleted.is_deleted = true;
  let wrong_workspace = row(Uuid::new_v4(), "document", "Another workspace", None);
  for view in [&allowed, &other, &child, &a, &b, &outside] {
    vault.save_view(&origin, view).unwrap();
  }
  vault.save_view(&origin, &deleted).unwrap();
  vault.save_view(&origin, &wrong_workspace).unwrap();
  vault
    .save_view("local", &row(ws, "document", "Local only", None))
    .unwrap();
  let mut tracker = ClaimTracker::new(WorldOrigin::Cloud {
    server_url: server.into(),
  });
  let claim = tracker.switch_workspace(Some(ws));
  let host = SessionAccess::new(AccessContext::cloud(server, user, ws).unwrap(), claim).unwrap();
  let view = host.open_view().unwrap();
  let list = |q| {
    run(host.page_summaries(
      &packages,
      id,
      "calendar",
      Some(view.id()),
      SummarySource::Device(&vault),
      q,
    ))
  };
  let open = |page| {
    run(host.resolve_summary_page(
      &packages,
      id,
      "calendar",
      Some(view.id()),
      SummarySource::Device(&vault),
      page,
    ))
  };
  assert!(list(Query::default()).is_err());
  run(host.grant(
    &packages,
    &pkg,
    "calendar",
    Permission::PagesMetadataRead,
    FolderScope::Folder(allowed.id),
  ))
  .unwrap();
  let mut q = Query {
    limit: 1,
    filter: Filter {
      folder: Some(child.id),
      sort: mica_api_types::page_summaries::Sort::Title,
      ..Default::default()
    },
    ..Default::default()
  };
  let first = list(q.clone()).unwrap();
  assert_eq!(first.coverage, Coverage::CachedOnly);
  assert_eq!(first.page.items[0].id, a.id);
  q.cursor = first.page.next;
  let second = list(q.clone()).unwrap().page;
  assert_eq!(second.items[0].id, b.id);
  assert!(second.next.is_none());
  q.filter.folder = Some(other.id);
  assert!(list(q.clone()).is_err());
  q.cursor = None;
  assert!(list(q).unwrap().page.items.is_empty());
  assert!(open(a.id).is_err());
  run(host.grant(
    &packages,
    &pkg,
    "calendar",
    Permission::PagesOpen,
    FolderScope::Workspace,
  ))
  .unwrap();
  assert_eq!(open(a.id).unwrap(), a.id);
  a.parent_view_id = Some(other.id);
  vault.save_view(&origin, &a).unwrap();
  assert!(open(a.id).is_err());
  assert_eq!(list(Query::default()).unwrap().page.items.len(), 1);
  run(host.revoke(&packages, id, "calendar", Permission::PagesMetadataRead)).unwrap();
  assert!(open(b.id).is_err());
  assert!(list(Query::default()).is_err());
}
