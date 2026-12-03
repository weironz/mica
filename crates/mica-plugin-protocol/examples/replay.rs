use mica_plugin_protocol::{manifest::Manifest, wire::*};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

macro_rules! fixture {
  ($path:literal) => {
    include_str!(concat!("../../../contracts/plugins/v1/", $path))
  };
}

fn round_trip<T: DeserializeOwned + Serialize>(source: &str) {
  let message: T = serde_json::from_str(source).expect("decode wire fixture");
  let expected: Value = serde_json::from_str(source).unwrap();
  assert_eq!(serde_json::to_value(message).unwrap(), expected);
}

fn replay() -> u32 {
  let manifests = [
    fixture!("theme.toml"),
    fixture!("view.toml"),
    fixture!("renderer.toml"),
    fixture!("workflow.toml"),
    fixture!("reading.toml"),
  ];
  for source in manifests {
    Manifest::parse(source).expect("validate manifest fixture");
  }
  let mut count = manifests.len() as u32;
  macro_rules! check {
    ($typ:ty, $file:literal) => {{
      round_trip::<$typ>(fixture!($file));
      count += 1;
    }};
  }
  check!(ThemeFile, "wire/theme.json");
  check!(ViewNode, "wire/view.json");
  check!(RenderRequest, "wire/render-request.json");
  check!(RenderResult, "wire/render-result.json");
  check!(CommandRequest, "wire/command-request.json");
  check!(CommandResult, "wire/command-result.json");
  count
}

#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn replay_fixture_count() -> u32 {
  replay()
}

fn main() {
  println!("replayed {} fixtures", replay());
}
