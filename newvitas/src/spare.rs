// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! The last resort of the heap: one block taken before anything else, out of which come the
//! blocks the heap has no whole piece for. After some hundred places the free memory lies in
//! many small pieces: with 67 of 288 MiB free a room's 2.1 MB of vertices found none, and the
//! game ended (Vita run r17q2, 2026-12-27). What asks for so much gives it back soon (a file
//! being read, vertices on their way to the GPU), so the block is whole again in a moment.
//!
//! In steps of [`STEP`]; `crate::mem::Guarded` asks here only once the heap has refused, and
//! [`needed`] tells `crate::mem::balance` to let go of what may go.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::{Acquire, Relaxed, Release}};

/// How much: four of the largest pages of a room (64 Ki vertices), and a little.
pub const BYTES: usize = 10 << 20;
const STEP: usize = 64 << 10;
const STEPS: usize = BYTES / STEP;
/// Small ones have slots of their own behind the steps: a whole step for each of some hundred names and lists filled the
/// block while there was little in it (Vita, 2026-12-28).
const SLOT: usize = 1 << 10;
const SLOTS: usize = 256;

/// Where the block lies (0: none yet).
static BASE: AtomicUsize = AtomicUsize::new(0);
static BUSY: AtomicBool = AtomicBool::new(false);
/// Steps in use, how often it was asked since [`needed`], and what was asked for last.
static USED: AtomicU32 = AtomicU32::new(0);
static ASKED: AtomicU32 = AtomicU32::new(0);
static LAST: AtomicUsize = AtomicUsize::new(0);

/// How many steps the block that begins at each has, 0: none begins there.
struct Steps(UnsafeCell<[u8; STEPS]>);
// SAFETY: only touched with [`BUSY`] held.
unsafe impl Sync for Steps {}
static TAKEN: Steps = Steps(UnsafeCell::new([0; STEPS]));

fn with<R>(f: impl FnOnce(&mut [u8; STEPS]) -> R) -> R {
    while BUSY.compare_exchange_weak(false, true, Acquire, Relaxed).is_err() {
        // The Vita shares no time between threads: one of a lower priority may hold it.
        std::thread::sleep(std::time::Duration::from_micros(50));
    }
    // SAFETY: the flag is ours.
    let r = f(unsafe { &mut *TAKEN.0.get() });
    BUSY.store(false, Release);
    r
}

/// The small slots in use, a bit each.
static SMALL: [AtomicU32; SLOTS / 32] = [const { AtomicU32::new(0) }; SLOTS / 32];

fn take_slot() -> Option<usize> {
    for (k, w) in SMALL.iter().enumerate() {
        let mut now = w.load(Relaxed);
        while now != u32::MAX {
            let bit = (!now).trailing_zeros();
            match w.compare_exchange_weak(now, now | 1 << bit, Acquire, Relaxed) {
                Ok(_) => return Some(k * 32 + bit as usize),
                Err(n) => now = n,
            }
        }
    }
    None
}

/// The small slot `p` ([`holds`]) begins, if it does.
fn slot_of(p: *mut u8) -> Option<usize> {
    (p as usize - BASE.load(Relaxed)).checked_sub(BYTES).map(|at| at / SLOT)
}

/// Takes the block, once, as the first of the heap's.
pub fn open() {
    if BASE.load(Relaxed) == 0 {
        // SAFETY: a plain block, its size not 0, kept for good.
        BASE.store(unsafe { System.alloc(Layout::from_size_align_unchecked(BYTES + SLOTS * SLOT, 4096)) } as usize, Release);
    }
}

/// Whether `p` came from here.
#[inline]
pub fn holds(p: *mut u8) -> bool {
    let base = BASE.load(Relaxed);
    base != 0 && (p as usize).wrapping_sub(base) < BYTES + SLOTS * SLOT
}

/// A block for `l`, null when there is no room either.
#[cold]
pub fn take(l: Layout) -> *mut u8 {
    let base = BASE.load(Acquire);
    let n = l.size().div_ceil(STEP);
    if base == 0 || n == 0 || n > STEPS || l.align() > 4096 {
        return std::ptr::null_mut();
    }
    ASKED.fetch_add(1, Relaxed);
    LAST.store(l.size(), Relaxed);
    if l.size() <= SLOT && l.align() <= SLOT {
        if let Some(k) = take_slot() {
            return (base + BYTES + k * SLOT) as *mut u8;
        }
    }
    with(|t| {
        let mut at = 0;
        while at + n <= STEPS {
            // The next one in use behind `at`.
            match (at..at + n).find(|&i| t[i] != 0) {
                Some(i) => at = i + t[i] as usize,
                None => {
                    t[at] = n as u8;
                    USED.fetch_add(n as u32, Relaxed);
                    return (base + at * STEP) as *mut u8;
                }
            }
        }
        std::ptr::null_mut()
    })
}

/// Block `p` ([`holds`]) is given back.
#[cold]
pub fn give(p: *mut u8) {
    if let Some(k) = slot_of(p) {
        SMALL[k / 32].fetch_and(!(1 << (k % 32)), Release);
        return;
    }
    let at = (p as usize - BASE.load(Relaxed)) / STEP;
    with(|t| USED.fetch_sub(std::mem::take(&mut t[at]) as u32, Relaxed));
}

/// Whether block `p` ([`holds`]) has room for `n` bytes where it is.
#[cold]
pub fn fits(p: *mut u8, n: usize) -> bool {
    if slot_of(p).is_some() {
        return n <= SLOT;
    }
    let at = (p as usize - BASE.load(Relaxed)) / STEP;
    with(|t| n <= t[at] as usize * STEP)
}

/// How often the heap had no piece since the last call, the last size asked for, and the bytes
/// still out of this block.
pub fn needed() -> (u32, usize, usize) {
    (ASKED.swap(0, Relaxed), LAST.load(Relaxed), USED.load(Relaxed) as usize * STEP)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_the_heap_has_no_piece_for_come_from_the_spare_one_and_go_back() {
        let l = |n: usize| Layout::from_size_align(n, 8).unwrap();
        assert!(take(l(100)).is_null(), "not open");
        open();
        let first = BASE.load(Relaxed);
        open();
        assert_eq!(BASE.load(Relaxed), first, "once");
        // The room's vertices of the crash, four times over.
        let four: Vec<*mut u8> = (0..4).map(|_| take(l(2_154_422))).collect();
        assert!(four.iter().all(|p| holds(*p)));
        for (i, p) in four.iter().enumerate() {
            // SAFETY: `p` is a block of that size.
            unsafe { p.write_bytes(i as u8 + 1, 2_154_422) };
        }
        for (i, p) in four.iter().enumerate() {
            let ends = unsafe { (p.read(), p.add(2_154_421).read()) };
            assert_eq!(ends, (i as u8 + 1, i as u8 + 1), "none lies in another");
        }
        assert!(take(l(BYTES / 4)).is_null(), "full for so much");
        let small = take(l(SLOT + 1));
        assert!(holds(small) && fits(small, STEP) && !fits(small, STEP + 1));
        // The small ones beside the steps, till their slots are out.
        let slots: Vec<*mut u8> = (0..SLOTS).map(|_| take(l(10))).collect();
        assert!(slots.iter().all(|&p| holds(p) && p as usize >= first + BYTES && fits(p, SLOT) && !fits(p, SLOT + 1)));
        assert_eq!(slots.iter().collect::<std::collections::HashSet<_>>().len(), SLOTS);
        let over = take(l(10));
        assert!((over as usize) < first + BYTES && fits(over, STEP));
        give(over);
        slots.iter().for_each(|p| give(*p));
        assert_eq!(take(l(10)), slots[0]);
        give(slots[0]);
        let _ = needed();
        // A gap is used again, and by no more than fits in it.
        give(four[1]);
        assert!(take(l(33 * STEP + 1)).is_null());
        assert_eq!(take(l(33 * STEP)), four[1]);
        assert_eq!(needed(), (2, 33 * STEP, (4 * 33 + 1) * STEP));
        four.iter().for_each(|p| give(*p));
        give(small);
        assert_eq!(needed(), (0, 33 * STEP, 0));
        let whole = take(l(BYTES));
        assert_eq!(whole as usize, first);
        assert!(take(Layout::from_size_align(8, 8192).unwrap()).is_null() && !holds((first + BYTES + SLOTS * SLOT) as *mut u8));
        give(whole);
    }
}
