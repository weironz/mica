//! Links between pages: following them, storing them by page id, and what links here.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use mica_client::doc_markdown::{self, linked_pages};
use mica_client::tree::PageTreeModel;
use mica_client::web_runtime;
use mica_md::page_link::{
  self, PageNode, PageTree, is_file_link, needs_binding, page_href, page_id, page_id_in_url,
};
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::app_modals::collect_all_views;
use crate::cloud_sync::{CloudSessionHandles, is_cloud_origin, with_auto_refresh};
use crate::i18n::t;
use crate::right_sidebar::BacklinkEntry;

fn page_tree(tree: &PageTreeModel) -> PageTree<Uuid> {
  let (live, trashed) = collect_all_views(tree);
  PageTree::new(live.into_iter().chain(trashed).map(|view| PageNode {
    id: view.id,
    parent: view.parent_view_id,
    name: view.name,
    is_folder: view.object_type == "folder",
    is_deleted: view.is_deleted,
  }))
}

/// `html` with the links to pages leading to their address on `site`.
pub(crate) fn html_outside(html: &str, site: &str) -> String {
  html.replace("href=\"/page/", &format!("href=\"{site}/page/"))
}

/// The view and the folder of the page whose document is `doc`.
fn place_of(tree: &PageTreeModel, doc: Uuid) -> Option<(Uuid, Option<Uuid>)> {
  let rows = tree.all_live_rows();
  let row = rows.iter().find(|r| !r.is_folder && r.object_id == doc)?;
  Some((row.view_id, row.parent_view_id))
}

/// What each page links to, by the fingerprint of its text. Reading a page is slow, and
/// one edit changes only one of them.
type LinksRead = HashMap<Uuid, (u64, Vec<String>)>;

fn fingerprint(value: &impl Hash) -> u64 {
  let mut hasher = DefaultHasher::new();
  value.hash(&mut hasher);
  hasher.finish()
}

/// Whether some link in `markdown` may not be stored by page id yet.
fn may_need_connecting(markdown: &str) -> bool {
  let addressed = |(at, _): (usize, &str)| !markdown[..at].ends_with('(');
  markdown.contains(".md") || markdown.contains(".MD") || {
    let mut found = markdown.match_indices("/page/");
    found.any(addressed)
  }
}

impl CloudSessionHandles {
  /// The links between pages as far as this device has them: `(from, to)` documents.
  fn links_here(&self, read: &mut LinksRead) -> Vec<(Uuid, Uuid)> {
    let origin = self.active_origin.get_untracked();
    let ws = self.active_workspace_id.get_untracked();
    let tree = self.tree.borrow();
    let docs = self.docs_store.borrow();
    let mut links = Vec::new();
    for row in tree.all_live_rows().into_iter().filter(|r| !r.is_folder) {
      let doc = row.object_id;
      let body = docs.get(&doc);
      let now = body.map_or(0, fingerprint);
      if read.get(&doc).is_none_or(|(then, _)| *then != now) {
        // Encrypted cloud pages stay in the vault until they are opened.
        let load = || self.load_doc_markdown_for_workspace(&origin, ws, doc);
        let ids = match body {
          Some(body) => linked_pages(body),
          None => load().map_or(Vec::new(), |body| linked_pages(&body)),
        };
        read.insert(doc, (now, ids));
      }
      let targets = read[&doc].1.iter().filter_map(|id| {
        let target = tree.resolve_page_link(ws, id.parse().ok()?)?;
        Some((doc, target.object_id))
      });
      links.extend(targets.filter(|(from, to)| from != to));
    }
    links
  }

  /// The server whose pages are open; none for local workspaces.
  pub(crate) fn site(&self) -> Option<String> {
    if !is_cloud_origin(&self.active_origin.get_untracked()) {
      return None;
    }
    let server = crate::cloud_sync::canonicalize_cloud_url(&self.server_url.get_untracked());
    Some(server)
      .filter(|s| !s.is_empty())
      .or_else(web_runtime::web_origin)
  }

  /// The address of a page. Local workspaces are on no server: there it only works
  /// inside Mica.
  pub(crate) fn page_address(&self, view: Uuid) -> String {
    self.site().unwrap_or_default() + &page_href(view)
  }

  /// The Markdown of the page `doc` for use outside Mica: links to pages lead to their
  /// address, or to their file where they have none.
  pub(crate) fn markdown_outside(&self, doc: Option<Uuid>, markdown: &str) -> String {
    if !markdown.contains("/page/") {
      return markdown.to_string();
    }
    let site = self.site();
    let tree = self.tree.borrow();
    let folder = doc
      .and_then(|doc| place_of(&tree, doc))
      .and_then(|(_, folder)| folder);
    let pages = page_tree(&tree);
    doc_markdown::rewrite_links(markdown, |href| {
      let id = page_id(href)?;
      let link = match &site {
        Some(site) => format!("{site}{}", page_href(id)),
        None => pages.file_link(folder, id.parse().ok()?)?,
      };
      Some(link + page_link::fragment(href))
    })
  }

  /// Whether this device stores links by page id. The server does it wherever it can
  /// read the pages.
  fn connects_links(&self) -> bool {
    let origin = self.active_origin.get_untracked();
    let ws = self.active_workspace_id.get_untracked();
    if !is_cloud_origin(&origin) {
      return true;
    }
    let may_write = |all: &Vec<crate::WorkspaceEntry>| {
      let mut all = all.iter();
      all.any(|w| w.id == ws && w.origin == origin && w.can_write_documents)
    };
    self.is_workspace_e2ee(ws)
      && self.bridge.is_crdt_synced()
      && may_write(&self.workspaces.get_untracked())
  }

  /// Store the links of the open page by page id.
  fn connect_open_page(&self, pages: &PageTree<Uuid>) {
    let place = self.active_doc.get_untracked().and_then(|doc| {
      let tree = self.tree.borrow();
      place_of(&tree, doc)
    });
    if let Some((_, folder)) = place {
      let stored = |href: &str| pages.stored_form(folder, href);
      self.bridge.rewrite_links(&stored);
    }
  }

  /// Store the links of the other local pages by page id.
  fn connect_closed_pages(&self, pages: &PageTree<Uuid>) {
    let origin = self.active_origin.get_untracked();
    if is_cloud_origin(&origin) {
      return;
    }
    let ws = self.active_workspace_id.get_untracked();
    let open = self.active_doc.get_untracked();
    let rows = self.tree.borrow().all_live_rows();
    for row in rows.iter().filter(|r| !r.is_folder) {
      let doc = row.object_id;
      let waiting = |body: &String| may_need_connecting(body);
      if Some(doc) == open || !self.docs_store.borrow().get(&doc).is_some_and(waiting) {
        continue;
      }
      let stored = |href: &str| pages.stored_form(row.parent_view_id, href);
      let changed = if self.is_workspace_e2ee(ws) {
        let keys = &self.e2ee_state.key_manager;
        mica_client::E2eeVaultBridge::rewrite_links(&self.vault, &origin, ws, doc, keys, stored)
          .map_err(|e| e.to_string())
      } else {
        self.vault.rewrite_links(&origin, doc, stored)
      };
      if changed == Ok(true)
        && let Some(body) = self.load_doc_markdown_for_workspace(&origin, ws, doc)
      {
        self.docs_store.borrow_mut().insert(doc, body);
      }
    }
  }

  /// Keep links stored by page id as pages are written, created, renamed and moved.
  pub(crate) fn keep_links_connected(&self, tree_rev: Signal<u64>, docs_saved_gen: Signal<u64>) {
    let cs = self.clone();
    let seen = Cell::new(0);
    effect(move || {
      let _ = (tree_rev.get(), docs_saved_gen.get(), cs.active_doc.get());
      if !cs.connects_links() {
        return;
      }
      let (live, _) = collect_all_views(&cs.tree.borrow());
      let places = live.iter();
      let places = places.map(|v| (v.id, v.parent_view_id, &v.name));
      let now = fingerprint(&(
        cs.active_workspace_id.get_untracked(),
        cs.docs_store.borrow().len(),
        places.collect::<Vec<_>>(),
      ));
      let moved = seen.replace(now) != now;
      let waiting = cs.bridge.with_blocks(|blocks| {
        let mut hrefs = blocks.iter().flat_map(|b| page_link::link_hrefs(&b.data));
        hrefs.any(needs_binding)
      });
      if !moved && !waiting {
        return;
      }
      let pages = page_tree(&cs.tree.borrow());
      if waiting {
        cs.connect_open_page(&pages);
      }
      if moved {
        cs.connect_closed_pages(&pages);
      }
    });
  }

  /// Follow a link in the open page. False when it does not lead to a page of Mica.
  pub(crate) fn follow_link(&self, href: &str) -> bool {
    let ws = self.active_workspace_id.get_untracked();
    let here = |id: Uuid| {
      let tree = self.tree.borrow();
      tree.resolve_page_link(ws, id).map(|v| v.id)
    };
    if is_file_link(href) {
      let tree = self.tree.borrow();
      let folder = self
        .active_doc
        .get_untracked()
        .and_then(|doc| place_of(&tree, doc)?.1);
      let found = page_tree(&tree).page_at(folder, href);
      drop(tree);
      match found {
        Some(view) => self.open_page(view),
        None => self.toast.show(t!("当前工作区中找不到链接的页面")),
      }
      return true;
    }
    if let Some(id) = page_id(href) {
      match id.parse() {
        Ok(id) => self.open_page(id),
        Err(_) => self.toast.show(t!("当前工作区中找不到链接的页面")),
      }
      return true;
    }
    let Some(id) = page_id_in_url(href).and_then(|id| id.parse().ok()) else {
      return false;
    };
    let ours = self
      .site()
      .is_some_and(|site| href.starts_with(&format!("{site}/")));
    if !ours && here(id).is_none() {
      return false;
    }
    self.open_page(id);
    true
  }

  /// Open the page with this id, in whichever workspace of this account it is.
  pub(crate) fn open_page(&self, id: Uuid) {
    let origin = self.active_origin.get_untracked();
    let ws = self.active_workspace_id.get_untracked();
    let here = self
      .tree
      .borrow()
      .resolve_page_link(ws, id)
      .map(|v| (v.object_id, v.name.clone()));
    if let Some((doc, title)) = here {
      (self.open_doc_internal)(doc, title, true, false);
      return;
    }
    if !is_cloud_origin(&origin) || !self.is_cloud_signed_in.get_untracked() {
      self.toast.show(t!("当前工作区中找不到链接的页面"));
      return;
    }
    let mut conn = self.cloud_connector.borrow().clone();
    let epoch = self.active_auth_epoch.get_untracked();
    let cs = self.clone();
    self.spawn_on_app(async move {
      let found = with_auto_refresh(&mut conn, move |c| async move { c.locate_page(id).await });
      let found = found.await;
      // The user went elsewhere meanwhile.
      if cs.active_auth_epoch.get_untracked() != epoch
        || cs.active_origin.get_untracked() != origin
        || cs.active_workspace_id.get_untracked() != ws
      {
        return;
      }
      let entry = found.ok().and_then(|(at, _)| {
        let mut all = cs.workspaces.get_untracked().into_iter();
        let entry = all.find(|w| w.id == at.workspace_id && w.origin == origin)?;
        Some((entry, at.document_id))
      });
      match entry {
        Some((entry, doc)) => cs.switch_workspace_and_open_doc(entry, doc),
        None => cs.toast.show(t!("找不到链接的页面，或没有权限打开")),
      }
    });
  }

  /// Whether the server answers what links where in the open workspace.
  fn server_knows_links(&self) -> bool {
    let ws = self.active_workspace_id.get_untracked();
    is_cloud_origin(&self.active_origin.get_untracked())
      && self.is_cloud_signed_in.get_untracked()
      && !ws.is_nil()
      && !self.is_workspace_e2ee(ws)
  }

  /// Keep `shown` at the pages that link to the open one.
  pub(crate) fn keep_backlinks(
    &self,
    shown: Signal<Vec<BacklinkEntry>>,
    tree_rev: Signal<u64>,
    docs_saved_gen: Signal<u64>,
  ) {
    let cs = self.clone();
    let asked = signal((None, 0u64));
    let read = RefCell::new(LinksRead::new());
    effect(move || {
      let _ = (tree_rev.get(), cs.is_cloud_signed_in.get());
      let doc = cs.active_doc.get();
      let ws = cs.active_workspace_id.get_untracked();
      let set = move |cs: &CloudSessionHandles, from: HashSet<Uuid>| {
        let rows = cs.tree.borrow().all_live_rows();
        let found: Vec<BacklinkEntry> = rows
          .into_iter()
          .filter(|row| !row.is_folder && from.contains(&row.object_id))
          .map(|row| BacklinkEntry {
            doc_id: row.object_id,
            title: row.name,
          })
          .collect();
        if shown.get_untracked() != found {
          shown.set(found);
        }
      };
      if !cs.server_knows_links() {
        let _ = docs_saved_gen.get();
        let links = cs.links_here(&mut read.borrow_mut());
        let to_here = links.into_iter().filter(|(_, to)| Some(*to) == doc);
        set(&cs, to_here.map(|(from, _)| from).collect());
        return;
      }
      let (before, seq) = asked.get_untracked();
      let seq = seq + 1;
      asked.set((doc, seq));
      if before != doc {
        set(&cs, HashSet::new());
      }
      let view = doc.and_then(|doc| place_of(&cs.tree.borrow(), doc));
      let Some((view, _)) = view else {
        return;
      };
      let mut conn = cs.cloud_connector.borrow().clone();
      let cs = cs.clone();
      cs.clone().spawn_on_app(async move {
        // Opening a page changes the tree more than once.
        timer(std::time::Duration::from_millis(200)).await;
        if asked.get_untracked().1 != seq {
          return;
        }
        let read =
          move |c: crate::net::CloudConnector| async move { c.fetch_backlinks(ws, view).await };
        let found = with_auto_refresh(&mut conn, read).await;
        if let Ok((from, _)) = found
          && asked.get_untracked().1 == seq
        {
          set(&cs, from.into_iter().collect());
        }
      });
    });
  }

  /// Hand the links between the pages of the open workspace to `show`.
  pub(crate) fn with_links(&self, show: impl Fn(Vec<(Uuid, Uuid)>) + 'static) {
    if !self.server_knows_links() {
      show(self.links_here(&mut LinksRead::new()));
      return;
    }
    show(Vec::new());
    let ws = self.active_workspace_id.get_untracked();
    let mut conn = self.cloud_connector.borrow().clone();
    let cs = self.clone();
    self.spawn_on_app(async move {
      let read = move |c: crate::net::CloudConnector| async move { c.fetch_graph(ws).await };
      let found = with_auto_refresh(&mut conn, read).await;
      if cs.active_workspace_id.get_untracked() != ws {
        return;
      }
      if let Ok((graph, _)) = found {
        let links = {
          let tree = cs.tree.borrow();
          let doc = |id: &str| Some(tree.get(id.parse().ok()?)?.object_id);
          let edges = graph.edges.iter();
          edges
            .filter_map(|e| Some((doc(&e.source)?, doc(&e.target)?)))
            .collect()
        };
        show(links);
      }
    });
  }

  /// On the web, open the page the address names, and keep the address at the open page.
  pub(crate) fn follow_address(&self) {
    if !web_runtime::is_web() {
      return;
    }
    let wanted = signal(
      web_runtime::location_path()
        .as_deref()
        .and_then(page_id)
        .and_then(|id| id.parse::<Uuid>().ok()),
    );
    let cs = self.clone();
    effect(move || {
      let ready = cs.is_cloud_signed_in.get() && !cs.active_workspace_id.get().is_nil();
      let open = cs.page_link_view_id.get();
      if !ready {
        return;
      }
      if let Some(id) = wanted.get_untracked() {
        wanted.set(None);
        let cs = cs.clone();
        // Not inside this effect: opening reads what it must not depend on.
        cs.clone().spawn_on_app(async move { cs.open_page(id) });
      } else {
        web_runtime::set_location_path(&open.map_or("/".to_string(), page_href));
      }
    });
  }
}
