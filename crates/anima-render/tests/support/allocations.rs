// SPDX-License-Identifier: MIT
//! Count allocations only on the measuring test's thread.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static COUNT: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

struct CountingAllocator;

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        COUNT.with(|count| {
            if let Some((n, bytes)) = count.get() {
                count.set(Some((n + 1, bytes.saturating_add(layout.size()))));
            }
        });
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

pub fn measure<T>(run: impl FnOnce() -> T) -> (T, usize) {
    let (result, n, _) = measure_with_bytes(run);
    (result, n)
}

pub fn measure_with_bytes<T>(run: impl FnOnce() -> T) -> (T, usize, usize) {
    COUNT.set(Some((0, 0)));
    let result = run();
    let (n, bytes) = COUNT.replace(None).unwrap();
    (result, n, bytes)
}
