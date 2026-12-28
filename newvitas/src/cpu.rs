//! Clocks and core placement. The app requests the standard performance profile.

use crate::config;
use crate::sys;

pub fn core_mask(core: usize) -> i32 {
    match core {
        0 => sys::SCE_KERNEL_CPU_MASK_USER_0,
        1 => sys::SCE_KERNEL_CPU_MASK_USER_1,
        2 => sys::SCE_KERNEL_CPU_MASK_USER_2,
        _ => sys::SCE_KERNEL_CPU_MASK_USER_3,
    }
}

// Keep the frame thread on core 1 and use core 0 for short helper work,
// decoding and loading. Fall back to the original placement if refused.
static FRAME_CORE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Called before the worker pools start. In the Goodsprings test on the
/// Vita (2026-12-17, cx191 vs cx192), moving the frame off core 0 reduced
/// late frames with >30 ms of main-thread work from 21 to 2 in 2220 frames.
pub fn pin_main() {
    if pin_physical(1) {
        FRAME_CORE.store(1, std::sync::atomic::Ordering::Release);
    } else {
        pin_physical(0);
        FRAME_CORE.store(0, std::sync::atomic::Ordering::Release);
    }
}

/// Logical lane zero owns the renderer. The first helper trades places with
/// it when we move the frame. All samples and reported IDs are physical.
pub fn physical(lane: usize) -> usize {
    if lane < 2 { lane ^ FRAME_CORE.load(std::sync::atomic::Ordering::Acquire) } else { lane }
}

/// Pins the calling thread to its lane. False when the kernel refuses (core 3 without CapUnlocker).
pub fn pin_current_thread(lane: usize) -> bool {
    pin_physical(physical(lane))
}

fn pin_physical(core: usize) -> bool {
    #[cfg(feature = "devscript")]
    crate::stallwatch::join();
    unsafe { sys::sceKernelChangeThreadCpuAffinityMask(sys::sceKernelGetThreadId(), core_mask(core)) >= 0 }
}

/// Lets the calling thread run on every core but the main thread's (3 only if ours). False
/// when the kernel refuses.
pub fn allow_cores() -> bool {
    #[cfg(feature = "devscript")]
    crate::stallwatch::join();
    unsafe { sys::sceKernelChangeThreadCpuAffinityMask(sys::sceKernelGetThreadId(), other_cores()) >= 0 }
}

/// Every core but the main thread's (3 only if ours).
pub fn other_cores() -> i32 {
    let core3 = CORE3.load(std::sync::atomic::Ordering::Relaxed);
    core_mask(physical(1)) | core_mask(2) | if core3 { core_mask(3) } else { 0 }
}

/// Whether thread `id` is ready to run but not running, and the core it stands on
/// (SceKernelThreadInfo's status and currentCpuId; VitaSDK psp2common/kernel/threadmgr.h).
pub fn ready_on(id: i32) -> Option<(bool, usize)> {
    let mut info = [0u64; 16];
    let words = info.as_mut_ptr().cast::<u32>();
    let (status, core) = unsafe {
        *words = 0x80;
        if sys::sceKernelGetThreadInfo(id, words.cast()) < 0 {
            return None;
        }
        (*words.add(11), *words.add(20))
    };
    Some((status == 2, (core & 3) as usize))
}

/// Sends thread `id` from `core` to the workers' other cores. It frees itself for all of them
/// again later ([`allow_cores`]): given back from here at once, the change was refused at times.
pub fn move_off(id: i32, core: usize) -> bool {
    let all = other_cores();
    let rest = all & !core_mask(core);
    if rest == 0 || rest == all {
        return false;
    }
    unsafe { sys::sceKernelChangeThreadCpuAffinityMask(id, rest) >= 0 }
}

/// Whether core 3 is ours (CapUnlocker), from [`probe_core3`].
static CORE3: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the fourth core is ours (CapUnlocker).
pub fn has_core3() -> bool {
    CORE3.load(std::sync::atomic::Ordering::Relaxed)
}

/// New Vita threads inherit their parent's affinity. As in the user's
/// vita/nvv-game/src/cpu_workers.rs (`nvv_thread_place`), keep background
/// work like save encoding and navigation builds off the renderer's core.
/// The actual mask depends on the placement and the core 3 probe.
pub fn background() {
    #[cfg(feature = "devscript")]
    crate::stallwatch::join();
    let mut mask = core_mask(physical(1)) | sys::SCE_KERNEL_CPU_MASK_USER_2;
    if CORE3.load(std::sync::atomic::Ordering::Relaxed) {
        mask |= sys::SCE_KERNEL_CPU_MASK_USER_3;
    }
    unsafe {
        sys::sceKernelChangeThreadCpuAffinityMask(sys::sceKernelGetThreadId(), mask);
        // Below the main thread (160) and the frame's helpers and sound, as the port's loading
        // helpers were (cpu_workers.rs `tune_loader_helper`, STREAM_PRIORITY 0xB0).
        sys::sceKernelChangeThreadPriority(0, BACKGROUND_PRIORITY);
    }
}

/// For a thread whose work the player waits for behind a loading picture: on any of the workers'
/// cores, as urgent as the places' own threads (jobs.rs `FIRST_PRIORITY`).
pub fn ahead_of_loaders() {
    allow_cores();
    unsafe {
        sys::sceKernelChangeThreadPriority(0, crate::jobs::FIRST_PRIORITY);
    }
}

/// Lets the display queue's thread, which gives the screen its next picture, run on every core but the main thread's. The
/// system starts it as urgent as can be (64) but on core 0 alone, and something held it there: some 177 frames a minute
/// began 3 to 15 ms late, and ten pictures a minute of the endings' slides came a whole refresh late with two more ready.
/// On the other cores two and none (tour-disp-s44.log, the Vita, 2026-12-28).
#[cfg(target_os = "vita")]
pub fn free_display_thread() {
    #[cfg(feature = "devscript")]
    if let Some(s) = RunSample::read(unsafe { sys::sceKernelGetThreadId() }) {
        // (This thread's stack is small: the main one writes it to the log.)
        DISPLAY_WAS.store((s.header[16] & 0xFFFF) << 16 | (s.header[18] >> 16) & 0xFF, std::sync::atomic::Ordering::Relaxed);
        if crate::blackbox::lab("display-as-it-was") {
            return;
        }
    }
    allow_cores();
}

/// The display queue's thread as the system started it: its priority << 16, its cores.
#[cfg(all(feature = "devscript", target_os = "vita"))]
pub static DISPLAY_WAS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The background threads' priority (lower is more urgent): the port's STREAM_PRIORITY.
const BACKGROUND_PRIORITY: i32 = 0xB0;

pub fn current_core() -> usize {
    (unsafe { sys::sceKernelGetCpuId() } & 3) as usize
}

/// The highest clocks an app may set itself, unless [`config::STOCK_CLOCKS_FILE`] exists.
/// From the user's port, vita/nvv-game/native/nvv_render.c `nvv_platform_profile`.
pub fn set_clocks() {
    if crate::gameos::on() {
        // Higher already than an app may ask for: asking would lower them.
        crate::info!("Clocks: GameOS's kept");
        keep_awake();
        return;
    }
    if std::fs::metadata(config::STOCK_CLOCKS_FILE).is_ok() {
        crate::info!("Clocks: {} present, the system's clocks kept", config::STOCK_CLOCKS_FILE);
        return;
    }
    let r = unsafe {
        [
            sys::scePowerSetArmClockFrequency(444),
            sys::scePowerSetBusClockFrequency(222),
            sys::scePowerSetGpuClockFrequency(222),
            sys::scePowerSetGpuXbarClockFrequency(166),
        ]
    };
    crate::info!("Clocks set to 444/222/222/166 MHz (results {:#x} {:#x} {:#x} {:#x})", r[0], r[1], r[2], r[3]);
    keep_awake();
}

/// Long loads and cutscenes have no button input: keeps the Vita from dimming and
/// suspending (the user's port, nvv_render.c `platform_keep_awake`, every 32 frames).
pub fn keep_awake() {
    // SCE_KERNEL_POWER_TICK_DISABLE_AUTO_SUSPEND
    unsafe { sys::sceKernelPowerTick(1) };
}

/// Something is watched and no button pressed (a talk, the ending's slides, the credits, a
/// load): the screen stays lit too. [`keep_awake`] alone let it go dark in them.
pub fn keep_lit() {
    // SCE_KERNEL_POWER_TICK_DISABLE_OLED_OFF, _DISABLE_OLED_DIMMING (psp2common/kernel/processmgr.h)
    unsafe {
        sys::sceKernelPowerTick(4);
        sys::sceKernelPowerTick(6);
    }
}

/// The CPU's, the bus's, the graphics chip's and its crossbar's clocks now, MHz.
pub fn clocks() -> [i32; 4] {
    unsafe {
        [
            sys::scePowerGetArmClockFrequency(),
            sys::scePowerGetBusClockFrequency(),
            sys::scePowerGetGpuClockFrequency(),
            sys::scePowerGetGpuXbarClockFrequency(),
        ]
    }
}

pub fn report_clocks() {
    let [arm, bus, gpu, xbar] = clocks();
    // scePowerGetGpuClockFrequency reads 0 from a game app on 3.65 [observed on the user's Vita].
    let gpu_text = if gpu > 0 { format!("{gpu} MHz") } else { "not reported".to_string() };
    crate::info!("Clocks: CPU {arm} MHz, bus {bus} MHz, GPU {gpu_text}, GPU xbar {xbar} MHz");
    if arm < config::EXPECTED_ARM_MHZ {
        // scePower does not see PSVshell's overclock (observed), so this is a reminder, not proof.
        crate::warn!(
            "scePower reports CPU {arm} MHz. If you have not, set the overclock yourself in PSVshell \
             (444/222/222/166 or {}/222); it raises heat and wear. PSVshell's clocks do not show here.",
            config::EXPECTED_ARM_MHZ
        );
    }
    if gpu > 0 && gpu < config::EXPECTED_GPU_MHZ {
        crate::perf!(GpuBound, "GPU at {gpu} MHz, below the {} MHz target (PSVshell).", config::EXPECTED_GPU_MHZ);
    }
}

/// Runs a short thread pinned to core 3. True when CapUnlocker lets it run there.
pub fn probe_core3() -> bool {
    let result = std::thread::Builder::new()
        .name("nv_core3_probe".into())
        .stack_size(64 * 1024)
        .spawn(|| {
            if !pin_current_thread(3) {
                return Err("affinity refused");
            }
            unsafe { sys::sceKernelDelayThread(1000) }; // let the scheduler move it
            if current_core() == 3 { Ok(()) } else { Err("ran elsewhere") }
        })
        .map(|h| h.join().unwrap_or(Err("panicked")));
    match result {
        Ok(Ok(())) => {
            crate::info!("Core 3: available (CapUnlocker active)");
            CORE3.store(true, std::sync::atomic::Ordering::Relaxed);
            true
        }
        Ok(Err(why)) => {
            crate::warn!("Core 3: {why}; CapUnlocker missing, running on 3 cores");
            false
        }
        Err(e) => {
            crate::warn!("Core 3: probe thread not created ({e}); running on 3 cores");
            false
        }
    }
}

/// VitaSDK psp2common/kernel/threadmgr.h, SceKernelThreadInfo (0x80 bytes).
/// Sample the running thread only in diagnostic builds. The first 24 words
/// include size, priority and exitStatus. The four run counters follow.
#[cfg(feature = "devscript")]
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct RunSample {
    header: [u32; 24],
    clocks: u64,
    interrupt: u32,
    preempt: u32,
    release: u32,
    tail: [u32; 3],
}

#[cfg(feature = "devscript")]
impl RunSample {
    pub fn read(tid: i32) -> Option<Self> {
        const _: () = assert!(std::mem::size_of::<RunSample>() == 0x80);
        let mut sample = Self::default();
        sample.header[0] = 0x80;
        let rc = unsafe { sys::sceKernelGetThreadInfo(tid, std::ptr::addr_of_mut!(sample).cast()) };
        (rc >= 0).then_some(sample)
    }

    /// The thread's name, state, priority, core and what it waits for (`stallwatch`):
    /// status 1 runs, 2 is ready to, 8 waits [VitaSDK SceThreadStatus].
    pub fn describe(&self, id: i32, out: &mut String) {
        use std::fmt::Write as _;
        let h = &self.header;
        out.push_str(" [");
        for b in h[2..10].iter().flat_map(|w| w.to_le_bytes()).take_while(|&b| b != 0) {
            out.push(b as char);
        }
        let _ = write!(out, " {id:x} s{} p{} c{}/{:x} w{:x}:{:x} run {}]", h[11], h[16], h[20], h[18] >> 16, h[21], h[22], self.clocks / 1000);
    }

    /// The time it has run (µs).
    pub fn ran(&self) -> u64 {
        self.clocks
    }

    pub fn report(self, before: Self) -> String {
        format!(" | run {} irq {} preempt {} release {} prio {}",
            self.clocks.wrapping_sub(before.clocks),
            self.interrupt.wrapping_sub(before.interrupt),
            self.preempt.wrapping_sub(before.preempt),
            self.release.wrapping_sub(before.release), self.header[16])
    }
}
