//! The global allocator for the WebAssembly build: dlmalloc (as in Rust's
//! standard library), but growing linear memory geometrically.
//!
//! The standard allocator grows memory by about as much as each request needs.
//! In V8, each `memory.grow` gets slower as memory gets bigger, so building or
//! loading a large index through many small grows becomes quadratic. Growing
//! by at least 1 MiB or 1/8 of the current size keeps the number of grows
//! logarithmic.

use core::alloc::{GlobalAlloc, Layout};
use core::arch::wasm32;
use core::cell::UnsafeCell;
use core::ptr;

use dlmalloc::{Allocator, Dlmalloc};

const PAGE: usize = 64 * 1024;
const MIN_GROW: usize = 1 << 20;

struct GeometricGrowth;

unsafe impl Allocator for GeometricGrowth {
    fn alloc(&self, size: usize) -> (*mut u8, usize, u32) {
        let current = wasm32::memory_size(0) * PAGE;
        let preferred = size.max(MIN_GROW).max(current / 8);
        for want in [preferred, size] {
            let pages = want.div_ceil(PAGE);
            let previous = wasm32::memory_grow(0, pages);
            if previous != usize::MAX {
                return ((previous * PAGE) as *mut u8, pages * PAGE, 0);
            }
        }
        (ptr::null_mut(), 0, 0)
    }

    fn remap(&self, _ptr: *mut u8, _oldsize: usize, _newsize: usize, _can_move: bool) -> *mut u8 {
        ptr::null_mut()
    }

    fn free_part(&self, _ptr: *mut u8, _oldsize: usize, _newsize: usize) -> bool {
        false
    }

    fn free(&self, _ptr: *mut u8, _size: usize) -> bool {
        false
    }

    fn can_release_part(&self, _flags: u32) -> bool {
        false
    }

    fn allocates_zeros(&self) -> bool {
        true
    }

    fn page_size(&self) -> usize {
        PAGE
    }
}

pub struct GlobalDlmalloc(UnsafeCell<Dlmalloc<GeometricGrowth>>);

// The WebAssembly build is single-threaded.
unsafe impl Sync for GlobalDlmalloc {}

impl GlobalDlmalloc {
    pub const fn new() -> Self {
        GlobalDlmalloc(UnsafeCell::new(Dlmalloc::new_with_allocator(GeometricGrowth)))
    }
}

unsafe impl GlobalAlloc for GlobalDlmalloc {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        (*self.0.get()).malloc(layout.size(), layout.align())
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        (*self.0.get()).calloc(layout.size(), layout.align())
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        (*self.0.get()).free(ptr, layout.size(), layout.align())
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        (*self.0.get()).realloc(ptr, layout.size(), layout.align(), new_size)
    }
}
