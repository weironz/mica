use std::{cell::RefCell, rc::Rc};

use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::JsFuture;
use web_sys::{Event, IdbDatabase, IdbRequest, IdbTransaction, IdbTransactionMode};

use super::Registry;

const STORE: &str = "packages";
const KEY: &str = "registry";

#[derive(Clone)]
pub(super) struct Backend(Rc<Connection>);

struct Connection(IdbDatabase);

impl Drop for Connection {
  fn drop(&mut self) {
    self.0.close();
  }
}

// Keep the JS event target from calling a dropped Rust closure when a caller
// cancels its future. Abort any pending write before releasing the handler.
struct PendingRead<'a> {
  read: &'a IdbRequest,
  transaction: &'a IdbTransaction,
}

impl Drop for PendingRead<'_> {
  fn drop(&mut self) {
    self.read.set_onsuccess(None);
    self.transaction.set_oncomplete(None);
    self.transaction.set_onabort(None);
    let _ = self.transaction.abort();
  }
}

impl Backend {
  pub(super) async fn open() -> Result<Self, String> {
    let db = crate::web_idb::open_single_store("mica_extensions_v1", 1, STORE).await?;
    Ok(Self(Rc::new(Connection(db))))
  }

  pub(super) async fn transact<T: 'static>(
    &self,
    write: bool,
    update: impl FnOnce(&mut Registry) -> Result<T, String> + 'static,
  ) -> Result<T, String> {
    let mode = if write {
      IdbTransactionMode::Readwrite
    } else {
      IdbTransactionMode::Readonly
    };
    let tx = self
      .0
      .0
      .transaction_with_str_and_mode(STORE, mode)
      .map_err(idb_error)?;
    let store = tx.object_store(STORE).map_err(idb_error)?;
    let key = JsValue::from_str(KEY);
    let req = store.get(&key).map_err(idb_error)?;
    let outcome = Rc::new(RefCell::new(None));
    let result = outcome.clone();
    let read = req.clone();
    let transaction = tx.clone();
    // Perform get → update → put in the same active transaction. A competing
    // tab's readwrite transaction sees the committed result of this one.
    let on_read = Closure::once(move |_: Event| {
      let apply = || {
        let value = read.result().map_err(idb_error)?;
        let mut registry = if value.is_undefined() {
          Registry::default()
        } else {
          let json = value
            .as_string()
            .ok_or("Invalid extension registry record")?;
          serde_json::from_str(&json).map_err(|e| e.to_string())?
        };
        let result = update(&mut registry)?;
        if write {
          let json = registry.encode()?;
          store
            .put_with_key(&JsValue::from_str(&json), &key)
            .map_err(idb_error)?;
        }
        Ok::<_, String>(result)
      };
      let value = apply();
      if value.is_err() {
        let _ = transaction.abort();
      }
      result.replace(Some(value));
    });
    let completion = js_sys::Promise::new(&mut |resolve, reject| {
      tx.set_oncomplete(Some(&resolve));
      tx.set_onabort(Some(&reject));
    });
    let _pending = PendingRead {
      read: &req,
      transaction: &tx,
    };
    req.set_onsuccess(Some(on_read.as_ref().unchecked_ref()));
    let committed = JsFuture::from(completion).await;
    let output = outcome.take();
    if let Some(Err(message)) = output {
      return Err(message);
    }
    committed.map_err(|_| format!("Extension registry transaction aborted: {:?}", tx.error()))?;
    output.ok_or_else(|| "Missing extension registry read result".to_string())?
  }
}

fn idb_error(error: JsValue) -> String {
  format!("IndexedDB extension storage: {error:?}")
}
