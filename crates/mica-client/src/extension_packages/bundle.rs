use super::{InstalledPackage, MAX_PACKAGE_BYTES, PackageError, Source, current_platform};
use crate::{t, tf};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use mica_plugin_protocol::manifest::{ContributionKind, Manifest, valid_resource_path};
use mica_plugin_protocol::wire::ThemeFile;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const MAX_MANIFEST_BYTES: usize = 128 * 1024;
const MAX_RESOURCES: usize = 256;
const MAX_RESOURCE_BYTES: usize = 8 * 1024 * 1024;

/// Byte payloads in .micaext are never extracted to a filesystem.
#[derive(Serialize, Deserialize)]
struct Envelope {
  manifest: String,
  manifest_sha256: String,
  #[serde(deserialize_with = "unique_resources")]
  resources: BTreeMap<String, Resource>,
}

#[derive(Serialize, Deserialize)]
struct Resource {
  base64: String,
  sha256: String,
}

fn unique_resources<'de, D: serde::Deserializer<'de>>(
  de: D,
) -> Result<BTreeMap<String, Resource>, D::Error> {
  struct Entries;
  impl<'de> serde::de::Visitor<'de> for Entries {
    type Value = BTreeMap<String, Resource>;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
      f.write_str("a map of distinct relative file paths")
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
      let mut values = BTreeMap::new();
      while let Some(key) = map.next_key::<String>()? {
        if values.len() == MAX_RESOURCES || values.contains_key(&key) {
          return Err(serde::de::Error::custom(t!("重复的资源路径或资源过多")));
        }
        values.insert(key, map.next_value()?);
      }
      Ok(values)
    }
  }
  de.deserialize_map(Entries)
}

fn resource_paths(manifest: &Manifest) -> BTreeSet<&str> {
  let mut refs: BTreeSet<&str> = manifest.module.as_deref().into_iter().collect();
  for contribution in &manifest.contributions {
    match &contribution.kind {
      ContributionKind::Theme { path } => {
        refs.insert(path);
      }
      ContributionKind::Command {
        template: Some(path),
        ..
      } => {
        refs.insert(path);
      }
      _ => {}
    }
  }
  refs
}

pub(super) struct Verified {
  pub summary: InstalledPackage,
  pub fences: Vec<String>,
  pub envelope: String,
}

impl Verified {
  pub fn parse(raw: &str, source: Source) -> Result<Self, PackageError> {
    if raw.len() > MAX_PACKAGE_BYTES {
      return Err(t!("扩展包超过 16 MiB").into());
    }
    let envelope: Envelope = serde_json::from_str(raw).map_err(|e| {
      tf!(
        "扩展包 JSON 无效：{e}",
        "The extension's JSON is invalid: {e}"
      )
    })?;
    if envelope.manifest.len() > MAX_MANIFEST_BYTES
      || !envelope
        .manifest_sha256
        .eq_ignore_ascii_case(&crate::sha256_hex(envelope.manifest.as_bytes()))
    {
      return Err(t!("manifest.toml 过大或 SHA-256 不匹配").into());
    }
    let manifest = Manifest::parse(&envelope.manifest).map_err(|e| e.to_string())?;
    let paths = resource_paths(&manifest);
    if !paths
      .iter()
      .copied()
      .eq(envelope.resources.keys().map(String::as_str))
    {
      return Err(t!("扩展包资源与清单引用不一致").into());
    }
    let mut case_folded = BTreeSet::new();
    case_folded.insert("manifest.toml".to_owned());
    let mut decoded = BTreeMap::new();
    for (path, resource) in &envelope.resources {
      if !valid_resource_path(path) || !case_folded.insert(path.to_lowercase()) {
        return Err(tf!(
          "资源路径无效或冲突：{path}",
          "Invalid or conflicting resource path: {path}"
        ));
      }
      if resource.base64.len() > MAX_RESOURCE_BYTES.div_ceil(3) * 4 {
        return Err(tf!(
          "资源超过 8 MiB：{path}",
          "Resource is larger than 8 MiB: {path}"
        ));
      }
      let bytes = STANDARD
        .decode(&resource.base64)
        .map_err(|_| tf!("资源编码无效：{path}", "Invalid resource encoding: {path}"))?;
      if bytes.len() > MAX_RESOURCE_BYTES
        || !crate::sha256_hex(&bytes).eq_ignore_ascii_case(&resource.sha256)
      {
        return Err(tf!(
          "资源过大或 SHA-256 不匹配：{path}",
          "Resource is too large or its SHA-256 doesn't match: {path}"
        ));
      }
      decoded.insert(path, bytes);
    }
    if let Some(path) = &manifest.module
      && !decoded[path].starts_with(b"\0asm\x01\0\0\0")
    {
      return Err(tf!(
        "Wasm 模块文件头无效：{path}",
        "Invalid Wasm module header: {path}"
      ));
    }
    let mut fences = Vec::new();
    for contribution in &manifest.contributions {
      match &contribution.kind {
        ContributionKind::Theme { path } => {
          serde_json::from_slice::<ThemeFile>(&decoded[path])
            .map_err(|e| tf!("主题 {path} 无效：{e}", "Theme {path} is invalid: {e}"))?;
        }
        ContributionKind::Command {
          template: Some(path),
          ..
        } => {
          let source = std::str::from_utf8(&decoded[path])
            .map_err(|_| tf!("模板 {path} 需要 UTF-8", "Template {path} must be UTF-8"))?;
          mica_plugin_protocol::template::Template::parse(source)
            .map_err(|e| tf!("模板 {path}：{e}", "Template {path}: {e}"))?;
        }
        ContributionKind::Renderer { fence } => fences.push(fence.clone()),
        _ => {}
      }
    }
    let contributions = manifest
      .available_on(current_platform())
      .map(|c| c.id.clone())
      .collect();
    let summary = InstalledPackage {
      installation_id: uuid::Uuid::new_v4(),
      id: manifest.id,
      name: manifest.name,
      version: manifest.version.to_string(),
      source,
      publisher: None,
      enabled: false,
      contributions,
    };
    // Persist the validated canonical package so whitespace does not cause spurious changes.
    Ok(Self {
      summary,
      fences,
      envelope: serde_json::to_string(&envelope).map_err(|e| e.to_string())?,
    })
  }
}

pub(super) fn read_resource(raw: &str, path: &str) -> Result<Vec<u8>, String> {
  let envelope: Envelope = serde_json::from_str(raw).map_err(|e| e.to_string())?;
  let entry = envelope.resources.get(path).ok_or(t!("扩展资源不存在"))?;
  STANDARD.decode(&entry.base64).map_err(|e| e.to_string())
}

pub(super) fn read_manifest(raw: &str) -> Result<Manifest, String> {
  #[derive(Deserialize)]
  struct Header {
    manifest: String,
  }
  let header: Header = serde_json::from_str(raw).map_err(|e| e.to_string())?;
  Manifest::parse(&header.manifest).map_err(|e| e.to_string())
}

#[cfg(not(target_arch = "wasm32"))]
fn check_dev_path(path: &std::path::Path) -> Result<(), PackageError> {
  let meta = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
  #[cfg(windows)]
  let linked = {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
  };
  #[cfg(not(windows))]
  let linked = meta.file_type().is_symlink();
  if linked {
    return Err(tf!(
      "开发目录包含链接或重解析点：{}",
      "The development folder contains a link or reparse point: {}",
      path.display()
    ));
  }
  Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn pack_directory(root: &std::path::Path) -> Result<String, PackageError> {
  use std::{fs, io::Read};
  check_dev_path(root)?;
  let root = root.canonicalize().map_err(|e| e.to_string())?;
  let read = |name: &str, limit: usize| -> Result<Vec<u8>, String> {
    let mut leaf = root.clone();
    for part in name.split('/') {
      leaf.push(part);
      check_dev_path(&leaf)?;
    }
    let resolved = leaf
      .canonicalize()
      .map_err(|e| tf!("{name}：{e}", "{name}: {e}"))?;
    if !resolved.starts_with(&root) {
      return Err(tf!(
        "文件超出扩展目录：{name}",
        "The file is outside the extension folder: {name}"
      ));
    }
    let file = fs::File::open(resolved).map_err(|e| e.to_string())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > limit as u64 {
      return Err(tf!(
        "文件过大或不是常规文件：{name}",
        "The file is too large or isn't a regular file: {name}"
      ));
    }
    let mut bytes = Vec::new();
    file
      .take(limit as u64 + 1)
      .read_to_end(&mut bytes)
      .map_err(|e| e.to_string())?;
    if bytes.len() > limit {
      return Err(tf!(
        "文件超限：{name}",
        "The file is over the limit: {name}"
      ));
    }
    Ok(bytes)
  };
  let manifest =
    String::from_utf8(read("manifest.toml", MAX_MANIFEST_BYTES)?).map_err(|e| e.to_string())?;
  let parsed = Manifest::parse(&manifest).map_err(|e| e.to_string())?;
  let mut resources = BTreeMap::new();
  let mut size = manifest.len();
  for path in resource_paths(&parsed) {
    if resources.len() >= MAX_RESOURCES {
      return Err(t!("开发扩展文件过多").into());
    }
    let remaining = (MAX_PACKAGE_BYTES - size) / 4 * 3;
    let bytes = read(path, MAX_RESOURCE_BYTES.min(remaining))?;
    size += bytes.len().div_ceil(3) * 4;
    if size > MAX_PACKAGE_BYTES {
      return Err(t!("扩展包超过 16 MiB").into());
    }
    resources.insert(
      path.to_owned(),
      Resource {
        sha256: crate::sha256_hex(&bytes),
        base64: STANDARD.encode(&bytes),
      },
    );
  }
  let envelope = Envelope {
    manifest_sha256: crate::sha256_hex(manifest.as_bytes()),
    manifest,
    resources,
  };
  serde_json::to_string(&envelope).map_err(|e| e.to_string())
}
