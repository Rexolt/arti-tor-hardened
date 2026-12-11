//! Smoke test: a program runs normally with `ZeroizingAllocator` as its global allocator.

#![allow(clippy::unwrap_used)]

use arti_hardening::ZeroizingAllocator;

#[global_allocator]
static GLOBAL: ZeroizingAllocator = ZeroizingAllocator::new();

#[test]
fn works_as_global_allocator() {
    let mut v = Vec::new();
    for i in 0..100_000_u32 {
        v.push(i); // grows by reallocation many times
    }
    assert_eq!(v.iter().map(|&i| u64::from(i)).sum::<u64>(), 4_999_950_000);

    let mut s = String::new();
    for i in 0..1000 {
        s.push_str(&i.to_string());
    }
    s.shrink_to_fit();
    assert!(s.starts_with("0123456789101112"));

    // Allocate and free from several threads at once.
    let handles: Vec<_> = (0..4_u8)
        .map(|t| {
            std::thread::spawn(move || {
                (0..10_000_usize)
                    .map(|i| vec![t; i % 64].len())
                    .sum::<usize>()
            })
        })
        .collect();
    for h in handles {
        // 156 full rounds of 0..64, then 0..16
        assert_eq!(h.join().unwrap(), 156 * 2016 + 120);
    }
}
