//! Check that formatting an `HsId` does not put copies of the `.onion` address on the heap.
//!
//! Heap copies are freed without being wiped, so they can linger in a process memory dump
//! long after the formatting call returned.  Formatting must therefore work from stack buffers.
//!
//! This is its own test binary because it installs a counting global allocator.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::fmt::{self, Write as _};

use safelog::DisplayRedacted as _;
use tor_hscrypto::pk::HsId;

/// Wraps the system allocator, counting allocations made by a thread while it has counting on
struct CountingAlloc;

thread_local! {
    /// Whether to count allocations made by this thread
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    /// Number of allocations counted on this thread
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
}

// SAFETY: we delegate every operation unchanged to `System`; we only count.
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.with(Cell::get) {
            ALLOCS.with(|n| n.set(n.get() + 1));
        }
        // SAFETY: same contract as our caller's
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: same contract as our caller's
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if COUNTING.with(Cell::get) {
            ALLOCS.with(|n| n.set(n.get() + 1));
        }
        // SAFETY: same contract as our caller's
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

/// A `fmt::Write` into a fixed stack buffer, so that the sink itself never allocates
struct StackSink {
    /// Output bytes
    buf: [u8; 128],
    /// Number of bytes used in `buf`
    len: usize,
}

impl fmt::Write for StackSink {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let end = self.len + s.len();
        self.buf
            .get_mut(self.len..end)
            .ok_or(fmt::Error)?
            .copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// Run `f`, returning how many heap allocations it made on this thread
fn count_allocs(f: impl FnOnce()) -> usize {
    ALLOCS.with(|n| n.set(0));
    COUNTING.with(|c| c.set(true));
    f();
    COUNTING.with(|c| c.set(false));
    ALLOCS.with(Cell::get)
}

#[test]
fn hsid_formatting_does_not_allocate() {
    let onion = "25njqamcweflpvkl73j4szahhihoc4xt3ktcgjnpaingr5yhkenl5sid.onion";
    let hsid: HsId = onion.parse().unwrap();

    let mut sink = StackSink {
        buf: [0; 128],
        len: 0,
    };
    let n = count_allocs(|| write!(sink, "{}", hsid.display_unredacted()).unwrap());
    assert_eq!(std::str::from_utf8(&sink.buf[..sink.len]).unwrap(), onion);
    assert_eq!(n, 0, "display_unredacted allocated");

    let mut sink = StackSink {
        buf: [0; 128],
        len: 0,
    };
    let n = count_allocs(|| write!(sink, "{}", hsid.display_redacted()).unwrap());
    assert_eq!(
        std::str::from_utf8(&sink.buf[..sink.len]).unwrap(),
        "[…]sid.onion"
    );
    assert_eq!(n, 0, "display_redacted allocated");
}
