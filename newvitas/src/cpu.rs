//! Clocks and cores. The app only reads clocks; the overclock is the user's to set.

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

/// Pins the calling thread to one core. False when the kernel refuses (core 3 without CapUnlocker).
pub fn pin_current_thread(core: usize) -> bool {
    unsafe { sys::sceKernelChangeThreadCpuAffinityMask(sys::sceKernelGetThreadId(), core_mask(core)) >= 0 }
}

/// Whether core 3 is ours (CapUnlocker), from [`probe_core3`].
static CORE3: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Moves the calling thread off the main thread's core 0, onto cores 1 to 3 (1 and 2 without
/// CapUnlocker). On the Vita a new thread may run only where the thread that made it may: the
/// main thread is pinned to core 0, so every thread it started stayed there (a saving's JSON,
/// a navigation area's build ran on the frame's core). The user's port placed its background
/// threads the same way
/// (vita/nvv-game/src/cpu_workers.rs, `nvv_thread_place` with mask 0x000E_0000).
pub fn background() {
    let mut mask = sys::SCE_KERNEL_CPU_MASK_USER_1 | sys::SCE_KERNEL_CPU_MASK_USER_2;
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

/// The background threads' priority (lower is more urgent): the port's STREAM_PRIORITY.
const BACKGROUND_PRIORITY: i32 = 0xB0;

pub fn current_core() -> usize {
    (unsafe { sys::sceKernelGetCpuId() } & 3) as usize
}

/// The highest clocks an app may set itself, unless [`config::STOCK_CLOCKS_FILE`] exists.
/// From the user's port, vita/nvv-game/native/nvv_render.c `nvv_platform_profile`.
pub fn set_clocks() {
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

pub fn report_clocks() {
    let (arm, bus, gpu, xbar) = unsafe {
        (
            sys::scePowerGetArmClockFrequency(),
            sys::scePowerGetBusClockFrequency(),
            sys::scePowerGetGpuClockFrequency(),
            sys::scePowerGetGpuXbarClockFrequency(),
        )
    };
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

    pub fn report(self, before: Self) -> String {
        format!(" | run {} irq {} preempt {} release {} prio {}",
            self.clocks.wrapping_sub(before.clocks),
            self.interrupt.wrapping_sub(before.interrupt),
            self.preempt.wrapping_sub(before.preempt),
            self.release.wrapping_sub(before.release), self.header[16])
    }
}
