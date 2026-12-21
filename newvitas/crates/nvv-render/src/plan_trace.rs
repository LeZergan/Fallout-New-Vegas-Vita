//! Development only. Fixed scratch on the caller, one writer per task.
//! Times are relative to dispatch. The caller reads them after parts_with joins.
use super::{Instant, Pass, Task};
use std::sync::atomic::{AtomicU32, Ordering};

const CAP: usize = 256;
const MASK: u32 = (1 << 30) - 1;
pub(super) struct Trace {
    epoch: Instant,
    times: [[AtomicU32; 2]; CAP],
}

#[derive(Clone, Copy, Debug)]
struct Piece {
    core: u32,
    pass: Pass,
    grid: (i32, i32),
    batches: usize,
    start: u32,
    end: u32,
}

thread_local! {
    static LAST: std::cell::Cell<Option<(Piece, usize, u64, u64)>> = const { std::cell::Cell::new(None) };
}

pub fn clear() {
    LAST.with(|s| s.set(None));
}

pub fn append(line: &mut String) {
    use std::fmt::Write;
    if let Some((p, count, join, tail)) = LAST.with(|s| s.take()) {
        let _ = write!(line, " | plan last {}/{} c{} {:?} {:?} n{} us {}..{} join {} tail {}",
            count.min(CAP), count, p.core, p.pass, p.grid, p.batches, p.start, p.end, join, tail);
    }
}

impl Trace {
    pub(super) fn new() -> Self {
        Self { times: [const { [const { AtomicU32::new(0) }; 2] }; CAP], epoch: Instant::now() }
    }

    pub(super) fn measure(&self, k: usize, work: impl FnOnce() -> usize) -> usize {
        let Some(slot) = self.times.get(k) else { return work() };
        #[cfg(target_os = "vita")]
        let core = {
            unsafe extern "C" { fn sceKernelGetCpuId() -> i32; }
            // SAFETY: VitaSDK's no-argument query for the current processor.
            unsafe { sceKernelGetCpuId() as u32 & 3 }
        };
        #[cfg(not(target_os = "vita"))]
        let core: u32 = 0;
        let start = self.epoch.elapsed().as_micros().min(MASK as u128) as u32;
        let result = work();
        let end = self.epoch.elapsed().as_micros().min(MASK as u128) as u32;
        slot[0].store(start | (core << 30), Ordering::Relaxed);
        slot[1].store(end, Ordering::Relaxed);
        result
    }

    pub(super) fn finish(&self, tasks: &[Task<'_>], joined: Instant, tail: u64) {
        if tail < 1500 { return }
        let Some((task, slot)) = tasks.iter().zip(&self.times)
            .max_by_key(|(_, slot)| slot[1].load(Ordering::Relaxed)) else { return };
        let mark = slot[0].load(Ordering::Relaxed);
        let pass = task.pass();
        let cell = task.cell();
        let piece = Piece { core: mark >> 30, pass, grid: cell.grid, batches: cell.passes[pass as usize].len(),
            start: mark & MASK, end: slot[1].load(Ordering::Relaxed) };
        let join = joined.duration_since(self.epoch).as_micros() as u64;
        LAST.with(|s| s.set(Some((piece, tasks.len(), join, tail))));
    }
}
