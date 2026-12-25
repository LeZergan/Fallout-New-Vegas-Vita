//! The frame's helpers: a few threads (one on each core besides the main thread's) that take
//! part in the frame's own parallel work, apart from the loading workers (rayon), which may
//! be busy with a long read when the frame needs help (the main thread waited on them for
//! whole frames, `vita-thread-starvation`). The main thread works too: a job runs to its end
//! even when no helper is free, at worst on the main thread alone.
//!
//! What is split must not depend on the order its pieces run in: each piece writes only its
//! own part of the caller's buffer ([`parts`]), and the parts are read back in their order,
//! so the frame comes out as it does on one thread (2026-12-16, the user: all four cores,
//! CapUnlocker's included).
//!
//! **A piece must not allocate.** The Vita's heap has one lock: pieces that grew vectors
//! queued on it and the main thread waited 88 ms a frame for them (device run, 2026-12-16;
//! the same trap as the parallel decode of 2026-11-15). The caller sizes the buffer.
//!
//! The helpers are started by the game (`newvitas::par_helpers`, which pins them and sets
//! their priority) and run [`helper_main`]; with none started every job runs on the caller.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

/// The calling thread's time waiting for pieces the helpers still ran after its own share
/// (µs, summed until [`take_wait`]): the frame's cost of a helper that came late.
static WAIT_US: AtomicU64 = AtomicU64::new(0);
/// Jobs split since the last [`take_wait`], and how many of them ran on the caller alone.
static JOBS: AtomicU64 = AtomicU64::new(0);
static ALONE: AtomicU64 = AtomicU64::new(0);

/// The caller's waits for helpers since the last call (µs; once a frame).
pub fn take_wait() -> u64 {
    WAIT_US.swap(0, Ordering::Relaxed)
}

/// Jobs split, and of those run on the caller alone (helpers busy or none), since the last
/// call (the stats line).
pub fn take_counts() -> (u64, u64) {
    (JOBS.swap(0, Ordering::Relaxed), ALONE.swap(0, Ordering::Relaxed))
}

/// Set by the app: moves the calling thread off the main thread's core (on the Vita a new
/// thread runs only where the thread that made it may; see newvitas `cpu::background`).
pub static PLACE_BACKGROUND: OnceLock<fn()> = OnceLock::new();

/// Set by the app: called once by a caller that has waited [`LATE_US`] for a helper's piece
/// (a helper ready to run but standing behind another thread on its core).
pub static LATE: OnceLock<fn()> = OnceLock::new();
/// The longest pieces run about 2 ms on the Vita.
const LATE_US: u128 = 2500;

/// Called first by a thread that is neither the main thread nor a frame helper.
pub fn background_thread() {
    if let Some(place) = PLACE_BACKGROUND.get() {
        place();
    }
}

/// One job. Claim short ranges for large scans, single pieces for uneven jobs.
struct Job {
    /// The caller's closure, its lifetime erased: called only for a piece claimed below
    /// `count`, and [`for_each`] returns only once every claimed piece is done.
    run: *const (dyn Fn(usize) + Sync),
    count: usize,
    grain: usize,
    next: AtomicUsize,
    done: AtomicUsize,
    panicked: AtomicBool,
}

// SAFETY: `run` points at a `Sync` closure that outlives every call made through it (see
// `Job::run`); the rest is atomics.
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

struct Shared {
    /// The job on offer and its number (helpers wait for a new number).
    slot: Mutex<(u64, Option<Arc<Job>>)>,
    wake: Condvar,
    helpers: AtomicUsize,
    /// A job is under way (a second caller runs its own alone).
    busy: AtomicBool,
}

static SHARED: Shared = Shared { slot: Mutex::new((0, None)), wake: Condvar::new(), helpers: AtomicUsize::new(0), busy: AtomicBool::new(false) };

thread_local! {
    /// This thread is a helper, or inside a piece: a job asked for here runs here alone.
    static INSIDE: Cell<bool> = const { Cell::new(false) };
}

/// How many helpers run.
pub fn helpers() -> usize {
    SHARED.helpers.load(Ordering::Relaxed)
}

/// A helper's life: waits for jobs and takes pieces of them. Never returns.
pub fn helper_main() -> ! {
    helper_reporting(|_| {})
}

/// Report once per wake that actually claimed work. Run the callback after
/// publishing completion, never inside the frame job's critical section.
pub fn helper_reporting(report: impl Fn(u64)) -> ! {
    INSIDE.with(|c| c.set(true));
    SHARED.helpers.fetch_add(1, Ordering::Relaxed);
    let mut seen = 0u64;
    loop {
        let job = {
            let mut g = SHARED.slot.lock().unwrap_or_else(|p| p.into_inner());
            while g.0 == seen {
                g = SHARED.wake.wait(g).unwrap_or_else(|p| p.into_inner());
            }
            seen = g.0;
            g.1.clone()
        };
        if let Some(job) = job {
            let start = std::time::Instant::now();
            let worked = work(&job);
            drop(job);
            if worked {
                report(start.elapsed().as_micros() as u64);
            }
        }
    }
}

/// Takes pieces of `job` until none is left.
fn work(job: &Job) -> bool {
    let mut completed = 0;
    loop {
        let first = job.next.fetch_add(job.grain, Ordering::Relaxed);
        if first >= job.count {
            break;
        }
        let end = first.saturating_add(job.grain).min(job.count);
        for i in first..end {
            // SAFETY: this participant has not published completion for the
            // claimed range, so the caller still owns a live closure.
            let run = unsafe { &*job.run };
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(i))).is_err() {
                job.panicked.store(true, Ordering::Relaxed);
            }
        }
        completed += end - first;
    }
    // One release per participant instead of touching the shared completion
    // counter on every piece. The caller acquires the entire release sequence.
    if completed != 0 {
        job.done.fetch_add(completed, Ordering::Release);
    }
    completed != 0
}

/// Runs `f(i)` for every `i` in `0..count`, on the helpers and this thread, and returns once
/// all are done. The order the pieces run in is not given.
pub fn for_each(count: usize, f: &(dyn Fn(usize) + Sync)) {
    for_each_with(count, f, || {});
}

/// After publishing the pieces, run a separate operation on the calling thread.
/// It may use thread-local state (GL), but must never depend on a piece finishing:
/// with no helpers it runs first. Always drain the borrowed job before unwinding.
fn for_each_with(count: usize, f: &(dyn Fn(usize) + Sync), caller: impl FnOnce()) {
    let workers = helpers();
    let alone = count < 2 || workers == 0 || count > usize::MAX / 2 || INSIDE.with(Cell::get) || SHARED.busy.swap(true, Ordering::Acquire);
    JOBS.fetch_add(1, Ordering::Relaxed);
    if alone {
        ALONE.fetch_add(1, Ordering::Relaxed);
        // As on the helpers: every piece runs even when one panics, then the job panics,
        // so a job does the same work whichever path takes it.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(caller));
        let mut failed = false;
        for i in 0..count {
            failed |= std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(i))).is_err();
        }
        if let Err(payload) = result {
            std::panic::resume_unwind(payload);
        }
        if failed {
            panic!("par: a piece of a frame job panicked");
        }
        return;
    }
    // SAFETY: only the lifetime is erased; this function does not return while a claimed
    // piece runs (it waits for `done` to reach `count`), and pieces claimed later are none.
    let run: *const (dyn Fn(usize) + Sync + 'static) = unsafe { std::mem::transmute::<*const (dyn Fn(usize) + Sync + '_), *const (dyn Fn(usize) + Sync + 'static)>(f) };
    let grain = (count / (16 * (workers + 1))).clamp(1, 8);
    let job = {
        let mut g = SHARED.slot.lock().unwrap_or_else(|p| p.into_inner());
        g.0 = g.0.wrapping_add(1);
        let fresh = Job { run, count, grain, next: AtomicUsize::new(0), done: AtomicUsize::new(0), panicked: AtomicBool::new(false) };
        // The old record is exhausted. A delayed helper can still have an
        // Arc to it. Never reset its cursor until ownership is exclusive.
        if let Some(slot) = g.1.as_mut().and_then(Arc::get_mut) {
            *slot = fresh;
        } else {
            g.1 = Some(Arc::new(fresh));
        }
        g.1.as_ref().unwrap().clone()
    };
    SHARED.wake.notify_all();
    INSIDE.with(|c| c.set(true));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(caller));
    work(&job);
    INSIDE.with(|c| c.set(false));
    // The pieces the helpers took: short, so waited out spinning, then yielding.
    let mut spins = 0u32;
    let waited = (job.done.load(Ordering::Acquire) < count).then(std::time::Instant::now);
    let mut late = LATE.get();
    while job.done.load(Ordering::Acquire) < count {
        spins = spins.saturating_add(1);
        if spins < 2000 {
            std::hint::spin_loop();
        } else {
            if late.is_some() && waited.is_some_and(|t| t.elapsed().as_micros() > LATE_US) {
                if let Some(help) = late.take() {
                    help();
                }
            }
            std::thread::yield_now();
        }
    }
    // The slot may retain an exhausted record. A late helper observes next
    // >= count and cannot dereference run. Drop our Arc before another caller
    // checks for exclusive ownership.
    if let Some(t) = waited {
        WAIT_US.fetch_add(t.elapsed().as_micros() as u64, Ordering::Relaxed);
    }
    let failed = job.panicked.load(Ordering::Relaxed);
    drop(job);
    SHARED.busy.store(false, Ordering::Release);
    if let Err(payload) = result {
        std::panic::resume_unwind(payload);
    }
    if failed {
        panic!("par: a piece of a frame job panicked");
    }
}

/// Fixed-width work with no boundary or result vectors. Keep the final
/// short chunk. A nested dispatch takes the ordinary safe serial path.
pub fn chunks_mut<T: Send>(buf: &mut [T], width: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    chunks_mut_with(buf, width, f, || {});
}

/// As chunks_mut, with independent work on the caller before it joins.
pub(crate) fn chunks_mut_with<T: Send>(
    buf: &mut [T], width: usize, f: impl Fn(usize, &mut [T]) + Sync, caller: impl FnOnce(),
) {
    assert!(width != 0);
    let len = buf.len();
    if len <= width || helpers() == 0 || INSIDE.with(Cell::get) {
        caller();
        for (k, part) in buf.chunks_mut(width).enumerate() {
            f(k, part);
        }
        return;
    }
    let base = SendPtr(buf.as_mut_ptr());
    for_each_with(len.div_ceil(width), &|k| {
        let base = &base;
        let start = k * width;
        // SAFETY: each k is exclusive and start < len. No borrow survives
        // the dispatch. As with parts(), the input is borrowed throughout.
        let part = unsafe { std::slice::from_raw_parts_mut(base.0.add(start), width.min(len - start)) };
        f(k, part);
    }, caller);
}

/// Runs `f(k, part)` for every part `k` of `buf`, part `k` being `buf[starts[k]..starts[k + 1]]`
/// (`starts` rising, its last at most `buf.len()`), run as [`for_each`]; `f` says how many
/// of its part's first entries it filled, and those counts come back in order. Nothing is
/// allocated off the calling thread.
pub fn parts<T: Send>(buf: &mut [T], starts: &[usize], f: impl Fn(usize, &mut [T]) -> usize + Sync) -> Vec<usize> {
    parts_with(buf, starts, f, || {})
}

/// As parts, with independent main-thread work before the caller joins the helpers.
pub(crate) fn parts_with<T: Send>(
    buf: &mut [T],
    starts: &[usize],
    f: impl Fn(usize, &mut [T]) -> usize + Sync,
    caller: impl FnOnce(),
) -> Vec<usize> {
    let count = starts.len().saturating_sub(1);
    assert!(starts.windows(2).all(|w| w[0] <= w[1]) && starts.last().is_none_or(|&e| e <= buf.len()), "par: parts outside the buffer");
    let filled: Vec<AtomicUsize> = (0..count).map(|_| AtomicUsize::new(0)).collect();
    let base = SendPtr(buf.as_mut_ptr());
    for_each_with(count, &|k| {
        let base = &base;
        // SAFETY: the parts lie apart in `buf` (checked above), each is given to one call,
        // and `buf` is borrowed mutably for as long as `for_each` runs.
        let part = unsafe { std::slice::from_raw_parts_mut(base.0.add(starts[k]), starts[k + 1] - starts[k]) };
        let n = f(k, part);
        filled[k].store(n.min(starts[k + 1] - starts[k]), Ordering::Relaxed);
    }, caller);
    filled.into_iter().map(AtomicUsize::into_inner).collect()
}

struct SendPtr<T>(*mut T);
// SAFETY: parts and chunks_mut touch only disjoint ranges of a Send buffer.
unsafe impl<T: Send> Sync for SendPtr<T> {}

/// The starts of `0..len` in parts of `piece` (the last shorter), for [`parts`].
pub fn even(len: usize, piece: usize) -> Vec<usize> {
    let mut s: Vec<usize> = (0..len.div_ceil(piece)).map(|k| k * piece).collect();
    s.push(len);
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;
    use std::sync::Once;

    fn start_helpers() {
        static START: Once = Once::new();
        START.call_once(|| {
            for _ in 0..3 {
                std::thread::spawn(|| helper_main());
            }
            while helpers() < 3 {
                std::thread::yield_now();
            }
        });
    }

    #[test]
    fn fixed_chunks_cover_partial_tails_and_nested_mutation_in_order() {
        start_helpers();
        for width in [1, 2, 32, 48, 513, 1152, usize::MAX] {
            for n in [0, 1, 7, 31, 32, 33, 384, 512, 513, 1026, 4103] {
                let mut data = vec![0usize; n];
                chunks_mut(&mut data, width, |k, chunk| {
                    chunks_mut(chunk, 3, |j, inner| {
                        for (i, dst) in inner.iter_mut().enumerate() {
                            *dst += 1 + k * width + j * 3 + i;
                        }
                    });
                });
                assert!(data.iter().enumerate().all(|(i, v)| *v == i + 1));
            }
        }
    }

    #[test]
    fn caller_runs_once_for_empty_short_and_split_buffers() {
        start_helpers();
        let owner = std::thread::current().id();
        for n in [0, 1, 512, 513, 8195] {
            let mut data = vec![0; n];
            let mut calls = 0;
            chunks_mut_with(&mut data, 512, |k, part| part.fill(k + 1), || {
                assert_eq!(std::thread::current().id(), owner);
                calls += 1;
            });
            assert_eq!(calls, 1);
            assert!(data.iter().enumerate().all(|(i, v)| *v == i / 512 + 1));
        }
    }

    #[test]
    fn panic_finishes_claimed_ranges_and_next_job_can_run() {
        start_helpers();
        let hits: Vec<_> = (0..4099).map(|_| AtomicU32::new(0)).collect();
        let bad = std::panic::catch_unwind(|| for_each(hits.len(), &|i| {
            hits[i].fetch_add(1, Ordering::Relaxed);
            assert_ne!(i, 333);
        }));
        assert!(bad.is_err());
        assert!(hits.iter().all(|x| x.load(Ordering::Relaxed) == 1));
        for_each(hits.len(), &|i| { hits[i].fetch_add(1, Ordering::Relaxed); });
        assert!(hits.iter().all(|x| x.load(Ordering::Relaxed) == 2));
    }

    #[test]
    fn caller_and_parts_keep_order_even_with_empty_ranges_and_nested_dispatch() {
        start_helpers();
        let owner = std::thread::current().id();
        for n in [0, 1, 2, 73, 291] {
            let starts: Vec<usize> = (0..=n).map(|k| k / 2 * 3).collect();
            let mut out = vec![0; starts[n]];
            let mut calls = 0;
            let counts = parts_with(&mut out, &starts, |k, slice| {
                slice.fill(k + 1);
                slice.len()
            }, || {
                assert_eq!(std::thread::current().id(), owner);
                calls += 1;
                assert_eq!(each(4, |i| i * 2), [0, 2, 4, 6]);
            });
            assert_eq!(calls, 1);
            for k in 0..n {
                assert_eq!(counts[k], starts[k + 1] - starts[k]);
                assert!(out[starts[k]..starts[k + 1]].iter().all(|&x| x == k + 1));
            }
        }
    }

    #[test]
    fn caller_panic_drains_borrowed_work_before_unwinding() {
        start_helpers();
        for n in [0, 1, 1025] {
            let mut out = vec![0; n];
            let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                parts_with(&mut out, &even(n, 1), |i, p| { p[0] = i + 1; 1 }, || panic!("caller"));
            }));
            assert!(failed.is_err());
            assert!(out.iter().enumerate().all(|(i, &v)| v == i + 1));
            assert_eq!(each(3, |i| i), [0, 1, 2]);
        }
    }

    /// `f(i)` for every `i`, each into its own entry, through `parts`.
    fn each<T: Send + Default + Clone>(n: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
        let mut out = vec![T::default(); n];
        let starts: Vec<usize> = (0..=n).collect();
        parts(&mut out, &starts, |k, part| {
            part[0] = f(k);
            1
        });
        out
    }

    /// Every piece runs once, on whichever thread, and the results come back in order.
    #[test]
    fn every_piece_runs_once_and_the_results_keep_their_order() {
        start_helpers();
        for round in 0..200 {
            let n = 1 + round * 7 % 300;
            let hits: Vec<AtomicU32> = (0..n).map(|_| AtomicU32::new(0)).collect();
            let got = each(n, |i| {
                hits[i].fetch_add(1, Ordering::Relaxed);
                i * 3 + round
            });
            assert_eq!(got, (0..n).map(|i| i * 3 + round).collect::<Vec<_>>());
            assert!(hits.iter().all(|h| h.load(Ordering::Relaxed) == 1), "round {round}");
        }
    }

    /// A job asked for inside a piece, or while another runs, runs on its caller alone, whole.
    #[test]
    fn nested_and_concurrent_jobs_run_whole() {
        start_helpers();
        let got = each(8, |i| each(5, |j| i * 10 + j).iter().sum::<usize>());
        assert_eq!(got, (0..8).map(|i| (0..5).map(|j| i * 10 + j).sum::<usize>()).collect::<Vec<_>>());
        let threads: Vec<_> = (0..4).map(|t| std::thread::spawn(move || each(100, |i| i + t).iter().sum::<usize>())).collect();
        for (t, h) in threads.into_iter().enumerate() {
            assert_eq!(h.join().unwrap(), (0..100).map(|i| i + t).sum::<usize>());
        }
    }

    /// The scan in parts finds what one pass finds, in the same order, with parts of every
    /// size (empty ones too) and a buffer longer than they are.
    #[test]
    fn a_filter_in_parts_finds_what_one_pass_finds() {
        start_helpers();
        let xs: Vec<u32> = (0..6213u32).map(|i| i.wrapping_mul(2654435761) % 1000).collect();
        let one: Vec<usize> = (0..xs.len()).filter(|&i| xs[i] < 37).collect();
        for starts in [even(xs.len(), 512), even(xs.len(), 1), vec![0, 0, 100, 100, 6000, 6213]] {
            let mut buf = vec![0usize; xs.len() + 9];
            let ranges: Vec<_> = starts.windows(2).map(|w| w[0]..w[1]).collect();
            let filled = parts(&mut buf, &starts, |k, out| {
                let mut n = 0;
                for i in ranges[k].clone().filter(|&i| xs[i] < 37) {
                    out[n] = i;
                    n += 1;
                }
                n
            });
            let many: Vec<usize> = filled.iter().enumerate().flat_map(|(k, &n)| buf[starts[k]..starts[k] + n].iter().copied()).collect();
            assert_eq!(one, many);
        }
    }
}
