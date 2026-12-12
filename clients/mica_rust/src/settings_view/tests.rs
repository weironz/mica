use super::*;
use chrono::Duration;

fn mk_view(
  id: Uuid,
  parent: Option<Uuid>,
  object_type: &str,
  name: &str,
  deleted: bool,
  updated_at: DateTime<Utc>,
) -> MicaView {
  MicaView {
    id,
    workspace_id: Uuid::new_v4(),
    parent_view_id: parent,
    object_id: id,
    object_type: object_type.to_string(),
    name: name.to_string(),
    icon: None,
    position: "a0".to_string(),
    is_deleted: deleted,
    created_by: Uuid::new_v4(),
    created_at: updated_at,
    updated_at,
    state_bytes: None,
    encrypted_meta: None,
  }
}

#[test]
fn page_width_presets_and_labels_cover_four_stops_and_custom() {
  assert_eq!(PAGE_WIDTH_DEFAULT, 800);
  assert_eq!(PAGE_WIDTH_FULL, 1880);
  assert_eq!(format_page_width_label(680), "紧凑 · 680 px");
  assert_eq!(format_page_width_label(800), "标准 · 800 px");
  assert_eq!(format_page_width_label(1040), "宽 · 1040 px");
  assert_eq!(format_page_width_label(1880), "全宽");
  assert_eq!(format_page_width_label(1120), "自定义 · 1120 px");
}

#[test]
fn editor_font_size_default_and_labels() {
  assert_eq!(EDITOR_FONT_PX_DEFAULT, 16);
  assert_eq!(format_editor_font_size_label(14), "14 px · 紧凑");
  assert_eq!(format_editor_font_size_label(16), "16 px · 标准");
  assert_eq!(format_editor_font_size_label(18), "18 px · 大");
  assert_eq!(format_editor_font_size_label(19), "19 px");
}

#[test]
fn ai_provider_id_validation_rules() {
  assert!(is_valid_ai_provider_id("deepseek"));
  assert!(is_valid_ai_provider_id("nvidia-glm5.2"));
  assert!(is_valid_ai_provider_id("local_v1"));
  assert!(!is_valid_ai_provider_id(""));
  assert!(!is_valid_ai_provider_id("DeepSeek"));
  assert!(!is_valid_ai_provider_id("-bad"));
  assert!(!is_valid_ai_provider_id("bad/id"));
  assert!(!is_valid_ai_provider_id("bad id"));
}

#[test]
fn format_bytes_and_relative_time_helpers() {
  assert_eq!(format_bytes_human(512), "512 B");
  assert_eq!(format_bytes_human(2048), "2.0 KB");
  assert_eq!(format_bytes_human(5 * 1024 * 1024), "5.0 MB");

  let now = Utc::now();
  assert_eq!(
    format_relative_time(now - Duration::seconds(20), now),
    "刚刚"
  );
  assert_eq!(
    format_relative_time(now - Duration::minutes(12), now),
    "12 分钟前"
  );
  assert_eq!(
    format_relative_time(now - Duration::hours(3), now),
    "3 小时前"
  );
  assert_eq!(format_relative_time(now - Duration::days(2), now), "2 天前");
}

#[test]
fn trash_root_entries_collapse_subtrees_and_resolve_live_path() {
  let now = Utc::now();
  let live_root = Uuid::new_v4();
  let del_folder = Uuid::new_v4();
  let del_sub = Uuid::new_v4();
  let del_page = Uuid::new_v4();

  let live = vec![mk_view(live_root, None, "folder", "项目", false, now)];
  let deleted = vec![
    mk_view(
      del_folder,
      Some(live_root),
      "folder",
      "归档",
      true,
      now - Duration::minutes(5),
    ),
    mk_view(
      del_sub,
      Some(del_folder),
      "folder",
      "子目录",
      true,
      now - Duration::minutes(5),
    ),
    mk_view(
      del_page,
      Some(del_sub),
      "page",
      "旧文档",
      true,
      now - Duration::minutes(5),
    ),
  ];

  let entries = build_trash_root_entries(&deleted, &live, now);
  assert_eq!(entries.len(), 1);
  assert_eq!(entries[0].view.id, del_folder);
  assert_eq!(entries[0].original_path, "项目");
  assert_eq!(entries[0].child_folders, 1);
  assert_eq!(entries[0].child_pages, 1);
  assert_eq!(entries[0].relative_deleted, "5 分钟前");
}
