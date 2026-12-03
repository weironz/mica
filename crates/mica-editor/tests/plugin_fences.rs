use std::collections::BTreeMap;

use mica_editor::{DocPosition, DocSelection, EditorCommand, EditorSession, PasteInput};

const FENCE: &str = "mica-example-reading-timeline";
const SOURCE: &str = "#!/bin/sh\n资料 <time> & `注释`\n```\n第一章";

fn assert_fence(session: &EditorSession, source: &str) {
  let blocks = session.blocks();
  assert_eq!(blocks[0].kind, "code_block");
  assert_eq!(blocks[0].data["language"], FENCE);
  assert_eq!(blocks[0].text, source);
}

#[test]
fn plugin_fence_survives_export_and_markdown_clipboard_paste() {
  for source in ["", SOURCE, "日期\n"] {
    let markdown = format!("~~~~{FENCE}\n{source}\n~~~~\n\nNote");
    let mut original = EditorSession::from_markdown(&markdown);
    assert_fence(&original, source);
    let exported = original.export_markdown(&BTreeMap::new());
    assert_fence(&EditorSession::from_markdown(&exported), source);

    original.dispatch(EditorCommand::SetSelection {
      selection: Some(DocSelection::CrossBlock {
        anchor: DocPosition::new(0, 0),
        focus: DocPosition::new(1, 4),
      }),
    });
    let clipboard = original
      .dispatch(EditorCommand::CopySelection {
        image_urls: BTreeMap::new(),
      })
      .clipboard_out
      .expect("copy selected code block");
    let mut pasted = EditorSession::from_markdown("");
    pasted.dispatch(EditorCommand::Paste {
      input: PasteInput::Markdown {
        markdown: clipboard.markdown,
        plain: clipboard.plain,
        rich: true,
      },
    });
    assert_fence(&pasted, source);
    assert_eq!(pasted.blocks().len(), 2);
    assert_eq!(pasted.blocks()[1].text, "Note");
  }
}

#[test]
fn plugin_fence_can_be_edited_offline_and_synced_as_source() {
  let mut origin =
    EditorSession::from_markdown_with_client_id(&format!("~~~~{FENCE}\n{SOURCE}\n~~~~"), Some(101));
  let mut peer = EditorSession::from_doc(
    mica_core::MicaDoc::from_update_with_client_id(&origin.encode_state(), Some(202)).unwrap(),
  );
  peer.dispatch(EditorCommand::SetSelection {
    selection: Some(DocSelection::caret(0, peer.blocks()[0].utf16_len())),
  });
  let edited = peer.dispatch(EditorCommand::InsertText {
    text: "📖".into()
  });
  let expected = format!("{SOURCE}📖");
  assert_fence(&peer, &expected);
  origin.dispatch(EditorCommand::ApplyRemoteUpdate {
    update: edited
      .crdt_update
      .expect("local edit emits an incremental update"),
  });
  assert_fence(&origin, &expected);
  assert_fence(
    &EditorSession::from_markdown(&origin.export_markdown(&BTreeMap::new())),
    &expected,
  );
}
