// SPDX-License-Identifier: GPL-3.0-or-later
//! Running under GameOS (PSP2-GameOS: the kernel started again for one app, with all of the
//! memory and the highest clocks). What differs there:
//! - it watches the app's process and restarts the console when that ends, so the app cannot
//!   start itself again (`sceAppMgrLoadExec`): a save is loaded in the same process
//!   ([`crate::begin_again`]);
//! - its clocks are above what an app may ask for: they are left alone;
//! - no system dialogs, trophies nor kernel modules of ours;
//! - hardly any physically continuous memory, much more of the plain kind.

use std::sync::atomic::{AtomicBool, Ordering};

static ON: AtomicBool = AtomicBool::new(false);

/// Main memory an app has here, more than any app gets on the stock system (365 MiB, 381
/// with DMR); GameOS gives 455-482.
const MORE_THAN_STOCK: u64 = 400 << 20;

/// Told once at the start: `free` bytes of main memory left beside the heap.
pub fn look(free: u32) {
    let all = free as u64 + crate::config::NEWLIB_HEAP as u64;
    if all > MORE_THAN_STOCK {
        ON.store(true, Ordering::Relaxed);
        crate::info!("GameOS: {} MiB of main memory", all >> 20);
    }
}

pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Whether a load or the way back to the main menu stays in this process. `in-place.on` tries
/// it on the stock system (test builds only).
pub fn in_place() -> bool {
    on() || (cfg!(feature = "devscript") && std::path::Path::new("ux0:data/newvitas/in-place.on").exists())
}
