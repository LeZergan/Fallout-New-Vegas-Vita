//! Who holds the memory, for the test builds: every live block of [`BIG`] bytes and more with
//! the code addresses found on its maker's stack, and the smaller ones' bytes by size. The
//! script's `who <name>` writes them to `who-<name>.txt` beside the log; the names are looked up
//! on the PC in the unstripped program (`tools/memwho.py`).

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

/// Smaller blocks are only summed up.
const BIG: usize = 8 * 1024;
/// Blocks followed at once, and the addresses kept of each.
const MOST: usize = 8192;
const DEEP: usize = 14;

#[derive(Clone, Copy)]
struct Block {
    p: usize,
    bytes: u32,
    calls: [u32; DEEP],
}

struct Table(core::cell::UnsafeCell<[Block; MOST]>);
// SAFETY: only touched with [`BUSY`] held.
unsafe impl Sync for Table {}
static TABLE: Table = Table(core::cell::UnsafeCell::new([Block { p: 0, bytes: 0, calls: [0; DEEP] }; MOST]));
static BUSY: AtomicBool = AtomicBool::new(false);
/// Live bytes of the smaller blocks, by the power of two they fit in, and their number.
static SMALL: [(AtomicIsize, AtomicIsize); 14] = [const { (AtomicIsize::new(0), AtomicIsize::new(0)) }; 14];

fn with<R>(f: impl FnOnce(&mut [Block; MOST]) -> R) -> R {
    while BUSY.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        // SAFETY: a plain wait: a thread of a lower priority may hold the table.
        unsafe { crate::sys::sceKernelDelayThread(50) };
    }
    // SAFETY: the flag is ours.
    let r = f(unsafe { &mut *TABLE.0.get() });
    BUSY.store(false, Ordering::Release);
    r
}

fn slot(p: usize) -> usize {
    (p >> 3).wrapping_mul(0x9E37_79B1) >> 7 & (MOST - 1)
}

/// How far from its slot a block may lie.
const REACH: usize = 256;

pub fn made(p: *mut u8, bytes: usize) {
    if p.is_null() {
        return;
    }
    if bytes < BIG {
        let k = bytes.max(1).next_power_of_two().trailing_zeros() as usize;
        SMALL[k].0.fetch_add(bytes as isize, Ordering::Relaxed);
        SMALL[k].1.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let mut calls = [0u32; DEEP];
    crate::log::callers(&mut calls);
    let p = p as usize;
    with(|t| {
        if let Some(b) = (0..REACH).map(|i| (slot(p) + i) & (MOST - 1)).find(|&i| t[i].p == 0) {
            t[b] = Block { p, bytes: bytes as u32, calls };
        }
    });
}

pub fn gone(p: *mut u8, bytes: usize) {
    if bytes < BIG {
        let k = bytes.max(1).next_power_of_two().trailing_zeros() as usize;
        SMALL[k].0.fetch_sub(bytes as isize, Ordering::Relaxed);
        SMALL[k].1.fetch_sub(1, Ordering::Relaxed);
        return;
    }
    let p = p as usize;
    with(|t| {
        if let Some(b) = (0..REACH).map(|i| (slot(p) + i) & (MOST - 1)).find(|&i| t[i].p == p) {
            t[b].p = 0;
        }
    });
}

/// Writes them all to `path`.
pub fn write(path: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut out = std::io::BufWriter::with_capacity(4096, std::fs::File::create(path)?);
    // SAFETY: the C library's own count.
    let heap = unsafe { crate::sys::mallinfo() };
    writeln!(out, "heap {} free {}", heap.uordblks, heap.fordblks)?;
    for (k, s) in SMALL.iter().enumerate() {
        writeln!(out, "small {} {} {}", 1usize << k, s.0.load(Ordering::Relaxed), s.1.load(Ordering::Relaxed))?;
    }
    // One at a time: the writing itself may allocate.
    for i in 0..MOST {
        let b = with(|t| t[i]);
        if b.p != 0 {
            write!(out, "big {:x} {}", b.p, b.bytes)?;
            for c in b.calls.iter().take_while(|c| **c != 0) {
                write!(out, " {c:x}")?;
            }
            writeln!(out)?;
        }
    }
    out.flush()
}
