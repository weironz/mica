//! Version 1 extension package manifests. Parsing is independent of the install device.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const API_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{field}: {message}")]
pub struct ManifestError {
  pub field: String,
  pub message: String,
}

impl ManifestError {
  fn at(field: impl Into<String>, message: impl Into<String>) -> Self {
    Self {
      field: field.into(),
      message: message.into(),
    }
  }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
  Windows,
  Macos,
  Linux,
  Android,
  Web,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Placement {
  Tab,
  Sidebar,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Entrypoint {
  Palette,
  Slash,
  Context,
  View,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "&'static str")]
pub enum Permission {
  PagesMetadataRead,
  PagesOpen,
  EditorSelectionRead,
  EditorPageRead,
  EditorInsert,
  EditorReplace,
  PagesCreate,
}

impl Permission {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::PagesMetadataRead => "pages.metadata.read",
      Self::PagesOpen => "pages.open",
      Self::EditorSelectionRead => "editor.selection.read",
      Self::EditorPageRead => "editor.page.read",
      Self::EditorInsert => "editor.insert",
      Self::EditorReplace => "editor.replace",
      Self::PagesCreate => "pages.create",
    }
  }
  fn from_name(name: &str) -> Option<Self> {
    [
      Self::PagesMetadataRead,
      Self::PagesOpen,
      Self::EditorSelectionRead,
      Self::EditorPageRead,
      Self::EditorInsert,
      Self::EditorReplace,
      Self::PagesCreate,
    ]
    .into_iter()
    .find(|permission| permission.as_str() == name)
  }
}

impl From<Permission> for &'static str {
  fn from(permission: Permission) -> Self {
    permission.as_str()
  }
}
impl TryFrom<String> for Permission {
  type Error = String;
  fn try_from(name: String) -> Result<Self, Self::Error> {
    Self::from_name(&name).ok_or_else(|| format!("unsupported permission {name}"))
  }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContributionKind {
  Theme {
    path: String,
  },
  View {
    placement: Placement,
  },
  Renderer {
    fence: String,
  },
  Command {
    entrypoints: Vec<Entrypoint>,
    template: Option<String>,
  },
}

impl ContributionKind {
  pub fn needs_module(&self) -> bool {
    matches!(
      self,
      Self::View { .. } | Self::Renderer { .. } | Self::Command { template: None, .. }
    )
  }

  fn allows(&self, permission: Permission) -> bool {
    match self {
      Self::Theme { .. } | Self::Renderer { .. } => false,
      Self::View { .. } => matches!(
        permission,
        Permission::PagesMetadataRead | Permission::PagesOpen
      ),
      Self::Command {
        template: Some(_), ..
      } => permission == Permission::EditorInsert,
      Self::Command { .. } => true,
    }
  }
}

#[derive(Clone, Debug)]
pub struct Contribution {
  pub id: String,
  pub permissions: BTreeSet<Permission>,
  /// None means every platform allowed by the package.
  pub platforms: Option<Vec<Platform>>,
  pub kind: ContributionKind,
}

#[derive(Clone, Debug)]
pub struct Manifest {
  pub id: String,
  pub name: String,
  pub version: semver::Version,
  pub api_version: u32,
  pub module: Option<String>,
  pub platforms: Option<Vec<Platform>>,
  pub settings: Vec<crate::settings::SettingField>,
  pub contributions: Vec<Contribution>,
}

#[derive(Deserialize)]
struct RawManifest {
  id: String,
  name: String,
  version: String,
  api_version: u32,
  module: Option<String>,
  platforms: Option<Vec<Platform>>,
  #[serde(default)]
  required_features: Vec<String>,
  #[serde(default)]
  settings: Vec<crate::settings::SettingField>,
  #[serde(default)]
  themes: Vec<RawTheme>,
  #[serde(default)]
  views: Vec<RawView>,
  #[serde(default)]
  renderers: Vec<RawRenderer>,
  #[serde(default)]
  commands: Vec<RawCommand>,
}

#[derive(Deserialize)]
struct Options {
  #[serde(default)]
  permissions: Vec<String>,
  platforms: Option<Vec<Platform>>,
}

#[derive(Deserialize)]
struct RawTheme {
  id: String,
  path: String,
  #[serde(flatten)]
  options: Options,
}

#[derive(Deserialize)]
struct RawView {
  id: String,
  placement: Placement,
  #[serde(flatten)]
  options: Options,
}

#[derive(Deserialize)]
struct RawRenderer {
  id: Option<String>,
  fence: String,
  #[serde(flatten)]
  options: Options,
}

#[derive(Deserialize)]
struct RawCommand {
  id: String,
  entrypoints: Vec<Entrypoint>,
  template: Option<String>,
  #[serde(flatten)]
  options: Options,
}

pub(crate) fn valid_id_part(value: &str) -> bool {
  value.starts_with(|c: char| c.is_ascii_lowercase())
    && !value.ends_with('-')
    && value
      .bytes()
      .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Portable package-relative file name; applies Windows restrictions even when validating on Web.
pub fn valid_resource_path(path: &str) -> bool {
  path.split('/').all(|part| {
    if part.is_empty()
      || part.ends_with(['.', ' '])
      || part
        .chars()
        .any(|c| c.is_control() || r#"\:<>"|?*"#.contains(c))
    {
      return false;
    }
    let stem = part
      .split('.')
      .next()
      .unwrap_or_default()
      .trim_end()
      .to_ascii_uppercase();
    !matches!(
      stem.as_str(),
      "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !["COM", "LPT"].iter().any(|prefix| {
      stem.strip_prefix(prefix).is_some_and(|digit| {
        matches!(
          digit,
          "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
        )
      })
    })
  })
}

fn check_path(field: &str, path: &str) -> Result<(), ManifestError> {
  if !valid_resource_path(path) {
    return Err(ManifestError::at(
      field,
      "expected a portable package-relative resource path",
    ));
  }
  Ok(())
}

fn check_set<T: Ord>(field: &str, items: &[T]) -> Result<(), ManifestError> {
  if items.is_empty() || items.iter().collect::<BTreeSet<_>>().len() != items.len() {
    return Err(ManifestError::at(
      field,
      "expected a non-empty list with distinct entries",
    ));
  }
  Ok(())
}

impl Manifest {
  pub fn parse(source: &str) -> Result<Self, ManifestError> {
    let raw: RawManifest = toml::from_str(source)
      .map_err(|e: toml::de::Error| ManifestError::at("manifest.toml", e.to_string()))?;
    if raw.api_version != API_VERSION {
      return Err(ManifestError::at(
        "api_version",
        "unsupported extension API major version",
      ));
    }
    let Some((publisher, package)) = raw.id.split_once('.') else {
      return Err(ManifestError::at("id", "expected publisher.package"));
    };
    if !valid_id_part(publisher) || !valid_id_part(package) {
      return Err(ManifestError::at(
        "id",
        "expected lowercase publisher.package",
      ));
    }
    if raw.name.trim().is_empty() {
      return Err(ManifestError::at(
        "name",
        "expected a non-empty display name",
      ));
    }
    let version = semver::Version::parse(&raw.version)
      .map_err(|e| ManifestError::at("version", e.to_string()))?;
    if let Some(platforms) = &raw.platforms {
      check_set("platforms", platforms)?;
    }
    if let Some(module) = &raw.module {
      check_path("module", module)?;
    }
    for (i, feature) in raw.required_features.iter().enumerate() {
      if !matches!(
        feature.as_str(),
        "themes" | "views" | "renderers" | "commands" | "settings"
      ) {
        return Err(ManifestError::at(
          format!("required_features[{i}]"),
          format!("unsupported feature {feature}"),
        ));
      }
    }
    let fence_prefix = format!("mica-{publisher}-{package}-");
    crate::settings::validate_schema(&raw.settings)
      .map_err(|(field, reason)| ManifestError::at(field, reason))?;
    let mut manifest = Self {
      settings: raw.settings,
      id: raw.id,
      name: raw.name,
      version,
      api_version: raw.api_version,
      module: raw.module,
      platforms: raw.platforms,
      contributions: Vec::new(),
    };
    let mut contribution_ids = BTreeSet::new();
    for (i, theme) in raw.themes.into_iter().enumerate() {
      let field = format!("themes[{i}]");
      check_path(&format!("{field}.path"), &theme.path)?;
      manifest.add(
        &mut contribution_ids,
        &field,
        theme.id,
        theme.options,
        ContributionKind::Theme { path: theme.path },
      )?;
    }
    for (i, view) in raw.views.into_iter().enumerate() {
      manifest.add(
        &mut contribution_ids,
        &format!("views[{i}]"),
        view.id,
        view.options,
        ContributionKind::View {
          placement: view.placement,
        },
      )?;
    }
    let mut fences = BTreeSet::new();
    for (i, renderer) in raw.renderers.into_iter().enumerate() {
      let field = format!("renderers[{i}]");
      if !renderer
        .fence
        .strip_prefix(&fence_prefix)
        .is_some_and(valid_id_part)
      {
        return Err(ManifestError::at(
          format!("{field}.fence"),
          format!("expected {fence_prefix}<name>; built-in fences are reserved"),
        ));
      }
      if !fences.insert(renderer.fence.clone()) {
        return Err(ManifestError::at(
          format!("{field}.fence"),
          "duplicate renderer fence",
        ));
      }
      manifest.add(
        &mut contribution_ids,
        &field,
        renderer.id.unwrap_or_else(|| renderer.fence.clone()),
        renderer.options,
        ContributionKind::Renderer {
          fence: renderer.fence,
        },
      )?;
    }
    for (i, command) in raw.commands.into_iter().enumerate() {
      let field = format!("commands[{i}]");
      check_set(&format!("{field}.entrypoints"), &command.entrypoints)?;
      if let Some(template) = &command.template {
        check_path(&format!("{field}.template"), template)?;
      }
      manifest.add(
        &mut contribution_ids,
        &field,
        command.id,
        command.options,
        ContributionKind::Command {
          entrypoints: command.entrypoints,
          template: command.template,
        },
      )?;
    }
    if manifest.contributions.is_empty() {
      return Err(ManifestError::at(
        "manifest.toml",
        "expected at least one recognized contribution",
      ));
    }
    Ok(manifest)
  }

  fn add(
    &mut self,
    contribution_ids: &mut BTreeSet<String>,
    field: &str,
    id: String,
    options: Options,
    kind: ContributionKind,
  ) -> Result<(), ManifestError> {
    if !valid_id_part(&id) || !contribution_ids.insert(id.clone()) {
      return Err(ManifestError::at(
        format!("{field}.id"),
        "invalid or duplicate contribution ID",
      ));
    }
    if kind.needs_module() && self.module.is_none() {
      return Err(ManifestError::at(
        "module",
        format!("a Wasm module is required by {field}"),
      ));
    }
    if let Some(p) = &options.platforms {
      check_set(&format!("{field}.platforms"), p)?;
    }
    let mut permissions = BTreeSet::new();
    for (i, name) in options.permissions.into_iter().enumerate() {
      let permission_field = format!("{field}.permissions[{i}]");
      let permission = Permission::from_name(&name).ok_or_else(|| {
        ManifestError::at(&permission_field, format!("unsupported permission {name}"))
      })?;
      if !kind.allows(permission) || !permissions.insert(permission) {
        return Err(ManifestError::at(
          permission_field,
          format!("disallowed or duplicate permission {name}"),
        ));
      }
    }
    if matches!(
      kind,
      ContributionKind::Command {
        template: Some(_),
        ..
      }
    ) && !permissions.contains(&Permission::EditorInsert)
    {
      return Err(ManifestError::at(
        format!("{field}.permissions"),
        "static templates require editor.insert",
      ));
    }
    self.contributions.push(Contribution {
      id,
      permissions,
      platforms: options.platforms,
      kind,
    });
    Ok(())
  }

  pub fn publisher(&self) -> &str {
    self.id.split('.').next().unwrap_or_default()
  }

  /// V1 platform support is intersected with the package and contribution declarations.
  pub fn available_on(&self, platform: Platform) -> impl Iterator<Item = &Contribution> {
    let supports =
      move |list: &Option<Vec<Platform>>| list.as_ref().is_none_or(|p| p.contains(&platform));
    self.contributions.iter().filter(move |c| {
      supports(&self.platforms)
        && supports(&c.platforms)
        && (!c.kind.needs_module() || platform == Platform::Windows)
    })
  }
}

#[cfg(test)]
#[path = "manifest_tests.rs"]
mod tests;
