//! Pure-Rust document & workspace import/export utilities.
//!
//! Compiles cleanly on both desktop (`#[cfg(not(target_arch = "wasm32"))]`,
//! supporting native OS open/save dialogs via `nsh_core::prelude::{pick_paths, pick_save_path}`
//! with fallback to `<Downloads | Desktop | temp>/mica-exports/`) and
//! WebAssembly (`#[cfg(target_arch = "wasm32")]`, returning structured summaries).

use crate::i18n::{t, tf};
#[cfg(not(target_arch = "wasm32"))]
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use chrono::Utc;
use mica_api_types::View;
use mica_interchange::{
  ImportLinks, ImportMode, ImportPlan, TreeExport, TreeNode, build_zip, normalize_archive,
  percent_decode, plan_import, plan_vault_import, read_zip,
};
#[cfg(not(target_arch = "wasm32"))]
use mica_interchange::{ZipFileEntry, restore_embedded_boards_in_markdown};
use mica_md::page_link::encode_segment;
use mica_md::{DocumentSnapshotPayload, ParseOptions, parse as parse_markdown};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Schema identifier embedded in exported `.mica.json` workspace bundles.
pub const WORKSPACE_BUNDLE_FORMAT: &str = "mica-workspace-bundle-v1";

const MAX_FILENAME_CHARS: usize = 80;

/// Single page entry inside a [`WorkspaceBundle`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceBundlePage {
  pub title: String,
  pub markdown: String,
}

/// Portable JSON archive representing all pages in a Mica workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceBundle {
  pub format: String,
  pub workspace_name: String,
  pub exported_at: String,
  pub page_count: usize,
  pub pages: Vec<WorkspaceBundlePage>,
}

/// ZIP export archive layout produced by `mica-interchange`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveExportFormat {
  /// Full Mica backup (`.mica.zip`) with `manifest.json` + `.mica.json` sidecars + `.md`.
  BackupMicaZip,
  /// Portable Markdown-only ZIP (`.zip`) without `.mica.json` sidecars.
  MarkdownZip,
}

/// Local image asset referenced by an imported page (from a folder or ZIP archive).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedAsset {
  /// Original relative link text found inside the page's Markdown (used for exact rewrite).
  pub raw_ref: String,
  /// Normalized archive path inside the imported directory / ZIP.
  pub archive_path: String,
  pub file_name: String,
  pub mime_type: String,
  pub bytes: Vec<u8>,
}

/// Normalized page specification produced by ZIP archive or local folder import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedPageSpec {
  /// The id the page gets. Links to it are in the other pages already.
  pub view_id: Uuid,
  pub title: String,
  pub markdown: String,
  pub folder_path: Vec<String>,
  pub assets: Vec<ImportedAsset>,
}

/// Supported bitmap/vector image extensions preserved during folder & ZIP import.
pub fn is_supported_import_image_ext(ext: &str) -> bool {
  matches!(
    ext.to_ascii_lowercase().as_str(),
    "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg"
  )
}

/// Infer MIME type for an imported image filename.
pub fn guess_image_mime(path: &str) -> &'static str {
  match Path::new(path)
    .extension()
    .and_then(|e| e.to_str())
    .unwrap_or("")
    .to_ascii_lowercase()
    .as_str()
  {
    "jpg" | "jpeg" => "image/jpeg",
    "gif" => "image/gif",
    "webp" => "image/webp",
    "bmp" => "image/bmp",
    "ico" => "image/x-icon",
    "svg" => "image/svg+xml",
    _ => "image/png",
  }
}

/// Extract local image reference strings from Markdown (`![alt](target)` and
/// Obsidian `![[target]]`), skipping fenced code blocks and remote/data URLs.
pub fn extract_markdown_image_refs(md: &str) -> Vec<String> {
  let mut refs = Vec::new();
  let mut in_fence = false;
  let mut fence_char = '`';
  let mut fence_len = 0usize;

  for line in md.lines() {
    let trimmed = line.trim_start();
    if let Some((fc, fl)) = detect_fence_prefix(trimmed) {
      if !in_fence {
        in_fence = true;
        fence_char = fc;
        fence_len = fl;
        continue;
      } else if fc == fence_char && fl >= fence_len && trimmed[fl..].trim().is_empty() {
        in_fence = false;
        continue;
      }
    }
    if in_fence {
      continue;
    }

    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i + 2 < bytes.len() {
      if bytes[i] == b'!' && bytes[i + 1] == b'[' && bytes[i + 2] == b'[' {
        if let Some(close) = line[i + 3..].find("]]") {
          let inner = &line[i + 3..i + 3 + close];
          let raw = inner.split('|').next().unwrap_or(inner).trim();
          if is_local_image_ref(raw) && !refs.iter().any(|r| r == raw) {
            refs.push(raw.to_string());
          }
          i += 3 + close + 2;
          continue;
        }
      } else if bytes[i] == b'!'
        && bytes[i + 1] == b'['
        && let Some(alt_end_rel) = line[i + 2..].find("](")
      {
        let url_start = i + 2 + alt_end_rel + 2;
        if let Some(url_end_rel) = find_md_link_close(&line[url_start..]) {
          let raw_full = line[url_start..url_start + url_end_rel].trim();
          let raw = strip_md_link_title(raw_full);
          if is_local_image_ref(raw) && !refs.iter().any(|r| r == raw) {
            refs.push(raw.to_string());
          }
          i = url_start + url_end_rel + 1;
          continue;
        }
      }
      i += 1;
    }
  }
  refs
}

fn detect_fence_prefix(trimmed: &str) -> Option<(char, usize)> {
  let first = trimmed.chars().next()?;
  if first != '`' && first != '~' {
    return None;
  }
  let count = trimmed.chars().take_while(|&c| c == first).count();
  (count >= 3).then_some((first, count))
}

fn find_md_link_close(rest: &str) -> Option<usize> {
  let mut depth = 0i32;
  for (idx, ch) in rest.char_indices() {
    match ch {
      '(' => depth += 1,
      ')' => {
        if depth == 0 {
          return Some(idx);
        }
        depth -= 1;
      }
      _ => {}
    }
  }
  None
}

fn strip_md_link_title(raw: &str) -> &str {
  let trimmed = raw.trim();
  if let Some(inner) = trimmed.strip_prefix('<')
    && let Some(end) = inner.find('>')
  {
    return inner[..end].trim();
  }
  trimmed.split_whitespace().next().unwrap_or(trimmed).trim()
}

fn is_local_image_ref(raw: &str) -> bool {
  let r = raw.trim();
  if r.is_empty() {
    return false;
  }
  let lower = r.to_ascii_lowercase();
  if lower.starts_with("http://")
    || lower.starts_with("https://")
    || lower.starts_with("data:")
    || lower.starts_with("file://")
    || lower.starts_with("/api/")
  {
    return false;
  }
  let without_q = r.split(['?', '#']).next().unwrap_or(r);
  Path::new(without_q)
    .extension()
    .and_then(|e| e.to_str())
    .is_some_and(is_supported_import_image_ext)
}

fn normalize_rel_archive_path(base_dir: &str, raw_ref: &str) -> String {
  let decoded = percent_decode_path(raw_ref.split(['?', '#']).next().unwrap_or(raw_ref));
  let cleaned = decoded.replace('\\', "/");
  let mut parts: Vec<&str> = Vec::new();
  if !cleaned.starts_with('/') && !base_dir.is_empty() {
    for seg in base_dir.split('/') {
      if !seg.is_empty() && seg != "." {
        parts.push(seg);
      }
    }
  }
  for seg in cleaned.trim_start_matches('/').split('/') {
    match seg {
      "" | "." => {}
      ".." => {
        parts.pop();
      }
      other => parts.push(other),
    }
  }
  parts.join("/")
}

fn percent_decode_path(s: &str) -> String {
  let bytes = s.as_bytes();
  let mut out = Vec::with_capacity(bytes.len());
  let mut i = 0usize;
  while i < bytes.len() {
    if bytes[i] == b'%' && i + 2 < bytes.len() {
      let hi = (bytes[i + 1] as char).to_digit(16);
      let lo = (bytes[i + 2] as char).to_digit(16);
      if let (Some(h), Some(l)) = (hi, lo) {
        out.push(((h << 4) | l) as u8);
        i += 3;
        continue;
      }
    }
    out.push(bytes[i]);
    i += 1;
  }
  String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

fn resolve_archive_asset_path(
  page_archive_path: Option<&str>,
  raw_ref: &str,
  files: &HashMap<String, Vec<u8>>,
) -> Option<String> {
  let base_dir = page_archive_path
    .and_then(|p| p.rsplit_once('/').map(|(d, _)| d))
    .unwrap_or("");
  let candidate = normalize_rel_archive_path(base_dir, raw_ref);
  if files.contains_key(&candidate) {
    return Some(candidate);
  }
  // Exact match against archive root (e.g. `assets/pic.png` referenced from nested folder).
  let root_cand = normalize_rel_archive_path("", raw_ref);
  if files.contains_key(&root_cand) {
    return Some(root_cand);
  }
  // Case-insensitive match or Obsidian unique basename fallback.
  let cand_lower = candidate.to_ascii_lowercase();
  let root_lower = root_cand.to_ascii_lowercase();
  let want_base = root_lower.rsplit('/').next().unwrap_or(&root_lower);
  let mut basename_hit: Option<String> = None;
  for key in files.keys() {
    let kl = key.to_ascii_lowercase();
    if kl == cand_lower || kl == root_lower {
      return Some(key.clone());
    }
    if basename_hit.is_none() && kl.rsplit('/').next() == Some(want_base) {
      basename_hit = Some(key.clone());
    }
  }
  basename_hit
}

/// Rewrite matched local image references (`![alt](raw_ref)` and `![[raw_ref]]`)
/// to their uploaded cloud blob URLs or local CAS URIs, skipping fenced code blocks.
pub fn rewrite_markdown_image_refs(md: &str, replacements: &HashMap<String, String>) -> String {
  if replacements.is_empty() {
    return md.to_string();
  }
  let mut out = String::with_capacity(md.len() + 64);
  let mut in_fence = false;
  let mut fence_char = '`';
  let mut fence_len = 0usize;

  for (li, line) in md.split_inclusive('\n').enumerate() {
    let _ = li;
    let trimmed = line.trim_start();
    if let Some((fc, fl)) = detect_fence_prefix(trimmed) {
      if !in_fence {
        in_fence = true;
        fence_char = fc;
        fence_len = fl;
        out.push_str(line);
        continue;
      } else if fc == fence_char && fl >= fence_len && trimmed[fl..].trim().is_empty() {
        in_fence = false;
        out.push_str(line);
        continue;
      }
    }
    if in_fence {
      out.push_str(line);
      continue;
    }

    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut last = 0usize;
    while i + 2 < bytes.len() {
      if bytes[i] == b'!' && bytes[i + 1] == b'[' && bytes[i + 2] == b'[' {
        if let Some(close) = line[i + 3..].find("]]") {
          let inner = &line[i + 3..i + 3 + close];
          let mut split = inner.splitn(2, '|');
          let raw = split.next().unwrap_or(inner).trim();
          let alias = split.next().map(str::trim).unwrap_or("");
          if let Some(target_url) = replacements.get(raw) {
            out.push_str(&line[last..i]);
            let alt = if alias.is_empty() {
              Path::new(raw)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("image")
            } else {
              alias
            };
            out.push_str(&format!("![{alt}]({target_url})"));
            i += 3 + close + 2;
            last = i;
            continue;
          }
        }
      } else if bytes[i] == b'!'
        && bytes[i + 1] == b'['
        && let Some(alt_end_rel) = line[i + 2..].find("](")
      {
        let alt = &line[i + 2..i + 2 + alt_end_rel];
        let url_start = i + 2 + alt_end_rel + 2;
        if let Some(url_end_rel) = find_md_link_close(&line[url_start..]) {
          let raw_full = line[url_start..url_start + url_end_rel].trim();
          let raw = strip_md_link_title(raw_full);
          if let Some(target_url) = replacements.get(raw) {
            out.push_str(&line[last..i]);
            out.push_str(&format!("![{alt}]({target_url})"));
            i = url_start + url_end_rel + 1;
            last = i;
            continue;
          }
        }
      }
      i += 1;
    }
    out.push_str(&line[last..]);
  }
  out
}

/// Parse imported Markdown into a `MicaDoc` while replacing any matched local
/// image references with E2EE `MCEF` (`file_id` + `e2ee_file`) block metadata
/// and stripping plaintext `url`/`src` paths.
pub fn build_e2ee_imported_doc(
  md: &str,
  uploaded_e2ee: &HashMap<String, (Uuid, mica_api_types::e2ee::E2eeFileBlockMeta)>,
) -> mica_core::MicaDoc {
  // Convert any Obsidian `![[ref]]` matching an uploaded asset into standard
  // `![alt](ref)` so `mica_md::parse` produces proper `"image"` blocks.
  let mut identity_map: HashMap<String, String> = HashMap::new();
  for k in uploaded_e2ee.keys() {
    identity_map.insert(k.clone(), k.clone());
  }
  let normalized_md = rewrite_markdown_image_refs(md, &identity_map);
  let parsed = parse_markdown(&normalized_md, &ParseOptions::default());
  let core_blocks: Vec<mica_core::Block> = parsed
    .blocks
    .into_iter()
    .map(|mut b| {
      if b.kind == "image"
        && let Some(obj) = b.data.as_object_mut()
      {
        let raw_url = obj
          .get("url")
          .or_else(|| obj.get("src"))
          .and_then(serde_json::Value::as_str)
          .map(str::to_string);
        if let Some(ref u) = raw_url
          && let Some((fid, meta)) = uploaded_e2ee.get(u)
        {
          obj.remove("url");
          obj.remove("src");
          obj.insert("file_id".into(), serde_json::Value::String(fid.to_string()));
          if let Ok(meta_val) = serde_json::to_value(meta) {
            obj.insert("e2ee_file".into(), meta_val);
          }
        }
      }
      mica_core::Block {
        id: b.id,
        kind: b.kind,
        text: b.text,
        data: b.data,
        children: b.children,
      }
    })
    .collect();
  mica_core::MicaDoc::from_blocks(&parsed.root_block_id, &core_blocks)
}

/// Sanitize a document or workspace title into a cross-platform safe filename
/// stem (no path separators, traversal segments, control characters, trailing
/// dots, or Windows reserved device names).
pub fn sanitize_filename(raw: &str, fallback: &str) -> String {
  let mut cleaned = String::with_capacity(raw.len().min(MAX_FILENAME_CHARS));
  let mut prev_sep = false;

  for ch in raw.trim().chars() {
    let is_forbidden = matches!(
      ch,
      '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '\0'
    ) || ch.is_control();

    if is_forbidden {
      if !prev_sep && !cleaned.is_empty() {
        cleaned.push('-');
        prev_sep = true;
      }
      continue;
    }

    if ch.is_whitespace() {
      if !prev_sep && !cleaned.is_empty() {
        cleaned.push(' ');
        prev_sep = true;
      }
      continue;
    }

    cleaned.push(ch);
    prev_sep = false;
  }

  // Collapse any path-traversal dot runs (`..`) into a single dash.
  while cleaned.contains("..") {
    cleaned = cleaned.replace("..", "-");
  }

  let trimmed = cleaned.trim_matches(|c: char| c.is_whitespace() || c == '.' || c == '-');
  let truncated: String = trimmed.chars().take(MAX_FILENAME_CHARS).collect();
  let final_stem = truncated.trim_matches(|c: char| c.is_whitespace() || c == '.' || c == '-');

  if final_stem.is_empty() {
    return fallback.to_string();
  }

  if is_windows_reserved_name(final_stem) {
    format!("_{final_stem}")
  } else {
    final_stem.to_string()
  }
}

fn is_windows_reserved_name(stem: &str) -> bool {
  let upper = stem.to_ascii_uppercase();
  matches!(
    upper.as_str(),
    "CON"
      | "PRN"
      | "AUX"
      | "NUL"
      | "COM1"
      | "COM2"
      | "COM3"
      | "COM4"
      | "COM5"
      | "COM6"
      | "COM7"
      | "COM8"
      | "COM9"
      | "LPT1"
      | "LPT2"
      | "LPT3"
      | "LPT4"
      | "LPT5"
      | "LPT6"
      | "LPT7"
      | "LPT8"
      | "LPT9"
  )
}

fn escape_html_text(input: &str) -> String {
  let mut out = String::with_capacity(input.len());
  for ch in input.chars() {
    match ch {
      '&' => out.push_str("&amp;"),
      '<' => out.push_str("&lt;"),
      '>' => out.push_str("&gt;"),
      '"' => out.push_str("&quot;"),
      '\'' => out.push_str("&#39;"),
      _ => out.push(ch),
    }
  }
  out
}

/// Typography & palette tokens for standalone HTML / printable PDF export.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrintHtmlTheme {
  pub bg_hex: String,
  pub text_hex: String,
  pub muted_hex: String,
  pub accent_hex: String,
  pub border_hex: String,
  pub code_bg_hex: String,
  pub quote_hex: String,
  pub table_header_hex: String,
  pub body_font_css: String,
  pub heading_font_css: String,
  pub code_font_css: String,
}

impl Default for PrintHtmlTheme {
  fn default() -> Self {
    Self {
      bg_hex: "#FFFFFF".into(),
      text_hex: "#37352F".into(),
      muted_hex: "#5F5E5B".into(),
      accent_hex: "#2563EB".into(),
      border_hex: "#E9E9E7".into(),
      code_bg_hex: "#F7F6F3".into(),
      quote_hex: "#D3D2CE".into(),
      table_header_hex: "#F4F4F1".into(),
      body_font_css:
        "-apple-system, BlinkMacSystemFont, \"Segoe UI\", \"PingFang SC\", \"Hiragino Sans GB\", \"Microsoft YaHei\", sans-serif"
          .into(),
      heading_font_css:
        "-apple-system, BlinkMacSystemFont, \"Segoe UI\", \"PingFang SC\", \"Hiragino Sans GB\", \"Microsoft YaHei\", sans-serif"
          .into(),
      code_font_css: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace".into(),
    }
  }
}

/// Wrap an HTML fragment in a standalone warm-paper HTML5 document using
/// Mica's Notion-inspired `#FFFFFF` / `#37352F` typography and A4 `@media print`
/// PDF pagination rules.
pub fn wrap_standalone_html(title: &str, html_body: &str) -> String {
  wrap_themed_print_html(title, html_body, &PrintHtmlTheme::default(), false)
}

/// Wrap an HTML fragment in a print-ready standalone HTML5 document styled by
/// `theme` with refined A4 `@page` / `@media print` pagination rules.
pub fn wrap_themed_print_html(
  title: &str,
  html_body: &str,
  theme: &PrintHtmlTheme,
  auto_print: bool,
) -> String {
  let display_title = if title.trim().is_empty() {
    "Untitled"
  } else {
    title.trim()
  };
  let safe_title = escape_html_text(display_title);
  let print_script = if auto_print {
    "\n  <script>window.addEventListener('load', () => { setTimeout(() => window.print(), 120); });</script>"
  } else {
    ""
  };

  let table_stripe_hex = blend_hex(&theme.bg_hex, &theme.table_header_hex, 0.46)
    .unwrap_or_else(|| "#FAFAF8".to_string());

  format!(
    r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>{safe_title}</title>
  <style>
    :root {{ color-scheme: light; }}
    * {{ box-sizing: border-box; }}
    html, body {{
      margin: 0;
      padding: 0;
      background: {bg};
      color: {text};
      font-family: {body_font};
      font-size: 16px;
      line-height: 1.7;
      -webkit-font-smoothing: antialiased;
    }}
    main.mica-doc {{
      max-width: 740px;
      margin: 48px auto;
      padding: 0 24px 72px;
    }}
    h1, h2, h3, h4 {{
      color: {text};
      font-family: {heading_font};
      font-weight: 600;
      line-height: 1.3;
      margin: 1.5em 0 0.5em;
    }}
    h1 {{ font-size: 1.9rem; margin-top: 0; }}
    h2 {{ font-size: 1.45rem; }}
    h3 {{ font-size: 1.18rem; }}
    p {{ margin: 0.65em 0; }}
    a {{ color: {accent}; text-decoration: none; }}
    a:hover {{ text-decoration: underline; }}
    blockquote {{
      margin: 1em 0;
      padding: 0.25em 0 0.25em 1em;
      border-left: 3px solid {quote};
      color: {muted};
    }}
    code {{
      font-family: {code_font};
      font-size: 0.9em;
      background: {code_bg};
      padding: 0.15em 0.35em;
      border-radius: 4px;
    }}
    mark {{
      background: #FEF08A;
      color: inherit;
      padding: 0.05em 0.2em;
      border-radius: 3px;
    }}
    pre {{
      background: {code_bg};
      border: 1px solid {border};
      border-radius: 8px;
      padding: 14px 16px;
      overflow-x: auto;
    }}
    pre code {{ background: transparent; padding: 0; }}
    hr {{ border: 0; border-top: 1px solid {border}; margin: 1.5em 0; }}
    table {{
      width: 100%;
      border-collapse: collapse;
      margin: 1em 0;
      font-size: 0.94rem;
    }}
    th, td {{
      border: 1px solid {border};
      padding: 8px 12px;
      text-align: left;
    }}
    th {{ background: {table_header}; font-weight: 600; }}
    tbody tr:nth-child(even) td {{ background: {table_stripe}; }}
    img {{ max-width: 100%; border-radius: 6px; }}
    @page {{
      size: A4;
      margin: 18mm 16mm;
    }}
    @media print {{
      html, body {{
        background: {bg} !important;
        -webkit-print-color-adjust: exact;
        print-color-adjust: exact;
        font-size: 11pt;
        line-height: 1.62;
      }}
      main.mica-doc {{
        max-width: none;
        margin: 0;
        padding: 0;
      }}
      h1, h2, h3, h4 {{
        break-after: avoid;
        page-break-after: avoid;
      }}
      pre, blockquote, table, img, figure {{
        break-inside: avoid;
        page-break-inside: avoid;
      }}
      pre {{
        white-space: pre-wrap;
        word-break: break-word;
      }}
      a[href^="http"]::after {{
        content: " (" attr(href) ")";
        font-size: 0.82em;
        color: {muted};
      }}
    }}
  </style>
</head>
<body>
  <main class="mica-doc">
{html_body}
  </main>{print_script}
</body>
</html>
"#,
    bg = theme.bg_hex,
    text = theme.text_hex,
    muted = theme.muted_hex,
    accent = theme.accent_hex,
    border = theme.border_hex,
    code_bg = theme.code_bg_hex,
    quote = theme.quote_hex,
    table_header = theme.table_header_hex,
    table_stripe = table_stripe_hex,
    body_font = theme.body_font_css,
    heading_font = theme.heading_font_css,
    code_font = theme.code_font_css,
  )
}

fn blend_hex(a: &str, b: &str, t: f32) -> Option<String> {
  let parse = |hex: &str| -> Option<(u8, u8, u8)> {
    let h = hex.trim().strip_prefix('#')?;
    if h.len() != 6 {
      return None;
    }
    Some((
      u8::from_str_radix(&h[0..2], 16).ok()?,
      u8::from_str_radix(&h[2..4], 16).ok()?,
      u8::from_str_radix(&h[4..6], 16).ok()?,
    ))
  };
  let (ar, ag, ab) = parse(a)?;
  let (br, bg, bb) = parse(b)?;
  let mix = |x: u8, y: u8| -> u8 {
    (x as f32 + (y as f32 - x as f32) * t)
      .round()
      .clamp(0.0, 255.0) as u8
  };
  Some(format!(
    "#{:02X}{:02X}{:02X}",
    mix(ar, br),
    mix(ag, bg),
    mix(ab, bb)
  ))
}

/// Build a structured [`WorkspaceBundle`] payload for export or testing.
pub fn build_workspace_bundle(workspace_name: &str, pages: &[(String, String)]) -> WorkspaceBundle {
  let ws_name = if workspace_name.trim().is_empty() {
    "Mica Workspace".to_string()
  } else {
    workspace_name.trim().to_string()
  };
  let bundle_pages: Vec<WorkspaceBundlePage> = pages
    .iter()
    .map(|(title, markdown)| WorkspaceBundlePage {
      title: title.clone(),
      markdown: markdown.clone(),
    })
    .collect();
  WorkspaceBundle {
    format: WORKSPACE_BUNDLE_FORMAT.to_string(),
    workspace_name: ws_name,
    exported_at: Utc::now().to_rfc3339(),
    page_count: bundle_pages.len(),
    pages: bundle_pages,
  }
}

/// Serialize all workspace pages into a pretty-printed `mica-workspace-bundle-v1`
/// JSON string.
pub fn serialize_workspace_bundle(
  workspace_name: &str,
  pages: &[(String, String)],
) -> Result<String, String> {
  let bundle = build_workspace_bundle(workspace_name, pages);
  serde_json::to_string_pretty(&bundle)
    .map_err(|e| format!("failed to serialize workspace bundle: {e}"))
}

// ── Real `mica-interchange` ZIP Export & Import ──────────────────────────────

fn views_to_tree_nodes(views: &[View]) -> Vec<TreeNode> {
  views
    .iter()
    .filter(|v| !v.is_deleted)
    .map(|v| TreeNode {
      id: v.id.to_string(),
      parent_id: v.parent_view_id.map(|p| p.to_string()),
      position: v.position.clone(),
      name: v.name.clone(),
      object_type: if v.object_type == "folder" {
        "folder".to_string()
      } else {
        "document".to_string()
      },
      object_id: v.object_id.to_string(),
      icon: v.icon.clone(),
    })
    .collect()
}

fn docs_to_payloads(
  views: &[View],
  docs: &HashMap<Uuid, String>,
) -> HashMap<String, DocumentSnapshotPayload> {
  let opts = ParseOptions::default();
  let mut payloads = HashMap::new();
  for v in views {
    if v.is_deleted || v.object_type == "folder" {
      continue;
    }
    let key = v.object_id.to_string();
    if payloads.contains_key(&key) {
      continue;
    }
    let md = docs.get(&v.object_id).map(String::as_str).unwrap_or("");
    payloads.insert(key, parse_markdown(md, &opts));
  }
  payloads
}

/// The archive of `nodes`, or of the folder `root` among them. Links to pages that are not
/// in it lead to `site`.
fn tree_zip(
  nodes: &[TreeNode],
  root: Option<&str>,
  payloads: &HashMap<String, DocumentSnapshotPayload>,
  format: ArchiveExportFormat,
  site: &str,
) -> Vec<u8> {
  let mut export = TreeExport::new(nodes, root).from_site(site);
  if format == ArchiveExportFormat::MarkdownZip {
    export = export.markdown_only();
  }
  let mut entries = Vec::new();
  entries.extend(export.manifest(|document| payloads.contains_key(document)));
  for (view, document) in export.documents() {
    if let Some(payload) = payloads.get(document) {
      entries.extend(export.page(view, payload, &HashMap::new(), &Default::default()));
    }
  }
  if entries.is_empty() {
    entries.push(TreeExport::empty_archive_entry());
  }
  build_zip(&entries)
}

/// Build an in-memory ZIP archive for the entire workspace using `mica-interchange`.
///
/// - [`ArchiveExportFormat::BackupMicaZip`] writes `manifest.json` + `.mica.json` sidecars + `.md`.
/// - [`ArchiveExportFormat::MarkdownZip`] writes `manifest.json` + `.md` (portable Markdown export).
pub fn build_workspace_zip_bytes(
  _ws_name: &str,
  views: &[View],
  docs: &HashMap<Uuid, String>,
  format: ArchiveExportFormat,
) -> Result<Vec<u8>, String> {
  let nodes = views_to_tree_nodes(views);
  let payloads = docs_to_payloads(views, docs);
  Ok(tree_zip(&nodes, None, &payloads, format, ""))
}

/// Build an in-memory ZIP archive for a single folder subtree or single document view.
/// Links to pages outside of it lead to `site`.
pub fn build_subtree_zip_bytes(
  root_id: Uuid,
  views: &[View],
  docs: &HashMap<Uuid, String>,
  format: ArchiveExportFormat,
  site: &str,
) -> Result<Vec<u8>, String> {
  let target = views
    .iter()
    .find(|v| !v.is_deleted && (v.id == root_id || v.object_id == root_id))
    .ok_or_else(|| {
      tf!(
        "未找到要导出的节点：{root_id}",
        "The item to export was not found: {root_id}"
      )
    })?;

  let payloads = docs_to_payloads(views, docs);
  if target.object_type == "folder" {
    let nodes = views_to_tree_nodes(views);
    let root = target.id.to_string();
    return Ok(tree_zip(&nodes, Some(&root), &payloads, format, site));
  }
  let single = vec![TreeNode {
    id: target.id.to_string(),
    parent_id: None,
    position: target.position.clone(),
    name: target.name.clone(),
    object_type: "document".to_string(),
    object_id: target.object_id.to_string(),
    icon: target.icon.clone(),
  }];
  Ok(tree_zip(&single, None, &payloads, format, site))
}

/// `markdown` of the page `from` with its links to other files of the archive leading to
/// the pages they become. Left as written when there are none.
fn connect_imported(markdown: &str, from: &str, links: &ImportLinks) -> Option<String> {
  let before = parse_markdown(markdown, &ParseOptions::default());
  let mut after = before.clone();
  links.connect(from, &mut after);
  if after == before {
    return None;
  }
  mica_md::compat::export_markdown(&after).ok()
}

fn plan_to_imported_pages(plan: &ImportPlan) -> Vec<ImportedPageSpec> {
  let ids: Vec<Uuid> = plan.pages.iter().map(|_| Uuid::new_v4()).collect();
  let links = ImportLinks::new(plan, &|page| ids[page].to_string());
  let mut out = Vec::new();
  for (page, view_id) in plan.pages.iter().zip(&ids) {
    if page.is_folder {
      continue;
    }
    let mut folder_path = Vec::new();
    let mut cursor = page.parent;
    let mut depth_guard = 0usize;
    while let Some(pidx) = cursor {
      if depth_guard >= plan.pages.len() {
        break;
      }
      depth_guard += 1;
      let Some(parent) = plan.pages.get(pidx) else {
        break;
      };
      if !parent.title.trim().is_empty() {
        folder_path.push(parent.title.clone());
      }
      cursor = parent.parent;
    }
    folder_path.reverse();
    let from = page.archive_path.as_deref();
    let mut markdown = page.markdown.clone();
    if let Some(from) = from {
      // `![[image]]` is no link to a page.
      let images = extract_markdown_image_refs(&markdown).into_iter();
      let images = images
        .filter(|image| resolve_archive_asset_path(Some(from), image, &plan.files).is_some())
        .map(|image| {
          let path = percent_decode(&image);
          let path: Vec<String> = path.split('/').map(encode_segment).collect();
          (image, path.join("/"))
        })
        .collect();
      let plain = rewrite_markdown_image_refs(&markdown, &images);
      if let Some(connected) = connect_imported(&plain, from, &links) {
        markdown = connected;
      }
    }
    let mut assets = Vec::new();
    for raw_ref in extract_markdown_image_refs(&markdown) {
      if let Some(arch_path) = resolve_archive_asset_path(from, &raw_ref, &plan.files)
        && let Some(bytes) = plan.files.get(&arch_path)
        && !bytes.is_empty()
      {
        let file_name = Path::new(&arch_path)
          .file_name()
          .and_then(|s| s.to_str())
          .unwrap_or("image.png")
          .to_string();
        assets.push(ImportedAsset {
          raw_ref,
          mime_type: guess_image_mime(&arch_path).to_string(),
          archive_path: arch_path,
          file_name,
          bytes: bytes.clone(),
        });
      }
    }
    out.push(ImportedPageSpec {
      view_id: *view_id,
      title: page.title.clone(),
      markdown,
      folder_path,
      assets,
    });
  }
  out
}

/// Parse a `.mica.zip`, Markdown `.zip`, or Notion "Markdown & CSV" `.zip`
/// archive into normalized [`ImportedPageSpec`] records using `mica-interchange`.
pub fn parse_zip_archive_to_pages(
  bytes: &[u8],
  notion_mode: bool,
) -> Result<Vec<ImportedPageSpec>, String> {
  let raw = read_zip(bytes).map_err(|e| {
    tf!(
      "读取 ZIP 归档失败：{e}",
      "Could not read the ZIP archive: {e}"
    )
  })?;
  if notion_mode {
    let plan = plan_import(raw, true, ImportMode::AsIs).map_err(|e| {
      tf!(
        "解析 Notion 归档失败：{e}",
        "Could not read the Notion archive: {e}"
      )
    })?;
    let pages = plan_to_imported_pages(&plan);
    if pages.is_empty() {
      return Err(
        t!("导入失败：压缩包里没有 Markdown 文件。如果是从 Notion 导出的，请选「Markdown & CSV」而不是「HTML」。")
          .to_string(),
      );
    }
    return Ok(pages);
  }

  let archive = normalize_archive(raw).map_err(|e| {
    tf!(
      "解析 ZIP 归档失败：{e}",
      "Could not read the ZIP archive: {e}"
    )
  })?;
  if archive.markdown_count() == 0 {
    return Err(
      t!("导入失败：压缩包里没有 Markdown 文件。如果是从 Notion 导出的，请选「Markdown & CSV」而不是「HTML」。")
        .to_string(),
    );
  }
  let plan = plan_vault_import(archive.entries);
  let pages = plan_to_imported_pages(&plan);
  if pages.is_empty() {
    return Err(t!("归档中没有可导入的页面").to_string());
  }
  Ok(pages)
}

/// Recursively walk a local directory for `.md` / `.markdown` files and plan them
/// via `mica-interchange::plan_vault_import`.
///
/// When `wrap_root_folder` is `true`, the picked directory's own name is prepended
/// as the outer folder segment in each [`ImportedPageSpec::folder_path`].
pub fn import_folder_from_disk(
  dir: &Path,
  wrap_root_folder: bool,
) -> Result<Vec<ImportedPageSpec>, String> {
  #[cfg(not(target_arch = "wasm32"))]
  {
    if !dir.exists() {
      return Err(tf!(
        "目录不存在：{}",
        "The folder doesn't exist: {}",
        dir.display()
      ));
    }
    if !dir.is_dir() {
      return Err(tf!(
        "目标不是文件夹：{}",
        "This isn't a folder: {}",
        dir.display()
      ));
    }

    let mut entries: Vec<ZipFileEntry> = Vec::new();
    walk_markdown_dir(dir, dir, &mut entries)?;
    let has_markdown = entries
      .iter()
      .any(|e| e.name.to_ascii_lowercase().ends_with(".md"));
    if !has_markdown {
      return Err(tf!(
        "文件夹中没有找到 Markdown 文件：{}",
        "No Markdown files in this folder: {}",
        dir.display()
      ));
    }

    let plan = plan_vault_import(entries);
    let mut pages = plan_to_imported_pages(&plan);
    if pages.is_empty() {
      return Err(t!("文件夹中没有可导入的页面").to_string());
    }

    if wrap_root_folder {
      let root_name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(t!("导入文件夹"))
        .to_string();
      for page in &mut pages {
        page.folder_path.insert(0, root_name.clone());
      }
    }

    Ok(pages)
  }
  #[cfg(target_arch = "wasm32")]
  {
    let _ = (dir, wrap_root_folder);
    Err(t!("Web 端暂不支持直接读取本地文件夹").to_string())
  }
}

#[cfg(not(target_arch = "wasm32"))]
const MAX_LOCAL_BOARD_SVG_BYTES: u64 = 10 * 1024 * 1024;
#[cfg(not(target_arch = "wasm32"))]
const MAX_LOCAL_IMPORT_IMAGE_BYTES: u64 = 20 * 1024 * 1024;

#[cfg(not(target_arch = "wasm32"))]
fn walk_markdown_dir(
  root: &Path,
  current: &Path,
  out: &mut Vec<ZipFileEntry>,
) -> Result<(), String> {
  let read = std::fs::read_dir(current).map_err(|e| {
    tf!(
      "读取目录失败 {}：{e}",
      "Could not read folder {}: {e}",
      current.display()
    )
  })?;
  let mut children: Vec<PathBuf> = Vec::new();
  for entry in read {
    let entry = entry.map_err(|e| {
      tf!(
        "遍历目录失败 {}：{e}",
        "Could not go through folder {}: {e}",
        current.display()
      )
    })?;
    let path = entry.path();
    let name = entry.file_name();
    let name_str = name.to_string_lossy();
    // Skip hidden/dot files and directories (`.git`, `.obsidian`, `.DS_Store`, etc.).
    if name_str.starts_with('.') {
      continue;
    }
    children.push(path);
  }
  children.sort();

  for path in children {
    if path.is_dir() {
      walk_markdown_dir(root, &path, out)?;
    } else if path.is_file() {
      let ext = path.extension().and_then(|e| e.to_str());
      let is_md =
        ext.is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"));
      let is_img = ext.is_some_and(is_supported_import_image_ext);
      if !is_md && !is_img {
        continue;
      }
      if is_img
        && path
          .metadata()
          .is_ok_and(|m| m.len() > MAX_LOCAL_IMPORT_IMAGE_BYTES)
      {
        continue;
      }
      let rel = path.strip_prefix(root).map_err(|e| {
        tf!(
          "计算相对路径失败 {}：{e}",
          "Could not work out the relative path {}: {e}",
          path.display()
        )
      })?;
      let mut archive_name = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");
      if is_md && archive_name.to_ascii_lowercase().ends_with(".markdown") {
        let trim_len = archive_name.len() - ".markdown".len();
        archive_name.truncate(trim_len);
        archive_name.push_str(".md");
      }
      let bytes = std::fs::read(&path).map_err(|e| {
        tf!(
          "读取文件失败 {}：{e}",
          "Could not read file {}: {e}",
          path.display()
        )
      })?;
      out.push(ZipFileEntry {
        name: archive_name,
        bytes,
      });
    }
  }
  Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn read_relative_board_svg_from_disk(
  base_dir: &Path,
  raw_dest: &str,
) -> Option<Cow<'static, [u8]>> {
  let trimmed = raw_dest.trim();
  if trimmed.is_empty()
    || trimmed.contains('\0')
    || trimmed.starts_with("http://")
    || trimmed.starts_with("https://")
    || trimmed.starts_with("data:")
    || trimmed.starts_with('/')
    || trimmed.starts_with('\\')
  {
    return None;
  }
  let stripped = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
  let decoded = percent_decode(stripped);
  if !decoded.to_ascii_lowercase().ends_with(".svg") {
    return None;
  }
  let mut candidate = base_dir.to_path_buf();
  for seg in decoded.replace('\\', "/").split('/') {
    match seg {
      "" | "." => {}
      ".." => {
        candidate.pop();
      }
      s if s.contains(':') => return None,
      s => candidate.push(s),
    }
  }
  let meta = std::fs::metadata(&candidate).ok()?;
  if !meta.is_file() || meta.len() > MAX_LOCAL_BOARD_SVG_BYTES {
    return None;
  }
  let bytes = std::fs::read(&candidate).ok()?;
  Some(Cow::Owned(bytes))
}

// ── Native OS File Dialog Wrappers (nsh-core 0.6.1) ─────────────────────────

/// One user-selected file ready for cross-platform import (loaded directly from
/// disk on Desktop or via browser `FileReader` on Web).
#[derive(Debug, Clone)]
pub struct PickedImportFile {
  pub name: String,
  pub bytes: Vec<u8>,
}

/// Infer a canonical browser download MIME type from a filename or extension list.
pub fn infer_mime_type(filename: &str, exts: &[&str]) -> &'static str {
  let ext = filename
    .rsplit('.')
    .next()
    .filter(|_| filename.contains('.'))
    .or_else(|| exts.first().copied())
    .unwrap_or("")
    .to_ascii_lowercase();
  match ext.as_str() {
    "zip" => "application/zip",
    "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "md" | "markdown" => "text/markdown;charset=utf-8",
    "html" | "htm" => "text/html;charset=utf-8",
    "svg" => "image/svg+xml;charset=utf-8",
    "json" => "application/json;charset=utf-8",
    "txt" => "text/plain;charset=utf-8",
    "png" => "image/png",
    _ => "application/octet-stream",
  }
}

/// Show a native OS Save-As dialog (desktop) or trigger a real browser Blob
/// download (`<a download>`, Web) for `bytes`.
///
/// - Returns `Ok(Some(path))` when written/downloaded.
/// - Returns `Ok(None)` when the user cancels the dialog.
/// - On headless / unsupported desktop environments where the OS dialog is
///   unavailable, gracefully falls back to writing into `default_export_dir()`.
pub async fn save_bytes_with_dialog(
  suggested_name: &str,
  filter_name: &str,
  exts: &[&str],
  bytes: &[u8],
) -> Result<Option<PathBuf>, String> {
  #[cfg(target_os = "android")]
  {
    let _ = filter_name;
    crate::android::save_document(suggested_name, infer_mime_type(suggested_name, exts), bytes)
      .await
  }
  #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
  {
    use nsh_core::file_dialog::{FileFilter, SaveDialog};
    use nsh_core::prelude::pick_save_path;

    let mut dialog = SaveDialog::new().file_name(suggested_name);
    if !exts.is_empty() {
      dialog = dialog.filter(FileFilter::new(filter_name, exts.iter().copied()));
    }

    match pick_save_path(dialog).await {
      Ok(Some(path)) => {
        if let Some(parent) = path.parent()
          && !parent.as_os_str().is_empty()
        {
          std::fs::create_dir_all(parent).map_err(|e| {
            tf!(
              "创建目录失败 {}：{e}",
              "Could not create folder {}: {e}",
              parent.display()
            )
          })?;
        }
        std::fs::write(&path, bytes).map_err(|e| {
          tf!(
            "写入文件失败 {}：{e}",
            "Could not write file {}: {e}",
            path.display()
          )
        })?;
        Ok(Some(path))
      }
      Ok(None) => Ok(None),
      Err(_unavailable) => {
        let dir = default_export_dir();
        std::fs::create_dir_all(&dir).map_err(|e| {
          tf!(
            "创建导出目录失败 {}：{e}",
            "Could not create export folder {}: {e}",
            dir.display()
          )
        })?;
        let target = dir.join(suggested_name);
        std::fs::write(&target, bytes).map_err(|e| {
          tf!(
            "写入导出文件失败 {}：{e}",
            "Could not write export file {}: {e}",
            target.display()
          )
        })?;
        Ok(Some(target))
      }
    }
  }
  #[cfg(target_arch = "wasm32")]
  {
    let _ = filter_name;
    let mime = infer_mime_type(suggested_name, exts);
    crate::web_runtime::web_download_bytes(suggested_name, mime, bytes)?;
    Ok(Some(PathBuf::from(suggested_name)))
  }
}

/// Cross-platform file picker returning `(filename, bytes)` directly so both
/// Desktop OS dialogs and Web `<input type="file">` share identical import code.
pub async fn pick_import_file_bytes(
  filter_name: &str,
  exts: &[&str],
  multiple: bool,
) -> Result<Vec<PickedImportFile>, String> {
  #[cfg(not(target_arch = "wasm32"))]
  {
    let paths = pick_import_files(filter_name, exts, multiple).await?;
    let mut out = Vec::with_capacity(paths.len());
    for path in paths {
      let bytes = std::fs::read(&path).map_err(|e| {
        tf!(
          "读取文件失败 {}：{e}",
          "Could not read file {}: {e}",
          path.display()
        )
      })?;
      let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("import.md")
        .to_string();
      out.push(PickedImportFile { name, bytes });
    }
    Ok(out)
  }
  #[cfg(target_arch = "wasm32")]
  {
    let _ = filter_name;
    let accept = exts
      .iter()
      .map(|e| format!(".{}", e.trim_start_matches('.')))
      .collect::<Vec<_>>()
      .join(",");
    let picked = crate::web_runtime::web_pick_files(&accept, multiple).await?;
    Ok(
      picked
        .into_iter()
        .map(|(name, bytes)| PickedImportFile { name, bytes })
        .collect(),
    )
  }
}

/// Parse one picked file (`.zip`, `.md`/`.markdown`/`.txt`, or self-contained
/// Mica board `.svg`) into one or more [`ImportedPageSpec`] entries.
pub fn parse_picked_file_bytes(
  filename: &str,
  bytes: &[u8],
  notion_mode: bool,
) -> Result<Vec<ImportedPageSpec>, String> {
  let ext = filename
    .rsplit('.')
    .next()
    .filter(|_| filename.contains('.'))
    .unwrap_or("")
    .to_ascii_lowercase();
  if ext == "zip" {
    return parse_zip_archive_to_pages(bytes, notion_mode);
  }
  let stem = filename
    .rsplit(['/', '\\'])
    .next()
    .unwrap_or(filename)
    .rsplit_once('.')
    .map(|(s, _)| s)
    .unwrap_or(filename)
    .trim();
  let title = if stem.is_empty() {
    t!("导入文档").to_string()
  } else {
    stem.to_string()
  };

  if ext == "svg" {
    if let Some(snap) = mica_board::extract_board_snapshot_from_svg(bytes)
      && let Ok(compact) = serde_json::to_string(&snap)
    {
      let md = format!("```mica-board\n{compact}\n```\n");
      return Ok(vec![ImportedPageSpec {
        view_id: Uuid::new_v4(),
        title: if snap.title.trim().is_empty() {
          title
        } else {
          snap.title
        },
        markdown: md,
        folder_path: Vec::new(),
        assets: Vec::new(),
      }]);
    }
    return Err(t!("该 SVG 不包含可编辑的 Mica 画板元数据").to_string());
  }

  let raw = String::from_utf8(bytes.to_vec()).map_err(|e| {
    tf!(
      "文件不是有效的 UTF-8 编码 {filename}：{e}",
      "The file isn't valid UTF-8 {filename}: {e}"
    )
  })?;
  let stripped = raw.strip_prefix('\u{feff}').unwrap_or(&raw).to_string();
  Ok(vec![ImportedPageSpec {
    view_id: Uuid::new_v4(),
    title,
    markdown: stripped,
    folder_path: Vec::new(),
    assets: Vec::new(),
  }])
}

/// Show a native OS file picker for importing `.md` / `.zip` files.
///
/// Returns `Ok(Vec::new())` if the user cancels.
pub async fn pick_import_files(
  filter_name: &str,
  exts: &[&str],
  multiple: bool,
) -> Result<Vec<PathBuf>, String> {
  #[cfg(not(target_arch = "wasm32"))]
  {
    use nsh_core::file_dialog::{FileFilter, OpenDialog};
    use nsh_core::prelude::pick_paths;

    let mut dialog = OpenDialog::files().multiple(multiple);
    if !exts.is_empty() {
      dialog = dialog.filter(FileFilter::new(filter_name, exts.iter().copied()));
    }
    match pick_paths(dialog).await {
      Ok(Some(paths)) => Ok(paths),
      Ok(None) => Ok(Vec::new()),
      Err(err) => Err(tf!(
        "打开文件选择器失败：{err}",
        "Could not open the file picker: {err}"
      )),
    }
  }
  #[cfg(target_arch = "wasm32")]
  {
    let _ = (filter_name, exts, multiple);
    Err(t!("Web 端暂不支持原生文件选择器").to_string())
  }
}

/// Show a native OS folder picker for importing a Markdown vault directory.
///
/// Returns `Ok(None)` if the user cancels.
pub async fn pick_import_folder() -> Result<Option<PathBuf>, String> {
  #[cfg(not(target_arch = "wasm32"))]
  {
    use nsh_core::file_dialog::OpenDialog;
    use nsh_core::prelude::pick_paths;

    let dialog = OpenDialog::folders().multiple(false);
    match pick_paths(dialog).await {
      Ok(Some(mut paths)) => Ok(paths.drain(..).next()),
      Ok(None) => Ok(None),
      Err(err) => Err(tf!(
        "打开文件夹选择器失败：{err}",
        "Could not open the folder picker: {err}"
      )),
    }
  }
  #[cfg(target_arch = "wasm32")]
  {
    Err(t!("Web 端暂不支持原生文件夹选择器").to_string())
  }
}

// ── Direct Disk Import Helpers (and the save-dialog fallback directory) ───────

#[cfg(not(target_arch = "wasm32"))]
pub fn default_export_dir() -> PathBuf {
  dirs_next::download_dir()
    .or_else(dirs_next::desktop_dir)
    .unwrap_or_else(std::env::temp_dir)
    .join("mica-exports")
}

/// Read a UTF-8 `.md` file from disk on desktop and return
/// `(title_from_filename, markdown_content)`.
pub fn import_markdown_from_path(path: &str) -> Result<(String, String), String> {
  let trimmed = strip_surrounding_quotes(path.trim());
  if trimmed.is_empty() {
    return Err(t!("文件路径不能为空").to_string());
  }

  #[cfg(not(target_arch = "wasm32"))]
  {
    let file_path = Path::new(trimmed);
    if !file_path.exists() {
      return Err(tf!(
        "文件不存在：{}",
        "The file doesn't exist: {}",
        file_path.display()
      ));
    }
    if !file_path.is_file() {
      return Err(tf!(
        "目标不是文件：{}",
        "This isn't a file: {}",
        file_path.display()
      ));
    }
    let bytes = std::fs::read(file_path).map_err(|e| {
      tf!(
        "读取文件失败 {}：{e}",
        "Could not read file {}: {e}",
        file_path.display()
      )
    })?;
    let raw = String::from_utf8(bytes).map_err(|e| {
      tf!(
        "文件不是有效的 UTF-8 编码 {}：{e}",
        "The file isn't valid UTF-8 {}: {e}",
        file_path.display()
      )
    })?;
    let stripped = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let content = match file_path.parent() {
      Some(base_dir) => restore_embedded_boards_in_markdown(stripped, |dest| {
        read_relative_board_svg_from_disk(base_dir, dest)
      }),
      None => stripped.to_string(),
    };
    let title = file_path
      .file_stem()
      .and_then(|s| s.to_str())
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .unwrap_or(t!("导入文档"))
      .to_string();
    Ok((title, content))
  }
  #[cfg(target_arch = "wasm32")]
  {
    let _ = trimmed;
    Err(t!("Web 端暂不支持直接读取本地文件路径").to_string())
  }
}

fn strip_surrounding_quotes(s: &str) -> &str {
  if s.len() >= 2
    && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
  {
    &s[1..s.len() - 1]
  } else {
    s
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[cfg(not(target_arch = "wasm32"))]
  fn temp_test_dir(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!("mica-transfer-{tag}-{}", uuid::Uuid::new_v4()))
  }

  fn sample_view(
    ws_id: Uuid,
    id: Uuid,
    object_id: Uuid,
    parent: Option<Uuid>,
    object_type: &str,
    name: &str,
    position: &str,
  ) -> View {
    let now = Utc::now();
    View {
      id,
      workspace_id: ws_id,
      parent_view_id: parent,
      object_id,
      object_type: object_type.to_string(),
      name: name.to_string(),
      icon: None,
      position: position.to_string(),
      is_deleted: false,
      created_by: Uuid::new_v4(),
      created_at: now,
      updated_at: now,
      state_bytes: None,
      encrypted_meta: None,
    }
  }

  #[test]
  fn filename_sanitization_strips_forbidden_and_traversal() {
    assert_eq!(
      sanitize_filename("  欢迎使用 Mica  ", "untitled"),
      "欢迎使用 Mica"
    );
    assert_eq!(
      sanitize_filename("Project: Q1/Q2 <Draft>*?", "untitled"),
      "Project-Q1-Q2 Draft"
    );
    assert_eq!(
      sanitize_filename("../../etc/passwd", "untitled"),
      "etc-passwd"
    );
    assert_eq!(sanitize_filename("...///...", "untitled"), "untitled");
    assert_eq!(sanitize_filename("CON", "untitled"), "_CON");
    assert_eq!(sanitize_filename("   ", "fallback"), "fallback");
  }

  #[test]
  fn standalone_html_wraps_warm_paper_document_and_escapes_title() {
    let html = wrap_standalone_html("A <B> & \"C\"", "<h1>Hello</h1><p>Body</p>");
    assert!(html.starts_with("<!DOCTYPE html>"));
    assert!(html.contains("<title>A &lt;B&gt; &amp; &quot;C&quot;</title>"));
    assert!(html.contains("background: #FFFFFF;"));
    assert!(html.contains("color: #37352F;"));
    assert!(html.contains("@media print"));
    assert!(html.contains("size: A4;"));
    assert!(html.contains("<h1>Hello</h1><p>Body</p>"));

    let paper = PrintHtmlTheme {
      bg_hex: "#FAF6EE".into(),
      text_hex: "#2B241D".into(),
      accent_hex: "#8C4F16".into(),
      ..PrintHtmlTheme::default()
    };
    let themed = wrap_themed_print_html("Paper", "<p>Hi</p>", &paper, true);
    assert!(themed.contains("background: #FAF6EE;"));
    assert!(themed.contains("window.print()"));
  }

  #[cfg(not(target_arch = "wasm32"))]
  #[test]
  fn markdown_export_and_import_round_trip() {
    let dir = temp_test_dir("md");
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let body = "# 架构记录\n\n纯 Rust 导出与导入测试。\n\n- 条目 1\n- 条目 2\n";
    let stem = sanitize_filename("架构记录: v1/2", "untitled");
    let path = dir.join(format!("{stem}.md"));
    std::fs::write(&path, body).expect("write md fixture");
    let written = path.display().to_string();

    let (title, imported) = import_markdown_from_path(&written).expect("import md");
    assert_eq!(title, "架构记录-v1-2");
    assert_eq!(imported, body);

    // Quoted path & validation cases.
    let quoted = format!("\"{written}\"");
    let (quoted_title, quoted_body) = import_markdown_from_path(&quoted).expect("quoted import");
    assert_eq!(quoted_title, title);
    assert_eq!(quoted_body, body);
    assert!(import_markdown_from_path("   ").is_err());

    // Invalid UTF-8 file should be rejected cleanly.
    let bad_path = dir.join("invalid.md");
    std::fs::write(&bad_path, [0xffu8, 0xfeu8, 0x00u8]).expect("write invalid bytes");
    assert!(import_markdown_from_path(&bad_path.display().to_string()).is_err());

    let _ = std::fs::remove_dir_all(&dir);
  }

  #[test]
  fn workspace_bundle_serializes_every_page() {
    let pages = vec![
      ("首页".to_string(), "# 首页\n\n欢迎".to_string()),
      ("路线图".to_string(), "- M3 完成".to_string()),
    ];
    let raw_json = serialize_workspace_bundle("Mica 本地工作区", &pages).expect("bundle json");
    let parsed: WorkspaceBundle = serde_json::from_str(&raw_json).expect("parse bundle json");
    assert_eq!(parsed.format, WORKSPACE_BUNDLE_FORMAT);
    assert_eq!(parsed.workspace_name, "Mica 本地工作区");
    assert_eq!(parsed.page_count, 2);
    assert_eq!(parsed.pages[0].title, "首页");
    assert_eq!(parsed.pages[1].markdown, "- M3 完成");
  }

  #[test]
  fn mica_zip_backup_and_markdown_zip_round_trip() {
    let ws_id = Uuid::new_v4();
    let folder_id = Uuid::new_v4();
    let doc1_view_id = Uuid::new_v4();
    let doc1_obj_id = Uuid::new_v4();
    let doc2_view_id = Uuid::new_v4();
    let doc2_obj_id = Uuid::new_v4();

    let views = vec![
      sample_view(
        ws_id,
        folder_id,
        folder_id,
        None,
        "folder",
        "产品设计",
        "a0",
      ),
      sample_view(
        ws_id,
        doc1_view_id,
        doc1_obj_id,
        Some(folder_id),
        "page",
        "架构规范",
        "a0",
      ),
      sample_view(ws_id, doc2_view_id, doc2_obj_id, None, "page", "首页", "a1"),
    ];
    let mut docs = HashMap::new();
    docs.insert(
      doc1_obj_id,
      "第一段正文。\n\n- 要点 A\n- 要点 B".to_string(),
    );
    docs.insert(doc2_obj_id, "欢迎使用 Mica 纯 Rust 客户端。".to_string());

    // 1. Full `.mica.zip` backup includes sidecar `.mica.json` + manifest.json + `.md`
    let backup_bytes = build_workspace_zip_bytes(
      "研发工作区",
      &views,
      &docs,
      ArchiveExportFormat::BackupMicaZip,
    )
    .expect("build backup zip");
    let raw_entries = read_zip(&backup_bytes).expect("read backup zip");
    assert!(raw_entries.iter().any(|e| e.name == "manifest.json"));
    assert!(raw_entries.iter().any(|e| e.name.ends_with(".mica.json")));

    let imported_backup =
      parse_zip_archive_to_pages(&backup_bytes, false).expect("import backup zip");
    assert_eq!(imported_backup.len(), 2);
    let nested = imported_backup
      .iter()
      .find(|p| p.title == "架构规范")
      .expect("nested doc");
    assert_eq!(nested.folder_path, vec!["产品设计".to_string()]);
    assert!(nested.markdown.contains("第一段正文"));
    assert!(nested.markdown.contains("要点 A"));
    let root_doc = imported_backup
      .iter()
      .find(|p| p.title == "首页")
      .expect("root doc");
    assert!(root_doc.folder_path.is_empty());
    assert!(root_doc.markdown.contains("欢迎使用 Mica"));

    // 2. Portable Markdown `.zip` omits `.mica.json` sidecars and still round-trips!
    let md_zip_bytes = build_workspace_zip_bytes(
      "研发工作区",
      &views,
      &docs,
      ArchiveExportFormat::MarkdownZip,
    )
    .expect("build md zip");
    let md_entries = read_zip(&md_zip_bytes).expect("read md zip");
    assert!(!md_entries.iter().any(|e| e.name.ends_with(".mica.json")));
    let imported_md = parse_zip_archive_to_pages(&md_zip_bytes, false).expect("import md zip");
    assert_eq!(imported_md.len(), 2);

    // 3. Subtree ZIP export for folder contains only its descendants
    let sub_bytes = build_subtree_zip_bytes(
      folder_id,
      &views,
      &docs,
      ArchiveExportFormat::MarkdownZip,
      "",
    )
    .expect("build subtree zip");
    let imported_sub = parse_zip_archive_to_pages(&sub_bytes, false).expect("import subtree zip");
    assert_eq!(imported_sub.len(), 1);
    assert_eq!(imported_sub[0].title, "架构规范");
    assert!(imported_sub[0].folder_path.is_empty());
  }

  #[cfg(not(target_arch = "wasm32"))]
  #[test]
  fn import_folder_walks_nested_markdown_and_wraps_root() {
    let dir = temp_test_dir("vault");
    let sub = dir.join("项目文档");
    std::fs::create_dir_all(&sub).expect("create sub");
    std::fs::create_dir_all(dir.join(".hidden")).expect("create hidden");
    std::fs::write(dir.join("概览.md"), "总览内容").expect("write root md");
    std::fs::write(sub.join("接口.markdown"), "接口定义").expect("write nested md");
    std::fs::write(dir.join(".hidden").join("secret.md"), "ignored").expect("write hidden md");

    let unwrapped = import_folder_from_disk(&dir, false).expect("import folder unwrapped");
    assert_eq!(unwrapped.len(), 2);
    let nested = unwrapped
      .iter()
      .find(|p| p.title == "接口")
      .expect("nested");
    assert_eq!(nested.folder_path, vec!["项目文档".to_string()]);

    let wrapped = import_folder_from_disk(&dir, true).expect("import folder wrapped");
    assert_eq!(wrapped.len(), 2);
    let root_folder = dir.file_name().unwrap().to_string_lossy().to_string();
    let wrapped_nested = wrapped
      .iter()
      .find(|p| p.title == "接口")
      .expect("wrapped nested");
    assert_eq!(
      wrapped_nested.folder_path,
      vec![root_folder, "项目文档".to_string()]
    );

    let _ = std::fs::remove_dir_all(&dir);
  }

  #[cfg(not(target_arch = "wasm32"))]
  #[test]
  fn portable_markdown_zip_unzipped_folder_and_single_md_roundtrip_embedded_boards() {
    let ws = Uuid::new_v4();
    let folder_id = Uuid::new_v4();
    let doc_id = Uuid::new_v4();
    let now = Utc::now();

    let mut snap = mica_board::BoardSnapshot::template_flowchart();
    snap.title = "部署架构图".into();
    snap.nodes[0].text = "负载均衡 & API".into();
    let original_md = format!(
      "前置说明。\n\n```mica-board\n{}\n```\n",
      snap.to_compact_json()
    );

    let views = vec![
      View {
        id: folder_id,
        workspace_id: ws,
        object_id: folder_id,
        name: "运维".into(),
        object_type: "folder".into(),
        icon: None,
        parent_view_id: None,
        position: "0000000010".into(),
        is_deleted: false,
        created_by: Uuid::nil(),
        created_at: now,
        updated_at: now,
        state_bytes: None,
        encrypted_meta: None,
      },
      View {
        id: Uuid::new_v4(),
        workspace_id: ws,
        object_id: doc_id,
        name: "上线手册".into(),
        object_type: "page".into(),
        icon: None,
        parent_view_id: Some(folder_id),
        position: "0000000010".into(),
        is_deleted: false,
        created_by: Uuid::nil(),
        created_at: now,
        updated_at: now,
        state_bytes: None,
        encrypted_meta: None,
      },
    ];
    let mut docs = HashMap::new();
    docs.insert(doc_id, original_md);

    let extract_first_board = |md: &str| -> mica_board::BoardSnapshot {
      let parsed = parse_markdown(md, &ParseOptions::default());
      let block = parsed
        .blocks
        .iter()
        .find(|b| {
          matches!(b.kind.as_str(), "code_block" | "code")
            && b
              .data
              .get("language")
              .and_then(|v| v.as_str())
              .is_some_and(|l| l.eq_ignore_ascii_case("mica-board"))
        })
        .expect("restored mica-board block");
      mica_board::BoardSnapshot::parse_json(&block.text).expect("valid board json")
    };

    // 1. Export portable Markdown ZIP: emits clean SVG image in markdown + embedded-source SVG in assets/.
    let md_zip = build_workspace_zip_bytes("研发", &views, &docs, ArchiveExportFormat::MarkdownZip)
      .expect("build portable markdown zip");
    let raw_entries = read_zip(&md_zip).expect("read zip");
    assert!(
      raw_entries
        .iter()
        .any(|e| e.name == "assets/部署架构图.svg")
    );
    let exported_md = String::from_utf8(
      raw_entries
        .iter()
        .find(|e| e.name == "运维/上线手册.md")
        .expect("nested md")
        .bytes
        .clone(),
    )
    .unwrap();
    assert!(exported_md.contains("![部署架构图](../assets/部署架构图.svg)"));

    // 2. Re-import ZIP directly -> lossless whiteboard restoration.
    let via_zip = parse_zip_archive_to_pages(&md_zip, false).expect("import md zip");
    assert_eq!(via_zip.len(), 1);
    assert_eq!(extract_first_board(&via_zip[0].markdown), snap);

    // 3. Unzip onto disk and import the whole folder -> lossless whiteboard restoration.
    let dir = temp_test_dir("board-unzipped");
    for entry in &raw_entries {
      let target = dir.join(&entry.name);
      if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).expect("mkdir");
      }
      std::fs::write(&target, &entry.bytes).expect("write unzipped file");
    }
    let via_folder = import_folder_from_disk(&dir, false).expect("import unzipped folder");
    assert_eq!(via_folder.len(), 1);
    assert_eq!(extract_first_board(&via_folder[0].markdown), snap);

    // 4. Import ONE single `.md` file from that unzipped folder -> still resolves `../assets/部署架构图.svg`!
    let single_md_path = dir.join("运维").join("上线手册.md");
    let (single_title, single_body) =
      import_markdown_from_path(&single_md_path.to_string_lossy()).expect("import single md");
    assert_eq!(single_title, "上线手册");
    assert_eq!(extract_first_board(&single_body), snap);

    let _ = std::fs::remove_dir_all(&dir);
  }

  #[test]
  fn infer_mime_type_and_parse_picked_file_bytes_handle_md_and_board_svg() {
    assert_eq!(infer_mime_type("notes.zip", &[]), "application/zip");
    assert_eq!(
      infer_mime_type("doc.md", &[]),
      "text/markdown;charset=utf-8"
    );
    assert_eq!(
      infer_mime_type("diagram.svg", &[]),
      "image/svg+xml;charset=utf-8"
    );
    assert_eq!(
      infer_mime_type("board.mica-board.json", &[]),
      "application/json;charset=utf-8"
    );

    let md_specs =
      parse_picked_file_bytes("hello.md", "\u{feff}# Hi\n\nBody".as_bytes(), false).unwrap();
    assert_eq!(md_specs.len(), 1);
    assert_eq!(md_specs[0].title, "hello");
    assert_eq!(md_specs[0].markdown, "# Hi\n\nBody");

    let snap =
      mica_board::BoardSnapshot::parse_json(&mica_board::starter_board_json("flowchart")).unwrap();
    let svg = mica_board::render_board_svg_with_source(&snap, None);
    let svg_specs = parse_picked_file_bytes("arch.svg", svg.as_bytes(), false).unwrap();
    assert_eq!(svg_specs.len(), 1);
    assert!(svg_specs[0].markdown.contains("```mica-board"));

    // Cloud views have `view.id != view.object_id`; subtree ZIP export must match either.
    let ws = Uuid::new_v4();
    let view_id = Uuid::new_v4();
    let doc_id = Uuid::new_v4();
    assert_ne!(view_id, doc_id);
    let cloud_view = View {
      id: view_id,
      workspace_id: ws,
      parent_view_id: None,
      object_id: doc_id,
      object_type: "document".to_string(),
      name: "Cloud Page".to_string(),
      icon: None,
      position: "0000000010".to_string(),
      is_deleted: false,
      created_by: Uuid::nil(),
      created_at: chrono::Utc::now(),
      updated_at: chrono::Utc::now(),
      state_bytes: None,
      encrypted_meta: None,
    };
    let mut docs = HashMap::new();
    docs.insert(doc_id, "# Cloud Body".to_string());
    let zip_bytes = build_subtree_zip_bytes(
      doc_id,
      &[cloud_view],
      &docs,
      ArchiveExportFormat::MarkdownZip,
      "",
    )
    .expect("export cloud page ZIP by object_id");
    let reimported = parse_zip_archive_to_pages(&zip_bytes, false).unwrap();
    assert_eq!(reimported.len(), 1);
    assert!(reimported[0].markdown.contains("Cloud Body"));
  }

  #[cfg(not(target_arch = "wasm32"))]
  #[test]
  fn import_folder_collects_relative_and_obsidian_images_and_rewrites_cleanly() {
    let dir = std::env::temp_dir().join(format!("mica-img-import-{}", Uuid::new_v4()));
    let assets_dir = dir.join("assets");
    let sub_dir = dir.join("notes");
    std::fs::create_dir_all(&assets_dir).unwrap();
    std::fs::create_dir_all(&sub_dir).unwrap();

    let fake_png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];
    let fake_jpg = vec![0xFF, 0xD8, 0xFF, 0xE0, 5, 6, 7, 8];
    std::fs::write(assets_dir.join("shot.png"), &fake_png).unwrap();
    std::fs::write(assets_dir.join("diagram.jpg"), &fake_jpg).unwrap();
    std::fs::write(
      sub_dir.join("guide.md"),
      "# 安装指南\n\n![截图](../assets/shot.png)\n\n![[diagram.jpg|架构图]]\n\n```md\n![ignore](../assets/shot.png)\n```\n",
    )
    .unwrap();

    let specs = import_folder_from_disk(&dir, true).expect("folder import with images");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(specs.len(), 1);
    assert_eq!(specs[0].assets.len(), 2);
    assert!(
      specs[0]
        .assets
        .iter()
        .any(|a| a.raw_ref == "../assets/shot.png" && a.bytes == fake_png)
    );
    assert!(
      specs[0]
        .assets
        .iter()
        .any(|a| a.raw_ref == "diagram.jpg" && a.bytes == fake_jpg)
    );

    let mut repl = HashMap::new();
    repl.insert(
      "../assets/shot.png".to_string(),
      "https://mica.test/api/workspaces/1/files/a/blob/shot.png".to_string(),
    );
    repl.insert(
      "diagram.jpg".to_string(),
      "https://mica.test/api/workspaces/1/files/b/blob/diagram.jpg".to_string(),
    );
    let rewritten = rewrite_markdown_image_refs(&specs[0].markdown, &repl);
    assert!(
      rewritten.contains("![截图](https://mica.test/api/workspaces/1/files/a/blob/shot.png)")
    );
    assert!(
      rewritten.contains("![架构图](https://mica.test/api/workspaces/1/files/b/blob/diagram.jpg)")
    );
    // Image syntax inside fenced code block MUST remain untouched!
    assert!(rewritten.contains("![ignore](../assets/shot.png)"));

    // Verify E2EE MCEF block injection strips plaintext url and writes file_id + e2ee_file.
    let fid = Uuid::new_v4();
    let (_, meta) = mica_client::E2eeKeyManager::encrypt_file_for_upload(
      Uuid::new_v4(),
      fid,
      &fake_png,
      "shot.png",
      "image/png",
    )
    .unwrap();
    let mut e2ee_map = HashMap::new();
    e2ee_map.insert("../assets/shot.png".to_string(), (fid, meta));
    let doc = build_e2ee_imported_doc(&specs[0].markdown, &e2ee_map);
    let img_block = doc
      .to_blocks()
      .into_iter()
      .find(|b| {
        b.kind == "image"
          && b.data.get("file_id").and_then(|v| v.as_str()) == Some(&fid.to_string())
      })
      .expect("E2EE image block with file_id");
    assert!(img_block.data.get("url").is_none());
    assert!(img_block.data.get("e2ee_file").is_some());
  }

  #[test]
  fn links_between_imported_notes_lead_to_the_new_pages() {
    let file = |name: &str, text: &str| mica_interchange::ZipEntry {
      name: name.into(),
      data: text.as_bytes().to_vec(),
    };
    let zip = build_zip(&[
      file(
        "Notes/Home.md",
        "[[Setup|安装]] ![[shot 1.png]] [x](../Guide/Setup.md) [[None]]",
      ),
      file("Guide/Setup.md", "回到 [[Home]]"),
      file("Notes/shot 1.png", "png"),
    ]);
    let pages = parse_zip_archive_to_pages(&zip, false).unwrap();
    let page = |title: &str| pages.iter().find(|p| p.title == title).unwrap();
    let (home, setup) = (page("Home"), page("Setup"));
    let to_setup = format!("/page/{}", setup.view_id);
    assert!(home.markdown.contains(&format!("[安装]({to_setup})")));
    assert!(home.markdown.contains(&format!("[x]({to_setup})")));
    assert!(home.markdown.contains("None"), "{}", home.markdown);
    assert_eq!(
      setup.markdown,
      format!("回到 [Home](/page/{})", home.view_id)
    );
    let [image] = &home.assets[..] else {
      panic!("{:?}", home.markdown);
    };
    let stored = HashMap::from([(image.raw_ref.clone(), "blob".to_string())]);
    let shown = rewrite_markdown_image_refs(&home.markdown, &stored);
    assert!(shown.contains("(blob)"), "{shown}");
  }
}
