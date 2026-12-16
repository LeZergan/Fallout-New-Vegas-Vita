// SPDX-License-Identifier: GPL-3.0-or-later
//! The small-block cache in front of the system allocator, as the Rust port has it
//! (`vita/nvv-game/src/decode_arena.rs`, `mod small_cache`, R26 2026-11-15; brought over
//! unchanged, 2026-12-16). On the Vita every small allocation went through newlib's malloc
//! behind one global lock; device traces showed frame-thread stages taking 4-5x longer
//! while a worker allocated. Blocks up to `CLASS_MAX` bytes with alignment <= 8 are rounded
//! to power-of-two classes and recycled through 16 striped free lists, the stripe picked by
//! the caller's stack region and taken with a try-lock (a contended stripe falls back to the
//! system allocator, so the mapping of threads to stripes never matters for correctness).
//! Each list keeps at most `PER_CLASS` blocks (<= ~1.5 MiB held in total), surplus is freed
//! at once.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, Ordering::{Acquire, Release}};
pub const CLASS_MAX: usize = 512;
const CLASSES: usize = 6; // 16, 32, 64, 128, 256, 512
const STRIPES: usize = 16;
const PER_CLASS: u16 = 32;
pub struct Stripe { busy: AtomicBool, heads: UnsafeCell<[usize; CLASSES]>, counts: UnsafeCell<[u16; CLASSES]> }
// SAFETY: the cells are only touched while `busy` is held (acquire/release).
unsafe impl Sync for Stripe {}
#[allow(clippy::declare_interior_mutable_const)]
const EMPTY: Stripe = Stripe { busy: AtomicBool::new(false), heads: UnsafeCell::new([0; CLASSES]), counts: UnsafeCell::new([0; CLASSES]) };
static STRIPE_TABLE: [Stripe; STRIPES] = [EMPTY; STRIPES];
#[inline]
pub fn class_of(layout: Layout) -> Option<(usize, usize)> {
    if layout.size() == 0 || layout.size() > CLASS_MAX || layout.align() > 8 { return None; }
    let size = layout.size().next_power_of_two().max(16);
    Some((size.trailing_zeros() as usize - 4, size))
}
#[inline(never)]
fn stripe() -> &'static Stripe {
    let marker = 0u8;
    let sp = std::ptr::addr_of!(marker) as usize;
    &STRIPE_TABLE[(sp >> 18) % STRIPES]
}
/// A cached block of `class`, or null.
#[inline]
pub fn take(class: usize) -> *mut u8 {
    let s = stripe();
    if s.busy.swap(true, Acquire) { return std::ptr::null_mut(); }
    // SAFETY: `busy` is held; list entries are blocks of this class whose first
    // word holds the next entry.
    let p = unsafe {
        let heads = &mut *s.heads.get();
        let head = heads[class];
        if head != 0 {
            heads[class] = *(head as *const usize);
            (*s.counts.get())[class] -= 1;
        }
        head as *mut u8
    };
    s.busy.store(false, Release);
    p
}
/// Keeps `p` (a block of `class`) for reuse; false when the list is full or busy.
#[inline]
pub fn keep(p: *mut u8, class: usize) -> bool {
    let s = stripe();
    if s.busy.swap(true, Acquire) { return false; }
    // SAFETY: `busy` is held; `p` is an unused block of at least 16 bytes.
    let kept = unsafe {
        let counts = &mut *s.counts.get();
        if counts[class] >= PER_CLASS { false } else {
            let heads = &mut *s.heads.get();
            *(p as *mut usize) = heads[class];
            heads[class] = p as usize;
            counts[class] += 1;
            true
        }
    };
    s.busy.store(false, Release);
    kept
}
/// A fresh class block from the system allocator (the game takes it through
/// `mem::Guarded::system`, which frees the kept files when the heap is full).
#[allow(dead_code)]
#[inline]
pub unsafe fn alloc(size: usize) -> *mut u8 {
    // SAFETY: class sizes are powers of two >= 16 with alignment 8.
    unsafe { System.alloc(Layout::from_size_align_unchecked(size, 8)) }
}
#[inline]
pub unsafe fn free(p: *mut u8, size: usize) {
    // SAFETY: `p` came from `alloc(size)`.
    unsafe { System.dealloc(p, Layout::from_size_align_unchecked(size, 8)) }
}
