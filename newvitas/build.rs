// Links vitaGL and the Sony stub libraries from the hard-float VitaSDK ($VITASDK).
fn main() {
    println!("cargo:rerun-if-env-changed=VITASDK");
    // When the program was built (UTC), for the log: which build a log came from.
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rest) = ((secs / 86_400) as i64, secs % 86_400);
    // Days since 1970-01-01 to a civil date (Howard Hinnant's days_from_civil, inverted).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    println!("cargo:rustc-env=NVV_BUILD={y:04}-{m:02}-{d:02} {:02}:{:02} UTC", rest / 3600, rest % 3600 / 60);
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rustc-check-cfg=cfg(for_emulator)");
    println!("cargo:rustc-check-cfg=cfg(shader_pack)");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("vita") {
        return; // host builds (cargo check/test on the PC) link nothing of the Vita
    }
    let sdk = std::env::var("VITASDK").expect("set VITASDK to the hard-float VitaSDK (see vita-env.sh)");
    // Our own vitaGL before the SDK's (tools/build_vitagl.sh).
    println!("cargo:rerun-if-env-changed=NVV_VITAGL");
    if let Ok(own) = std::env::var("NVV_VITAGL") {
        // The emulator's own vitaGL: a package for the emulator.
        if own.ends_with("vita3k") {
            println!("cargo:rustc-cfg=for_emulator");
        }
        // A vitaGL built with vitagl/nvv_shader_pack.c.
        if std::path::Path::new(&own).join("build/source/nvv_shader_pack.c").exists() {
            println!("cargo:rustc-cfg=shader_pack");
        }
        println!("cargo:rerun-if-changed={own}/libvitaGL.a");
        println!("cargo:rustc-link-search=native={own}");
    }
    println!("cargo:rustc-link-search=native={sdk}/arm-vita-eabi/lib");
    // The GameOS SDK (src/gameos.rs), as its author released it (gameos-sdk/ORIGIN.txt).
    let gameos = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("gameos-sdk").join("lib");
    println!("cargo:rerun-if-changed={}", gameos.display());
    println!("cargo:rustc-link-search=native={}", gameos.display());
    // A page of room after the code segment for vita-elf-create (see vita-gap.ld).
    let gap = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("vita-gap.ld");
    println!("cargo:rerun-if-changed={}", gap.display());
    println!("cargo:rustc-link-arg=-Wl,-T,{}", gap.display());
    // The heap's lock (src/heap_lock.rs).
    for f in ["_init_vita_malloc", "__malloc_lock", "__malloc_unlock"] {
        println!("cargo:rustc-link-arg=-Wl,--wrap={f}");
    }
    if std::env::var_os("CARGO_FEATURE_DEVSCRIPT").is_some() {
        println!("cargo:rustc-link-arg=-Wl,--wrap=sceGxmDisplayQueueAddEntry");
        println!("cargo:rustc-link-arg=-Wl,--wrap=sceGxmEndScene");
        // What the main thread waits for (src/waits.rs).
        for f in ["sceIoOpen", "sceIoRead", "sceIoPread", "sceIoGetstat", "sceIoDopen", "sceIoClose", "sceKernelWaitSema", "sceKernelLockMutex", "sceGxmFinish",
            "sceGxmNotificationWait", "sceGxmMapMemory", "sceKernelAllocMemBlock", "sceKernelDelayThread", "sceGxmShaderPatcherCreateFragmentProgram"] {
            println!("cargo:rustc-link-arg=-Wl,--wrap={f}");
        }
    }
    // Order matters for static archives: users first, their dependencies after.
    for lib in [
        "gameos_sdk",
        "vitaGL",
        "vitashark",
        "SceShaccCgExt",
        "mathneon",
        "stdc++", // vitaGL's GLSL translator is C++
        "taihen_stub",
        "SceShaccCg_stub",
        "SceKernelDmacMgr_stub",
        "SceGxm_stub",
        "SceDisplay_stub",
        "SceCtrl_stub",
        "SceAudio_stub",
        "SceAvPlayer_stub",
        "SceTouch_stub",
        "SceMotion_stub",
        "SceAppMgr_stub",
        "SceAppUtil_stub",
        "SceNpTrophy_stub",
        // Weakly: GameOS has no such module, and the SDK asks for it so (its README).
        "SceCommonDialog_stub_weak",
        "SceSysmodule_stub",
        "SceIofilemgr_stub",
        "ScePower_stub",
        "SceKernelThreadMgr_stub",
        "SceSysmem_stub",
        "SceLibKernel_stub",
        "z",
        "m",
    ] {
        println!("cargo:rustc-link-lib=static={lib}");
    }
}
