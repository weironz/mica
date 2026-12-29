//! Bundled offline catalog. The catalog key authenticates publisher identity;
//! each publisher signs its package digest. Only verified releases are actionable.
use super::{InstalledPackage, PackageStore, Record, Registry, Source, bundle, current_platform};
use crate::{t, tf};
use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, VerifyingKey};
use mica_plugin_protocol::manifest::{Manifest, Platform};
use serde::{Deserialize, Serialize};
use std::{
  collections::{BTreeMap, BTreeSet},
  sync::Arc,
};
use uuid::Uuid;

const MAX_CATALOG: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Provenance {
  publisher: String,
  public_key: String,
  sha256: String,
  signature: String,
}
#[derive(Deserialize)]
struct SignedIndex {
  payload: String,
  signature: String,
}
#[derive(Deserialize)]
struct Index {
  version: u32,
  releases: Vec<Release>,
}
#[derive(Clone, Deserialize)]
struct Release {
  #[serde(flatten)]
  publisher: Provenance,
  package: String,
}

pub(super) fn verify(key: &str, signature: &str, domain: &[u8], value: &str) -> Result<(), String> {
  let public: [u8; 32] = STANDARD
    .decode(key)
    .map_err(|_| t!("签名公钥编码无效"))?
    .try_into()
    .map_err(|_| t!("签名公钥长度无效"))?;
  let key = VerifyingKey::from_bytes(&public).map_err(|_| t!("签名公钥无效"))?;
  let signature_bytes = STANDARD.decode(signature).map_err(|_| t!("签名编码无效"))?;
  let signature =
    Signature::try_from(signature_bytes.as_slice()).map_err(|_| t!("签名长度无效"))?;
  let mut bytes = Vec::with_capacity(domain.len() + value.len());
  bytes.extend_from_slice(domain);
  bytes.extend_from_slice(value.as_bytes());
  key
    .verify_strict(&bytes, &signature)
    .map_err(|_| t!("签名验证失败").to_string())
}

impl Provenance {
  fn check(&self, raw: &str) -> Result<(), String> {
    if self.publisher.trim().is_empty() || self.publisher.len() > 128 {
      return Err(t!("发布者标识无效").into());
    }
    if self.sha256 != crate::sha256_hex(raw.as_bytes()) {
      return Err(t!("扩展包 SHA-256 不匹配").into());
    }
    verify(
      &self.public_key,
      &self.signature,
      b"mica-package-v1\0",
      &self.sha256,
    )
  }
  fn same_author(&self, other: &Self) -> bool {
    self.public_key == other.public_key && self.publisher == other.publisher
  }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogEntry {
  pub id: String,
  pub name: String,
  pub version: String,
  pub publisher: String,
  pub platforms: Vec<Platform>,
  pub permissions: Vec<String>,
}
#[derive(Clone)]
pub struct Catalog {
  pub channel: &'static str,
  items: Arc<BTreeMap<String, (CatalogEntry, Release)>>,
}

fn capabilities(manifest: &Manifest) -> BTreeSet<String> {
  use mica_plugin_protocol::manifest::ContributionKind;
  let mut result = BTreeSet::new();
  for contribution in manifest.available_on(current_platform()) {
    let dynamic = matches!(
      contribution.kind,
      ContributionKind::View { .. }
        | ContributionKind::Renderer { .. }
        | ContributionKind::Command { template: None, .. }
    );
    if dynamic {
      result.insert(format!("{} · wasm", contribution.id));
    }
    for permission in &contribution.permissions {
      result.insert(format!("{} · {}", contribution.id, permission.as_str()));
    }
  }
  result
}

impl Catalog {
  pub async fn bundled() -> Result<Self, String> {
    static BUNDLED: std::sync::OnceLock<Result<Catalog, String>> = std::sync::OnceLock::new();
    crate::net::run_blocking(|| {
      BUNDLED
        .get_or_init(|| {
          Self::from_signed(
            include_str!(concat!(env!("OUT_DIR"), "/extension-catalog.json")),
            env!("MICA_BUNDLED_CATALOG_KEY"),
            env!("MICA_BUNDLED_CATALOG_CHANNEL"),
          )
        })
        .clone()
    })
    .await
  }
  pub(super) fn from_signed(raw: &str, key: &str, channel: &'static str) -> Result<Self, String> {
    if raw.len() > MAX_CATALOG {
      return Err(t!("精选目录过大").into());
    }
    let signed: SignedIndex =
      serde_json::from_str(raw).map_err(|e| tf!("精选目录：{e}", "Featured catalog: {e}"))?;
    verify(
      key,
      &signed.signature,
      b"mica-catalog-v1\0",
      &signed.payload,
    )?;
    let index: Index = serde_json::from_str(&signed.payload)
      .map_err(|e| tf!("精选目录：{e}", "Featured catalog: {e}"))?;
    if index.version != 1 || index.releases.len() > 128 {
      return Err(t!("精选目录版本或条目数无效").into());
    }
    let mut items = BTreeMap::new();
    for release in index.releases {
      if release.package.len() > super::MAX_PACKAGE_BYTES {
        return Err(t!("目录扩展包过大").into());
      }
      release.publisher.check(&release.package)?;
      let manifest = bundle::read_manifest(&release.package)?;
      let platforms = [
        Platform::Windows,
        Platform::Macos,
        Platform::Linux,
        Platform::Android,
        Platform::Web,
      ]
      .into_iter()
      .filter(|p| manifest.available_on(*p).next().is_some())
      .collect();
      let entry = CatalogEntry {
        id: manifest.id.clone(),
        name: manifest.name.clone(),
        version: manifest.version.to_string(),
        publisher: release.publisher.publisher.clone(),
        platforms,
        permissions: capabilities(&manifest).into_iter().collect(),
      };
      if items.insert(manifest.id, (entry, release)).is_some() {
        return Err(t!("精选目录包含重复扩展 ID").into());
      }
    }
    Ok(Self {
      items: Arc::new(items),
      channel,
    })
  }
  pub fn entries(&self) -> impl Iterator<Item = &CatalogEntry> {
    self.items.values().map(|(entry, _)| entry)
  }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdatePlan {
  pub entry: CatalogEntry,
  pub previous_version: Option<String>,
  pub added: Vec<String>,
  expected: Option<Uuid>,
  digest: String,
}
impl Catalog {
  fn plan(&self, reg: &Registry, id: &str) -> Result<UpdatePlan, String> {
    let (entry, release) = self.items.get(id).ok_or(t!("目录中没有此扩展"))?;
    if !entry.platforms.contains(&current_platform()) {
      return Err(t!("扩展在当前平台没有可用贡献").into());
    }
    let mut plan = UpdatePlan {
      entry: entry.clone(),
      previous_version: None,
      added: vec![],
      expected: None,
      digest: release.publisher.sha256.clone(),
    };
    if let Some(old) = reg.packages.get(id) {
      let old_author = old
        .provenance
        .as_ref()
        .ok_or(t!("同名本地扩展已安装，请先卸载以切换来源"))?;
      if !old_author.same_author(&release.publisher) {
        return Err(t!("发布身份已改变，继续使用当前版本").into());
      }
      let before = bundle::read_manifest(&old.envelope)?;
      let after = bundle::read_manifest(&release.package)?;
      if !after.version.cmp_precedence(&before.version).is_gt() {
        return Err(t!("已安装同版本或更新版本").into());
      }
      plan.added = capabilities(&after)
        .difference(&capabilities(&before))
        .cloned()
        .collect();
      plan.expected = Some(old.summary.installation_id);
      plan.previous_version = Some(old.summary.version.clone());
    }
    Ok(plan)
  }
  pub async fn preview(&self, store: &PackageStore, id: &str) -> Result<UpdatePlan, String> {
    let catalog = self.clone();
    let id = id.to_owned();
    store
      .backend
      .transact(false, move |reg| catalog.plan(reg, &id))
      .await
  }
  pub async fn apply(
    &self,
    store: &PackageStore,
    plan: &UpdatePlan,
    allow_expansion: bool,
  ) -> Result<InstalledPackage, String> {
    let catalog = self.clone();
    let plan = plan.clone();
    let (_, release) = catalog
      .items
      .get(&plan.entry.id)
      .ok_or(t!("精选目录条目已改变"))?;
    let release = release.clone();
    let (mut verified, manifest) = crate::net::run_blocking(move || {
      release.publisher.check(&release.package)?;
      let verified = bundle::Verified::parse(&release.package, Source::Catalog)?;
      let manifest = bundle::read_manifest(&release.package)?;
      #[cfg(target_os = "windows")]
      if let Some(path) = &manifest.module {
        super::access::guest::validate_release_module(&bundle::read_resource(
          &release.package,
          path,
        )?)?;
      }
      Ok::<_, String>((verified, manifest))
    })
    .await?;
    store
      .backend
      .transact(true, move |reg| {
        if catalog.plan(reg, &plan.entry.id)? != plan {
          return Err(t!("更新预览已过期，请重新打开").into());
        }
        if !plan.added.is_empty() && !allow_expansion {
          return Err(t!("更新增加了权限或可执行贡献，已保留原版本").into());
        }
        let (_, release) = &catalog.items[&plan.entry.id];
        verified.envelope = release.package.clone();
        let previous = reg.packages.remove(&plan.entry.id);
        reg.install(verified)?;
        let active = reg
          .packages
          .get_mut(&plan.entry.id)
          .ok_or(t!("扩展安装记录缺失"))?;
        active.provenance = Some(release.publisher.clone());
        active.summary.publisher = Some(release.publisher.publisher.clone());
        if let Some(mut old) = previous {
          active.summary.enabled = old.summary.enabled;
          active.grants = std::mem::take(&mut old.grants);
          active.grants.retain(|g| g.still_declared(&manifest));
          active.grants.iter_mut().for_each(|g| g.invalidate_calls());
          old.previous = None;
          active.previous = Some(Box::new(old));
        }
        Ok(active.summary.clone())
      })
      .await
  }
}

impl PackageStore {
  pub async fn available_rollbacks(&self) -> Result<Vec<(InstalledPackage, String)>, String> {
    self
      .backend
      .transact(false, |r| {
        Ok(
          r.packages
            .values()
            .filter_map(|p| {
              p.previous
                .as_deref()
                .map(|old| (p.summary.clone(), old.summary.version.clone()))
            })
            .collect(),
        )
      })
      .await
  }
  pub async fn previous_version(&self, id: &str) -> Result<Option<String>, String> {
    let id = id.to_owned();
    self
      .backend
      .transact(false, move |r| {
        Ok(
          r.packages
            .get(&id)
            .and_then(|p| p.previous.as_deref())
            .map(|p| p.summary.version.clone()),
        )
      })
      .await
  }
  pub async fn rollback_release(
    &self,
    installed: &InstalledPackage,
  ) -> Result<InstalledPackage, String> {
    let installed = installed.clone();
    self
      .backend
      .transact(true, move |reg| {
        let current = reg.packages.remove(&installed.id).ok_or(t!("扩展已卸载"))?;
        if current.summary.installation_id != installed.installation_id {
          return Err(t!("已安装版本发生变化").into());
        }
        let previous = current.previous.ok_or(t!("没有可回滚版本"))?;
        let author = current.provenance.as_ref().ok_or(t!("缺少当前发布身份"))?;
        let old_author = previous.provenance.ok_or(t!("缺少上个版本的发布身份"))?;
        if !author.same_author(&old_author) {
          return Err(t!("回滚版本发布身份不匹配").into());
        }
        old_author.check(&previous.envelope)?;
        let mut verified = bundle::Verified::parse(&previous.envelope, Source::Catalog)?;
        let manifest = bundle::read_manifest(&previous.envelope)?;
        verified.envelope = previous.envelope;
        reg.install(verified)?;
        let record = reg
          .packages
          .get_mut(&installed.id)
          .ok_or(t!("扩展安装记录缺失"))?;
        record.summary.enabled = current.summary.enabled;
        record.grants = current.grants;
        record.grants.retain(|g| g.still_declared(&manifest));
        record.grants.iter_mut().for_each(|g| g.invalidate_calls());
        record.summary.publisher = Some(old_author.publisher.clone());
        record.provenance = Some(old_author);
        Ok(record.summary.clone())
      })
      .await
  }

  pub async fn execution_disabled(&self) -> Result<bool, String> {
    self
      .backend
      .transact(false, |r| Ok(r.executables_disabled || startup_recovery()))
      .await
  }
  pub async fn set_execution_disabled(&self, disabled: bool) -> Result<(), String> {
    if !disabled && startup_recovery() {
      return Err(t!("移除 --disable-extensions 并重新启动后可恢复执行").into());
    }
    self
      .backend
      .transact(true, move |r| {
        if r.executables_disabled != disabled {
          r.executables_disabled = disabled;
          for record in r.packages.values_mut() {
            record.summary.installation_id = Uuid::new_v4();
            record.grants.iter_mut().for_each(|g| g.invalidate_calls());
          }
        }
        Ok(())
      })
      .await
  }
}
fn startup_recovery() -> bool {
  #[cfg(not(target_arch = "wasm32"))]
  {
    std::env::args_os().any(|arg| arg == "--disable-extensions")
  }
  #[cfg(target_arch = "wasm32")]
  {
    false
  }
}
impl Registry {
  pub(super) fn executable(&self, id: &str) -> Result<&Record, String> {
    if self.executables_disabled || startup_recovery() {
      return Err(tf!(
        "{id}：可执行扩展已全局停用",
        "{id}: executable extensions are turned off"
      ));
    }
    self.active(id)
  }
}
