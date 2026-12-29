//! Version history of plaintext cloud pages, kept by the server. Encrypted pages
//! have their own endpoints (`e2ee_net`), local pages their own table (`storage`).

use chrono::{DateTime, Utc};
use mica_md::DocumentSnapshotPayload;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::{
  doc_markdown::markdown_from_blocks,
  net::{API_TIMEOUT_SECS, CloudConnector},
};

/// One row of the timeline; no `label` means an automatic snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CloudVersion {
  pub id: Uuid,
  pub label: Option<String>,
  pub created_at: DateTime<Utc>,
}

fn parse_versions(raw: &str) -> Result<Vec<CloudVersion>, String> {
  #[derive(Deserialize)]
  struct History {
    versions: Vec<CloudVersion>,
  }
  serde_json::from_str::<History>(raw)
    .map(|h| h.versions)
    .map_err(|e| format!("invalid history response: {e}"))
}

fn parse_version_markdown(raw: &str) -> Result<String, String> {
  #[derive(Deserialize)]
  struct Preview {
    payload: DocumentSnapshotPayload,
  }
  serde_json::from_str::<Preview>(raw)
    .map(|p| markdown_from_blocks(&p.payload.root_block_id, p.payload.blocks))
    .map_err(|e| format!("invalid version response: {e}"))
}

impl CloudConnector {
  /// Newest first (`GET .../documents/{doc}/history`).
  pub async fn list_versions(&self, ws: Uuid, doc: Uuid) -> Result<Vec<CloudVersion>, String> {
    let path = format!("/api/workspaces/{ws}/documents/{doc}/history");
    parse_versions(&self.authed_get(&path, API_TIMEOUT_SECS).await?)
  }

  /// Content of one version (`GET .../documents/{doc}/versions/{id}`).
  pub async fn fetch_version_markdown(
    &self,
    ws: Uuid,
    doc: Uuid,
    version: Uuid,
  ) -> Result<String, String> {
    let path = format!("/api/workspaces/{ws}/documents/{doc}/versions/{version}");
    parse_version_markdown(&self.authed_get(&path, API_TIMEOUT_SECS).await?)
  }

  /// Pin the page as the server holds it now (`POST .../documents/{doc}/versions`).
  pub async fn create_version(&self, ws: Uuid, doc: Uuid, name: &str) -> Result<(), String> {
    let path = format!("/api/workspaces/{ws}/documents/{doc}/versions");
    self
      .authed_post_json(&path, &json!({ "name": name }), API_TIMEOUT_SECS)
      .await
      .map(drop)
  }

  /// Bring a version back as a new edit that every open editor receives
  /// (`POST .../documents/{doc}/restore`).
  pub async fn restore_version(&self, ws: Uuid, doc: Uuid, version: Uuid) -> Result<(), String> {
    let path = format!("/api/workspaces/{ws}/documents/{doc}/restore");
    self
      .authed_post_json(&path, &json!({ "version_id": version }), API_TIMEOUT_SECS)
      .await
      .map(drop)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn timeline_and_preview_responses_decode() {
    let raw = r#"{"versions":[
      {"id":"00000000-0000-0000-0000-000000000001","document_id":"00000000-0000-0000-0000-000000000009",
       "rid":4,"label":"v1","created_by":null,"created_at":"2026-12-29T03:38:39.457Z"},
      {"id":"00000000-0000-0000-0000-000000000002","document_id":"00000000-0000-0000-0000-000000000009",
       "rid":3,"label":null,"created_by":null,"created_at":"2026-12-29T03:30:00Z"}]}"#;
    let rows = parse_versions(raw).unwrap();
    assert_eq!(rows[0].label.as_deref(), Some("v1"));
    assert_eq!(rows[1].label, None);

    let raw = r#"{"payload":{"schema_version":1,"root_block_id":"root","blocks":[
      {"id":"root","type":"page","text":"","data":{"front_matter":"status: done"},"children":["a"]},
      {"id":"a","type":"heading","text":"Hi","data":{"level":2},"children":[]}]}}"#;
    assert_eq!(
      parse_version_markdown(raw).unwrap(),
      "---\nstatus: done\n---\n## Hi"
    );
    assert!(parse_version_markdown("{}").is_err());
  }
}
