//! Test builds only: the console froze whole, its card and its cable's services with it, at a
//! launch (2026-12-22) and under a loading screen (2026-12-24), and left no line in the log.
//! While the main thread stands still for [`LATE_US`] a thread ahead of all others writes onto the
//! picture itself what each thread does, whether the card answers and which cores give time to
//! a thread behind all others: the video over the cable shows it even then.
//!
//! `ux0:data/newvitas/lab.txt` (words) switches what is suspected off for a run ([`lab`]).

#![cfg_attr(not(target_os = "vita"), allow(dead_code, unused_imports))]

use crate::cpu::RunSample;
use crate::sys;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

const LATE_US: u64 = 4_000_000;
/// When the main thread was last heard of (0: not in its frames yet).
static BEAT: AtomicU64 = AtomicU64::new(0);
/// When the card last answered.
static CARD: AtomicU64 = AtomicU64::new(0);
/// Turns of the thread behind all others on each core.
static CORES: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];

/// Whether lab.txt names `word`.
pub fn lab(word: &str) -> bool {
    static WORDS: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    WORDS.get_or_init(|| std::fs::read_to_string("ux0:data/newvitas/lab.txt").unwrap_or_default()).split_whitespace().any(|w| w == word)
}

pub fn beat() {
    BEAT.store(crate::now_us(), Relaxed);
}

/// 3 by 5 dots, a row's three bits from the left, the top row first.
fn glyph(c: u8) -> [u8; 5] {
    const DIGITS: [[u8; 5]; 10] = [[7, 5, 5, 5, 7], [2, 6, 2, 2, 7], [7, 1, 7, 4, 7], [7, 1, 3, 1, 7], [5, 5, 7, 1, 1], [7, 4, 7, 1, 7], [7, 4, 7, 5, 7], [7, 1, 1, 2, 2], [7, 5, 7, 5, 7], [7, 5, 7, 1, 7]];
    const LETTERS: [[u8; 5]; 26] = [
        [2, 5, 7, 5, 5], [6, 5, 6, 5, 6], [3, 4, 4, 4, 3], [6, 5, 5, 5, 6], [7, 4, 6, 4, 7], [7, 4, 6, 4, 4], [3, 4, 5, 5, 3], [5, 5, 7, 5, 5], [7, 2, 2, 2, 7],
        [1, 1, 1, 5, 2], [5, 5, 6, 5, 5], [4, 4, 4, 4, 7], [5, 7, 7, 5, 5], [6, 5, 5, 5, 5], [2, 5, 5, 5, 2], [6, 5, 6, 4, 4], [2, 5, 5, 6, 3], [6, 5, 6, 5, 5],
        [3, 4, 2, 1, 6], [7, 2, 2, 2, 2], [5, 5, 5, 5, 7], [5, 5, 5, 5, 2], [5, 5, 7, 7, 5], [5, 5, 2, 5, 5], [5, 5, 2, 2, 2], [7, 1, 2, 4, 7],
    ];
    match c.to_ascii_uppercase() {
        c @ b'0'..=b'9' => DIGITS[(c - b'0') as usize],
        c @ b'A'..=b'Z' => LETTERS[(c - b'A') as usize],
        b':' => [0, 2, 0, 2, 0],
        b'.' => [0, 0, 0, 0, 2],
        b'-' => [0, 0, 7, 0, 0],
        b'_' => [0, 0, 0, 0, 7],
        b'/' => [1, 1, 2, 4, 4],
        _ => [0; 5],
    }
}

#[cfg(target_os = "vita")]
/// `text` in white on black on line `row` of the picture the display shows now.
fn put(row: usize, text: &str) {
    const DOT: usize = 3;
    // SAFETY: a plain struct the system fills in.
    let mut fb: sys::SceDisplayFrameBuf = unsafe { std::mem::zeroed() };
    fb.size = std::mem::size_of::<sys::SceDisplayFrameBuf>() as u32;
    if unsafe { sys::sceDisplayGetFrameBuf(&mut fb, 1) } < 0 || fb.base.is_null() {
        return;
    }
    let (width, height, pitch) = (fb.width as usize, fb.height as usize, fb.pitch as usize);
    let top = 6 + row * (6 * DOT);
    if top + 6 * DOT > height {
        return;
    }
    for y in 0..6 * DOT {
        // SAFETY: a row of the picture shown, `pitch` pixels of 4 bytes apart.
        let line = unsafe { (fb.base as *mut u32).add((top + y) * pitch) };
        for x in 0..width {
            let (k, dot) = (x / (4 * DOT), x / DOT % 4);
            let on = dot < 3 && y / DOT < 5 && text.as_bytes().get(k).is_some_and(|&c| glyph(c)[y / DOT] >> (2 - dot) & 1 == 1);
            unsafe { std::ptr::write_volatile(line.add(x), if on { 0xFFFF_FFFF } else { 0xFF00_0000 }) };
        }
    }
}

#[cfg(target_os = "vita")]
fn thread(name: &str, priority: i32, mask: i32, run: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name(name.into()).stack_size(32 * 1024).spawn(move || {
        unsafe {
            sys::sceKernelChangeThreadCpuAffinityMask(sys::sceKernelGetThreadId(), mask);
            sys::sceKernelChangeThreadPriority(0, priority);
        }
        run()
    });
}

#[cfg(target_os = "vita")]
pub fn start(main: i32) {
    let cores = if crate::cpu::has_core3() { 4 } else { 3 };
    let all = (0..cores).fold(0, |m, c| m | crate::cpu::core_mask(c));
    for core in 0..cores {
        thread("nv_low", 190, crate::cpu::core_mask(core), move || loop {
            CORES[core].fetch_add(1, Relaxed);
            unsafe { sys::sceKernelDelayThread(100_000) };
        });
    }
    thread("nv_card", 100, all, || loop {
        if std::fs::metadata("ux0:data/newvitas/settings.txt").is_ok() {
            CARD.store(crate::now_us(), Relaxed);
        }
        unsafe { sys::sceKernelDelayThread(500_000) };
    });
    thread("nv_box", 65, all, move || {
        let mut text = String::with_capacity(256);
        let mut ran = [0u64; crate::stallwatch::MOST + 1];
        let (mut cores_before, mut turn) = ([0u32; 4], 0u32);
        loop {
            unsafe { sys::sceKernelDelayThread(1_000_000) };
            let (now, beat) = (crate::now_us(), BEAT.load(Relaxed));
            if beat == 0 || now.saturating_sub(beat) < LATE_US {
                continue;
            }
            turn += 1;
            text.clear();
            let _ = write!(text, "{turn} AT {} MAIN LATE {} CARD {} LOW", now / 1_000_000, (now - beat) / 1_000_000, now.saturating_sub(CARD.load(Relaxed)) / 1_000_000);
            for (c, b) in CORES.iter().zip(&mut cores_before) {
                let n = c.load(Relaxed);
                let _ = write!(text, " {}", n.wrapping_sub(*b));
                *b = n;
            }
            let _ = write!(text, " {}", crate::log::last_part());
            put(0, &text);
            let mut row = 2;
            for k in 0..=crate::stallwatch::MOST {
                let id = if k == 0 { main } else { crate::stallwatch::thread_at(k - 1) };
                if id == 0 || (k > 0 && id == main) {
                    continue;
                }
                // Shown before the kernel is asked: it may be what never answers.
                text.clear();
                let _ = write!(text, "ASK {id:x}");
                put(1, &text);
                if let Some(s) = RunSample::read(id) {
                    text.clear();
                    s.describe(id, &mut text);
                    let _ = write!(text, " +{}", s.ran().saturating_sub(ran[k]) / 1000);
                    ran[k] = s.ran();
                    put(row, &text);
                    row += 1;
                }
            }
            put(1, "ASKED");
        }
    });
}
