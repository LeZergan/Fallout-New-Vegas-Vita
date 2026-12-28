// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! The last resort of the heap: one block taken before anything else, out of which come the
//! blocks the heap has no whole piece for. After some hundred places the free memory lies in
//! many small pieces: with 67 of 288 MiB free a room's 2.1 MB of vertices found none, and the
//! game ended (Vita run r17q2, 2026-12-27). What asks for so much gives it back soon (a file
//! being read, vertices on their way to the GPU), so the block is whole again in a moment.
//!
//! In steps of [`STEP`]; `crate::mem::Guarded` asks here once the heap has refused, and [`needed`]
//! tells `crate::mem::balance` to let go of what may go.
//!
//! Large pieces ([`LARGE`]) come from here first once the game runs ([`first`]). They lived in the heap among names, lists
//! and poses that stay, which break it up: after seven minutes of places one after the other its largest piece was
//! 0.5 MiB with 27 free, everything large came out of this block (10 MiB then), and three squares read at once, each
//! holding a part of it and waiting for more, ended the game (Vita, hourq-s44, 2026-12-28).
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::{Acquire, Relaxed, Release}};

/// How much: what three readers (squares, distance, horizon), one thing each, hold until it is on the GPU. Of 18 MiB the
/// nightstalkers' cave of Jacobstown (1.5 million triangles) had 14 in use, and a read of 2 MiB died once (crumb-s46).
pub const BYTES: usize = 22 << 20;
/// From this on a block comes from here first.
pub const LARGE: usize = 512 << 10;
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

/// Large pieces come from the heap as before (a test's comparison).
#[cfg(feature = "devscript")]
pub static AS_IT_WAS: AtomicBool = AtomicBool::new(false);

/// Breaks the heap's free memory into pieces of `kib` at most, as an hour of places does (a test); how many.
#[cfg(feature = "devscript")]
pub fn crumbs(kib: usize) -> usize {
    let l = Layout::from_size_align(kib << 10, 8).unwrap();
    let mut all = Vec::with_capacity(4096);
    // SAFETY: plain blocks; each is cut to its first bytes where it lies, which stay for good.
    unsafe {
        while all.len() < all.capacity() {
            let p = System.alloc(l);
            if p.is_null() {
                break;
            }
            all.push(p);
        }
        for p in &all {
            System.realloc(*p, l, 32);
        }
    }
    all.len()
}

/// Takes `mib` of the heap in pieces of 4 KiB, for good (a test); how many there were.
#[cfg(feature = "devscript")]
pub fn fill(mib: usize) -> usize {
    let l = Layout::from_size_align(4 << 10, 8).unwrap();
    // SAFETY: plain blocks, never given back.
    (0..mib * 256).take_while(|_| !std::hint::black_box(unsafe { System.alloc(l) }).is_null()).count() / 256
}

/// The game runs: what stays for good has been made ([`first`]).
static RUNS: AtomicBool = AtomicBool::new(false);

/// How many steps the block that begins at each has, 0: none begins there.
struct Steps(UnsafeCell<[u16; STEPS]>);
// SAFETY: only touched with [`BUSY`] held.
unsafe impl Sync for Steps {}
static TAKEN: Steps = Steps(UnsafeCell::new([0; STEPS]));

fn with<R>(f: impl FnOnce(&mut [u16; STEPS]) -> R) -> R {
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

/// From now on large pieces come from here first.
pub fn runs() {
    RUNS.store(true, Relaxed);
}

fn comes_first(l: Layout, runs: bool) -> bool {
    runs && l.size() >= LARGE
}

/// A block for a large `l`, before the heap is asked; null: ask the heap.
#[inline]
pub fn first(l: Layout) -> *mut u8 {
    if !comes_first(l, RUNS.load(Relaxed)) {
        return std::ptr::null_mut();
    }
    #[cfg(feature = "devscript")]
    if AS_IT_WAS.load(Relaxed) {
        return std::ptr::null_mut();
    }
    steps(l)
}

/// A block for `l` the heap has none for, null when there is no room here either.
#[cold]
pub fn take(l: Layout) -> *mut u8 {
    if BASE.load(Relaxed) == 0 || l.size() == 0 || l.size() > BYTES || l.align() > 4096 {
        return std::ptr::null_mut();
    }
    ASKED.fetch_add(1, Relaxed);
    LAST.store(l.size(), Relaxed);
    steps(l)
}

fn steps(l: Layout) -> *mut u8 {
    let base = BASE.load(Acquire);
    let n = l.size().div_ceil(STEP);
    if base == 0 || n == 0 || n > STEPS || l.align() > 4096 {
        return std::ptr::null_mut();
    }
    if l.size() <= SLOT && l.align() <= SLOT {
        if let Some(k) = take_slot() {
            return (base + BYTES + k * SLOT) as *mut u8;
        }
    }
    #[cfg(feature = "devscript")]
    let steps = if AS_IT_WAS.load(Relaxed) { (10 << 20) / STEP } else { STEPS };
    #[cfg(not(feature = "devscript"))]
    let steps = STEPS;
    with(|t| {
        let mut at = 0;
        while at + n <= steps {
            // The next one in use behind `at`.
            match (at..at + n).find(|&i| t[i] != 0) {
                Some(i) => at = i + t[i] as usize,
                None => {
                    t[at] = n as u16;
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

/// Block `p` ([`holds`]) needs only `n` bytes from now on: what lies behind them is free again.
#[cold]
pub fn trim(p: *mut u8, n: usize) {
    if slot_of(p).is_some() {
        return;
    }
    let at = (p as usize - BASE.load(Relaxed)) / STEP;
    with(|t| {
        let n = (n.div_ceil(STEP).max(1) as u16).min(t[at]);
        USED.fetch_sub((t[at] - n) as u32, Relaxed);
        t[at] = n;
    });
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

/// What is free here.
pub fn free() -> usize {
    BYTES - (USED.load(Relaxed) as usize * STEP).min(BYTES)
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
        let rest = take(l(BYTES - 4 * 33 * STEP - 2 * STEP));
        assert!(holds(rest) && take(l(3 * STEP)).is_null(), "full for so much");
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
        // All but one step: the four, the rest and the small one.
        assert_eq!(needed(), (2, 33 * STEP, (STEPS - 1) * STEP));
        four.iter().for_each(|p| give(*p));
        give(small);
        give(rest);
        assert_eq!(needed(), (0, 33 * STEP, 0));
        assert_eq!(free(), BYTES);
        // Large ones come from here first, once the game runs, and are not counted as refused.
        // (Not switched on here: the other tests' own large pieces would come from here meanwhile.)
        assert!(comes_first(l(LARGE), true) && !comes_first(l(LARGE), false) && !comes_first(l(LARGE - 1), true));
        let large = steps(l(LARGE));
        assert!(holds(large) && needed().0 == 0 && free() == BYTES - LARGE);
        trim(large, STEP + 1);
        assert!(free() == BYTES - 2 * STEP && fits(large, 2 * STEP) && !fits(large, 2 * STEP + 1));
        give(large);
        assert_eq!(free(), BYTES);
        let whole = take(l(BYTES));
        assert_eq!(whole as usize, first);
        assert!(take(Layout::from_size_align(8, 8192).unwrap()).is_null() && !holds((first + BYTES + SLOTS * SLOT) as *mut u8));
        give(whole);
    }
}
