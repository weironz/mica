//! Device-local extension packages. Package bytes and registration are committed together.
pub mod access;
mod bundle;
pub mod catalog;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod catalog_tests;
mod declared_settings;
#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(target_arch = "wasm32")]
mod web;

use crate::t;
use mica_plugin_protocol::manifest::{Manifest, Platform};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[cfg(not(target_arch = "wasm32"))]
use native::Backend;
#[cfg(target_arch = "wasm32")]
use web::Backend;

pub type PackageError = String;
pub const MAX_PACKAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_REGISTRY_BYTES: usize = 64 * 1024 * 1024;
const MAX_SETTINGS_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
  LocalPackage,
  DevelopmentDirectory,
  Catalog,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledPackage {
  /// Opaque installation identity for consent dialogs. Old device records use nil until replaced.
  #[serde(default)]
  pub installation_id: uuid::Uuid,
  pub id: String,
  pub name: String,
  pub version: String,
  pub enabled: bool,
  pub source: Source,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub publisher: Option<String>,
  /// IDs offered by the package on this host platform.
  pub contributions: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Record {
  summary: InstalledPackage,
  fences: Vec<String>,
  envelope: String,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  grants: Vec<access::StoredGrant>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  provenance: Option<catalog::Provenance>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  previous: Option<Box<Record>>,
}

#[derive(Default, Serialize, Deserialize)]
struct Registry {
  packages: BTreeMap<String, Record>,
  settings: BTreeMap<String, serde_json::Value>,
  #[serde(default)]
  executables_disabled: bool,
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  creations: BTreeMap<uuid::Uuid, access::creation::PendingCreation>,
}

impl Registry {
  fn encode(&self) -> Result<String, String> {
    self.encode_with_limit(MAX_REGISTRY_BYTES)
  }

  fn encode_with_limit(&self, limit: usize) -> Result<String, String> {
    // Include settings retained for uninstalled IDs, metadata and JSON escaping.
    let json = serde_json::to_string(self).map_err(|e| e.to_string())?;
    if json.len() > limit {
      return Err(t!("设备扩展存储配额已满").into());
    }
    Ok(json)
  }

  fn install(&mut self, verified: bundle::Verified) -> Result<InstalledPackage, String> {
    let mut summary = verified.summary;
    if self
      .packages
      .get(&summary.id)
      .is_some_and(|old| old.provenance.is_some())
    {
      return Err(t!("精选扩展只能由已验证的同一发布者更新").into());
    }
    if self.packages.iter().any(|(id, entry)| {
      id != &summary.id && entry.fences.iter().any(|f| verified.fences.contains(f))
    }) {
      return Err(t!("另一个已安装扩展已注册同一围栏").into());
    }
    if let Some(old) = self.packages.get(&summary.id)
      && old.summary.source == summary.source
      && old.envelope == verified.envelope
    {
      return Ok(old.summary.clone());
    }
    summary.enabled = false;
    self.packages.insert(
      summary.id.clone(),
      Record {
        summary: summary.clone(),
        fences: verified.fences,
        envelope: verified.envelope,
        grants: Vec::new(),
        provenance: None,
        previous: None,
      },
    );
    Ok(summary)
  }

  fn active(&self, id: &str) -> Result<&Record, String> {
    self
      .packages
      .get(id)
      .filter(|r| r.summary.enabled)
      .ok_or_else(|| t!("扩展未启用或已卸载").into())
  }
}

pub fn current_platform() -> Platform {
  if cfg!(target_arch = "wasm32") {
    Platform::Web
  } else if cfg!(target_os = "windows") {
    Platform::Windows
  } else if cfg!(target_os = "android") {
    Platform::Android
  } else if cfg!(target_os = "macos") {
    Platform::Macos
  } else {
    Platform::Linux
  }
}

#[derive(Clone)]
pub struct PackageStore {
  backend: Backend,
}

impl PackageStore {
  pub async fn open() -> Result<Self, PackageError> {
    Ok(Self {
      backend: Backend::open().await?,
    })
  }

  /// Open the extension registry inside the supplied private application directory.
  #[cfg(not(target_arch = "wasm32"))]
  pub async fn open_at(root: &std::path::Path) -> Result<Self, PackageError> {
    let root = root.to_owned();
    Ok(Self {
      backend: crate::net::run_blocking(move || Backend::open_at(&root)).await?,
    })
  }

  pub async fn list(&self) -> Result<Vec<InstalledPackage>, PackageError> {
    self
      .backend
      .transact(false, |reg| {
        Ok(reg.packages.values().map(|p| p.summary.clone()).collect())
      })
      .await
  }

  pub async fn install(&self, raw: &str) -> Result<InstalledPackage, PackageError> {
    self.install_source(raw, Source::LocalPackage).await
  }

  /// Load a developer-owned directory as a snapshot. Editing files requires explicit reloading.
  #[cfg(not(target_arch = "wasm32"))]
  pub async fn install_directory(
    &self,
    path: &std::path::Path,
  ) -> Result<InstalledPackage, PackageError> {
    let path = path.to_owned();
    let raw = crate::net::run_blocking(move || bundle::pack_directory(&path)).await?;
    self
      .install_source(&raw, Source::DevelopmentDirectory)
      .await
  }

  async fn install_source(
    &self,
    raw: &str,
    source: Source,
  ) -> Result<InstalledPackage, PackageError> {
    if raw.len() > MAX_PACKAGE_BYTES {
      return Err(t!("扩展包超过 16 MiB").into());
    }
    let raw = raw.to_owned();
    let package = crate::net::run_blocking(move || bundle::Verified::parse(&raw, source)).await?;
    self
      .backend
      .transact(true, move |r| r.install(package))
      .await
  }

  pub async fn set_enabled(&self, id: &str, enabled: bool) -> Result<(), PackageError> {
    let id = id.to_owned();
    self
      .backend
      .transact(true, move |r| {
        let record = r.packages.get_mut(&id).ok_or(t!("扩展不存在"))?;
        if record.summary.enabled != enabled {
          for grant in &mut record.grants {
            grant.invalidate_calls();
          }
        }
        record.summary.enabled = enabled;
        Ok(())
      })
      .await
  }

  pub async fn uninstall(&self, id: &str, clear_settings: bool) -> Result<(), PackageError> {
    let id = id.to_owned();
    self
      .backend
      .transact(true, move |r| {
        if clear_settings {
          r.settings.remove(&id);
        }
        r.creations.retain(|_, intent| intent.package != id);
        r.packages.remove(&id);
        Ok(())
      })
      .await
  }

  pub async fn settings(&self, id: &str) -> Result<serde_json::Value, PackageError> {
    let id = id.to_owned();
    self
      .backend
      .transact(false, move |r| {
        if !r.packages.contains_key(&id) {
          return Err(t!("扩展不存在").into());
        }
        Ok(
          r.settings
            .get(&id)
            .cloned()
            .unwrap_or(serde_json::Value::Null),
        )
      })
      .await
  }

  pub async fn set_settings(&self, id: &str, value: serde_json::Value) -> Result<(), PackageError> {
    let id = id.to_owned();
    if serde_json::to_vec(&value).map_err(|e| e.to_string())?.len() > MAX_SETTINGS_BYTES {
      return Err(t!("扩展配置超过 64 KiB").into());
    }
    self
      .backend
      .transact(true, move |r| {
        if !r.packages.contains_key(&id) {
          return Err(t!("扩展不存在").into());
        }
        r.settings.insert(id, value);
        Ok(())
      })
      .await
  }

  pub async fn active_manifest(&self, id: &str) -> Result<Manifest, PackageError> {
    let id = id.to_owned();
    self
      .backend
      .transact(false, move |r| {
        bundle::read_manifest(&r.active(&id)?.envelope)
      })
      .await
  }

  pub async fn resource(&self, id: &str, path: &str) -> Result<Vec<u8>, PackageError> {
    let id = id.to_owned();
    let path = path.to_owned();
    self
      .backend
      .transact(false, move |r| {
        bundle::read_resource(&r.active(&id)?.envelope, &path)
      })
      .await
  }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod access_tests;
