//! Browser regression driver. Built only by the extension storage smoke test.
#[cfg(target_arch = "wasm32")]
mod web {
  use mica_client::extension_packages::PackageStore;
  use wasm_bindgen::prelude::*;

  #[wasm_bindgen]
  pub async fn install(raw: String) -> Result<String, JsValue> {
    let store = PackageStore::open().await?;
    Ok(store.install(&raw).await?.id)
  }

  #[wasm_bindgen]
  pub async fn set_enabled(id: String, enabled: bool) -> Result<(), JsValue> {
    Ok(
      PackageStore::open()
        .await?
        .set_enabled(&id, enabled)
        .await?,
    )
  }

  #[wasm_bindgen]
  pub async fn list() -> Result<String, JsValue> {
    let packages = PackageStore::open().await?.list().await?;
    serde_json::to_string(&packages).map_err(|err| JsValue::from_str(&err.to_string()))
  }

  #[wasm_bindgen]
  pub async fn uninstall(id: String) -> Result<(), JsValue> {
    Ok(PackageStore::open().await?.uninstall(&id, true).await?)
  }
}
