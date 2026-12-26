//! Sound output: a thread of its own feeds the mixer's 48 kHz stereo to the Vita's main audio
//! port (`sceAudioOutOutput` blocks until the port takes the next buffer, so the thread paces
//! itself). Pinned to core 2 at a high priority so a busy worker does not starve it.

use crate::sys;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::thread::JoinHandle;

/// Mixing cost since the last report: buffers mixed, total and longest microseconds, and
/// buffers that took longer than they play (they would be heard as a gap).
static MIXED: AtomicU32 = AtomicU32::new(0);
static MIX_US: AtomicU32 = AtomicU32::new(0);
static MIX_MAX_US: AtomicU32 = AtomicU32::new(0);
static MIX_LATE: AtomicU32 = AtomicU32::new(0);
static STARVED: AtomicU32 = AtomicU32::new(0);
static LOCK_MAX_US: AtomicU32 = AtomicU32::new(0);
static SOUNDS: AtomicU32 = AtomicU32::new(0);
/// The decoding thread's packets and microseconds since the last report.
static DECODED: AtomicU32 = AtomicU32::new(0);
static DECODE_US: AtomicU32 = AtomicU32::new(0);

/// The mixing cost since the last call, for the log (`None` before the first buffer).
pub fn take_report() -> Option<String> {
    let n = MIXED.swap(0, Ordering::Relaxed);
    let sum = MIX_US.swap(0, Ordering::Relaxed);
    let max = MIX_MAX_US.swap(0, Ordering::Relaxed);
    let late = MIX_LATE.swap(0, Ordering::Relaxed);
    let starved = STARVED.swap(0, Ordering::Relaxed);
    let lock_us = LOCK_MAX_US.swap(0, Ordering::Relaxed);
    let packets = DECODED.swap(0, Ordering::Relaxed);
    let decode_us = DECODE_US.swap(0, Ordering::Relaxed);
    (n > 0).then(|| {
        format!(
            "audio mix avg {:.2} max {:.2} ms of {:.1} ms a buffer, {late} late, {} sounds; decoded ahead {packets} packets in {:.1} ms; {starved} starved buffers, max mixer lock wait {lock_us} us",
            sum as f32 / n as f32 / 1000.0,
            max as f32 / 1000.0,
            GRAIN as f32 * 1000.0 / nvv_audio::RATE as f32,
            SOUNDS.load(Ordering::Relaxed),
            decode_us as f32 / 1000.0
        )
    })
}

/// What is played, both sides as one, kept for a script (`hear`): the samples, and how many.
static HEARD: Mutex<Option<(Vec<i16>, usize)>> = Mutex::new(None);
static HEARING: AtomicBool = AtomicBool::new(false);

/// Keeps the next `seconds` of what is played.
pub fn hear(seconds: f32) {
    let n = (seconds.clamp(0.1, 20.0) * nvv_audio::RATE as f32) as usize;
    *HEARD.lock().unwrap_or_else(|p| p.into_inner()) = Some((Vec::with_capacity(n + GRAIN), n));
    HEARING.store(true, Ordering::Release);
}

/// What was kept, once it is whole.
pub fn heard() -> Option<Vec<i16>> {
    if HEARING.load(Ordering::Acquire) {
        return None;
    }
    HEARD.lock().unwrap_or_else(|p| p.into_inner()).take().map(|h| h.0)
}

fn keep(buf: &[i16]) {
    if let Some((had, want)) = HEARD.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
        had.extend(buf.chunks_exact(2).map(|s| ((i32::from(s[0]) + i32::from(s[1])) / 2) as i16));
        if had.len() < *want {
            return;
        }
    }
    HEARING.store(false, Ordering::Release);
}

/// Frames a buffer: 512 at 48 kHz is 10.7 ms [documented: VitaSDK, the port's length is a
/// multiple of 64].
const GRAIN: usize = 512;
/// Buffers mixed into in turn (one plays while the next is mixed).
const BUFFERS: usize = 3;
const PORT_TYPE_MAIN: i32 = 0;
const MODE_STEREO: i32 = 1;
/// Higher than the workers' default [documented: VitaSDK, user priorities 64 (high)..191].
const PRIORITY: i32 = 64;
/// The streams' decoding thread: below the mix and the frame's helpers (96), above the
/// workers. It decodes 170-384 ms ahead, so it can wait for a frame's piece; ahead of the
/// helpers its bursts (5 ms a packet, two for each of three music layers) stopped a piece of
/// the frame for 20-50 ms every few seconds (Vita, 2026-12-22, run22 and run23).
const DECODE_PRIORITY: i32 = 112;
/// Off: the sound's threads end ([`stop`]).
static PLAYING: AtomicBool = AtomicBool::new(false);
static THREADS: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

/// Ends the sound's threads and gives the port back (there is only one), for a new start.
pub fn stop() {
    PLAYING.store(false, Ordering::Relaxed);
    for t in std::mem::take(&mut *THREADS.lock().unwrap_or_else(|p| p.into_inner())) {
        let _ = t.join();
    }
}

pub fn start(mixer: nvv_audio::Shared) {
    PLAYING.store(true, Ordering::Relaxed);
    // Music, voices and radio decoded on a thread of their own, the mix only reading them:
    // three MP3 music layers decoded in the mix took 4.7 ms of each 10.7 ms buffer, peaks at
    // the limit (device log 2026-12-16). Use the first worker lane, away from the mixer and renderer.
    let ahead = mixer.lock().unwrap_or_else(|p| p.into_inner()).decode_ahead();
    let decoder = std::thread::Builder::new().name("nv_audio_decode".into()).stack_size(256 * 1024).spawn(move || {
        if !crate::cpu::allow_cores() {
            crate::cpu::pin_current_thread(1);
        }
        unsafe {
            sys::sceKernelChangeThreadPriority(0, DECODE_PRIORITY);
        }
        while PLAYING.load(Ordering::Relaxed) {
            let t = crate::now_us();
            let n = ahead.work_for_playback();
            if n > 0 {
                DECODED.fetch_add(n as u32, Ordering::Relaxed);
                DECODE_US.fetch_add((crate::now_us() - t) as u32, Ordering::Relaxed);
            } else {
                unsafe { sys::sceKernelDelayThread(4000) };
            }
        }
    });
    let mut threads = THREADS.lock().unwrap_or_else(|p| p.into_inner());
    match decoder {
        Ok(t) => threads.push(t),
        Err(e) => {
            crate::warn!("Audio: decoding thread not started ({e}): streams decode in the mix");
            mixer.lock().unwrap_or_else(|p| p.into_inner()).decode_inline();
        }
    }
    let spawned = std::thread::Builder::new().name("nv_audio".into()).stack_size(256 * 1024).spawn(move || {
        crate::cpu::pin_current_thread(2);
        unsafe {
            sys::sceKernelChangeThreadPriority(0, PRIORITY);
        }
        let port = unsafe { sys::sceAudioOutOpenPort(PORT_TYPE_MAIN, GRAIN as i32, nvv_audio::RATE as i32, MODE_STEREO) };
        if port < 0 {
            crate::warn!("Audio: sceAudioOutOpenPort failed ({port:#x}); no sound");
            return;
        }
        crate::info!("Audio: port {port} open, {GRAIN} frames at {} Hz, {BUFFERS} buffers", nvv_audio::RATE);
        // The port reads a buffer while it plays, after the call that gave it has returned:
        // the next mix goes into another one (one buffer, mixed over while it played, was
        // heard as crackling in every sound, 2026-11-29) [as SDL's Vita driver: its mix
        // buffers taken in turn].
        let mut bufs = vec![vec![0i16; GRAIN * 2]; BUFFERS];
        let mut next = 0;
        let mut desk = nvv_audio::Desk::default();
        let budget_us = (GRAIN as u64 * 1_000_000 / nvv_audio::RATE as u64) as u32;
        while PLAYING.load(Ordering::Relaxed) {
            let t = crate::now_us();
            let buf = &mut bufs[next];
            next = (next + 1) % BUFFERS;
            {
                let mut m = mixer.lock().unwrap_or_else(|p| p.into_inner());
                LOCK_MAX_US.fetch_max((crate::now_us() - t) as u32, Ordering::Relaxed);
                desk.begin(&mut m, GRAIN);
                if m.starved() {
                    STARVED.fetch_add(1, Ordering::Relaxed);
                }
            }
            // The lock is free here: a frame that begins or moves a sound does not wait.
            desk.mix(buf);
            if HEARING.load(Ordering::Relaxed) {
                keep(buf);
            }
            {
                let mut m = mixer.lock().unwrap_or_else(|p| p.into_inner());
                desk.end(&mut m);
                SOUNDS.store(m.count() as u32, Ordering::Relaxed);
            }
            desk.tidy();
            let us = (crate::now_us() - t) as u32;
            MIXED.fetch_add(1, Ordering::Relaxed);
            MIX_US.fetch_add(us, Ordering::Relaxed);
            MIX_MAX_US.fetch_max(us, Ordering::Relaxed);
            if us > budget_us {
                MIX_LATE.fetch_add(1, Ordering::Relaxed);
            }
            unsafe {
                sys::sceAudioOutOutput(port, buf.as_ptr() as *const core::ffi::c_void);
            }
        }
        // The last buffer is read until it has played.
        unsafe {
            sys::sceAudioOutOutput(port, core::ptr::null());
            sys::sceAudioOutReleasePort(port);
        }
    });
    match spawned {
        Ok(t) => threads.push(t),
        Err(e) => crate::warn!("Audio: thread not started: {e}"),
    }
}
