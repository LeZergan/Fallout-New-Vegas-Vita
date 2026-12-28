// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! newlib's heap lock with a way out of priority inversion. The Vita's kernel shares no time
//! between threads: a background thread stopped inside `malloc` by busier ones kept the lock,
//! and with it every thread that wanted memory, for as long as they ran. Who waits longer than
//! [`PATIENCE_US`] lifts the thread that holds it over the others until it lets go. And who has
//! just let go of it and wants it again lets those go first who have waited that long.
//!
//! `__malloc_lock` and `__malloc_unlock` are wrapped by the linker (`build.rs`). Nothing here
//! allocates.

use core::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering::{Relaxed, SeqCst}};

const PATIENCE_US: u32 = 1000;
/// Behind the sound's mix (64) alone.
const LIFTED: c_int = 70;

#[repr(C, align(8))]
struct Work(core::cell::UnsafeCell<[i64; 4]>);
// SAFETY: only the kernel's calls touch it.
unsafe impl Sync for Work {}
static WORK: Work = Work(core::cell::UnsafeCell::new([0; 4]));

/// The thread lifted now and its own priority (`entry`), 0: none. Who takes an entry out gives the thread its
/// priority back: the thread itself as it lets go of the lock. Only the one that waited did that, once it ran
/// again: a thread lifted on the main thread's core kept it for as long as it worked, 50 to 104 ms with the lock
/// long free (the Vita, 2026-12-28).
static UP: AtomicU64 = AtomicU64::new(0);

fn entry(id: c_int, own: c_int) -> u64 {
    (id as u32 as u64) << 32 | own as u32 as u64
}

/// The thread of entry `e` has its own priority again, unless another has seen to it.
fn drop_back(e: u64) {
    if e != 0 && UP.compare_exchange(e, 0, SeqCst, Relaxed).is_ok() {
        unsafe { crate::sys::sceKernelChangeThreadPriority((e >> 32) as u32 as c_int, e as u32 as c_int) };
    }
}

/// Lifts thread `id`, whose own priority is `own`.
fn lift_up(id: c_int, own: c_int) {
    let new = entry(id, own);
    let old = UP.swap(new, SeqCst);
    if old != 0 && old != new {
        unsafe { crate::sys::sceKernelChangeThreadPriority((old >> 32) as u32 as c_int, old as u32 as c_int) };
    }
    if unsafe { crate::sys::sceKernelChangeThreadPriority(id, LIFTED) } >= 0 {
        LIFTS.fetch_add(1, Relaxed);
    }
    // It let go of the lock, and of the entry, before it was lifted.
    if UP.load(SeqCst) != new {
        unsafe { crate::sys::sceKernelChangeThreadPriority(id, own) };
    }
}

/// Nobody is lifted (a test's comparison, `crate::blackbox::lab`).
pub static LIFT_OFF: AtomicBool = AtomicBool::new(false);
static WAITS: AtomicU32 = AtomicU32::new(0);
static LIFTS: AtomicU32 = AtomicU32::new(0);
static WORST_US: AtomicU32 = AtomicU32::new(0);
/// A thread in [`wait_and_lift`] asks to be let in, once each [`PATIENCE_US`].
static ASKED: AtomicBool = AtomicBool::new(false);
/// Who had the lock last, and how many times over it has it now (it alone writes them).
static LAST: AtomicI32 = AtomicI32::new(0);
static DEPTH: AtomicU32 = AtomicU32::new(0);
/// How long who takes the lock again and again stands back for one that waits.
const COURTESY_US: u32 = 50;

unsafe extern "C" {
    fn sceKernelCreateLwMutex(work: *mut c_void, name: *const core::ffi::c_char, attr: u32, count: c_int, opt: *const c_void) -> c_int;
    fn sceKernelLockLwMutex(work: *mut c_void, count: c_int, timeout: *mut u32) -> c_int;
    fn sceKernelUnlockLwMutex(work: *mut c_void, count: c_int) -> c_int;
    fn sceKernelGetLwMutexInfo(work: *mut c_void, info: *mut c_void) -> c_int;
    fn __real__init_vita_malloc();
}

/// SCE_KERNEL_MUTEX_ATTR_RECURSIVE, as newlib's own; those who wait go by their priority.
const ATTR: u32 = 0x02 | 0x2000;

#[unsafe(no_mangle)]
unsafe extern "C" fn __wrap__init_vita_malloc() {
    unsafe {
        sceKernelCreateLwMutex(WORK.0.get().cast(), c"nv_heap".as_ptr(), ATTR, 0, core::ptr::null());
        __real__init_vita_malloc();
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn __wrap___malloc_lock(_: *mut c_void) {
    let me = unsafe { crate::sys::sceKernelGetThreadId() };
    if ASKED.load(Relaxed) && LAST.load(Relaxed) == me && DEPTH.load(Relaxed) == 0 && ASKED.swap(false, Relaxed) {
        unsafe { crate::sys::sceKernelDelayThread(COURTESY_US) };
    }
    let mut patience = PATIENCE_US;
    if unsafe { sceKernelLockLwMutex(WORK.0.get().cast(), 1, &mut patience) } < 0 {
        wait_and_lift();
    }
    LAST.store(me, Relaxed);
    let depth = DEPTH.load(Relaxed);
    DEPTH.store(depth + 1, Relaxed);
    #[cfg(feature = "devscript")]
    if depth == 0 {
        TAKEN.fetch_add(1, Relaxed);
        SINCE.store(crate::now_us() as u32, Relaxed);
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn __wrap___malloc_unlock(_: *mut c_void) {
    let depth = DEPTH.load(Relaxed) - 1;
    DEPTH.store(depth, Relaxed);
    #[cfg(feature = "devscript")]
    if depth == 0 {
        let us = (crate::now_us() as u32).wrapping_sub(SINCE.load(Relaxed));
        if us > 4000 && us > HELD[0].load(Relaxed) {
            HELD[0].store(us, Relaxed);
            HELD[1].store(LAST.load(Relaxed) as u32, Relaxed);
            HELD[2].store(u32::MAX, Relaxed);
        }
    }
    unsafe { sceKernelUnlockLwMutex(WORK.0.get().cast(), 1) };
    if depth == 0 {
        let up = UP.load(Relaxed);
        if up != 0 && (up >> 32) as u32 as c_int == unsafe { crate::sys::sceKernelGetThreadId() } {
            drop_back(up);
        }
    }
}

/// How often the lock was taken, and since when it is held (µs).
#[cfg(feature = "devscript")]
static TAKEN: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "devscript")]
static SINCE: AtomicU32 = AtomicU32::new(0);
/// The longest the lock was held at a stretch (µs), by which thread, and for what request: its
/// kind as in [`SLOW`] (all ones: none of the allocator's), its bytes before and after.
#[cfg(feature = "devscript")]
static HELD: [AtomicU32; 5] = [const { AtomicU32::new(0) }; 5];
/// How often the lock was taken by anyone during the wait in [`WHO`].
#[cfg(feature = "devscript")]
static TURNS: AtomicU32 = AtomicU32::new(0);

/// Who held the lock in the longest wait of 8 ms or more: the wait (µs), how long that thread ran
/// of it (µs), its own priority, its core, what it waited for itself and its name.
#[cfg(feature = "devscript")]
static WHO: [AtomicU32; 13] = [const { AtomicU32::new(0) }; 13];

/// A thread as the kernel tells of it (SceKernelThreadInfo, 0x7C bytes).
#[cfg(feature = "devscript")]
fn told(id: c_int) -> [u32; 0x7C / 4] {
    let mut t = [0u32; 0x7C / 4];
    t[0] = 0x7C;
    unsafe { crate::sys::sceKernelGetThreadInfo(id, t.as_mut_ptr().cast()) };
    t
}

/// What [`WHO`] has, for the log; it starts at nothing again.
#[cfg(feature = "devscript")]
pub fn take_who() -> Option<String> {
    let w = WHO.each_ref().map(|a| a.swap(0, Relaxed));
    let name: Vec<u8> = w[5..].iter().flat_map(|x| x.to_le_bytes()).take_while(|b| *b != 0).collect();
    (w[0] > 0).then(|| {
        format!("{:.1} ms for {} (priority {}, core {}), which ran {:.1} ms of it and waited for {:x}; the lock was taken {} times meanwhile", w[0] as f32 / 1000.0, String::from_utf8_lossy(&name), w[2], w[3], w[1] as f32 / 1000.0, w[4], TURNS.load(Relaxed))
    })
}

/// The slowest request to the heap of each kind (a block, a zeroed one, one given back, one made
/// larger or smaller): how long (µs), its bytes before and after.
#[cfg(all(target_os = "vita", feature = "devscript"))]
static SLOW: [[AtomicU32; 3]; 4] = [const { [const { AtomicU32::new(0) }; 3] }; 4];

/// Request `kind` of `was` and then `size` bytes, timed in a lab build when it is a large one.
#[inline(always)]
pub fn timed<R>(kind: usize, was: usize, size: usize, f: impl FnOnce() -> R) -> R {
    #[cfg(all(target_os = "vita", feature = "devscript"))]
    if was.max(size) >= 4096 {
        let t = crate::now_us();
        let r = f();
        let us = (crate::now_us() - t) as u32;
        if us > 4000 && us > SLOW[kind][0].load(Relaxed) {
            SLOW[kind].iter().zip([us, was as u32, size as u32]).for_each(|(to, v)| to.store(v, Relaxed));
        }
        held_for(kind, was, size);
        return r;
    }
    let r = f();
    #[cfg(all(target_os = "vita", feature = "devscript"))]
    held_for(kind, was, size);
    let _ = (kind, was, size);
    r
}

/// The request this thread is just done with goes to [`HELD`] when it was the longest hold.
#[cfg(all(target_os = "vita", feature = "devscript"))]
#[inline(always)]
fn held_for(kind: usize, was: usize, size: usize) {
    if HELD[2].load(Relaxed) == u32::MAX && HELD[0].load(Relaxed) > 0 && HELD[1].load(Relaxed) == unsafe { crate::sys::sceKernelGetThreadId() } as u32 {
        HELD[2..].iter().zip([kind as u32, was as u32, size as u32]).for_each(|(to, v)| to.store(v, Relaxed));
    }
}

/// The longest hold since the last call, for the log.
#[cfg(all(target_os = "vita", feature = "devscript"))]
pub fn take_held() -> Option<String> {
    let [us, _, kind, was, size] = HELD.each_ref().map(|a| a.swap(0, Relaxed));
    (us > 0).then(|| match ["alloc", "zeroed", "free", "realloc"].get(kind as usize) {
        Some(n) => format!("{:.1} ms at a stretch for one request, {n} ({was} -> {size} bytes)", us as f32 / 1000.0),
        None => format!("{:.1} ms at a stretch, not by the allocator's requests", us as f32 / 1000.0),
    })
}

/// What [`timed`] saw since the last call.
#[cfg(all(target_os = "vita", feature = "devscript"))]
pub fn take_slow() -> Option<String> {
    let s: Vec<String> = ["alloc", "zeroed", "free", "realloc"].iter().zip(&SLOW).filter_map(|(n, s)| {
        let [us, was, size] = s.each_ref().map(|a| a.swap(0, Relaxed));
        (us > 0).then(|| format!("{n} {:.1} ms ({was} -> {size} bytes)", us as f32 / 1000.0))
    }).collect();
    (!s.is_empty()).then(|| s.join(", "))
}

/// The thread that holds the lock, and its priority.
fn holder() -> Option<(c_int, c_int)> {
    // SceKernelLwMutexInfo: `currentOwnerId` at 0x38 of 0x40 bytes.
    let mut lock = [0u32; 0x40 / 4];
    lock[0] = 0x40;
    if unsafe { sceKernelGetLwMutexInfo(WORK.0.get().cast(), lock.as_mut_ptr().cast()) } < 0 {
        return None;
    }
    let id = lock[0x38 / 4] as c_int;
    // SceKernelThreadInfo: `currentPriority` at 0x40 of 0x7C bytes.
    let mut thread = [0u32; 0x7C / 4];
    thread[0] = 0x7C;
    (id > 0 && unsafe { crate::sys::sceKernelGetThreadInfo(id, thread.as_mut_ptr().cast()) } >= 0).then(|| (id, thread[0x40 / 4] as c_int))
}

#[cold]
#[inline(never)]
fn wait_and_lift() {
    let began = crate::now_us();
    // Every one that waits lifts. (One at a time did: a background thread that waited, and got
    // the lock, was stopped by busier ones before it gave the lifting up, and the main thread
    // stood 110-170 ms behind it, 128 in the user's play of 2026-12-24.) A holder another has
    // lifted already has the lifted priority and is left alone, so its own is never mistaken.
    let lift = !LIFT_OFF.load(Relaxed);
    #[cfg(feature = "devscript")]
    let first = holder().map(|h| (h, told(h.0), TAKEN.load(Relaxed)));
    loop {
        if lift {
            if let Some((id, own)) = holder().filter(|h| h.1 > LIFTED) {
                lift_up(id, own);
            }
        }
        ASKED.store(true, Relaxed);
        let mut patience = PATIENCE_US;
        if unsafe { sceKernelLockLwMutex(WORK.0.get().cast(), 1, &mut patience) } >= 0 {
            break;
        }
    }
    // (Another's request goes with it: it is made again within the millisecond.)
    ASKED.store(false, Relaxed);
    // (One that was lifted as it let go, and has not wanted memory since.)
    drop_back(UP.load(Relaxed));
    #[cfg(feature = "devscript")]
    if let Some(((id, own), was, taken)) = first {
        let us = (crate::now_us() - began) as u32;
        if us > 8000 && us > WHO[0].load(Relaxed) {
            let now = told(id);
            let ran = now[0x60 / 4].wrapping_sub(was[0x60 / 4]);
            for (to, v) in WHO.iter().zip([us, ran, own as u32, was[0x50 / 4], was[0x54 / 4]].into_iter().chain(was[2..10].iter().copied())) {
                to.store(v, Relaxed);
            }
            TURNS.store(TAKEN.load(Relaxed).wrapping_sub(taken), Relaxed);
        }
    }
    WAITS.fetch_add(1, Relaxed);
    #[cfg(feature = "devscript")]
    crate::waits::heap((crate::now_us() - began) as u32 + PATIENCE_US);
    WORST_US.fetch_max((crate::now_us() - began) as u32 + PATIENCE_US, Relaxed);
}

/// The waits of over a millisecond since the last call, how often the holder was lifted, and
/// the longest wait (ms).
pub fn take_waits() -> (u32, u32, f32) {
    (WAITS.swap(0, Relaxed), LIFTS.swap(0, Relaxed), WORST_US.swap(0, Relaxed) as f32 / 1000.0)
}
