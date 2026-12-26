//! The flat block DTO — a re-export of `mica_md::Block`, the single
//! definition, so the yrs document model and the markdown/REST/interchange
//! model cannot drift apart (they were field-identical mirrors before, with
//! hand-written conversions at every boundary).

pub use mica_md::Block;

/// The `mica://page/<viewId>` targets referenced by a block's link marks.
///
/// The single definition of "what counts as a page link", for BOTH worlds: the
/// cloud derives `document_yrs_base.link_targets` from it and the local store
/// derives `doc_snapshot.link_targets` from it. It lived in api-server first,
/// then app-core; each move was the same discovery — a copy on the other side is
/// a second answer to a question that must have one, and the two indexes would
/// disagree about what a backlink is.
pub fn page_link_targets(data: &serde_json::Value) -> Vec<String> {
  const SCHEME: &str = "mica://page/";
  let Some(marks) = data.get("marks").and_then(|m| m.as_array()) else {
    return Vec::new();
  };
  marks
    .iter()
    .filter_map(|mark| {
      mark
        .get("href")
        .and_then(|h| h.as_str())
        .and_then(|href| href.strip_prefix(SCHEME))
        .map(str::to_string)
    })
    .collect()
}

/// The stored file a block shows: its `file_id`, or the file its address links to.
/// Images that went through Markdown (a paste, an import, an agent) can carry
/// nothing but the address.
pub fn block_file_id(data: &serde_json::Value) -> Option<&str> {
  let text = |key: &str| data.get(key).and_then(|v| v.as_str());
  text("file_id")
    .filter(|id| !id.is_empty())
    .or_else(|| text("url").and_then(blob_url_file_id))
    .or_else(|| text("src").and_then(blob_url_file_id))
}

/// `…/api/workspaces/{workspace}/files/{file}/blob[/{name}]` -> `{file}`.
pub(crate) fn blob_url_file_id(url: &str) -> Option<&str> {
  let (_, path) = url.split_once("/api/workspaces/")?;
  let mut parts = path.split(['/', '?', '#']);
  let is_uuid = |s: &&str| s.len() == 36 && s.bytes().all(|b| b == b'-' || b.is_ascii_hexdigit());
  parts.next().filter(is_uuid)?;
  let ("files", file, "blob") = (parts.next()?, parts.next()?, parts.next()?) else {
    return None;
  };
  Some(file).filter(is_uuid)
}

#[cfg(test)]
mod file_id_tests {
  use super::*;
  use serde_json::json;

  #[test]
  fn an_image_names_its_file_by_id_or_by_address() {
    let ws = "0f9d3c1e-6a52-4b7e-9f10-2d3c4b5a6978";
    let file = "7b1e2a34-90cd-4ef1-8a2b-3c4d5e6f7081";
    let url = format!("https://mica.test/api/workspaces/{ws}/files/{file}/blob");
    assert_eq!(
      block_file_id(&json!({ "file_id": "f1", "url": url })),
      Some("f1")
    );
    for url in [
      url.clone(),
      format!("{url}/a%20b.png"),
      format!("{url}?v=1"),
    ] {
      assert_eq!(block_file_id(&json!({ "url": url })), Some(file), "{url}");
    }
    for url in [
      "https://x.test/a.png".to_string(),
      format!("https://x.test/api/workspaces/{ws}/files/{file}"),
      format!("https://x.test/api/workspaces/{ws}/files/nope/blob"),
    ] {
      assert_eq!(block_file_id(&json!({ "url": url })), None, "{url}");
    }
  }
}
