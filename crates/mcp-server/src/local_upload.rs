//! Local image file upload for `mica_add_image(file_path=...)`.
//!
//! Runs the server's existing content-addressed presign → PUT → complete flow:
//! identical bytes deduplicate automatically via `existing` without re-uploading.

use std::path::Path;

use rmcp::ErrorData as McpError;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::MicaMcp;

/// Match the API server's default max image upload cap (25 MiB).
pub(crate) const MAX_LOCAL_IMAGE_BYTES: usize = 25 * 1024 * 1024;

/// Detect an image MIME type from file magic bytes first, falling back to the
/// filename extension for text-based formats such as SVG.
pub(crate) fn detect_image_mime(bytes: &[u8], file_name: &str) -> Option<&'static str> {
  if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
    return Some("image/png");
  }
  if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
    return Some("image/jpeg");
  }
  if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
    return Some("image/gif");
  }
  if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
    return Some("image/webp");
  }
  if bytes.starts_with(b"BM") {
    return Some("image/bmp");
  }
  if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
    let brand = &bytes[8..12];
    if brand == b"avif" || brand == b"avis" {
      return Some("image/avif");
    }
  }
  let ext = Path::new(file_name)
    .extension()
    .and_then(|e| e.to_str())
    .map(str::to_ascii_lowercase);
  match ext.as_deref() {
    Some("svg") => Some("image/svg+xml"),
    Some("png") => Some("image/png"),
    Some("jpg") | Some("jpeg") => Some("image/jpeg"),
    Some("gif") => Some("image/gif"),
    Some("webp") => Some("image/webp"),
    Some("avif") => Some("image/avif"),
    Some("bmp") => Some("image/bmp"),
    _ => None,
  }
}

impl MicaMcp {
  pub(crate) async fn upload_local_image(
    &self,
    workspace_id: Uuid,
    raw_path: &str,
  ) -> Result<Value, McpError> {
    if !self.allow_local_files {
      return Err(McpError::invalid_params(
        "local file_path uploads are disabled on remote HTTP MCP; pass a public image url instead"
          .to_string(),
        None,
      ));
    }
    let path = Path::new(raw_path.trim());
    if !path.exists() {
      return Err(McpError::invalid_params(
        format!("local image file does not exist: {}", path.display()),
        None,
      ));
    }
    let meta = tokio::fs::metadata(path).await.map_err(|e| {
      McpError::invalid_params(format!("cannot stat {}: {e}", path.display()), None)
    })?;
    if !meta.is_file() {
      return Err(McpError::invalid_params(
        format!("not a regular file: {}", path.display()),
        None,
      ));
    }
    if meta.len() == 0 {
      return Err(McpError::invalid_params(
        format!("local image file is empty: {}", path.display()),
        None,
      ));
    }
    if meta.len() as usize > MAX_LOCAL_IMAGE_BYTES {
      return Err(McpError::invalid_params(
        format!(
          "local image is {} bytes — exceeds {MAX_LOCAL_IMAGE_BYTES}-byte limit",
          meta.len()
        ),
        None,
      ));
    }

    let bytes = tokio::fs::read(path).await.map_err(|e| {
      McpError::internal_error(format!("failed reading {}: {e}", path.display()), None)
    })?;
    if bytes.is_empty() || bytes.len() > MAX_LOCAL_IMAGE_BYTES {
      return Err(McpError::invalid_params(
        format!(
          "local image size {} bytes is outside allowed bounds (1..={MAX_LOCAL_IMAGE_BYTES})",
          bytes.len()
        ),
        None,
      ));
    }

    let file_name = path
      .file_name()
      .and_then(|n| n.to_str())
      .filter(|n| !n.trim().is_empty())
      .unwrap_or("image.png")
      .to_string();
    let mime_type = detect_image_mime(&bytes, &file_name).ok_or_else(|| {
      McpError::invalid_params(
        format!(
          "unsupported image format for {file_name:?}; expected PNG, JPEG, GIF, WebP, SVG, AVIF, or BMP"
        ),
        None,
      )
    })?;

    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let content_hash: String = hasher
      .finalize()
      .iter()
      .map(|b| format!("{b:02x}"))
      .collect();
    let byte_size = bytes.len() as i64;

    let presign = self
      .post(
        &format!("/api/workspaces/{workspace_id}/files/presign"),
        json!({
          "file_name": file_name,
          "mime_type": mime_type,
          "byte_size": byte_size,
          "content_hash": content_hash,
        }),
      )
      .await?;

    // Content-addressed dedup hit: bytes are already stored, skip PUT + complete.
    if let Some(existing) = presign.get("existing").filter(|v| !v.is_null()) {
      return Ok(existing.clone());
    }

    let object_key = presign
      .get("object_key")
      .and_then(Value::as_str)
      .ok_or_else(|| {
        McpError::internal_error("Mica presign response missing object_key".to_string(), None)
      })?;
    let upload = presign.get("upload").ok_or_else(|| {
      McpError::internal_error(
        "Mica presign response missing both `existing` and `upload`".to_string(),
        None,
      )
    })?;
    let upload_url = upload
      .get("upload_url")
      .and_then(Value::as_str)
      .ok_or_else(|| {
        McpError::internal_error("Mica presign response missing upload_url".to_string(), None)
      })?;
    let content_type = upload
      .get("content_type")
      .and_then(Value::as_str)
      .unwrap_or(mime_type);
    let if_none_match = upload
      .get("if_none_match")
      .and_then(Value::as_str)
      .unwrap_or("*");
    let checksum_sha256 = upload
      .get("checksum_sha256")
      .and_then(Value::as_str)
      .unwrap_or("");

    let mut put = self
      .http
      .put(upload_url)
      .header(reqwest::header::CONTENT_TYPE, content_type)
      .header(reqwest::header::IF_NONE_MATCH, if_none_match)
      .body(bytes);
    if !checksum_sha256.is_empty() {
      put = put.header("x-amz-checksum-sha256", checksum_sha256);
    }
    let put_resp = put
      .send()
      .await
      .map_err(|e| McpError::internal_error(format!("Mica presigned PUT failed: {e}"), None))?;
    let put_status = put_resp.status();
    if !put_status.is_success() && put_status != reqwest::StatusCode::PRECONDITION_FAILED {
      let body = put_resp.text().await.unwrap_or_default();
      let snippet: String = body.chars().take(300).collect();
      return Err(McpError::internal_error(
        format!("Mica presigned PUT {put_status}: {snippet}"),
        None,
      ));
    }

    self
      .post(
        &format!("/api/workspaces/{workspace_id}/files/complete"),
        json!({
          "object_key": object_key,
          "file_name": file_name,
          "mime_type": mime_type,
          "byte_size": byte_size,
        }),
      )
      .await
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn detects_png_jpeg_webp_gif_and_svg() {
    assert_eq!(
      detect_image_mime(b"\x89PNG\r\n\x1a\nxxxx", "a.bin"),
      Some("image/png")
    );
    assert_eq!(
      detect_image_mime(&[0xFF, 0xD8, 0xFF, 0xE0], "photo"),
      Some("image/jpeg")
    );
    assert_eq!(
      detect_image_mime(b"RIFF\x00\x00\x00\x00WEBPVP8 ", "pic"),
      Some("image/webp")
    );
    assert_eq!(detect_image_mime(b"GIF89a...", "anim"), Some("image/gif"));
    assert_eq!(
      detect_image_mime(b"<svg></svg>", "diagram.svg"),
      Some("image/svg+xml")
    );
    assert_eq!(detect_image_mime(b"hello world", "notes.txt"), None);
  }
}
