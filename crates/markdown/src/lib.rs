//! Mica's own Markdown logic on top of the `mica-md` engine (crates/md-core):
//! page titles, the standalone HTML document, MCP text editing and the LaTeX
//! guard. Parsing, serialization, fragment HTML and the block model come from
//! `mica-md` directly — this crate deliberately re-exports none of it, so there
//! is one path to the engine, not two.

use serde_json::Value;

use mica_md::DocumentSnapshotPayload;

mod latex_guard;
mod text_edit;

pub use latex_guard::{JSON_ESCAPE_COLLISIONS, mangled_latex_collision, mangled_latex_message};
pub use text_edit::{
  block_text_matches, block_text_preview, markdown_find_text, replace_block_text,
};

/// A document operation error.
#[derive(Debug, thiserror::Error)]
pub enum DocumentOperationError {
  /// The document's schema version is not supported.
  #[error("unsupported document schema version: {0}")]
  UnsupportedSchemaVersion(i32),

  /// A block referenced by id is not in the document.
  #[error("block not found: {0}")]
  BlockNotFound(String),

  /// A block id already exists in the document.
  #[error("block already exists: {0}")]
  BlockAlreadyExists(String),

  /// The root block cannot be deleted or moved.
  #[error("root block cannot be deleted or moved")]
  CannotMoveRoot,

  /// A parent would become a descendant of the moved block.
  #[error("parent block cannot be a descendant of the moved block")]
  ParentIsDescendant,

  /// A block type is required.
  #[error("block type is required")]
  EmptyBlockType,

  /// A block id is required.
  #[error("block id is required")]
  EmptyBlockId,

  /// A newly inserted block must be a leaf.
  #[error(
    "a newly inserted block must be a leaf (empty children); attach children with their own inserts"
  )]
  InsertBlockWithChildren,
}

impl From<mica_md::MdError> for DocumentOperationError {
  fn from(error: mica_md::MdError) -> Self {
    match error {
      mica_md::MdError::UnsupportedSchemaVersion(v) => Self::UnsupportedSchemaVersion(v),
      mica_md::MdError::BlockNotFound(id) => Self::BlockNotFound(id),
      // The facade never parses wire input; keep the historical mapping so the
      // error space stays total.
      mica_md::MdError::InvalidInput(_) => Self::UnsupportedSchemaVersion(0),
    }
  }
}

/// A document operation result.
pub type DocumentOperationResult<T> = Result<T, DocumentOperationError>;

/// The HTML body fragment of a static page (the HTML export, the share page):
/// code blocks coloured by the editor's tokenizer, styled by [`static_page_css`].
pub fn export_html(snapshot: &DocumentSnapshotPayload) -> DocumentOperationResult<String> {
  mica_md::compat::export_html_highlighted(snapshot).map_err(DocumentOperationError::from)
}

/// Self-contained inline-CSS HTML tailored for pasting into WeChat Official
/// Account, Zhihu, and blog editors (preserves headings, callouts, tables,
/// highlighted code, RaTeX math, and Mermaid SVGs without `<style>` tags).
pub fn export_publish_html(
  snapshot: &DocumentSnapshotPayload,
  title: Option<&str>,
) -> DocumentOperationResult<String> {
  mica_md::render_publish_html_with_title(snapshot, title).map_err(DocumentOperationError::from)
}

/// The document's own title, if it carries one.
pub fn document_title(snapshot: &DocumentSnapshotPayload) -> Option<&str> {
  let root = block_index(snapshot, &snapshot.root_block_id).map(|i| &snapshot.blocks[i])?;
  root
    .data
    .get("title")
    .and_then(Value::as_str)
    .map(str::trim)
    .filter(|title| !title.is_empty())
}

/// Put the page's title on the root block of a payload about to become a
/// document. Returns whether the title was written.
pub fn set_document_title(snapshot: &mut DocumentSnapshotPayload, title: &str) -> bool {
  let title = title.trim();
  if title.is_empty() {
    return false;
  }
  let Some(index) = block_index(snapshot, &snapshot.root_block_id) else {
    return false;
  };
  let data = &mut snapshot.blocks[index].data;
  if !data.is_object() {
    *data = Value::Object(serde_json::Map::new());
  }
  data
    .as_object_mut()
    .expect("just made an object")
    .insert("title".to_string(), Value::String(title.to_string()));
  true
}

/// Put `# {title}` into an exported page's TEXT, after any front matter.
///
/// Not when the body already OPENS with a heading of that exact text, at any
/// level: the author wrote the title themselves (`## 页名` was common before
/// the title moved into the document), and a second one above it is pure
/// duplication. Nothing is removed — the title is simply not added — so the
/// author's heading survives export and re-import unchanged.
pub fn with_page_title(markdown: &str, title: &str) -> String {
  let title = title.trim();
  if title.is_empty() {
    return markdown.to_string();
  }
  let heading = format!("# {title}");
  let (front, body) = mica_md::compat::split_front_matter(markdown);
  if leading_heading(body).and_then(heading_text) == Some(title) {
    return markdown.to_string();
  }
  let body = body.trim_start_matches('\n');
  let prefix = match front {
    None => String::new(),
    Some(inner) if inner.is_empty() => "---\n---\n".to_string(),
    Some(inner) => format!("---\n{inner}\n---\n"),
  };
  if body.is_empty() {
    return format!("{prefix}{heading}\n");
  }
  format!("{prefix}{heading}\n\n{body}")
}

/// The inverse of [`with_page_title`]: remove the `# {title}` line it wrote.
pub fn strip_page_title(markdown: &str, title: &str) -> String {
  let title = title.trim();
  if title.is_empty() {
    return markdown.to_string();
  }
  let (_, body) = mica_md::compat::split_front_matter(markdown);
  let front = &markdown[..markdown.len() - body.len()];
  let mut offset = 0;
  for line in body.split_inclusive('\n') {
    offset += line.len();
    if line.trim().is_empty() {
      continue;
    }
    if !is_page_title_line(line, title) {
      break;
    }
    let rest = body[offset..].trim_start_matches(['\n', '\r']);
    return format!("{front}{rest}");
  }
  markdown.to_string()
}

/// Whether `line` is the heading [`with_page_title`] writes for `title`.
fn is_page_title_line(line: &str, title: &str) -> bool {
  line.trim().strip_prefix("# ").map(str::trim) == Some(title)
}

/// The text of an ATX heading line (`#`–`######`, then a space or nothing),
/// trimmed; `None` for anything else (`#tag`, `####### x`).
fn heading_text(line: &str) -> Option<&str> {
  let line = line.trim();
  let level = line.bytes().take_while(|&b| b == b'#').count();
  if !(1..=6).contains(&level) {
    return None;
  }
  let rest = &line[level..];
  if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
    return None;
  }
  Some(rest.trim())
}

/// The first non-blank line, if it is an ATX heading; otherwise `None`.
fn leading_heading(markdown: &str) -> Option<&str> {
  markdown
    .lines()
    .find(|line| !line.trim().is_empty())
    .filter(|line| line.trim_start().starts_with('#'))
}

/// Position of a block id in the flat block table.
fn block_index(snapshot: &DocumentSnapshotPayload, block_id: &str) -> Option<usize> {
  snapshot
    .blocks
    .iter()
    .position(|block| block.id == block_id)
}

/// The one Content Security Policy for every static page Mica renders.
pub const SAFE_HTML_CSP: &str = "default-src 'none'; img-src 'self' data: https: http:; style-src 'self' 'unsafe-inline'; font-src 'self' data:; form-action 'none'; base-uri 'none'";

/// Wrap the [`export_html`] fragment in a standalone, self-contained HTML5
/// document.
pub fn export_html_document(
  snapshot: &DocumentSnapshotPayload,
  title: &str,
  content_width_px: u32,
) -> DocumentOperationResult<String> {
  let body = export_html(snapshot)?;
  let safe_title = escape_html(title.trim());
  let width = content_width_px.clamp(640, 2400);
  let css = static_page_css(width);
  Ok(format!(
    "<!doctype html>\n<html lang=\"zh\">\n<head>\n<meta charset=\"utf-8\">\n\
     <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
     <meta http-equiv=\"Content-Security-Policy\" content=\"{SAFE_HTML_CSP}\">\n\
     <title>{safe_title}</title>\n<style>\n{css}</style>\n</head>\n<body>\n\
     <h1>{safe_title}</h1>\n{body}\n</body>\n</html>\n"
  ))
}

/// The stylesheet of every static page built from [`export_html`]: the HTML
/// export and the public share page (`/s/{token}`). One copy on purpose — the
/// share page used to carry its own, which never learned the callout, diagram
/// and formula rules added here, so a shared page showed `> [!NOTE]` as a bare
/// quote (#178). `width_px` is the content column.
pub fn static_page_css(width_px: u32) -> String {
  let width = width_px;
  format!(
    "body{{max-width:{width}px;margin:2.5rem auto;padding:0 1.5rem;\
     font-family:-apple-system,BlinkMacSystemFont,'Segoe UI','Microsoft YaHei',\
     'PingFang SC',sans-serif;line-height:1.7;color:#1f2328;\
     -webkit-print-color-adjust:exact;print-color-adjust:exact;}}\n\
     img{{max-width:100%;height:auto;border-radius:6px;}}\n\
     pre{{background:#f6f8fa;padding:1rem;border-radius:6px;overflow:auto;}}\n\
     code{{background:#f6f8fa;padding:.15em .35em;border-radius:4px;\
     font-family:'Cascadia Code','Consolas','Courier New',monospace;}}\n\
     pre code{{background:none;padding:0;}}\n\
     mark{{background:#fef08a;color:inherit;padding:.05em .2em;border-radius:3px;}}\n\
     blockquote{{margin:0;padding-left:1rem;border-left:3px solid #d0d7de;color:#57606a;}}\n\
     blockquote.markdown-alert{{padding:.4rem 1rem;color:inherit;border-left-width:4px;}}\n\
     .markdown-alert-title{{display:flex;align-items:center;font-weight:600;\
     margin:0 0 .25rem;text-transform:none;}}\n\
     .markdown-alert-note{{border-left-color:#0969da;}}\n\
     .markdown-alert-note .markdown-alert-title{{color:#0969da;}}\n\
     .markdown-alert-tip{{border-left-color:#1a7f37;}}\n\
     .markdown-alert-tip .markdown-alert-title{{color:#1a7f37;}}\n\
     .markdown-alert-important{{border-left-color:#8250df;}}\n\
     .markdown-alert-important .markdown-alert-title{{color:#8250df;}}\n\
     .markdown-alert-warning{{border-left-color:#9a6700;}}\n\
     .markdown-alert-warning .markdown-alert-title{{color:#9a6700;}}\n\
     .markdown-alert-caution{{border-left-color:#cf222e;}}\n\
     .markdown-alert-caution .markdown-alert-title{{color:#cf222e;}}\n\
     table{{width:100%;border-collapse:collapse;}}\n\
     td,th{{border:1px solid #d0d7de;padding:.4em .6em;}}\n\
     th{{background:#f4f4f1;font-weight:600;}}\n\
     tbody tr:nth-child(even){{background:#fafaf8;}}\n\
     hr{{border:none;border-top:1px solid #d0d7de;margin:2rem 0;}}\n\
     h1{{margin-bottom:1.5rem;}}\n\
     .todo input{{margin-right:.4em;}}\n\
     .mermaid{{text-align:center;margin:1rem 0;}}\n\
     .mermaid svg{{max-width:100%;height:auto;}}\n\
     .mica-board{{text-align:center;margin:1rem 0;}}\n\
     .mica-board svg{{max-width:100%;height:auto;border-radius:8px;}}\n\
     div.math{{margin:1rem 0;text-align:center;}}\n\
     .math-block{{max-width:100%;}}\n\
     .hl-keyword{{color:#7c3aed;}}\n\
     .hl-string{{color:#0a7d34;}}\n\
     .hl-comment{{color:#6b7280;}}\n\
     .hl-number{{color:#b45309;}}\n\
     .hl-function{{color:#2563eb;}}\n\
     .hl-key{{color:#0f766e;}}\n"
  )
}

fn escape_html(text: &str) -> String {
  let mut out = String::with_capacity(text.len());
  for ch in text.chars() {
    match ch {
      '&' => out.push_str("&amp;"),
      '<' => out.push_str("&lt;"),
      '>' => out.push_str("&gt;"),
      '"' => out.push_str("&quot;"),
      other => out.push(other),
    }
  }
  out
}

#[cfg(test)]
mod page_title_tests {
  use super::{
    DocumentSnapshotPayload, document_title, set_document_title, strip_page_title, with_page_title,
  };

  fn doc(root_data: serde_json::Value) -> DocumentSnapshotPayload {
    serde_json::from_value(serde_json::json!({
      "schema_version": 1,
      "root_block_id": "root",
      "blocks": [
        {"id": "root", "type": "page", "text": "", "data": root_data, "children": ["b1"]},
        {"id": "b1", "type": "paragraph", "text": "正文。", "data": {}, "children": []}
      ]
    }))
    .unwrap()
  }

  #[test]
  fn a_document_without_a_title_reports_none() {
    assert_eq!(document_title(&doc(serde_json::json!({}))), None);
  }

  #[test]
  fn the_title_is_read_from_the_root_block() {
    assert_eq!(
      document_title(&doc(serde_json::json!({"title": "我的页"}))),
      Some("我的页")
    );
  }

  #[test]
  fn what_the_setter_writes_the_getter_reads_back() {
    let mut page = doc(serde_json::json!({}));
    assert!(set_document_title(&mut page, "季度回顾"));
    assert_eq!(document_title(&page), Some("季度回顾"));
  }

  #[test]
  fn writing_a_title_leaves_front_matter_alone() {
    let mut page = doc(serde_json::json!({"front_matter": "tags: [a]"}));
    assert!(set_document_title(&mut page, "名字"));
    assert_eq!(document_title(&page), Some("名字"));
    assert_eq!(
      page.blocks[0]
        .data
        .get("front_matter")
        .and_then(|v| v.as_str()),
      Some("tags: [a]")
    );
  }

  #[test]
  fn a_root_block_with_no_data_at_all_still_takes_a_title() {
    let mut page = doc(serde_json::json!(null));
    assert!(page.blocks[0].data.is_null(), "precondition");
    assert!(set_document_title(&mut page, "名字"));
    assert_eq!(document_title(&page), Some("名字"));
  }

  #[test]
  fn a_blank_title_is_not_written_at_all() {
    let mut page = doc(serde_json::json!({}));
    assert!(!set_document_title(&mut page, "   "));
    assert!(page.blocks[0].data.get("title").is_none());
    assert_eq!(document_title(&page), None);
  }

  #[test]
  fn surrounding_whitespace_is_trimmed_on_the_way_in() {
    let mut page = doc(serde_json::json!({}));
    assert!(set_document_title(&mut page, "  有空格  "));
    assert_eq!(
      page.blocks[0].data.get("title").and_then(|v| v.as_str()),
      Some("有空格")
    );
  }

  #[test]
  fn a_blank_title_counts_as_absent() {
    assert_eq!(document_title(&doc(serde_json::json!({"title": ""}))), None);
    assert_eq!(
      document_title(&doc(serde_json::json!({"title": "   "}))),
      None
    );
  }

  #[test]
  fn a_title_and_front_matter_coexist_on_the_root_block() {
    let d = doc(serde_json::json!({"title": "我的页", "front_matter": "tags: [a]"}));
    assert_eq!(document_title(&d), Some("我的页"));
    let exported = mica_md::compat::export_markdown(&d).unwrap();
    assert!(
      exported.starts_with("---\ntags: [a]\n---"),
      "front matter still leads the export: {exported:?}"
    );
  }

  #[test]
  fn the_title_leads_an_ordinary_page() {
    assert_eq!(
      with_page_title("正文。\n", "我的页"),
      "# 我的页\n\n正文。\n"
    );
  }

  #[test]
  fn the_title_goes_after_front_matter_not_before_it() {
    let md = "---\ntags: [a]\n---\n正文。\n";
    assert_eq!(
      with_page_title(md, "我的页"),
      "---\ntags: [a]\n---\n# 我的页\n\n正文。\n"
    );
  }

  #[test]
  fn an_identical_leading_heading_is_left_alone() {
    let md = "# 我的页\n\n正文。\n";
    assert_eq!(with_page_title(md, "我的页"), md);
  }

  #[test]
  fn a_different_leading_heading_survives_and_the_title_goes_above_it() {
    let md = "# 别的标题\n\n正文。\n";
    assert_eq!(
      with_page_title(md, "我的页"),
      "# 我的页\n\n# 别的标题\n\n正文。\n"
    );
  }

  // Until 2026-10-30 this was the opposite: `## 我的页` got `# 我的页` above
  // it, so pages whose authors had typed the title exported it twice. Not
  // adding the title removes nothing, so the author's heading is kept.
  #[test]
  fn a_same_named_heading_at_another_level_stands_in_for_the_title() {
    for md in [
      "## 我的页\n\n正文。\n",
      "### 我的页\n\n正文。\n",
      "\n## 我的页  \n正文。\n",
    ] {
      assert_eq!(with_page_title(md, "我的页"), md);
    }
  }

  #[test]
  fn only_an_exact_heading_counts_as_the_title() {
    for md in [
      "## 我的页 v2\n",
      "####### 我的页\n",
      "#我的页\n",
      "我的页\n",
    ] {
      assert!(
        with_page_title(md, "我的页").starts_with("# 我的页\n\n"),
        "{md:?}"
      );
    }
  }

  #[test]
  fn an_empty_page_gets_just_the_heading() {
    assert_eq!(with_page_title("", "我的页"), "# 我的页\n");
    assert_eq!(with_page_title("\n\n", "我的页"), "# 我的页\n");
  }

  #[test]
  fn an_empty_title_changes_nothing() {
    assert_eq!(with_page_title("正文。\n", ""), "正文。\n");
    assert_eq!(with_page_title("正文。\n", "   "), "正文。\n");
  }

  #[test]
  fn an_unterminated_fence_is_treated_as_text() {
    let md = "---\n没有收尾\n";
    assert_eq!(with_page_title(md, "我的页"), "# 我的页\n\n---\n没有收尾\n");
  }

  #[test]
  fn stripping_undoes_writing() {
    for (md, title) in [
      ("正文。\n", "我的页"),
      ("---\ntags: [a]\n---\n正文。\n", "我的页"),
      ("---\n---\n正文。\n", "我的页"),
      ("---\ntags: [a]\n---\n", "我的页"),
      ("", "我的页"),
      ("# 别的标题\n\n正文。\n", "我的页"),
      ("---\n没有收尾\n", "我的页"),
      ("正文。\n", "Q&A: 2026/10"),
    ] {
      let titled = with_page_title(md, title);
      assert_eq!(strip_page_title(&titled, title), md, "{titled:?}");
    }
  }

  #[test]
  fn the_title_is_stripped_from_after_front_matter() {
    assert_eq!(
      strip_page_title("---\ntags: [a]\n---\n# 我的页\n\n正文。\n", "我的页"),
      "---\ntags: [a]\n---\n正文。\n"
    );
  }

  #[test]
  fn only_the_exact_leading_title_is_stripped() {
    for md in [
      "# 别的标题\n\n正文。\n",
      "## 我的页\n\n正文。\n",
      "正文。\n\n# 我的页\n",
      "---\ntags: [a]\n---\n正文。\n\n# 我的页\n",
    ] {
      assert_eq!(strip_page_title(md, "我的页"), md);
    }
    assert_eq!(strip_page_title("# \n\n正文。\n", ""), "# \n\n正文。\n");
  }
}

#[cfg(test)]
mod facade_security_tests {
  use super::{SAFE_HTML_CSP, export_html, export_html_document};
  use mica_md::compat::import_markdown;

  #[test]
  fn the_exported_document_forbids_script() {
    let doc = export_html_document(&import_markdown("hi", "root"), "t", 800).unwrap();
    assert!(doc.contains("Content-Security-Policy") && doc.contains("default-src 'none'"));
    assert!(!doc.contains("script-src"));
  }

  #[test]
  fn export_html_strips_event_handler_from_raw_block() {
    let md = "<div>\n<img src=x onerror=\"steal(document.cookie)\">\n</div>\n";
    let snapshot = import_markdown(md, "root");
    let html = export_html(&snapshot).expect("export_html");
    assert!(
      !html.contains("onerror"),
      "onerror leaked into export: {html}"
    );
    assert!(!html.contains("steal("), "handler body leaked: {html}");
    assert!(
      html.contains("<img"),
      "the img tag itself should survive: {html}"
    );
  }

  #[test]
  fn meta_refresh_gone_from_the_full_export_pipeline() {
    let md =
      "<div>\n<meta http-equiv=\"refresh\" content=\"0;url=https://evil.example\">\n</div>\n";
    let snapshot = import_markdown(md, "root");
    let html = export_html(&snapshot).expect("export_html");
    assert!(
      !html.to_ascii_lowercase().contains("http-equiv"),
      "meta refresh leaked into export: {html}"
    );
    assert!(!html.contains("evil.example"), "redirect target leaked");
  }

  #[test]
  fn shared_csp_covers_form_action_and_base_uri() {
    assert!(
      SAFE_HTML_CSP.contains("form-action 'none'"),
      "{SAFE_HTML_CSP}"
    );
    assert!(SAFE_HTML_CSP.contains("base-uri 'none'"), "{SAFE_HTML_CSP}");
    assert!(
      SAFE_HTML_CSP.contains("default-src 'none'"),
      "{SAFE_HTML_CSP}"
    );
    assert!(!SAFE_HTML_CSP.contains("script-src"), "{SAFE_HTML_CSP}");

    let doc = export_html_document(&import_markdown("正文。\n", "root"), "标题", 800)
      .expect("export_html_document");
    assert!(
      doc.contains(&format!(
        "http-equiv=\"Content-Security-Policy\" content=\"{SAFE_HTML_CSP}\""
      )),
      "the export must embed the shared policy verbatim: {doc}"
    );
  }
}

#[cfg(test)]
mod code_highlight_tests {
  use super::{export_html, export_html_document};
  use mica_md::compat::import_markdown;

  /// gh#178: static pages colour code with the editor's tokenizer — escaped
  /// text inside role spans, and the stylesheet that colours them.
  #[test]
  fn static_pages_colour_code_like_the_editor() {
    let md = "```rust\nfn main() { let s = \"<b>\"; } // done\n```\n";
    let html = export_html(&import_markdown(md, "root")).unwrap();
    assert!(html.contains("<code class=\"language-rust\">"), "{html}");
    assert!(
      html.contains("<span class=\"hl-keyword\">fn</span>"),
      "{html}"
    );
    assert!(
      html.contains("<span class=\"hl-function\">main</span>"),
      "{html}"
    );
    assert!(
      html.contains("<span class=\"hl-string\">&quot;&lt;b&gt;&quot;</span>"),
      "{html}"
    );
    assert!(
      html.contains("<span class=\"hl-comment\">// done</span>"),
      "{html}"
    );
    let page = export_html_document(&import_markdown(md, "root"), "t", 800).unwrap();
    assert!(page.contains(".hl-keyword{color:#7c3aed;}"), "{page}");
  }

  /// No label: detected, as the editor does on `auto`.
  #[test]
  fn an_unlabelled_block_is_detected() {
    let md = "```\ndef f():\n    return 1\n```\n";
    let html = export_html(&import_markdown(md, "root")).unwrap();
    assert!(
      html.contains("<span class=\"hl-keyword\">def</span>"),
      "{html}"
    );
  }

  /// The spec-facing renderer stays plain: CommonMark output is compared
  /// byte-for-byte, and the clipboard goes to other apps.
  #[test]
  fn the_plain_renderer_is_untouched() {
    let html =
      mica_md::compat::export_html(&import_markdown("```rust\nfn x() {}\n```\n", "root")).unwrap();
    assert!(
      html.contains("<pre><code class=\"language-rust\">fn x() {}\n</code></pre>"),
      "{html}"
    );
  }
}
