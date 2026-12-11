//! A global allocator that wipes memory when it is freed.

use std::alloc::{GlobalAlloc, Layout, System};
use std::{ptr, slice};

use zeroize::Zeroize as _;

/// A [`GlobalAlloc`] that wipes each block of memory before freeing it.
///
/// Wraps another allocator (by default, [`System`]).
/// See the [crate documentation](crate) for how to install it, and what it costs.
#[derive(Debug, Default, Clone, Copy)]
pub struct ZeroizingAllocator<A = System> {
    /// The allocator that actually provides the memory
    inner: A,
}

impl ZeroizingAllocator<System> {
    /// A `ZeroizingAllocator` on top of the system allocator.
    pub const fn new() -> Self {
        ZeroizingAllocator { inner: System }
    }
}

impl<A> ZeroizingAllocator<A> {
    /// A `ZeroizingAllocator` on top of `inner`.
    pub const fn with_inner(inner: A) -> Self {
        ZeroizingAllocator { inner }
    }
}

/// Overwrite `len` bytes at `ptr` with zeroes, in a way the compiler may not optimise away.
///
/// # Safety
///
/// `ptr` must be valid for writes of `len` bytes.
unsafe fn wipe(ptr: *mut u8, len: usize) {
    // SAFETY: guaranteed by our caller.
    let block = unsafe { slice::from_raw_parts_mut(ptr, len) };
    // Volatile writes followed by a compiler fence: not elided, even right before a free.
    block.zeroize();
}

// SAFETY: every method either delegates to `inner` under the same contract,
// or (for `realloc`) implements the documented semantics using `alloc` and `dealloc`.
unsafe impl<A: GlobalAlloc> GlobalAlloc for ZeroizingAllocator<A> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: our caller upholds the contract of `GlobalAlloc::alloc`.
        unsafe { self.inner.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: our caller upholds the contract of `GlobalAlloc::alloc_zeroed`.
        unsafe { self.inner.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` is a live block of `layout.size()` bytes, which we may write,
        // and which we then hand back to the allocator it came from.
        unsafe {
            wipe(ptr, layout.size());
            self.inner.dealloc(ptr, layout);
        }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // We must not delegate to `inner.realloc`: it may move the block,
        // and then free the old one without wiping it.
        // So: allocate, copy, and free (wiping) the old block ourselves.

        // SAFETY: our caller guarantees that `new_size` is non-zero and, rounded up
        // to `layout.align()`, does not overflow `isize`; the alignment came from a valid layout.
        let new_layout = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
        // SAFETY: `new_layout` has non-zero size.
        let new_ptr = unsafe { self.inner.alloc(new_layout) };
        if !new_ptr.is_null() {
            // SAFETY: both blocks are live, distinct, and at least this long;
            // `ptr` was allocated with `layout`, and is not used again after this.
            unsafe {
                ptr::copy_nonoverlapping(ptr, new_ptr, layout.size().min(new_size));
                self.dealloc(ptr, layout);
            }
        }
        // On failure, the old block is left untouched, as `realloc` requires.
        new_ptr
    }
}

#[cfg(test)]
mod test {
    // @@ begin test lint list maintained by maint/add_warning @@
    #![allow(clippy::bool_assert_comparison)]
    #![allow(clippy::clone_on_copy)]
    #![allow(clippy::dbg_macro)]
    #![allow(clippy::mixed_attributes_style)]
    #![allow(clippy::print_stderr)]
    #![allow(clippy::print_stdout)]
    #![allow(clippy::single_char_pattern)]
    #![allow(clippy::unwrap_used)]
    #![allow(clippy::unchecked_time_subtraction)]
    #![allow(clippy::useless_vec)]
    #![allow(clippy::needless_pass_by_value)]
    #![allow(clippy::string_slice)] // See arti#2571
    //! <!-- @@ end test lint list maintained by maint/add_warning @@ -->

    use super::*;
    use std::sync::Mutex;

    /// An inner allocator that records the contents of every block it is asked to free
    #[derive(Default)]
    struct Recording {
        /// Contents of each freed block, in order
        freed: Mutex<Vec<Vec<u8>>>,
    }

    // SAFETY: delegates to `System`, only reading blocks it is about to free.
    unsafe impl GlobalAlloc for Recording {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            // SAFETY: same contract as our caller's
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            // SAFETY: `ptr` is a live block of `layout.size()` bytes, per our caller's contract
            let contents = unsafe { std::slice::from_raw_parts(ptr, layout.size()) }.to_vec();
            self.freed.lock().unwrap().push(contents);
            // SAFETY: same contract as our caller's
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    fn freed(a: &ZeroizingAllocator<Recording>) -> Vec<Vec<u8>> {
        a.inner.freed.lock().unwrap().clone()
    }

    #[test]
    fn dealloc_wipes() {
        let a = ZeroizingAllocator::with_inner(Recording::default());
        let layout = Layout::from_size_align(64, 8).unwrap();
        // SAFETY: non-zero size; we write within the block and free it once
        unsafe {
            let p = a.alloc(layout);
            assert!(!p.is_null());
            p.write_bytes(0xAA, 64);
            a.dealloc(p, layout);
        }
        assert_eq!(freed(&a), vec![vec![0_u8; 64]]);
    }

    /// Grow or shrink a block holding a pattern; check the data moved and the old block was wiped
    fn check_realloc(old_size: usize, new_size: usize) {
        let a = ZeroizingAllocator::with_inner(Recording::default());
        let layout = Layout::from_size_align(old_size, 8).unwrap();
        let pattern: Vec<u8> = (1..=old_size).map(|i| (i % 251) as u8 + 1).collect();
        let kept = old_size.min(new_size);
        // SAFETY: non-zero sizes; we stay within each block, and free each block once
        unsafe {
            let p = a.alloc(layout);
            assert!(!p.is_null());
            p.copy_from_nonoverlapping(pattern.as_ptr(), old_size);
            let q = a.realloc(p, layout, new_size);
            assert!(!q.is_null());
            assert_eq!(std::slice::from_raw_parts(q, kept), &pattern[..kept]);
            assert_eq!(freed(&a), vec![vec![0_u8; old_size]], "old block not wiped");
            a.dealloc(q, Layout::from_size_align(new_size, 8).unwrap());
        }
    }

    #[test]
    fn realloc_grow_wipes_old_block() {
        check_realloc(32, 4096);
    }

    #[test]
    fn realloc_shrink_wipes_old_block() {
        check_realloc(4096, 16);
    }
}
