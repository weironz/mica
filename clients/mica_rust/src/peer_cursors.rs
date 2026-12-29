//! Non-interactive room presence, projected onto a mounted editor block.

use crate::i18n::text;
use crate::mica_theme::palette;
use nsh_core::{geometry::px, prelude::*};

pub(crate) fn layer(
  users: Signal<Vec<mica_sync::PresenceUser>>,
  block_id: String,
  dark: Signal<bool>,
  rect: impl Fn(u32, usize) -> (f32, f32, f32) + 'static,
) -> AnyElement {
  // A move only repaints the previous and new blocks. The room engine has
  // already filtered the local connection (including same-account peers).
  let cursors = computed(move || {
    users.with(|users| {
      users
        .iter()
        .filter_map(|u| {
          if u.cursor_block_id.as_deref() != Some(block_id.as_str()) {
            return None;
          }
          let offset = u32::try_from(u.cursor_offset?).ok()?;
          Some((u.connection_id.clone(), u.name.clone(), offset))
        })
        .collect::<Vec<_>>()
    })
  });
  dynamic(move || {
    let mut overlay = view()
      .absolute()
      .inset_0()
      .pointer_events(PointerEvents::None);
    for (i, (connection, name, offset)) in cursors.get().into_iter().enumerate() {
      let (x, y, height) = rect(offset, i);
      let p = palette(dark.get());
      let colors = [
        p.alert_tip,
        p.alert_important,
        p.alert_warning,
        p.alert_note,
      ];
      let swatch = connection.bytes().fold(0usize, |h, b| {
        h.wrapping_mul(31).wrapping_add(usize::from(b))
      });
      let ink = colors[swatch % colors.len()];
      overlay = overlay
        .child(
          view()
            .test_id(&format!("peer-caret-{connection}"))
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(2.0))
            .h(px(height))
            .bg(ink),
        )
        .child(
          text(name)
            .absolute()
            .left(px(x + 2.0))
            .top(px(y))
            .text_size(px(10.0))
            .text_color(ink)
            .bg(p.surface_raised),
        );
    }
    overlay
  })
  .into_element()
}
