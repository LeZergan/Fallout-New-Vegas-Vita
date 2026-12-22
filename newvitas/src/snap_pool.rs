// SPDX-License-Identifier: GPL-3.0-or-later
//! The game data's own memory. `cooked/game.snap` becomes about a million small blocks that
//! are never given back. Through the common path each was rounded up to a power of two
//! (`small_cache`) and given newlib's head, and the thread making them held the heap's one
//! lock against everybody else (so the data was read only once the boot was over).
//!
//! Here they come out of one block of the heap, taken before the reading and cut to what was
//! used after it: in steps of 8 bytes, without heads or a lock, by the reading thread only
//! (told by its stack). What it gives back while reading it uses again; blocks over
//! [`MOST`] bytes, and all once the pool is full, go the common way.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicUsize, Ordering::{Acquire, Relaxed, Release}};

/// Blocks up to this many bytes come from the pool.
pub const MOST: usize = 512;
const CLASSES: usize = MOST / 8 + 1;

/// Where the pool lies (0: none) and how long it is. Both stay after the reading: a block's
/// address says whose it is.
static BASE: AtomicUsize = AtomicUsize::new(0);
static LEN: AtomicUsize = AtomicUsize::new(0);
/// The reading thread's stack while it reads: from `STACK.0` on for `STACK.1` bytes (0: closed).
static STACK_LOW: AtomicUsize = AtomicUsize::new(0);
static STACK_LEN: AtomicUsize = AtomicUsize::new(0);

struct Lists { next: usize, end: usize, free: [usize; CLASSES], full: bool }
struct Cell(UnsafeCell<Lists>);
// SAFETY: only the reading thread touches the lists, between `open` and `close`.
unsafe impl Sync for Cell {}
static LISTS: Cell = Cell(UnsafeCell::new(Lists { next: 0, end: 0, free: [0; CLASSES], full: false }));

/// Where the stack stands just under the caller. Never inlined: called from one frame it
/// always says the same, from what that frame calls something lower.
#[inline(never)]
pub fn mark() -> usize {
    let mark = 0u8;
    std::hint::black_box(std::ptr::addr_of!(mark)) as usize
}

/// Whether the caller is the reading thread, while it reads.
#[inline]
fn mine() -> bool {
    let len = STACK_LEN.load(Acquire);
    len != 0 && mark().wrapping_sub(STACK_LOW.load(Relaxed)) < len
}

/// Whether block `p` is of the pool.
#[inline]
pub fn holds(p: *mut u8) -> bool {
    (p as usize).wrapping_sub(BASE.load(Relaxed)) < LEN.load(Relaxed)
}

/// The step a block of `l` takes, when the pool serves such.
#[inline]
fn class(l: Layout) -> Option<usize> {
    (l.size() != 0 && l.size() <= MOST && l.align() <= 8).then(|| l.size().div_ceil(8))
}

/// A block for `l`; null when it is not the pool's to give.
#[inline]
pub fn take(l: Layout) -> *mut u8 {
    if !mine() {
        return std::ptr::null_mut();
    }
    let Some(k) = class(l) else { return std::ptr::null_mut() };
    // SAFETY: this is the reading thread and the pool is open.
    unsafe {
        let s = &mut *LISTS.0.get();
        let head = s.free[k];
        if head != 0 {
            s.free[k] = *(head as *const usize);
            return head as *mut u8;
        }
        if s.end - s.next < k * 8 {
            s.full = true;
            return std::ptr::null_mut();
        }
        let p = s.next;
        s.next += k * 8;
        p as *mut u8
    }
}

/// Block `p` ([`holds`]) of layout `l` is given back: used again by the reading; after it, or
/// from another thread, it stays where it is (the game data is kept for good).
#[inline]
pub fn give(p: *mut u8, l: Layout) {
    if !mine() {
        return;
    }
    let Some(k) = class(l) else { return };
    // SAFETY: this is the reading thread, and `p` a block of `k` steps nobody uses.
    unsafe {
        let s = &mut *LISTS.0.get();
        *(p as *mut usize) = s.free[k];
        s.free[k] = p as usize;
    }
}

/// Whether a block of `l` still fits where it is with `n` bytes.
#[inline]
pub fn fits(l: Layout, n: usize) -> bool {
    n != 0 && l.size().div_ceil(8) == n.div_ceil(8)
}

/// Takes `bytes` of the heap for what this thread makes until [`close`]; `stack` is its
/// stack's size, `top` the [`mark`] of the frame that opens and closes. Once in a run. False
/// when there is no such block: all goes the common way.
pub fn open(bytes: usize, stack: usize, top: usize) -> bool {
    if BASE.load(Relaxed) != 0 || bytes < 4096 {
        return false;
    }
    let bytes = bytes & !7;
    // SAFETY: a plain block of the heap, its size not 0.
    let p = unsafe { System.alloc(Layout::from_size_align_unchecked(bytes, 8)) } as usize;
    if p == 0 {
        return false;
    }
    // SAFETY: closed, so nobody touches the lists.
    unsafe { *LISTS.0.get() = Lists { next: p, end: p + bytes, free: [0; CLASSES], full: false } };
    BASE.store(p, Relaxed);
    LEN.store(bytes, Relaxed);
    STACK_LOW.store((top + 1).saturating_sub(stack), Relaxed);
    STACK_LEN.store(stack, Release);
    true
}

/// The reading is done: the pool's unused end goes back to the heap. The bytes used, and
/// whether it was too small.
pub fn close() -> Option<(usize, bool)> {
    if !mine() {
        return None;
    }
    STACK_LEN.store(0, Release);
    let base = BASE.load(Relaxed);
    // SAFETY: this was the reading thread, and the pool is closed.
    let (used, full) = unsafe { let s = &*LISTS.0.get(); (s.next - base, s.full) };
    let keep = used.max(8);
    let old = LEN.load(Relaxed);
    if keep < old {
        LEN.store(keep, Relaxed);
        // newlib cuts a block to a smaller size where it is. Should one ever move, the blocks
        // in it would be lost: the C call is asked only there.
        #[cfg(target_os = "vita")]
        unsafe {
            let q = System.realloc(base as *mut u8, Layout::from_size_align_unchecked(old, 8), keep);
            if q as usize != base {
                crate::log::out_of_memory(keep);
                std::process::abort();
            }
        }
    }
    Some((used, full))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_readers_small_blocks_come_from_the_pool_and_nobody_elses_do() {
        const STACK: usize = 256 * 1024;
        let l = |n: usize| Layout::from_size_align(n, 4).unwrap();
        std::thread::Builder::new().stack_size(1024 * 1024).spawn(move || {
            assert!(take(l(24)).is_null(), "closed");
            assert!(open(64 * 1024, STACK, mark()));
            assert!(!open(64 * 1024, STACK, mark()), "once");
            let (a, b) = (take(l(20)), take(l(9)));
            assert!(holds(a) && holds(b));
            assert_eq!(b as usize - a as usize, 24, "steps of 8, no heads");
            assert!(fits(l(20), 24) && !fits(l(20), 25) && !fits(l(20), 0));
            assert!(take(l(MOST + 1)).is_null() && take(Layout::from_size_align(16, 16).unwrap()).is_null());
            give(a, l(20));
            assert_eq!(take(l(17)), a, "used again");
            let from = b as usize;
            std::thread::spawn(move || {
                assert!(take(l(24)).is_null(), "another thread's");
                assert!(holds(from as *mut u8));
                give(from as *mut u8, l(9));
            }).join().unwrap();
            assert_ne!(take(l(9)), b, "what another thread gave back stays");
            while !take(l(512)).is_null() {}
            let (used, full) = close().unwrap();
            assert!(full && used <= 64 * 1024 && used > 63 * 1024);
            assert!(take(l(24)).is_null() && close().is_none());
            assert!(holds(a), "still told by its address");
        }).unwrap().join().unwrap();
    }
}
