//! The list of pages that typing `[[` opens. The chosen page becomes an ordinary link.

use std::rc::Rc;

use mica_client::tree::PageTreeModel;
use mica_editor::rules::detect_page_link_trigger;
use mica_md::page_link::page_href;
use nsh_base::button;
use nsh_core::{geometry::px, prelude::*};
use uuid::Uuid;

use crate::editor_bridge::MicaDocumentBridge;
use crate::editor_keys::EditorKeyAction;
use crate::i18n::tf;
use crate::mica_theme::palette;

const WIDTH: f32 = 320.0;
const MAX_HEIGHT: f32 = 288.0;
const MAX_CHOICES: usize = 30;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PageChoice {
  view: Uuid,
  title: String,
  /// The folders it is in, outermost first.
  folders: String,
}

type FindPages = dyn Fn(&str) -> Vec<PageChoice>;

/// Finds the pages to offer for what was typed after `[[`.
#[derive(Clone)]
pub(crate) struct PageChoices(pub(crate) Rc<FindPages>);

impl PartialEq for PageChoices {
  fn eq(&self, other: &Self) -> bool {
    Rc::ptr_eq(&self.0, &other.0)
  }
}

/// The pages of `tree` whose title contains `query`: titles that start with it first, then
/// in the order of the sidebar.
pub(crate) fn find_pages(tree: &PageTreeModel, query: &str) -> Vec<PageChoice> {
  let query = query.trim().to_lowercase();
  let mut found: Vec<(bool, PageChoice)> = Vec::new();
  for row in tree.all_live_rows().into_iter().filter(|r| !r.is_folder) {
    let title = row.name.to_lowercase();
    if !title.contains(&query) || row.name.trim().is_empty() {
      continue;
    }
    let mut folders = Vec::new();
    let mut at = row.parent_view_id.and_then(|id| tree.get(id));
    while let Some(folder) = at.filter(|_| folders.len() < 32) {
      folders.push(folder.name.clone());
      at = folder.parent_view_id.and_then(|id| tree.get(id));
    }
    folders.reverse();
    let choice = PageChoice {
      view: row.view_id,
      title: row.name,
      folders: folders.join(" / "),
    };
    found.push((!title.starts_with(&query), choice));
  }
  found.sort_by_key(|(later, _)| *later);
  found.truncate(MAX_CHOICES);
  found.into_iter().map(|(_, choice)| choice).collect()
}

fn query_at_caret(bridge: &MicaDocumentBridge) -> Option<String> {
  let at = bridge.selection().filter(|s| s.is_collapsed())?.focus_pos();
  let block = bridge.block_at(at.node).filter(|b| b.kind != "table")?;
  detect_page_link_trigger(&block, at.offset).map(|(_, _, query)| query)
}

#[derive(Clone, Copy)]
pub(crate) struct PageLinkMenu {
  source: Signal<PageChoices>,
  /// Empty while the menu is closed.
  found: Signal<Vec<PageChoice>>,
  index: Signal<usize>,
}

impl PageLinkMenu {
  /// Closed; offers the pages of the [`PageChoices`] in context.
  pub(crate) fn new() -> Self {
    Self {
      source: signal(use_context().unwrap_or_else(|| PageChoices(Rc::new(|_| Vec::new())))),
      found: signal(Vec::new()),
      index: signal(0),
    }
  }

  pub(crate) fn is_open(self) -> bool {
    !self.found.get().is_empty()
  }

  pub(crate) fn close(self) {
    if !self.found.get_untracked().is_empty() {
      self.found.set(Vec::new());
    }
  }

  /// Open, update or close the menu after the text before the caret changed.
  pub(crate) fn sync(self, bridge: &MicaDocumentBridge) {
    let found =
      query_at_caret(bridge).map_or(Vec::new(), |query| (self.source.get_untracked().0)(&query));
    if self.found.get_untracked() != found {
      self.index.set(0);
      self.found.set(found);
    }
  }

  /// Close the menu once the caret has left the text that opened it.
  pub(crate) fn follow_caret(self, bridge: &MicaDocumentBridge) {
    if !self.found.get_untracked().is_empty() && query_at_caret(bridge).is_none() {
      self.close();
    }
  }

  /// Whether the open menu took the key.
  pub(crate) fn take_key(self, bridge: &MicaDocumentBridge, action: EditorKeyAction) -> bool {
    let found = self.found.get_untracked();
    let count = found.len();
    if count == 0 {
      return false;
    }
    let at = self.index.get_untracked().min(count - 1);
    match action {
      EditorKeyAction::ArrowDown { shift: false } => self.index.set((at + 1) % count),
      EditorKeyAction::ArrowUp { shift: false } => self.index.set((at + count - 1) % count),
      EditorKeyAction::Enter => self.choose(bridge, &found[at]),
      EditorKeyAction::Escape => self.close(),
      _ => return false,
    }
    true
  }

  fn choose(self, bridge: &MicaDocumentBridge, page: &PageChoice) {
    self.close();
    bridge.insert_page_link(&page_href(page.view), &page.title);
  }

  /// The menu, below the caret at `caret` in an editor of the size `area`.
  pub(crate) fn view(
    self,
    bridge: Rc<MicaDocumentBridge>,
    caret: Signal<(f32, f32)>,
    area: Signal<(f32, f32)>,
    dark_mode: Signal<bool>,
  ) -> impl IntoElement {
    let left = move || {
      let room = area.get().0 - WIDTH - 12.0;
      px(caret.get().0.min(room).max(12.0))
    };
    let top = move || px((caret.get().1 + 28.0).max(16.0));
    view()
      .test_id("page-link-menu")
      .focusable(false)
      .absolute()
      .left(left)
      .top(top)
      .w(px(WIDTH))
      .max_h(px(MAX_HEIGHT))
      .py(px(6.0))
      .rounded(px(8.0))
      .border_1()
      .border_color(move || palette(dark_mode.get()).border_normal)
      .bg(move || palette(dark_mode.get()).surface_overlay)
      .z_index(36)
      .child(
        scroll()
          .w_full()
          .max_h(px(MAX_HEIGHT - 12.0))
          .child(dynamic(move || {
            let p = palette(dark_mode.get());
            let mut list = view().w_full();
            for (i, page) in self.found.get().into_iter().enumerate() {
              let name = text(page.title.clone())
                .text_size(px(13.5))
                .text_color(p.text_primary)
                .truncate();
              let mut row = button()
                .test_id(&format!("page-link-choice-{i}"))
                .accessibility_label(tf!("链接到 {}", "Link to {}", page.title))
                .w_full()
                .px(px(12.0))
                .py(px(6.0))
                .flex_col()
                .bg(if i == self.index.get() {
                  p.surface_hover
                } else {
                  p.surface_overlay
                })
                .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                .child(name);
              if !page.folders.is_empty() {
                let folders = text(page.folders.clone());
                row = row.child(
                  folders
                    .text_size(px(11.5))
                    .text_color(p.text_faint)
                    .truncate(),
                );
              }
              let bridge = bridge.clone();
              list = list.child(row.on_press(move || self.choose(&bridge, &page)));
            }
            list
          })),
      )
  }
}
