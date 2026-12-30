use super::*;
use crate::doc_markdown::{doc_from_markdown, markdown_from_doc};

/// Edit `before` into `after` while the page itself says `page`.
fn merged(page: &str, before: &str, after: &str) -> String {
  let mut doc = doc_from_markdown(page, Some(7));
  let edit = PageEdit {
    before: before.into(),
    after: after.into(),
    ..Default::default()
  };
  apply_page_edits(&mut doc, std::slice::from_ref(&edit));
  let once = markdown_from_doc(&doc);
  // A send whose answer got lost is sent again.
  apply_page_edits(&mut doc, &[edit]);
  assert_eq!(markdown_from_doc(&doc), once, "applying twice adds nothing");
  once
}

const PAGE: &str = "# T\n\nintro\n\n- [ ] one\n- [ ] two\n\noutro";

#[test]
fn an_edit_to_the_current_page_arrives_exactly() {
  for after in [
    PAGE.replace("[ ] two", "[x] two"),
    PAGE.replace("intro", "**intro** more"),
    PAGE.replace("# T", "## T"),
    PAGE.replace("intro\n\n", ""),
    PAGE.replace("intro\n\n", "intro\n\nnew a\n\nnew b\n\n"),
    PAGE.replace("outro", "outro\n\n| a | b |\n| --- | --- |\n| 1 | 2 |"),
    PAGE.replace("- [ ] one\n- [ ] two", "- [ ] two\n- [ ] one"),
    format!("top\n\n{PAGE}"),
    format!("---\nstatus: todo\n---\n{PAGE}"),
    String::new(),
  ] {
    assert_eq!(merged(PAGE, PAGE, &after), after);
  }
}

#[test]
fn ticking_a_todo_keeps_what_others_wrote() {
  let page = "# T\n\nintro, rewritten\n\nadded\n\n- [ ] one\n- [ ] two!\n\noutro";
  assert_eq!(
    merged(page, PAGE, &PAGE.replace("[ ] two", "[x] two")),
    page.replace("[ ] two!", "[x] two!")
  );
}

#[test]
fn a_copy_that_never_loaded_only_adds() {
  assert_eq!(merged(PAGE, "", "typed"), format!("typed\n\n{PAGE}"));
}

#[test]
fn ticking_a_todo_someone_deleted_does_not_bring_it_back() {
  let page = "# T\n\nintro\n\n- [ ] one\n\noutro";
  assert_eq!(
    merged(page, PAGE, &PAGE.replace("[ ] two", "[x] two")),
    page
  );
}

#[test]
fn text_rewritten_on_both_sides_keeps_both() {
  let page = PAGE.replace("intro", "their intro");
  assert_eq!(
    merged(&page, PAGE, &PAGE.replace("intro", "my intro")),
    page.replace("their intro", "their intro\n\nmy intro")
  );
  assert_eq!(merged(&page, PAGE, &PAGE.replace("intro\n\n", "")), page);
}

#[test]
fn properties_change_only_when_the_edit_changed_them() {
  let page = format!("---\nstatus: done\n---\n{PAGE}");
  let copy = format!("---\nstatus: todo\n---\n{PAGE}");
  let after = copy.replace("intro", "intro!");
  assert_eq!(
    merged(&page, &copy, &after),
    page.replace("intro", "intro!")
  );
}

#[test]
fn untouched_and_moved_blocks_keep_data_markdown_cannot_carry() {
  let mut image = Block::new("img", "image");
  image.data = serde_json::json!({ "url": "https://x.test/a.png", "file_id": "f1" });
  let mut doc = doc_from_markdown("one\n\ntwo ", None);
  let root = doc.root_block_id();
  doc.insert_block(&root, 0, &image);
  let before = markdown_from_doc(&doc);
  let (picture, rest) = before.split_once("\n\n").unwrap();
  let edit = PageEdit {
    before: before.clone(),
    after: format!("{rest}\n\n{picture}"),
    ..Default::default()
  };
  apply_page_edits(&mut doc, &[edit]);
  let blocks = doc.to_blocks();
  let images: Vec<_> = blocks.iter().filter(|b| b.kind == "image").collect();
  assert_eq!(images.len(), 1);
  assert_eq!(images[0].data["file_id"], "f1");
}

#[test]
fn an_uploaded_image_arrives_with_its_file() {
  let mut doc = doc_from_markdown("one", None);
  let url = "https://x.test/blob/a%20b.png";
  let data = serde_json::json!({ "file_id": "f1", "name": "a b.png", "e2ee_file": { "k": 1 } });
  let edit = PageEdit {
    before: "one".into(),
    after: format!("one\n\n![]({url})"),
    images: [(url.to_string(), data.clone())].into(),
  };
  apply_page_edits(&mut doc, &[edit.clone(), edit]);
  let images: Vec<_> = doc
    .to_blocks()
    .into_iter()
    .filter(|b| b.kind == "image")
    .collect();
  assert_eq!(images.len(), 1);
  assert_eq!(images[0].data, data);
}

#[test]
fn edits_merge_with_a_concurrent_writer_on_the_same_lineage() {
  let base = doc_from_markdown(PAGE, None).encode_state();
  let mut mine = MicaDoc::from_update(&base).unwrap();
  let mut theirs = MicaDoc::from_update(&base).unwrap();
  let update = apply_page_edits(
    &mut mine,
    &[PageEdit {
      before: PAGE.into(),
      after: PAGE.replace("[ ] one", "[x] one"),
      ..Default::default()
    }],
  )
  .unwrap();
  let outro = theirs.to_blocks().last().unwrap().id.clone();
  theirs.set_block_text(&outro, "outro, theirs", &[]);
  theirs.apply_update(&update).unwrap();
  assert_eq!(
    markdown_from_doc(&theirs),
    PAGE
      .replace("[ ] one", "[x] one")
      .replace("outro", "outro, theirs")
  );
}

#[test]
fn operations_use_the_wire_shape_the_server_reads() {
  let doc = doc_from_markdown("- [ ] a", None);
  let ops = merge_page_edit(
    &doc.root_block_id(),
    &doc.to_blocks(),
    &PageEdit {
      before: "- [ ] a".into(),
      after: "- [x] a\n\nb".into(),
      ..Default::default()
    },
  );
  let wire = serde_json::to_value(&ops).unwrap();
  assert_eq!(wire[0]["type"], "update_block");
  assert_eq!(wire[0]["data"]["checked"], true);
  assert!(wire[0].get("text").is_none(), "unchanged text is not sent");
  assert_eq!(wire[1]["type"], "insert_block");
  assert_eq!(wire[1]["index"], 1);
}

#[test]
fn table_cells_written_on_both_sides_all_stay() {
  let table =
    |a: &str, b: &str, c: &str| format!("| h | i |\n| --- | --- |\n| {a} | {b} |\n| {c} | z |");
  let old = table("a", "b", "c");
  // Different cells, then the same one.
  assert_eq!(
    merged(&table("a", "theirs", "c"), &old, &table("a", "b", "mine")),
    table("a", "theirs", "mine")
  );
  assert_eq!(
    merged(&table("theirs", "b", "c"), &old, &table("mine", "b", "c")),
    table("theirs<br>mine", "b", "c")
  );
}

#[test]
fn a_cell_edit_keeps_the_column_widths_markdown_cannot_carry() {
  let md = "| h |\n| --- |\n| a |";
  let mut doc = doc_from_markdown(md, Some(7));
  let table = doc
    .to_blocks()
    .into_iter()
    .find(|b| b.kind == "table")
    .unwrap();
  let mut data = table.data.clone();
  data["width"] = 1.5.into();
  doc.update_block_fields(&table.id, None, None, Some(&data));
  let edit = PageEdit {
    before: md.into(),
    after: md.replace("| a |", "| ab |"),
    ..Default::default()
  };
  apply_page_edits(&mut doc, &[edit]).unwrap();
  let now = doc.get_block(&table.id).unwrap();
  assert_eq!(now.data["width"], 1.5);
  assert_eq!(markdown_from_doc(&doc), md.replace("| a |", "| ab |"));
}
