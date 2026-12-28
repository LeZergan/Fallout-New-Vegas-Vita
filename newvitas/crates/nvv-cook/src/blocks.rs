// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! The cooker's memory: large blocks given back are kept for the next who asks. Windows takes each one
//! back and hands out a new one of cleared pages under one lock for the whole program, and fifteen threads that
//! bake cells ask for thousands a second: thirteen of them stood waiting there (2026-12-28). A block kept goes
//! from hand to hand under a lock of its size alone, held for two moves of a pointer.
//!
//! Smaller ones are the system's as before. The program that wants it names a [`Blocks`] its `global_allocator`; the
//! mesh library's own go the same way then ([`for_meshes`]).

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::Mutex;

/// Blocks of so many bytes and more are kept, up to so many.
const LEAST: usize = 8 << 10;
const MOST: usize = 256 << 20;
/// Sizes a doubling is cut into: a block is at most a quarter larger than asked for.
const STEPS: usize = 4;
const SIZES: usize = (MOST.trailing_zeros() - LEAST.trailing_zeros()) as usize * STEPS + 1;
/// So much lies ready at most, in all: more goes back to the system.
const KEPT: usize = 1 << 30;

/// The blocks of one size that lie ready: each holds the next one's address in its first bytes.
struct List(*mut u8);

// SAFETY: the addresses are of blocks nobody uses, only reached under the lock.
unsafe impl Send for List {}

pub struct Blocks {
    ready: [Mutex<List>; SIZES],
    kept: AtomicUsize,
}

/// Which size a layout is of, and its bytes; None for the system's.
fn size(l: Layout) -> Option<(usize, usize)> {
    if l.size() < LEAST || l.size() > MOST || l.align() > 16 {
        return None;
    }
    let over = usize::BITS as usize - 1 - (l.size() / LEAST).leading_zeros() as usize;
    let base = LEAST << over;
    let step = (l.size() - base).div_ceil(base / STEPS);
    Some((over * STEPS + step, base + base / STEPS * step))
}

impl Blocks {
    pub const fn new() -> Blocks {
        Blocks { ready: [const { Mutex::new(List(std::ptr::null_mut())) }; SIZES], kept: AtomicUsize::new(0) }
    }

    /// A block that lies ready.
    fn take(&self, k: usize, bytes: usize) -> Option<*mut u8> {
        let mut l = self.ready[k].lock().unwrap_or_else(|e| e.into_inner());
        let at = l.0;
        if at.is_null() {
            return None;
        }
        // SAFETY: a block of this list, whose first bytes hold the next one's address.
        l.0 = unsafe { at.cast::<*mut u8>().read() };
        self.kept.fetch_sub(bytes, Relaxed);
        Some(at)
    }
}

impl Default for Blocks {
    fn default() -> Self {
        Blocks::new()
    }
}

// SAFETY: a block is of the system's, of a size that follows from its layout alone; it is in one list or in one
// hand. The locks do not ask for memory.
unsafe impl GlobalAlloc for Blocks {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        match size(l) {
            None => unsafe { System.alloc(l) },
            Some((k, bytes)) => self.take(k, bytes).unwrap_or_else(|| unsafe { System.alloc(Layout::from_size_align_unchecked(bytes, 16)) }),
        }
    }

    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        match size(l) {
            None => unsafe { System.alloc_zeroed(l) },
            Some((k, bytes)) => match self.take(k, bytes) {
                Some(at) => {
                    unsafe { at.write_bytes(0, l.size()) };
                    at
                }
                None => unsafe { System.alloc_zeroed(Layout::from_size_align_unchecked(bytes, 16)) },
            },
        }
    }

    unsafe fn dealloc(&self, at: *mut u8, l: Layout) {
        let Some((k, bytes)) = size(l) else { return unsafe { System.dealloc(at, l) } };
        if self.kept.fetch_add(bytes, Relaxed) + bytes > KEPT {
            self.kept.fetch_sub(bytes, Relaxed);
            return unsafe { System.dealloc(at, Layout::from_size_align_unchecked(bytes, 16)) };
        }
        let mut list = self.ready[k].lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: the block is large enough and nobody's now.
        unsafe { at.cast::<*mut u8>().write(list.0) };
        list.0 = at;
    }

    unsafe fn realloc(&self, at: *mut u8, l: Layout, new: usize) -> *mut u8 {
        let to = unsafe { Layout::from_size_align_unchecked(new, l.align()) };
        match (size(l), size(to)) {
            (None, None) => return unsafe { System.realloc(at, l, new) },
            (Some(a), Some(b)) if a == b => return at,
            _ => {}
        }
        let next = unsafe { self.alloc(to) };
        if !next.is_null() {
            unsafe {
                std::ptr::copy_nonoverlapping(at, next, l.size().min(new));
                self.dealloc(at, l);
            }
        }
        next
    }
}

/// What the mesh library asks for: its length goes before it.
const HEAD: usize = 16;

unsafe extern "C" fn give(n: usize) -> *mut std::ffi::c_void {
    // SAFETY: a layout of more than no bytes; the length is written before what is handed out.
    unsafe {
        let l = Layout::from_size_align_unchecked(n + HEAD, HEAD);
        let at = std::alloc::alloc(l);
        if at.is_null() {
            std::alloc::handle_alloc_error(l);
        }
        at.cast::<usize>().write(n);
        at.add(HEAD).cast()
    }
}

unsafe extern "C" fn back(at: *mut std::ffi::c_void) {
    if at.is_null() {
        return;
    }
    // SAFETY: got from `give`.
    unsafe {
        let at = at.cast::<u8>().sub(HEAD);
        std::alloc::dealloc(at, Layout::from_size_align_unchecked(at.cast::<usize>().read() + HEAD, HEAD));
    }
}

/// The mesh library's memory from here as well. Before its first use.
pub fn for_meshes() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: two functions that belong together, given before anything was asked for.
    ONCE.call_once(|| unsafe { meshopt::ffi::meshopt_setAllocator(Some(give), Some(back)) });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_holds_what_is_asked_for_and_little_more() {
        let of = |n| size(Layout::from_size_align(n, 8).unwrap());
        assert_eq!((of(LEAST - 1), of(MOST + 1)), (None, None));
        let mut last = 0;
        for n in (LEAST..4 << 20).step_by(977).chain([LEAST, MOST - 1, MOST, 1 << 20, (1 << 20) + 1]) {
            let (k, bytes) = of(n).unwrap();
            assert!(k < SIZES && bytes >= n && bytes <= n + n / 4 + 1, "{n}: {k} {bytes}");
            assert_eq!(of(bytes), Some((k, bytes)), "{n}");
            if n < 4 << 20 && n > last {
                assert!(k >= of(last.max(LEAST)).unwrap().0);
                last = n;
            }
        }
    }

    #[test]
    fn many_threads_keep_their_blocks_apart() {
        let all = Blocks::new();
        std::thread::scope(|s| {
            for t in 0..8u8 {
                let all = &all;
                s.spawn(move || {
                    let mut held: Vec<(*mut u8, Layout, u8)> = Vec::new();
                    for k in 0..4000usize {
                        let l = Layout::from_size_align(LEAST + (k * 7919 + t as usize * 131) % 90_000, 8).unwrap();
                        let mark = t.wrapping_mul(31).wrapping_add(k as u8);
                        // SAFETY: each block is written, read and given back with its own layout.
                        unsafe {
                            let at = if k % 3 == 0 { all.alloc_zeroed(l) } else { all.alloc(l) };
                            assert!(k % 3 != 0 || (0..l.size()).step_by(501).all(|i| *at.add(i) == 0));
                            at.write_bytes(mark, l.size());
                            held.push((at, l, mark));
                            if held.len() > 12 {
                                let (at, l, mark) = held.swap_remove(k % 12);
                                assert!((0..l.size()).step_by(97).all(|i| *at.add(i) == mark));
                                let to = Layout::from_size_align(l.size() * 2, 8).unwrap();
                                let at = all.realloc(at, l, to.size());
                                assert!((0..l.size()).step_by(97).all(|i| *at.add(i) == mark));
                                all.dealloc(at, to);
                            }
                        }
                    }
                    // SAFETY: as above.
                    held.into_iter().for_each(|(at, l, _)| unsafe { all.dealloc(at, l) });
                });
            }
        });
    }
}
