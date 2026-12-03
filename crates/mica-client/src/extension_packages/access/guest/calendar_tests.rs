use super::*;
use crate::{
  ClaimTracker, WorldOrigin,
  extension_packages::{
    access::{AccessContext, FolderScope, summaries::SummarySource},
    tests::{Temp, run},
  },
  storage::VaultStore,
};
use mica_api_types::{View, page_summaries::Query};
use serde_json::json;

const PACKAGE: &str = "example.calendar";

#[test]
fn installed_calendar_lists_scoped_real_pages_and_paginates_with_host_cursor() {
  let root = Temp::new();
  let store = run(PackageStore::open_at(&root.0)).unwrap();
  let bundle = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../examples/extensions/calendar.micaext"
  ));
  run(store.install(bundle)).unwrap();
  run(store.set_enabled(PACKAGE, true)).unwrap();
  let pkg = run(store.list()).unwrap().pop().unwrap();
  let ws = Uuid::new_v4();
  let session = SessionAccess::new(
    AccessContext::local(ws),
    ClaimTracker::new(WorldOrigin::Local).switch_workspace(Some(ws)),
  )
  .unwrap();
  let mount = session.open_view().unwrap();
  let vault = VaultStore::in_memory();
  let stamp = chrono::Utc::now();
  let today = stamp.with_timezone(&chrono::Local).date_naive().to_string();
  let row = |kind: &str, title: &str, parent: Option<Uuid>| {
    let id = Uuid::new_v4();
    let row:View=serde_json::from_value(json!({"id":id,"workspace_id":ws,"object_id":Uuid::new_v4(),"object_type":kind,"name":title,"position":"1","parent_view_id":parent,"created_at":stamp,"updated_at":stamp})).unwrap();
    vault.save_view("local", &row).unwrap();
    id
  };
  let folder = row("folder", "书架", None);
  row("document", "目录外笔记", None);
  row("database", "目录内数据库", Some(folder));
  let page_ids: Vec<_> = (0..21)
    .map(|i| {
      row(
        if i % 2 == 0 { "page" } else { "document" },
        &format!("读书笔记 {i}"),
        Some(folder),
      )
    })
    .collect();
  let scope = FolderScope::Folder(folder);
  for c in ["recent", "calendar"] {
    run(session.grant(&store, &pkg, c, Permission::PagesMetadataRead, scope)).unwrap();
  }
  let target = AccessTarget::workspace(ws);
  for (c, recent_limit) in [("recent", "10"), ("recent", "5"), ("calendar", "5")] {
    if recent_limit == "5" {
      run(store.set_declared_setting(&pkg, "recent-limit", json!("5"))).unwrap();
    }
    let request = ViewRequest {
      today: today.clone(),
      ..Default::default()
    };
    let initial = run(session.run_guest(
      &store,
      GuestCall {
        package: PACKAGE,
        contribution: c,
        view: Some(mount.id()),
        target: &target,
        input: GuestInput::View(request.clone()),
      },
    ))
    .unwrap();
    let GuestOutput::ViewDirective(ViewDirective::QueryPages {
      filter,
      limit,
      navigation,
      ..
    }) = session.take_guest_result(initial).unwrap()
    else {
      panic!("guest must request host metadata")
    };
    let query = Query {
      filter,
      limit,
      cursor: None,
    };
    let input = ViewRequest {
      navigation,
      ..request
    };
    let page = |q| {
      run(session.run_view_page(
        &store,
        ViewPageCall {
          package: PACKAGE,
          contribution: c,
          mount: mount.id(),
          source: SummarySource::Device(&vault),
          query: q,
          input: input.clone(),
        },
      ))
      .unwrap()
    };
    let mut cursor = None;
    let mut seen = std::collections::BTreeSet::new();
    let mut sizes = Vec::new();
    loop {
      let (reply, next) = page(Query {
        cursor,
        ..query.clone()
      });
      let GuestOutput::ViewDirective(ViewDirective::Present { root, .. }) =
        session.take_guest_result(reply).unwrap()
      else {
        panic!("expected native presentation")
      };
      let json = serde_json::to_string(&root).unwrap();
      assert!(!json.contains("目录外笔记"));
      assert!(!json.contains("目录内数据库"));
      if c == "calendar" {
        assert!(json.contains(r#""columns":7"#));
      }
      let mut count = 0;
      for id in &page_ids {
        if json.contains(&format!("open:{id}")) {
          assert!(seen.insert(*id));
          count += 1;
        }
      }
      sizes.push(count);
      let Some(next) = next else { break };
      assert!(json.contains("next-page"));
      cursor = Some(next);
    }
    assert_eq!(seen.len(), page_ids.len());
    assert_eq!(
      sizes,
      match (c, recent_limit) {
        ("recent", "5") => vec![5, 5, 5, 5, 1],
        ("recent", _) => vec![10, 10, 1],
        _ => vec![20, 1],
      }
    );
  }
}
