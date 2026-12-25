//! Every processor for the cook. Windows 11 takes a program without a window in front for a background one and
//! keeps it on a few slow cores: a cook left behind another window ran on 2 of 16 threads (2026-12-25). The
//! cooker and its tools say they are not to be held back, at a priority below the player's own programs, which so
//! stay smooth meanwhile.

#[cfg(windows)]
mod windows {
    use std::ffi::c_void;

    #[repr(C)]
    struct PowerThrottling {
        version: u32,
        control: u32,
        state: u32,
    }

    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn SetProcessInformation(process: *mut c_void, class: i32, information: *const c_void, size: u32) -> i32;
        fn SetPriorityClass(process: *mut c_void, class: u32) -> i32;
        fn SetThreadExecutionState(flags: u32) -> u32;
    }

    /// ProcessPowerThrottling, PROCESS_POWER_THROTTLING_EXECUTION_SPEED: ours to say, and off.
    fn free(process: *mut c_void) {
        let off = PowerThrottling { version: 1, control: 1, state: 0 };
        // SAFETY: a live process handle and a structure of the size given; a refusal changes nothing.
        unsafe { SetProcessInformation(process, 4, (&off as *const PowerThrottling).cast(), size_of::<PowerThrottling>() as u32) };
    }

    pub fn own() {
        // SAFETY: the pseudo handle of this process; ES_CONTINUOUS | ES_SYSTEM_REQUIRED keeps the PC from
        // falling asleep until the cooker ends.
        unsafe {
            free(GetCurrentProcess());
            SetThreadExecutionState(0x8000_0001);
        }
    }

    #[repr(C)]
    struct Memory {
        length: u32,
        load: u32,
        sizes: [u64; 7],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(m: *mut Memory) -> i32;
    }

    /// Bytes of memory free now.
    pub fn free_memory() -> Option<u64> {
        let mut m = Memory { length: std::mem::size_of::<Memory>() as u32, load: 0, sizes: [0; 7] };
        // SAFETY: MEMORYSTATUSEX, its size in its first field.
        (unsafe { GlobalMemoryStatusEx(&mut m) } != 0).then_some(m.sizes[1])
    }

    pub fn tool(child: &std::process::Child) {
        use std::os::windows::io::AsRawHandle;
        let h = child.as_raw_handle().cast();
        free(h);
        // SAFETY: the child's own handle, held by `child`. BELOW_NORMAL_PRIORITY_CLASS.
        unsafe { SetPriorityClass(h, 0x4000) };
    }
}

/// This program, and the PC kept awake while it runs.
pub fn own() {
    #[cfg(windows)]
    windows::own();
}

/// A tool just started.
pub fn tool(child: &std::process::Child) {
    #[cfg(windows)]
    windows::tool(child);
    #[cfg(not(windows))]
    let _ = child;
}

/// How many steps run side by side: each holds the game's records (up to 2 GB), and most use one processor, so a
/// step for every third one, as far as the memory goes.
pub fn jobs() -> usize {
    let processors = std::thread::available_parallelism().map_or(1, |n| n.get());
    #[cfg(windows)]
    let memory = windows::free_memory().map_or(2, |m| (m >> 30) as usize / 2);
    #[cfg(not(windows))]
    let memory = 3;
    (processors / 3).min(memory).clamp(1, 6)
}
