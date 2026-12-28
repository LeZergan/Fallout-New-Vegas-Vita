// SPDX-License-Identifier: GPL-3.0-or-later
//! Running under GameOS (PSP2-GameOS: the kernel started again for one app, with all of the
//! memory and the highest clocks). What differs there:
//! - it watches the app's process and restarts the console when that ends, so the app cannot
//!   start itself again (`sceAppMgrLoadExec`): a save is loaded in the same process
//!   ([`crate::begin_again`]);
//! - its clocks are above what an app may ask for: they are left alone;
//! - no system dialogs, trophies nor kernel modules of ours;
//! - hardly any physically continuous memory, much more of the plain kind.

//!
//! On the stock system the player is asked at the start whether to go there ([`offer`]), when
//! GameOS is installed. Its SDK (`gameos-sdk/`) does the asking and the restart. All it asks of
//! the kernel is bound weakly: without GameOS the app starts as ever.

use std::sync::atomic::{AtomicBool, Ordering};

static ON: AtomicBool = AtomicBool::new(false);

/// Main memory an app has here, more than any app gets on the stock system (365 MiB, 381
/// with DMR); GameOS gives 455-482.
const MORE_THAN_STOCK: u64 = 400 << 20;

/// Written before the app starts itself again: that start asks nothing.
const AGAIN_FILE: &str = "ux0:data/fnv/started-again.txt";

#[cfg(target_os = "vita")]
mod ffi {
    /// `GameosProfile`: 482 MiB of main memory; no network, no hardware film decoder (the
    /// films are decoded by the game itself).
    pub const PROFILE_DEFAULT: i32 = 0;
    /// `GAMEOS_SDK_STATUS_READY`: installed, and its loader is running.
    pub const STATUS_READY: i32 = 0;
    /// `GAMEOS_SDK_ERR_CANCELED`: the player said no.
    pub const CANCELED: i32 = -8;
    extern "C" {
        pub fn gameosSdkIsGameOS() -> i32;
        pub fn gameosSdkGetRuntimeVersion() -> u32;
        pub fn gameosSdkCheckInstallStatus(profile: i32) -> i32;
        pub fn gameosSdkBootSelf(profile: i32) -> i32;
        #[cfg(feature = "devscript")]
        pub fn gameosSdkBootEx(options: *const BootOptions) -> i32;
    }
    /// `GameosSdkBootOptions`.
    #[cfg(feature = "devscript")]
    #[repr(C)]
    pub struct BootOptions {
        pub size: u32,
        pub profile: i32,
        pub self_path: *const core::ffi::c_char,
        pub game_name: *const core::ffi::c_char,
        pub flags: u32,
        pub present: *const core::ffi::c_void,
        pub present_data: *const core::ffi::c_void,
    }
    /// `GAMEOS_SDK_BOOT_FLAG_NO_DIALOG`.
    #[cfg(feature = "devscript")]
    pub const NO_DIALOG: u32 = 1;
}

#[cfg(target_os = "vita")]
fn sdk_says() -> bool {
    unsafe { ffi::gameosSdkIsGameOS() != 0 }
}

#[cfg(not(target_os = "vita"))]
fn sdk_says() -> bool {
    false
}

/// Told once at the start: `free` bytes of main memory left beside the heap.
/// `gameos.on` takes the GameOS paths on another system (test builds only).
pub fn look(free: u32) {
    let all = free as u64 + crate::config::NEWLIB_HEAP as u64;
    let asked = cfg!(feature = "devscript") && std::path::Path::new("ux0:data/fnv/gameos.on").exists();
    if sdk_says() || all > MORE_THAN_STOCK || asked {
        ON.store(true, Ordering::Relaxed);
        #[cfg(target_os = "vita")]
        let version = unsafe { ffi::gameosSdkGetRuntimeVersion() };
        #[cfg(not(target_os = "vita"))]
        let version = 0;
        crate::info!("GameOS: runtime {version:#x}, {} MiB of main memory{}", all >> 20, if asked { " (a test: gameos.on)" } else { "" });
    }
}

pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Whether a load or the way back to the main menu stays in this process. `in-place.on` tries
/// it on the stock system (test builds only).
pub fn in_place() -> bool {
    on() || (cfg!(feature = "devscript") && std::path::Path::new("ux0:data/fnv/in-place.on").exists())
}

/// Before the app starts itself again on the stock system.
pub fn starting_again() {
    let _ = std::fs::write(AGAIN_FILE, "1");
}

/// The restart did not happen: the next start is one of the player's own.
pub fn not_started_again() {
    let _ = std::fs::remove_file(AGAIN_FILE);
}

/// Test builds: into GameOS without a question when `gameos.go` is there, once.
#[cfg(all(target_os = "vita", feature = "devscript"))]
fn go() {
    let file = std::path::Path::new("ux0:data/fnv/gameos.go");
    if on() || !file.exists() {
        return;
    }
    // Gone first: a start that fails comes back here and goes on.
    if std::fs::remove_file(file).is_err() {
        return;
    }
    let status = unsafe { ffi::gameosSdkCheckInstallStatus(ffi::PROFILE_DEFAULT) };
    crate::info!("GameOS: gameos.go, status {status}");
    if status != ffi::STATUS_READY {
        return;
    }
    crate::log::onto_card();
    let nothing = core::ptr::null();
    let options = ffi::BootOptions { size: core::mem::size_of::<ffi::BootOptions>() as u32, profile: ffi::PROFILE_DEFAULT, self_path: core::ptr::null(), game_name: core::ptr::null(),
        flags: ffi::NO_DIALOG, present: nothing, present_data: nothing };
    let r = unsafe { ffi::gameosSdkBootEx(&options) };
    crate::warn!("GameOS: gameos.go did not start it ({r})");
}

/// On the stock system with GameOS installed: asks whether to restart into it, and does not
/// come back on a yes. Everything else (not installed, a no, an error) goes on here. Before
/// the graphics: the SDK sets up its own for the question and takes them down.
pub fn offer() {
    #[cfg(all(target_os = "vita", feature = "devscript"))]
    go();
    let again = std::path::Path::new(AGAIN_FILE).exists();
    if again {
        not_started_again();
    }
    if on() || again {
        return;
    }
    #[cfg(target_os = "vita")]
    unsafe {
        let status = ffi::gameosSdkCheckInstallStatus(ffi::PROFILE_DEFAULT);
        if status != ffi::STATUS_READY {
            crate::info!("GameOS: not ready here (status {status}), the stock system");
            return;
        }
        crate::info!("GameOS: installed, asking");
        crate::log::onto_card();
        let r = ffi::gameosSdkBootSelf(ffi::PROFILE_DEFAULT);
        if r == ffi::CANCELED {
            crate::info!("GameOS: not now, the stock system");
        } else {
            crate::warn!("GameOS: it did not start ({r}), the stock system");
        }
    }
}
