//! Stable insertion point for commands completed after a dialog or background work.
use crate::{DocPosition, DocSelection, EditorBlock, utf16_len};

#[derive(Debug, Clone)]
pub struct InsertionTarget {
  block: EditorBlock,
  start: u32,
  end: u32,
}

impl InsertionTarget {
  /// For a template insert, preserve an existing text selection's contents.
  /// Only the slash menu's own invocation token may be consumed.
  pub fn capture(
    block: EditorBlock,
    selection: &DocSelection,
    slash_token: Option<&str>,
  ) -> Option<Self> {
    if block.is_unit_block()
      || crate::interaction::is_atomic_selection_kind(block.effective_kind())
      || matches!(
        selection,
        DocSelection::TableCell { .. } | DocSelection::BlockAtom { .. }
      )
    {
      return None;
    }
    let end = selection.focus_pos().offset;
    if end > utf16_len(&block.text) {
      return None;
    }
    let start = if let Some(token) = slash_token {
      if !selection.is_collapsed() || !token.starts_with('/') {
        return None;
      }
      let start = end.checked_sub(utf16_len(token))?;
      if crate::utf16_slice(&block.text, start, end) != token {
        return None;
      }
      start
    } else {
      end
    };
    Some(Self { block, start, end })
  }

  pub fn block_id(&self) -> &str {
    &self.block.id
  }

  pub fn resolve(&self, index: usize, current: &EditorBlock) -> Option<DocSelection> {
    (current == &self.block).then(|| {
      DocSelection::from_positions(
        DocPosition::new(index, self.start),
        DocPosition::new(index, self.end),
      )
    })
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  #[test]
  fn rebase_only_the_same_unchanged_block_and_slash_token() {
    let block = EditorBlock::new("a", "paragraph", "📚 /book");
    let t =
      InsertionTarget::capture(block.clone(), &DocSelection::caret(1, 8), Some("/book")).unwrap();
    assert_eq!(
      t.resolve(3, &block),
      Some(DocSelection::TextRange {
        block_index: 3,
        anchor: 3,
        focus: 8
      })
    );
    assert!(
      t.resolve(3, &EditorBlock::new("a", "paragraph", "changed"))
        .is_none()
    );
    assert!(
      t.resolve(3, &EditorBlock::new("b", "paragraph", "📚 /book"))
        .is_none()
    );
    assert!(InsertionTarget::capture(block, &DocSelection::caret(1, 8), Some("/other")).is_none());
  }
  #[test]
  fn insertion_preserves_selected_text_without_a_replace_permission() {
    let b = EditorBlock::new("a", "paragraph", "hello");
    let sel = DocSelection::TextRange {
      block_index: 0,
      anchor: 1,
      focus: 4,
    };
    assert_eq!(
      InsertionTarget::capture(b.clone(), &sel, None)
        .unwrap()
        .resolve(0, &b),
      Some(DocSelection::caret(0, 4))
    );
  }

  #[test]
  fn structured_widget_code_blocks_are_rejected_regardless_of_case() {
    for lang in ["mica-db", "DATABASE", "MERMAID", "board", "MICA-BOARD"] {
      let mut block = EditorBlock::new("w1", "code_block", "{\"view\":\"table\"}");
      block.data = serde_json::json!({ "language": lang });
      assert!(
        block.is_unit_block(),
        "{lang} widget block should be treated as unit block"
      );
      assert!(
        InsertionTarget::capture(block.clone(), &DocSelection::caret(0, 0), None).is_none(),
        "InsertionTarget must refuse {lang} widget block"
      );
      assert!(
        TextTarget::capture(&[block], &DocSelection::caret(0, 0)).is_none(),
        "TextTarget must refuse {lang} widget block"
      );
    }
  }
}

// The original command targets an editor session by document generation in L2.
// Concrete block identity and contents decide whether a pending range still exists.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TextTarget {
  blocks: Vec<EditorBlock>,
  anchor: DocPosition,
  focus: DocPosition,
}

impl TextTarget {
  pub fn capture(body: &[EditorBlock], selection: &DocSelection) -> Option<Self> {
    if matches!(
      selection,
      DocSelection::BlockAtom { .. } | DocSelection::TableCell { .. }
    ) {
      return None;
    }
    let mut anchor = selection.anchor_pos();
    let mut focus = selection.focus_pos();
    let first = anchor.node.min(focus.node);
    let blocks = body.get(first..=anchor.node.max(focus.node))?;
    if blocks.len() > 1024 || blocks.iter().any(|b| b.is_unit_block()) {
      return None;
    }
    anchor.node -= first;
    focus.node -= first;
    if anchor.offset > blocks[anchor.node].utf16_len()
      || focus.offset > blocks[focus.node].utf16_len()
    {
      return None;
    }
    Some(Self {
      blocks: blocks.to_vec(),
      anchor,
      focus,
    })
  }

  pub fn resolve(&self, body: &[EditorBlock]) -> Option<DocSelection> {
    let id = &self.blocks.first()?.id;
    let first = body.iter().position(|b| &b.id == id)?;
    if body.get(first..first + self.blocks.len())? != self.blocks.as_slice() {
      return None;
    }
    let mut anchor = self.anchor;
    let mut focus = self.focus;
    if anchor.node >= self.blocks.len()
      || focus.node >= self.blocks.len()
      || anchor.offset > self.blocks[anchor.node].utf16_len()
      || focus.offset > self.blocks[focus.node].utf16_len()
    {
      return None;
    }
    anchor.node += first;
    focus.node += first;
    Some(DocSelection::from_positions(anchor, focus))
  }
}

#[cfg(test)]
mod collaboration_tests {
  use super::*;
  use crate::{EditorCommand, EditorSession};

  #[test]
  fn remote_edit_outside_the_utf16_target_survives_replace_and_undo() {
    let mut editor = EditorSession::from_markdown_with_client_id("A📚B\n\nother", Some(130));
    let mut peer = EditorSession::from_doc(
      mica_core::MicaDoc::from_update_with_client_id(&editor.encode_state(), Some(131)).unwrap(),
    );
    let range = DocSelection::from_positions(DocPosition::new(0, 1), DocPosition::new(0, 3));
    let snap = TextTarget::capture(editor.blocks(), &range).unwrap();
    peer.dispatch(EditorCommand::SetSelection {
      selection: Some(DocSelection::caret(1, 5)),
    });
    let remote = peer
      .dispatch(EditorCommand::InsertText {
        text: "编辑".into(),
      })
      .crdt_update
      .unwrap();
    editor.dispatch(EditorCommand::ApplyRemoteUpdate { update: remote });
    let edit = EditorCommand::PluginMarkdown {
      operation: "f4a93d1a-7e45-46eb-b1d5-74e70ed43fda".into(),
      target: snap.clone(),
      edit: crate::commands::PluginEdit::Replace,
      markdown: "书".into(),
    };
    let first = editor.dispatch(edit.clone());
    assert!(first.error.is_none() && first.crdt_update.is_some());
    let replay = editor.dispatch(edit);
    assert!(replay.error.is_none() && replay.crdt_update.is_none());
    assert_eq!(editor.blocks()[0].text, "A书B");
    peer.dispatch(EditorCommand::ApplyRemoteUpdate {
      update: first.crdt_update.unwrap(),
    });
    let undo = editor.dispatch(EditorCommand::Undo);
    peer.dispatch(EditorCommand::ApplyRemoteUpdate {
      update: undo.crdt_update.unwrap(),
    });
    assert_eq!(peer.blocks()[0].text, editor.blocks()[0].text);
    assert_eq!(editor.blocks()[0].text, "A📚B");
    assert_eq!(editor.blocks()[1].text, "other编辑");

    peer.dispatch(EditorCommand::SetSelection {
      selection: Some(DocSelection::caret(0, 1)),
    });
    let remote = peer
      .dispatch(EditorCommand::InsertText { text: "他".into() })
      .crdt_update
      .unwrap();
    editor.dispatch(EditorCommand::ApplyRemoteUpdate { update: remote });
    let late = editor.dispatch(EditorCommand::PluginMarkdown {
      operation: "late".into(),
      target: snap,
      edit: crate::commands::PluginEdit::Replace,
      markdown: "overwrite".into(),
    });
    assert!(late.error.is_some() && late.crdt_update.is_none());
    assert_eq!(editor.blocks()[0].text, "A他📚B");
  }
}

#[cfg(test)]
mod append_tests {
  use super::*;
  use crate::{EditorCommand, EditorSession, commands::PluginEdit};
  #[test]
  fn typed_template_heading_keeps_block_semantics_at_the_caret() {
    for (at, expected) in [
      (0, vec!["标题", "原文"]),
      (1, vec!["原", "标题", "文"]),
      (2, vec!["原文", "标题"]),
    ] {
      let mut session = EditorSession::from_markdown("原文");
      let captured = TextTarget::capture(session.blocks(), &DocSelection::caret(0, at)).unwrap();
      let patch = session.dispatch(EditorCommand::PluginMarkdown {
        operation: "template".into(),
        target: captured,
        edit: PluginEdit::Insert,
        markdown: "# 标题".into(),
      });
      assert!(patch.error.is_none());
      assert_eq!(
        session
          .blocks()
          .iter()
          .map(|b| b.text.as_str())
          .collect::<Vec<_>>(),
        expected
      );
      assert_eq!(
        session
          .blocks()
          .iter()
          .find(|b| b.text == "标题")
          .unwrap()
          .kind,
        "heading"
      );
      session.dispatch(EditorCommand::Undo);
      assert_eq!(session.blocks().len(), 1);
      assert_eq!(session.blocks()[0].text, "原文");
    }
  }
  #[test]
  fn append_starts_after_the_original_block_and_undoes_as_one_operation() {
    let mut editor = EditorSession::from_markdown("原段落\n\n末段");
    let range = TextTarget::capture(editor.blocks(), &DocSelection::caret(0, 1)).unwrap();
    let result = editor.dispatch(EditorCommand::PluginMarkdown {
      operation: "append".into(),
      target: range,
      edit: PluginEdit::Append,
      markdown: "# 插入标题\n\n新段落".into(),
    });
    assert!(result.error.is_none());
    assert_eq!(
      editor
        .blocks()
        .iter()
        .map(|b| b.text.as_str())
        .collect::<Vec<_>>(),
      ["原段落", "插入标题", "新段落", "末段"]
    );
    editor.dispatch(EditorCommand::Undo);
    assert_eq!(editor.blocks().len(), 2);
    assert_eq!(editor.blocks()[1].text, "末段");
  }
}
