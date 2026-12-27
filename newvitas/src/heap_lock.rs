// New Vitas. SPDX-License-Identifier: GPL-3.0-or-later
//! newlib's heap lock with a way out of priority inversion. The Vita's kernel shares no time
//! between threads: a background thread stopped inside `malloc` by busier ones kept the lock,
//! and with it every thread that wanted memory, for as long as they ran. Who waits longer than
//! [`PATIENCE_US`] lifts the thread that holds it over the others until it lets go.
//!
//! `__malloc_lock` and `__malloc_unlock` are wrapped by the linker (`build.rs`). Nothing here
//! allocates.

use core::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

const PATIENCE_US: u32 = 1000;
/// Behind the sound's mix (64) alone.
const LIFTED: c_int = 70;

#[repr(C, align(8))]
struct Work(core::cell::UnsafeCell<[i64; 4]>);
// SAFETY: only the kernel's calls touch it.
unsafe impl Sync for Work {}
static WORK: Work = Work(core::cell::UnsafeCell::new([0; 4]));

/// Nobody is lifted (a test's comparison, `crate::blackbox::lab`).
pub static LIFT_OFF: AtomicBool = AtomicBool::new(false);
static WAITS: AtomicU32 = AtomicU32::new(0);
static LIFTS: AtomicU32 = AtomicU32::new(0);
static WORST_US: AtomicU32 = AtomicU32::new(0);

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
    let mut patience = PATIENCE_US;
    if unsafe { sceKernelLockLwMutex(WORK.0.get().cast(), 1, &mut patience) } < 0 {
        wait_and_lift();
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn __wrap___malloc_unlock(_: *mut c_void) {
    unsafe { sceKernelUnlockLwMutex(WORK.0.get().cast(), 1) };
}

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
        format!("{:.1} ms for {} (priority {}, core {}), which ran {:.1} ms of it and waited for {:x}", w[0] as f32 / 1000.0, String::from_utf8_lossy(&name), w[2], w[3], w[1] as f32 / 1000.0, w[4])
    })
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
    let mut lifted: Option<(c_int, c_int)> = None;
    let settle = |l: &mut Option<(c_int, c_int)>| {
        if let Some((id, own)) = l.take() {
            unsafe { crate::sys::sceKernelChangeThreadPriority(id, own) };
        }
    };
    #[cfg(feature = "devscript")]
    let first = holder().map(|h| (h, told(h.0)));
    loop {
        if lift {
            if let Some((id, priority)) = holder().filter(|h| lifted.is_none_or(|l| l.0 != h.0)) {
                settle(&mut lifted);
                if priority > LIFTED && unsafe { crate::sys::sceKernelChangeThreadPriority(id, LIFTED) } >= 0 {
                    lifted = Some((id, priority));
                    LIFTS.fetch_add(1, Relaxed);
                }
            }
        }
        let mut patience = PATIENCE_US;
        if unsafe { sceKernelLockLwMutex(WORK.0.get().cast(), 1, &mut patience) } >= 0 {
            break;
        }
    }
    settle(&mut lifted);
    #[cfg(feature = "devscript")]
    if let Some(((id, own), was)) = first {
        let us = (crate::now_us() - began) as u32;
        if us > 8000 && us > WHO[0].load(Relaxed) {
            let now = told(id);
            let ran = now[0x60 / 4].wrapping_sub(was[0x60 / 4]);
            for (to, v) in WHO.iter().zip([us, ran, own as u32, was[0x50 / 4], was[0x54 / 4]].into_iter().chain(was[2..10].iter().copied())) {
                to.store(v, Relaxed);
            }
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
