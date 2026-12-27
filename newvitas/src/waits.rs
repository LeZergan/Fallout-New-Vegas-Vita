// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! Test builds on the Vita only: what the main thread stood waiting for in a late frame. The
//! system's calls that can wait are wrapped by the linker (`build.rs`); each one's time on the
//! main thread is summed for the frame, and the longest one's callers are kept as distances from
//! `main` (looked up afterwards in the build's unstripped file).

use core::ffi::{c_char, c_int, c_void};
use std::cell::UnsafeCell;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering::Relaxed};

const NAMES: [&str; 15] = ["open", "read", "pread", "stat", "dir", "close", "sema", "mutex", "gxm finish", "gxm note", "gxm map", "memblock", "sleep", "patch", "heap"];
const CALLERS: usize = 28;
static MAIN: AtomicI32 = AtomicI32::new(0);
static TOP: AtomicUsize = AtomicUsize::new(0);

struct Frame {
    us: [u32; NAMES.len()],
    calls: [u32; NAMES.len()],
    worst: (usize, u32),
    callers: [i32; CALLERS],
    path: [u8; 64],
    worst_path: [u8; 64],
}
struct Only(UnsafeCell<Frame>);
// SAFETY: touched by the main thread alone (`ours`).
unsafe impl Sync for Only {}
static FRAME: Only = Only(UnsafeCell::new(Frame { us: [0; NAMES.len()], calls: [0; NAMES.len()], worst: (0, 0), callers: [0; CALLERS], path: [0; 64], worst_path: [0; 64] }));

/// From the main thread, near the top of its stack.
pub fn start(main: i32) {
    let here = 0usize;
    TOP.store(std::ptr::addr_of!(here) as usize, Relaxed);
    MAIN.store(main, Relaxed);
}

#[inline]
fn ours() -> bool {
    let main = MAIN.load(Relaxed);
    main != 0 && unsafe { crate::sys::sceKernelGetThreadId() } == main
}

/// The main thread spent `us` in call `k`.
#[inline(never)]
fn note(k: usize, us: u32) {
    // SAFETY: the main thread's own (`ours`).
    let f = unsafe { &mut *FRAME.0.get() };
    f.us[k] += us;
    f.calls[k] += 1;
    if us <= f.worst.1 || us < 4000 {
        return;
    }
    f.worst = (k, us);
    f.worst_path = if k < 5 { f.path } else { [0; 64] };
    f.callers = [0; CALLERS];
    let mark = 0usize;
    let from = std::ptr::addr_of!(mark) as usize & !3;
    let base = start as *const () as usize & !1;
    let mut n = 0;
    for at in (from..TOP.load(Relaxed)).step_by(4).take(3000) {
        // SAFETY: the main thread's own stack, between here and its start.
        let word = unsafe { std::ptr::read_volatile(at as *const u32) } as usize;
        // A return address in Thumb code is odd; the code is under 32 MiB.
        if word & 1 == 1 && word.abs_diff(base) < 32 << 20 {
            f.callers[n] = (word & !1).wrapping_sub(base) as i32;
            n += 1;
            if n == CALLERS { break; }
        }
    }
}

/// The heap's lock was waited for (`crate::heap_lock`).
pub fn heap(us: u32) {
    if ours() { note(14, us); }
}

/// What this frame waited for, when it was 5 ms or more in all; the next one starts at nothing.
pub fn take() -> String {
    // SAFETY: called by the main thread.
    let f = unsafe { &mut *FRAME.0.get() };
    let mut s = String::new();
    if f.us.iter().sum::<u32>() >= 5000 {
        s.push_str(" | waits");
        for (k, name) in NAMES.iter().enumerate().filter(|(k, _)| f.us[*k] >= 1000) {
            let _ = write!(s, " {name} {:.1}/{}", f.us[k] as f32 / 1000.0, f.calls[k]);
        }
        if f.worst.1 > 0 {
            let end = f.worst_path.iter().position(|&b| b == 0).unwrap_or(64);
            let _ = write!(s, " worst {} {:.1} {} from", NAMES[f.worst.0], f.worst.1 as f32 / 1000.0, String::from_utf8_lossy(&f.worst_path[..end]));
            for c in f.callers.iter().take_while(|c| **c != 0) {
                let _ = write!(s, " {c:x}");
            }
        }
    }
    f.us = [0; NAMES.len()];
    f.calls = [0; NAMES.len()];
    f.worst = (0, 0);
    s
}

/// The end of the path asked for, kept for the line.
unsafe fn path(p: *const c_char) {
    if p.is_null() { return; }
    // SAFETY: a C string the caller hands to the system.
    let b = unsafe { core::ffi::CStr::from_ptr(p) }.to_bytes();
    let b = &b[b.len().saturating_sub(64)..];
    let f = unsafe { &mut *FRAME.0.get() };
    f.path = [0; 64];
    f.path[..b.len()].copy_from_slice(b);
}

/// The card's calls the system refused, on any thread: how many, and the last ones (which call,
/// its code, the thread). A file that is not there (0x80010002, SCE_ERROR_ERRNO_ENOENT) is no
/// refusal.
/// Files open now (opened less closed, from the start of the process), and the most there were.
static OPEN: AtomicI32 = AtomicI32::new(0);
static MOST: AtomicI32 = AtomicI32::new(0);
static REFUSED: AtomicUsize = AtomicUsize::new(0);
static LAST: [[AtomicI32; 3]; 8] = [const { [const { AtomicI32::new(0) }; 3] }; 8];

#[inline]
fn refused(k: usize, rc: c_int) {
    if k == 0 && rc >= 0 { MOST.fetch_max(OPEN.fetch_add(1, Relaxed) + 1, Relaxed); }
    if k == 5 && rc >= 0 { OPEN.fetch_sub(1, Relaxed); }
    if k > 5 || rc >= 0 || rc == 0x8001_0002_u32 as i32 { return; }
    let n = REFUSED.fetch_add(1, Relaxed) % LAST.len();
    for (to, v) in LAST[n].iter().zip([k as i32, rc, unsafe { crate::sys::sceKernelGetThreadId() }]) { to.store(v, Relaxed); }
}

/// Files open now, and the most there were.
pub fn open_files() -> (i32, i32) { (OPEN.load(Relaxed), MOST.load(Relaxed)) }

/// Tells the log of refused card calls since the last time, every two seconds at most.
pub fn report_refused() {
    static TOLD: AtomicUsize = AtomicUsize::new(0);
    static AT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = REFUSED.load(Relaxed);
    let now = (crate::now_us() / 1_000_000) as u32;
    if n == TOLD.load(Relaxed) || now < AT.load(Relaxed) { return; }
    AT.store(now + 2, Relaxed);
    let new = n - TOLD.swap(n, Relaxed).min(n);
    let mut s = String::new();
    for i in n - new.min(LAST.len())..n {
        let [k, rc, who] = [0, 1, 2].map(|j| LAST[i % LAST.len()][j].load(Relaxed));
        let _ = write!(s, " {} {rc:#010x} by {who:#x}{}", NAMES[k as usize], if who == MAIN.load(Relaxed) { " (main)" } else { "" });
    }
    crate::warn!("Card: {new} calls refused, {} files open now, {} at most:{s}", OPEN.load(Relaxed), MOST.load(Relaxed));
}

macro_rules! wrapped {
    ($($k:literal $real:ident $wrap:ident ($($a:ident: $t:ty),*) -> $r:ty $(, path $p:ident)?;)*) => {
        unsafe extern "C" { $(fn $real($($a: $t),*) -> $r;)* }
        $(#[unsafe(no_mangle)]
        unsafe extern "C" fn $wrap($($a: $t),*) -> $r {
            if !ours() {
                // SAFETY: the caller's own arguments, unchanged.
                let rc = unsafe { $real($($a),*) };
                refused($k, rc);
                return rc;
            }
            $(unsafe { path($p) };)?
            let t = crate::now_us();
            // SAFETY: the caller's own arguments, unchanged.
            let rc = unsafe { $real($($a),*) };
            note($k, crate::now_us().saturating_sub(t) as u32);
            refused($k, rc);
            rc
        })*
    };
}

// VitaSDK psp2/io/fcntl.h, stat.h, dirent.h, kernel/threadmgr.h, kernel/sysmem.h, gxm.h.
wrapped! {
    0 __real_sceIoOpen __wrap_sceIoOpen(file: *const c_char, flags: c_int, mode: c_int) -> c_int, path file;
    1 __real_sceIoRead __wrap_sceIoRead(fd: c_int, buf: *mut c_void, n: u32) -> c_int;
    2 __real_sceIoPread __wrap_sceIoPread(fd: c_int, buf: *mut c_void, n: u32, at: i64) -> c_int;
    3 __real_sceIoGetstat __wrap_sceIoGetstat(file: *const c_char, stat: *mut c_void) -> c_int, path file;
    4 __real_sceIoDopen __wrap_sceIoDopen(dir: *const c_char) -> c_int, path dir;
    5 __real_sceIoClose __wrap_sceIoClose(fd: c_int) -> c_int;
    6 __real_sceKernelWaitSema __wrap_sceKernelWaitSema(id: c_int, n: c_int, timeout: *mut u32) -> c_int;
    7 __real_sceKernelLockMutex __wrap_sceKernelLockMutex(id: c_int, n: c_int, timeout: *mut u32) -> c_int;
    8 __real_sceGxmFinish __wrap_sceGxmFinish(ctx: *mut c_void) -> c_int;
    9 __real_sceGxmNotificationWait __wrap_sceGxmNotificationWait(note: *const c_void) -> c_int;
    10 __real_sceGxmMapMemory __wrap_sceGxmMapMemory(base: *mut c_void, n: u32, attr: c_int) -> c_int;
    11 __real_sceKernelAllocMemBlock __wrap_sceKernelAllocMemBlock(name: *const c_char, kind: u32, n: u32, opt: *mut c_void) -> c_int;
    12 __real_sceKernelDelayThread __wrap_sceKernelDelayThread(us: u32) -> c_int;
    13 __real_sceGxmShaderPatcherCreateFragmentProgram __wrap_sceGxmShaderPatcherCreateFragmentProgram(p: *mut c_void, id: *mut c_void, format: c_int, multisample: c_int, blend: *const c_void, vertex: *const c_void, out: *mut *mut c_void) -> c_int;
}
