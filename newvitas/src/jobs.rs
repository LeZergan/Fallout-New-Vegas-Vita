//! Worker pool: rayon's global pool, one thread per worker lane (core 3 only with
//! CapUnlocker). NVForever's crates use rayon too, so their parallel work lands on the same
//! pinned threads. Lane 0 stays with the main thread (simulation + render submission).

use crate::cpu;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};

static BUSY_US: [AtomicU64; 4] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
static LAST_SAMPLE: AtomicU64 = AtomicU64::new(0);
static WORKER_CORES: AtomicU64 = AtomicU64::new(0); // bit per core with a worker

pub fn init(use_core3: bool) -> usize {
    let workers = if use_core3 { 3 } else { 2 };
    let built = rayon::ThreadPoolBuilder::new()
        .num_threads(workers)
        .stack_size(1024 * 1024)
        .thread_name(|i| format!("nv_worker{}", i + 1))
        // A job that dies (said by the hook, `main`) does not take its worker along: without this rayon aborts, and
        // on the Vita that ends the one thread, for good.
        .panic_handler(|_| {})
        .start_handler(|i| {
            let core = cpu::physical(i + 1);
            // On any of the workers' cores: one pinned stood still, with whatever lock it
            // held, while a thread ahead of it had that core, the others idle.
            if cpu::allow_cores() || cpu::pin_current_thread(i + 1) {
                WORKER_CORES.fetch_or(1 << core, Ordering::Relaxed);
            } else {
                crate::warn!("Jobs: worker {i} could not be pinned to core {core}");
            }
        })
        .build_global();
    if let Err(e) = built {
        crate::error!("Jobs: rayon pool not built: {e}");
        return 0;
    }
    LAST_SAMPLE.store(crate::now_us(), Ordering::Relaxed);
    crate::info!("Jobs: {workers} rayon workers, main thread on core {}", cpu::current_core());
    workers
}

/// The frame's helpers (`nvv_render::par`): one thread on each core besides the main
/// thread's (including 3 with CapUnlocker), apart from the loading workers above and ahead of
/// them (a frame's piece waits for no read), behind the sound (64, 80). They sleep on a
/// condition variable between jobs: no core is held when the frame has nothing to split.
const HELPER_PRIORITY: i32 = 96;
static HELPER_IDS: [AtomicI32; 3] = [const { AtomicI32::new(0) }; 3];
/// Sent off a core, and to go back to all of them.
static HELPER_SENT: [AtomicBool; 3] = [const { AtomicBool::new(false) }; 3];
/// Helpers found standing in line, and the state of the last late ones for the lab's log.
static HELPERS_MOVED: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "devscript")]
static LATE_SEEN: std::sync::Mutex<[Option<(i32, cpu::RunSample)>; 3]> = std::sync::Mutex::new([None; 3]);

/// The main thread has waited too long for a helper: one that is ready to run but stands
/// behind another thread on its core is sent to the other cores. A piece of 1 ms came
/// 17 ms late so, some four times a minute (the Vita, 2026-12-25). Allocates nothing: what
/// the helper waits for may be the heap's lock.
fn helpers_late() {
    for (k, id) in HELPER_IDS.iter().enumerate() {
        let id = id.load(Ordering::Relaxed);
        if id == 0 {
            continue;
        }
        let Some((ready, core)) = cpu::ready_on(id) else { continue };
        #[cfg(feature = "devscript")]
        if let (Ok(mut seen), Some(s)) = (LATE_SEEN.try_lock(), cpu::RunSample::read(id)) {
            seen[k] = Some((id, s));
        }
        if ready && cpu::move_off(id, core) {
            HELPER_SENT[k].store(true, Ordering::Relaxed);
            HELPERS_MOVED.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// What [`helpers_late`] saw since the last call (the lab's log, once a frame).
#[cfg(feature = "devscript")]
pub fn report_late() {
    let seen = match LATE_SEEN.try_lock() {
        Ok(mut s) => std::mem::take(&mut *s),
        Err(_) => return,
    };
    if seen.iter().all(Option::is_none) {
        return;
    }
    let mut line = String::new();
    for (id, s) in seen.iter().flatten() {
        s.describe(*id, &mut line);
    }
    crate::info!("Late helper ({} moved so far):{line}", HELPERS_MOVED.load(Ordering::Relaxed));
}

pub fn start_frame_helpers(use_core3: bool) -> usize {
    let cores = [cpu::physical(1), 2, 3];
    let cores = &cores[..if use_core3 { 3 } else { 2 }];
    let mut started = 0;
    for (i, &core) in cores.iter().enumerate() {
        let spawned = std::thread::Builder::new().name(format!("nv_frame{core}")).stack_size(256 * 1024).spawn(move || {
            // Free to run on any of the helpers' cores, so that a busy one does not hold its
            // piece of the frame back.
            if !cpu::allow_cores() && !cpu::pin_current_thread(i + 1) {
                crate::warn!("Frame helper: not pinned to core {core}");
            }
            unsafe {
                crate::sys::sceKernelChangeThreadPriority(0, HELPER_PRIORITY);
                HELPER_IDS[i].store(crate::sys::sceKernelGetThreadId(), Ordering::Relaxed);
            }
            nvv_render::par::helper_reporting(|us| {
                let core = cpu::current_core();
                BUSY_US[core].fetch_add(us, Ordering::Relaxed);
                if HELPER_SENT[i].swap(false, Ordering::Relaxed) {
                    cpu::allow_cores();
                }
            })
        });
        match spawned {
            Ok(_) => started += 1,
            Err(e) => crate::warn!("Frame helper for core {core} not started: {e}"),
        }
    }
    let _ = nvv_render::par::LATE.set(helpers_late);
    crate::info!("Frame helpers: {started} on cores {cores:?}, the main thread on core {} working with them", cpu::current_core());
    started
}

/// Runs `f` on a worker and counts its time towards that worker's core.
pub fn spawn<F: FnOnce() + Send + 'static>(f: F) {
    rayon::spawn(move || {
        let t0 = crate::now_us();
        f();
        BUSY_US[cpu::current_core()].fetch_add(crate::now_us() - t0, Ordering::Relaxed);
    });
}

/// Something the boot needs later, made on a worker meanwhile ([`ahead`]).
pub struct Ahead<T> {
    rx: std::sync::mpsc::Receiver<T>,
    f: fn() -> T,
}

/// Makes `f`'s value on a worker, for [`Ahead::take`] later.
pub fn ahead<T: Send + 'static>(f: fn() -> T) -> Ahead<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    spawn(move || {
        let _ = tx.send(f());
    });
    Ahead { rx, f }
}

impl<T> Ahead<T> {
    /// The value, waited for when it is not made yet; made here should the worker be gone.
    pub fn take(self) -> T {
        self.rx.recv().unwrap_or_else(|_| (self.f)())
    }
}

/// Counts `us` of work towards the core the calling thread is on.
pub fn add_busy(us: u64) {
    BUSY_US[cpu::current_core()].fetch_add(us, Ordering::Relaxed);
}

pub fn add_main_busy(us: u64) {
    BUSY_US[cpu::physical(0)].fetch_add(us, Ordering::Relaxed);
}

/// Per-core elapsed job time (including frame helpers) divided by window length.
/// A preempted loader can overlap a helper, so this is not kernel CPU utilization.
/// Work NVForever's crates hand to rayon directly (par_iter) is not counted yet.
pub fn sample_load() -> [Option<f32>; 4] {
    let now = crate::now_us();
    let window = now.saturating_sub(LAST_SAMPLE.swap(now, Ordering::Relaxed)) as f32;
    let used = WORKER_CORES.load(Ordering::Relaxed) | (1 << cpu::physical(0));
    let mut out = [None; 4];
    for (core, slot) in out.iter_mut().enumerate() {
        let busy = BUSY_US[core].swap(0, Ordering::Relaxed) as f32;
        if used & (1 << core) != 0 && window > 0.0 {
            *slot = Some(100.0 * busy / window);
        }
    }
    out
}

/// Start-up check that work really spreads over the worker cores.
pub fn check_spread() {
    use std::sync::atomic::AtomicU32;
    use std::sync::Arc;
    let hits: Arc<[AtomicU32; 4]> = Arc::new(Default::default());
    let (tx, rx) = std::sync::mpsc::channel();
    for _ in 0..24 {
        let hits = hits.clone();
        let tx = tx.clone();
        spawn(move || {
            let t0 = crate::now_us();
            while crate::now_us() - t0 < 2000 {}
            hits[cpu::current_core()].fetch_add(1, Ordering::Relaxed);
            let _ = tx.send(());
        });
    }
    for _ in 0..24 {
        let _ = rx.recv();
    }
    let h: Vec<u32> = hits.iter().map(|a| a.load(Ordering::Relaxed)).collect();
    crate::info!("Jobs check: 24 jobs ran on core0={} core1={} core2={} core3={}", h[0], h[1], h[2], h[3]);
}

/// Jobs that go ahead of the workers' own: the places around the player and their collision.
/// In the workers' queue they stood behind whatever had been asked before: the Strip's first
/// cell came 7 s after the door, 2 s of it its own reading (the user's session, 2026-12-22).
static FIRST: std::sync::OnceLock<std::sync::Mutex<std::sync::mpsc::Sender<Box<dyn FnOnce() + Send>>>> = std::sync::OnceLock::new();
/// Behind the frame's helpers, the sound and the rules, ahead of the workers.
pub const FIRST_PRIORITY: i32 = 150;
const FIRST_THREADS: usize = 2;

pub fn start_first() {
    let (tx, rx) = std::sync::mpsc::channel::<Box<dyn FnOnce() + Send>>();
    let rx = std::sync::Arc::new(std::sync::Mutex::new(rx));
    let mut started = 0;
    for k in 0..FIRST_THREADS {
        let rx = rx.clone();
        let spawned = std::thread::Builder::new().name(format!("nv_first{k}")).stack_size(1024 * 1024).spawn(move || {
            cpu::allow_cores();
            unsafe {
                crate::sys::sceKernelChangeThreadPriority(0, FIRST_PRIORITY);
            }
            loop {
                let job = rx.lock().unwrap_or_else(|p| p.into_inner()).recv();
                let Ok(job) = job else { return };
                let t0 = crate::now_us();
                // As rayon's own workers: a job that panics does not end the thread.
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                add_busy(crate::now_us() - t0);
            }
        });
        started += usize::from(spawned.is_ok());
    }
    if started > 0 {
        let _ = FIRST.set(std::sync::Mutex::new(tx));
    }
    crate::info!("Jobs: {started} threads for the places around the player");
}

/// The physics steps' own thread, ahead of [`start_first`]'s.
const STEP_PRIORITY: i32 = FIRST_PRIORITY - 2;

/// Runs a physics step begun beside the drawing, on a thread of its own: behind the reads of new
/// cells in [`spawn_first`]'s queue none had begun by the next frame, which then did the step
/// itself (12 to 14 ms at once while running over a cell's border, the Vita, 2026-12-28).
pub fn spawn_step(job: Box<dyn FnOnce() + Send>) {
    static QUEUE: std::sync::OnceLock<Option<std::sync::Mutex<std::sync::mpsc::Sender<Box<dyn FnOnce() + Send>>>>> = std::sync::OnceLock::new();
    let queue = QUEUE.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Box<dyn FnOnce() + Send>>();
        let spawned = std::thread::Builder::new().name("nv_steps".into()).stack_size(1024 * 1024).spawn(move || {
            cpu::allow_cores();
            unsafe {
                crate::sys::sceKernelChangeThreadPriority(0, STEP_PRIORITY);
            }
            for job in rx {
                let t0 = crate::now_us();
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                add_busy(crate::now_us() - t0);
            }
        });
        spawned.is_ok().then(|| std::sync::Mutex::new(tx))
    });
    let left = match queue {
        Some(tx) => tx.lock().unwrap_or_else(|p| p.into_inner()).send(job).err().map(|e| e.0),
        None => Some(job),
    };
    if let Some(job) = left {
        spawn_first(job);
    }
}

/// One thread for the sounds asked for ahead of their need, behind everything else.
pub fn spawn_sound(job: Box<dyn FnOnce() + Send>) {
    static QUEUE: std::sync::OnceLock<Option<std::sync::Mutex<std::sync::mpsc::Sender<Box<dyn FnOnce() + Send>>>>> = std::sync::OnceLock::new();
    let queue = QUEUE.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Box<dyn FnOnce() + Send>>();
        let spawned = std::thread::Builder::new().name("nv_sounds_ahead".into()).stack_size(512 * 1024).spawn(move || {
            cpu::background();
            for job in rx {
                let t0 = crate::now_us();
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                add_busy(crate::now_us() - t0);
            }
        });
        spawned.is_ok().then(|| std::sync::Mutex::new(tx))
    });
    let left = match queue {
        Some(tx) => tx.lock().unwrap_or_else(|p| p.into_inner()).send(job).err().map(|e| e.0),
        None => Some(job),
    };
    if let Some(job) = left {
        spawn(job);
    }
}

/// For a place's people behind its loading picture, once the place itself is in: on the
/// workers and on the places' own threads in turn, which have nothing left to do.
pub fn spawn_people(job: Box<dyn FnOnce() + Send>) {
    static TURN: AtomicU64 = AtomicU64::new(0);
    if TURN.fetch_add(1, Ordering::Relaxed) % 2 == 0 {
        spawn_first(job);
    } else {
        spawn(job);
    }
}

/// Runs `job` ahead of the workers' queue ([`start_first`]; on a worker without it).
pub fn spawn_first(job: Box<dyn FnOnce() + Send>) {
    let left = match FIRST.get() {
        Some(tx) => tx.lock().unwrap_or_else(|p| p.into_inner()).send(job).err().map(|e| e.0),
        None => Some(job),
    };
    if let Some(job) = left {
        spawn(job);
    }
}
