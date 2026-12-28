//! vitaGL bring-up with explicit memory pools and a locked 30 FPS.
//!
//! The pools are sized by thresholds (what to leave free), not absolute sizes: vitaGL starts
//! sceGxm first, which takes some CDRAM (its parameter buffer and more), and only then measures
//! what is free. Sizing the CDRAM pool from a measurement taken before that made the pool's
//! allocation fail, and the first texture upload crashed (observed on the user's Vita).

use crate::config::{self, MIB};
use crate::{cpu, mem, sys};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// The size the frame is drawn at (width << 16 | height), set by [`init`].
static SCREEN: AtomicU32 = AtomicU32::new(960 << 16 | 544);

/// The size the frame is drawn at, in pixels.
pub fn screen_size() -> (u16, u16) {
    let s = SCREEN.load(Ordering::Relaxed);
    ((s >> 16) as u16, s as u16)
}

pub struct Gfx {
    pub ram_pool: u32,
    pub vram_pool: u32,
    #[allow(dead_code)] // reported by the renderer once it uses phycont buffers
    pub phycont_pool: u32,
}

/// Where vitaGL looks for the shader compiler.
const SHADER_COMPILER: [&str; 2] = ["ur0:data/libshacccg.suprx", "ur0:data/external/libshacccg.suprx"];

/// The shaders the program brings, compiled (vitagl/nvv_shader_pack.c, tools/shader_pack.py): with
/// them the compiler is started for one that is not among them alone, so a player needs none.
const SHADERS: &str = "app0:shaders.pack";

/// No shader could be had: says on the screen what is missing, when that is the compiler.
pub fn no_shaders() {
    if !SHADER_COMPILER.iter().any(|p| std::path::Path::new(p).exists()) {
        no_compiler();
    }
}

/// Starts the shader compiler; without one nothing can be drawn, and the first shader crashed
/// or the screen stayed empty: says so on the screen and ends the program. The log keeps its
/// size and the moment, for a crash inside it.
fn start_shader_compiler() {
    if cfg!(shader_pack) && std::path::Path::new(SHADERS).exists() {
        crate::info!("Shader compiler: not started, the program brings its shaders");
        return;
    }
    let found: Vec<String> = SHADER_COMPILER.iter().filter_map(|p| Some(format!("{p}, {} bytes", std::fs::metadata(p).ok()?.len()))).collect();
    crate::info!("Shader compiler: starting ({})", if found.is_empty() { "no libshacccg.suprx".to_string() } else { found.join("; ") });
    if unsafe { sys::start_shader_compiler() } != 0 {
        crate::info!("Shader compiler: ready");
        return;
    }
    no_compiler();
}

fn no_compiler() -> ! {
    crate::error!("Shader compiler: libshacccg.suprx is missing or cannot be loaded; install it with ShaRKBR33D");
    notice(include_bytes!("notice_shaders.page"));
    crate::log::shutdown();
    unsafe { sys::sceKernelExitProcess(1) };
    unreachable!()
}

/// Shows a whole picture (`tools/notice_shaders.py`, [`crate::page`]) until CROSS: needs no shader and no graphics
/// memory of its own. It is painted over the picture on the screen; asking vitaGL for another failed when the menu's
/// pictures had taken all there is, and the program ended without a word (2026-12-28).
fn notice(page: &[u8]) {
    crate::log::onto_card();
    const SIZE: u32 = core::mem::size_of::<sys::SceDisplayFrameBuf>() as u32;
    // A step of 256 KiB, as memory blocks for the display have.
    const STEP: usize = 256 * 1024;
    let mut buf = sys::SceDisplayFrameBuf { size: SIZE, base: core::ptr::null_mut(), pitch: 0, pixelformat: 0, width: 0, height: 0 };
    unsafe {
        if sys::sceDisplayGetFrameBuf(&mut buf, 1) >= 0 && !buf.base.is_null() {
            // What still waits for its turn is shown first, so nothing comes over the page.
            sys::glFinish();
            sys::sceKernelDelayThread(200_000);
            buf.size = SIZE;
            sys::sceDisplayGetFrameBuf(&mut buf, 1);
        }
        if buf.base.is_null() || buf.pixelformat != 0 {
            // Nothing was shown yet: vitaGL has its memory to give still.
            let at = sys::vglAlloc((960 * 544 * 4 + STEP) as u32, sys::VGL_MEM_VRAM as _) as usize;
            if at == 0 {
                crate::error!("No memory for a page on the screen");
                return;
            }
            buf = sys::SceDisplayFrameBuf { size: SIZE, base: at.next_multiple_of(STEP) as *mut core::ffi::c_void, pitch: 960, pixelformat: 0, width: 960, height: 544 };
        }
        let (pitch, w, h) = (buf.pitch as usize, buf.width as usize, buf.height as usize);
        crate::page::paint(page, core::slice::from_raw_parts_mut(buf.base as *mut u32, pitch * h), pitch, w, h);
        let mut pad = sys::SceCtrlData::default();
        // A finger still on the button that started the app does not close it.
        let mut released = false;
        loop {
            sys::sceDisplaySetFrameBuf(&buf, 1);
            sys::sceKernelDelayThread(33_000);
            sys::sceCtrlPeekBufferPositive(0, &mut pad, 1);
            let down = pad.buttons & sys::SCE_CTRL_CROSS != 0;
            if down && released {
                return;
            }
            released |= !down;
        }
    }
}

/// The game's name and "Please wait" from the second second on: the screen was black for four more, until the loading
/// picture had its shaders, its words and its textures. Painted over an empty picture, as [`notice`] does; what is drawn
/// next takes its place.
pub fn please_wait() {
    draw_black();
    present();
    unsafe {
        sys::glFinish();
        sys::sceKernelDelayThread(50_000);
        let mut buf = sys::SceDisplayFrameBuf { size: core::mem::size_of::<sys::SceDisplayFrameBuf>() as u32, base: core::ptr::null_mut(), pitch: 0, pixelformat: 0, width: 0, height: 0 };
        if sys::sceDisplayGetFrameBuf(&mut buf, 1) >= 0 && !buf.base.is_null() && buf.pixelformat == 0 {
            let (pitch, w, h) = (buf.pitch as usize, buf.width as usize, buf.height as usize);
            crate::page::paint(include_bytes!("notice_wait.page"), core::slice::from_raw_parts_mut(buf.base as *mut u32, pitch * h), pitch, w, h);
        }
    }
}

/// No game data on the card: says so until CROSS (an endless empty screen before).
pub fn notice_no_data() {
    crate::error!("World: no cooked game data in {}", crate::config::cooked_dir());
    notice(include_bytes!("notice_data.page"));
}

pub fn init() -> Option<Gfx> {
    // vitaGL's garbage collector: the main thread waits for it at each frame's end and when a
    // GPU allocation finds no room (gxm.c `vglSwapBuffers`, gpu_utils.c). On core 2 alone and
    // one behind the loading worker there, it did not run while that worker decoded a sound
    // or a texture: frames of 100-690 ms, the main thread asleep (the user's session,
    // 2026-12-22). Ahead of all but the sound's mix, on any core but the main thread's.
    unsafe {
        #[cfg(feature = "devscript")]
        let old = crate::blackbox::lab("oldgc");
        #[cfg(not(feature = "devscript"))]
        let old = false;
        if old {
            sys::vglSetupGarbageCollector(0x1000_0101, cpu::core_mask(2));
        } else {
            sys::vglSetupGarbageCollector(90, cpu::other_cores());
        }
        sys::vglSetCircularPoolSize(config::GL_CIRCULAR_POOL);
        sys::vglSetParamBufferSize(config::GXM_PARAMETER_BUFFER);
        // One more than vitaGL's three, for [`hold_back`] (its garbage is kept a frame longer for it:
        // `vitagl/four_pictures.patch`).
        #[cfg(feature = "devscript")]
        let four = !crate::blackbox::lab("three-pictures");
        #[cfg(not(feature = "devscript"))]
        let four = true;
        if four {
            sys::vglSetDisplayBufferCount(4);
        }
        // With one, a frame's world could not be begun in its own picture before the graphics chip was done with the
        // last frame's: the two took turns, 11 ms more a frame in Jacobstown (the Vita, 2026-12-28).
        sys::vglSetupRenderTargetScenesNum(1, 3);
        // Other sizes, to compare.
        #[cfg(feature = "devscript")]
        for mib in [8, 12, 16, 20, 32, 40, 48] {
            if crate::blackbox::lab(&format!("pb{mib}")) {
                sys::vglSetParamBufferSize(mib << 20);
                crate::info!("Lab: a parameter buffer of {mib} MiB");
            }
        }
        #[cfg(feature = "devscript")]
        for (word, what) in [("verts-aside", 1), ("indices-aside", 2)] {
            if crate::blackbox::lab(word) {
                nvv_render::ASIDE.fetch_or(what, Ordering::Relaxed);
                crate::info!("Lab: {word}");
            }
        }
    }

    // Leave everything but GL_RAM_POOL of main RAM free, keeping at least KERNEL_USER_RESERVE
    // for thread stacks even without DMR.skprx; give vitaGL all CDRAM and phycont that sceGxm
    // leaves; no common-dialog pool.
    let free = mem::query_free();
    let ram_threshold = free.user.saturating_sub(if crate::gameos::on() { config::GAMEOS_GL_RAM_POOL } else { config::GL_RAM_POOL }).max(config::KERNEL_USER_RESERVE);
    let (samples, multisample) = match std::fs::read_to_string(config::ANTIALIAS_FILE).ok().and_then(|t| t.trim().parse().ok()) {
        Some(2) => (2, sys::SCE_GXM_MULTISAMPLE_2X),
        Some(4) => (4, sys::SCE_GXM_MULTISAMPLE_4X),
        _ => (0, sys::SCE_GXM_MULTISAMPLE_NONE),
    };
    SAMPLES.store(samples, Ordering::Relaxed);
    #[cfg(target_os = "vita")]
    unsafe {
        sys::vglSetDisplayCallback(picture_ready)
    };
    // The sizes the Vita's display scales up itself (the user's port, nvv_render.c
    // `nvv_render_set_resolution`); vitaGL pads the rows to 64 pixels as that port did.
    let (width, height) = match std::fs::read_to_string(config::RESOLUTION_FILE).ok().and_then(|t| t.trim().parse().ok()) {
        Some(720) => (720, 408),
        Some(640) => (640, 368),
        _ => (960, 544),
    };
    // The return value is NOT success: vitaGL returns true only when the requested resolution
    // was above the display's maximum and it fell back to that maximum (vgl.c, res_fallback).
    let fell_back = unsafe {
        sys::vglInitWithCustomThreshold(
            0,
            width,
            height,
            ram_threshold as i32,
            config::CDRAM_MARGIN as i32,
            config::PHYCONT_MARGIN as i32,
            i32::MAX, // larger than the common-dialog budget: no pool there
            multisample,
        )
    };
    if fell_back != 0 {
        crate::warn!("vitaGL: {width}x{height} is above this display's maximum; using the maximum instead");
    }
    SCREEN.store((width as u32) << 16 | height as u32, Ordering::Relaxed);
    let timer = std::fs::read_to_string(config::PACING_FILE).is_ok_and(|t| t.trim() == "timer");
    TIMER_PACING.store(timer, Ordering::Relaxed);
    unsafe { sys::eglSwapInterval(core::ptr::null_mut(), swap_interval()) };

    let (vram_pool, ram_pool, phycont_pool) = unsafe {
        (
            sys::vglMemTotal(sys::VGL_MEM_VRAM) as u32,
            sys::vglMemTotal(sys::VGL_MEM_RAM) as u32,
            sys::vglMemTotal(sys::VGL_MEM_SLOW) as u32,
        )
    };
    let line = format!(
        "vitaGL up: {width}x{height}, {samples}x antialiasing, swap interval {} ({} FPS lock), pools: VRAM {:.1} MiB, RAM {:.1} MiB (circular {:.1} MiB), phycont {:.1} MiB",
        swap_interval(),
        config::TARGET_FPS,
        vram_pool as f32 / MIB as f32,
        ram_pool as f32 / MIB as f32,
        config::GL_CIRCULAR_POOL as f32 / MIB as f32,
        phycont_pool as f32 / MIB as f32
    );
    if vram_pool == 0 {
        crate::perf!(VmemBound, "{line}: no VRAM pool, textures and buffers fall back to main RAM");
    } else {
        crate::info!("{line}");
    }
    start_shader_compiler();
    Some(Gfx { ram_pool, vram_pool, phycont_pool })
}

pub fn draw_black() {
    unsafe {
        sys::glClearColor(0.0, 0.0, 0.0, 1.0);
        sys::glClear(sys::GL_COLOR_BUFFER_BIT | sys::GL_DEPTH_BUFFER_BIT);
    }
}

/// Placeholder frame: a slow amber pulse.
pub fn draw_placeholder(frame: u32) {
    let t = frame as f32 / config::TARGET_FPS as f32;
    unsafe {
        sys::glClearColor(0.35 + 0.15 * t.sin(), 0.22 + 0.08 * t.sin(), 0.05, 1.0);
        sys::glClear(sys::GL_COLOR_BUFFER_BIT | sys::GL_DEPTH_BUFFER_BIT);
    }
}

/// The samples a pixel has ([`config::ANTIALIAS_FILE`]).
static SAMPLES: AtomicU32 = AtomicU32::new(0);

/// More than one sample a pixel: its edges are smooth without the pass of the setting.
pub fn many_samples() -> bool {
    SAMPLES.load(Ordering::Relaxed) > 1
}

/// True when the CPU timer paces frames ([`config::PACING_FILE`] says "timer").
static TIMER_PACING: AtomicBool = AtomicBool::new(false);

pub fn timer_pacing() -> bool {
    TIMER_PACING.load(Ordering::Relaxed)
}

/// Vblanks per flip: 1 under the timer pacer, else 2 (a steady 30 fps from the display).
pub fn swap_interval() -> i32 {
    if timer_pacing() { config::SWAP_INTERVAL } else { 2 }
}

/// Lab: so many refreshes a picture from now on; 0 waits for none, and a frame takes as long as the slower of
/// the processor and the graphics chip.
#[cfg(feature = "devscript")]
pub fn lab_swap(n: i32) {
    unsafe { sys::eglSwapInterval(core::ptr::null_mut(), n) };
}

/// The refresh at which the picture shown has been up for its time.
static TURN: AtomicU32 = AtomicU32::new(0);
/// How many pictures were ready so many refreshes after it: test builds alone.
#[cfg(feature = "devscript")]
pub static BEHINDS: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
/// Pictures the display took up so far, those sent to it, and those late since last asked ([`keep_ahead`]).
static TAKEN: AtomicU32 = AtomicU32::new(0);
static SENT: AtomicU32 = AtomicU32::new(0);
static LATE: AtomicU32 = AtomicU32::new(0);
/// Another picture may wait its turn ([`hold_back`]).
static AHEAD: AtomicBool = AtomicBool::new(false);
/// How many pictures waited as a frame was sent, before [`hold_back`]: test builds alone.
#[cfg(feature = "devscript")]
pub static WAITING: [AtomicU32; 5] = [const { AtomicU32::new(0) }; 5];

/// What the display showed, second by second, for a test build's log: the refreshes a picture was up beyond its two, added
/// up, and the most of one picture. Written by the display queue's thread, read by [`shown_seconds`].
#[cfg(feature = "devscript")]
static SECONDS: [AtomicU32; 16] = [const { AtomicU32::new(0) }; 16];
#[cfg(feature = "devscript")]
static SECONDS_DONE: AtomicU32 = AtomicU32::new(0);

#[cfg(all(feature = "devscript", target_os = "vita"))]
fn note_second(now: u32, behind: u32) {
    // (Of the display queue's thread alone.)
    static OF: AtomicU32 = AtomicU32::new(0);
    static SUM: AtomicU32 = AtomicU32::new(0);
    static MOST: AtomicU32 = AtomicU32::new(0);
    if OF.swap(now / 60, Ordering::Relaxed) != now / 60 {
        let n = SECONDS_DONE.load(Ordering::Relaxed);
        SECONDS[n as usize % 16].store(SUM.swap(0, Ordering::Relaxed) << 8 | MOST.swap(0, Ordering::Relaxed), Ordering::Relaxed);
        SECONDS_DONE.store(n.wrapping_add(1), Ordering::Release);
    }
    SUM.fetch_add(behind, Ordering::Relaxed);
    MOST.fetch_max(behind, Ordering::Relaxed);
}

/// The seconds over since the last time this was asked: ` late/most` in refreshes, each.
#[cfg(feature = "devscript")]
pub fn shown_seconds() -> String {
    static READ: AtomicU32 = AtomicU32::new(0);
    let done = SECONDS_DONE.load(Ordering::Acquire);
    let from = READ.swap(done, Ordering::Relaxed).max(done.saturating_sub(16));
    (from..done).map(|n| SECONDS[n as usize % 16].load(Ordering::Relaxed)).map(|s| format!(" {}/{}", s >> 8, s & 0xFF)).collect()
}

/// The display queue's thread: a picture is ready, and the one before it has been up for its time (vitaGL's
/// `display_queue_callback` waits for that at its end, `sceDisplayWaitVblankStartMulti`).
#[cfg(target_os = "vita")]
extern "C" fn picture_ready(_: *mut core::ffi::c_void) {
    if TAKEN.fetch_add(1, Ordering::Release) == 0 {
        crate::cpu::free_display_thread();
    }
    let now = unsafe { sys::sceDisplayGetVcount() } as u32;
    // (Of this thread alone.)
    static LAST: AtomicU32 = AtomicU32::new(0);
    let (behind, next) = crate::steady::turn(now, LAST.swap(now, Ordering::Relaxed), TURN.load(Ordering::Relaxed));
    TURN.store(next, Ordering::Relaxed);
    #[cfg(feature = "devscript")]
    {
        BEHINDS[behind.min(3) as usize].fetch_add(1, Ordering::Relaxed);
        note_second(now, behind);
    }
    if behind > 0 {
        LATE.fetch_add(1, Ordering::Relaxed);
    }
}

/// The pictures that may wait their turn as the next frame begins: as many as with vitaGL's three, and one more where the
/// frames are nearly full.
const WAIT_MOST: u32 = 1;

/// Told each frame how long the processor had it: where two in a second are nearly full, or a picture came late, another
/// picture may wait its turn for the next twenty seconds. A frame of 45 ms among those of 31 is then still in time (the Strip
/// showed 8 to 28 late ones a minute, the Vita, 2026-12-28); everywhere else what the buttons do shows as soon as before.
pub fn keep_ahead(cpu_us: u64) {
    use std::sync::atomic::AtomicU64;
    static FULL: AtomicU64 = AtomicU64::new(0);
    static UNTIL: AtomicU64 = AtomicU64::new(0);
    let now = crate::now_us();
    let late = LATE.swap(0, Ordering::Relaxed) > 0;
    if late || cpu_us > 27_000 {
        if late || now - FULL.swap(now, Ordering::Relaxed) < 1_000_000 {
            UNTIL.store(now + 20_000_000, Ordering::Relaxed);
        }
    }
    AHEAD.store(now < UNTIL.load(Ordering::Relaxed), Ordering::Relaxed);
}

/// Waits until no more pictures wait than may.
#[cfg(target_os = "vita")]
fn hold_back() {
    let sent = SENT.load(Ordering::Relaxed);
    let waiting = || sent.wrapping_sub(TAKEN.load(Ordering::Acquire));
    #[cfg(feature = "devscript")]
    WAITING[waiting().min(4) as usize].fetch_add(1, Ordering::Relaxed);
    let most = WAIT_MOST + u32::from(AHEAD.load(Ordering::Relaxed));
    // (A tenth of a second at most: a display that stands still, as when the console sleeps, holds nobody.)
    for _ in 0..200 {
        if waiting() as i32 <= most as i32 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_micros(500));
    }
}

pub fn present() {
    // With a system dialog up (the Vita's keyboard) vitaGL runs the dialogs' update too.
    unsafe { sys::vglSwapBuffers(crate::ime::dialog_up() as u8) };
    SENT.fetch_add(1, Ordering::Relaxed);
    #[cfg(target_os = "vita")]
    if !timer_pacing() {
        hold_back();
    }
    #[cfg(all(feature = "devscript", target_os = "vita"))]
    note_black();
}

/// Test builds: a line in the log when the picture the display shows is black for more than
/// three frames, and when it is over (a film of the console cannot tell the game's black from
/// the camera's).
#[cfg(all(feature = "devscript", target_os = "vita"))]
fn note_black() {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    static FRAMES: AtomicU32 = AtomicU32::new(0);
    // SAFETY: a plain struct the system fills in.
    let mut fb: sys::SceDisplayFrameBuf = unsafe { core::mem::zeroed() };
    fb.size = core::mem::size_of::<sys::SceDisplayFrameBuf>() as u32;
    if unsafe { sys::sceDisplayGetFrameBuf(&mut fb, 1) } < 0 || fb.base.is_null() {
        return;
    }
    let (w, h, pitch) = (fb.width as usize, fb.height as usize, fb.pitch as usize);
    let dark = (0..40).all(|k| {
        let (x, y) = ((k * 7 % 40) * w / 40 + 5, k * h / 40 + 3);
        // SAFETY: a pixel of the picture shown, 4 bytes each.
        let c = unsafe { core::ptr::read_volatile((fb.base as *const u32).add(y * pitch + x)) };
        (0..3).all(|i| c >> (8 * i) & 0xFF < 12)
    });
    let n = if dark { FRAMES.fetch_add(1, Relaxed) + 1 } else { FRAMES.swap(0, Relaxed) };
    if dark && n == 4 {
        crate::info!("Picture: black");
    } else if !dark && n >= 4 {
        crate::info!("Picture: no longer black after {n} frames");
    }
}
