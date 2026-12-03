use std::{env, fs, path::PathBuf};

fn main() {
  println!("cargo:rerun-if-env-changed=MICA_PLUGIN_CATALOG_FILE");
  println!("cargo:rerun-if-env-changed=MICA_PLUGIN_CATALOG_PUBLIC_KEY");
  let (path, key, channel) = match (
    env::var_os("MICA_PLUGIN_CATALOG_FILE"),
    env::var("MICA_PLUGIN_CATALOG_PUBLIC_KEY"),
  ) {
    (None, Err(env::VarError::NotPresent)) => (
      PathBuf::from("catalog/sample.json"),
      include_str!("catalog/sample.pub").trim().to_owned(),
      "sample",
    ),
    (Some(file), Ok(key)) if !file.is_empty() && !key.trim().is_empty() => {
      (PathBuf::from(file), key.trim().to_owned(), "distribution")
    }
    _ => panic!(
      "Set both MICA_PLUGIN_CATALOG_FILE and MICA_PLUGIN_CATALOG_PUBLIC_KEY for a distribution build"
    ),
  };
  let encoded = key.as_bytes();
  assert!(
    encoded.len() == 44
      && encoded[43] == b'='
      && encoded[..43]
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/')),
    "MICA_PLUGIN_CATALOG_PUBLIC_KEY must be a base64-encoded raw Ed25519 public key"
  );
  println!("cargo:rerun-if-changed={}", path.display());
  let catalog = fs::read(&path).expect("read signed extension catalog");
  assert!(
    catalog.len() <= 64 * 1024 * 1024,
    "extension catalog exceeds 64 MiB"
  );
  let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
  fs::write(out.join("extension-catalog.json"), catalog).expect("copy catalog");
  println!("cargo:rustc-env=MICA_BUNDLED_CATALOG_KEY={key}");
  println!("cargo:rustc-env=MICA_BUNDLED_CATALOG_CHANNEL={channel}");
}
