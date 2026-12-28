//! The port: memory budget (DMR), cores (CapUnlocker), vitaGL at a locked
//! 30 FPS, structured logs, and a first run of NVForever's BSA reader on the Vita.
#![feature(alloc_error_hook)]

mod audio;
mod config;
mod cpu;
#[cfg(feature = "devscript")]
mod devroute;
#[cfg(feature = "devscript")]
mod devscript;
#[cfg(feature = "devscript")]
mod display_trace;
#[cfg(feature = "devscript")]
mod stallwatch;
#[cfg(feature = "devscript")]
mod blackbox;
#[cfg(target_os = "vita")]
mod heap_lock;
#[cfg(all(feature = "devscript", target_os = "vita"))]
mod waits;
mod snap_pool;
mod sound_room;
mod spare;
mod page;
mod steady;
mod formats;
mod gameachievements;
mod gamequestevents;
mod trophies;
mod gamelayer;
mod blastfx;
mod gamecrime;
mod gamedisarm;
mod gametalk;
mod gameai;
mod npcpace;
mod useweapon;
mod gameitems;
mod gamehotkeys;
mod gameterm;
mod localmap;
mod termscreen;
mod gamebarter;
mod gamecraft;
mod gamehud;
mod teleport;
mod gamerepair;
mod gamestatus;
mod gamegeneral;
mod gamewheel;
mod gamesteal;
mod gamemods;
mod gamecasino;
mod gamecaravan;
mod gameidles;
mod gameobjects;
mod gameact;
mod gamegore;
mod gamedestruct;
mod gamemines;
mod gamespawns;
mod gameoutfits;
mod gametapes;
mod rain;
mod gamelips;
mod gameloot;
mod gamecombat;
mod gamechargen;
mod gamelevelup;
mod gameplaces;
mod gamerest;
mod gamewords;
mod imods;
mod eye;
mod input;
mod intro;
mod ime;
mod gameos;
mod gfx;
mod gltrack;
mod hitrules;
#[cfg(test)]
#[path = "tests/ai_streaming.rs"]
mod ai_streaming;
mod jobs;
#[macro_use]
mod log;
mod mem;
#[cfg(feature = "devscript")]
mod memwho;
mod small_cache;
#[cfg(all(target_os = "vita", feature = "devscript"))]
mod storage;
mod rulesaside;
mod sys;
mod world;

use config::MIB;

/// newlib heap that backs Rust's allocator; the rest of the budget is managed explicitly.
#[used]
#[no_mangle]
pub static _newlib_heap_size_user: u32 = config::NEWLIB_HEAP;

/// Main-thread stack size read by `vita-elf-create` (`SceSize`, `.rodata`): 2 MiB instead of
/// the Vita OS's 256 KiB default.
#[used]
#[no_mangle]
pub static sceUserMainThreadStackSize: u32 = config::MAIN_STACK_SIZE;

pub fn now_us() -> u64 {
    unsafe { sys::sceKernelGetProcessTimeWide() }
}

#[derive(Default)]
struct FrameStats {
    frames: u32,
    late: u32,
    over_34: u32,
    interval_sum: u64,
    interval_max: u64,
    cpu_sum: u64,
    cpu_max: u64,
    /// Last frame's draw calls and triangles (0 with the placeholder).
    draws: u32,
    tris: u64,
}

/// Every frame's time in a test build's log, a line for each second (`TIMES 33 33 34 ...`): averages hide single
/// late frames.
#[cfg(feature = "devscript")]
fn every_frame(interval: u64) {
    static SECOND: std::sync::Mutex<(u64, String)> = std::sync::Mutex::new((0, String::new()));
    let mut s = SECOND.lock().unwrap_or_else(|e| e.into_inner());
    s.0 += interval;
    let _ = std::fmt::Write::write_fmt(&mut s.1, format_args!(" {:.1}", interval as f32 / 1000.0));
    if s.0 >= 1_000_000 {
        info!("TIMES{}", s.1);
        info!("SHOWN{}", gfx::shown_seconds());
        *s = (0, String::with_capacity(256));
    }
}

impl FrameStats {
    fn add(&mut self, interval: u64, cpu: u64) {
        #[cfg(feature = "devscript")]
        every_frame(interval);
        self.frames += 1;
        self.over_34 += u32::from(interval > 34_000);
        self.interval_sum += interval;
        self.cpu_sum += cpu;
        self.interval_max = self.interval_max.max(interval);
        self.cpu_max = self.cpu_max.max(cpu);
        if interval as f32 > config::FRAME_BUDGET_MS * 1200.0 {
            self.late += 1; // more than 120% of 33.3 ms
        }
    }

    fn flush(&mut self) {
        if self.frames == 0 {
            return;
        }
        let fps = 1e6 * self.frames as f32 / self.interval_sum as f32;
        let cpu_avg = self.cpu_sum as f32 / 1000.0 / self.frames as f32;
        let cpu_max = self.cpu_max as f32 / 1000.0;
        let worst = self.interval_max as f32 / 1000.0;
        let scene = if self.draws > 0 { format!(" | {} draws, {}k tris", self.draws, self.tris / 1000) } else { String::new() };
        // As scePower reports them: PSVshell's overclock does not show here (observed: 333/111
        // read while the frame rate clearly rose with the overclock on).
        let [arm, bus, gpu, xbar] = cpu::clocks();
        let scene = format!("{scene} | scePower CPU {arm} MHz, bus {bus}, GPU {gpu}, xbar {xbar} MHz");
        let load: String = jobs::sample_load()
            .iter()
            .enumerate()
            .map(|(c, l)| match l {
                Some(p) => format!(" c{c}={p:.0}%"),
                None => format!(" c{c}=off"),
            })
            .collect();
        // A single late frame in a 2 s window (scheduler noise, a log write) is not a bottleneck:
        // tag only when more than 5% of the frames were late.
        if self.late * 20 <= self.frames {
            info!(
                "FRAME {fps:.1} FPS (target {}) | main-thread CPU avg {cpu_avg:.1} max {cpu_max:.1} ms | worst frame {worst:.1} ms{scene} | load{load} | {}/{} over 40 ms, {} over 34 ms",
                config::TARGET_FPS, self.late, self.frames, self.over_34
            );
        } else if cpu_max > config::FRAME_BUDGET_MS * 0.9 {
            perf!(CpuBound, "FRAME {fps:.1} FPS, {}/{} frames late | main thread {cpu_max:.1} ms max of {:.1} ms{scene} | load{load} | {} over 34 ms, worst {worst:.1} ms",
                self.late, self.frames, config::FRAME_BUDGET_MS, self.over_34);
        } else {
            perf!(GpuBound, "FRAME {fps:.1} FPS, {}/{} frames late while the main thread peaked at {cpu_max:.1} ms: GPU or display wait (probable){scene} | load{load} | {} over 34 ms, worst {worst:.1} ms",
                self.late, self.frames, self.over_34);
        }
        *self = FrameStats::default();
    }
}

/// Lets go of the world and all it made, and starts from the loading screen as the app does:
/// `resume.txt` names the save to go on with, else the main menu comes. What the game only reads
/// (its records, the combat rules, the packs' indexes) stays.
fn begin_again(old: world::World) -> Option<world::World> {
    let t = now_us();
    log::stage("begin again");
    audio::stop();
    drop(old);
    gamelayer::forget();
    // The jobs under way finish first: they work on what the old world gave them.
    rayon::broadcast(|_| ());
    gltrack::sweep();
    // The files kept in memory go too: a first start has all of the heap to load in.
    nvv_cooked::keep::set_budget(0);
    nvv_cooked::texpak::clear_prefetched();
    // vitaGL frees what the last frames used once they are shown.
    for _ in 0..4 {
        gfx::draw_black();
        gfx::present();
    }
    info!("Begin again: the old world gone in {} ms", (now_us() - t) / 1000);
    let world = world::load();
    log::booted();
    info!("Begin again: {} ms in all", (now_us() - t) / 1000);
    world
}

/// Where the last start's small files are kept (`nvv_cooked::small`), and what they must be of.
fn small_files() -> std::path::PathBuf {
    std::path::Path::new(config::play_data_dir()).join("small.pack")
}

/// The folder and its list of weapons, not the build: a new build's first start read them one
/// by one (16-45 s on the Vita), and held frames for 100-340 ms where it asked for one meanwhile.
/// What changed on the card without its list is still found by `small::keep`, the same start.
fn small_stamp() -> String {
    let list = nvv_cooked::files::metadata(std::path::Path::new(config::cooked_dir()).join("weapon/list.txt")).ok();
    let when = list.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    let mut stamp = format!("1 {} {} {when}", config::cooked_dir(), list.map_or(0, |m| m.len()));
    // Mods as a layer: which one, and when it was put on the card.
    if nvv_cooked::files::stamp() != 0 {
        let put = std::fs::metadata(std::path::Path::new(config::cooked_dir()).join(nvv_cooked::files::LAYER_FILE)).and_then(|m| m.modified()).ok();
        let put = put.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
        stamp += &format!(" {:016x} {put}", nvv_cooked::files::stamp());
    }
    stamp
}

fn main() {
    // Before all else, so that it lies below what stays for good.
    spare::open();
    sound_room::open();
    mem::mark_main_thread();
    std::alloc::set_alloc_error_hook(mem::no_memory);
    log::init(config::DATA_DIR, config::LOG_FILE);
    info!("Fallout: New Vegas {}, target {} FPS", env!("CARGO_PKG_VERSION"), config::TARGET_FPS);
    #[cfg(for_emulator)]
    {
        nvv_cooked::texpak::ONE_AT_A_TIME.store(true, std::sync::atomic::Ordering::Relaxed);
        info!("A package for the emulator: files are read one at a time");
    }
    // A test build is the same for both: the emulator's data folder has the word instead (without
    // it one load in three stood at one square, its file mixed up with another; 2026-12-25).
    #[cfg(feature = "devscript")]
    if std::path::Path::new(config::DATA_DIR).join("emulator.txt").exists() {
        nvv_cooked::texpak::ONE_AT_A_TIME.store(true, std::sync::atomic::Ordering::Relaxed);
        info!("In the emulator: files are read one at a time");
    }
    // Why a run ends, kept: a panic's message and place (with its thread) in the log.
    std::panic::set_hook(Box::new(|p| {
        let at = p.location().map_or(String::new(), |l| format!(" at {}:{}", l.file(), l.line()));
        let what = p.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
        let thread = std::thread::current().name().unwrap_or("?").to_string();
        log::panicked(&format!("{what}{at} (thread {thread})"));
    }));
    info!("Build: {} (install this VPK to run it)", env!("NVV_BUILD"));
    // NVForever's game layer is linked in (brought to the Vita): its build hook is unset.
    info!("Game layer: NVForever fnv-game linked (build hook set: {})", fnv_game::data::BUILD_LAP_HOOK.get().is_some());
    #[cfg(all(feature = "devscript", target_os = "vita"))]
    if blackbox::lab("nolift") {
        heap_lock::LIFT_OFF.store(true, std::sync::atomic::Ordering::Relaxed);
        info!("Lab: the heap's lock lifts nobody");
    }
    config::settle();
    cpu::pin_main();
    let _ = nvv_render::par::PLACE_BACKGROUND.set(cpu::background);

    // 1. Memory budget.
    let start = mem::query_free();
    info!(
        "Free at start: RAM {:.1} MiB, CDRAM {:.1} MiB, phycont {:.1} MiB",
        start.user as f32 / MIB as f32,
        start.cdram as f32 / MIB as f32,
        start.phycont as f32 / MIB as f32
    );
    gameos::look(start.user);
    gameos::offer();
    mem::grow_budget();

    // 2. Clocks and cores.
    cpu::set_clocks();
    cpu::report_clocks();
    let core3 = cpu::probe_core3();
    #[cfg(all(target_os = "vita", feature = "devscript"))]
    if !gameos::on() {
        storage::start();
    }

    // 3. GPU.
    let Some(gfx) = gfx::init() else {
        log::write(log::Tag::Error, format_args!("Graphics unavailable: exiting"));
        log::shutdown();
        unsafe { sys::sceKernelExitProcess(1) };
        return;
    };
    if !gameos::on() {
        trophies::start();
    }

    // 4. Asset arena from what is left of main RAM.
    let after_gl = mem::query_free();
    let arena = if config::ARENA {
        mem::Arena::reserve(after_gl.user.saturating_sub(config::ARENA_MARGIN))
    } else {
        info!("Arena: not reserved (nothing used it); the heap has {} MiB", config::NEWLIB_HEAP / config::MIB);
        None
    };
    let arena_size = arena.as_ref().map_or(0, |a| a.size);

    // 5. Workers, then the first real work: NVForever's BSA reader on the game's archives.
    jobs::init(core3);
    jobs::start_frame_helpers(core3);
    jobs::start_first();
    if config::BOOT_SELFTESTS {
        jobs::check_spread();
        formats::check_archives();
        formats::check_esm();
    }
    if config::cut_short() {
        log::booted();
        gfx::notice_no_data();
        log::shutdown();
        unsafe { sys::sceKernelExitProcess(1) };
        return;
    }
    gfx::please_wait();
    // The texture pack (`nvv-texpak`): a cell's textures read from a few open files.
    match nvv_cooked::texpak::pack(std::path::Path::new(config::cooked_dir())) {
        Some(p) => info!("Textures: the pack indexes {} textures in {} parts", p.len(), p.parts()),
        None => info!("Textures: no pack, textures.idx (loose files only)"),
    }
    // What every start asks for, read in one go beside it.
    nvv_cooked::datapack::read_ahead();
    static SMALL_IN_PACK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    jobs::spawn(|| {
        let t = now_us();
        if let Some((files, bytes)) = nvv_cooked::small::from_pack(std::path::Path::new(config::cooked_dir())) {
            SMALL_IN_PACK.store(true, std::sync::atomic::Ordering::Release);
            info!("Small files from the pack: {files} ({} KiB) in {} ms on a worker", bytes / 1024, (now_us() - t) / 1000);
        } else if let Some((files, bytes)) = nvv_cooked::small::recall(&small_files(), &small_stamp()) {
            info!("Small files of the last start: {files} ({} KiB) in {} ms on a worker", bytes / 1024, (now_us() - t) / 1000);
        }
    });
    let mut world = world::load();
    if world.is_none() {
        log::booted();
        gfx::notice_no_data();
        log::shutdown();
        unsafe { sys::sceKernelExitProcess(1) };
        return;
    }
    let ahead = nvv_cooked::datapack::ahead_over();
    if ahead > 0 {
        info!("Read ahead for the start: {} KiB in one go", ahead / 1024);
    }
    mem::report("boot", arena_size, gfx.ram_pool, gfx.vram_pool);

    jobs::spawn(|| {
        if SMALL_IN_PACK.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        let t = now_us();
        let (files, bytes, differed) = nvv_cooked::small::keep(std::path::Path::new(config::cooked_dir()), &small_files(), &small_stamp());
        info!("Small files kept in memory: {files} ({} KiB), read in {} ms on a worker{}", bytes / 1024, (now_us() - t) / 1000, if differed { ", written anew" } else { "" });
    });

    #[cfg(shader_pack)]
    {
        let t = now_us();
        let (mut packed, mut own) = (0, 0);
        // SAFETY: vitaGL's own memory, on the thread that draws (vitagl/nvv_shader_pack.c).
        unsafe { sys::nvv_shader_pack_done(&mut packed, &mut own) };
        info!("Shaders of this start: {packed} from the pack, {own} from files of their own; {} ms to keep them", (now_us() - t) / 1000);
    }

    // Booted: the log's lines go to its writer thread again, its boot watch stops.
    log::booted();
    // 6. Frame loop. START quits.
    unsafe { sys::sceCtrlSetSamplingMode(sys::SCE_CTRL_MODE_ANALOG_WIDE) };
    // The front touch screen (the Pip-Boy's buttons and screen, grabbing things), the rear
    // touch pad (V.A.T.S.) and the motion sensor (fine aiming down the sights), behind
    // `input`'s safe types.
    let front = input::TouchPanel::front();
    let rear = input::TouchPanel::back();
    let motion = input::Motion::start();
    let mut ds4 = input::Ds4::default();
    let mut touching = false;
    #[cfg(feature = "devscript")]
    let mut script = devscript::Script::read();
    // A finger on the rear pad since when (µs) and where it went down: a tap is a short
    // touch that hardly moved (the fingers holding the Vita rest on the pad: V.A.T.S. came
    // and went with them, observed 2026-11-28).
    let mut back_since: Option<(u64, f32, f32)> = None;
    let mut back_moved = 0f32;
    let mut stats = FrameStats::default();
    let mut last_start = now_us();
    let mut frame: u32 = 1;
    // In optional timer mode the CPU sets the ceiling and the display flips on the next vblank. A frame
    // that misses 33.3 ms shows at the next refresh (50 ms), not two later. From the user's
    // Rust port, vita/nvv-game/src/frame_pacer.rs `FramePacer` (device run r26n: up to 9 ms
    // a frame no longer waited, a 41 ms frame alternating 33/50 ms on screen instead of 50).
    let mut next_start = 0u64;
    let mut share = steady::Share::default();
    let mut present_us = 0u64;
    // The last frame's main-thread time, and how many late frames were named this window.
    let mut last_cpu = 0u64;
    #[cfg(feature = "devscript")]
    let main_tid = unsafe { sys::sceKernelGetThreadId() };
    #[cfg(feature = "devscript")]
    let mut samples: Option<(cpu::RunSample, cpu::RunSample)> = None;
    let mut spikes_named = 0u32;
    let mut memory_due = false;
    #[cfg(feature = "devscript")]
    stallwatch::start(main_tid);
    #[cfg(all(feature = "devscript", target_os = "vita"))]
    {
        // Its threads take from the kernel's partition too, which is what ran out.
        if blackbox::lab("box") {
            blackbox::start(main_tid);
        }
        waits::start(main_tid);
    }
    #[cfg(feature = "devscript")]
    let mut waited = String::new();
    loop {
        #[cfg(feature = "devscript")]
        stallwatch::beat();
        #[cfg(feature = "devscript")]
        jobs::report_late();
        let early = if gfx::timer_pacing() { next_start.saturating_sub(now_us()) } else { 0 };
        let waited_us = early;
        if early > 0 {
            std::thread::sleep(std::time::Duration::from_micros(early));
        }
        #[cfg(feature = "devscript")]
        let run_start = cpu::RunSample::read(main_tid);
        let start = now_us();
        next_start = start + config::FRAME_PERIOD_US;
        let interval = start - last_start;
        last_start = start;
        // The start-to-start interval belongs to the frame that just flipped.
        if frame > 1 {
            stats.add(interval, last_cpu);
        }
        // A late frame: name its parts (at most 30 a stats window, so a slow stretch does not
        // flood the log writer). A player's build names a few of the long ones only: the
        // naming itself takes time in a frame that is late already.
        const NAMED: (u64, u32) = if cfg!(feature = "devscript") { (34_000, 30) } else { (50_000, 3) };
        if interval > NAMED.0 && frame > 2 && spikes_named < NAMED.1 {
            if let Some(w) = world.as_ref() {
                #[cfg(feature = "devscript")]
                let run = {
                    let mut line = samples.map(|(a, b)| b.report(a)).unwrap_or_default();
                    line.push_str(&waited);
                    display_trace::append(&mut line);
                    nvv_render::cooked::plan_trace::append(&mut line);
                    line
                };
                #[cfg(not(feature = "devscript"))]
                let run = "";
                w.log_spike(interval, last_cpu, present_us, run.as_ref());
                spikes_named += 1;
            }
        }

        #[cfg(feature = "devscript")]
        nvv_render::cooked::plan_trace::clear();
        let mut pad = sys::SceCtrlData::default();
        unsafe { sys::sceCtrlPeekBufferPositive(0, &mut pad, 1) };
        // Settings > Controls > DualShock 4 Controller: the external pads too, and the
        // buttons the Vita lacks (`input::Ds4`).
        let ds4_on = world.as_ref().is_some_and(|w| w.ds4_on());
        let extra = ds4.read(&mut pad, ds4_on);
        if pad.buttons & sys::SCE_CTRL_INTERCEPTED != 0 {
            pad.buttons = 0;
            pad.lx = 128;
            pad.ly = 128;
            pad.rx = 128;
            pad.ry = 128;
        }
        #[cfg(feature = "devscript")]
        if let Some(s) = script.as_mut() {
            if !s.step(&mut pad, world.as_mut(), (interval as f32 / 1e6).min(0.1)) {
                break;
            }
        }
        // Another save, or back to the main menu, in this process.
        if let Some(w) = world.take_if(|w| w.begins_again()) {
            world = begin_again(w);
            if world.is_none() {
                // The card taken out, or the data gone from it: said, not just closed.
                gfx::notice_no_data();
                break;
            }
            mem::report("again", arena_size, gfx.ram_pool, gfx.vram_pool);
            last_start = now_us();
            continue;
        }
        let quit = world.as_ref().is_some_and(|w| w.quit_requested());
        if !quit && world.as_ref().is_some_and(|w| w.cannot_begin()) {
            gfx::notice_no_data();
            break;
        }
        // A relaunch already drained the pending write. Saving here would
        // overwrite the autosave when loading a different slot on PC.
        if quit {
            break;
        }

        // A tap: a finger down this frame that was not down the last (front panel 1920 × 1088
        // [documented: VitaSDK], halved to the screen's points).
        let touch_data = front.read();
        let down = touch_data.count > 0;
        let first = touch_data.screen(0);
        let tap = first.filter(|_| !touching);
        touching = down;
        let back = rear.read();
        // One finger only (a palm on the pad is several).
        let back_down = back.count == 1;
        let mut back_tap = false;
        match (back_down, back_since) {
            (true, None) => {
                back_since = Some((now_us(), back.raw[0].0, back.raw[0].1));
                back_moved = 0.0;
            }
            (true, Some((_, x0, y0))) => {
                back_moved = back_moved.max((back.raw[0].0 - x0).hypot(back.raw[0].1 - y0));
            }
            (false, Some((t0, _, _))) => {
                back_tap = now_us() - t0 < 300_000 && back_moved < 80.0;
                back_since = None;
            }
            (false, None) => {}
        }
        // The DualShock's R1 enters V.A.T.S. as the rear pad's tap does.
        back_tap |= extra.pressed & input::DS4_R1 != 0;
        #[cfg(feature = "devscript")]
        {
            back_tap |= devscript::REAR_TAP.swap(false, std::sync::atomic::Ordering::Relaxed);
        }
        match world.as_mut() {
            Some(w) => {
                let dt = share.step(interval as f32 / 1e6);
                #[cfg(feature = "devscript")]
                let dt = script.as_ref().map_or(dt, |s| (dt * s.pace).min(0.5));
                w.ds4_pressed = extra.pressed;
                w.touch_held = first;
                w.touch_fingers = [touch_data.screen(0), touch_data.screen(1)];
                w.back_held = back_down;
                w.gyro_rate = motion.angular_velocity();
                w.note_present(present_us, waited_us);
                let f = w.frame(&pad, tap, back_tap, dt);
                w.note_frame(now_us() - start);
                let late = interval as f32 > config::FRAME_BUDGET_MS * 1200.0;
                w.pace_quality(late);
                stats.draws = f.draws;
                stats.tris = f.triangles;
                if frame % config::STATS_EVERY_FRAMES == 0 {
                    if let Some(line) = w.stream_report() {
                        info!("{line}");
                    }
                    info!("{}", w.profile_report());
                }
            }
            None => gfx::draw_placeholder(frame),
        }
        // Vita A: walking vitaGL's heaps immediately after swap stretched the next
        // frame to 42-43 ms every ten seconds. Use spare time before the flip, and
        // count this work in CPU time. Pressure relief below remains unconditional.
        memory_due |= frame % config::MEM_REPORT_EVERY_FRAMES == 0;
        if memory_due && now_us() - start < config::FRAME_PERIOD_US.saturating_sub(12_000) {
            mem::report("loop", arena_size, gfx.ram_pool, gfx.vram_pool);
            mem::report_kept();
            if let Some(w) = world.as_ref() {
                info!("MEM {}", w.sound_cache_report());
                info!("MEM {}", w.texture_report());
            }
            memory_due = false;
        }
        let cpu = now_us() - start;
        #[cfg(feature = "devscript")]
        {
            samples = run_start.zip(cpu::RunSample::read(main_tid));
            #[cfg(target_os = "vita")]
            {
                waited = waits::take();
                waits::report_refused();
            }
        }
        last_cpu = cpu;
        gfx::keep_ahead(cpu);
        jobs::add_main_busy(cpu);
        #[cfg(feature = "devscript")]
        if let Some(s) = script.as_mut() {
            s.drawn();
        }
        #[cfg(feature = "devscript")]
        display_trace::reset();
        // The people's next step on another core while this one waits for the screen.
        if let Some(w) = world.as_mut() {
            w.people_step_ahead();
        }
        let t_present = now_us();
        gfx::present();
        present_us = now_us() - t_present;
        if let Some(w) = world.as_mut() {
            w.people_back();
        }

        if frame % config::STATS_EVERY_FRAMES == 0 {
            stats.flush();
            spikes_named = 0;
        }
        if let (45, Some(w)) = (frame % 90, &world) {
            w.balance_memory();
        }
        if frame % 32 == 0 {
            cpu::keep_awake();
            if world.as_ref().is_some_and(|w| w.watched()) {
                cpu::keep_lit();
            }
        }
        frame = frame.wrapping_add(1);
    }

    info!("Shutting down");
    drop(motion);
    mem::report("exit", arena_size, gfx.ram_pool, gfx.vram_pool);
    // Nothing of the game still plays, draws or reads as the process ends: the console stood
    // still once after an exit with all of it running (2026-12-26).
    audio::stop();
    rayon::broadcast(|_| ());
    unsafe { sys::glFinish() };
    drop(arena);
    log::shutdown();
    unsafe { sys::sceKernelExitProcess(0) };
}
