//! Formatted publish copy ("复制为公众号 / 知乎 / 博客排版").
//!
//! Renders the current page through `mica-md`'s `HtmlProfile::Publish` pipeline
//! (self-contained inline CSS, preserving headings, tables, GFM callouts,
//! syntax-highlighted code blocks, RaTeX math, and Mermaid SVGs) and writes
//! BOTH rich HTML (`CF_HTML`) and Markdown fallback (`text/plain`) onto the
//! clipboard without mutating the source document.

use crate::i18n::t;
use uuid::Uuid;

use crate::clipboard_platform;

/// Build publish-ready inline-CSS HTML for `markdown` (and optional `title`).
///
/// When `cloud_origin` and `workspace_id` are supplied (cloud plaintext
/// workspace), relative `/api/workspaces/.../blob/...` image paths are promoted
/// to absolute capability URLs so WeChat / Zhihu / blog editors can fetch them.
pub fn build_publish_html(
  title: &str,
  markdown: &str,
  cloud_origin: Option<&str>,
  workspace_id: Option<Uuid>,
) -> Result<String, String> {
  let mut doc = mica_md::parse(markdown, &mica_md::ParseOptions::default());
  if let (Some(origin), Some(ws_id)) = (cloud_origin, workspace_id) {
    let base = origin.trim().trim_end_matches('/');
    if !base.is_empty() && (base.starts_with("http://") || base.starts_with("https://")) {
      promote_cloud_blob_urls(&mut doc, base, ws_id);
    }
  }
  mica_md::render_publish_html_with_title(&doc, (!title.trim().is_empty()).then_some(title))
    .map_err(|e| e.to_string())
}

fn promote_cloud_blob_urls(doc: &mut mica_md::Document, base: &str, workspace_id: Uuid) {
  for block in &mut doc.blocks {
    if block.kind != "image" {
      continue;
    }
    let Some(obj) = block.data.as_object_mut() else {
      continue;
    };
    let current = obj
      .get("src")
      .and_then(|v| v.as_str())
      .or_else(|| obj.get("url").and_then(|v| v.as_str()))
      .unwrap_or("")
      .trim()
      .to_string();
    if current.starts_with("/api/workspaces/") {
      let abs = format!("{base}{current}");
      obj.insert("src".to_string(), serde_json::Value::String(abs.clone()));
      obj.insert("url".to_string(), serde_json::Value::String(abs));
    } else if let Some(file_id) = obj.get("file_id").and_then(|v| v.as_str())
      && !current.starts_with("http://")
      && !current.starts_with("https://")
      && !current.starts_with("data:")
    {
      let abs = format!("{base}/api/workspaces/{workspace_id}/files/{file_id}/blob");
      obj.insert("src".to_string(), serde_json::Value::String(abs.clone()));
      obj.insert("url".to_string(), serde_json::Value::String(abs));
    }
  }
}

/// Render publish HTML and write BOTH rich HTML + plain Markdown fallback to
/// the clipboard. Returns the byte length of the generated HTML.
pub fn copy_publish_html_to_clipboard(
  title: &str,
  markdown: &str,
  cloud_origin: Option<&str>,
  workspace_id: Option<Uuid>,
) -> Result<usize, String> {
  let html = build_publish_html(title, markdown, cloud_origin, workspace_id)?;
  let len = html.len();
  if !clipboard_platform::copy_html_and_text_to_clipboard(&html, markdown) {
    return Err(t!("写入系统剪贴板失败").to_string());
  }
  Ok(len)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn build_publish_html_inlines_styles_and_promotes_cloud_blob_urls() {
    let ws = Uuid::new_v4();
    let md = "## 架构\n\n> [!NOTE]\n> 重要说明\n\n![示意图](/api/workspaces/111/files/222/blob/arch.png)\n";
    let html = build_publish_html("发布测试", md, Some("https://mica.example.com/"), Some(ws))
      .expect("publish html ok");
    assert!(html.contains("发布测试"));
    assert!(html.contains("style=\""));
    assert!(html.contains("https://mica.example.com/api/workspaces/111/files/222/blob/arch.png"));
    assert!(!html.contains("<style"));
  }
}
