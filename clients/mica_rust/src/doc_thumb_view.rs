//! Lightweight read-only miniature document thumbnail renderer (Phase 3).
//!
//! Renders bounded [`mica_client::DocThumbPreview`] blocks at a legible miniature
//! typographic scale inside both:
//! - Portrait document cards in the folder/workspace overview grid (`ThumbDensity::Card`),
//! - The upright (`0°`) front paper peeking out of skeuomorphic folder cards
//!   (`ThumbDensity::FolderPeek`).
//!
//! Zero editor/CRDT mount cost and strict `overflow_hidden` clipping so even a
//! large folder grid stays lightweight on Desktop and Web.

use crate::i18n::{t, text};
use mica_client::{DocThumbPreview, ThumbBlock};
use nsh_core::{PointerEvents, color::Rgba, geometry::px, prelude::*};

use crate::mica_theme::{CODE_MONO_FONT_FAMILY, MicaPalette, palette};

/// Rendering density for miniature document previews.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThumbDensity {
  /// Full portrait document card in the overview grid.
  Card,
  /// Compact upright Paper 0 peeking out of a skeuomorphic folder card.
  FolderPeek,
}

/// Legible miniature typographic metrics (inspired by Quiet.md `BODY_MIN = 9px`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThumbMetrics {
  pub h1_px: f32,
  pub h2_px: f32,
  pub h3_px: f32,
  pub body_px: f32,
  pub code_px: f32,
  pub table_px: f32,
  pub block_gap: f32,
  pub max_blocks: usize,
}

impl ThumbMetrics {
  pub fn for_density(density: ThumbDensity) -> Self {
    match density {
      ThumbDensity::Card => Self {
        h1_px: 10.8,
        h2_px: 10.2,
        h3_px: 9.6,
        body_px: 9.0,
        code_px: 8.2,
        table_px: 8.0,
        block_gap: 4.5,
        max_blocks: 10,
      },
      ThumbDensity::FolderPeek => Self {
        h1_px: 9.6,
        h2_px: 9.2,
        h3_px: 8.8,
        body_px: 8.2,
        code_px: 7.6,
        table_px: 7.4,
        block_gap: 3.0,
        max_blocks: 6,
      },
    }
  }
}

/// Renders a read-only miniature preview of `preview`'s opening blocks.
pub fn render_doc_thumb_body(
  preview: &DocThumbPreview,
  density: ThumbDensity,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  let m = ThumbMetrics::for_density(density);
  let blocks: Vec<ThumbBlock> = preview.blocks.iter().take(m.max_blocks).cloned().collect();
  let test_id = match density {
    ThumbDensity::Card => "doc-thumb-body",
    ThumbDensity::FolderPeek => "folder-peek-thumb-body",
  };

  view()
    .test_id(test_id)
    .w_full()
    .flex_1()
    .min_h(px(0.0))
    .overflow_hidden()
    .pointer_events(PointerEvents::None)
    .child(dynamic(move || {
      let dark = dark_mode.get();
      let p = palette(dark);
      let mut col = view().w_full().gap(px(m.block_gap));
      for block in &blocks {
        col = col.child(render_thumb_block(block, m, p, dark));
      }
      col
    }))
}

fn render_thumb_block(
  block: &ThumbBlock,
  m: ThumbMetrics,
  p: MicaPalette,
  dark: bool,
) -> AnyElement {
  match block {
    ThumbBlock::Heading { level, text: t } => {
      let sz = match level {
        1 => m.h1_px,
        2 => m.h2_px,
        _ => m.h3_px,
      };
      text(t.clone())
        .text_size(px(sz))
        .font_weight(if *level <= 2 {
          FontWeight::BOLD
        } else {
          FontWeight::SEMIBOLD
        })
        .text_color(p.text_primary)
        .pt(px(2.0))
        .into_element()
    }
    ThumbBlock::Paragraph { text: t } => text(t.clone())
      .text_size(px(m.body_px))
      .text_color(p.text_muted)
      .into_element(),
    ThumbBlock::Bullet { text: t, indent } => {
      let left = (*indent as f32) * 8.0;
      view()
        .w_full()
        .pl(px(left))
        .flex_row()
        .items_start()
        .gap(px(4.0))
        .child(
          text("•")
            .text_size(px(m.body_px))
            .text_color(p.text_faint)
            .flex_shrink_0(),
        )
        .child(
          text(t.clone())
            .flex_1()
            .min_w(px(0.0))
            .text_size(px(m.body_px))
            .text_color(p.text_muted),
        )
        .into_element()
    }
    ThumbBlock::Ordered {
      index,
      text: t,
      indent,
    } => {
      let left = (*indent as f32) * 8.0;
      view()
        .w_full()
        .pl(px(left))
        .flex_row()
        .items_start()
        .gap(px(3.5))
        .child(
          text(format!("{index}."))
            .text_size(px(m.body_px))
            .text_color(p.text_faint)
            .flex_shrink_0(),
        )
        .child(
          text(t.clone())
            .flex_1()
            .min_w(px(0.0))
            .text_size(px(m.body_px))
            .text_color(p.text_muted),
        )
        .into_element()
    }
    ThumbBlock::Todo {
      checked,
      text: t,
      indent,
    } => {
      let left = (*indent as f32) * 8.0;
      let box_el = if *checked {
        view()
          .w(px(9.0))
          .h(px(9.0))
          .mt(px(1.5))
          .flex_shrink_0()
          .rounded(px(2.5))
          .bg(p.accent)
          .items_center()
          .justify_center()
          .child(
            text("✓")
              .text_size(px(7.0))
              .font_weight(FontWeight::BOLD)
              .text_color(p.on_primary),
          )
      } else {
        view()
          .w(px(9.0))
          .h(px(9.0))
          .mt(px(1.5))
          .flex_shrink_0()
          .rounded(px(2.5))
          .border_1()
          .border_color(p.border_strong)
          .bg(p.surface_base)
      };
      view()
        .w_full()
        .pl(px(left))
        .flex_row()
        .items_start()
        .gap(px(4.5))
        .child(box_el)
        .child(
          text(t.clone())
            .flex_1()
            .min_w(px(0.0))
            .text_size(px(m.body_px))
            .text_color(if *checked { p.text_faint } else { p.text_muted }),
        )
        .into_element()
    }
    ThumbBlock::Quote { text: t, alert } => {
      if let Some(kind) = alert {
        let tint = alert_accent_color(kind, p);
        view()
          .w_full()
          .px(px(6.0))
          .py(px(4.5))
          .rounded(px(5.0))
          .border_1()
          .border_color(Rgba { a: 0.25, ..tint })
          .bg(Rgba {
            a: if dark { 0.14 } else { 0.08 },
            ..tint
          })
          .gap(px(2.0))
          .child(
            text(kind.clone())
              .text_size(px((m.body_px - 1.2).max(7.0)))
              .font_weight(FontWeight::SEMIBOLD)
              .text_color(tint),
          )
          .child(
            text(t.clone())
              .text_size(px(m.body_px))
              .text_color(p.text_muted),
          )
          .into_element()
      } else {
        view()
          .w_full()
          .flex_row()
          .items_stretch()
          .gap(px(5.0))
          .child(
            view()
              .w(px(2.0))
              .flex_shrink_0()
              .rounded_full()
              .bg(p.quote_bar),
          )
          .child(
            text(t.clone())
              .flex_1()
              .min_w(px(0.0))
              .text_size(px(m.body_px))
              .text_color(p.text_faint),
          )
          .into_element()
      }
    }
    ThumbBlock::Code { lang, lines } => {
      let mut box_v = view()
        .w_full()
        .px(px(6.0))
        .py(px(4.5))
        .rounded(px(5.0))
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.code_bg)
        .gap(px(1.5))
        .overflow_hidden();
      if !lang.is_empty() {
        box_v = box_v.child(
          text(lang.clone())
            .text_size(px((m.code_px - 0.8).max(6.8)))
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.text_faint)
            .truncate(),
        );
      }
      for line in lines {
        box_v = box_v.child(
          text(if line.is_empty() {
            " ".to_string()
          } else {
            line.clone()
          })
          .text_size(px(m.code_px))
          .font_family(CODE_MONO_FONT_FAMILY)
          .text_color(p.text_muted)
          .truncate(),
        );
      }
      box_v.into_element()
    }
    ThumbBlock::Table { headers, rows } => render_thumb_table(headers, rows, m, p),
    ThumbBlock::Image { caption, .. } => {
      let label = if caption.is_empty() {
        t!("图片").to_string()
      } else {
        caption.clone()
      };
      view()
        .w_full()
        .h(px(30.0))
        .px(px(7.0))
        .rounded(px(5.0))
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.surface_sunken)
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(view().w(px(12.0)).h(px(12.0)).rounded(px(3.0)).bg(Rgba {
          a: 0.22,
          ..p.accent
        }))
        .child(
          text(label)
            .flex_1()
            .text_size(px(m.body_px))
            .text_color(p.text_faint)
            .truncate(),
        )
        .into_element()
    }
    ThumbBlock::Math { expr } => view()
      .w_full()
      .px(px(6.0))
      .py(px(3.5))
      .rounded(px(4.0))
      .bg(p.surface_sunken)
      .child(
        text(expr.clone())
          .text_size(px(m.code_px))
          .font_family(CODE_MONO_FONT_FAMILY)
          .text_color(p.text_primary)
          .truncate(),
      )
      .into_element(),
    ThumbBlock::Mermaid { label } => render_mini_chip("图表", label, p, m.code_px),
    ThumbBlock::Board { title } => render_mini_chip("白板", title, p, m.code_px),
    ThumbBlock::Divider => view()
      .w_full()
      .py(px(2.0))
      .child(view().w_full().h(px(1.0)).bg(p.border_subtle))
      .into_element(),
  }
}

fn render_thumb_table(
  headers: &[String],
  rows: &[Vec<String>],
  m: ThumbMetrics,
  p: MicaPalette,
) -> AnyElement {
  let col_count = headers
    .len()
    .max(rows.iter().map(Vec::len).max().unwrap_or(0))
    .max(1);

  let mut table = view()
    .w_full()
    .rounded(px(4.0))
    .border_1()
    .border_color(p.border_normal)
    .overflow_hidden();

  if !headers.is_empty() {
    let mut h_row = view()
      .w_full()
      .flex_row()
      .bg(p.surface_sunken)
      .border_b_1()
      .border_color(p.border_normal);
    for c in 0..col_count {
      let cell = headers.get(c).cloned().unwrap_or_default();
      let mut cell_v = view().flex_1().min_w(px(0.0)).px(px(4.0)).py(px(2.5));
      if c > 0 {
        cell_v = cell_v.border_l_1().border_color(p.border_subtle);
      }
      h_row = h_row.child(
        cell_v.child(
          text(cell)
            .text_size(px(m.table_px))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.text_primary)
            .truncate(),
        ),
      );
    }
    table = table.child(h_row);
  }

  for (r_idx, row) in rows.iter().enumerate() {
    let mut r_view = view().w_full().flex_row().bg(p.surface_base);
    if r_idx + 1 < rows.len() {
      r_view = r_view.border_b_1().border_color(p.border_subtle);
    }
    for c in 0..col_count {
      let cell = row.get(c).cloned().unwrap_or_default();
      let mut cell_v = view().flex_1().min_w(px(0.0)).px(px(4.0)).py(px(2.0));
      if c > 0 {
        cell_v = cell_v.border_l_1().border_color(p.border_subtle);
      }
      r_view = r_view.child(
        cell_v.child(
          text(cell)
            .text_size(px(m.table_px))
            .text_color(p.text_muted)
            .truncate(),
        ),
      );
    }
    table = table.child(r_view);
  }

  table.into_element()
}

fn render_mini_chip(kind: &'static str, title: &str, p: MicaPalette, size_px: f32) -> AnyElement {
  view()
    .w_full()
    .px(px(6.0))
    .py(px(3.5))
    .rounded(px(5.0))
    .border_1()
    .border_color(p.border_subtle)
    .bg(p.surface_sunken)
    .flex_row()
    .items_center()
    .gap(px(5.0))
    .child(
      text(kind)
        .text_size(px((size_px - 0.5).max(7.0)))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.accent)
        .flex_shrink_0(),
    )
    .child(
      text(title.to_string())
        .flex_1()
        .text_size(px(size_px))
        .text_color(p.text_muted)
        .truncate(),
    )
    .into_element()
}

fn alert_accent_color(alert: &str, p: MicaPalette) -> Rgba {
  match alert {
    "WARNING" | "CAUTION" => p.warning,
    "TIP" => Rgba {
      r: 0.16,
      g: 0.62,
      b: 0.36,
      a: 1.0,
    },
    _ => p.accent,
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn thumb_metrics_enforce_legible_floor_and_compact_folder_peek() {
    let card = ThumbMetrics::for_density(ThumbDensity::Card);
    let peek = ThumbMetrics::for_density(ThumbDensity::FolderPeek);
    assert!(card.body_px >= 9.0);
    assert!(card.h1_px > card.h2_px && card.h2_px > card.body_px);
    assert!(peek.body_px < card.body_px && peek.body_px >= 8.0);
    assert!(peek.max_blocks < card.max_blocks);
  }
}
