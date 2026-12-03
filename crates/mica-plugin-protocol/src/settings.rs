//! Declarative, device-local settings shown by the host.
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SettingField {
  pub id: String,
  pub label: String,
  #[serde(flatten)]
  pub kind: SettingKind,
  pub default: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum SettingKind {
  Boolean,
  Text,
  Integer { min: i64, max: i64 },
  Choice { options: Vec<String> },
}

impl SettingField {
  pub fn accepts(&self, v: &Value) -> bool {
    match &self.kind {
      SettingKind::Boolean => v.is_boolean(),
      SettingKind::Text => v
        .as_str()
        .is_some_and(|s| s.len() <= 1024 && !s.chars().any(char::is_control)),
      SettingKind::Integer { min, max } => v.as_i64().is_some_and(|n| (*min..=*max).contains(&n)),
      SettingKind::Choice { options } => v.as_str().is_some_and(|s| options.iter().any(|o| o == s)),
    }
  }
}

pub(crate) fn validate_schema(fields: &[SettingField]) -> Result<(), (String, &'static str)> {
  if fields.len() > 64 {
    return Err(("settings".into(), "at most 64 settings"));
  }
  let mut ids = BTreeSet::new();
  for (i, field) in fields.iter().enumerate() {
    let error = |key: &str, reason| Err((format!("settings[{i}].{key}"), reason));
    if !crate::manifest::valid_id_part(&field.id) || field.id.len() > 64 || !ids.insert(&field.id) {
      return error("id", "invalid or duplicate setting ID");
    }
    if field.label.trim().is_empty()
      || field.label.len() > 192
      || field.label.chars().any(char::is_control)
    {
      return error("label", "invalid setting label");
    }
    if let SettingKind::Choice { options } = &field.kind
      && (options.is_empty()
        || options.len() > 32
        || options.iter().collect::<BTreeSet<_>>().len() != options.len()
        || options
          .iter()
          .any(|s| s.trim().is_empty() || s.len() > 128 || s.chars().any(char::is_control)))
    {
      return error("options", "expected 1–32 distinct labels");
    }
    if !field.accepts(&field.default) {
      return error(
        "default",
        "default does not satisfy the setting type or range",
      );
    }
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::manifest::Manifest;
  const BASE: &str = include_str!("../../../contracts/plugins/v1/theme.toml");
  #[test]
  fn rejects_invalid_defaults_ranges_and_duplicate_ids() {
    let raw = "\n[[settings]]\nid='week-start'\nlabel='First day'\ntype='choice'\noptions=['Sun','Mon']\ndefault='Mon'\n";
    let m = Manifest::parse(&format!("{BASE}{raw}")).unwrap();
    assert!(m.settings[0].accepts(&Value::from("Sun")));
    assert!(!m.settings[0].accepts(&Value::from(false)));
    assert_eq!(
      Manifest::parse(&format!("{BASE}{raw}{raw}"))
        .unwrap_err()
        .field,
      "settings[1].id"
    );
    assert_eq!(
      Manifest::parse(&format!(
        "{BASE}{}",
        raw.replace("default='Mon'", "default='Tue'")
      ))
      .unwrap_err()
      .field,
      "settings[0].default"
    );
  }
}
