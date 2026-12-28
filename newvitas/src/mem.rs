//! Memory budget: DMR growth, free-memory queries, the asset arena and peak tracking.

use crate::config::{self, MIB};
use crate::sys;
use core::ffi::c_void;
use std::alloc::GlobalAlloc as _;
use std::sync::Mutex;

#[derive(Clone, Copy, Debug)]
pub struct Free {
    pub user: u32,
    pub cdram: u32,
    pub phycont: u32,
}

pub fn query_free() -> Free {
    let mut info = sys::SceKernelFreeMemorySizeInfo {
        size: core::mem::size_of::<sys::SceKernelFreeMemorySizeInfo>() as i32,
        ..Default::default()
    };
    unsafe { sys::sceKernelGetFreeMemorySize(&mut info) };
    Free { user: info.size_user as u32, cdram: info.size_cdram as u32, phycont: info.size_phycont as u32 }
}

/// What was free in vitaGL's CDRAM pool at the last [`report`], bytes; 0 before the first.
/// Asking walks that heap, about 9 ms on the Vita, and `report` does it in a frame's spare
/// time every few seconds: who only wants to know whether it runs low reads that.
static VRAM_FREE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn vram_free_seen() -> usize {
    VRAM_FREE.load(std::sync::atomic::Ordering::Relaxed)
}

/// What is free of the video memory at this moment, for one question at a loading (it walks
/// the pool). 0: not known (the PC).
pub fn vram_free_now() -> usize {
    #[cfg(target_os = "vita")]
    // Safety: it only adds up the pool's free blocks.
    unsafe {
        sys::vglMemFree(sys::VGL_MEM_VRAM) as usize
    }
    #[cfg(not(target_os = "vita"))]
    0
}

/// Whether a room of `file` bytes and its people fit in `free` bytes of video memory only
/// without the land outside. What does not fit goes into main memory, where the GPU reads it a
/// third slower: the Lucky 38's Securitron basement (1 MiB in its file, 27 on the GPU with its
/// people) ran at 18 FPS or at 26 by what the start menu had shown (Vita, 2026-12-26; 28 now,
/// with the glow gone too).
pub fn room_wants_land(file: usize, free: usize) -> bool {
    free > 0 && free < 10 * MIB as usize + 16 * file
}

static GL_RAM_FREE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// What vitaGL's share of main memory had free at the last [`report`].
pub fn gl_ram_free_seen() -> usize {
    GL_RAM_FREE.load(std::sync::atomic::Ordering::Relaxed)
}

static SPARE_FREE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// What vitaGL's contiguous share of main memory had free at the last [`report`]: it turns there last.
pub fn spare_free_seen() -> usize {
    SPARE_FREE.load(std::sync::atomic::Ordering::Relaxed)
}

/// [`vram_low`], but under GameOS what does not fit in video memory goes into the large share
/// of main memory there: only when that runs short too.
pub fn gpu_low(vram_free: usize, ram_free: usize, gameos: bool) -> bool {
    vram_low(vram_free) && !(gameos && ram_free > 24 * MIB as usize)
}

/// Whether so little is free (0: not known) that textures nobody draws now should go.
pub fn vram_low(free: usize) -> bool {
    free > 0 && free < 10 * MIB as usize
}

/// What the GPU had free of all its memory at the last [`report`]; 0 before the first.
pub fn gpu_free_seen() -> usize {
    vram_free_seen() + gl_ram_free_seen() + spare_free_seen()
}

/// What the GPU has free by now: what the last [`report`] counted (the count is too slow for every
/// frame), less what the land and the textures have grown by since.
#[derive(Default)]
pub struct GpuRoom {
    counted: usize,
    held: usize,
}

impl GpuRoom {
    /// A place's land with its textures, and a person or two beside it.
    const LITTLE: usize = 10 * MIB as usize;

    /// Whether less than that is left; `counted` is [`gpu_free_seen`], `held` what the land and the
    /// textures have now.
    pub fn little(&mut self, counted: usize, held: usize) -> bool {
        if counted != self.counted {
            *self = GpuRoom { counted, held };
        }
        counted > 0 && (counted + self.held).saturating_sub(held) < Self::LITTLE
    }

    /// Something found no room: little is left until it is counted again.
    pub fn none_left(&mut self) {
        self.held = 0;
    }
}

fn mib(bytes: u64) -> f32 {
    bytes as f32 / MIB as f32
}

static GRANTED: Mutex<u32> = Mutex::new(0);

/// Grows the MAIN budget through DMR. Returns the bytes granted (0 without DMR).
pub fn grow_budget() -> u32 {
    let before = query_free().user;
    let mut total = 0u32;
    let mut last_err = 0u32;
    let mut free = before;
    'steps: for step in config::GROW_STEPS {
        loop {
            let ret = unsafe { sys::sceAppMgrGrowMemory(step, 1) };
            if ret < 0 {
                last_err = ret as u32;
                break;
            }
            // A system that says yes and gives nothing (Vita3K does, every time).
            let now = query_free().user;
            if now <= free {
                break 'steps;
            }
            free = now;
            total += step;
        }
    }
    *GRANTED.lock().unwrap() = total;
    if total == 0 {
        crate::perf!(RamBound, "DMR: no growth granted (last error 0x{last_err:08X}). Install DMR under *KERNEL.");
    } else {
        let after = query_free().user;
        crate::info!(
            "DMR: MAIN budget grown by {:.1} MiB (free RAM {:.1} -> {:.1} MiB; the cap is 381 MiB in total)",
            mib(total as u64),
            mib(before as u64),
            mib(after as u64)
        );
    }
    total
}

/// One block of main RAM the engine sub-allocates for asset caches.
pub struct Arena {
    pub block: sys::SceUID,
    #[allow(dead_code)] // the cache allocator built on the arena reads it
    pub base: *mut u8,
    pub size: u32,
}

impl Arena {
    pub fn reserve(wanted: u32) -> Option<Arena> {
        let mut size = wanted & !(MIB - 1);
        while size >= 16 * MIB {
            let block =
                unsafe { sys::sceKernelAllocMemBlock(c"nv_arena".as_ptr(), sys::SCE_KERNEL_MEMBLOCK_TYPE_USER_RW, size, core::ptr::null_mut()) };
            if block >= 0 {
                let mut base: *mut c_void = core::ptr::null_mut();
                unsafe { sys::sceKernelGetMemBlockBase(block, &mut base) };
                crate::info!("Arena: reserved {:.0} MiB for asset caches", mib(size as u64));
                return Some(Arena { block, base: base.cast(), size });
            }
            size -= 8 * MIB;
        }
        crate::perf!(RamBound, "Arena: could not reserve even 16 MiB of main RAM");
        None
    }
}

impl Drop for Arena {
    fn drop(&mut self) {
        unsafe { sys::sceKernelFreeMemBlock(self.block) };
    }
}

#[derive(Default)]
struct Peaks {
    heap: usize,
    gl_ram: usize,
    gl_vram: usize,
}
static PEAKS: Mutex<Peaks> = Mutex::new(Peaks { heap: 0, gl_ram: 0, gl_vram: 0 });

/// Logs current and peak use; tags [RAM-bound]/[VMEM-bound] over the ceilings.
pub fn report(label: &str, arena_size: u32, gl_ram_pool: u32, gl_vram_pool: u32) {
    let f = query_free();
    let heap = unsafe { sys::mallinfo() }.uordblks;
    let gl_ram_free = unsafe { sys::vglMemFree(sys::VGL_MEM_RAM) };
    let gl_vram_free = unsafe { sys::vglMemFree(sys::VGL_MEM_VRAM) };
    let gl_spare_free = unsafe { sys::vglMemFree(sys::VGL_MEM_SLOW) };
    SPARE_FREE.store(gl_spare_free.max(1), std::sync::atomic::Ordering::Relaxed);
    // Never 0 once asked: a pool with nothing left counted as "not known", so nothing was
    // given back when it was needed most (2026-12-25).
    VRAM_FREE.store(gl_vram_free.max(1), std::sync::atomic::Ordering::Relaxed);
    GL_RAM_FREE.store(gl_ram_free.max(1), std::sync::atomic::Ordering::Relaxed);
    let gl_ram = (gl_ram_pool as usize).saturating_sub(gl_ram_free);
    let gl_vram = (gl_vram_pool as usize).saturating_sub(gl_vram_free);

    let mut p = PEAKS.lock().unwrap();
    p.heap = p.heap.max(heap);
    p.gl_ram = p.gl_ram.max(gl_ram);
    p.gl_vram = p.gl_vram.max(gl_vram);

    let ram_now = (heap + gl_ram) as u64 + arena_size as u64;
    let ram_peak = (p.heap + p.gl_ram) as u64 + arena_size as u64;
    let granted = *GRANTED.lock().unwrap();
    crate::info!(
        "MEM {label} | RAM now {:.1} peak {:.1} / {:.0} MiB (heap {:.1}/{:.0}, glRAM {:.1}/{:.0}, arena {:.0}, DMR +{:.0}, free {:.1}) \
         | VMEM now {:.1} peak {:.1} / {:.0} MiB (pool {:.1}, free {:.1}) | phycont free {:.1}, of the pool {:.1}",
        mib(ram_now),
        mib(ram_peak),
        mib(config::RAM_CEILING as u64),
        mib(heap as u64),
        mib(config::NEWLIB_HEAP as u64),
        mib(gl_ram as u64),
        mib(gl_ram_pool as u64),
        mib(arena_size as u64),
        mib(granted as u64),
        // Below zero when the app is over its share: then no thread gets a stack.
        f.user as i32 as f32 / MIB as f32,
        mib(gl_vram as u64),
        mib(p.gl_vram as u64),
        mib(config::VMEM_CEILING as u64),
        mib(gl_vram_pool as u64),
        mib(f.cdram as u64),
        mib(f.phycont as u64),
        mib(gl_spare_free as u64),
    );
    #[cfg(all(target_os = "vita", feature = "devscript"))]
    crate::info!(
        "MEM largest block of the heap to be had: {:.1} MiB; large pieces: {:.1} of {:.0} MiB free; sounds: {:.1} of {:.0} MiB free",
        mib(largest() as u64), mib(crate::spare::free() as u64), mib(crate::spare::BYTES as u64), mib(crate::sound_room::free() as u64), mib(crate::sound_room::BYTES as u64)
    );
    #[cfg(target_os = "vita")]
    {
        let (waits, lifts, worst) = crate::heap_lock::take_waits();
        if waits > 0 {
            crate::info!("Heap lock: {waits} waits of over 1 ms since the last report, the holder lifted {lifts} times, {worst:.1} ms the longest");
        }
        #[cfg(feature = "devscript")]
        if let Some(who) = crate::heap_lock::take_who() {
            crate::info!("Heap lock: {who}");
        }
        #[cfg(feature = "devscript")]
        if let Some(slow) = crate::heap_lock::take_slow() {
            crate::info!("Heap lock: slowest requests: {slow}");
        }
        #[cfg(feature = "devscript")]
        if let Some(held) = crate::heap_lock::take_held() {
            crate::info!("Heap lock: held {held}");
        }
    }
    if ram_peak > config::RAM_CEILING as u64 {
        crate::perf!(RamBound, "RAM peak {:.1} MiB is over the {:.0} MiB ceiling", mib(ram_peak), mib(config::RAM_CEILING as u64));
    }
    if p.gl_vram > config::VMEM_CEILING as usize {
        crate::perf!(VmemBound, "VMEM peak {:.1} MiB is over the {:.0} MiB ceiling", mib(p.gl_vram as u64), mib(config::VMEM_CEILING as u64));
    }
}


/// The largest block the heap has to give, to 256 KiB (asked for and given back).
#[cfg(all(target_os = "vita", feature = "devscript"))]
fn largest() -> usize {
    let (mut yes, mut no) = (0usize, 512usize);
    while no - yes > 1 {
        let n = (yes + no) / 2;
        let l = std::alloc::Layout::from_size_align(n << 18, 8).unwrap();
        // SAFETY: a plain block, freed at once.
        // (Unless something is done with it the compiler leaves both calls out: the reports said
        // 127.8 MiB whatever there was.)
        let p = std::hint::black_box(unsafe { std::alloc::GlobalAlloc::alloc(&std::alloc::System, l) });
        if p.is_null() {
            no = n;
        } else {
            unsafe { std::alloc::GlobalAlloc::dealloc(&std::alloc::System, p, l) };
            yes = n;
        }
    }
    yes << 18
}

/// Whether the heap still has a whole piece of [`config::HEAP_PIECE`]. The block the kept files
/// lie in is one: the heap gets it back when it has no other (`keep::release`). Not counted, it
/// was the very piece missed: given up, taken again half a minute later, and given up again.
fn whole() -> bool {
    if nvv_cooked::keep::budget() >= config::HEAP_PIECE {
        return true;
    }
    let l = std::alloc::Layout::from_size_align(config::HEAP_PIECE, 8).unwrap();
    // SAFETY: a plain block, freed at once.
    let p = std::hint::black_box(unsafe { std::alloc::GlobalAlloc::alloc(&std::alloc::System, l) });
    if !p.is_null() {
        unsafe { std::alloc::GlobalAlloc::dealloc(&std::alloc::System, p, l) };
    }
    !p.is_null()
}

/// Large pieces and reads as before `spare::first` (a test's comparison).
fn as_it_was() -> bool {
    #[cfg(feature = "devscript")]
    return crate::spare::AS_IT_WAS.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(feature = "devscript"))]
    false
}

/// Nothing is kept (a test's comparison).
#[cfg(feature = "devscript")]
pub static KEEP_OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Gives what the heap has over ([`config::HEAP_RESERVE`]) to the files kept in memory
/// (`nvv_cooked::keep`), or takes it back. (The decoded sounds have a block of their own, `crate::sound_room`.) Every few
/// seconds and at every door: the count walks the free chunks.
/// `loading`: behind a loading picture. What is kept goes when the room for it shrinks, so it
/// does not shrink there while the heap has some left (`keep::release` still frees it in need).
/// A heap whose free memory lies in small pieces only gives all of it up, however much it is:
/// the pieces beside it grow together again.
pub fn balance(loading: bool) {
    use nvv_cooked::keep;
    let used = unsafe { sys::mallinfo() }.uordblks;
    // With what the large pieces' own block has over the last resort.
    let free = (config::NEWLIB_HEAP as usize).saturating_sub(used) + crate::spare::free().saturating_sub(config::LAST_RESORT);
    let short = free + keep::budget() < config::HEAP_SHORT;
    if short != keep::short() {
        crate::info!("Memory: {:.0} MiB of the heap free: {}", mib(free as u64), if short { "places are read one square at a time" } else { "read as usual again" });
        keep::set_short(short);
    }
    let (asked, last, out) = crate::spare::needed();
    if asked > 0 {
        crate::info!("Memory: the heap had no piece {asked} times, the last of {last} bytes; {:.1} MiB of the spare block in use", mib(out as u64));
    }
    // For half a minute (this is asked every three seconds): given back at once the files kept
    // would be read and dropped by turns.
    static BROKEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let was = BROKEN.load(std::sync::atomic::Ordering::Relaxed);
    // Not for what still lies in the spare block: a block that stays there for good would hold
    // the files off for good, and letting them go does not move it.
    // Nor for a heap in small pieces alone: the large ones have a block of their own (`crate::spare::first`); a place is
    // read one square after the other then.
    let whole = whole();
    keep::set_crumbs((asked > 0 || !whole) && !as_it_was());
    let now = if asked > 0 || (!whole && as_it_was()) { 10 } else { was.saturating_sub(1) };
    BROKEN.store(now, std::sync::atomic::Ordering::Relaxed);
    if (was > 0) != (now > 0) {
        crate::info!("Memory: {}", if now > 0 { "in small pieces only: the files kept go" } else { "whole pieces for a while now" });
    }
    if now > 0 {
        keep::set_budget(0);
        return;
    }
    let budget = (keep::budget() + free).saturating_sub(config::HEAP_RESERVE).min(config::KEEP_MOST);
    #[cfg(feature = "devscript")]
    let budget = if KEEP_OFF.load(std::sync::atomic::Ordering::Relaxed) { 0 } else { budget };
    let was = keep::budget();
    if loading && budget < was && free > config::HEAP_RESERVE / 2 {
        return;
    }
    keep::set_budget(budget);
    let budget = keep::budget();
    if was != budget {
        crate::info!("Files kept in memory: {:.0} MiB at most ({:.0} MiB of the heap free)", mib(budget as u64), mib(free as u64));
    }
}

/// What the files kept in memory spared the card, for the log.
pub fn report_kept() {
    use nvv_cooked::keep;
    let s = keep::stats();
    crate::info!(
        "CARD waited for {} reads, {:.1} MiB; ahead {} reads, {:.1} MiB; {} parts opened | from memory {} files, {:.1} MiB | kept {:.1} of {:.1} MiB",
        s.reads - s.ahead, mib(s.read_bytes - s.ahead_bytes), s.ahead, mib(s.ahead_bytes), s.opens, s.hits, mib(s.hit_bytes), mib(keep::held() as u64), mib(keep::budget() as u64)
    );
    #[cfg(all(target_os = "vita", feature = "devscript"))]
    {
        let (now, most) = crate::waits::open_files();
        crate::info!("CARD files open {now}, {most} at most");
        let w = nvv_render::motion::WORLD.with_borrow_mut(|m| m.take());
        crate::info!(
            "WALKERS drawn {} times, {} frames of walking: {} halts, {} leaps (worst {:.1} units too far), {} sharp turns, {} put elsewhere",
            w.seen, w.steps, w.halts, w.leaps, w.worst, w.snaps, w.placed
        );
        if let Some((id, from, to)) = w.worst_of.filter(|_| w.worst > 10.0) {
            crate::info!("WALKERS the longest leap: {id:08X} from {from:.0} to {to:.0}");
        }
    }
}

/// The system allocator: when it has no memory to give, the files kept in memory go and it is
/// asked once more; then the spare block, then for a moment longer ([`later`]).
/// Small blocks go through the Rust port's small-block cache first (`small_cache`), as its
/// `DecodeArena` does (`vita/nvv-game/src/decode_arena.rs`, `impl GlobalAlloc`).
pub struct Guarded;

/// As `f`: a request to the heap, timed in a lab build.
#[inline(always)]
fn timed<R>(kind: usize, was: usize, size: usize, f: impl FnOnce() -> R) -> R {
    #[cfg(target_os = "vita")]
    return crate::heap_lock::timed(kind, was, size, f);
    #[cfg(not(target_os = "vita"))]
    {
        let _ = (kind, was, size);
        f()
    }
}

/// The frame's own thread (0: not said yet).
static MAIN: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

fn this_thread() -> i32 {
    #[cfg(target_os = "vita")]
    return unsafe { crate::sys::sceKernelGetThreadId() };
    #[cfg(not(target_os = "vita"))]
    1
}

/// Marks this thread as the frame's (`main`).
pub fn mark_main_thread() {
    MAIN.store(this_thread(), std::sync::atomic::Ordering::Relaxed);
}

/// Whether this is the frame's own thread. (Asked by the allocator: by number, since a thread's own store takes memory.)
pub fn on_main() -> bool {
    MAIN.load(std::sync::atomic::Ordering::Relaxed) == this_thread()
}

/// Nobody has a piece for `l` now. What others hold for a moment comes back (a file on its way to the GPU), so a thread
/// beside the frame's waits up to 3 s for it, the frame's own 0.1 s.
#[cold]
fn later(l: std::alloc::Layout) -> *mut u8 {
    // More than the heap ever has in one piece: no use.
    let times = if l.size() > crate::spare::BYTES * 3 { 0 } else if on_main() { 10 } else { 300 };
    for _ in 0..times {
        std::thread::sleep(std::time::Duration::from_millis(10));
        let mut p = unsafe { std::alloc::System.alloc(l) };
        if p.is_null() {
            p = crate::spare::take(l);
        }
        if !p.is_null() {
            return p;
        }
    }
    crate::log::out_of_memory(l.size());
    std::ptr::null_mut()
}

/// What asked for memory and got none dies like any other mistake: a read is begun again (`nvv_cooked::again::tried`), the
/// log is told. Before, the process was to end; on the Vita that ended the one thread alone, without a word, and the
/// places it was to read never came: a loading picture for good (2026-12-28).
pub fn no_memory(l: std::alloc::Layout) {
    if !std::thread::panicking() {
        panic!("no memory for {} bytes", l.size());
    }
}

/// A block for `l` of those with memory of their own: the decoded sounds' pieces, the large ones. Null: the heap's.
#[inline]
fn own_room(l: std::alloc::Layout) -> *mut u8 {
    let p = crate::sound_room::take(l);
    if p.is_null() { crate::spare::first(l) } else { p }
}

impl Guarded {
    unsafe fn system(&self, l: std::alloc::Layout) -> *mut u8 {
        let p = own_room(l);
        if !p.is_null() {
            return p;
        }
        let mut p = timed(0, 0, l.size(), || unsafe { std::alloc::System.alloc(l) });
        if p.is_null() && nvv_cooked::keep::release() > 0 {
            p = unsafe { std::alloc::System.alloc(l) };
        }
        if p.is_null() {
            p = crate::spare::take(l);
        }
        if p.is_null() { later(l) } else { p }
    }
}

impl Guarded {
    // (The names end in _ beside the trait's, which count the blocks in the test builds.)
    unsafe fn alloc_(&self, l: std::alloc::Layout) -> *mut u8 {
        let q = crate::snap_pool::take(l);
        if !q.is_null() {
            return q;
        }
        if let Some((class, size)) = crate::small_cache::class_of(l) {
            let q = crate::small_cache::take(class);
            if !q.is_null() {
                return q;
            }
            // A fresh class block (power of two, alignment 8), as the cache frees it.
            return unsafe { self.system(std::alloc::Layout::from_size_align_unchecked(size, 8)) };
        }
        unsafe { self.system(l) }
    }
    unsafe fn alloc_zeroed_(&self, l: std::alloc::Layout) -> *mut u8 {
        if crate::small_cache::class_of(l).is_some() {
            let q = unsafe { self.alloc_(l) };
            if !q.is_null() {
                unsafe { q.write_bytes(0, l.size()) };
            }
            return q;
        }
        let p = own_room(l);
        if !p.is_null() {
            unsafe { p.write_bytes(0, l.size()) };
            return p;
        }
        let mut p = timed(1, 0, l.size(), || unsafe { std::alloc::System.alloc_zeroed(l) });
        if p.is_null() && nvv_cooked::keep::release() > 0 {
            p = unsafe { std::alloc::System.alloc_zeroed(l) };
        }
        if p.is_null() {
            p = crate::spare::take(l);
            if !p.is_null() {
                unsafe { p.write_bytes(0, l.size()) };
            }
        }
        if p.is_null() {
            p = later(l);
            if !p.is_null() {
                unsafe { p.write_bytes(0, l.size()) };
            }
        }
        p
    }
    unsafe fn dealloc_(&self, p: *mut u8, l: std::alloc::Layout) {
        if crate::snap_pool::holds(p) {
            return crate::snap_pool::give(p, l);
        }
        if crate::spare::holds(p) {
            return crate::spare::give(p);
        }
        if crate::sound_room::holds(p) {
            return crate::sound_room::give(p);
        }
        if let Some((class, size)) = crate::small_cache::class_of(l) {
            if !crate::small_cache::keep(p, class) {
                unsafe { crate::small_cache::free(p, size) };
            }
            return;
        }
        timed(2, l.size(), 0, || unsafe { std::alloc::System.dealloc(p, l) })
    }
    unsafe fn realloc_(&self, p: *mut u8, l: std::alloc::Layout, n: usize) -> *mut u8 {
        // SAFETY: the caller guarantees n and the old alignment form a valid layout.
        let new_l = unsafe { std::alloc::Layout::from_size_align_unchecked(n, l.align()) };
        if crate::snap_pool::holds(p) {
            if crate::snap_pool::fits(l, n) {
                return p;
            }
            let q = unsafe { self.alloc_(new_l) };
            if !q.is_null() {
                unsafe { std::ptr::copy_nonoverlapping(p, q, l.size().min(n)) };
                crate::snap_pool::give(p, l);
            }
            return q;
        }
        if crate::sound_room::holds(p) {
            let q = unsafe { self.alloc_(new_l) };
            if !q.is_null() {
                unsafe { std::ptr::copy_nonoverlapping(p, q, l.size().min(n)) };
                crate::sound_room::give(p);
            }
            return q;
        }
        let spare = crate::spare::holds(p);
        if spare && crate::spare::fits(p, n) {
            // Cut to what it holds it may stay for long: a small one goes to the heap, which has a piece for it.
            if n < l.size() {
                if l.size() >= crate::spare::LARGE && n < crate::spare::LARGE && crate::small_cache::class_of(new_l).is_none() && n > 0 {
                    let q = unsafe { std::alloc::System.alloc(new_l) };
                    if !q.is_null() {
                        unsafe { std::ptr::copy_nonoverlapping(p, q, n) };
                        crate::spare::give(p);
                        return q;
                    }
                }
                crate::spare::trim(p, n);
            }
            return p;
        }
        let (old_class, new_class) = (crate::small_cache::class_of(l), crate::small_cache::class_of(new_l));
        if old_class.is_some() && old_class == new_class {
            return p;
        }
        if spare || old_class.is_some() || new_class.is_some() {
            // Into, out of, or between classes: a fresh block and a copy.
            let q = unsafe { self.alloc_(new_l) };
            if !q.is_null() {
                unsafe { std::ptr::copy_nonoverlapping(p, q, l.size().min(n)) };
                unsafe { self.dealloc_(p, l) };
            }
            return q;
        }
        let q = own_room(new_l);
        if !q.is_null() {
            unsafe { std::ptr::copy_nonoverlapping(p, q, l.size().min(n)) };
            unsafe { self.dealloc_(p, l) };
            return q;
        }
        let mut q = timed(3, l.size(), n, || unsafe { std::alloc::System.realloc(p, l, n) });
        if q.is_null() && nvv_cooked::keep::release() > 0 {
            q = unsafe { std::alloc::System.realloc(p, l, n) };
        }
        if q.is_null() {
            // A refused block is still where it was.
            q = crate::spare::take(new_l);
            if q.is_null() {
                q = later(new_l);
            }
            if !q.is_null() {
                unsafe { std::ptr::copy_nonoverlapping(p, q, l.size().min(n)) };
                unsafe { std::alloc::System.dealloc(p, l) };
            }
        }
        q
    }
}

unsafe impl std::alloc::GlobalAlloc for Guarded {
    unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
        let p = unsafe { self.alloc_(l) };
        #[cfg(feature = "devscript")]
        crate::memwho::made(p, l.size());
        p
    }
    unsafe fn alloc_zeroed(&self, l: std::alloc::Layout) -> *mut u8 {
        let p = unsafe { self.alloc_zeroed_(l) };
        #[cfg(feature = "devscript")]
        crate::memwho::made(p, l.size());
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: std::alloc::Layout) {
        #[cfg(feature = "devscript")]
        crate::memwho::gone(p, l.size());
        unsafe { self.dealloc_(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: std::alloc::Layout, n: usize) -> *mut u8 {
        #[cfg(feature = "devscript")]
        crate::memwho::gone(p, l.size());
        let q = unsafe { self.realloc_(p, l, n) };
        #[cfg(feature = "devscript")]
        crate::memwho::made(if q.is_null() { p } else { q }, if q.is_null() { l.size() } else { n });
        q
    }
}

#[global_allocator]
static ALLOC: Guarded = Guarded;

#[cfg(test)]
mod no_memory_tests {
    #[test]
    fn a_read_with_no_memory_dies_alone_and_is_begun_again() {
        std::alloc::set_alloc_error_hook(super::no_memory);
        let mut asked = 0;
        let got = nvv_cooked::again::tried(|| {
            asked += 1;
            // More than there is the first time.
            vec![1u8; if asked == 1 { 1 << 46 } else { 16 }].len()
        });
        assert_eq!((got, asked), (Some(16), 2));
    }
}
