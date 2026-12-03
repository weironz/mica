//! Windows host ABI conformance guest. Rebuild with the command in ../runtime.md.
#![no_std]

use core::{panic::PanicInfo, ptr::addr_of_mut};

static mut BUFFER: [u8; 65536] = [0; 65536];

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
  core::arch::wasm32::unreachable()
}

#[unsafe(no_mangle)]
pub extern "C" fn mica_alloc(len: i32) -> i32 {
  if !(0..=65536).contains(&len) {
    core::arch::wasm32::unreachable();
  }
  addr_of_mut!(BUFFER).cast::<u8>() as i32
}

fn result(bytes: &'static [u8]) -> i64 {
  (((bytes.as_ptr() as u64) << 32) | (bytes.len() as u64)) as i64
}

#[unsafe(no_mangle)]
pub extern "C" fn mica_call(ptr: i32, len: i32) -> i64 {
  if ptr != mica_alloc(len) {
    core::arch::wasm32::unreachable();
  }
  // mica_alloc checked the static buffer bounds above. Each call owns its instance.
  let bytes = unsafe { core::slice::from_raw_parts(ptr as *const u8, len as usize) };
  if bytes == b"loop" {
    loop {
      core::hint::spin_loop();
    }
  }
  if bytes == b"trap" {
    core::arch::wasm32::unreachable();
  }
  if bytes == b"oversize" {
    return 262145;
  }
  if bytes == b"invalid-pointer" {
    return ((0xfffffff0u64 << 32) | 1024) as i64;
  }
  if bytes == b"invalid-json" {
    return result(b"invalid");
  }
  if bytes == b"grow" {
    return if core::arch::wasm32::memory_grow::<0>(256) == usize::MAX {
      result(b"denied")
    } else {
      result(b"allowed")
    };
  }
  if bytes.windows(15).any(|s| s == br#""kind":"render""#) {
    return result(br#"{"type":"view","root":{"type":"text","text":"preview"}}"#);
  }
  if bytes.windows(16).any(|s| s == br#""kind":"command""#) {
    return result(br#"{"type":"cancelled"}"#);
  }
  result(br#"{"type":"text","text":"v1"}"#)
}
