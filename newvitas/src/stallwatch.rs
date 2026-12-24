//! Developer builds only: what the main thread waits for when a frame hangs. The late-frame
//! line says how long each part took, not that the thread was asleep in it; this asks the
//! kernel, from a thread of its own, while the frame hangs (the user's session of
//! 2026-12-22: 50 frames of 70-690 ms with the main thread running 20 of them).

use crate::cpu::RunSample;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering::Relaxed};

pub const MOST: usize = 48;
static THREADS: [AtomicI32; MOST] = [const { AtomicI32::new(0) }; MOST];
static COUNT: AtomicUsize = AtomicUsize::new(0);
/// When the main thread began its frame (µs).
static BEAT: AtomicU64 = AtomicU64::new(0);

/// The calling thread joins those looked at (once).
pub fn join() {
    let id = unsafe { crate::sys::sceKernelGetThreadId() };
    let n = COUNT.load(Relaxed).min(MOST);
    if THREADS[..n].iter().any(|t| t.load(Relaxed) == id) {
        return;
    }
    // A slot of a thread that is gone is taken over.
    if let Some(t) = THREADS[..n].iter().find(|t| RunSample::read(t.load(Relaxed)).is_none()) {
        t.store(id, Relaxed);
        return;
    }
    let k = COUNT.fetch_add(1, Relaxed);
    if k < MOST {
        THREADS[k].store(id, Relaxed);
    }
}

/// The `k`th thread that joined (0: none).
pub fn thread_at(k: usize) -> i32 {
    if k < COUNT.load(Relaxed).min(MOST) { THREADS[k].load(Relaxed) } else { 0 }
}

/// The main thread begins a frame.
pub fn beat() {
    crate::blackbox::beat();
    BEAT.store(if ON.load(Relaxed) { crate::now_us() } else { 0 }, Relaxed);
}

/// Only while a script asks for it (`stalls`): the console froze at a launch with the watch
/// running (2026-12-22, cause not known).
static ON: AtomicBool = AtomicBool::new(false);

pub fn turn_on() {
    ON.store(true, Relaxed);
}

/// Looks at the threads [`LOOKS`] µs into a hanging frame. Nothing is allocated or logged
/// until the frame is over: the heap's lock may be what hangs.
pub fn start(main: i32) {
    const LOOKS: [u64; 4] = [70_000, 130_000, 250_000, 450_000];
    let _ = std::thread::Builder::new().name("nv_stall".into()).stack_size(128 * 1024).spawn(move || {
        crate::cpu::allow_cores();
        unsafe { crate::sys::sceKernelChangeThreadPriority(0, 70) };
        let mut seen: Box<[[Option<(i32, RunSample)>; MOST + 1]; 4]> = Box::new([[None; MOST + 1]; 4]);
        let mut text = String::with_capacity(8192);
        let mut left = 80;
        while left > 0 {
            let began = BEAT.load(Relaxed);
            let mut looks = 0;
            while BEAT.load(Relaxed) == began && looks < LOOKS.len() {
                if began != 0 && crate::now_us().saturating_sub(began) >= LOOKS[looks] {
                    seen[looks][0] = RunSample::read(main).map(|s| (main, s));
                    for k in 0..MOST {
                        let id = if k < COUNT.load(Relaxed) { THREADS[k].load(Relaxed) } else { 0 };
                        seen[looks][k + 1] = (id != 0 && id != main).then(|| RunSample::read(id).map(|s| (id, s))).flatten();
                    }
                    looks += 1;
                }
                unsafe { crate::sys::sceKernelDelayThread(5_000) };
            }
            while BEAT.load(Relaxed) == began {
                unsafe { crate::sys::sceKernelDelayThread(5_000) };
            }
            if looks == 0 {
                continue;
            }
            left -= 1;
            for (look, at) in seen[..looks].iter().zip(LOOKS) {
                text.clear();
                let _ = write!(text, "STALL at {} ms:", at / 1000);
                for (id, s) in look.iter().flatten() {
                    s.describe(*id, &mut text);
                }
                crate::info!("{text}");
            }
        }
    });
}
