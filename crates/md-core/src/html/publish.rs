//! Publish-ready inline-CSS HTML renderer (`HtmlProfile::Publish`) tailored for
//! rich-text paste targets that strip `<style>` tags and `class="..."`
//! attributes (WeChat Official Account `mp.weixin.qq.com`, Zhihu, personal
//! blogs, Word, Notion).
//!
//! Renders through Mica's standard highlighted HTML pipeline first (preserving
//! RaTeX math, Mermaid SVGs, tables, GFM callouts, and highlighted code spans),
//! then inlines self-contained typography and syntax color styles directly onto
//! HTML tags without mutating the source document.

use crate::model::{DocumentSnapshotPayload, MdError};

/// Render `snapshot` into self-contained inline-CSS HTML suitable for pasting
/// into WeChat Official Account, Zhihu, or blog editors.
pub(crate) fn render(snapshot: &DocumentSnapshotPayload) -> Result<String, MdError> {
  let base_html = crate::compat::export_html_highlighted(snapshot)?;
  Ok(inline_publish_styles(&base_html, None))
}

/// Render `snapshot` with an optional top-level article title `<h1>` into
/// publish-ready inline-CSS HTML.
pub fn render_with_title(
  snapshot: &DocumentSnapshotPayload,
  title: Option<&str>,
) -> Result<String, MdError> {
  let base_html = crate::compat::export_html_highlighted(snapshot)?;
  Ok(inline_publish_styles(&base_html, title))
}

/// Rewrite class-based HTML fragment into inline-styled `<section>` markup
/// safe for editors that discard `<style>` blocks.
pub(crate) fn inline_publish_styles(body_html: &str, title: Option<&str>) -> String {
  let mut s = body_html.to_string();

  // 1. GFM alert callout cards (must precede generic <blockquote> replacement).
  for (kind, border, bg, title_color) in [
    ("note", "#4f6ef7", "#eef2ff", "#3451d1"),
    ("tip", "#1f883d", "#edf7f0", "#166534"),
    ("important", "#8250df", "#f5f0ff", "#6639ba"),
    ("warning", "#bf8700", "#fef8e7", "#9a6700"),
    ("caution", "#cf222e", "#fef0f0", "#a40e26"),
  ] {
    let from = format!("<blockquote class=\"markdown-alert markdown-alert-{kind}\">");
    let to = format!(
      "<blockquote style=\"margin:16px 0;padding:12px 16px;border-left:4px solid {border};background:{bg};border-radius:0 8px 8px 0;color:#2c2a27;\">"
    );
    s = s.replace(&from, &to);
    // Title paragraph inside alert.
    let title_from = "<p class=\"markdown-alert-title\">";
    if s.contains(&to) {
      let _ = title_color; // unified below
    }
    let _ = title_from;
  }
  s = s.replace(
    "<p class=\"markdown-alert-title\">",
    "<p style=\"margin:0 0 6px;font-weight:700;font-size:14px;color:#22201d;\">",
  );

  // 2. Syntax highlight spans from `mica-md` tokenizer (`class="hl-*"`).
  for (cls, color) in [
    ("hl-kw", "#8250df"),
    ("hl-str", "#0a6c3c"),
    ("hl-num", "#0550ae"),
    ("hl-com", "#6e7781;font-style:italic"),
    ("hl-fn", "#6639ba"),
    ("hl-ty", "#953800"),
    ("hl-op", "#57606a"),
    ("hl-mac", "#116329"),
    ("hl-attr", "#0550ae"),
    ("hl-key", "#0550ae"),
    ("hl-tag", "#116329"),
    ("hl-err", "#cf222e"),
  ] {
    s = s.replace(
      &format!("<span class=\"{cls}\">"),
      &format!("<span style=\"color:{color};\">"),
    );
  }

  // 3. Structural block & inline tags.
  let replacements: &[(&str, &str)] = &[
    (
      "<h1>",
      "<h1 style=\"font-size:22px;font-weight:700;line-height:1.35;margin:24px 0 12px;color:#1a1917;border-bottom:1px solid #ece9e2;padding-bottom:8px;\">",
    ),
    (
      "<h2>",
      "<h2 style=\"font-size:19px;font-weight:700;line-height:1.4;margin:22px 0 10px;color:#1a1917;\">",
    ),
    (
      "<h3>",
      "<h3 style=\"font-size:16.5px;font-weight:700;line-height:1.45;margin:18px 0 8px;color:#22201d;\">",
    ),
    (
      "<h4>",
      "<h4 style=\"font-size:15.5px;font-weight:600;line-height:1.5;margin:16px 0 6px;color:#22201d;\">",
    ),
    (
      "<p>",
      "<p style=\"margin:0 0 14px;line-height:1.8;color:#2c2a27;\">",
    ),
    (
      "<blockquote>",
      "<blockquote style=\"margin:16px 0;padding:10px 16px;border-left:4px solid #d5d0c6;background:#faf9f6;color:#55514a;border-radius:0 6px 6px 0;\">",
    ),
    (
      "<pre>",
      "<pre style=\"margin:16px 0;padding:14px 16px;background:#f6f5f1;border:1px solid #e7e4dc;border-radius:8px;overflow-x:auto;font-family:Consolas,Menlo,Monaco,monospace;font-size:13px;line-height:1.6;color:#22201d;\">",
    ),
    (
      "<code>",
      "<code style=\"font-family:Consolas,Menlo,Monaco,monospace;font-size:0.9em;background:#f3f1ec;color:#c7254e;padding:2px 5px;border-radius:4px;\">",
    ),
    (
      "<table>",
      "<table style=\"width:100%;border-collapse:collapse;margin:16px 0;font-size:14px;line-height:1.6;\">",
    ),
    (
      "<thead>",
      "<thead style=\"background:#f6f5f1;\">",
    ),
    (
      "<th>",
      "<th style=\"border:1px solid #e2dfd7;padding:8px 12px;text-align:left;font-weight:600;color:#22201d;\">",
    ),
    (
      "<td>",
      "<td style=\"border:1px solid #e2dfd7;padding:8px 12px;color:#2c2a27;\">",
    ),
    (
      "<ul>",
      "<ul style=\"margin:0 0 14px;padding-left:22px;line-height:1.8;\">",
    ),
    (
      "<ol>",
      "<ol style=\"margin:0 0 14px;padding-left:22px;line-height:1.8;\">",
    ),
    (
      "<li>",
      "<li style=\"margin:4px 0;\">",
    ),
    (
      "<hr />",
      "<hr style=\"border:none;border-top:1px solid #e6e2d9;margin:22px 0;\" />",
    ),
    (
      "<hr>",
      "<hr style=\"border:none;border-top:1px solid #e6e2d9;margin:22px 0;\" />",
    ),
    (
      "<mark>",
      "<mark style=\"background:#fff3b0;color:#22201d;padding:1px 3px;border-radius:3px;\">",
    ),
    (
      "<a ",
      "<a style=\"color:#4f6ef7;text-decoration:none;border-bottom:1px solid rgba(79,110,247,0.35);\" ",
    ),
    (
      "<img ",
      "<img style=\"max-width:100%;height:auto;border-radius:6px;margin:12px auto;display:block;\" ",
    ),
  ];
  for (from, to) in replacements {
    s = s.replace(from, to);
  }

  // Strip inline-code background pill when `<code>` sits inside `<pre>`.
  s = s.replace(
    "<pre style=\"margin:16px 0;padding:14px 16px;background:#f6f5f1;border:1px solid #e7e4dc;border-radius:8px;overflow-x:auto;font-family:Consolas,Menlo,Monaco,monospace;font-size:13px;line-height:1.6;color:#22201d;\"><code style=\"font-family:Consolas,Menlo,Monaco,monospace;font-size:0.9em;background:#f3f1ec;color:#c7254e;padding:2px 5px;border-radius:4px;\">",
    "<pre style=\"margin:16px 0;padding:14px 16px;background:#f6f5f1;border:1px solid #e7e4dc;border-radius:8px;overflow-x:auto;font-family:Consolas,Menlo,Monaco,monospace;font-size:13px;line-height:1.6;color:#22201d;\"><code style=\"font-family:inherit;font-size:inherit;background:transparent;color:inherit;padding:0;\">",
  );

  let mut out = String::with_capacity(s.len() + 256);
  out.push_str("<section style=\"font-family:-apple-system,BlinkMacSystemFont,'Segoe UI','PingFang SC','Hiragino Sans GB','Microsoft YaHei',sans-serif;font-size:15px;line-height:1.8;color:#22201d;letter-spacing:0.01em;word-break:break-word;\">\n");
  if let Some(t) = title.map(str::trim).filter(|t| !t.is_empty()) {
    out.push_str(&format!(
      "<h1 style=\"font-size:24px;font-weight:700;line-height:1.35;margin:0 0 18px;color:#1a1917;\">{}</h1>\n",
      crate::serialize::export_md::escape_html(t)
    ));
  }
  out.push_str(&s);
  out.push_str("\n</section>");
  out
}

#[cfg(test)]
mod tests {
  use crate::{HtmlOptions, HtmlProfile, ParseOptions, parse, render_html};

  #[test]
  fn publish_profile_emits_self_contained_inline_css_without_style_tags() {
    let md = "## 小节\n\n正文含 `code` 与 **粗体**。\n\n> [!TIP]\n> 提示内容\n\n| 列1 | 列2 |\n| --- | --- |\n| A | B |\n\n```rust\nfn main() {}\n```\n";
    let doc = parse(md, &ParseOptions::default());
    let html = render_html(
      &doc,
      &HtmlOptions {
        profile: HtmlProfile::Publish,
        ..Default::default()
      },
    )
    .expect("publish html renders");
    assert!(html.starts_with("<section style=\""));
    assert!(!html.contains("<style"));
    assert!(html.contains("border-left:4px solid #1f883d"));
    assert!(html.contains("border-collapse:collapse"));
    assert!(html.contains("<pre style=\""));
    assert!(html.contains("fn"));
  }
}
