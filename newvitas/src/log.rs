//! Thread-safe log: ux0:data/fnv/log.txt, and the debug console (sceClibPrintf) when
//! `ux0:data/fnv/tty.on` is on the card.
//! Performance and error lines carry a bottleneck tag.
//!
//! File writes go through a writer thread while the game runs: a memory-card write from the
//! main thread showed as one 43–56 ms frame in every 2 s stats window on the user's Vita.
//! While booting they are written at once by the thread that logs (a boot that hung lost
//! its last lines queued for the writer, 2026-11-28), and a watch thread writes, every 2 s,
//! the boot stage under way and the heap ([`stage`]).
use std::sync::atomic::{AtomicBool, Ordering};

use std::ffi::CString;
use std::fs::File;
use std::io::Write;
use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;
use std::thread::JoinHandle;

#[derive(Clone, Copy)]
pub enum Tag {
    Info,
    Warn,
    Error,
    CpuBound,
    GpuBound,
    VmemBound,
    RamBound,
    BandwidthBound,
}

impl Tag {
    fn text(self) -> &'static str {
        match self {
            Tag::Info => "[info]",
            Tag::Warn => "[warn]",
            Tag::Error => "[error]",
            Tag::CpuBound => "[CPU-bound]",
            Tag::GpuBound => "[GPU-bound]",
            Tag::VmemBound => "[VMEM-bound]",
            Tag::RamBound => "[RAM-bound]",
            Tag::BandwidthBound => "[bandwidth-bound]",
        }
    }
}

/// Whether this build logs at all: the test builds and the PC's do. A player's package writes no log
/// file, starts no log threads and holds none of the lines' texts (the user, 2026-12-28).
pub const ON: bool = cfg!(any(feature = "devscript", not(target_os = "vita")));

static TX: Mutex<Option<Sender<String>>> = Mutex::new(None);
static WRITER: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
static FILE: Mutex<Option<File>> = Mutex::new(None);
/// Lines written at once (booting) rather than queued.
static SYNC: AtomicBool = AtomicBool::new(true);
/// Bytes logged this run; past [`MOST`] only warnings and errors go on into the file (hours of
/// play filled megabytes of the card).
static WRITTEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
const MOST: usize = if cfg!(feature = "devscript") { 64 << 20 } else { 4 << 20 };
static STAGE: Mutex<(&'static str, u64)> = Mutex::new(("start", 0));

pub fn init(dir: &str, path: &str) {
    let _ = std::fs::create_dir_all(dir);
    if !ON {
        return;
    }
    // The last run's log is kept beside (a quick second start replaced a whole session's
    // log, 2026-11-28).
    let prev = format!("{}_prev.txt", path.trim_end_matches(".txt"));
    let _ = std::fs::remove_file(&prev);
    let _ = std::fs::rename(path, &prev);
    let Ok(file) = File::create(path) else { return };
    *FILE.lock().unwrap() = Some(file);
    let (tx, rx) = channel::<String>();
    let handle = std::thread::Builder::new().name("nv_log".into()).stack_size(64 * 1024).spawn(move || {
        crate::cpu::background();
        // Ends when every sender is dropped (shutdown), after writing what is queued.
        for line in rx {
            platform_print(&line);
            if let Some(f) = FILE.lock().unwrap().as_mut() {
                let _ = f.write_all(line.as_bytes());
            }
        }
        if let Some(f) = FILE.lock().unwrap().as_mut() {
            let _ = f.flush();
        }
    });
    if let Ok(h) = handle {
        *TX.lock().unwrap() = Some(tx);
        *WRITER.lock().unwrap() = Some(h);
    }
    // The boot watch: the stage under way every 2 s while booting.
    let _ = std::thread::Builder::new().name("nv_watch".into()).stack_size(32 * 1024).spawn(|| {
        crate::cpu::background();
        while SYNC.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_secs(2));
            if !SYNC.load(Ordering::Relaxed) {
                break;
            }
            let (name, since) = *STAGE.lock().unwrap();
            let heap = heap_mib();
            write(Tag::Info, format_args!("boot watch: in \"{name}\" for {:.1} s, heap {heap:.1} MiB", (crate::now_us().saturating_sub(since)) as f64 / 1e6));
        }
    });
}

/// Names the boot stage now under way (the watch thread reports it).
pub fn stage(name: &'static str) {
    *STAGE.lock().unwrap() = (name, crate::now_us());
}

/// Booting is over: lines go to the writer thread, the watch stops.
pub fn booted() {
    SYNC.store(false, Ordering::Relaxed);
}

#[cfg(target_os = "vita")]
fn heap_mib() -> f32 {
    unsafe { crate::sys::mallinfo() }.uordblks as f32 / 1048576.0
}

#[cfg(not(target_os = "vita"))]
fn heap_mib() -> f32 {
    0.0
}

#[inline(always)]
pub fn write(tag: Tag, msg: std::fmt::Arguments<'_>) {
    if ON {
        write_line(tag, msg);
    }
}

fn write_line(tag: Tag, msg: std::fmt::Arguments<'_>) {
    if WRITTEN.load(Ordering::Relaxed) > MOST && !matches!(tag, Tag::Warn | Tag::Error) {
        return;
    }
    let seconds = crate::now_us() as f64 / 1e6;
    let line = format!("{seconds:9.3} {} {msg}\n", tag.text());
    WRITTEN.fetch_add(line.len(), Ordering::Relaxed);
    if SYNC.load(Ordering::Relaxed) {
        platform_print(&line);
        if let Some(f) = FILE.lock().unwrap().as_mut() {
            let _ = f.write_all(line.as_bytes());
        }
        return;
    }
    // The debug console's copy is printed by the writer thread too: sceClibPrintf waits for
    // the console when one listens (VitaLab's USB link), and the logging thread is often the
    // main thread.
    match TX.lock().unwrap().as_ref() {
        Some(tx) => {
            let _ = tx.send(line);
        }
        None => platform_print(&line),
    }
}

/// The log file for a run's last line: the writer often has it just then (the lines of the frame
/// that failed), so it is waited for, 300 ms at most (the thread ending may hold it itself). Asked
/// once, a crash at Primm left neither line nor dump (the Vita, 2026-12-25).
fn last_words() -> Option<std::sync::MutexGuard<'static, Option<File>>> {
    for _ in 0..300 {
        match FILE.try_lock() {
            Ok(g) => return Some(g),
            Err(std::sync::TryLockError::Poisoned(p)) => return Some(p.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(1)),
        }
    }
    None
}

/// An allocation the heap could not give (the run is about to abort: Rust's allocation
/// failure ends the process without a panic, and the queued lines with it): one line
/// written straight into the log file without allocating, the heap's use with it. Only the
/// first few are written.
pub fn out_of_memory(bytes: usize) {
    if !ON {
        return;
    }
    static TOLD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if TOLD.fetch_add(1, Ordering::Relaxed) >= 4 {
        return;
    }
    struct Buf {
        b: [u8; 200],
        n: usize,
    }
    impl std::fmt::Write for Buf {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            let k = s.len().min(self.b.len() - self.n);
            self.b[self.n..self.n + k].copy_from_slice(&s.as_bytes()[..k]);
            self.n += k;
            Ok(())
        }
    }
    let mut buf = Buf { b: [0; 200], n: 0 };
    let _ = std::fmt::Write::write_fmt(
        &mut buf,
        format_args!(
            "{:9.3} [error] OUT OF MEMORY: {bytes} bytes not given (heap {:.1} MiB in use of {} MiB) on {}, after the frame part {}; the run ends\n",
            crate::now_us() as f64 / 1e6,
            heap_mib(),
            crate::config::NEWLIB_HEAP / crate::config::MIB,
            if ON_MAIN.with(|m| m.get()) { "the main thread" } else { "a helper thread" },
            // Read only on the thread that writes it: no torn pointer and length pair.
            if ON_MAIN.with(|m| m.get()) { last_part() } else { "(not followed on helpers)" },
        ),
    );
    if let Some(mut g) = last_words() {
        if let Some(f) = g.as_mut() {
            let _ = f.write_all(&buf.b[..buf.n]);
            let _ = f.flush();
        }
    }
}

thread_local! {
    /// Set on the frame's own thread: an out-of-memory line says which side asked.
    static ON_MAIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Marks this thread as the frame's (`main`).
pub fn mark_main_thread() {
    ON_MAIN.with(|m| m.set(true));
}

/// The frame part last timed (`World::note_span`), kept without allocating so the
/// out-of-memory line can name where the frame was (the 3 MiB refused at 517.8 s after a
/// door, codex-crash-20261218, named nothing).
static LAST_PART: std::sync::atomic::AtomicPtr<u8> = std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());
static LAST_PART_LEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn set_last_part(name: &'static str) {
    LAST_PART_LEN.store(0, Ordering::Relaxed);
    LAST_PART.store(name.as_ptr() as *mut u8, Ordering::Relaxed);
    LAST_PART_LEN.store(name.len(), Ordering::Release);
}

pub fn last_part() -> &'static str {
    let n = LAST_PART_LEN.load(Ordering::Acquire);
    let p = LAST_PART.load(Ordering::Relaxed);
    if p.is_null() || n == 0 {
        return "(none yet)";
    }
    // SAFETY: only ever set from a `&'static str`, by the main thread, and read only there
    // (`out_of_memory` checks `ON_MAIN`), so pointer and length are always one pair.
    std::str::from_utf8(unsafe { std::slice::from_raw_parts(p, n) }).unwrap_or("?")
}

/// A panic (the run is about to end): its line written straight into the log file, the
/// queued lines first, so the reason is kept (a worker's panic left nothing in the log,
/// crash dump 2026-11-29 19:08).
pub fn panicked(text: &str) {
    if !ON {
        return;
    }
    let line = format!("{:9.3} [error] PANIC: {text}\n", crate::now_us() as f64 / 1e6);
    if let Some(mut g) = last_words() {
        if let Some(f) = g.as_mut() {
            let _ = f.write_all(line.as_bytes());
            let _ = f.flush();
        }
    }
}

/// A line written straight into the log file after `shutdown` (the writer is gone): what
/// happened to a restart that came back.
#[cfg_attr(not(target_os = "vita"), allow(dead_code))]
pub fn after_shutdown(text: &str) {
    if !ON {
        return;
    }
    let line = format!("{:9.3} [error] {text}
", crate::now_us() as f64 / 1e6);
    if let Some(mut g) = last_words() {
        if let Some(f) = g.as_mut() {
            let _ = f.write_all(line.as_bytes());
            let _ = f.flush();
        }
    }
}

/// What is written so far, onto the card itself: before a notice that waits, where many switch off.
pub fn onto_card() {
    if let Some(f) = FILE.lock().unwrap().as_mut() {
        let _ = f.sync_all();
    }
}

/// Writes out everything queued and stops the writer. Call before exiting the process.
pub fn shutdown() {
    drop(TX.lock().unwrap().take());
    if let Some(h) = WRITER.lock().unwrap().take() {
        let _ = h.join();
    }
}

/// The console's copy only where it is asked for: with USB debug services loaded the kernel's
/// own partition (ScePhyMemPartKD) has 1-2 MiB free, and bursts of lines sent there came
/// just before "Cannot allocate physical memory from [ScePhyMemPartKD]" and the whole
/// console restarting (2026-12-22, twice).
#[cfg(target_os = "vita")]
fn platform_print(line: &str) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::path::Path::new("ux0:data/fnv/tty.on").exists()) {
        return;
    }
    if let Ok(c) = CString::new(line) {
        unsafe { crate::sys::sceClibPrintf(c"%s".as_ptr(), c.as_ptr()) };
    }
}

#[cfg(not(target_os = "vita"))]
fn platform_print(line: &str) {
    let _ = CString::new(line); // keeps the import used on the host
    eprint!("{line}");
}

#[macro_export]
macro_rules! info { ($($a:tt)*) => { $crate::log::write($crate::log::Tag::Info, format_args!($($a)*)) } }
#[macro_export]
macro_rules! warn { ($($a:tt)*) => { $crate::log::write($crate::log::Tag::Warn, format_args!($($a)*)) } }
#[macro_export]
macro_rules! error { ($($a:tt)*) => { $crate::log::write($crate::log::Tag::Error, format_args!($($a)*)) } }
#[macro_export]
macro_rules! perf { ($tag:ident, $($a:tt)*) => { $crate::log::write($crate::log::Tag::$tag, format_args!($($a)*)) } }

/// The C library's `abort`, said in the log first: its allocator calls it on a damaged heap, and
/// Rust on what it cannot recover from, and neither leaves a word. The stack's words that point
/// into the program are written (`arm-vita-eabi-addr2line -Cfpie fnv.unstripped.elf <address>`, after
/// taking off how far the program was moved: the address of this function is given too).
/// Allocates nothing: the heap may be what broke.
/// Where the program's code lies (its first segment, `readelf -l`: 29 MiB from 0x81000000 on
/// 2026-12-23), for picking return addresses out of a stack.
const TEXT: std::ops::Range<usize> = 0x8100_0000..0x82e0_0000;

/// Where this thread's stack begins (its highest address), asked of the system once a thread;
/// 0 when it does not say. Without a `thread_local`, whose first use may allocate: the allocator
/// asks.
#[cfg(feature = "devscript")]
fn stack_top() -> usize {
    use std::sync::atomic::AtomicUsize;
    static SEEN: [(AtomicUsize, AtomicUsize); 64] = [const { (AtomicUsize::new(0), AtomicUsize::new(0)) }; 64];
    let here = 0usize;
    // SAFETY: asks for this thread's own number and data.
    let id = unsafe { crate::sys::sceKernelGetThreadId() } as usize;
    let s = &SEEN[(id >> 1) % 64];
    let top = s.1.load(Ordering::Acquire);
    // (Two threads may share a slot: a top not just above here is another's.)
    let at = &here as *const usize as usize;
    if s.0.load(Ordering::Acquire) == id && top > at && top - at < 4 << 20 {
        return top;
    }
    // SceKernelThreadInfo: its size first, `stack` at 0x34, `stackSize` at 0x38.
    let mut info = [0u32; 0x7C / 4];
    info[0] = 0x7C;
    // SAFETY: as large as the system writes.
    if unsafe { crate::sys::sceKernelGetThreadInfo(id as _, info.as_mut_ptr().cast()) } < 0 {
        return 0;
    }
    let top = info[13] as usize + info[14] as usize;
    s.0.store(0, Ordering::Release);
    s.1.store(top, Ordering::Release);
    s.0.store(id, Ordering::Release);
    top
}

/// The code addresses found up this thread's stack (return addresses, and what older calls left
/// there), nearest first.
#[cfg(feature = "devscript")]
pub fn callers(out: &mut [u32]) {
    // From above the list itself, or it finds what it wrote. (Through a number: the compiler knows
    // that nothing lies beyond a local, and would leave the reads out.)
    let sp = std::hint::black_box(out.as_ptr_range().end as usize) as *const usize;
    let words = stack_top().saturating_sub(sp as usize) / size_of::<usize>();
    let mut n = 0;
    for i in 0..words.min(400) {
        // SAFETY: up the stack from here, and not past its top.
        let w = unsafe { sp.add(i).read_volatile() };
        if w & 1 == 1 && TEXT.contains(&w) {
            out[n] = w as u32;
            n += 1;
            if n == out.len() {
                break;
            }
        }
    }
}

#[cfg(target_os = "vita")]
#[no_mangle]
pub extern "C" fn abort() -> ! {
    static TOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !TOLD.swap(true, Ordering::Relaxed) {
        let here = 0usize;
        let sp = &here as *const usize;
        if let Some(mut g) = last_words() {
            if let Some(f) = g.as_mut() {
                let _ = write!(f, "{:9.3} [error] ABORT: stack {:p}, abort at {:x}; calls:", crate::now_us() as f64 / 1e6, sp, abort as *const () as usize);
                let mut found = 0;
                for i in 0..2048 {
                    // SAFETY: up the stack from here, never past its page's end unless the next
                    // page reads as the stack's too (the smallest stack is 64 KiB).
                    let w = unsafe { sp.add(i).read_volatile() };
                    if w & 1 == 1 && TEXT.contains(&w) {
                        let _ = write!(f, " {w:x}");
                        found += 1;
                        if found == 60 {
                            break;
                        }
                    }
                }
                let _ = writeln!(f);
                let _ = f.flush();
            }
        }
    }
    // A test in the emulator ends as a program should: it loses what was written last when the
    // program dies. On the Vita the crash dump is worth more.
    #[cfg(feature = "devscript")]
    // SAFETY: the SDK's own way out; it does not come back.
    unsafe {
        crate::sys::sceKernelExitProcess(1);
    }
    // SAFETY: stops the program here, as the C library's own does.
    unsafe { core::arch::asm!("udf #255", options(noreturn)) }
}
