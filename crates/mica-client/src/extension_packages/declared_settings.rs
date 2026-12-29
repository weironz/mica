use super::{InstalledPackage, MAX_SETTINGS_BYTES, PackageStore, Registry, bundle};
use crate::t;
use mica_plugin_protocol::{manifest::Manifest, settings::SettingField};
use serde_json::Value;
use std::collections::BTreeMap;
use uuid::Uuid;

fn schema(reg: &Registry, id: &str, installation: Uuid) -> Result<Manifest, String> {
  let record = reg.active(id)?;
  if record.summary.installation_id != installation {
    return Err(t!("扩展版本已更改").into());
  }
  bundle::read_manifest(&record.envelope)
}

fn effective(
  reg: &Registry,
  id: &str,
  installation: Uuid,
) -> Result<Vec<(SettingField, Value)>, String> {
  let fields = schema(reg, id, installation)?.settings;
  let stored = reg.settings.get(id);
  Ok(
    fields
      .into_iter()
      .map(|field| {
        let value = stored
          .and_then(|v| v.get(&field.id))
          .filter(|v| field.accepts(v))
          .unwrap_or(&field.default)
          .clone();
        (field, value)
      })
      .collect(),
  )
}

impl PackageStore {
  pub async fn declared_settings(
    &self,
    package: &InstalledPackage,
  ) -> Result<Vec<(SettingField, Value)>, String> {
    let id = package.id.clone();
    let installation = package.installation_id;
    self
      .backend
      .transact(false, move |reg| effective(reg, &id, installation))
      .await
  }

  pub async fn guest_settings(
    &self,
    package_id: &str,
    installation_id: Uuid,
  ) -> Result<BTreeMap<String, Value>, String> {
    let id = package_id.to_owned();
    self
      .backend
      .transact(false, move |reg| {
        Ok(
          effective(reg, &id, installation_id)?
            .into_iter()
            .map(|(f, v)| (f.id, v))
            .collect(),
        )
      })
      .await
  }

  pub async fn set_declared_setting(
    &self,
    package: &InstalledPackage,
    key: &str,
    value: Value,
  ) -> Result<(), String> {
    let id = package.id.clone();
    let install = package.installation_id;
    let key = key.to_string();
    self
      .backend
      .transact(true, move |reg| {
        let manifest = schema(reg, &id, install)?;
        let field = manifest
          .settings
          .iter()
          .find(|f| f.id == key)
          .ok_or(t!("设置项不存在"))?;
        if !field.accepts(&value) {
          return Err(t!("设置值超出声明范围").into());
        }
        let mut current = reg
          .settings
          .get(&id)
          .and_then(Value::as_object)
          .cloned()
          .unwrap_or_default();
        current.insert(key, value);
        let value = Value::Object(current);
        if serde_json::to_vec(&value).map_err(|e| e.to_string())?.len() > MAX_SETTINGS_BYTES {
          return Err(t!("扩展配置超过 64 KiB").into());
        }
        reg.settings.insert(id, value);
        Ok(())
      })
      .await
  }
}
