//! Developer builds only. Time the calls vitaGL makes inside swap, without
//! adding a GPU fence, waiting for another refresh or editing the library.
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

static END: AtomicU32 = AtomicU32::new(0);
static QUEUE: AtomicU32 = AtomicU32::new(0);
static ENTRIES: AtomicU32 = AtomicU32::new(0);

// VitaSDK psp2/gxm.h. The linker resolves __real_* to the existing SDK stubs.
unsafe extern "C" {
    fn __real_sceGxmEndScene(ctx: *mut c_void, vertex: *const c_void, fragment: *const c_void) -> i32;
    fn __real_sceGxmDisplayQueueAddEntry(old: *mut c_void, new: *mut c_void, data: *const c_void) -> i32;
}

#[unsafe(no_mangle)]
unsafe extern "C" fn __wrap_sceGxmEndScene(ctx: *mut c_void, vertex: *const c_void, fragment: *const c_void) -> i32 {
    let start = crate::now_us();
    // SAFETY: forward the original arguments unchanged, without dereferencing them.
    let rc = unsafe { __real_sceGxmEndScene(ctx, vertex, fragment) };
    END.fetch_add(crate::now_us().saturating_sub(start) as u32, Relaxed);
    rc
}

#[unsafe(no_mangle)]
unsafe extern "C" fn __wrap_sceGxmDisplayQueueAddEntry(old: *mut c_void, new: *mut c_void, data: *const c_void) -> i32 {
    let start = crate::now_us();
    // SAFETY: same ABI and lifetime as the call from vitaGL.
    let rc = unsafe { __real_sceGxmDisplayQueueAddEntry(old, new, data) };
    QUEUE.fetch_add(crate::now_us().saturating_sub(start) as u32, Relaxed);
    ENTRIES.fetch_add(1, Relaxed);
    rc
}

pub fn reset() {
    END.store(0, Relaxed);
    QUEUE.store(0, Relaxed);
    ENTRIES.store(0, Relaxed);
}

pub fn append(line: &mut String) {
    use std::fmt::Write;
    let _ = write!(line, " | swap us end {} queue {} entries {}", END.load(Relaxed), QUEUE.load(Relaxed), ENTRIES.load(Relaxed));
}
