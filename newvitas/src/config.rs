//! Fixed budgets and targets. Change them here, nowhere else.

pub const MIB: u32 = 1024 * 1024;

/// Target 30 FPS with a flip every second vblank. Optional timer pacing
/// (vita/nvv-game/src/frame_pacer.rs) flips on the next vblank instead.
pub const TARGET_FPS: u32 = 30;
pub const SWAP_INTERVAL: i32 = 1;
/// The shortest time from one frame's start to the next: 1/30 s rounded up (the port's
/// `FRAME_PERIOD`).
pub const FRAME_PERIOD_US: u64 = 1_000_000u64.div_ceil(TARGET_FPS as u64);
pub const FRAME_BUDGET_MS: f32 = 1000.0 / TARGET_FPS as f32;

/// Project ceilings: DMR main budget and usable CDRAM.
pub const RAM_CEILING: u32 = 381 * MIB;
pub const VMEM_CEILING: u32 = 112 * MIB;

/// DMR growth steps, largest first; each step is repeated while the system grants it, so the
/// budget ends within 1 MiB of DMR's 381 MiB cap (the app starts with ~365 MiB on a 3.65 Vita).
pub const GROW_STEPS: [u32; 9] = [125 * MIB, 64 * MIB, 32 * MIB, 16 * MIB, 8 * MIB, 4 * MIB, 2 * MIB, MIB, MIB / 2];

/// Split of main RAM; what is left after these becomes the asset arena.
/// Rust's allocator (newlib malloc): everything the engine and NVForever's game layer
/// allocate. 264 MiB since 2026-11-28: the asset arena it shared main RAM with was never
/// used, and NVForever's game data (cooked/game.snap) needs about 165 MiB of it. 292 MiB
/// since 2026-11-29: a game continued in the Mojave stood at 233-242 MiB, and walking into
/// Goodsprings ended the run without a word (the heap full; 43 MiB of main RAM lay unused
/// beside it, about 15 left now). 2026-12-02: a new game ran out at 281 of 292 MiB walking
/// in Goodsprings again; the game data was cut instead (NVForever's maps read in bulk, the
/// scripts' source and bytes left out of game.snap: 248 -> 209 MiB on the PC, nvv-snapsize).
/// 288 MiB since 2026-12-22: the most seen in use is 262, and the threads' stacks come out of
/// what the heap leaves: with 292 the rules' thread (`crate::rulesaside`) took the last of
/// it, and those of the save's and the navigation's did not start.
pub const NEWLIB_HEAP: u32 = 288 * MIB;
/// Of the heap, set aside while NVForever's game data is read for its small blocks
/// (`crate::snap_pool`); what is not used goes back. They are 44 MiB (a 32-bit nvv-snapsize,
/// 2026-12-23), 68 on the common way.
pub const SNAP_POOL: usize = 54 * MIB as usize;
/// Main-thread stack size read by `vita-elf-create` (`sceUserMainThreadStackSize`): 2 MiB
/// instead of the Vita OS's 256 KiB default, matching Rust std's assumption for deep
/// `world::load` and `fnv-game` call trees.
pub const MAIN_STACK_SIZE: u32 = 2 * MIB;
/// The asset arena (a block of main RAM for caches nothing was built on): off.
pub const ARENA: bool = false;
/// vitaGL's internal circular vertex/uniform pool (default is 32 MiB; our static meshes use
/// STATIC_DRAW VBOs and only UI/billboards stream small per-frame vertices).
pub const GL_CIRCULAR_POOL: u32 = 12 * MIB;
/// Main RAM given to vitaGL (`VGL_MEM_RAM`, which includes `GL_CIRCULAR_POOL`): 36 - 12 = 24 MiB
/// usable GL RAM (up from 48 - 32 = 16 MiB) while freeing 12 MiB of main RAM.
/// 40 since 2026-12-01: with 36 and the 16 MiB reserve below vitaGL got only 30 MiB, and it
/// filled (30.0/30, VRAM 95/95) walking to Primm while 27 MiB of main RAM lay unused.
pub const GL_RAM_POOL: u32 = 40 * MIB;
/// The same under GameOS, which has 25 MiB less of the physically continuous memory vitaGL
/// uses beside it and 100 MiB more of the plain kind.
pub const GAMEOS_GL_RAM_POOL: u32 = 88 * MIB;
/// Minimum USER_RW RAM kept outside vitaGL so `sceKernelCreateThread` stacks (audio, log,
/// workers, `nv_texread`, `nv_film`) never fail on consoles without `DMR.skprx`. 6 MiB since
/// 2026-12-01 (16 cut vitaGL's pool to 30 MiB; the threads' stacks are well under 6 MiB).
/// 9 MiB since 2026-12-22, with the rules' thread: 6 left the save's thread without a stack.
pub const KERNEL_USER_RESERVE: u32 = 9 * MIB;
pub const ARENA_MARGIN: u32 = 24 * MIB;
pub const CDRAM_MARGIN: u32 = MIB;
/// Video memory for the triangles of the frames being drawn (sceGxm's parameter buffer; its
/// own default is 16 MiB). Two heavy frames overlapping do not fit in 16 (280k triangles on
/// the Strip): the GPU then draws each in parts, falls behind, and so keeps overlapping, 21
/// FPS until the view gets lighter. Vita, 2026-12-24, the same route: 8 MiB 19 FPS, 16 MiB
/// 30 or, after a hitch, 21 for good, 32 MiB 30 again after each hitch.
pub const GXM_PARAMETER_BUFFER: u32 = 24 * MIB;
pub const PHYCONT_MARGIN: u32 = MIB;

/// The intro film before a new game (`intro.rs`). The system's AvPlayer never decoded a picture on
/// the device (every try, 2026-11-29: 10 s of black, and a hang on the restart), so the film is
/// decoded by the port itself from `video/intro.nvj` (pictures as JPEGs, `nvv_game::jpeg`), on a
/// thread of its own, the pictures a slow frame misses skipped. Off if it ever hangs the device.
pub const INTRO_FILM: bool = true;

/// The boot's self tests (music, radio, voice, navmesh, sight, save: 3.5 s on the device, all OK in
/// every run since 2026-11-28). Off: the main menu comes that much sooner; on to check a new build.
pub const BOOT_SELFTESTS: bool = false;

/// Expected app profile. No system overclock plugin is required.
pub const EXPECTED_ARM_MHZ: i32 = 444;
/// When this file exists the game keeps the system's clocks (for matched A/B runs); otherwise
/// it sets the highest profile an app may set itself, ARM 444 / bus 222 / GPU 222 / xbar 166
/// MHz (the user's port, vita/nvv-game/native/nvv_render.c `nvv_platform_profile`). The
/// system puts its own clocks back when the game closes.
pub const STOCK_CLOCKS_FILE: &str = "ux0:data/fnv/stock-clocks.txt";
/// "timer" paces frames with the CPU timer and flips on the next vblank; anything else (the
/// default) flips every second vblank (vitaGL swap interval 2, triple buffered).
pub const PACING_FILE: &str = "ux0:data/fnv/pacing.txt";
pub const EXPECTED_GPU_MHZ: i32 = 222;

pub const DATA_DIR: &str = "ux0:data/fnv";
pub const LOG_FILE: &str = "ux0:data/fnv/log.txt";
/// Where the user's own game files go on the memory card.
pub const GAME_DATA_DIR: &str = "ux0:data/fnv/original";
/// The list of the cook that was found whole (`cut_short`).
const WHOLE_FILE: &str = "ux0:data/fnv/cache/whole.txt";
/// The ESM store's saved index (rebuilt when a plugin's size or date changes).
pub const ESM_INDEX_FILE: &str = "ux0:data/fnv/cache/esm-index.bin";
/// Bytes of decompressed records the ESM store keeps between reads (LRU).
pub const RECORD_CACHE: usize = 8 * MIB as usize;
/// NVForever's NIF block layouts, shipped inside the VPK.
pub const NIF_SCHEMA_DIR: &str = "app0:schemas/nif";
/// Cells loaded around the start: 1 = 3x3 (5x5 is ~1,800 draws a frame on the PC preview).
pub const SCENE_RADIUS: i32 = 1;
/// Largest mip levels dropped from every texture (each level saves 3/4 of the VRAM).
pub const SKIP_MIPS: u32 = 2;
/// The fog that hides the distant LOD's edge (over the weather's own, `Lighting::haze`); near
/// objects stop at OBJECT_FAR.
pub const FOG_NEAR: f32 = 260000.0;
pub const FOG_FAR: f32 = 300000.0;
pub const OBJECT_FAR: f32 = 14000.0;
/// Distant LOD squares (4x4 cells each) kept around the camera: 2 = 5x5 squares, 20x20 cells;
/// past them lies the horizon (`nvv_cooked::HORIZON`).
pub const LOD_RADIUS: i32 = 2;
pub const LOD_UPLOAD_BUDGET_MS: f32 = 2.0;
/// The most of the heap that keeps what was read from the card (`nvv_cooked::keep`), and what of
/// it stays free for the game whatever is kept: a loading place takes up to 25 MiB, a busy one
/// grows by as much again. (The heap's last resort, `crate::spare`, is beside it.)
pub const KEEP_MOST: usize = 32 * MIB as usize;
pub const HEAP_RESERVE: usize = 46 * MIB as usize;
/// With less than this free, the kept files counted as free, a place is read one square at a time (`nvv_cooked::keep::short`).
pub const HEAP_SHORT: usize = 32 * MIB as usize;
/// The largest piece one read may need, a full page of a room's vertices (2.4 MiB). With none so
/// large left in the heap, what may go goes (`crate::mem::balance`).
pub const HEAP_PIECE: usize = 3 * MIB as usize;
/// What of the large pieces' own block (`crate::spare`) is not counted as free.
pub const LAST_RESORT: usize = 10 * MIB as usize;
/// The decoded sound effects held even where the heap is short.
pub const SOUNDS_LEAST: usize = 4 * MIB as usize;
/// Main-thread time per frame for uploads while a loading screen is up: the rest of the frame
/// only draws that.
pub const LOADING_UPLOAD_BUDGET_MS: f32 = 22.0;
/// Doors this near have the place behind them read ahead (units; a running player does 400 a
/// second).
pub const DOOR_AHEAD: f32 = 1500.0;
/// How many samples a pixel's edges get, instead of the setting's pass (Smooth Edges): 2 or 4,
/// none by default. Measured on the real Vita at Goodsprings (2026-12-16): 2x held the GPU wait at 17 ms a
/// frame, none at 9 ms (19 -> 22 fps); that was before the parameter buffer grew to 24 MiB
/// (2026-12-24), so to be measured again. 2x takes 2.6 MiB more for the picture's depth. The user's earlier port drew without it too (vita/nvv-game/native/
/// nvv_render.c, `multisampleMode` SCE_GXM_MULTISAMPLE_NONE).
pub const ANTIALIAS_FILE: &str = "ux0:data/fnv/antialias.txt";
/// The size the world is drawn at, which the Vita's display scales to its 960x544 panel:
/// 960 by default, 720 or 640 to reduce fill cost. Same modes as the user's
/// vita/nvv-game/native/nvv_render.c nvv_render_set_resolution. On this renderer
/// Goodsprings runs B/B2 held 30 fps at both 720 and 960 without MSAA.
pub const RESOLUTION_FILE: &str = "ux0:data/fnv/resolution.txt";
/// The cook of a cooker before 0.9.2, whose folder `fnv` had it one folder further in.
const OLD_COOKED_DIR: &str = "ux0:data/fnv/cooked";
/// The mods, as `nvv-cooker` makes them: a folder each, `mods/<name>`, and `mods/All together`.
pub const MODS_DIR: &str = "ux0:data/fnv/mods";
/// The saves played with each: `mod-saves/<name>/saves`, apart from the mods so that taking one off the card or
/// copying a new version of it leaves them.
pub const MOD_SAVES_DIR: &str = "ux0:data/fnv/mod-saves";
const OLD_PROFILES_DIR: &str = "ux0:data/fnv/profiles";
/// The original game's saves (`.fos`, with their `.nvse` co-saves) put here from the PC are
/// offered by the main menu's IMPORT; they are only read.
pub const IMPORT_DIR: &str = "ux0:data/fnv/import";
/// The mod played: its folder's name on the first line; none (or one no longer on the card)
/// is the plain game.
pub const PROFILE_FILE: &str = "ux0:data/fnv/playing-mod.txt";

/// The profile played, and the one chosen that cannot be, with why.
#[derive(Default)]
struct Played {
    profile: Option<String>,
    refused: Option<(String, &'static str)>,
}

/// Whether a cooked folder has the game's records, without which no game begins.
fn has_game(dir: &std::path::Path) -> bool {
    dir.join("game.snap").is_file()
}

/// Whether a cooked folder holds a whole cook (its game data).
fn is_cook(dir: &std::path::Path) -> bool {
    has_game(dir) || dir.join("cells").is_dir()
}

/// Whether the cooked folder of a mod profile can be played over the plain game's in `base`: a
/// layer made over that very cook (`nvv_cooked::files`), or a whole cook of its own. If not, why,
/// for the player.
fn startable(cooked: &std::path::Path, base: &std::path::Path) -> Result<(), &'static str> {
    use nvv_cooked::files::Refused;
    match nvv_cooked::files::check(cooked, base) {
        Ok(true) if is_cook(base) => Ok(()),
        Ok(true) => Err(Refused::OtherBase.text()),
        Ok(false) if is_cook(cooked) => Ok(()),
        Ok(false) => Err(Refused::Damaged.text()),
        Err(r) => Err(r.text()),
    }
}

/// Where the plain game's cooked files lie: in the folder `fnv` itself, which the cooker makes and the player copies
/// as it is. The game's own files (saves, settings, mods) are beside them (`nvv_cooked::datapack::OWN`). A mod is a
/// layer over it, or a whole cook of its own (see [`cooked_dir`]).
pub fn base_cooked_dir() -> &'static str {
    static DIR: std::sync::OnceLock<&str> = std::sync::OnceLock::new();
    DIR.get_or_init(|| base_in(DATA_DIR, OLD_COOKED_DIR))
}

fn base_in<'a>(dir: &'a str, old: &'a str) -> &'a str {
    if !is_cook(dir.as_ref()) && is_cook(old.as_ref()) { old } else { dir }
}

/// Where the folder `fnv` ends up by mistake: dragged into the one that was there, or to the card's root.
const ELSEWHERE: [&str; 4] = ["ux0:data/fnv/fnv", OLD_COOKED_DIR, "ux0:fnv", "ux0:data/cooked"];

/// Puts the game's folder in its place if it was copied to another. Before anything is read.
pub fn settle() {
    match nvv_cooked::whole::gather(DATA_DIR.as_ref(), &ELSEWHERE.map(std::path::Path::new)) {
        Ok(true) => crate::info!("The game's folder was moved to {DATA_DIR}"),
        Ok(false) => {}
        Err(e) => crate::error!("The game's folder could not be moved to {DATA_DIR}: {e}"),
    }
}

/// Whether the copy of the plain game on the card was cut short. Looked for once a cook, not at every start.
pub fn cut_short() -> bool {
    let (dir, seen) = (std::path::Path::new(base_cooked_dir()), std::path::Path::new(WHOLE_FILE));
    // Without it nothing can be played, whatever else is there (the list may be missing too). A mod that is a whole
    // cook has its own.
    if !has_game(dir) && !has_game(std::path::Path::new(cooked_dir())) {
        crate::error!("The game's folder is not complete: game.snap");
        return true;
    }
    let Ok(list) = std::fs::read(dir.join(nvv_cooked::whole::FILE)) else { return false };
    if std::fs::read(seen).is_ok_and(|s| s == list) {
        return false;
    }
    if let Some(f) = nvv_cooked::whole::missing(dir) {
        crate::error!("The game's folder is not complete: {f}");
        return true;
    }
    let _ = std::fs::create_dir_all(seen.parent().unwrap_or(dir)).and_then(|()| std::fs::write(seen, list));
    false
}

/// A profile's folder name: one folder, not a path.
fn is_profile_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\', ':'])
}

/// What is played this run, found once. A profile that is a layer is set for every reader of
/// cooked files here (`nvv_cooked::files::set`): each asks [`cooked_dir`] for the folder first.
fn played() -> &'static Played {
    static PLAYED: std::sync::OnceLock<Played> = std::sync::OnceLock::new();
    PLAYED.get_or_init(|| {
        let text = std::fs::read_to_string(PROFILE_FILE).unwrap_or_default();
        let name = text.lines().next().unwrap_or_default().trim();
        // The plain game's single files lie in one pack.
        nvv_cooked::datapack::mount(std::path::Path::new(base_cooked_dir()));
        if !is_profile_name(name) {
            return Played::default();
        }
        let (cooked, base) = (std::path::Path::new(MODS_DIR).join(name), std::path::Path::new(base_cooked_dir()));
        if !cooked.is_dir() {
            // No longer on the card.
            return Played::default();
        }
        nvv_cooked::datapack::mount(&cooked);
        let why = match startable(&cooked, base) {
            Ok(()) => match nvv_cooked::files::Layer::open(&cooked, base) {
                Ok(layer) => {
                    if let Some(l) = layer {
                        nvv_cooked::files::set(l);
                    }
                    return Played { profile: Some(name.to_string()), refused: None };
                }
                Err(r) => r.text(),
            },
            Err(why) => why,
        };
        Played { profile: None, refused: Some((name.to_string(), why)) }
    })
}

/// The mod profile played this run (read once from [`PROFILE_FILE`]), None for the plain game.
pub fn active_profile() -> Option<&'static str> {
    played().profile.as_deref()
}

/// The mod profile that was chosen but cannot be played (the plain game is, instead), and why.
pub fn refused_profile() -> Option<(&'static str, &'static str)> {
    played().refused.as_ref().map(|(name, why)| (name.as_str(), *why))
}

/// The cooked data played this run: the active mod profile's, else the plain game's.
pub fn cooked_dir() -> &'static str {
    static DIR: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    DIR.get_or_init(|| match active_profile() {
        Some(p) => format!("{MODS_DIR}/{p}"),
        None => base_cooked_dir().to_string(),
    })
}

/// Where this run's saves (and the restart marker) live: a profile's saves are its own, as
/// its plugins number the game's forms differently.
pub fn play_data_dir() -> &'static str {
    static DIR: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    DIR.get_or_init(|| match active_profile() {
        Some(p) => {
            let dir = format!("{MOD_SAVES_DIR}/{p}");
            let _ = std::fs::create_dir_all(&dir);
            old_saves(std::path::Path::new(OLD_PROFILES_DIR), p, std::path::Path::new(&dir));
            dir
        }
        None => DATA_DIR.to_string(),
    })
}

/// Before 2026-12-26 a mod and its saves lay together in `profiles/<name>`: the saves come along, once.
fn old_saves(old: &std::path::Path, name: &str, dir: &std::path::Path) {
    let (from, to) = (old.join(name).join("saves"), dir.join("saves"));
    if !to.exists() {
        let _ = std::fs::rename(from, to);
    }
}

/// A mod profile on the card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    /// Its folder in [`MODS_DIR`], and the name shown.
    pub folder: String,
    pub name: String,
    /// The mods in it, in their order, and its size on the card (0: not known).
    pub mods: Vec<String>,
    pub size: u64,
    /// Why it cannot be played, for the player.
    pub why_not: Option<&'static str>,
}

/// What a folder in `mods` is that no cooker finished: a mod as downloaded, or half a copy.
const NOT_COOKED: &str = "This folder is not a cooked mod, or its copy was cut short. Cook the mod on the PC and copy its folder again.";

/// The mods on the card, by name, all of them together last. Looked for once a run.
pub fn list_profiles() -> &'static [Profile] {
    static LIST: std::sync::OnceLock<Vec<Profile>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| profiles_in(std::path::Path::new(MODS_DIR), std::path::Path::new(base_cooked_dir())))
}

fn profiles_in(dir: &std::path::Path, base: &std::path::Path) -> Vec<Profile> {
    use nvv_cooked::files::Refused;
    // (Each look at the card takes some 57 ms: one a mod, and these for all.)
    let Ok(folders) = std::fs::read_dir(dir) else { return Vec::new() };
    let id = nvv_cooked::files::cook_id(base).filter(|_| is_cook(base));
    let mut out: Vec<Profile> = folders
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            // (`_work` is the cooker's own, copied along by hand.)
            let folder = e.file_name().to_str().filter(|n| is_profile_name(n) && !n.starts_with(['_', '.']))?.to_string();
            let (about, why_not) = match nvv_cooked::files::about(&e.path(), id.as_deref()) {
                Some((a, fits)) => (a, (!fits).then(|| Refused::OtherBase.text())),
                None => (Default::default(), (!is_cook(&e.path())).then_some(NOT_COOKED)),
            };
            let name = if about.name.is_empty() { folder.clone() } else { about.name };
            Some(Profile { name, folder, mods: about.mods, size: about.size, why_not })
        })
        .collect();
    out.sort_by_key(|p| (p.mods.len() > 1 && p.folder == "All together", p.name.to_lowercase(), p.folder.clone()));
    out
}

/// Keeps `profile` (None: the plain game) for the next start.
pub fn choose_profile(profile: Option<&str>) -> std::io::Result<()> {
    match profile {
        Some(p) => std::fs::write(PROFILE_FILE, format!("{p}\n")),
        None => match std::fs::remove_file(PROFILE_FILE) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
    }
}
/// The shadows of people and creatures (`nvv_render::shadows`).
pub const ACTOR_SHADOWS: bool = true;
/// Main-thread time per frame for streamed cells' GPU uploads.
pub const UPLOAD_BUDGET_MS: f32 = 4.0;

/// The same in play, from what the frame has left: `spent` ms so far, and `rest` ms the
/// last frames took from here to their end. A crowded frame uploads less (never under half
/// the plain budget, so that cells keep coming), a light one more, so they come sooner.
pub fn upload_budget(spent: f32, rest: f32) -> f32 {
    /// For the flip and what differs from frame to frame.
    const KEPT: f32 = 4.0;
    (FRAME_BUDGET_MS - KEPT - spent - rest).clamp(UPLOAD_BUDGET_MS * 0.5, UPLOAD_BUDGET_MS * 2.5)
}

/// Game time: the hour the session starts at, and game seconds per real second (the game's
/// default timescale, 30). Holding TRIANGLE runs the clock at FAST_HOURS_PER_SECOND.
pub const START_HOUR: f32 = 10.0;
pub const TIMESCALE: f32 = 30.0;
pub const FAST_HOURS_PER_SECOND: f32 = 1.0;

pub const STATS_EVERY_FRAMES: u32 = 60; // 2 s at 30 FPS
pub const MEM_REPORT_EVERY_FRAMES: u32 = 300; // 10 s

#[cfg(test)]
mod budget_tests {
    use super::*;

    #[test]
    fn saves_of_the_old_layout_come_along_once() {
        let d = std::env::temp_dir().join(format!("nvv-old-saves-{}", std::process::id()));
        let (old, new) = (d.join("profiles"), d.join("mod-saves/Guns"));
        std::fs::create_dir_all(old.join("Guns/saves")).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(old.join("Guns/saves/1"), "a").unwrap();
        old_saves(&old, "Guns", &new);
        assert!(new.join("saves/1").is_file() && !old.join("Guns/saves").exists());
        std::fs::create_dir_all(old.join("Guns/saves")).unwrap();
        std::fs::write(old.join("Guns/saves/2"), "b").unwrap();
        old_saves(&old, "Guns", &new);
        assert!(!new.join("saves/2").exists() && old.join("Guns/saves/2").is_file(), "never over newer ones");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_crowded_frame_uploads_less_and_a_light_one_more() {
        assert_eq!(upload_budget(18.0, 14.0), UPLOAD_BUDGET_MS * 0.5, "over the frame: still some");
        assert_eq!(upload_budget(4.0, 5.0), UPLOAD_BUDGET_MS * 2.5);
        let b = upload_budget(12.0, 12.0);
        assert!((5.0..5.5).contains(&b), "{b}");
        assert!(12.0 + 12.0 + b < FRAME_BUDGET_MS, "it ends within the frame");
    }

    #[test]
    fn video_memory_is_low_only_when_known_to_be() {
        assert!(crate::mem::vram_low(1), "none left, as `report` keeps it");
        assert!(crate::mem::gpu_low(1 << 20, 60 << 20, false) && !crate::mem::gpu_low(1 << 20, 60 << 20, true) && crate::mem::gpu_low(1 << 20, 10 << 20, true));
        assert!(!crate::mem::vram_low(0) && crate::mem::vram_low(9 << 20) && !crate::mem::vram_low(10 << 20));
        // Counted now and then only: what came in since is taken off.
        let mut room = crate::mem::GpuRoom::default();
        assert!(!room.little(0, 5 << 20), "not counted yet");
        assert!(!room.little(20 << 20, 60 << 20) && !room.little(20 << 20, 69 << 20) && room.little(20 << 20, 71 << 20));
        assert!(!room.little(21 << 20, 71 << 20), "counted again");
        room.none_left();
        assert!(room.little(21 << 20, 71 << 20) && !room.little(22 << 20, 71 << 20));
    }
}

#[cfg(test)]
mod profile_tests {
    use super::*;

    #[test]
    fn the_game_lies_in_the_folder_itself_or_one_further_in() {
        let d = std::env::temp_dir().join(format!("nvv_base_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (new, old) = (d.to_str().unwrap(), format!("{}/cooked", d.display()));
        std::fs::create_dir_all(&old).unwrap();
        assert_eq!(base_in(new, &old), new, "neither: the words on the screen name the folder itself");
        std::fs::write(d.join("cooked/game.snap"), "").unwrap();
        assert_eq!(base_in(new, &old), old);
        std::fs::write(d.join("game.snap"), "").unwrap();
        assert_eq!(base_in(new, &old), new);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn each_mod_has_its_folder_and_says_whether_it_can_start() {
        let d = std::env::temp_dir().join(format!("nvv_mods_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let put = |rel: &str, text: &str| {
            let p = d.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        put("cooked/game.snap", "x");
        put("cooked/cook-id.txt", "ab12\n");
        put("mods/All together/layer.txt", "NVL1\nbase ab12\nname Big Guns + Red\nmod Big Guns\nmod Red\nsize 30\n");
        put("mods/Big Guns/layer.txt", "NVL1\r\nbase ab12\r\nname Big Guns\r\nmod Big Guns\r\nsize 20\r\n");
        put("mods/Red/layer.txt", "NVL1\nbase 9999\nname Red\nmod Red\n");
        put("mods/Whole/game.snap", "y");
        put("mods/As downloaded/textures/a.dds", "");
        put("mods/_work/Big Guns/stamp.txt", "");
        put("mods/readme.txt", "");
        let l = profiles_in(&d.join("mods"), &d.join("cooked"));
        let seen: Vec<(&str, &str, usize, u64, bool)> = l.iter().map(|p| (p.folder.as_str(), p.name.as_str(), p.mods.len(), p.size, p.why_not.is_none())).collect();
        assert_eq!(
            seen,
            [("As downloaded", "As downloaded", 0, 0, false), ("Big Guns", "Big Guns", 1, 20, true), ("Red", "Red", 1, 0, false), ("Whole", "Whole", 0, 0, true), ("All together", "Big Guns + Red", 2, 30, true)]
        );
        assert!(l[2].why_not.unwrap().contains("Cook the mods again") && l[0].why_not == Some(NOT_COOKED), "in words the player can act on");
        // Without the plain game's id no layer starts; a whole cook does.
        std::fs::remove_file(d.join("cooked/cook-id.txt")).unwrap();
        let l = profiles_in(&d.join("mods"), &d.join("cooked"));
        assert_eq!(l.iter().map(|p| p.why_not.is_none()).collect::<Vec<_>>(), [false, false, false, true, false]);
        std::fs::remove_dir_all(&d).unwrap();
    }
}

/// Every reader of cooked files goes through `nvv_cooked::files`, or a mod's file is not seen.
#[cfg(test)]
mod reader_tests {
    /// How many times a file asks the card itself, outside of its tests: for saves, settings and
    /// the PC's cook, never for a cooked file. A new one belongs here only if it is none.
    const RAW: &[(&str, usize)] = &[
        ("src/blackbox.rs", 2),
        ("src/config.rs", 9), // With `cut_short`: the plain cook's list and the copy of it, whatever mod is played.
        ("src/cpu.rs", 1),
        ("src/devroute.rs", 1), // A test's route, beside the save.
        ("src/devscript.rs", 2),
        ("src/formats.rs", 2),
        ("src/gameos.rs", 4), // With `gameos.go`, a test build's own mark.
        ("src/gfx.rs", 6), // With the program's own shaders, `app0:shaders.pack` (twice): no cooked file.
        ("src/log.rs", 1),
        ("src/main.rs", 2), // With `emulator.txt`, a test build's own mark.
        ("src/storage.rs", 3),
        ("src/trophies.rs", 1),
        ("src/world.rs", 10),
        ("crates/nvv-cooked/src/datapack.rs", 27), // The pack behind the resolver: its index, its parts and what lies beside it; the rest writes it (the cooker alone).
        ("crates/nvv-cooked/src/files.rs", 15), // With `open_beside`, for the parts of the other packs.
        ("crates/nvv-cooked/src/lips.rs", 3), // `names`: nvv-lips alone.
        ("crates/nvv-cooked/src/lists.rs", 4), // The cook tools alone.
        ("crates/nvv-cooked/src/lying.rs", 10), // `cells`, `made_of`, `write`, `loose`, `known`: nvv-cook and nvv-texpak alone.
        ("crates/nvv-cooked/src/released.rs", 4), // Tests alone (lib.rs says so): the samples of released formats.
        ("crates/nvv-cooked/src/small.rs", 2),
        ("crates/nvv-cooked/src/texpak.rs", 14), // With `Writer::finish`: nvv-texpak alone.
        ("crates/nvv-cooked/src/voice_times.rs", 1),
        ("crates/nvv-cooked/src/wanted.rs", 1),
        ("crates/nvv-cooked/src/whole.rs", 12), // The folder itself: in its place, and all of it there. Before any mod.
        ("crates/nvv-cooked/src/worldpak.rs", 6),
        ("crates/nvv-game/src/achievements.rs", 1),
        ("crates/nvv-game/src/save.rs", 1),
        ("crates/nvv-game/src/saves.rs", 17),
        ("crates/nvv-game/src/settings.rs", 1),
    ];
    const ASKS: [&str; 8] = ["fs::read(", "fs::read_to_string(", "fs::read_dir(", "fs::metadata(", "File::open(", ".exists()", ".is_file()", ".is_dir()"];

    fn raw(text: &str) -> usize {
        let mut n = 0;
        let mut lines = text.lines();
        while let Some(l) = lines.next() {
            if l == "#[cfg(test)]" || l == "#[test]" {
                // To the end of the item.
                let mut first = true;
                for l in lines.by_ref() {
                    if l == "}" || (first && !l.starts_with('#') && (l.ends_with(';') || l.ends_with('}'))) {
                        break;
                    }
                    first &= l.starts_with('#');
                }
            } else if !l.trim_start().starts_with("//") {
                n += ASKS.iter().map(|a| l.matches(a).count()).sum::<usize>();
            }
        }
        n
    }

    #[test]
    fn no_reader_of_cooked_files_goes_past_the_resolver() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut wrong = Vec::new();
        for dir in ["src", "crates/nvv-audio/src", "crates/nvv-cooked/src", "crates/nvv-game/src", "crates/nvv-phys/src", "crates/nvv-ragdoll/src", "crates/nvv-render/src"] {
            for e in std::fs::read_dir(root.join(dir)).unwrap() {
                let name = format!("{dir}/{}", e.unwrap().file_name().to_string_lossy());
                if !name.ends_with(".rs") {
                    continue;
                }
                let n = raw(&std::fs::read_to_string(root.join(&name)).unwrap());
                let allowed = RAW.iter().find(|r| r.0 == name).map_or(0, |r| r.1);
                if n > allowed {
                    wrong.push(format!("{name}: {n}, not {allowed}"));
                }
            }
        }
        assert!(wrong.is_empty(), "read cooked files with nvv_cooked::files: {wrong:?}");
    }
}
