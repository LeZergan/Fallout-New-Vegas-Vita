//! What was read from the packs lately, kept in memory the heap has to spare, as it lies on the
//! card (packed): a place walked back to, a texture evicted from the GPU and a room read ahead
//! (`worldpak::ahead`, `texpak::ahead`) do not ask the card again.
//!
//! All of it lies in one block ([`Pool`]), filled round and round: the oldest is written over, and
//! what is asked for shortly before its turn is written anew. One block and not a file here and a
//! file there, because it is the heap's reserve too: an allocation that fails gives the block back
//! ([`release`]), and a hole of its whole size is there for it. A big room unpacks into 27 MiB in
//! one piece, which a heap with 80 MiB free in pieces did not have (2026-12-14).
//!
//! Off until the game gives it a budget, which it does again every few seconds from what the heap
//! has free.

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// A file kept: its pack's number and its key in that pack.
pub type Id = (u32, u64);

/// The heap has little left: whoever reads a place reads one thing after the other ([`set_short`]).
static SHORT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Said by the game when it counts its heap. Three squares, three of the distance and four of the horizon read at once
/// hold 18 MiB until they are on the GPU: after seven rooms in a row that was more than there was (Vita, 2026-12-28).
pub fn set_short(short: bool) {
    SHORT.store(short, Ordering::Relaxed);
}

pub fn short() -> bool {
    SHORT.load(Ordering::Relaxed)
}

/// The heap's free memory lies in small pieces ([`set_crumbs`]).
static CRUMBS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Said by the game too: then three squares read at once wait for each other with their arms full (Vita, 2026-12-28).
pub fn set_crumbs(crumbs: bool) {
    CRUMBS.store(crumbs, Ordering::Relaxed);
}

/// Whether a place is read one square after the other.
pub fn one_by_one() -> bool {
    short() || CRUMBS.load(Ordering::Relaxed)
}

/// The block's size goes by these.
const STEP: usize = 8 << 20;

/// One block of the system's memory, its bytes not set until written.
struct Pool {
    at: *mut u8,
    len: usize,
}

// SAFETY: the block is this value's own, and only reached under the lock.
unsafe impl Send for Pool {}

impl Pool {
    /// A block of `len` bytes, or None when the heap has no such hole. Asked of the system
    /// itself: the game's allocator ends the run when it has nothing to give.
    fn new(len: usize) -> Option<Pool> {
        let l = Layout::from_size_align(len, 64).ok().filter(|_| len > 0)?;
        // SAFETY: a layout of more than no bytes.
        let at = unsafe { System.alloc(l) };
        // Not `then_some(Pool { .. })`: made in either case, the one without memory was dropped, which gives a null
        // block back; the compiler may take that as never happening, and left the question out. The first file kept
        // was then written to address 0 (Vita, crumb3-s49, 2026-12-29).
        if at.is_null() {
            return None;
        }
        Some(Pool { at, len })
    }

    fn write(&mut self, off: usize, b: &[u8]) {
        assert!(off + b.len() <= self.len);
        // SAFETY: inside the block (above), which nothing else refers to.
        unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), self.at.add(off), b.len()) }
    }

    /// Adds `len` bytes written at `off` before to `out`.
    fn read(&self, off: usize, len: usize, out: &mut Vec<u8>) {
        assert!(off + len <= self.len);
        // SAFETY: inside the block, and `write` set these bytes: `Keep::files` only names such.
        out.extend_from_slice(unsafe { std::slice::from_raw_parts(self.at.add(off), len) })
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        // SAFETY: got from the system with this very layout.
        unsafe { System.dealloc(self.at, Layout::from_size_align_unchecked(self.len, 64)) }
    }
}

#[derive(Default)]
struct Keep {
    pool: Option<Pool>,
    /// Where each file lies: its offset and length.
    files: HashMap<Id, (usize, usize)>,
    by_place: BTreeMap<usize, Id>,
    /// Where the next file goes.
    next: usize,
    bytes: usize,
}

impl Keep {
    fn size(&self) -> usize {
        self.pool.as_ref().map_or(0, |p| p.len)
    }

    /// A block of `len` bytes, empty (a smaller one when there is no such hole).
    fn resize(&mut self, mut len: usize) {
        self.clear();
        self.pool = None;
        while len > 0 && self.pool.is_none() {
            self.pool = Pool::new(len);
            len -= STEP.min(len);
        }
    }

    fn clear(&mut self) {
        self.files.clear();
        self.by_place.clear();
        (self.next, self.bytes) = (0, 0);
    }

    /// Forgets the files that begin from `from` up to `to`.
    fn forget(&mut self, from: usize, to: usize) {
        while let Some((&off, &id)) = self.by_place.range(from..to).next() {
            self.by_place.remove(&off);
            if let Some((_, n)) = self.files.remove(&id) {
                self.bytes -= n;
            }
        }
    }

    fn put(&mut self, id: Id, b: &[u8]) {
        if b.is_empty() || b.len() > self.size() / 2 || self.files.contains_key(&id) {
            return;
        }
        if self.next + b.len() > self.size() {
            self.forget(self.next, usize::MAX);
            self.next = 0;
        }
        let at = self.next;
        self.forget(at, at + b.len());
        if let Some(p) = self.pool.as_mut() {
            p.write(at, b);
        }
        self.files.insert(id, (at, b.len()));
        self.by_place.insert(at, id);
        self.next = at + b.len();
        self.bytes += b.len();
    }

    fn get(&mut self, id: Id, out: &mut Vec<u8>) -> bool {
        let Some(&(at, n)) = self.files.get(&id) else { return false };
        let Some(p) = self.pool.as_ref() else { return false };
        p.read(at, n, out);
        // Its turn to be written over comes within a quarter of the block: to the front.
        let size = self.size();
        if (at + size - self.next) % size < size / 4 {
            self.forget(at, at + 1);
            self.put(id, out);
        }
        true
    }
}

static KEEP: Mutex<Option<Keep>> = Mutex::new(None);
/// The block's size, to ask without the lock.
static SIZE: AtomicUsize = AtomicUsize::new(0);

fn keep() -> MutexGuard<'static, Option<Keep>> {
    KEEP.lock().unwrap_or_else(|p| p.into_inner())
}

/// What was asked of the card and what was not, since the start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Reads, the bytes they took and the part files opened for them.
    pub reads: u64,
    pub read_bytes: u64,
    pub opens: u64,
    /// Of those, the reads nobody waited for ([`unhurried`]), and their bytes.
    pub ahead: u64,
    pub ahead_bytes: u64,
    /// Files found in memory, and their bytes.
    pub hits: u64,
    pub hit_bytes: u64,
}

static READS: AtomicU64 = AtomicU64::new(0);
static READ_BYTES: AtomicU64 = AtomicU64::new(0);
static OPENS: AtomicU64 = AtomicU64::new(0);
static AHEAD: AtomicU64 = AtomicU64::new(0);
static AHEAD_BYTES: AtomicU64 = AtomicU64::new(0);
static HITS: AtomicU64 = AtomicU64::new(0);
static HIT_BYTES: AtomicU64 = AtomicU64::new(0);

pub fn stats() -> Stats {
    let of = |a: &AtomicU64| a.load(Ordering::Relaxed);
    Stats { reads: of(&READS), read_bytes: of(&READ_BYTES), opens: of(&OPENS), ahead: of(&AHEAD), ahead_bytes: of(&AHEAD_BYTES), hits: of(&HITS), hit_bytes: of(&HIT_BYTES) }
}

std::thread_local! {
    static UNHURRIED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f`, whose reads on this thread are for later: counted apart, and what it finds in
/// memory not counted as spared.
pub(crate) fn unhurried<T>(f: impl FnOnce() -> T) -> T {
    let was = UNHURRIED.replace(true);
    let out = f();
    UNHURRIED.set(was);
    out
}

pub(crate) fn count_read(bytes: usize) {
    if UNHURRIED.get() {
        AHEAD.fetch_add(1, Ordering::Relaxed);
        AHEAD_BYTES.fetch_add(bytes as u64, Ordering::Relaxed);
    }
    READS.fetch_add(1, Ordering::Relaxed);
    READ_BYTES.fetch_add(bytes as u64, Ordering::Relaxed);
}

pub(crate) fn count_open() {
    OPENS.fetch_add(1, Ordering::Relaxed);
}

/// The block's size, bytes: 0 while nothing is kept.
pub fn budget() -> usize {
    SIZE.load(Ordering::Relaxed)
}

/// Bytes kept now.
pub fn held() -> usize {
    keep().as_ref().map_or(0, |k| k.bytes)
}

/// The most memory to take. What is kept goes with a change of the block, so it only changes when
/// it must (more than allowed) or is well worth it (twice as much allowed).
pub fn set_budget(bytes: usize) {
    let want = bytes / STEP * STEP;
    let now = budget();
    if want >= now && want < (now * 2).max(1) {
        return;
    }
    let mut g = keep();
    let k = g.get_or_insert_with(Keep::default);
    k.resize(want);
    SIZE.store(k.size(), Ordering::Relaxed);
}

/// Whether a file of `len` bytes would be kept.
pub fn fits(len: usize) -> bool {
    len <= budget() / 2
}

pub(crate) fn get(id: Id) -> Option<Arc<Vec<u8>>> {
    // The room for it first: no large allocation under the lock, which `release` needs.
    let n = keep().as_ref()?.files.get(&id)?.1;
    let mut b = Vec::with_capacity(n);
    if !keep().as_mut()?.get(id, &mut b) {
        return None;
    }
    if !UNHURRIED.get() {
        HITS.fetch_add(1, Ordering::Relaxed);
        HIT_BYTES.fetch_add(b.len() as u64, Ordering::Relaxed);
    }
    Some(Arc::new(b))
}

pub(crate) fn has(id: Id) -> bool {
    keep().as_ref().is_some_and(|k| k.files.contains_key(&id))
}

pub(crate) fn put(id: Id, b: &[u8]) {
    if fits(b.len()) {
        if let Some(k) = keep().as_mut() {
            k.put(id, b);
        }
    }
}

/// Gives the block back, for an allocation that failed: called by the allocator itself, so it
/// asks for no memory, and waits for the lock a moment only (this thread may hold it). How many
/// bytes it let go of. The game's next look at the heap sets a new budget.
pub fn release() -> usize {
    for _ in 0..50 {
        if let Ok(mut g) = KEEP.try_lock() {
            let Some(k) = g.as_mut() else { return 0 };
            let n = k.size();
            k.resize(0);
            SIZE.store(0, Ordering::Relaxed);
            return n;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(n: usize) -> Vec<u8> {
        vec![n as u8; n]
    }

    fn of(size: usize) -> Keep {
        Keep { pool: Pool::new(size), ..Default::default() }
    }

    fn got(k: &mut Keep, i: u64) -> Option<usize> {
        let mut v = Vec::new();
        k.get((0, i), &mut v).then(|| {
            assert!(v.iter().all(|&b| b == v.len() as u8));
            v.len()
        })
    }

    #[test]
    fn no_such_hole_keeps_nothing() {
        assert!(Pool::new(std::hint::black_box(isize::MAX as usize - 4096)).is_none());
        let mut k = Keep { pool: Pool::new(isize::MAX as usize - 4096), ..Default::default() };
        k.put((0, 1), &file(25));
        assert_eq!((k.size(), k.bytes, got(&mut k, 1)), (0, 0, None));
    }

    #[test]
    fn the_oldest_is_written_over() {
        let mut k = of(100);
        for i in 0..4 {
            k.put((0, i), &file(25));
        }
        assert_eq!((k.bytes, k.files.len()), (100, 4));
        // Where 0 and half of 1 lay.
        k.put((0, 9), &file(30));
        assert_eq!((got(&mut k, 0), got(&mut k, 1), got(&mut k, 3), got(&mut k, 9)), (None, None, Some(25), Some(30)));
        assert_eq!((k.bytes, k.files.len(), k.by_place.len()), (80, 3, 3));
        // Too large for the block, or there already: nothing changes.
        k.put((0, 5), &file(51));
        k.put((0, 9), &file(30));
        assert_eq!(k.bytes, 80);
        // The end of the block is skipped by what does not fit there.
        k.put((0, 6), &file(45)); // 30 to 75
        k.put((0, 7), &file(26)); // 0 to 26
        assert_eq!((got(&mut k, 6), got(&mut k, 7), got(&mut k, 9), got(&mut k, 3)), (Some(45), Some(26), None, None));
        assert_eq!((k.bytes, k.files.len(), k.by_place.len()), (71, 2, 2));
        k.resize(0);
        assert_eq!((k.bytes, k.size(), got(&mut k, 7)), (0, 0, None));
        k.put((0, 1), &file(1));
        assert_eq!(k.bytes, 0);
    }

    /// With files up to an eighth of the block, as nearly all are: the turn of one in use never
    /// comes unseen (a file and the end it skips are less than the quarter looked ahead).
    #[test]
    fn what_is_used_stays() {
        let mut k = of(100);
        k.put((0, 0), &file(10));
        for i in 1..200 {
            k.put((0, i), &file(1 + (i as usize * 5) % 12));
            assert_eq!(got(&mut k, 0), Some(10), "after {i}");
            assert_eq!(k.bytes, k.files.values().map(|f| f.1).sum::<usize>());
            let mut end = 0;
            for (&at, id) in &k.by_place {
                assert!(at >= end, "two files over each other");
                end = at + k.files[id].1;
            }
            assert!(end <= 100);
        }
    }
}
