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

    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        size: u32,
        faults: u32,
        peak: usize,
        now: usize,
        rest: [usize; 6],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetProcessIoCounters(process: *mut c_void, out: *mut [u64; 6]) -> i32;
        fn GetProcessTimes(process: *mut c_void, from: *mut u64, to: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
        fn K32GetProcessMemoryInfo(process: *mut c_void, out: *mut Counters, size: u32) -> i32;
    }

    /// What the process of `handle` (alive or ended, the handle still open) has used.
    pub fn used(handle: isize) -> super::Used {
        let h = handle as *mut c_void;
        let (mut io, mut times) = ([0u64; 6], [0u64; 4]);
        let size = std::mem::size_of::<Counters>() as u32;
        let mut memory = Counters { size, ..Counters::default() };
        let [from, to, kernel, user] = &mut times;
        // SAFETY: each is given room of the size it asks for; one that fails leaves zeros.
        unsafe {
            GetProcessIoCounters(h, &mut io);
            GetProcessTimes(h, from, to, kernel, user);
            K32GetProcessMemoryInfo(h, &mut memory, size);
        }
        super::Used { read: io[3], written: io[4], processor: (times[2] + times[3]) as f64 / 1e7, memory: memory.now as u64 }
    }
}

/// What tools have used: bytes read and written, processor seconds, and the memory they hold now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Used {
    pub read: u64,
    pub written: u64,
    pub processor: f64,
    pub memory: u64,
}

/// The tools running (their handles), and what the ended ones used.
static TOOLS: std::sync::Mutex<(Vec<isize>, Used)> = std::sync::Mutex::new((Vec::new(), Used { read: 0, written: 0, processor: 0.0, memory: 0 }));

fn of(handle: isize) -> Used {
    #[cfg(windows)]
    return windows::used(handle);
    #[cfg(not(windows))]
    {
        let _ = handle;
        Used::default()
    }
}

/// Counts a tool in [`used`] as long as it lives; to be dropped before the child is.
pub struct Watched<'a>(isize, std::marker::PhantomData<&'a std::process::Child>);

fn handle(child: &std::process::Child) -> isize {
    #[cfg(windows)]
    return std::os::windows::io::AsRawHandle::as_raw_handle(child) as isize;
    #[cfg(not(windows))]
    return child.id() as isize;
}

/// What one tool has used.
pub fn of_child(child: &std::process::Child) -> Used {
    of(handle(child))
}

pub fn watch(child: &std::process::Child) -> Watched<'_> {
    let handle = handle(child);
    TOOLS.lock().unwrap_or_else(|e| e.into_inner()).0.push(handle);
    Watched(handle, std::marker::PhantomData)
}

impl Drop for Watched<'_> {
    fn drop(&mut self) {
        let mut all = TOOLS.lock().unwrap_or_else(|e| e.into_inner());
        all.0.retain(|h| *h != self.0);
        let u = of(self.0);
        all.1 = Used { read: all.1.read + u.read, written: all.1.written + u.written, processor: all.1.processor + u.processor, memory: 0 };
    }
}

/// What all tools have used until now.
pub fn used() -> Used {
    let all = TOOLS.lock().unwrap_or_else(|e| e.into_inner());
    all.0.iter().fold(all.1, |a, h| {
        let u = of(*h);
        Used { read: a.read + u.read, written: a.written + u.written, processor: a.processor + u.processor, memory: a.memory + u.memory }
    })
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

#[cfg(test)]
mod tests {
    #[test]
    #[cfg(windows)]
    fn a_tool_is_counted_and_an_ended_one_holds_no_memory() {
        let mut c = std::process::Command::new("cmd").args(["/c", "type C:\\Windows\\win.ini & ping -n 2 127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        let w = super::watch(&c);
        std::thread::sleep(std::time::Duration::from_millis(400));
        assert!(super::used().memory > 0);
        drop(w);
        c.wait().unwrap();
        let u = super::used();
        assert!(u.memory == 0 && u.processor < 60.0, "{u:?}");
    }
}
