//! Atomic block renderer registry for Mica's pure-Rust L3 shell.
//!
//! The ONE place that maps a non-prose block kind to its renderer (AGENTS.md
//! 「渲染扩展走机制」). Math (RaTeX), Mermaid (merman), embedded whiteboards
//! (`mica-board`), code blocks, images, tables and dividers register here;
//! `block_views::render_block_body` asks [`render_atomic_block`] first and only
//! falls back to the prose renderer when the kind is not registered. A new
//! atomic block kind is one arm here plus its view module — never another branch
//! in `editor_view.rs` / `block_views.rs`.

use crate::i18n::{t, ui};
use std::rc::Rc;

use nsh_base::button;
use nsh_core::{element::Position, geometry::px, prelude::*};

use mica_editor::{EditorBlock, EditorCommand};

use crate::{
  block_views::{BlockRenderEnv, live_index},
  editor_bridge::{MicaDocumentBridge, effective_block_kind},
};

/// Whether `block` is a non-prose block that needs a clickable inter-block gap
/// when directly adjacent to another non-prose block (`#203`, `#217`).
pub(crate) fn block_needs_inter_block_gap(block: &EditorBlock) -> bool {
  mica_editor::needs_inter_block_insert_gap(effective_block_kind(block))
}

/// Reactive check for whether the block at `at.index() + offset` (typically `-1`
/// or `+1`) is a non-prose block needing an inter-block insertion gap.
/// Subscribes only to `block_kind_rev_signal` (not neighbor `block_rev_signal`),
/// so typing inside an adjacent block never triggers re-evaluation.
pub(crate) fn adjacent_non_prose_signal(
  bridge: Rc<MicaDocumentBridge>,
  at: Position,
  offset: isize,
) -> Memo<bool> {
  computed(move || {
    bridge.block_kind_rev_signal().get();
    let Some(neighbor_idx) = at.index().checked_add_signed(offset) else {
      return false;
    };
    bridge.with_blocks(|blocks| {
      blocks
        .get(neighbor_idx)
        .is_some_and(block_needs_inter_block_gap)
    })
  })
}

/// Kinds whose view follows its block's text by itself. It is not rebuilt for each
/// change, which would close the source editor the user is typing in.
pub(crate) fn follows_its_block(kind: &str) -> bool {
  matches!(kind, "code_block" | "mermaid" | "math" | "math_block")
}

/// Render `block` with its registered atomic renderer; kinds that are not
/// registered (paragraph, heading, list, quote, …) go to `prose`.
pub(crate) fn render_atomic_block(
  env: &BlockRenderEnv,
  at: Position,
  kind: &str,
  block: EditorBlock,
  prose: impl FnOnce(EditorBlock) -> AnyElement,
) -> AnyElement {
  let block_id = block.id.clone();
  let body = match kind {
    "code_block" => {
      let rev_sig = env.bridge.block_rev_signal(&block.id);
      crate::extension_renderers::block(env, at, block.id, rev_sig)
    }
    "board" => crate::block_atomic_views::render_board_block_view(env, at, block).into_element(),
    "database" => crate::embedded_db::render_embedded_db_block_view(env, at, block).into_element(),
    "mermaid" => {
      crate::block_atomic_views::render_mermaid_block_view(env, at, block).into_element()
    }
    "math" | "math_block" => {
      crate::block_atomic_views::render_math_block_view(env, at, block).into_element()
    }
    "image" => crate::image_blocks::render_image_block_view(env, at, block).into_element(),
    "table" => crate::table_view::render_table_block_view(env, at, block).into_element(),
    "divider" => crate::block_views::render_divider_block_view(env, at).into_element(),
    _ => return prose(block),
  };
  let reading = env.bridge.reading_mode();
  let allow_pointer_in_reading = kind == "code_block";
  let is_code_kind = kind == "code_block";
  let gap_bridge = env.bridge.clone();
  // `Some(true)` = adjacent code blocks (keeps legacy test id
  // `insert-between-code-blocks`), `Some(false)` = any other adjacent
  // non-prose pair such as code block <-> table (`insert-between-blocks`),
  // `None` = followed by prose or end of document.
  let followed_gap_kind = computed(move || {
    if reading.get() {
      return None;
    }
    gap_bridge.block_kind_rev_signal().get();
    gap_bridge.with_blocks(|blocks| {
      blocks.get(at.index() + 1).and_then(|next| {
        if block_needs_inter_block_gap(next) {
          Some(is_code_kind && effective_block_kind(next) == "code_block")
        } else {
          None
        }
      })
    })
  });
  let insert_bridge_code = env.bridge.clone();
  let insert_bridge_other = env.bridge.clone();
  let focused_code = env.focused_code_block;
  let focused_cell = env.focused_table_cell;
  let table_sel = env.table_selection;
  let make_gap_btn =
    move |test_id: &'static str, label: &'static str, bridge: std::rc::Rc<MicaDocumentBridge>| {
      button()
        .test_id(test_id)
        .accessibility_label(ui(label))
        .w_full()
        .h(px(10.0))
        .cursor(Cursor::Text)
        .on_press(move || {
          bridge.dispatch(EditorCommand::InsertEmptyParagraphAfter {
            block_index: live_index(at),
          });
          focused_code.set(None);
          focused_cell.set(None);
          table_sel.set(None);
          bridge.request_focus();
        })
    };
  view()
    .pointer_events(move || {
      if reading.get() && !allow_pointer_in_reading {
        nsh_core::PointerEvents::None
      } else {
        nsh_core::PointerEvents::Auto
      }
    })
    .relative()
    .w_full()
    .child(body)
    .child(when(
      move || followed_gap_kind.get() == Some(true),
      move || {
        make_gap_btn(
          "insert-between-code-blocks",
          t!("在代码块之间插入段落"),
          insert_bridge_code.clone(),
        )
      },
    ))
    .child(when(
      move || followed_gap_kind.get() == Some(false),
      move || {
        make_gap_btn(
          "insert-between-blocks",
          t!("在相邻块之间插入段落"),
          insert_bridge_other.clone(),
        )
      },
    ))
    .child(crate::peer_cursors::layer(
      env.presence_users,
      block_id,
      env.dark_mode,
      |_, i| (0.0, i as f32 * 16.0, 16.0),
    ))
    .into_element()
}

/// 3-way semantic merge for embedded whiteboard JSON blocks (preserves concurrent
/// independent edits across local and remote snapshots).
pub fn merge_embedded_board_json(base: &str, local: &str, remote: &str) -> String {
  mica_board::merge_board_json(base, local, remote)
}

/// Build a host-theme-aware `BoardSvgTheme` matching Mica's Feishu-inspired
/// light/dark whiteboard palette.
pub fn board_svg_theme(dark_mode: bool) -> mica_board::BoardSvgTheme {
  let mut theme = if dark_mode {
    mica_board::BoardSvgTheme {
      dark: true,
      canvas: "#16191E".into(),
      surface: "#252830".into(),
      text: "#E6E9EF".into(),
      subtle_text: "#9CA3AF".into(),
      border: "#343944".into(),
      accent: "#3370FF".into(),
    }
  } else {
    mica_board::BoardSvgTheme {
      dark: false,
      canvas: "#F7F8FA".into(),
      surface: "#FFFFFF".into(),
      text: "#1F2329".into(),
      subtle_text: "#646A73".into(),
      border: "#8C959F".into(),
      accent: "#3370FF".into(),
    }
  };
  for (role, field) in [
    ("surface", &mut theme.canvas),
    ("sidebar", &mut theme.surface),
    ("text", &mut theme.text),
    ("text_muted", &mut theme.subtle_text),
    ("border", &mut theme.border),
    ("focus", &mut theme.accent),
  ] {
    if let Some(color) = crate::extension_themes::role(dark_mode, role) {
      *field = color;
    }
  }
  theme
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn board_svg_theme_renders_light_and_dark_canvas() {
    let json = mica_board::starter_board_json("mindmap");
    let light_svg =
      mica_board::render_board_json_svg(&json, Some(&board_svg_theme(false))).expect("light svg");
    let dark_svg =
      mica_board::render_board_json_svg(&json, Some(&board_svg_theme(true))).expect("dark svg");
    assert!(light_svg.contains("#F7F8FA"));
    assert!(dark_svg.contains("#16191E"));
  }

  #[test]
  fn merge_embedded_board_json_preserves_concurrent_edits() {
    let base = mica_board::BoardSnapshot::template_whiteboard();
    let mut local = base.clone();
    let mut remote = base.clone();
    local.nodes[0].x = 320.0;
    remote.nodes[0].text = "远端标题".into();
    let merged_json = merge_embedded_board_json(
      &base.to_compact_json(),
      &local.to_compact_json(),
      &remote.to_compact_json(),
    );
    let merged = mica_board::BoardSnapshot::parse_json(&merged_json).expect("merged json");
    let n0 = merged
      .nodes
      .iter()
      .find(|n| n.id == base.nodes[0].id)
      .unwrap();
    assert!((n0.x - 320.0).abs() < 1e-6);
    assert_eq!(n0.text, "远端标题");
  }
}
