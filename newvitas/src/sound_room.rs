// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! The decoded sounds' own memory: one block of the heap in pieces of [`PIECE`], what `nvv_audio::Samples` are made of.
//!
//! In 38 minutes of places 1,943 effects were decoded, dropped and decoded again, 874 MiB of these pieces. They lay among
//! what stays, and where one had been something small settled: the heap had 16 MiB free and not one piece of 256 KiB (Vita,
//! hourq3-s47, 2026-12-28). Here a piece is only ever followed by another. When all are in use the heap is asked as before;
//! `nvv_game::sound` holds what it keeps within [`BYTES`].
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::{Acquire, Relaxed, Release}};

/// As `nvv_audio` cuts them.
pub const PIECE: usize = 32 << 10;
/// The player's own sounds, kept from the start, are 11 MiB; the rest is for the last ones heard.
pub const BYTES: usize = 20 << 20;
const PIECES: usize = BYTES / PIECE;

/// Where it lies (0: none).
static BASE: AtomicUsize = AtomicUsize::new(0);
/// The pieces in use, a bit each.
static USED: [AtomicU32; PIECES / 32] = [const { AtomicU32::new(0) }; PIECES / 32];

/// Takes the block, once.
pub fn open() {
    if BASE.load(Relaxed) == 0 {
        // SAFETY: a plain block, its size not 0, kept for good.
        BASE.store(unsafe { System.alloc(Layout::from_size_align_unchecked(BYTES, 64)) } as usize, Release);
        // 1 MiB for the lines and the music, which nobody keeps.
        nvv_game::sound::set_room(BYTES - (1 << 20));
    }
}

/// Whether `p` came from here.
#[inline]
pub fn holds(p: *mut u8) -> bool {
    let base = BASE.load(Relaxed);
    base != 0 && (p as usize).wrapping_sub(base) < BYTES
}

/// A piece for `l`, when it is one; null: ask the heap.
#[inline]
pub fn take(l: Layout) -> *mut u8 {
    if l.size() != PIECE || l.align() > 64 {
        return std::ptr::null_mut();
    }
    let base = BASE.load(Acquire);
    if base == 0 {
        return std::ptr::null_mut();
    }
    for (k, w) in USED.iter().enumerate() {
        let mut now = w.load(Relaxed);
        while now != u32::MAX {
            let bit = (!now).trailing_zeros();
            match w.compare_exchange_weak(now, now | 1 << bit, Acquire, Relaxed) {
                Ok(_) => return (base + (k * 32 + bit as usize) * PIECE) as *mut u8,
                Err(n) => now = n,
            }
        }
    }
    std::ptr::null_mut()
}

/// Piece `p` ([`holds`]) is given back.
pub fn give(p: *mut u8) {
    let k = (p as usize - BASE.load(Relaxed)) / PIECE;
    USED[k / 32].fetch_and(!(1 << (k % 32)), Release);
}

/// What is free here.
#[cfg(any(test, feature = "devscript"))]
pub fn free() -> usize {
    USED.iter().map(|w| w.load(Relaxed).count_zeros() as usize).sum::<usize>() * PIECE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_piece_is_used_again_and_nothing_else_comes_here() {
        let l = |n: usize| Layout::from_size_align(n, 2).unwrap();
        // (Not opened in the other tests: what they take comes from the heap.)
        assert!(BASE.load(Relaxed) != 0 || take(l(PIECE)).is_null(), "closed");
        open();
        assert!(take(l(PIECE - 2)).is_null() && take(l(PIECE + 2)).is_null());
        let mut all: Vec<*mut u8> = Vec::new();
        loop {
            let p = take(l(PIECE));
            if p.is_null() {
                break;
            }
            assert!(holds(p));
            all.push(p);
        }
        // Another test's thread may have one or two meanwhile.
        assert!(all.len() > PIECES - 8 && free() == 0, "{} of {PIECES}", all.len());
        let base = BASE.load(Relaxed);
        assert!(!holds((base + BYTES) as *mut u8) && !holds((base - 1) as *mut u8));
        for (i, p) in all.iter().enumerate() {
            // SAFETY: each is this test's own, `PIECE` bytes.
            unsafe { p.write_bytes(i as u8, PIECE) };
        }
        assert!(all.iter().enumerate().all(|(i, p)| unsafe { p.read() == i as u8 && p.add(PIECE - 1).read() == i as u8 }), "none lies in another");
        let again = all[7];
        give(again);
        assert_eq!(take(l(PIECE)), again);
        all.iter().for_each(|p| give(*p));
        assert!(free() > BYTES - 8 * PIECE);
    }
}
