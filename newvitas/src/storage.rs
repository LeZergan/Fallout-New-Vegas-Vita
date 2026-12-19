// SPDX-License-Identifier: GPL-3.0-or-later
//! Optional app-bundled reader. Same boot marker convention as VitaPlatformBoost.h.
//! Runs once before the asset workers. No tai config edits or module unload.
use std::io::{Read, Write};

#[link(name = "taihen_stub_weak", kind = "static")]
extern "C" {
    fn taiLoadStartKernelModuleForUser(path: *const u8, args: *mut u32) -> i32;
}
#[link(name = "SceRtc_stub", kind = "static")]
extern "C" {
    fn sceRtcGetCurrentTick(now: *mut u64) -> i32;
    fn sceKernelGetSystemTimeWide() -> i64;
}

pub fn start() {
    const MODULE: &str = "ux0:app/NVTS00001/module/nvv_storage.skprx";
    const MARKER: &str = "ux0:data/newvitas/storage.boot";
    if !std::path::Path::new("app0:module/nvv_storage.skprx").is_file() || std::path::Path::new("ux0:data/newvitas/storage.off").exists() {
        crate::info!("Storage: standard reads");
        return;
    }
    let mut now = 0u64;
    let uptime = unsafe { sceKernelGetSystemTimeWide() };
    if uptime < 0 || unsafe { sceRtcGetCurrentTick(&mut now) } < 0 || now <= uptime as u64 {
        crate::warn!("Storage: no boot clock, standard reads");
        return;
    }
    let boot = (now - uptime as u64) / 1_000_000;
    let mut saved = [0; 8];
    if std::fs::File::open(MARKER).and_then(|mut f| f.read_exact(&mut saved)).is_ok()
        && u64::from_le_bytes(saved).abs_diff(boot) <= 10 {
        crate::info!("Storage: already requested this boot");
        return;
    }
    // Reserve before load. Even a failed start will not be retried until reboot.
    if std::fs::File::create(MARKER).and_then(|mut f| f.write_all(&boot.to_le_bytes())).is_err() {
        crate::warn!("Storage: no boot marker, standard reads");
        return;
    }
    // VitaSDK tai_module_args_t on 32-bit ARM: size, pid, args, argp, flags.
    let mut args = [20u32, 0, 0, 0, 0];
    let path = std::ffi::CString::new(MODULE).unwrap();
    let id = unsafe { taiLoadStartKernelModuleForUser(path.as_ptr().cast(), args.as_mut_ptr()) };
    if id < 0 {
        crate::warn!("Storage: module unavailable ({id:#x}), standard reads");
    } else {
        crate::info!("Storage: NVTS00001 reader started ({id:#x})");
    }
}
