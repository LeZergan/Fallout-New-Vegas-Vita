//! nvv-cooker: makes the PS Vita data from your own copy of Fallout: New Vegas (Steam, GOG or
//! Epic), and from your mods.
//!
//! The simple way: double-click it. It finds the game, cooks it, cooks what lies in the `mods`
//! folder next to it, and copies both to the Vita if one is connected through VitaShell's USB.
//! Run it again whenever you like: only what changed is done.
//!
//! Mods: put them in the `mods` folder as you downloaded them (.zip, .7z, .rar, a folder, or an
//! .esp, .esm or .bsa on its own); `order.txt` there has their order, the last one winning, and a
//! `-` before a name leaves that mod out. Or drop mods onto the cooker's icon: those make a set of
//! their own. A mod with an installer gets what it recommends, and its choices are written beside it
//! (`<mod>.choices.txt`) to be changed. Mods already in the game's Data folder: `--installed`.
//! The game is cooked into the folder `fnv`, each mod by itself into a folder of its name in `fnv/mods`: `fnv` is
//! copied to the Vita as it is (`ux0:data/fnv`). With several mods there is one more folder, `All together`. The Vita picks one in its MODS screen; the plain game stays as it is, and mods take only the room of what they change.
//! Data, textures, models, sounds and quests work; script extenders (NVSE, JIP) and ENB cannot.
//!
//! Usage: nvv-cooker [mods or the game's folder ...] [options]
//!   --game <folder>       the game's folder, or any folder it lies in, if it is not found (remembered)
//!   --unpack-game         a copy that is still in its .zip files, or in a .7z or .rar: unpack it, without asking
//!   --out <folder>        where the plain game's data goes (else `fnv` next to the cooker)
//!   --mods-folder <dir>   another mods folder
//!   --installed           cook the mods that are in the game's own Data folder
//!   --mods <a.esp,b.esm>  only those of them
//!   --no-mods             the plain game alone
//!   --mods-only           the mods alone: the game's own cook is neither changed nor copied
//!   --base <folder>       with --mods-only: the game's data they go over, when it is not on the PC any more (else that
//!                         of the Vita connected)
//!   --new-game            a finished cook of another copy of the game may be replaced (never done unasked)
//!   --update-game         also what this cooker can add to a cook an older one made (its mods are cooked again)
//!   --copy | --card <X:> | --no-copy   copy to the Vita without asking, to that drive, or never
//!   --code-page <1252|1251|1250|936>   the language of the text, if it is guessed wrongly
//!   --for <gameos|clean>  gameos: with the sharper textures GameOS has the memory for (some 450 MB); clean: the
//!                         game alone, no additions, and those of an earlier cook are taken away. Else clean
//!   --jobs <n>            steps side by side (else as many as the PC's memory allows)
//!   --verbose             everything the tools say, on the screen too (it is in cook-log.txt)
//!   --ui, --look          for the window over it (`nvv-cooker-ui`)
//!   --list, --only <step>, --from <step>, --steps <file>   for work on the cooker itself
//!
//! Which copy of the game: any for the PC, of any shop and language, with or without add-ons, wherever it lies; also
//! one whose archives were taken apart. Named by its folder, one above it, a file in it or a shortcut to it. It needs
//! FalloutNV.esm and the archives of its models and textures. What else is missing or damaged is named and done
//! without: an add-on, sounds, voices. A step that fails is left out where the game can be played without it, and
//! --update-game tries it again.
//!
//! Translations: a Russian copy's language plugins (`<master>_lang.esp`) are loaded after the
//! masters, and the text's code page is read from the plugins (Russian, Polish, Czech, Chinese; the
//! Western languages need none). A translation made as a mod sets the code page of its set of mods. Where
//! the shop installed the game once a language, the English one is cooked unless `--game` names another. A Chinese text has its characters
//! drawn from a font of this PC (`NVV_CJK_FONT` names another).
//!
//! Nothing of the game is in the port or in this program: what it writes comes from the copy it is
//! pointed at, for that player's own use. The game's folder is only read.

pub use nvv_cook::blocks::{for_meshes, Blocks};

mod achievements;
mod check;
mod find;
mod folder;
mod fomod;
mod inside;
mod kitchen;
mod layer;
mod logic;
mod mods;
mod parts;
mod report;
mod speed;
mod unzip;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

/// Whether `p` is the game, its folder or a file of it (what is dropped on the window is that or a mod).
pub use find::is_game;
/// A mod's name as the window shows it, the installer's choices beside it, and the folder for all mods together.
pub use mods::{choices_file, shown_name, TOGETHER};

/// A copy of the game: its Data folder, and how many of the add-ons it has, of how many.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameCopy {
    pub data: PathBuf,
    pub addons: usize,
    pub of: usize,
}

fn game_copy(data: PathBuf) -> GameCopy {
    GameCopy { addons: LOAD_ORDER.iter().skip(1).filter(|p| data.join(p).is_file()).count(), of: LOAD_ORDER.len() - 1, data }
}

/// Every copy of the game found on this PC, the one with the most add-ons first. Takes a moment: for a thread.
pub fn copies() -> Vec<GameCopy> {
    let mut all: Vec<GameCopy> = find::games().into_iter().map(game_copy).collect();
    all.sort_by_key(|c| std::cmp::Reverse(c.addons));
    all
}

/// The copy the player chose before, when it is still there.
pub fn chosen_before(here: &Path, settings: &Path) -> Option<GameCopy> {
    chosen(here, settings).map(game_copy)
}

/// The file that remembers the player's choice of the game.
const CHOSEN: &str = "game-folder.txt";

fn chosen(here: &Path, settings: &Path) -> Option<PathBuf> {
    // (Beside the program: where a cooker before 0.9.2 kept it.)
    let text = std::fs::read_to_string(settings.join(CHOSEN)).or_else(|_| std::fs::read_to_string(here.join(CHOSEN))).ok()?;
    find::data_dir(Path::new(text.trim()))
}
pub use inside::{licence, run as run_tool};

/// The steps, built in (`--steps` reads another list).
const STEPS: &str = include_str!("steps.txt");

/// The plugins the port plays, in their load order: the game, its add-ons, the packs. Only
/// `FalloutNV.esm` is required; the others are used when the copy has them.
const LOAD_ORDER: [&str; 10] = [
    "FalloutNV.esm",
    "DeadMoney.esm",
    "HonestHearts.esm",
    "OldWorldBlues.esm",
    "LonesomeRoad.esm",
    "GunRunnersArsenal.esm",
    "ClassicPack.esm",
    "MercenaryPack.esm",
    "TribalPack.esm",
    "CaravanPack.esm",
];

struct Step {
    name: String,
    tool: String,
    args: Vec<String>,
    optional: bool,
    /// Which making of its files this is: a mark of an older one is as good as none ([`made`]).
    rev: u32,
    /// The steps it waits for (their places in the list).
    after: Vec<usize>,
}

/// An older, completed weapons step already wrote the meshes, clips and ammo
/// records. On a normal resume only fill in the missing AMEF table.
fn resume_weapons(s: &mut Step, done: bool, ammo: bool, effects: bool) -> bool {
    if done && ammo && !effects && s.name == "weapons" && s.tool == "nvv-actors" {
        if let Some(flag) = s.args.iter_mut().find(|a| a.as_str() == "--weapons") {
            *flag = "--ammo-effects".to_string();
            return true;
        }
    }
    false
}

fn full_weapons(s: &Step) -> bool {
    s.name == "weapons" && s.tool == "nvv-actors" && s.args.iter().any(|a| a == "--weapons")
}

// Old done markers contain only elapsed time, including on cooks that
// predate animated weapons. Check the actual indexed definitions. Stop
// at the first moving model, without relying on any particular weapon.
fn has_weapon_motion(out: &Path) -> bool {
    use std::io::Read;
    // (A finished cook has them in its pack: `data/`.)
    let pack = nvv_cooked::datapack::DataPack::open(out);
    let read = |name: &str| -> Option<String> {
        let rel = format!("weapon/{name}");
        let mut text = String::new();
        match std::fs::File::open(out.join(&rel)) {
            Ok(f) => f.take(1024 * 1024).read_to_string(&mut text).map(|_| text).ok(),
            Err(_) => pack.as_ref().and_then(|p| String::from_utf8(p.read(p.find(&rel)?).ok()?).ok()),
        }
    };
    let Some(list) = read("list.txt") else { return false };
    list.lines().take(4096).any(|line| {
        let Some((id, _)) = line.split_once(' ') else { return false };
        if id.len() != 8 || !id.bytes().all(|b| b.is_ascii_hexdigit()) { return false; }
        read(&format!("{id}.txt")).is_some_and(|text| {
            // The parts of a shot (bolt, pump, lever): data cooked before 2026-12-24 has a
            // reload's alone.
            let shots: Vec<&str> = text.lines().filter_map(|l| l.strip_prefix("fp_attack ")).collect();
            text.lines().filter_map(|l| l.strip_prefix("fp_parts_")?.split_once(' ')).any(|(key, file)| {
                file.ends_with(".nvk") && shots.iter().any(|clip| key.strip_suffix(clip).is_some_and(|k| k.ends_with('_')))
            })
        })
    })
}

/// The revision a finished step left in its mark; None: it is not done. (Marks held only the time before there were
/// revisions: those are of the first.)
fn made(marker: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(marker).ok()?;
    Some(text.lines().find_map(|l| l.strip_prefix("rev ")?.trim().parse().ok()).unwrap_or(1))
}

/// What a finished step leaves.
fn mark(s: &Step, secs: f32) -> String {
    format!("{secs:.0} s\nrev {}\n", s.rev)
}

/// Whether `s` is done in the cook whose marks are in `done`, by this cooker's making of it or a later one's.
fn is_done(s: &Step, done: &Path) -> bool {
    made(&done.join(&s.name)).is_some_and(|r| r >= s.rev)
}

fn schedule(steps: &mut [Step], out: &Path, done_dir: &Path, only: Option<&str>, from: Option<&str>)
    -> std::io::Result<(Vec<State>, bool)> {
    let first = from.and_then(|f| steps.iter().position(|s| s.name == f)).unwrap_or(0);
    let mut state: Vec<State> = Vec::new();
    let count = steps.len();
    let pack = nvv_cooked::datapack::DataPack::open(out);
    let there = |rel: &str| out.join(rel).is_file() || pack.as_ref().is_some_and(|p| p.find(rel).is_some());
    for (k, s) in steps.iter_mut().enumerate() {
        let marker = done_dir.join(&s.name);
        let repair = only.is_none() && from.is_none() && full_weapons(s) && marker.is_file()
            && (!has_weapon_motion(out) || !there("combat/ammo.jsonl")
                || resume_weapons(s, true, true, there("combat/ammo_effects.jsonl")));
        // `--from`: that step and those after it run again, done or not.
        let run = match only {
            Some(o) => s.name == o,
            None => k >= first && (from.is_some() || !is_done(s, done_dir) || repair),
        };
        state.push(if run { State::Waiting } else { State::Done });
    }
    // Packed actor files take precedence over loose files. Invalidate the
    // old pack before the weapons worker starts, even on an interrupted cook.
    // (Of the other steps, what one leaves behind is packed and its lists are joined by the packing too.)
    // Not after the weapons' small repair, which leaves one list.
    let own = |s: &Step| ["texpak", "close", "finer", "pictures", "weapons"].contains(&s.name.as_str());
    let repack = steps.iter().zip(&state).any(|(s, st)| *st == State::Waiting && (full_weapons(s) || only.is_none() && !own(s)))
        || only.is_none() && check::left_beside(out);
    let mut deferred_pack = false;
    for (k, s) in steps.iter().enumerate() {
        // The larger textures go with the packed ones.
        let stale_pack = repack && (s.name == "texpak" || (s.name == "close" || s.name == "finer") && only.is_none());
        if stale_pack {
            if only.is_none() {
                state[k] = State::Waiting;
            } else {
                deferred_pack = true;
            }
        }
        if state[k] == State::Waiting || stale_pack {
            match std::fs::remove_file(done_dir.join(&s.name)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        } else if only.is_none() && k >= first {
            println!("[{}/{}] {}: done before", k + 1, count, s.name);
        }
    }
    Ok((state, deferred_pack))
}

/// The list's steps, or what is wrong with it.
fn parse_steps(text: &str) -> Result<Vec<Step>, String> {
    let mut steps: Vec<Step> = Vec::new();
    // The last step without brackets: the next such step waits for it.
    let mut last: Option<usize> = None;
    for l in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let mut words = l.split_whitespace();
        let first = words.next().unwrap_or_default();
        let (optional, first) = first.strip_prefix('?').map_or((false, first), |n| (true, n));
        let (first, list) = first.split_once('[').map_or((first, None), |(n, l)| (n, Some(l)));
        let (first, rev) = match first.split_once(':') {
            None => (first, 1),
            Some((n, r)) => (n, r.parse().ok().filter(|r| *r > 0).ok_or_else(|| format!("step {n}: \"{r}\" is no revision"))?),
        };
        let (name, after) = match list.map(|l| (first, l)) {
            None => {
                let after = last.into_iter().collect();
                last = Some(steps.len());
                (first, after)
            }
            Some((name, list)) => {
                let list = list.strip_suffix(']').ok_or_else(|| format!("step {first}: no closing bracket"))?;
                let after = if list == "*" {
                    (0..steps.len()).collect()
                } else {
                    let place = |n: &str| steps.iter().position(|s| s.name == n).ok_or_else(|| format!("step {name} waits for {n}, which is not above it"));
                    list.split('+').map(place).collect::<Result<_, _>>()?
                };
                (name, after)
            }
        };
        let tool = words.next().ok_or_else(|| format!("step {name} names no tool"))?.to_string();
        steps.push(Step { name: name.to_string(), tool, args: words.map(str::to_string).collect(), optional, rev, after });
    }
    Ok(steps)
}

/// The options that take a value.
const VALUED: [&str; 13] = ["--base", "--for", "--pack-to", "--steps", "--game", "--out", "--from", "--only", "--mods", "--mods-folder", "--code-page", "--jobs", "--card"];

/// The Data folder of the game named by `p`. Where a part of it is still packed in the .zip files it was downloaded
/// in, that is unpacked first when `unpack` says so, or the player does.
fn the_game(p: &Path, unpack: bool) -> Result<PathBuf, String> {
    // A packed file of the whole game is that game, whatever other copy lies near it.
    let packed = parts::in_it(p).filter(|r| r.lacking().is_empty());
    let there = match &packed {
        Some(r) => r.is_empty().then(|| find::data_dir(&r.data)).flatten(),
        None => find::data_dir(p),
    };
    if let Some(d) = there {
        // It can be cooked, but some of it may be packed still (its sounds, an add-on).
        if let Some(rest) = more_of_it(&d) {
            println!("Some of this copy is still packed: {:.1} GB in {}", rest.bytes() as f64 / 1e9, names(&rest.zips));
            if unpack || !report::on() && yes(&format!("Unpack that into {}?", rest.data.display())) {
                rest.unpack(|i, n, f| println!("Unpacking the game, {i} of {n}: {f}"))?;
            }
        }
        return Ok(d);
    }
    if !p.exists() {
        return Err(format!("{} is not there.", p.display()));
    }
    let some = find::some_of_it(p);
    let Some(rest) = packed.filter(|r| !r.is_empty()).or_else(|| parts::rest(p)) else {
        return Err(match some {
            Some(d) => check::game(&d, &[]).err().unwrap_or_else(|| format!("The game in {} is not whole.", d.display())),
            None => find::hint(p).map_or_else(|| format!("Fallout: New Vegas is not in {} nor in the folders under it (there is no FalloutNV.esm).", p.display()), str::to_string),
        });
    };
    let gb = format!("{:.1} GB", rest.bytes() as f64 / 1e9);
    let lacks = rest.lacking();
    if !lacks.is_empty() {
        return Err(format!("This copy of the game was downloaded in parts, and one is missing: {} is neither unpacked nor in the .zip files beside it. Download the missing part, then try again.", lacks.join(" and ")));
    }
    println!("The game is not all unpacked: {gb} of it are still in {}", names(&rest.zips));
    report::tell("parts", &[&p.to_string_lossy(), &rest.zips.len().to_string(), &rest.bytes().to_string()]);
    if !unpack && (report::on() || !yes(&format!("Unpack them into {}?", rest.data.display()))) {
        return Err(format!("This copy of the game was downloaded in parts, and {gb} of it are still packed ({}). Let the cooker unpack that (--unpack-game), or unpack it all into the same folder.", names(&rest.zips)));
    }
    rest.unpack(|i, n, f| println!("Unpacking the game, {i} of {n}: {f}"))?;
    find::data_dir(&rest.data).ok_or_else(|| format!("The game in {} is still not whole.", rest.data.display()))
}

fn names(files: &[PathBuf]) -> String {
    files.iter().filter_map(|z| Some(z.file_name()?.to_string_lossy().into_owned())).collect::<Vec<_>>().join(", ")
}

/// What the game in `data` lacks and is packed in files beside it. (Without a lack nothing is looked for.)
fn more_of_it(data: &Path) -> Option<parts::Rest> {
    let base: Vec<&str> = LOAD_ORDER.iter().copied().filter(|p| data.join(p).is_file()).collect();
    let lacks = check::game(data, &base).ok()?;
    let gone = lacks.missing.iter().map(String::as_str).chain(lacks.add_ons.iter().map(String::as_str)).chain(LOAD_ORDER.iter().copied().filter(|p| !base.contains(p)));
    let gone: Vec<String> = gone.flat_map(|n| [n.to_string(), n.replace(".esm", " - Main.bsa")]).collect();
    if gone.is_empty() { None } else { parts::more(data, &gone) }
}

/// What was dropped on the cooker's icon or named without an option.
fn dropped(args: &[String]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut words = args.iter();
    while let Some(a) = words.next() {
        if VALUED.contains(&a.as_str()) {
            words.next();
        } else if !a.starts_with("--") {
            out.push(PathBuf::from(a));
        }
    }
    out
}

/// `command` without a console window of its own.
fn quiet(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(command, 0x0800_0000); // CREATE_NO_WINDOW
    command
}

/// Where the cooker keeps what it remembers: the player's own folder for programs' data, so that nothing lies beside
/// the program but the folder it makes.
pub fn settings_dir() -> PathBuf {
    let dir = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Fallout New Vegas Cooker"));
    dir.filter(|d| std::fs::create_dir_all(d).is_ok()).unwrap_or_else(own_folder)
}

/// Where the program makes its folders: beside itself; where that is not kept or not to be written (started from
/// inside a .zip, or in Program Files), in the player's own folder.
pub fn own_folder() -> PathBuf {
    let own = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."));
    let temp = |t: PathBuf| own.starts_with(&t) || t.canonicalize().is_ok_and(|t| own.canonicalize().is_ok_and(|o| o.starts_with(t)));
    let probe = own.join(format!(".cooker-{}.tmp", std::process::id()));
    if !temp(std::env::temp_dir()) && std::fs::write(&probe, "").is_ok() {
        let _ = std::fs::remove_file(probe);
        return own;
    }
    let Some(home) = std::env::var_os("USERPROFILE") else { return own };
    let home = PathBuf::from(home).join("Fallout New Vegas Cooker");
    if std::fs::create_dir_all(&home).is_ok() { home } else { own }
}

/// The cooker without its window; as one of its tools when it is started so.
pub fn main() {
    if inside::run() {
        return;
    }
    // (`--cook`: the word by which the program with a window is told to be this.)
    let args: Vec<String> = std::env::args().skip(1).filter(|a| a != "--cook").collect();
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let has = |name: &str| args.iter().any(|a| a == name);
    let steps_text = match opt("--steps") {
        Some(p) => std::fs::read_to_string(&p).unwrap_or_else(|e| fail(&format!("cannot read {p}: {e}"))),
        None => STEPS.to_string(),
    };
    let steps = parse_steps(&steps_text).unwrap_or_else(|e| fail(&e));
    if has("--list") {
        for s in &steps {
            println!("{}{:12} {} {}", if s.optional { "?" } else { " " }, s.name, s.tool, s.args.join(" "));
        }
        return;
    }
    if has("--help") || has("-h") {
        println!("{}", include_str!("lib.rs").lines().take_while(|l| l.starts_with("//!")).map(|l| l.trim_start_matches("//!").trim_start_matches(' ')).collect::<Vec<_>>().join("\n"));
        return;
    }
    if let Some(a) = args.iter().find(|a| a.starts_with("--") && !VALUED.contains(&a.as_str()) && !["--installed", "--no-mods", "--copy", "--no-copy", "--verbose", "--ui", "--look", "--pack", "--mods-only", "--update-game", "--new-game", "--unpack-game"].contains(&a.as_str())) {
        fail(&format!("{a}: no such option (nvv-cooker --help shows them)"));
    }
    if has("--pack") {
        return pack(opt("--out").as_deref().map(Path::new).unwrap_or_else(|| fail("--pack: which folder? (--out <cooked folder>)")), opt("--pack-to").as_deref().map(Path::new));
    }
    if has("--ui") {
        report::turn_on();
    }
    speed::own();
    println!("Fallout: New Vegas Cooker {}", env!("CARGO_PKG_VERSION"));
    println!("It makes the Vita's data from your own copy of Fallout: New Vegas. The game's folder is only read.\n");
    let (here, settings) = (own_folder(), settings_dir());

    check::tools(&steps).unwrap_or_else(|e| fail(&e));

    // The game: named, dropped, named before, or where the shops put it.
    let (games, given): (Vec<PathBuf>, Vec<PathBuf>) = dropped(&args).into_iter().partition(|p| find::is_game(p));
    let kept = settings.join(CHOSEN);
    let named = opt("--game").map(PathBuf::from).or_else(|| games.into_iter().next()).map(|p| find::named(&p));
    let data = match &named {
        Some(g) => {
            let d = the_game(g, has("--unpack-game")).unwrap_or_else(|e| fail(&e));
            let _ = std::fs::write(&kept, d.to_string_lossy().as_bytes());
            d
        }
        None => chosen(&here, &settings)
            // (The window asks the player: none is looked for behind their back.)
            .or_else(|| if report::on() { None } else { find::game() })
            .unwrap_or_else(|| fail("Fallout: New Vegas was not found (Steam, GOG or Epic Games).\nDrop the game's folder onto the cooker's icon, or run: nvv-cooker --game \"C:\\...\\Fallout New Vegas\"")),
    };
    println!("Game:    {}", data.display());
    let others = find::other_languages(&data);
    if !others.is_empty() {
        println!("Other languages here (--game \"<one of these>\" cooks it instead):");
        others.iter().for_each(|o| println!("  {}", o.display()));
    }
    let there: Vec<&str> = LOAD_ORDER.iter().copied().filter(|p| data.join(p).is_file()).collect();
    let missing: Vec<&str> = LOAD_ORDER.iter().copied().filter(|p| !there.contains(p)).collect();
    // What is damaged or not there is done without, as far as there is a game left.
    let lacks = check::game(&data, &there).unwrap_or_else(|e| fail(&e));
    let base: Vec<&str> = there.iter().copied().filter(|p| !lacks.add_ons.iter().any(|a| a == p)).collect();
    // A translated copy's language plugins (a Russian copy: the text of each master in
    // `<master>_lang.esp`, fonts.md §2.1), after the masters, as NVForever loads them.
    let langs: Vec<String> = base.iter().map(|m| format!("{}_lang.esp", m.trim_end_matches(".esm"))).filter(|l| data.join(l).is_file()).collect();
    let plugins: Vec<&str> = base.iter().copied().chain(langs.iter().map(String::as_str)).collect();
    println!("Plugins: {}", plugins.join(", "));
    if !missing.is_empty() {
        println!("Not in this copy (left out): {}", missing.join(", "));
    }
    // The code page of their text, for every tool (fnv_util::text reads NVF_CODE_PAGE).
    let (page, fixed) = code_page(opt("--code-page"), &data, &plugins);
    std::env::set_var(fnv_util::text::ENV, page.number().to_string());
    if page != fnv_util::text::CodePage::Windows1252 || !langs.is_empty() {
        // A translation's fonts and files are loose in the Data folder (a Russian copy's
        // fonts, fonts.md §2.1): read over the archives, as the game does.
        std::env::set_var(fnv_vfs::layers::LOOSE_ENV, "1");
    }

    if !lacks.text().is_empty() {
        println!("Warning: {}", lacks.text());
    }
    if lacks.loose {
        println!("Its archives were taken apart: the loose files are read.");
        std::env::set_var(fnv_vfs::layers::LOOSE_ENV, "1");
    }

    report::tell("game", &[&data.to_string_lossy()]);
    report::tell("text", &[&page.number().to_string(), if langs.is_empty() { "" } else { "translated" }]);
    report::tell("lacks", &[&lacks.text()]);
    if let Some(r) = has("--look").then(|| more_of_it(&data)).flatten() {
        report::tell("parts", &[&data.to_string_lossy(), &r.zips.len().to_string(), &r.bytes().to_string()]);
    }
    report::tell("addons", &[&base.iter().filter(|p| !p.eq_ignore_ascii_case("FalloutNV.esm")).count().to_string(), &(LOAD_ORDER.len() - 1).to_string()]);

    let mods_folder = opt("--mods-folder").map_or_else(|| here.join("mods"), PathBuf::from);
    let out = opt("--out").map_or_else(|| here.join(folder::NAME), PathBuf::from);
    if folder::take_over(&out).unwrap_or_else(|e| fail(&format!("{}: the data an older cooker made could not be moved there ({e}). Close what has it open, then try again.", out.display()))) {
        println!("The data an older cooker made is in {} now.", out.display());
    }
    let k = kitchen::Kitchen {
        settings,
        schemas: out.join(layer::WORK).join("schemas"),
        mods_work: mods_folder.join(layer::WORK),
        data: data.clone(),
        steps: steps_text,
        jobs: opt("--jobs").and_then(|n| n.parse::<usize>().ok()).unwrap_or_else(speed::jobs).max(1),
        page,
        fixed,
        verbose: has("--verbose"),
        loose: std::env::var_os(fnv_vfs::layers::LOOSE_ENV).is_some_and(|v| v == "1"),
        finer: for_gameos(opt("--for").as_deref()).unwrap_or_else(|e| fail(&e)),
    };
    if has("--look") {
        // For the window: how things stand. Nothing is written but the mods folder and its list.
        make_mods_folder(&mods_folder);
        let ours = out.join(folder::MODS);
        let standing = k.standing(&out, &plugins).ok().flatten();
        let elsewhere = if standing.is_none() { base_elsewhere(&k, None, &plugins) } else { None };
        if let Some(b) = &elsewhere {
            report::tell("base", &[&b.to_string_lossy(), if out.join("cook-manifest.txt").is_file() { "begun" } else { "" }]);
        }
        let base = elsewhere.as_deref().unwrap_or(&out);
        let (mut wait, mut cooked) = (0, Vec::new());
        let words = mods::words(&mods_folder);
        for (on, name) in mods::listed(&mods_folder) {
            // Its room on the Vita, when it is cooked and still as it was then.
            let size = mods::cooked_size(&mods_folder.join(&name), &ours, base).unwrap_or(0);
            let word = words.iter().find(|w| w.from == name).cloned().unwrap_or_default();
            // (One that lacks another mod waits for that; one that failed may be tried again.)
            wait += u32::from(on && size == 0 && !(word.left && word.text != mods::FAILED));
            if on && size > 0 {
                cooked.push(mods::shown_name(&name));
            }
            report::tell("mod", &[if on { "1" } else { "0" }, &name, &size.to_string(), if word.left { "left" } else { "" }, &word.text]);
        }
        // (And all of them together, when there are several: also after one was taken out or moved.)
        let id = nvv_cooked::files::cook_id(base);
        let again = wait > 0 && mods::ordered(&mods_folder).len() > 1;
        let apart = wait == 0 && !words.iter().any(|w| w.from == mods::TOGETHER) && !mods::all_together(&ours, &cooked, id.as_deref());
        let wait = wait + u32::from(again || apart);
        report::tell("mods", &[&format!("{:.0}", k.mods_take() * wait as f32)]);
        let (ready, secs, other) = k.look(&out, &plugins).unwrap_or_else(|e| fail(&e));
        if let Some(l) = standing.filter(|l| !l.is_empty() && k.marked(&out)) {
            // (Every mod is cooked again over it.)
            let ticked = mods::ordered(&mods_folder).len();
            let all = if ticked > 1 { ticked + 1 } else { ticked };
            report::tell("newer", &[&l.len().to_string(), &format!("{:.0}", k.update_takes(&l) + k.mods_take() * all as f32)]);
        }
        report::tell("cooked", &[if ready { "1" } else { "0" }, &format!("{secs:.0}"), if !other { "0" } else if out.join("cook-id.txt").is_file() { "whole" } else { "1" }]);
        report::tell("room", &[&kitchen::room_needed(&out).to_string()]);
        for c in vita_cards() {
            report::tell("card", &[&c]);
        }
        report::tell("looked", &[]);
        return;
    }

    check::apart(&out, &data).unwrap_or_else(|e| fail(&e));
    // Kept to the end: no second cooker writes there meanwhile.
    let _taken = check::take(&out).unwrap_or_else(|e| fail(&e));
    check::tidy(&out);
    inside::schemas(&out).unwrap_or_else(|e| fail(&format!("{} cannot be written ({e}).", out.display())));

    // The mods.
    let ours = out.join(folder::MODS);
    let (mods, installed, words) = if has("--no-mods") { Default::default() } else { taken(&mods_folder, &data, &plugins, &given, opt("--mods"), has("--installed")) };
    let any = !mods.is_empty() || !installed.is_empty();

    let (from, only) = (opt("--from"), opt("--only"));
    if let Some(n) = from.as_ref().or(only.as_ref()) {
        if !steps.iter().any(|s| &s.name == n) {
            fail(&format!("no step named {n} (nvv-cooker --list shows them)"));
        }
    }
    let total = Instant::now();
    // Mods over a finished cook of the game: that is left as it is, whatever steps this cooker has that it lacks.
    let mods_only = has("--mods-only");
    let on_the_game = only.is_some() || from.is_some() || has("--update-game");
    if mods_only && on_the_game {
        fail("--mods-only leaves the game's cook alone: not with --only, --from or --update-game");
    }
    if has("--update-game") && !k.marked(&out) && out.join("cook-id.txt").is_file() {
        fail(&format!("--update-game: {} does not say how it was made (its _work folder is missing), so all of it would be cooked. For that, cook into an empty folder.", out.display()));
    }
    let standing = k.standing(&out, &plugins).unwrap_or_else(|e| fail(&e)).filter(|_| !on_the_game);
    // The game's data the mods go over: the cook here, or the one on the Vita when there is none here.
    let mut base = out.clone();
    let elsewhere = if mods_only && standing.is_none() { base_elsewhere(&k, opt("--base"), &plugins) } else { None };
    match standing {
        _ if elsewhere.is_some() => {
            base = elsewhere.unwrap_or(base);
            println!("\nThe game's data in {} is what the mods are cooked over. It is only read.", base.display());
            if !any {
                fail("--mods-only: there are no mods to cook");
            }
        }
        Some(lacks) => {
            println!("\nThe game is cooked already and is left as it is: {}", out.display());
            if !lacks.is_empty() && k.marked(&out) {
                println!("  (This cooker could add to it: {}. --update-game does, in about {}; mods are then cooked again.)", lacks.join(", "), duration(k.update_takes(&lacks)));
            }
            if !any && mods_only {
                fail("--mods-only: there are no mods to cook");
            }
            if !mods_only {
                k.choose(&out, &plugins).unwrap_or_else(|e| fail(&e));
                // A cook of an older cooker, or one stopped while it was packed.
                kitchen::together(&out).unwrap_or_else(|e| fail(&e));
            }
        }
        _ if mods_only => fail(&format!("--mods-only: the game is not cooked in {} yet, and no Vita with this copy of it is connected. Connect the Vita (VitaShell: SELECT for USB), or cook the game once.", out.display())),
        _ => {
            if !k.game(&out, &plugins, from.as_deref(), only.as_deref(), has("--new-game")).unwrap_or_else(|e| fail(&e)) {
                return; // One step alone, and the packing left for later: said there.
            }
        }
    }
    let made = if any && only.is_none() { cook_mods(&k, &base, &ours, &plugins, mods, &installed, (&mods_folder, words)) } else { Vec::new() };
    if any && only.is_none() && made.is_empty() {
        fail("None of the mods could be cooked (why is said above). The game itself is as it was.");
    }
    // The game looks by it whether all of it came to the card.
    if !mods_only {
        if let Err(e) = nvv_cooked::whole::write(&out) {
            println!("(The list of the files was not written: {e}.)");
        }
    }
    println!("\nEverything is ready ({}).", duration(total.elapsed().as_secs_f32()));
    if !made.is_empty() {
        let old = left_over(&ours, &made);
        if !old.is_empty() {
            println!("(Still in {} from an earlier time, not cooked or copied now: {}. Delete what you no longer want.)", ours.display(), old.join(", "));
        }
    }

    if mods_only {
        println!("\nFor the Vita: {}\nCopy this folder alone into ux0:data/fnv. The game there stays as it is.", ours.display());
    } else {
        println!("\nFor the Vita: {}\nCopy this folder as it is into ux0:data (it becomes ux0:data/fnv).", out.display());
    }

    // Straight to the Vita when it is connected (VitaShell's USB), or the card named.
    let sent = card_to_copy(opt("--card"), has("--copy"), has("--no-copy")).and_then(|card| {
        let Some(card) = card else { return Ok(false) };
        if mods_only {
            card_has(&base, &card)?;
        } else {
            copy_to_card(&out, &card, None)?;
        }
        made.iter().try_for_each(|l| copy_to_card(l, &card, l.file_name().and_then(|n| n.to_str())))?;
        Ok(true)
    });
    let copied = sent == Ok(true);
    if let Err(e) = &sent {
        println!("\nNOT COPIED: {e}\nThe data is whole on this PC: run the cooker again to copy it, only what is missing goes.");
    }
    if !copied {
        println!("Or connect the Vita (VitaShell: SELECT for USB), run the cooker again and say yes.");
    }
    if let Err(e) = sent {
        report::tell("failed", &[&format!("The data is ready, but it was not copied to the Vita: {e}").replace('\n', " ")]);
        wait_if_own_window();
        std::process::exit(3);
    }
    report::tell("ready", &[&out.to_string_lossy(), if copied { "copied" } else { "" }]);
    if !made.is_empty() {
        println!("On the Vita, choose the mods in the main menu's MODS screen.");
    }
    wait_if_own_window();
}

/// The player's one choice: whether the data is for GameOS, with its additions, or clean.
fn for_gameos(given: Option<&str>) -> Result<bool, String> {
    match given {
        Some("gameos") => Ok(true),
        None | Some("clean") => Ok(false),
        Some(other) => Err(format!("--for {other}: gameos or clean")),
    }
}

/// Makes the mods folder if there is none; whether it was made.
fn make_mods_folder(folder: &Path) -> bool {
    let first = !folder.exists();
    if first {
        let _ = std::fs::create_dir_all(folder);
        let _ = std::fs::write(folder.join("PUT MODS HERE.txt"), mods::README);
    }
    first
}

/// The mods to cook: those dropped, those in the game's folder when asked, else those of the mods folder.
/// Second: the plugins of those in the game's folder.
fn taken(folder: &Path, data: &Path, own: &[&str], given: &[PathBuf], named: Option<String>, installed: bool) -> (Vec<mods::Mod>, Vec<String>, Vec<mods::Word>) {
    let first = make_mods_folder(folder);
    let sources = if given.is_empty() { mods::ordered(folder) } else { given.to_vec() };
    let unpacked = folder.join(layer::WORK).join("_unpacked");
    let (mut taken, mut words) = (Vec::new(), Vec::new());
    if !sources.is_empty() {
        println!("\nMods{}:", if given.is_empty() { format!(" (in {})", folder.display()) } else { String::new() });
    }
    for s in &sources {
        match mods::take(s, &unpacked, own) {
            Ok(m) => {
                println!("  {}", m.name);
                for n in &m.notes {
                    println!("    note: {n}");
                }
                if !m.notes.is_empty() {
                    words.push(mods::Word { from: m.from.clone(), left: false, text: m.for_the_window() });
                }
                taken.push(m);
            }
            Err(e) => {
                println!("  LEFT OUT: {e}");
                let from = s.file_name().unwrap_or_default().to_string_lossy().into_owned();
                words.push(mods::Word { from, left: true, text: format!("{}.", e.strip_prefix(&format!("{}: ", mods::name_of(s))).unwrap_or(&e).trim_end_matches('.')) });
            }
        }
    }
    // In the game's own folder.
    // (An add-on that is left out is no mod.)
    let there: Vec<String> = mods::in_the_games_folder(data, &[own, &LOAD_ORDER].concat());
    let ask = !installed && named.is_none() && sources.is_empty() && !there.is_empty();
    let there = match named {
        Some(list) => {
            let list: Vec<String> = list.split(',').map(|m| m.trim().to_string()).filter(|m| !m.is_empty()).collect();
            if let Some(m) = list.iter().find(|m| !data.join(m).is_file()) {
                fail(&format!("{m} is not in {}", data.display()));
            }
            list
        }
        None if installed || (ask && own_console() && yes(&format!("\nThe game's own folder has mods: {}.\nCook them for the Vita too?", there.join(", ")))) => there,
        None => {
            if ask {
                println!("\nThe game's own folder has mods ({}): --installed cooks them too.", there.join(", "));
            }
            Vec::new()
        }
    };
    if taken.is_empty() && there.is_empty() && first {
        println!("\nNo mods. To add some, put them in {} and run the cooker again.", folder.display());
    }
    mods::name_apart(&mut taken);
    (taken, there, words)
}

/// Cooks each mod into its own folder in `ours`, then those that went well all together. A mod that does not work is
/// left out and said so: the others go on. The folders, for the Vita.
fn cook_mods(k: &kitchen::Kitchen, out: &Path, ours: &Path, own: &[&str], mods: Vec<mods::Mod>, installed: &[String], (folder, mut words): (&Path, Vec<mods::Word>)) -> Vec<PathBuf> {
    let (mut sets, bad) = mods::alone(&mods, &k.data, own);
    if !installed.is_empty() {
        sets.push(mods::Set::new(mods::INSTALLED.to_string(), mods::INSTALLED.to_string(), Vec::new(), installed, &k.data, own));
    }
    for (m, why) in &bad {
        println!("  LEFT OUT: {m}: {why}");
    }
    let mut ran: Vec<String> = words.iter().map(|w| w.from.clone()).chain(mods.iter().map(|m| m.from.clone())).chain([mods::TOGETHER.to_string()]).collect();
    ran.dedup();
    let names: Vec<(String, String)> = mods.iter().map(|m| (m.name.clone(), m.from.clone())).collect();
    let leave = |words: &mut Vec<mods::Word>, name: &str, why: String| {
        if let Some((_, from)) = names.iter().find(|n| n.0 == name) {
            words.retain(|w| &w.from != from);
            words.push(mods::Word { from: from.clone(), left: true, text: why });
        }
    };
    bad.iter().for_each(|(m, why)| leave(&mut words, m, format!("{why}.")));
    let mut left: Vec<String> = bad.into_iter().map(|b| b.0).collect();
    let (mut made, mut from_game) = (Vec::new(), installed);
    let all = sets.len() + usize::from(sets.len() > 1);
    for (i, set) in sets.iter().enumerate() {
        for (p, lacks) in &set.lacking {
            println!("  {}: without {p}, which needs {lacks}", set.title);
        }
        report::tell("set", &[&set.title, &(i + 1).to_string(), &all.to_string()]);
        match k.mods(out, ours, own, set) {
            Ok(to) => made.push(to),
            Err(e) => {
                println!("  LEFT OUT: {} could not be cooked.{}", set.title, if e.starts_with('\n') { e } else { format!(" {e}") });
                report::tell("left", &[&set.title]);
                leave(&mut words, &set.title, mods::FAILED.to_string());
                left.push(set.id.clone());
                if set.id == mods::INSTALLED {
                    from_game = &[];
                }
            }
        }
    }
    let good: Vec<mods::Mod> = mods.into_iter().filter(|m| !left.contains(&m.name)).collect();
    // (One that needs all the others is all of them already.)
    let whole = sets.iter().any(|s| !left.contains(&s.id) && s.mods.len() == good.len() && from_game.is_empty());
    if let Some(set) = mods::together(good, from_game, &k.data, own).filter(|_| !whole) {
        println!("  Together, in this order: {}", if set.order.is_empty() { "(no plugins)".to_string() } else { set.order.join(", ") });
        report::tell("set", &[&set.title, &all.to_string(), &all.to_string()]);
        match k.mods(out, ours, own, &set) {
            Ok(to) => made.push(to),
            Err(e) => {
                println!("  The mods work one by one, not all together.{e}");
                words.push(mods::Word { from: mods::TOGETHER.to_string(), left: true, text: "The mods work one by one, not all together.".to_string() });
            }
        }
    }
    mods::keep_words(folder, &ran, &words);
    made
}

fn yes(question: &str) -> bool {
    print!("{question} [y/N] ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().read_line(&mut answer);
    matches!(answer.trim().to_lowercase().as_str(), "y" | "yes" | "s" | "si" | "sí" | "sì" | "д" | "да" | "t" | "tak" | "a" | "ano" | "j" | "ja" | "o" | "oui")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Waiting,
    Running,
    Done,
}

fn fail(msg: &str) -> ! {
    eprintln!("{msg}");
    report::tell("failed", &[&msg.trim().replace('\n', " ")]);
    wait_if_own_window();
    std::process::exit(2)
}

/// Started on its own (a double click in Explorer: its console window is its own), it waits
/// for Enter before it ends, so the window does not close before what it said is read; from
/// a terminal it ends at once (2026-12-03: on another PC it "did not open", its window gone
/// with its error).
/// The drives VitaShell shows over USB (SELECT in VitaShell, ux0: as a drive: `id.dat`,
/// `app` and `data` at its root), those holding the port's folder first.
fn vita_cards() -> Vec<String> {
    let mut found: Vec<(bool, String)> = (b'C'..=b'Z')
        .map(|l| format!("{}:", l as char))
        .filter(|d| {
            let r = PathBuf::from(format!("{d}\\"));
            r.join("id.dat").is_file() && r.join("app").is_dir() && r.join("data").is_dir()
        })
        .map(|d| (!PathBuf::from(format!("{d}\\data\\fnv")).is_dir(), d))
        .collect();
    found.sort();
    found.into_iter().map(|(_, d)| d).collect()
}

/// The folders of cooked mods in `ours` that are none of `made`.
fn left_over(ours: &Path, made: &[PathBuf]) -> Vec<String> {
    let mut old: Vec<String> = std::fs::read_dir(ours).into_iter().flatten().flatten().filter(|e| e.path().join("layer.txt").is_file() && !made.iter().any(|m| m.file_name() == Some(&e.file_name()))).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    old.sort();
    old
}

/// A drive as `X:` (`E`, `e:`, `E:\` given).
fn drive_name(d: &str) -> Option<String> {
    let l = d.trim().trim_end_matches(['\\', '/']).trim_end_matches(':');
    (l.len() == 1 && l.chars().all(|c| c.is_ascii_alphabetic())).then(|| format!("{}:", l.to_ascii_uppercase()))
}

/// The card to copy to: `--card`'s, else the one VitaShell shows (with `--copy`, or when the
/// player says yes in the cooker's own window); none with `--no-copy`. An error: one was asked for and is not there.
fn card_to_copy(given: Option<String>, copy: bool, never: bool) -> Result<Option<String>, String> {
    if never {
        return Ok(None);
    }
    // (The window gives an empty one when no Vita was seen.)
    if let Some(g) = given.filter(|g| !g.is_empty()) {
        let d = drive_name(&g).ok_or_else(|| format!("--card {g}: not a drive letter (E: for one)."))?;
        if !PathBuf::from(format!("{d}\\")).is_dir() {
            return Err(format!("the Vita is not at {d} any more (VitaShell: SELECT for USB)."));
        }
        return Ok(Some(d));
    }
    let cards = vita_cards();
    match cards.as_slice() {
        [] if copy => Err("no Vita is connected (VitaShell: SELECT, USB, ux0:).".to_string()),
        [] => Ok(None),
        [one] if copy => Ok(Some(one.clone())),
        [one] if own_console() => {
            Ok(yes(&format!("\nA Vita is connected through VitaShell ({one}). Copy the cooked data to it now?")).then(|| one.clone()))
        }
        [_] => Ok(None),
        many if copy => Err(format!("there is more than one Vita drive ({}): run again with --card <its letter>.", many.join(", "))),
        many => {
            println!("More than one Vita drive ({}): run again with --card <its letter> to copy.", many.join(", "));
            Ok(None)
        }
    }
}

/// The game's data to cook mods over when the PC has no cook of it: in the folder named, else on the Vita connected.
fn base_elsewhere(k: &kitchen::Kitchen, named: Option<String>, plugins: &[&str]) -> Option<PathBuf> {
    let all = named.map_or_else(|| vita_cards().iter().map(|c| PathBuf::from(format!("{c}\\data\\fnv"))).collect(), |n| vec![PathBuf::from(n)]);
    all.into_iter().find(|b| k.stands_on(b, plugins))
}

/// Whether the game's data on the card is the cook in `out`, so that mods made over it can go there alone.
fn card_has(out: &Path, card: &str) -> Result<(), String> {
    let id = |f: &Path| std::fs::read_to_string(f.join("cook-id.txt")).ok().map(|t| t.trim().to_string());
    let same = id(out).is_some() && id(out) == id(Path::new(&format!("{card}\\data\\fnv")));
    if same { Ok(()) } else { Err("the game's data on the Vita is another cook than the one these mods are for. Copy the game too (without --mods-only).".to_string()) }
}

/// What a copy of `from` over `to` has to write, and how much more room it takes there (bytes): files `to` lacks or has in
/// another size (about: one changed in place counts not).
fn to_write(from: &Path, to: &Path) -> (u64, u64) {
    let size = |p: PathBuf| std::fs::metadata(p).map(|m| m.len()).ok();
    let loose = ["actors/models/", "actors/anims/", "actors/parts/"];
    let sizes = layer::files(from).into_iter().filter(|f| !loose.iter().any(|l| f.starts_with(l))).filter_map(|f| Some((size(from.join(&f))?, size(to.join(&f)))));
    sizes.filter(|(new, old)| *old != Some(*new)).fold((0, 0), |(all, more), (new, old)| (all + new, more + new.saturating_sub(old.unwrap_or(0))))
}

/// Copies the cooked folder to the card with robocopy: the files that changed, without the
/// work folder, the loose models, clips and parts the packs hold, nor backups and logs. What says
/// that the data is whole (`layer.txt`, `cook-id.txt`) goes last, so that a copy cut short is not
/// played. Of mods, files the card has from before and the set has no longer go too.
fn copy_to_card(out: &Path, card: &str, profile: Option<&str>) -> Result<(), String> {
    let dest = match profile {
        Some(p) => format!("{card}\\data\\fnv\\mods\\{p}"),
        None => format!("{card}\\data\\fnv"),
    };
    // (A card an older cooker copied to: moved there, not copied again.)
    if let Err(e) = folder::take_over(Path::new(&format!("{card}\\data\\fnv"))) {
        println!("  (The older copy on the card could not be moved: {e}.)");
    }
    println!("\nCopying {} to the Vita: {dest} (only what changed) ...", if profile.is_some() { "the mods" } else { "the game" });
    // Before anything there is touched.
    let more = to_write(out, Path::new(&dest)).1;
    if let Some(free) = find::free_bytes(Path::new(&format!("{card}\\"))).filter(|f| *f < more) {
        return Err(format!("the Vita's card has {} free and {} more are needed. Nothing there was changed.", kitchen::gib(free), kitchen::gib(more)));
    }
    let last = ["data/data.idx", "layer.txt", "cook-files.txt", "cook-id.txt"];
    for f in last {
        let (from, to) = (std::fs::read(out.join(f)).ok(), Path::new(&dest).join(f));
        if from.is_none() || std::fs::read(&to).ok() != from {
            let _ = std::fs::remove_file(to);
        }
    }
    let actors = out.join("actors");
    let mut copy = Command::new("robocopy");
    quiet(&mut copy).arg(out).arg(&dest).args(["/E", "/MT:8", "/R:2", "/W:2", "/FFT", "/NFL", "/NDL", "/NJH", "/NP"]);
    if profile.is_some() {
        copy.arg("/PURGE");
    }
    copy.arg("/XD").arg(out.join("_work")).arg(actors.join("models")).arg(actors.join("anims")).arg(actors.join("parts"));
    if profile.is_none() {
        // The mods are copied by themselves; saves are the player's.
        copy.args(nvv_cooked::datapack::OWN.iter().map(|n| out.join(n)));
    }
    copy.args(["/XF", "*.bak*", "*.zip", "*.new", "cook-log.txt", "cook-manifest.txt", "data.idx"]).args(&last[1..]);
    match copied(&mut copy, out, Path::new(&dest)).map(|s| s.code().unwrap_or(16)) {
        // robocopy: 0 to 7 are success (what it copied, skipped or found extra).
        Ok(code) if code < 8 => {
            for f in last.iter().filter(|f| out.join(f).is_file()) {
                if let Err(e) = std::fs::copy(out.join(f), Path::new(&dest).join(f)) {
                    return Err(format!("the copy failed at its last file ({e})."));
                }
            }
            tidy_card(out, Path::new(&dest));
            tidy_finer(out, Path::new(&dest));
            println!("Copied to the Vita ({dest}).");
            Ok(())
        }
        Ok(code) => Err(format!("the copy was cut short (robocopy {code}). Is the Vita still connected?")),
        Err(e) => Err(format!("Windows' robocopy did not run ({e}). Copy the folder by hand.")),
    }
}

/// Takes the larger textures off the card when the cook has none any more.
fn tidy_finer(out: &Path, dest: &Path) {
    let (made, there) = (layer::finer_files(out), layer::finer_files(dest));
    if made.is_empty() && there.iter().filter(|f| std::fs::remove_file(f).is_ok()).count() > 0 {
        println!("The GameOS textures of an earlier copy were removed from the card.");
    }
}

/// Takes away the single files an earlier copy put on the card that lie in the pack now. Others there are left.
fn tidy_card(out: &Path, dest: &Path) {
    let Some(pack) = nvv_cooked::datapack::DataPack::open(out) else { return };
    let names: Vec<String> = pack.files().iter().map(|(n, _)| n.to_string()).collect();
    let gone = names.iter().filter(|n| std::fs::remove_file(dest.join(n)).is_ok()).count();
    if gone > 0 {
        nvv_cooked::datapack::empty_folders(dest, &names);
        println!("{gone} single files of an earlier copy are in the pack now and were removed from the card.");
    }
}

/// `--pack`: puts the single files of a cook made before into its pack; with `--pack-to` into a new folder, the
/// cook left as it is and its big files shared with the new one (hard links) where the disk allows.
fn pack(out: &Path, to: Option<&Path>) {
    let Some(to) = to else {
        return kitchen::together(out).unwrap_or_else(|e| fail(&e));
    };
    let done = || -> std::io::Result<()> {
        if to.exists() && std::fs::read_dir(to)?.next().is_some() {
            return Err(std::io::Error::other(format!("{} is not empty", to.display())));
        }
        let start = Instant::now();
        std::fs::create_dir_all(to)?;
        let Some(m) = nvv_cooked::datapack::write(out, to, false)? else {
            return Err(std::io::Error::other("there is no cook with single files"));
        };
        for f in layer::files(out).iter().filter(|f| !nvv_cooked::datapack::takes(f) && !f.starts_with("data/") && !["actors/models/", "actors/anims/", "actors/parts/", "cook-log"].iter().any(|d| f.starts_with(d)) && !f.contains(".bak") && !f.ends_with(".new")) {
            let at = to.join(f);
            std::fs::create_dir_all(at.parent().unwrap_or(to))?;
            // The small ones are written over by later cooks: copies.
            let big = std::fs::metadata(out.join(f))?.len() > 1 << 20;
            if !big || std::fs::hard_link(out.join(f), &at).is_err() {
                std::fs::copy(out.join(f), &at)?;
            }
        }
        println!("{} files put into {} ({:.0} MiB, {} big lists as tables, {} packed, {} kept once for several names), in {}: {}", m.files, m.parts + 1, m.bytes as f64 / f64::from(1 << 20), m.tables, m.packed, m.twins, duration(start.elapsed().as_secs_f32()), to.display());
        Ok(())
    };
    done().unwrap_or_else(|e| fail(&e.to_string()));
}

/// Runs `copy`, telling the window how far it is.
fn copied(copy: &mut Command, from: &Path, to: &Path) -> std::io::Result<std::process::ExitStatus> {
    if !report::on() {
        return copy.status();
    }
    let whole = to_write(from, to).0;
    report::tell("copy", &[&whole.to_string()]);
    let start = Instant::now();
    let mut child = copy.stdout(std::process::Stdio::null()).spawn()?;
    loop {
        if let Some(s) = child.try_wait()? {
            return Ok(s);
        }
        std::thread::sleep(std::time::Duration::from_millis(900));
        let used = speed::of_child(&child);
        let (gone, sent) = (start.elapsed().as_secs_f32(), used.written);
        let left = if sent > 0 { gone * whole.saturating_sub(sent) as f32 / sent as f32 } else { 0.0 };
        kitchen::progress(used, gone, left, (sent >> 20) as usize, (whole >> 20) as usize, &["copy"]);
    }
}

fn wait_if_own_window() {
    if own_console() {
        println!("\nPress Enter to close this window.");
        let _ = std::io::stdout().flush();
        let _ = std::io::stdin().read_line(&mut String::new());
    }
}

/// Whether this program is the only one on its console (Windows' `GetConsoleProcessList`:
/// a console opened for it alone counts one process; a terminal's counts its shell too).
#[cfg(windows)]
fn own_console() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
    }
    let mut ids = [0u32; 4];
    // SAFETY: the list has room for `count` process ids, as the function asks.
    let n = unsafe { GetConsoleProcessList(ids.as_mut_ptr(), ids.len() as u32) };
    n == 1 && !report::on()
}

#[cfg(not(windows))]
fn own_console() -> bool {
    false
}

fn duration(secs: f32) -> String {
    let s = secs.round() as u64;
    if s >= 3600 {
        format!("{} h {:02} min", s / 3600, s / 60 % 60)
    } else if s >= 60 {
        format!("{} min {:02} s", s / 60, s % 60)
    } else {
        format!("{s} s")
    }
}

/// What the cook was made from: the copy, the plugins and archives and their sizes.
fn manifest_text(data: &Path, plugins: &[&str], page: fnv_util::text::CodePage) -> String {
    let mut t = format!("data {}\nplugins {}\ntext {}\n", data.display(), plugins.join(" "), page.number());
    let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
    for p in plugins {
        t += &format!("plugin {p} {}\n", size(&data.join(p)));
    }
    let stems: Vec<String> = plugins.iter().map(|p| p.rsplit_once('.').map_or(*p, |(s, _)| s).to_ascii_lowercase()).collect();
    let mut archives: Vec<(String, u64)> = std::fs::read_dir(data)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().to_ascii_lowercase(), e.path()))
        .filter(|(n, _)| n.ends_with(".bsa") && (n.starts_with("fallout - ") || n == "update.bsa" || stems.iter().any(|s| n.starts_with(s.as_str()))))
        .map(|(n, p)| (n, size(&p)))
        .collect();
    archives.sort();
    for (n, size) in archives {
        t += &format!("archive {size} {n}\n");
    }
    t + &format!("cooker {}\n", env!("CARGO_PKG_VERSION"))
}

/// Whether an archive is the game's own or an add-on's, by its name in small letters. What mod managers put beside them
/// ("Fallout - AI!.bsa") is not.
fn games_archive(name: &str) -> bool {
    let of = |stem: &str| name.strip_prefix(stem).is_some_and(|r| r == ".bsa" || r.starts_with(" - "));
    name == "update.bsa" || find::ARCHIVES.iter().any(|a| a.eq_ignore_ascii_case(name)) || LOAD_ORDER.iter().any(|p| of(&p.trim_end_matches(".esm").to_ascii_lowercase()))
}

/// Whether a finished cook made from `old` is of another game than `new`: other plugins or another language. Its archives
/// do not count: a mod manager or a tool may have packed them anew, and the cook is whole without them.
fn another_game(old: &str, new: &str) -> bool {
    let plain = |t: &str| t.lines().filter(|l| !l.starts_with("archive ")).map(|l| format!("{l}\n")).collect::<String>();
    another_copy(&plain(old), &plain(new))
}

/// Whether a cook begun from `old` has to be made again for `new` (a line an older cooker did not write, and the
/// cooker's version, are no reason; nor is where the game lies: its files' names and sizes tell one copy from another,
/// and the same folder can be written in several ways).
fn another_copy(old: &str, new: &str) -> bool {
    let of = |t: &str, kind: &str| t.lines().filter(|l| l.split(' ').next() == Some(kind) && (kind != "archive" || l.splitn(3, ' ').nth(2).is_some_and(games_archive))).map(str::to_string).collect::<Vec<_>>();
    ["plugins", "plugin", "text", "archive"].iter().any(|k| {
        let was = of(old, k);
        !was.is_empty() && was != of(new, k)
    })
}

/// The code page of the plugins' text: `--code-page`, else `NVF_CODE_PAGE`, else guessed
/// from their names and lines (NVForever's `fnv_esm::text_guess`: Cyrillic in 1251, GBK
/// Chinese in 936, Polish and Czech in 1250), else Windows-1252 (English, and the Western European
/// languages). Second: whether the player named it, so that mods do not change it.
fn code_page(given: Option<String>, data: &Path, plugins: &[&str]) -> (fnv_util::text::CodePage, bool) {
    use fnv_util::text::CodePage;
    if let Some(n) = given {
        let page = CodePage::from_name(&n).unwrap_or_else(|| fail(&format!("--code-page {n}: not one of 1252, 1251, 1250 or 936 (gbk)")));
        println!("Text: {page} (--code-page)");
        return (page, true);
    }
    match fnv_util::text::configured(None) {
        Ok(Some(page)) => {
            println!("Text: {page} ({})", fnv_util::text::ENV);
            return (page, true);
        }
        Ok(None) => {}
        Err(e) => fail(&e),
    }
    match guessed_page(plugins.iter().map(|p| data.join(p))) {
        Some((page, from)) => {
            println!("Text: {page} (read from {from})");
            (page, false)
        }
        None => {
            println!("Text: {} (--code-page names another)", CodePage::Windows1252);
            (CodePage::Windows1252, false)
        }
    }
}

/// The code page the plugins' text is in, and the plugins that say so; None when nothing speaks against 1252.
fn guessed_page(plugins: impl Iterator<Item = PathBuf>) -> Option<(fnv_util::text::CodePage, String)> {
    let opened: Vec<fnv_esm::Plugin> = plugins.filter_map(|p| fnv_esm::Plugin::open(p).ok()).collect();
    let guess = fnv_esm::text_guess::guess(&opened);
    guess.code_page.map(|page| (page, guess.supporting_plugins().join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires NVV_WEAPON_FIXTURES with moving parts"]
    fn detect_cooked_motion_from_the_weapon_index() {
        let out = PathBuf::from(std::env::var_os("NVV_WEAPON_FIXTURES").unwrap());
        assert!(has_weapon_motion(&out));
    }

    #[test]
    fn old_weapon_data_rebuilds_and_invalidates_the_pack_before_dispatch() {
        let out = std::env::temp_dir().join(format!("nvv_motion_resume_{}", std::process::id()));
        let done = out.join("_work/done");
        for dir in [&done, &out.join("combat"), &out.join("weapon")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let weapon = out.join("weapon/000000AB.txt");
        std::fs::write(out.join("weapon/list.txt"), "000000AB Example\n").unwrap();
        std::fs::write(&weapon, "fp_reload arm.nvk\n").unwrap();
        std::fs::write(out.join("combat/ammo.jsonl"), "").unwrap();
        let mark = || {
            for name in ["weapons", "texpak"] {
                std::fs::write(done.join(name), "24 s\n").unwrap();
            }
        };
        let steps = "weapons nvv-actors --weapons\ntexpak[*] nvv-texpak {out}";
        mark();
        let mut jobs = parse_steps(steps).unwrap();
        let (state, deferred) = schedule(&mut jobs, &out, &done, None, None).unwrap();
        assert!(state == [State::Waiting, State::Waiting] && !deferred);
        assert!(full_weapons(&jobs[0]));
        assert!(!done.join("weapons").exists() && !done.join("texpak").exists());
        assert_eq!(jobs[1].after, [0]);

        // Moving parts for the reload alone: cooked before the shots had them.
        mark();
        std::fs::write(&weapon, "fp_attack shot.nvk\nfp_reload arm.nvk\nfp_parts_a.nvm_arm.nvk moving.nvk\n").unwrap();
        let mut jobs = parse_steps(steps).unwrap();
        assert!(schedule(&mut jobs, &out, &done, None, None).unwrap().0 == [State::Waiting, State::Waiting]);

        // A current cook missing only ammo effects keeps the packed files.
        mark();
        std::fs::write(&weapon, "fp_attack shot.nvk\nfp_reload arm.nvk\nfp_parts_a.nvm_shot.nvk moving.nvk\n").unwrap();
        let (state, _) = schedule(&mut jobs, &out, &done, None, None).unwrap();
        assert!(state == [State::Waiting, State::Done]);
        assert_eq!(jobs[0].args, ["--ammo-effects"]);
        assert!(done.join("texpak").exists());

        mark();
        std::fs::write(out.join("combat/ammo_effects.jsonl"), "").unwrap();
        let mut jobs = parse_steps(steps).unwrap();
        assert!(schedule(&mut jobs, &out, &done, None, None).unwrap().0 == [State::Done, State::Done]);
        let (state, deferred) = schedule(&mut jobs, &out, &done, Some("weapons"), None).unwrap();
        assert!(state == [State::Waiting, State::Done] && deferred);
        assert!(!done.join("texpak").exists());
        std::fs::remove_dir_all(out).unwrap();
    }

    #[test]
    fn a_newer_cooker_makes_again_only_what_went_up() {
        let out = std::env::temp_dir().join(format!("nvv_revisions_{}", std::process::id()));
        let done = out.join("_work/done");
        std::fs::create_dir_all(&done).unwrap();
        // As cookers before revisions left it, one step of a later cooker's making.
        for (name, text) in [("a", "24 s\n"), ("b", "24 s\n"), ("c", "3 s\nrev 5\n"), ("texpak", "9 s\n")] {
            std::fs::write(done.join(name), text).unwrap();
        }
        let list = "a t\nb:2[a] t\nc:4[a] t\nd[a] t\ntexpak[*] nvv-texpak {out}";
        let mut steps = parse_steps(list).unwrap();
        assert_eq!(steps.iter().map(|s| (s.name.as_str(), s.rev, s.after.len())).collect::<Vec<_>>(), [("a", 1, 0), ("b", 2, 1), ("c", 4, 1), ("d", 1, 1), ("texpak", 1, 4)]);
        let (state, _) = schedule(&mut steps, &out, &done, None, None).unwrap();
        assert!(state == [State::Done, State::Waiting, State::Done, State::Waiting, State::Waiting]);
        // Cut short after one of them: the next run has only the rest to do.
        assert!(!done.join("b").exists() && !done.join("texpak").exists());
        std::fs::write(done.join("b"), mark(&steps[1], 7.0)).unwrap();
        assert_eq!(std::fs::read_to_string(done.join("b")).unwrap(), "7 s\nrev 2\n");
        let (state, _) = schedule(&mut steps, &out, &done, None, None).unwrap();
        assert!(state == [State::Done, State::Done, State::Done, State::Waiting, State::Waiting]);
        for bad in ["a:0 t", "a:x t", "a:-1 t"] {
            assert!(parse_steps(bad).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(out).unwrap();
    }

    #[test]
    fn the_game_reads_the_same_list_of_steps() {
        let steps = parse_steps(STEPS).unwrap();
        let ours: Vec<(&str, u32)> = steps.iter().filter(|s| !s.optional && !["pictures", "finer"].contains(&s.name.as_str())).map(|s| (s.name.as_str(), s.rev)).collect();
        assert_eq!(nvv_cooked::parts::wanted(STEPS).collect::<Vec<_>>(), ours);
    }

    #[test]
    fn only_a_completed_legacy_weapons_step_needs_the_small_repair() {
        let mut steps = parse_steps(STEPS).unwrap();
        let s = steps.iter_mut().find(|s| s.name == "weapons").unwrap();
        let args = s.args.clone();
        assert!(!resume_weapons(s, false, true, false));
        assert!(!resume_weapons(s, true, false, false));
        assert!(!resume_weapons(s, true, true, true));
        assert_eq!(s.args, args);
        assert!(resume_weapons(s, true, true, false));
        assert_eq!(s.args.join(" "), args.join(" ").replace("--weapons", "--ammo-effects"));
        assert!(!resume_weapons(s, true, true, false));
    }

    #[test]
    fn mods_switched_off_are_named_as_left_over() {
        let d = std::env::temp_dir().join(format!("nvv-left-{}", std::process::id()));
        for m in ["Big Guns", "Red", "_work"] {
            std::fs::create_dir_all(d.join(m)).unwrap();
        }
        for m in ["Big Guns", "Red"] {
            std::fs::write(d.join(m).join("layer.txt"), "").unwrap();
        }
        assert_eq!(left_over(&d, &[d.join("Red")]), ["Big Guns"]);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn drive_letters() {
        assert_eq!(drive_name("e"), Some("E:".to_string()));
        assert_eq!(drive_name("E:\\"), Some("E:".to_string()));
        assert_eq!(drive_name("f:/"), Some("F:".to_string()));
        assert_eq!(drive_name("EE:"), None);
        assert_eq!(drive_name("1:"), None);
        assert_eq!(card_to_copy(Some("E:".into()), false, true), Ok(None));
    }

    /// Dead Money names FalloutNV.esm as its master (run where the game is installed).
    #[test]
    fn reads_a_plugins_masters() {
        let Some(data) = find::game() else { return };
        let dm = data.join("DeadMoney.esm");
        if !dm.is_file() {
            return;
        }
        assert_eq!(mods::header(&dm).unwrap().needs, vec!["FalloutNV.esm".to_string()]);
    }
}

#[cfg(test)]
mod step_tests {
    use super::*;

    #[test]
    fn the_built_in_list_is_sound() {
        let steps = parse_steps(STEPS).unwrap();
        // 48, `pictures`, `newer` and `finer`; without `furniture`, which `loot` writes too, and `voicepak`, which `voices` does;
        // and `impactfx` (what shots strike), `imposters`, `moreweapons` and `moresounds` (for older cooks);
        // `props` (what people hold in their idles) and `seams` (the land over its squares' edges).
        // `close` (people's sharper textures, which every cook has).
        assert_eq!(steps.len(), 58);
        let k = |n: &str| steps.iter().position(|s| s.name == n).unwrap();
        for n in ["placedfx", "air", "ambient", "pools", "marks", "pictures", "impactfx"] {
            k(n);
        }
        // Every step waits only for steps above it, so every one gets its turn.
        assert!(steps.iter().enumerate().all(|(i, s)| s.after.iter().all(|&a| a < i)));
        let after = |n: &str| steps[k(n)].after.iter().map(|&a| steps[a].name.as_str()).collect::<Vec<_>>();
        assert_eq!((after("gamesnap"), after("survey")), (vec!["logic"], vec!["logic"]));
        // The cells leave out what the objects' lists name, and those need the survey's.
        assert_eq!((after("objects"), after("destruct"), after("world")), (vec!["survey"], vec!["objects"], vec!["destruct"]));
        // Who carries what is read by the arms, and the stances go into the weapons' files.
        assert_eq!((after("arms"), after("creatureattacks")), (vec!["hostility", "weapons"], vec!["actors", "weapons"]));
        // The packing waits for every step but the one that goes by the pack.
        assert_eq!((steps[k("texpak")].after.len(), after("close"), after("finer"), k("finer")), (k("texpak"), vec!["texpak"], vec!["close"], steps.len() - 1));
        assert!(steps[k("achievements")].optional);
        assert!(kitchen::READS.iter().all(|(n, _)| steps.iter().any(|s| s.name == *n)));
    }

    #[test]
    fn another_copy_is_noticed_and_an_older_cookers_manifest_kept() {
        let (old, new) = ("data D\nplugins a\nplugin a 5\ncooker 0.0.9\n", "data D\nplugins a\nplugin a 5\narchive 9 fallout - meshes.bsa\ncooker 0.1.0\n");
        assert!(!another_copy(old, new) && !another_copy(new, new));
        assert!(!another_copy(new, &new.replace("data D", "data E:/moved")));
        assert!(another_copy(new, &new.replace("archive 9", "archive 8")) && another_copy(old, &new.replace("a 5", "a 6")));
    }

    #[test]
    fn mods_beside_the_games_files_are_no_other_copy() {
        let was = "plugins FalloutNV.esm\nplugin FalloutNV.esm 5\ntext 1252\narchive 9 fallout - meshes.bsa\narchive 3 deadmoney - main.bsa\n";
        let with = format!("{was}archive 1 fallout - ai!.bsa\narchive 7 falloutnv_better.bsa\n");
        assert!(!another_copy(was, &with) && !another_copy(&with, was) && !another_game(was, &with));
        // The archives packed anew: a finished cook stands, one that was only begun would be of two copies.
        let packed = was.replace("archive 9", "archive 20");
        assert!(another_copy(was, &packed) && !another_game(was, &packed));
        assert!(another_game(was, &was.replace("esm 5", "esm 6")) && another_game(was, &was.replace("1252", "1251")));
    }

    #[test]
    fn the_player_has_two_choices_and_clean_leaves_no_larger_textures() {
        assert_eq!((for_gameos(None), for_gameos(Some("gameos")), for_gameos(Some("clean"))), (Ok(false), Ok(true), Ok(false)));
        assert!(for_gameos(Some("both")).is_err());
        let d = std::env::temp_dir().join(format!("nvv-two-{}", std::process::id()));
        let (out, card) = (d.join("out"), d.join("card"));
        for f in [&out, &card] {
            std::fs::create_dir_all(f.join("textures")).unwrap();
            std::fs::create_dir_all(f.join("_work/done")).unwrap();
            for n in ["textures/fine.idx", "textures/fine.0.pak", "textures/near.pak", "_work/done/finer", "_work/done/texpak"] {
                std::fs::write(f.join(n), "x").unwrap();
            }
        }
        tidy_finer(&out, &card);
        assert_eq!(layer::finer_files(&card).len(), 2, "a cook for GameOS keeps them on the card");
        assert!(kitchen::leave_out_finer(&out).unwrap());
        assert!(layer::finer_files(&out).is_empty() && !out.join("_work/done/finer").exists());
        assert!(out.join("textures/near.pak").is_file() && out.join("_work/done/texpak").is_file());
        assert!(!kitchen::leave_out_finer(&out).unwrap(), "nothing left to take");
        tidy_finer(&out, &card);
        assert!(layer::finer_files(&card).is_empty() && card.join("textures/near.pak").is_file());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_copy_knows_what_it_writes_and_a_missing_vita_is_an_error() {
        let d = std::env::temp_dir().join(format!("nvv-room-{}", std::process::id()));
        for (f, n) in [("a/same", 5), ("a/grown", 9), ("a/new", 3), ("b/same", 5), ("b/grown", 4), ("a/_work/x", 99), ("b/other", 7)] {
            std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
            std::fs::write(d.join(f), vec![0; n]).unwrap();
        }
        assert_eq!(to_write(&d.join("a"), &d.join("b")), (12, 8));
        std::fs::remove_dir_all(&d).unwrap();
        assert!(card_to_copy(Some("xx".to_string()), true, false).is_err());
        assert_eq!(card_to_copy(Some("xx".to_string()), true, true), Ok(None));
    }

    #[test]
    fn a_list_naming_an_unknown_step_is_refused() {
        assert!(parse_steps("a tool\nb[c] tool").is_err());
        assert!(parse_steps("a tool\nb[a tool").is_err());
        assert!(parse_steps("a").is_err());
    }
}
