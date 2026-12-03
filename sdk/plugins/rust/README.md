# Mica Rust extension SDK

Build a Rust `cdylib` for `wasm32-unknown-unknown` and use `mica_plugin_sdk::export_guest!(handle)` to expose the v1 entry points. The adapter decodes a request into `serde_json::Value`, invokes your handler, and returns its JSON response. Return `None` when the request is invalid. Each invocation gets a new instance.

```rust
use mica_plugin_sdk::serde_json::{Value, json};

fn handle(request: &Value) -> Option<Value> {
    (request["kind"] == "view").then(|| json!({"type": "text", "text": "Hello"}))
}

mica_plugin_sdk::export_guest!(handle);
```

For a large result tree or a page of metadata, use `mica_plugin_sdk::export_guest!(json_bytes = handler)` with a `fn handler(request: &[u8]) -> Vec<u8>`. Deserialize the fields you use into Serde types, check `api_version` and `kind`, then serialize the typed result directly to UTF-8 JSON. The adapter still owns both buffers. The [calendar sample](../../../examples/plugins/calendar) uses this form to build both of its views. The [extension contract](../../../contracts/plugins/v1/runtime.md) defines the request fields, results, permissions and resource limits.
