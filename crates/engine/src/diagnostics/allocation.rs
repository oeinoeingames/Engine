//! Optional game allocator adapter. Counts successful Rust requests only.
//! The counters have no relationship to native graphics residency or RSS.
use super::Detail;
use core::{
    alloc::{GlobalAlloc, Layout},
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};
static CALLS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static FREED: AtomicU64 = AtomicU64::new(0);
#[derive(Default, Clone, Copy, Debug)]
pub struct Allocations {
    pub calls: u64,
    pub bytes: u64,
    pub freed: u64,
}
impl Allocations {
    pub fn read() -> Self {
        Self {
            calls: CALLS.load(Relaxed),
            bytes: BYTES.load(Relaxed),
            freed: FREED.load(Relaxed),
        }
    }
    pub fn finish(self, detail: &mut Detail) {
        let now = Self::read();
        detail.allocations = now.calls.wrapping_sub(self.calls);
        detail.allocated_bytes = now.bytes.wrapping_sub(self.bytes);
        detail.freed_bytes = now.freed.wrapping_sub(self.freed);
        detail.rust_live_bytes = now.bytes.saturating_sub(now.freed);
    }
}
fn add(p: *mut u8, n: usize) -> *mut u8 {
    if !p.is_null() {
        CALLS.fetch_add(1, Relaxed);
        BYTES.fetch_add(n as u64, Relaxed);
    }
    p
}
pub struct TrackedAllocator<A>(pub A);
// SAFETY: all allocations are delegated with the original pointer, layout and
// alignment. The only extra work is non-allocating atomic bookkeeping.
unsafe impl<A: GlobalAlloc> GlobalAlloc for TrackedAllocator<A> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        add(unsafe { self.0.alloc(layout) }, layout.size())
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        add(unsafe { self.0.alloc_zeroed(layout) }, layout.size())
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        FREED.fetch_add(layout.size() as u64, Relaxed);
        unsafe { self.0.dealloc(p, layout) }
    }
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, n: usize) -> *mut u8 {
        let q = unsafe { self.0.realloc(p, layout, n) };
        if !q.is_null() {
            FREED.fetch_add(layout.size() as u64, Relaxed);
        }
        add(q, n)
    }
}
