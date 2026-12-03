use super::*;

const HEADER: &str = r#"
id = "example.reading"
name = "阅读手帐"
version = "1.0.0"
api_version = 1
"#;

fn parse(body: &str) -> Result<Manifest, ManifestError> {
  Manifest::parse(&format!("{HEADER}{body}"))
}

#[test]
fn accepts_a_theme_with_optional_future_metadata() {
  let manifest = parse(
    r#"
author_url = "https://example.invalid"
[[themes]]
id = "paper"
path = "themes/paper.json"
description = "A future optional field"
"#,
  )
  .unwrap();
  assert_eq!(manifest.publisher(), "example");
  assert_eq!(manifest.available_on(Platform::Android).count(), 1);
  assert_eq!(manifest.version, semver::Version::new(1, 0, 0));
}

#[test]
fn static_contributions_survive_platform_filtering() {
  let manifest = parse(
    r#"
module = "plugin.wasm"
platforms = ["windows", "web", "android"]
[[views]]
id = "calendar"
placement = "tab"
permissions = ["pages.metadata.read"]
[[renderers]]
fence = "mica-example-reading-timeline"
[[themes]]
id = "paper"
path = "themes/paper.json"
platforms = ["windows", "web"]
[[commands]]
id = "insert"
entrypoints = ["palette", "slash"]
template = "templates/new.md"
permissions = ["editor.insert"]
"#,
  )
  .unwrap();
  let ids = |platform| {
    manifest
      .available_on(platform)
      .map(|c| c.id.as_str())
      .collect::<Vec<_>>()
  };
  assert_eq!(
    ids(Platform::Windows),
    [
      "paper",
      "calendar",
      "mica-example-reading-timeline",
      "insert"
    ]
  );
  assert_eq!(ids(Platform::Web), ["paper", "insert"]);
  assert_eq!(ids(Platform::Android), ["insert"]);
  assert!(ids(Platform::Linux).is_empty());
}

#[test]
fn rejects_unsupported_versions_and_required_features() {
  let err = Manifest::parse(&HEADER.replace("api_version = 1", "api_version = 2")).unwrap_err();
  assert_eq!(err.field, "api_version");
  assert_eq!(
    parse("required_features = ['network']\n")
      .unwrap_err()
      .field,
    "required_features[0]"
  );
  assert_eq!(
    Manifest::parse(&HEADER.replace("1.0.0", "1.0"))
      .unwrap_err()
      .field,
    "version"
  );
}

#[test]
fn validates_contribution_identity_across_kinds_and_namespace() {
  let body = r#"
module = "module.wasm"
[[themes]]
id = "duplicate"
path = "paper.json"
[[views]]
id = "duplicate"
placement = "sidebar"
"#;
  assert_eq!(parse(body).unwrap_err().field, "views[0].id");
  let renderers = |fence| format!("module = 'x.wasm'\n[[renderers]]\nfence = '{fence}'\n");
  for fence in [
    "mermaid",
    "math",
    "mica-other-reading-test",
    "mica-example-reading-",
  ] {
    assert_eq!(
      parse(&renderers(fence)).unwrap_err().field,
      "renderers[0].fence",
      "{fence}"
    );
  }
  let duplicate = format!(
    "{}[[renderers]]\nid='second'\nfence='mica-example-reading-a'",
    renderers("mica-example-reading-a")
  );
  assert_eq!(parse(&duplicate).unwrap_err().field, "renderers[1].fence");
}

#[test]
fn grants_are_specific_to_the_kind_and_default_to_empty() {
  let command = "[[commands]]\nid='x'\nentrypoints=['view']\n";
  assert_eq!(parse(command).unwrap_err().field, "module");
  assert_eq!(
    parse(&format!("{command}template='x.md'"))
      .unwrap_err()
      .field,
    "commands[0].permissions"
  );
  let with_permission = |name| format!("module='x.wasm'\n{command}permissions=['{name}']");
  assert_eq!(
    parse(&with_permission("editor.replcae")).unwrap_err().field,
    "commands[0].permissions[0]"
  );
  let manifest = parse(&format!("module='x.wasm'\n{command}display_name='name'")).unwrap();
  assert!(manifest.contributions[0].permissions.is_empty());
  let renderer = "module='x.wasm'\n[[renderers]]\nfence='mica-example-reading-a'\npermissions=['editor.replace']";
  assert_eq!(
    parse(renderer).unwrap_err().field,
    "renderers[0].permissions[0]"
  );
  let theme = "[[themes]]\nid='x'\npath='x.json'\npermissions=['pages.metadata.read']";
  assert_eq!(parse(theme).unwrap_err().field, "themes[0].permissions[0]");
}

#[test]
fn rejects_empty_or_duplicate_platforms_and_entrypoints() {
  let invalid = |platforms| format!("[[themes]]\nid='x'\npath='x.json'\nplatforms={platforms}");
  for allowed in ["[]", "['web','web']"] {
    assert_eq!(
      parse(&invalid(allowed)).unwrap_err().field,
      "themes[0].platforms"
    );
  }
  let cmd = "module='x.wasm'\n[[commands]]\nid='x'\nentrypoints=['slash','slash']";
  assert_eq!(parse(cmd).unwrap_err().field, "commands[0].entrypoints");
}

#[test]
fn package_paths_are_portable_on_every_target() {
  for path in [
    "a.md",
    "templates/读书笔记.md",
    "themes/high contrast.json",
    "comics/title",
    "assets/.metadata",
  ] {
    assert!(valid_resource_path(path), "{path:?}");
  }
  for path in [
    "",
    "/x",
    "C:/x",
    "a\\x",
    "//server/x",
    "../outside",
    "a/./b",
    "a/../b",
    "a//b",
    "a/",
    "x:stream",
    "a\u{0}",
    "AUX",
    "base/CON.md",
    "COM¹.note",
    "x/con .md",
    "a/FILE. ",
    "bad?x",
  ] {
    assert!(!valid_resource_path(path), "{path:?}");
  }
  assert_eq!(
    parse("[[themes]]\nid='x'\npath='../x'").unwrap_err().field,
    "themes[0].path"
  );
}
