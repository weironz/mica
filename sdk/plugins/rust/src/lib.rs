//! Guest-side adapters for Mica extension API v1. The host supplies one JSON
//! request and discards the Wasm instance after copying its response.
pub use serde_json;

/// Export the v1 allocator and entry point from a wasm32 cdylib. The handler
/// receives the complete v1 request and returns the contribution's JSON reply.
#[macro_export]
macro_rules! export_guest {
  ($handler:path) => {
    #[cfg(target_arch = "wasm32")]
    #[unsafe(no_mangle)]
    pub extern "C" fn mica_alloc(len: u32) -> u32 {
      $crate::allocate(len)
    }
    /// # Safety
    /// The host must supply the offset from mica_alloc and its original length.
    #[cfg(target_arch = "wasm32")]
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn mica_call(ptr: u32, len: u32) -> u64 {
      unsafe { $crate::invoke(ptr, len, $handler) }
    }
  };
}

#[cfg(target_arch = "wasm32")]
#[doc(hidden)]
pub fn allocate(len: u32) -> u32 {
  assert!(len <= 256 * 1024);
  let buf = vec![0u8; len as usize].into_boxed_slice();
  Box::into_raw(buf).cast::<u8>() as u32
}

/// # Safety
/// `ptr` and `len` must refer to the original allocation issued to this
/// instance's host. The host must have finished writing the request.
#[cfg(target_arch = "wasm32")]
#[doc(hidden)]
pub unsafe fn invoke(
  ptr: u32,
  len: u32,
  handler: fn(&serde_json::Value) -> Option<serde_json::Value>,
) -> u64 {
  let raw = std::ptr::slice_from_raw_parts_mut(ptr as *mut u8, len as usize);
  let input = unsafe { Box::from_raw(raw) };
  let request = serde_json::from_slice::<serde_json::Value>(&input).unwrap_or_default();
  let fallback = || {
    let tag = if request["kind"] == "view" {
      "empty"
    } else {
      "error"
    };
    serde_json::json!({"type":tag,"message":"Invalid extension request"})
  };
  let output = if request["api_version"] == 1 {
    handler(&request)
  } else {
    None
  }
  .unwrap_or_else(fallback);
  let buf = serde_json::to_vec(&output).unwrap().into_boxed_slice();
  let count = buf.len() as u64;
  let offset = Box::into_raw(buf).cast::<u8>() as u64;
  (offset << 32) | count
}
