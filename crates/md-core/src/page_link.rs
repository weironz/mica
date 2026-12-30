//! Links between the pages of a workspace.
//!
//! Stored links name the page's id (`/page/<id>`, the page's address on its server), so
//! a rename or a move breaks nothing. Markdown that leaves the workspace names the page's
//! file (`./Setup.md`, `../Guide/Setup.md`). [`PageTree`] translates between the two.

use std::collections::HashMap;
use std::hash::Hash;

use serde_json::Value;

const PREFIX: &str = "/page/";
/// How links were stored before. Read, never written.
const OLD_PREFIX: &str = "mica://page/";

/// The stored link to a page.
pub fn page_href(id: impl std::fmt::Display) -> String {
  format!("{PREFIX}{id}")
}

/// The page a stored link names.
pub fn page_id(href: &str) -> Option<&str> {
  let rest = href
    .strip_prefix(PREFIX)
    .or_else(|| href.strip_prefix(OLD_PREFIX))?;
  let id = rest.split(['#', '?', '/']).next()?;
  (!id.is_empty()).then_some(id)
}

/// The page a full page address (`https://host/page/<id>`) names, on any server.
pub fn page_id_in_url(href: &str) -> Option<&str> {
  let rest = href
    .strip_prefix("https://")
    .or_else(|| href.strip_prefix("http://"))?;
  page_id(&rest[rest.find('/')?..])
}

/// `#heading` of a link, empty when it has none.
pub fn fragment(href: &str) -> &str {
  href.find('#').map_or("", |at| &href[at..])
}

/// Whether `href` names a Markdown file by path, relative or from the workspace root.
pub fn is_file_link(href: &str) -> bool {
  let path = file_path(href);
  let md = path.len() > 3
    && path.is_char_boundary(path.len() - 3)
    && path[path.len() - 3..].eq_ignore_ascii_case(".md");
  md && !path.starts_with("//") && !has_scheme(path)
}

/// Whether `href` is not in the form links are stored in.
pub fn needs_binding(href: &str) -> bool {
  href.starts_with(OLD_PREFIX) || is_file_link(href) || page_id_in_url(href).is_some()
}

fn file_path(href: &str) -> &str {
  href.split(['#', '?']).next().unwrap_or(href)
}

/// The links in a block's `data`, table cells included.
pub fn link_hrefs(data: &Value) -> Vec<&str> {
  fn marks(data: &Value) -> impl Iterator<Item = &str> {
    let marks = data.get("marks").and_then(Value::as_array);
    marks
      .into_iter()
      .flatten()
      .filter_map(|mark| mark.get("href")?.as_str())
  }
  let rows = data.get("rows").and_then(Value::as_array);
  let cells = rows
    .into_iter()
    .flatten()
    .filter_map(Value::as_array)
    .flatten();
  marks(data).chain(cells.flat_map(marks)).collect()
}

/// Call `f` with every inline mark in a block's `data`, table cells included.
pub fn for_each_mark_mut(data: &mut Value, f: &mut impl FnMut(&mut Value)) {
  if let Some(marks) = data.get_mut("marks").and_then(Value::as_array_mut) {
    marks.iter_mut().for_each(&mut *f);
  }
  let rows = data.get_mut("rows").and_then(Value::as_array_mut);
  for cell in rows
    .into_iter()
    .flatten()
    .filter_map(Value::as_array_mut)
    .flatten()
  {
    if let Some(marks) = cell.get_mut("marks").and_then(Value::as_array_mut) {
      marks.iter_mut().for_each(&mut *f);
    }
  }
}

/// Replace each link for which `f` returns another one. True when any changed.
pub fn rewrite_hrefs(data: &mut Value, mut f: impl FnMut(&str) -> Option<String>) -> bool {
  let mut changed = false;
  for_each_mark_mut(data, &mut |mark| {
    let Some(href) = mark.get("href").and_then(Value::as_str) else {
      return;
    };
    if let Some(next) = f(href).filter(|next| next != href) {
      mark["href"] = Value::String(next);
      changed = true;
    }
  });
  changed
}

/// One page or folder of a workspace.
#[derive(Debug, Clone)]
pub struct PageNode<Id> {
  /// The view's id.
  pub id: Id,
  /// The folder it is in; none at the top.
  pub parent: Option<Id>,
  /// Its name in the sidebar.
  pub name: String,
  /// Whether it is a folder.
  pub is_folder: bool,
  /// Whether it is in the recycle bin.
  pub is_deleted: bool,
}

/// The pages of one workspace, by path.
#[derive(Debug)]
pub struct PageTree<Id> {
  nodes: HashMap<Id, PageNode<Id>>,
  children: HashMap<Option<Id>, Vec<Id>>,
}

impl<Id: Copy + Eq + Hash + std::fmt::Display + std::str::FromStr> PageTree<Id> {
  /// Index the views of a workspace.
  pub fn new(nodes: impl IntoIterator<Item = PageNode<Id>>) -> Self {
    let nodes: HashMap<Id, PageNode<Id>> = nodes.into_iter().map(|n| (n.id, n)).collect();
    let mut children: HashMap<Option<Id>, Vec<Id>> = HashMap::new();
    for node in nodes.values().filter(|n| !n.is_deleted) {
      children.entry(node.parent).or_default().push(node.id);
    }
    Self { nodes, children }
  }

  /// The only page (or folder) of that name in `folder`.
  fn child(&self, folder: Option<Id>, name: &str, is_folder: bool) -> Option<Id> {
    let mut found = self
      .children
      .get(&folder)?
      .iter()
      .filter(|id| {
        let node = &self.nodes[id];
        node.is_folder == is_folder && node.name == name
      })
      .copied();
    // Two of the same name: not for us to choose.
    found.next().filter(|_| found.next().is_none())
  }

  /// The page that the file link `href` in a page of `folder` names. Follows the path to
  /// the letter; a page that is only called the same elsewhere is not it.
  pub fn page_at(&self, folder: Option<Id>, href: &str) -> Option<Id> {
    if !is_file_link(href) {
      return None;
    }
    let path = file_path(href);
    let mut at = if path.starts_with('/') { None } else { folder };
    let (dirs, file) = path.rsplit_once('/').unwrap_or(("", path));
    for dir in dirs.split('/').filter(|dir| !dir.is_empty() && *dir != ".") {
      at = if dir == ".." {
        self.nodes.get(&at?)?.parent
      } else {
        Some(self.child(at, &percent_decode(dir), true)?)
      };
    }
    self.child(at, &percent_decode(&file[..file.len() - 3]), false)
  }

  /// The form in which a link written in a page of `folder` is stored. None to leave it as
  /// it is: it is not a link to a page here, or that page does not exist yet.
  pub fn stored_form(&self, folder: Option<Id>, href: &str) -> Option<String> {
    let known = |id: &&str| {
      let node = id.parse().ok().and_then(|id| self.nodes.get(&id));
      node.is_some_and(|node| !node.is_folder)
    };
    let id = if href.starts_with(OLD_PREFIX) {
      page_id(href)?.to_string()
    } else if let Some(id) = page_id_in_url(href).filter(known) {
      id.to_string()
    } else {
      self.page_at(folder, href)?.to_string()
    };
    Some(page_href(id) + fragment(href))
  }

  /// The file link from a page of `folder` to `page`. None when no path leads to exactly
  /// that page: it is deleted, or shares its name with a neighbour.
  pub fn file_link(&self, folder: Option<Id>, page: Id) -> Option<String> {
    let node = self.nodes.get(&page).filter(|n| !n.is_folder)?;
    let (from, to) = (self.folders_to(folder)?, self.folders_to(node.parent)?);
    let shared = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut link = "../".repeat(from.len() - shared);
    if link.is_empty() {
      link.push_str("./");
    }
    for id in &to[shared..] {
      link.push_str(&encode_segment(&self.nodes[id].name));
      link.push('/');
    }
    link.push_str(&encode_segment(&node.name));
    link.push_str(".md");
    (self.page_at(folder, &link) == Some(page)).then_some(link)
  }

  /// The folders from the top down to `folder`, itself included.
  fn folders_to(&self, folder: Option<Id>) -> Option<Vec<Id>> {
    let mut path = Vec::new();
    let mut at = folder;
    while let Some(id) = at {
      let node = self.nodes.get(&id).filter(|n| !n.is_deleted)?;
      if path.len() > self.nodes.len() {
        return None;
      }
      path.push(id);
      at = node.parent;
    }
    path.reverse();
    Some(path)
  }
}

/// Escape what would end or split a link in a file or folder name. Letters of every
/// script stay readable.
pub fn encode_segment(name: &str) -> String {
  let mut out = String::with_capacity(name.len());
  for c in name.chars() {
    if c.is_whitespace() || c.is_control() || "%/\\?#()<>[]\"`|&".contains(c) {
      let mut utf8 = [0; 4];
      for byte in c.encode_utf8(&mut utf8).bytes() {
        out.push_str(&format!("%{byte:02X}"));
      }
    } else {
      out.push(c);
    }
  }
  if out.chars().all(|c| c == '.') {
    out = out.replace('.', "%2E");
  }
  out
}

/// Whether `href` starts with a scheme (`https:`, `mailto:`).
pub fn has_scheme(href: &str) -> bool {
  let Some((scheme, _)) = href.split_once(':') else {
    return false;
  };
  scheme.starts_with(|c: char| c.is_ascii_alphabetic())
    && scheme
      .chars()
      .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
}

/// Decode `%XX` escapes back to a UTF-8 string; leave malformed escapes alone.
///
/// Byte-based on purpose: a `%` followed by a multi-byte char must stay
/// literal, and slicing the `str` there would not be on a char boundary.
pub fn percent_decode(s: &str) -> String {
  let b = s.as_bytes();
  let mut out = Vec::with_capacity(b.len());
  let mut i = 0;
  while i < b.len() {
    if b[i] == b'%' && i + 2 < b.len() {
      let hi = (b[i + 1] as char).to_digit(16);
      let lo = (b[i + 2] as char).to_digit(16);
      if let (Some(hi), Some(lo)) = (hi, lo) {
        out.push((hi * 16 + lo) as u8);
        i += 3;
        continue;
      }
    }
    out.push(b[i]);
    i += 1;
  }
  String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::compat::{export_markdown, import_markdown};
  use serde_json::json;

  fn node(id: u32, parent: Option<u32>, name: &str, is_folder: bool) -> PageNode<u32> {
    PageNode {
      id,
      parent,
      name: name.into(),
      is_folder,
      is_deleted: false,
    }
  }

  /// ```text
  /// Guide (1)/ Setup (2), 主流 CMDB (架构) #1 (3), Deep (4)/ Page (5)
  /// Home (6)    Twin (7)    Twin (8)    . (9)
  /// ```
  fn tree() -> PageTree<u32> {
    PageTree::new([
      node(1, None, "Guide", true),
      node(2, Some(1), "Setup", false),
      node(3, Some(1), "主流 CMDB (架构) #1", false),
      node(4, Some(1), "Deep", true),
      node(5, Some(4), "Page", false),
      node(6, None, "Home", false),
      node(7, None, "Twin", false),
      node(8, None, "Twin", false),
      node(9, None, ".", false),
      PageNode {
        is_deleted: true,
        ..node(10, None, "Gone", false)
      },
    ])
  }

  #[test]
  fn a_path_leads_to_the_page_and_back() {
    let tree = tree();
    for (folder, page, link) in [
      (Some(1), 2, "./Setup.md"),
      (None, 2, "./Guide/Setup.md"),
      (Some(4), 2, "../Setup.md"),
      (Some(4), 6, "../../Home.md"),
      (Some(1), 5, "./Deep/Page.md"),
      (Some(1), 3, "./主流%20CMDB%20%28架构%29%20%231.md"),
      (Some(1), 9, "../%2E.md"),
    ] {
      assert_eq!(tree.file_link(folder, page).as_deref(), Some(link));
      assert_eq!(tree.page_at(folder, link), Some(page), "{link}");
      // And through Markdown.
      let md = format!("[x]({link})");
      assert_eq!(export_markdown(&import_markdown(&md, "r")).unwrap(), md);
    }
    assert_eq!(tree.page_at(Some(4), "/Guide/Setup.md"), Some(2));
    assert_eq!(tree.page_at(Some(1), "Setup.md#top"), Some(2));
  }

  #[test]
  fn a_path_is_never_guessed() {
    let tree = tree();
    for href in [
      "./Page.md",
      "./setup.md",
      "./Guide.md",
      "../../Home.md",
      "../Twin.md",
      "../Gone.md",
      "Setup",
      "https://x.test/Setup.md",
      "#Setup",
      ".md",
    ] {
      assert_eq!(tree.page_at(Some(1), href), None, "{href}");
    }
    assert_eq!(tree.file_link(None, 7), None, "two pages share the name");
    assert_eq!(tree.file_link(None, 10), None, "deleted");
    assert_eq!(tree.file_link(None, 1), None, "a folder");
  }

  #[test]
  fn every_way_to_write_a_page_link_is_stored_as_its_address() {
    let tree = tree();
    for (href, stored) in [
      ("./Setup.md", Some("/page/2")),
      ("./Setup.md#install", Some("/page/2#install")),
      ("mica://page/2", Some("/page/2")),
      ("mica://page/99", Some("/page/99")),
      ("https://notes.test/page/2", Some("/page/2")),
      (
        "http://127.0.0.1:8080/page/2#install",
        Some("/page/2#install"),
      ),
      ("https://notes.test/page/99", None),
      ("https://notes.test/", None),
      ("/page/2", None),
      ("./Missing.md", None),
    ] {
      assert_eq!(tree.stored_form(Some(1), href).as_deref(), stored, "{href}");
    }
  }

  #[test]
  fn links_in_table_cells_count() {
    let mut data = json!({
      "marks": [{ "type": "link", "href": "a" }, { "type": "bold" }],
      "rows": [["plain", { "text": "x", "marks": [{ "type": "link", "href": "b" }] }]],
    });
    assert_eq!(link_hrefs(&data), ["a", "b"]);
    assert!(rewrite_hrefs(&mut data, |href| (href == "b").then(|| "c".into())));
    assert_eq!(link_hrefs(&data), ["a", "c"]);
    assert!(!rewrite_hrefs(&mut data, |href| Some(href.into())));
  }
}
