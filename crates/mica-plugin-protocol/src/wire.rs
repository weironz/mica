//! JSON resources and messages for extension API v1. Authorization and invocation
//! ownership are enforced by the host at the point of use.

use std::collections::BTreeMap;
use std::num::NonZeroU8;

use serde::{Deserialize, Serialize};

/// A literal sRGB color, with optional trailing alpha.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct Color(String);

impl Color {
  pub fn as_str(&self) -> &str {
    &self.0
  }
}

impl TryFrom<String> for Color {
  type Error = &'static str;

  fn try_from(value: String) -> Result<Self, Self::Error> {
    let valid = value.strip_prefix('#').is_some_and(|digits| {
      matches!(digits.len(), 6 | 8) && digits.bytes().all(|byte| byte.is_ascii_hexdigit())
    });
    if valid {
      Ok(Self(value))
    } else {
      Err("color must use #RRGGBB or #RRGGBBAA")
    }
  }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeVariant {
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub colors: BTreeMap<String, Color>,
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub syntax: BTreeMap<String, Color>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
  Light,
  Dark,
}

/// A theme file referenced by a manifest contribution. Missing colors and fonts
/// inherit the user's current host defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeFile {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub light: Option<ThemeVariant>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub dark: Option<ThemeVariant>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub body_fonts: Vec<String>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub heading_fonts: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectOption {
  pub value: String,
  pub label: String,
}

/// Actions are local IDs. The host sends a selected ID to the contributing
/// view; rendering an action never invokes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ViewNode {
  Text {
    text: String,
  },
  Icon {
    name: String,
    label: String,
  },
  Divider,
  Row {
    children: Vec<ViewNode>,
  },
  Column {
    children: Vec<ViewNode>,
  },
  List {
    children: Vec<ViewNode>,
  },
  Grid {
    columns: NonZeroU8,
    children: Vec<ViewNode>,
  },
  Empty {
    message: String,
  },
  Button {
    label: String,
    action: String,
  },
  Select {
    label: String,
    action: String,
    options: Vec<SelectOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    selected: Option<String>,
  },
}

impl ViewNode {
  fn is_read_only(&self) -> bool {
    match self {
      Self::Button { .. } | Self::Select { .. } => false,
      Self::Row { children }
      | Self::Column { children }
      | Self::List { children }
      | Self::Grid { children, .. } => children.iter().all(Self::is_read_only),
      Self::Text { .. } | Self::Icon { .. } | Self::Divider | Self::Empty { .. } => true,
    }
  }
}

/// The renderer receives the contents of its own fence, along with local
/// presentation information. It may return a passive view or a source error.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderRequest {
  pub fence: String,
  pub source: String,
  pub width_px: u32,
  pub appearance: Appearance,
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub colors: BTreeMap<String, Color>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "ViewNode")]
pub struct ReadOnlyView(ViewNode);

impl ReadOnlyView {
  pub fn as_node(&self) -> &ViewNode {
    &self.0
  }
}

impl TryFrom<ViewNode> for ReadOnlyView {
  type Error = &'static str;

  fn try_from(value: ViewNode) -> Result<Self, Self::Error> {
    if value.is_read_only() {
      Ok(Self(value))
    } else {
      Err("block renderers may only return read-only view nodes")
    }
  }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RenderResult {
  View { root: ReadOnlyView },
  Error { message: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandRequest {
  pub command: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub target: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub selection_markdown: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub page_markdown: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub folder: Option<String>,
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub fields: BTreeMap<String, String>,
}

/// A single proposal per invocation. Opaque handles must be checked against
/// the invocation's host-side claim before using them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CommandResult {
  InsertMarkdown {
    target: String,
    markdown: String,
  },
  ReplaceSelection {
    target: String,
    markdown: String,
  },
  AppendMarkdown {
    target: String,
    markdown: String,
  },
  CreatePage {
    folder: String,
    title: String,
    markdown: String,
  },
  OpenPage {
    page_id: String,
  },
  OpenView {
    view_id: String,
  },
  Cancelled,
  Error {
    message: String,
  },
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde::de::DeserializeOwned;
  use serde_json::{Value, json};

  fn round_trip<T: Serialize + DeserializeOwned>(source: &str) {
    let decoded = serde_json::from_str::<T>(source).unwrap();
    assert_eq!(
      serde_json::to_value(decoded).unwrap(),
      serde_json::from_str::<Value>(source).unwrap()
    );
  }

  #[test]
  fn examples_round_trip_without_field_loss() {
    macro_rules! example {
      ($ty:ty, $name:literal) => {
        round_trip::<$ty>(include_str!(concat!(
          "../../../contracts/plugins/v1/wire/",
          $name,
          ".json"
        )))
      };
    }
    example!(ThemeFile, "theme");
    example!(ViewNode, "view");
    example!(RenderRequest, "render-request");
    example!(RenderResult, "render-result");
    example!(CommandRequest, "command-request");
    example!(CommandResult, "command-result");
  }

  #[test]
  fn semantic_colors_are_literals() {
    for color in ["#123456", "#12345678"] {
      assert_eq!(Color::try_from(color.to_owned()).unwrap().as_str(), color);
    }
    for color in ["#FFF", "123456", "#12345z", "url(file)", "#１２３４５６"] {
      assert!(Color::try_from(color.to_owned()).is_err());
    }
  }

  #[test]
  fn render_results_reject_interactive_descendants() {
    let node = json!({"type":"list","children":[{"type":"button","label":"Open","action":"open"}]});
    assert!(serde_json::from_value::<ViewNode>(node.clone()).is_ok());
    assert!(serde_json::from_value::<RenderResult>(json!({"type":"view","root":node})).is_err());
  }

  #[test]
  fn optional_json_fields_are_forward_compatible_and_operations_are_closed() {
    let request: CommandRequest =
      serde_json::from_value(json!({"command":"test", "future_hint":{}})).unwrap();
    assert_eq!(request.target, None);
    assert_eq!(request.selection_markdown, None);
    assert!(serde_json::from_value::<CommandResult>(json!({"type":"unknown"})).is_err());
    assert!(
      serde_json::from_value::<CommandResult>(
        json!({"type":"replace_selection","markdown":"hello"})
      )
      .is_err()
    );
    assert!(
      serde_json::from_value::<ViewNode>(json!({"type":"grid","columns":0,"children":[]})).is_err()
    );
  }
}
