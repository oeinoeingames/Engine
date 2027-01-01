//! Browser services implemented by platform/web/host.js.
use core::ffi::{c_char, CStr};

#[link(wasm_import_module = "env")]
unsafe extern "C" {
    fn engine_ticks_ns() -> u64;
    fn engine_random_seed() -> u64;
    #[cfg(feature = "std")]
    fn engine_log(text: *const u8, length: u32);
    fn engine_store_read(name: *const c_char, bank: u32, data: *mut u8, capacity: u32) -> i32;
    fn engine_store_write(name: *const c_char, bank: u32, data: *const u8, count: u32) -> i32;
}

pub(crate) fn ticks_ns() -> u64 {
    // SAFETY: plain values cross the boundary.
    unsafe { engine_ticks_ns() }
}

pub(crate) fn random_seed() -> u64 {
    // SAFETY: plain values cross the boundary.
    unsafe { engine_random_seed() }
}

/// Bytes stored in the bank, which can exceed the buffer. Negative on failure.
pub(crate) fn store_read(name: &CStr, bank: u32, data: &mut [u8]) -> i32 {
    // SAFETY: the host writes only when the whole bank fits in the buffer.
    unsafe { engine_store_read(name.as_ptr(), bank, data.as_mut_ptr(), data.len() as u32) }
}

pub(crate) fn store_write(name: &CStr, bank: u32, data: &[u8]) -> i32 {
    // SAFETY: the host copies the bytes before returning.
    unsafe { engine_store_write(name.as_ptr(), bank, data.as_ptr(), data.len() as u32) }
}

/// Called by the page before main when its renderer can draw quads.
#[no_mangle]
extern "C" fn engine_web_gpu_quads(enabled: u32) {
    crate::host::WEB_QUADS.store(enabled != 0, core::sync::atomic::Ordering::Relaxed);
}

/// Called by the page before main. A wasm trap carries no text, so report panics.
#[no_mangle]
extern "C" fn engine_web_init() {
    #[cfg(feature = "std")]
    std::panic::set_hook(std::boxed::Box::new(|info| {
        let text = std::string::ToString::to_string(info);
        // SAFETY: the host decodes the text before returning.
        unsafe { engine_log(text.as_ptr(), text.len() as u32) };
    }));
}
