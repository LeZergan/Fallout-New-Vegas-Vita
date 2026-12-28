// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! Runs the steps: the plain game's cook, and a set of mods' over it.

use crate::mods::Set;
use crate::{achievements, duration, find::free_bytes, full_weapons, has_weapon_motion, is_done, layer, logic, manifest_text, parse_steps, report, schedule, speed, State, Step};
use nvv_cooked::{files, lists};
use std::collections::{BTreeMap, VecDeque};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// About how much room the plain cook takes (bytes), its work files besides.
pub const ROOM_NEEDED: u64 = 14 << 30;
/// Goes up when mods have to be cooked again though they are the same.
const FORMAT: u32 = 4;
/// No step begins with less room than this (bytes): a tool that fills the drive ends in the middle of a file.
const ROOM_LEAST: u64 = 2 << 30;

/// For mods without a plugin: what in the game's files each step reads. A step that is not here reads records
/// alone, which such mods leave as they are.
pub const READS: [(&str, &[&str]); 39] = [
    ("seams", &["textures\\"]),
    ("props", &["meshes\\", "textures\\"]),
    ("pictures", &["textures\\"]),
    ("world", &["meshes\\", "textures\\", "trees\\", "lodsettings\\", "sound\\fx\\"]),
    ("objects", &["meshes\\", "sound\\"]),
    ("destruct", &["meshes\\"]),
    ("pools", &["meshes\\"]),
    ("actors", &["meshes\\", "textures\\characters\\", "sound\\fx\\"]),
    ("weapons", &["meshes\\", "sound\\fx\\"]),
    ("scopes", &["meshes\\"]),
    ("blastfx", &["meshes\\", "textures\\effects\\"]),
    ("placedfx", &["meshes\\", "textures\\effects\\"]),
    ("impactfx", &["meshes\\", "textures\\"]),
    ("firstperson", &["meshes\\", "textures\\characters\\"]),
    ("arms", &["meshes\\", "sound\\fx\\"]),
    ("pipboy", &["meshes\\", "textures\\pipboy3000\\", "textures\\interface\\"]),
    ("footsteps", &["sound\\fx\\"]),
    ("marks", &["meshes\\", "textures\\decals\\", "textures\\effects\\"]),
    ("loot", &["meshes\\", "sound\\"]),
    ("loose", &["meshes\\"]),
    ("opening", &["meshes\\"]),
    ("lockpick", &["meshes\\"]),
    ("gore", &["meshes\\", "textures\\"]),
    ("bodies", &["meshes\\"]),
    ("imposters", &["meshes\\", "textures\\"]),
    ("idles", &["meshes\\"]),
    ("creatureattacks", &["meshes\\"]),
    ("soun", &["sound\\"]),
    ("levels", &["sound\\"]),
    ("moreweapons", &["meshes\\", "sound\\fx\\"]),
    ("moresounds", &["meshes\\", "sound\\"]),
    ("ambient", &["sound\\"]),
    ("air", &["textures\\interface\\"]),
    ("imads", &["textures\\"]),
    ("weatherfx", &["meshes\\", "sound\\", "textures\\sky\\", "textures\\effects\\"]),
    ("creator", &["meshes\\", "textures\\characters\\"]),
    ("music", &["music\\"]),
    ("loading", &["textures\\", "music\\", "menus\\"]),
    ("lockmat", &["textures\\"]),
];
/// And those of the voices, which a plugin that only names voices the game has does not need either.
const VOICES: [&str; 2] = ["voices", "lips"];

/// Whether `step` has to run for mods with these files (lower case, `\`).
fn needed(step: &str, plugins: bool, files: &[String]) -> bool {
    let any = |starts: &[&str]| files.iter().any(|f| starts.iter().any(|s| f.starts_with(s)));
    match step {
        "texpak" => true,
        "achievements" | "newer" => false,
        "pictures" | "close" | "finer" => any(&["textures\\"]),
        v if VOICES.contains(&v) => any(&["sound\\voice\\"]),
        _ if plugins => true,
        "radio" => any(&["sound\\songs\\"]),
        s => READS.iter().any(|(n, starts)| *n == s && any(starts)),
    }
}

pub struct Kitchen {
    /// Where this PC's times are kept.
    pub settings: PathBuf,
    /// The mods unpacked, and what is to know of them besides (`<mods folder>/_work`).
    pub mods_work: PathBuf,
    pub schemas: PathBuf,
    pub data: PathBuf,
    pub steps: String,
    pub jobs: usize,
    pub page: fnv_util::text::CodePage,
    /// The player named it: mods do not change it.
    pub fixed: bool,
    pub verbose: bool,
    /// The game's own loose files count (a translated copy's fonts and songs): for its mods too.
    pub loose: bool,
    /// The larger textures too.
    pub finer: bool,
}

/// One cook.
struct Cook<'a> {
    k: &'a Kitchen,
    out: &'a Path,
    plugins: &'a [&'a str],
    /// The plain cook under the mods.
    under: Option<&'a Path>,
    log: Mutex<Option<std::fs::File>>,
    log_dir: &'a Path,
}

/// About how much more room the cook in `out` may take (bytes): less when a part of it is there.
pub fn room_needed(out: &Path) -> u64 {
    let there: u64 = layer::files(out).iter().filter_map(|f| std::fs::metadata(out.join(f)).ok()).map(|m| m.len()).sum();
    ROOM_NEEDED.saturating_sub(there).max(ROOM_LEAST)
}

pub fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / (1u64 << 30) as f64)
}

/// Why a cook into a drive with `free` bytes stops here; None: there is room.
fn no_room(out: &Path, free: Option<u64>) -> Option<String> {
    let free = free.filter(|f| *f < ROOM_LEAST)?;
    Some(format!("Only {} are free on the drive of {}. Make room, or save to another drive.", gib(free), out.display()))
}

fn said(path: &Path) -> impl Fn(std::io::Error) -> String + '_ {
    move |e| format!("{}: {e}", path.display())
}

impl Kitchen {
    /// Cooks the plain game into `out`: the steps not done yet. False when the packing was left for later (a step
    /// run alone). `anew`: a finished cook of another copy may be replaced.
    pub fn game(&self, out: &Path, plugins: &[&str], from: Option<&str>, only: Option<&str>, anew: bool) -> Result<bool, String> {
        let done_dir = out.join(layer::WORK).join("done");
        std::fs::create_dir_all(&done_dir).map_err(said(&done_dir))?;
        let manifest = manifest_text(&self.data, plugins, self.page);
        let kept = out.join("cook-manifest.txt");
        let old = std::fs::read_to_string(&kept).unwrap_or_default();
        // A finished cook is never thrown away unasked; only one that is not whole may be mixed of two copies.
        let whole = out.join(files::COOK_ID_FILE).is_file();
        if whole && !anew && crate::another_game(&old, &manifest) {
            return Err(format!("The cook in {} is whole, and it was made from another copy of the game. Nothing was changed. Choose that copy, or another folder; --new-game cooks this one in its place.", out.display()));
        }
        let other = if whole { crate::another_game } else { crate::another_copy };
        if other(&old, &manifest) {
            println!("\nThe game's files are not those of the last cook: it is cooked anew.");
            clear(out);
            std::fs::create_dir_all(&done_dir).map_err(said(&done_dir))?;
        }
        std::fs::write(&kept, &manifest).map_err(said(&kept))?;
        // The Vita reads its text in the same code page.
        nvv_cooked::text::write(out, self.page).map_err(said(out))?;
        let list = out.join(files::PLUGINS_FILE);
        std::fs::write(&list, plugins.iter().map(|p| format!("{p}\n")).collect::<String>()).map_err(said(&list))?;

        if !self.finer && only.is_none() && leave_out_finer(out)? {
            println!("The GameOS textures of the last cook were taken away.");
        }
        let mut steps = parse_steps(&self.steps)?;
        let (mut state, deferred) = schedule(&mut steps, out, &done_dir, only, from).map_err(said(&done_dir))?;
        for (s, st) in steps.iter().zip(&mut state) {
            // For mods alone.
            if (s.name == "pictures" || s.name == "finer" && !self.finer) && only.is_none() {
                *st = State::Done;
            }
        }
        let id = out.join(files::COOK_ID_FILE);
        if state.iter().all(|s| *s == State::Done) {
            println!("\nThe game is cooked already: {}", out.display());
        } else {
            println!("\nCooking the game into {}", out.display());
            let need = room_needed(out);
            if let Some(free) = free_bytes(out).filter(|f| *f < need) {
                println!("Warning: {} are free there, and about {} may be needed. It stops by itself before the drive is full.", gib(free), gib(need));
            }
            let _ = std::fs::remove_file(&id);
            // The tools read and write single files.
            nvv_cooked::datapack::unpack(out).map_err(said(out))?;
            let cook = Cook { k: self, out, plugins, under: None, log: log(out), log_dir: out };
            cook.run(&steps, state, Some(&done_dir)).map_err(|e| format!("{e}\nRun the cooker again to go on from there (what is done is kept)."))?;
            // The logic copies are work files: dropped once every step is done.
            if steps.iter().all(|s| s.name == "pictures" || s.name == "finer" || done_dir.join(&s.name).exists() || self.tried(out, &s.name)) {
                let _ = std::fs::remove_dir_all(out.join(layer::WORK).join("logic"));
            }
            if deferred {
                println!("Weapons changed. Run --only texpak before copying the cooked data.");
                return Ok(false);
            }
        }
        if !id.is_file() {
            // What it is made of, for the game's log.
            let made: BTreeMap<String, u32> = std::fs::read_dir(&done_dir).map_err(said(&done_dir))?.flatten().filter_map(|e| Some((e.file_name().into_string().ok()?, crate::made(&e.path())?))).collect();
            let parts = out.join(nvv_cooked::parts::FILE);
            std::fs::write(&parts, nvv_cooked::parts::text(&made)).map_err(said(&parts))?;
            std::fs::write(&id, format!("{}\n", layer::cook_id(out).map_err(said(out))?)).map_err(said(&id))?;
        }
        together(out)?;
        Ok(true)
    }

    /// How the plain game's cook in `out` stands: None when there is none, it is not finished, or it is of another
    /// copy of the game. Else it is whole and is played as it is: the steps this cooker has that it was made without.
    pub fn standing(&self, out: &Path, plugins: &[&str]) -> Result<Option<Vec<String>>, String> {
        let old = std::fs::read_to_string(out.join("cook-manifest.txt")).unwrap_or_default();
        if old.is_empty() || !out.join(files::COOK_ID_FILE).is_file() || crate::another_game(&old, &manifest_text(&self.data, plugins, self.page)) {
            return Ok(None);
        }
        let done = out.join(layer::WORK).join("done");
        let lacks = |s: &Step| !s.optional && s.name != "pictures" && (s.name != "finer" || self.finer && self.tried(out, "finer")) && !is_done(s, &done);
        Ok(Some(parse_steps(&self.steps)?.into_iter().filter(lacks).map(|s| s.name).collect()))
    }

    /// Whether the folder `card` holds a whole cook of this game that mods can be cooked over: the game's data as it
    /// was copied to the Vita, which says nothing of how it was made, when there is none on the PC any more.
    pub fn stands_on(&self, card: &Path, plugins: &[&str]) -> bool {
        let text = |f: &str| std::fs::read_to_string(card.join(f)).unwrap_or_default();
        let same = text(files::PLUGINS_FILE).lines().map(str::trim).filter(|l| !l.is_empty()).eq(plugins.iter().copied());
        let page = fnv_util::text::CodePage::from_name(text(nvv_cooked::text::FILE).trim()).unwrap_or_default();
        same && page == self.page && card.join(files::COOK_ID_FILE).is_file() && nvv_cooked::whole::missing(card).is_none()
    }

    /// Whether this making of the step `name` failed in the finished cook `out`, which was made without it.
    fn tried(&self, out: &Path, name: &str) -> bool {
        let rev = std::fs::read_to_string(out.join(layer::WORK).join(LEFT_OUT).join(name)).ok().and_then(|t| t.trim().parse::<u32>().ok());
        rev.is_some() && parse_steps(&self.steps).is_ok_and(|l| l.iter().any(|s| s.name == name && rev == Some(s.rev)))
    }

    /// About how many seconds adding `lacks` ([`Kitchen::standing`]) to a finished cook takes: those steps, and the
    /// packing after them.
    pub fn update_takes(&self, lacks: &[String]) -> f32 {
        let Ok(steps) = parse_steps(&self.steps) else { return 0.0 };
        let runs = |s: &Step| lacks.contains(&s.name) || s.name == "texpak" || s.name == "close" || s.name == "finer" && self.finer;
        let state: Vec<State> = steps.iter().map(|s| if runs(s) { State::Waiting } else { State::Done }).collect();
        let times = report::Times::read(&self.settings, "game");
        report::Pace::new().left(&steps, &state, &first(&steps, &times), &times, self.jobs)
    }

    /// Whether the cook in `out` says which steps it is made of (a copy without its work folder does not).
    pub fn marked(&self, out: &Path) -> bool {
        // (`finer` alone may have been made later, over a copy: [`Kitchen::choose`].)
        out.join(layer::WORK).join("done").join("world").is_file()
    }

    /// Whether the larger textures in the finished cook `out` are as the player's choice wants them.
    fn as_chosen(&self, out: &Path) -> bool {
        let there = !layer::finer_files(out).is_empty();
        // (A copy of a cook says nothing of its steps: it has all of them when their index, written last, is there.)
        let whole = || out.join(layer::WORK).join("done").join("finer").is_file() || !self.marked(out) && out.join("textures/fine.idx").is_file();
        if self.finer { there && whole() || self.tried(out, "finer") } else { !there }
    }

    /// The player's choice, GameOS or clean, put to work on a finished cook: the larger textures alone are made or
    /// taken away, every other file stays (and with it the cook's id: mods cooked over it stay good).
    pub fn choose(&self, out: &Path, plugins: &[&str]) -> Result<(), String> {
        if self.as_chosen(out) {
            return Ok(());
        }
        if !self.finer {
            leave_out_finer(out)?;
            println!("The GameOS textures were taken away.");
            return Ok(());
        }
        println!("\nMaking the sharper textures for GameOS ...");
        let steps = parse_steps(&self.steps)?;
        let state = steps.iter().map(|s| if s.name == "finer" { State::Waiting } else { State::Done }).collect();
        let done = out.join(layer::WORK).join("done");
        std::fs::create_dir_all(&done).map_err(said(&done))?;
        let _ = std::fs::remove_file(done.join("finer"));
        let cook = Cook { k: self, out, plugins, under: None, log: log(out), log_dir: out };
        match cook.run(&steps, state, Some(&done)) {
            // The game is whole without them.
            Err(e) if no_room(out, free_bytes(out)).is_none() => {
                let s = steps.iter().find(|s| s.name == "finer" && self.tool_there(s)).ok_or(e.clone())?;
                cook.leave_out(s, &e, true);
                Ok(())
            }
            r => r.map(|_| ()),
        }
    }

    /// For the window, before anything is cooked: whether the game is cooked in `out` already, about how long
    /// what is missing takes, and whether the data there is of another copy. A whole cook is ready whatever steps
    /// this cooker has besides ([`Kitchen::standing`]).
    pub fn look(&self, out: &Path, plugins: &[&str]) -> Result<(bool, f32, bool), String> {
        if self.standing(out, plugins)?.is_some() {
            let ready = self.as_chosen(out);
            return Ok((ready, if ready || !self.finer { 0.0 } else { report::Times::read(&self.settings, "game").of("finer") }, false));
        }
        let steps = parse_steps(&self.steps)?;
        let done = out.join(layer::WORK).join("done");
        let old = std::fs::read_to_string(out.join("cook-manifest.txt")).unwrap_or_default();
        let other = crate::another_copy(&old, &manifest_text(&self.data, plugins, self.page));
        let state: Vec<State> = steps.iter().map(|s| if s.name == "pictures" || s.name == "finer" && !self.finer || s.optional || (!other && is_done(s, &done)) { State::Done } else { State::Waiting }).collect();
        let times = report::Times::read(&self.settings, "game");
        Ok((false, report::Pace::new().left(&steps, &state, &first(&steps, &times), &times, self.jobs), other))
    }

    /// About how many seconds a mod with a plugin takes on this PC; one of pictures alone takes less.
    pub fn mods_take(&self) -> f32 {
        let Ok(steps) = parse_steps(&self.steps) else { return 0.0 };
        let state: Vec<State> = steps.iter().map(|s| if s.optional { State::Done } else { State::Waiting }).collect();
        let times = report::Times::read(&self.settings, "mods");
        report::Pace::new().left(&steps, &state, &first(&steps, &times), &times, self.jobs)
    }

    /// Cooks `set` over the plain game's cook in `base` into its own folder of `dir`; what the cooker needs of it
    /// besides stays in [`Kitchen::mods_work`]. Its folder.
    pub fn mods(&self, base: &Path, dir: &Path, own: &[&str], set: &Set) -> Result<PathBuf, String> {
        let t = Instant::now();
        let (to, private) = (dir.join(&set.id), self.mods_work.join(&set.id));
        let base_id = std::fs::read_to_string(base.join(files::COOK_ID_FILE)).map_err(said(base))?.trim().to_string();
        let page = self.page_with(own, set);
        let stamp = format!("format {FORMAT}\nover {base_id}\ntext {}\n{}", page.number(), set.stamp(&self.data));
        let kept = private.join("stamp.txt");
        // What was left out of it, with the making of the step that failed: another making may do better.
        let lacked = private.join("left-out.txt");
        let steps = parse_steps(&self.steps)?;
        let same = |l: &str| l.split_once(' ').is_some_and(|(n, r)| steps.iter().any(|s| s.name == n && r == s.rev.to_string()));
        let tried = std::fs::read_to_string(&lacked).unwrap_or_default().lines().all(same);
        if tried && to.join(files::LAYER_FILE).is_file() && std::fs::read_to_string(&kept).is_ok_and(|s| s == stamp) {
            println!("\nThe mods are cooked already: {}", to.display());
            layer::finer_kept(&to, &private.join("finer"), self.finer).map_err(said(&to))?;
            return Ok(to);
        }
        if own.len() + set.order.len() > 254 {
            return Err(format!("{} plugins are more than the game can load (254)", own.len() + set.order.len()));
        }
        println!("\nCooking the mods ({}) into {}", set.title, to.display());
        let stood = layer::standing(base);
        let work = private.join("cook");
        if work.exists() {
            std::fs::remove_dir_all(&work).map_err(said(&work))?;
        }
        std::fs::create_dir_all(&work).map_err(said(&work))?;
        layer::seed(base, &work).map_err(said(&work))?;
        // A translation: its text is read in its own code page, by the tools and on the Vita.
        if page != self.page {
            println!("Text of the mods: {page} (the plain game's stays {})", self.page);
        }
        std::env::set_var(fnv_util::text::ENV, page.number().to_string());
        nvv_cooked::text::write(&work, page).map_err(said(&work))?;
        // What the tools go by (nvv_cook::over, fnv_vfs::layers, nvv_cooked::files).
        let roots: Vec<String> = set.mods.iter().map(|m| m.root.to_string_lossy().into_owned()).collect();
        std::env::set_var(fnv_vfs::layers::ENV, roots.join("|"));
        std::env::set_var("NVV_COOK_BASE", base);
        std::env::set_var("NVV_COOK_OUT", &work);
        // (With a plugin of the game's own that a mod brings another of.)
        let changed = own.iter().filter(|o| set.mods.iter().any(|m| m.plugins.iter().any(|p| p.eq_ignore_ascii_case(o)))).map(|o| o.to_string());
        let changed: Vec<String> = changed.chain(set.order.iter().cloned()).collect();
        std::env::set_var("NVV_MOD_PLUGINS", changed.join("|"));
        if set.installed {
            std::env::set_var("NVV_MOD_DATA", &self.data);
        } else {
            // (Another set may have been cooked before in this run.)
            std::env::remove_var("NVV_MOD_DATA");
        }
        if set.installed || self.loose {
            std::env::set_var(fnv_vfs::layers::LOOSE_ENV, "1");
        } else {
            std::env::remove_var(fnv_vfs::layers::LOOSE_ENV);
        }
        let plugins: Vec<&str> = own.iter().copied().chain(set.order.iter().map(String::as_str)).collect();
        let theirs = set.files(&self.data);
        let state = steps.iter().map(|s| if needed(&s.name, !changed.is_empty() || page != self.page, &theirs) { State::Waiting } else { State::Done }).collect();
        let cook = Cook { k: self, out: &work, plugins: &plugins, under: Some(base), log: log(&private), log_dir: &private };
        let left = cook.run(&steps, state, None)?;

        if layer::standing(base) != stood {
            return Err(format!("the game's own cook in {} was changed while the mods were cooked; close whatever else writes there, then cook the game again", base.display()));
        }
        let keep = layer::differing(&work, base);
        let shown = set.mods.iter().map(|m| m.name.clone()).chain(set.installed.then(|| "from the game's folder".to_string()));
        let about = format!("name {}\n{}", set.title, shown.map(|m| format!("mod {m}\n")).collect::<String>());
        let list = plugins.iter().map(|p| format!("{p}\n")).collect();
        // From here on the folder is of this set, whole or not: the last one's word on it goes first.
        let _ = std::fs::remove_file(&kept);
        let size = layer::write(&work, &to, &keep, &base_id, &[(files::PLUGINS_FILE, list)], &about).map_err(said(&to))?;
        if let Some(mib) = layer::too_large(&to) {
            println!("  Note: these mods' textures are {mib} MB. The Vita has room for a few tens at a time and shows the rest smaller; fewer or lighter texture mods look better.");
        }
        // The larger textures are made either way and laid aside when they are not wanted: the choice can change
        // without cooking.
        let aside = private.join("finer");
        if aside.exists() {
            std::fs::remove_dir_all(&aside).map_err(said(&aside))?;
        }
        layer::finer_kept(&to, &aside, self.finer).map_err(said(&to))?;
        std::fs::write(&lacked, left.iter().map(|(n, r)| format!("{n} {r}\n")).collect::<String>()).map_err(said(&lacked))?;
        std::fs::write(&kept, stamp).map_err(said(&kept))?;
        if std::env::var_os("NVV_KEEP_WORK").is_none() {
            let _ = std::fs::remove_dir_all(&work);
        }
        println!("The mods are cooked in {}: {} files, {:.1} MiB.", duration(t.elapsed().as_secs_f32()), keep.len(), size as f64 / f64::from(1 << 20));
        Ok(to)
    }
}

impl Kitchen {
    /// The code page of the text with `set` over the game: the player's word, else read from the plugins as they
    /// are with the mods, else the game's own.
    fn page_with(&self, own: &[&str], set: &Set) -> fnv_util::text::CodePage {
        if self.fixed || set.mods.iter().all(|m| m.plugins.is_empty()) && set.order.is_empty() {
            return self.page;
        }
        let roots: Vec<PathBuf> = set.mods.iter().map(|m| m.root.clone()).collect();
        let all = own.iter().copied().chain(set.order.iter().map(String::as_str));
        crate::guessed_page(all.map(|p| fnv_vfs::layers::file_in(&self.data, &roots, p))).map_or(self.page, |g| g.0)
    }
}

/// Puts the cook's single files into its pack, those that are not in it yet.
pub fn together(out: &Path) -> Result<(), String> {
    let t = Instant::now();
    if let Some(m) = nvv_cooked::datapack::write(out, out, true).map_err(said(out))? {
        println!("{} files put into {} ({:.0} MiB; {} big lists ready to use), in {}.", m.files, m.parts + 1, m.bytes as f64 / f64::from(1 << 20), m.tables, duration(t.elapsed().as_secs_f32()));
    }
    Ok(())
}

/// The steps in the order they are begun: first the one that the longest row of steps waits for.
fn first(steps: &[Step], times: &report::Times) -> Vec<usize> {
    let mut behind = vec![0.0f32; steps.len()];
    // (A step stands below those it waits for.)
    for k in (0..steps.len()).rev() {
        behind[k] += times.of(&steps[k].name);
        for &a in &steps[k].after {
            behind[a] = behind[a].max(behind[k]);
        }
    }
    let mut order: Vec<usize> = (0..steps.len()).collect();
    order.sort_by(|&a, &b| behind[b].total_cmp(&behind[a]));
    order
}

/// Removes what a cook wrote into `out`, and nothing else there.
fn clear(out: &Path) {
    let made = [
        "_work/done", "_work/left-out", "_work/lists", "_work/logic", "_work/lying-of.txt", "_work/lying-loose.txt", "_work/data-was.idx", "_work/data-was.txt", "actors", "collision", "combat", "data", "dialogue", "distant", "exterior", "interiors", "lips", "fx", "map", "music", "nav", "packs", "radio", "sky", "sound",
        "textures", "ui", "voice", "water", "weapon", "world",
    ];
    for d in made {
        let _ = if d.contains(".") { std::fs::remove_file(out.join(d)) } else { std::fs::remove_dir_all(out.join(d)) };
    }
    let _ = std::fs::remove_file(out.join(files::COOK_ID_FILE));
}

/// Takes the larger textures out of a cook, and the mark that they were made; whether there were any.
pub fn leave_out_finer(out: &Path) -> Result<bool, String> {
    let there = layer::finer_files(out);
    for f in &there {
        std::fs::remove_file(f).map_err(said(f))?;
    }
    for d in ["done", LEFT_OUT] {
        let _ = std::fs::remove_file(out.join(layer::WORK).join(d).join("finer"));
    }
    Ok(!there.is_empty())
}

/// One line of progress for the window: seconds gone and left, steps, what the tools have used, their names.
pub fn progress(u: speed::Used, gone: f32, left: f32, done: usize, whole: usize, names: &[&str]) {
    let values = [format!("{gone:.1}"), format!("{left:.1}"), done.to_string(), whole.to_string(), u.read.to_string(), u.written.to_string(), format!("{:.2}", u.processor), u.memory.to_string(), names.join(",")];
    report::tell("at", &values.iter().map(String::as_str).collect::<Vec<_>>());
}

fn log(dir: &Path) -> Mutex<Option<std::fs::File>> {
    Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(dir.join("cook-log.txt")).ok())
}

/// Below the work folder: a file for each step the cook was finished without, with its making.
const LEFT_OUT: &str = "left-out";
const CRASHED: &str = "the program was ended by Windows";

/// Whether a step may have failed for a reason that passes: a file held by another program for a moment (an
/// antivirus), too little memory beside the other steps, a program ended by Windows.
fn passing(why: &str) -> bool {
    ["(os error 5)", "(os error 8)", "(os error 32)", "(os error 33)", "(os error 1450)", "(os error 1455)", "memory allocation of", CRASHED].iter().any(|w| why.contains(w))
}

/// What the game is played without when the step `name` fails, in the player's words; None for the steps without
/// which it is no game (its database, places, people, weapons, conversations, paths).
fn can_lack(name: &str) -> Option<&'static str> {
    Some(match name {
        "music" => "the music",
        "radio" => "the radio",
        "voices" => "the voices",
        "lips" => "the lips' movements",
        "ambient" | "soun" | "moresounds" => "some sounds",
        "levels" => "the sounds' own loudness",
        "footsteps" => "footsteps",
        "scopes" => "the scopes' pictures",
        "blastfx" | "impactfx" | "placedfx" => "some particles (sparks, smoke, fire)",
        "marks" => "marks of shots",
        "gore" | "bodies" => "torn limbs and how the dead fall",
        "idles" => "people's idle gestures",
        "props" => "what people hold in their gestures",
        "seams" => "the ground's smooth edges",
        "creatureattacks" => "some creatures' attacks",
        "moreweapons" => "the companions' own weapons",
        "spawns" => "some people the game brings in later",
        "imposters" => "some buildings seen from far off",
        "pools" => "some pools of water",
        "lamps" => "lamps' light",
        "air" | "imads" | "weatherfx" => "some of the weather and screen effects",
        "loading" => "the loading pictures",
        "cjkfont" => "Chinese letters",
        "lockmat" => "the lock's metal",
        "newer" | "close" | "finer" => "the sharper textures",
        _ => return None,
    })
}

impl Kitchen {
    /// Whether the step's program, this one, is still there (an antivirus may take it away while it cooks).
    fn tool_there(&self, s: &Step) -> bool {
        s.tool.starts_with('@') || std::env::current_exe().is_ok_and(|e| e.is_file())
    }
}

impl Cook<'_> {
    /// Says and notes that the step `s` failed and the game goes without it; with `mark` in the cook's own folder.
    fn leave_out(&self, s: &Step, e: &str, mark: bool) {
        let what = can_lack(&s.name).unwrap_or(&s.name);
        println!("  {} failed, and is left out: {what}. What it said is in {}", s.name, self.log_dir.join("cook-log.txt").display());
        self.note(&format!("== {} is left out: {e}", s.name));
        report::tell("left", &[what]);
        if mark {
            let d = self.out.join(layer::WORK).join(LEFT_OUT);
            let _ = std::fs::create_dir_all(&d).and_then(|()| std::fs::write(d.join(&s.name), s.rev.to_string()));
        }
    }

    /// Runs the steps waiting, side by side as far as they do not need each other. The steps left out, each with its
    /// making, or 0 where it may go well the next time.
    fn run(&self, steps: &[Step], mut state: Vec<State>, done_dir: Option<&Path>) -> Result<Vec<(String, u32)>, String> {
        let whole = state.iter().filter(|s| **s == State::Waiting).count();
        // The log is what a player sends when something went wrong.
        self.note(&format!("== Fallout: New Vegas Cooker {}: {whole} steps, {} side by side, {} free; {}", env!("CARGO_PKG_VERSION"), self.k.jobs, free_bytes(self.out).map_or("?".to_string(), gib), self.plugins.join(" ")));
        let logic_dir = self.out.join(layer::WORK).join("logic");
        let live = std::io::stdout().is_terminal();
        let mut times = report::Times::read(&self.k.settings, if self.under.is_some() { "mods" } else { "game" });
        let order = first(steps, &times);
        let mut pace = report::Pace::new();
        let mut told = Instant::now();
        report::tell("cook", &[if self.under.is_some() { "mods" } else { "game" }]);
        let (start, mut running) = (Instant::now(), Vec::<usize>::new());
        let mut failed: Option<(usize, String)> = None;
        let (mut without, mut left) = (Vec::new(), Vec::new());
        let mut again: Vec<usize> = Vec::new();
        std::thread::scope(|scope| {
            let (tx, rx) = std::sync::mpsc::channel();
            loop {
                // A step that failed lets those running end, and starts no other.
                // (One that is tried again has the PC to itself.)
                while failed.is_none() && running.len() < self.k.jobs && !running.iter().any(|r| again.contains(r)) {
                    let ready = |k: &usize| state[*k] == State::Waiting && steps[*k].after.iter().all(|&a| state[a] == State::Done) && (running.is_empty() || !again.contains(k));
                    let Some(k) = order.iter().copied().find(ready) else { break };
                    let s = &steps[k];
                    if let Some(why) = no_room(self.out, free_bytes(self.out)) {
                        failed = Some((k, why));
                        break;
                    }
                    // A step reading the logic plugins where they are not (dropped after a whole cook, or not
                    // needed by the mods): they are made first (a second's work).
                    if s.tool != "@logic" && s.args.iter().any(|a| a.contains("{logic}")) && !logic_dir.join(self.plugins[0]).is_file() {
                        if let Err(e) = logic::write(&self.k.data, &logic_dir, self.plugins) {
                            failed = Some((k, e));
                            break;
                        }
                    }
                    state[k] = State::Running;
                    running.push(k);
                    pace.running.push((k, Instant::now()));
                    let tx = tx.clone();
                    scope.spawn(move || {
                        let t = Instant::now();
                        let _ = tx.send((k, self.step(s), t.elapsed().as_secs_f32()));
                    });
                }
                if running.is_empty() {
                    break;
                }
                if report::on() && (told.elapsed() >= Duration::from_millis(900) || pace.running.len() != running.len() || told < start) {
                    told = Instant::now();
                    let names: Vec<&str> = running.iter().map(|&k| steps[k].name.as_str()).collect();
                    let left = pace.left(steps, &state, &order, &times, self.k.jobs);
                    let done = whole - state.iter().filter(|st| **st != State::Done).count();
                    progress(speed::used(), start.elapsed().as_secs_f32(), left, done, whole, &names);
                }
                let (k, result, secs) = match rx.recv_timeout(Duration::from_secs(1)) {
                    Ok(r) => r,
                    Err(RecvTimeoutError::Timeout) => {
                        if live {
                            let names: Vec<&str> = running.iter().map(|&k| steps[k].name.as_str()).collect();
                            let line = format!("  {}  now: {}", duration(start.elapsed().as_secs_f32()), names.join(", "));
                            print!("\r{:<78.78}", line);
                            let _ = std::io::stdout().flush();
                        }
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                running.retain(|r| *r != k);
                pace.done(k, times.of(&steps[k].name), secs);
                state[k] = State::Done;
                let s = &steps[k];
                let done = whole - state.iter().filter(|st| **st != State::Done).count();
                if live {
                    print!("\r{:<78}\r", "");
                }
                match result {
                    Ok(()) => {
                        times.took(&s.name, secs);
                        times.keep();
                        if let Some(d) = done_dir {
                            let _ = std::fs::write(d.join(&s.name), crate::mark(s, secs));
                            let _ = std::fs::remove_file(self.out.join(layer::WORK).join(LEFT_OUT).join(&s.name));
                        }
                        println!("  [{done:2}/{whole}] {} done in {}", s.name, duration(secs));
                        self.note(&format!("{} done in {secs:.0} s", s.name));
                    }
                    Err(e) if failed.is_none() && !again.contains(&k) && passing(&e) => {
                        println!("  {} failed for now; it is tried once more by itself.", s.name);
                        self.note(&format!("== {} is tried again: {e}", s.name));
                        again.push(k);
                        state[k] = State::Waiting;
                    }
                    // The game does without it: better a cook that lacks it than none. (Not where every step would fail, nor a step asked for by itself.)
                    Err(e) if whole > 1 && can_lack(&s.name).is_some() && no_room(self.out, free_bytes(self.out)).is_none() && self.k.tool_there(s) => {
                        self.leave_out(s, &e, done_dir.is_some());
                        left.push((s.name.clone(), if passing(&e) { 0 } else { s.rev }));
                    }
                    Err(e) if s.optional => {
                        self.note(&format!("{}: {e}", s.name));
                        without.push(s.name.clone());
                    }
                    Err(e) => {
                        if failed.is_none() {
                            if !running.is_empty() {
                                println!("  {} failed; waiting for the others running ...", s.name);
                            }
                            failed = Some((k, e));
                        }
                    }
                }
            }
        });
        if !without.is_empty() && self.under.is_none() {
            println!("  (left out, not needed to play: {})", without.join(", "));
        }
        if let Some((k, e)) = failed {
            self.note(&format!("== stopped at {}: {e}", steps[k].name));
            // A tool that found the drive full says so in Windows' words, or not at all.
            let full = no_room(self.out, free_bytes(self.out)).filter(|w| *w != e).map(|w| format!("\n{w}")).unwrap_or_default();
            return Err(format!("\nStopped at the step {}:\n{e}{full}\nAll it said is in {}", steps[k].name, self.log_dir.join("cook-log.txt").display()));
        }
        // Steps run alone, without the packing: the lists are joined here.
        if steps.iter().zip(&state).all(|(s, _)| s.name != "texpak") || done_dir.is_some_and(|d| !d.join("texpak").exists()) {
            self.join(steps)?;
        }
        Ok(left)
    }

    fn join(&self, steps: &[Step]) -> Result<(), String> {
        let names: Vec<&str> = steps.iter().map(|s| s.name.as_str()).collect();
        lists::join(self.out, &names, self.under).map_err(|e| format!("the cook's lists: {e}"))
    }

    fn step(&self, s: &Step) -> Result<(), String> {
        let k = self.k;
        let logic_dir = self.out.join(layer::WORK).join("logic");
        let mut args: Vec<String> = Vec::new();
        for a in &s.args {
            if a == "{plugins}" {
                args.extend(self.plugins.iter().map(|p| p.to_string()));
                continue;
            }
            args.push(
                a.replace("{data}", &k.data.to_string_lossy())
                    .replace("{esm}", &k.schemas.join("fnv").to_string_lossy())
                    .replace("{nif}", &k.schemas.join("nif").to_string_lossy())
                    .replace("{out}", &self.out.to_string_lossy())
                    .replace("{logic}", &logic_dir.to_string_lossy()),
            );
        }
        self.note(&format!("== step {} ({} {})", s.name, s.tool, args.join(" ")));
        let lines = match s.tool.as_str() {
            "@achievements" => achievements::schema_file(&crate::find::steam_dirs())
                .ok_or_else(|| "Steam's copy of the game's achievement list is not on this PC".to_string())
                .and_then(|f| achievements::write(&f, self.out))
                .map(|l| vec![l])?,
            "@logic" => logic::write(&k.data, &logic_dir, self.plugins)?,
            tool => {
                lists::begin(self.out, &s.name).map_err(|e| format!("the cook's lists: {e}"))?;
                if tool == "nvv-texpak" {
                    self.join(&parse_steps(&k.steps)?)?;
                }
                self.tool(tool, &args, &s.name)?;
                Vec::new()
            }
        };
        for l in lines {
            self.say(&s.name, &l);
        }
        if full_weapons(s) && self.under.is_none() && !has_weapon_motion(self.out) {
            return Err("no weapon motion found in output. Check the nvv-actors build and source data.".to_string());
        }
        Ok(())
    }

    /// Runs `tool` (this program again, `inside`) with `args` for `step`, its output logged. What it said
    /// last if it fails.
    fn tool(&self, tool: &str, args: &[String], step: &str) -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| format!("this program is not found: {e}"))?;
        if !exe.is_file() {
            return Err(format!("{} is gone: an antivirus program may have taken it away. Download it again", exe.display()));
        }
        let mut command = Command::new(&exe);
        crate::quiet(&mut command).arg("--tool").arg(tool);
        command.env(lists::ENV, step);
        // The small development fixture must never replace a complete cook.
        if step == "weapons" {
            command.env_remove("NVV_WEAPONS_FEW");
        }
        // The packer makes the mods' own packs, and `close` and `finer` go by them; the other tools see the plain cook through theirs.
        if let Some(under) = self.under.filter(|_| tool == "nvv-texpak" || step == "close" || step == "finer") {
            command.env(nvv_cooked::texpak::UNDER_ENV, under).env_remove("NVV_COOK_BASE").env_remove("NVV_COOK_OUT");
        }
        let mut child = command.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("{tool} did not start: {e}"))?;
        speed::tool(&child);
        let (out, err) = (child.stdout.take(), child.stderr.take());
        let watched = speed::watch(&child);
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let streams = [out.map(|o| Box::new(o) as Box<dyn std::io::Read + Send>), err.map(|e| Box::new(e) as Box<dyn std::io::Read + Send>)];
        let mut last: VecDeque<String> = VecDeque::new();
        std::thread::scope(|scope| {
            for r in streams.into_iter().flatten() {
                let tx = tx.clone();
                scope.spawn(move || {
                    use std::io::BufRead;
                    let mut r = std::io::BufReader::new(r);
                    let mut line = Vec::new();
                    while r.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
                        let _ = tx.send(String::from_utf8_lossy(&line).trim_end().to_string());
                        line.clear();
                    }
                });
            }
            drop(tx);
            for l in rx {
                self.say(step, &l);
                last.push_back(l);
                if last.len() > 12 {
                    last.pop_front();
                }
            }
        });
        drop(watched);
        let ended = child.wait().map_err(|e| format!("{tool}: {e}"))?;
        if ended.success() {
            return Ok(());
        }
        self.note(&format!("{tool} ended with {ended}"));
        if ended.code().is_none_or(|c| c < 0) {
            last.push_back(format!("{CRASHED} ({ended})"));
        }
        Err(last.into_iter().map(|l| format!("  {}", l.chars().take(300).collect::<String>())).collect::<Vec<_>>().join("\n"))
    }

    fn say(&self, step: &str, line: &str) {
        if self.k.verbose {
            println!("  {step}: {line}");
        }
        self.note(&format!("{step}: {line}"));
    }

    fn note(&self, line: &str) {
        if let Some(f) = self.log.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = writeln!(f, "{line}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The steps whose tools read a list of another step's (each says so where it reads it).
    #[test]
    fn a_step_waits_for_those_whose_files_it_reads() {
        let steps = parse_steps(crate::STEPS).unwrap();
        let at = |n: &str| steps.iter().position(|s| s.name == n).unwrap();
        fn waits(steps: &[Step], a: usize, b: usize) -> bool {
            steps[a].after.iter().any(|&k| k == b || waits(steps, k, b))
        }
        let reads = [
            ("placedfx", "objects"), ("loot", "objects"), ("destruct", "objects"), ("world", "objects"), ("world", "destruct"), ("loose", "destruct"),
            ("hostility", "actors"), ("arms", "hostility"), ("dialogue", "actors"), ("creatureattacks", "actors"), ("music", "survey"), ("navcook", "survey"), ("placedfx", "survey"),
        ];
        for (a, b) in reads {
            assert!(waits(&steps, at(a), at(b)), "{a} reads what {b} writes");
        }
    }

    /// What may be left out: every one a step of the list, none that another step cannot do without.
    #[test]
    fn a_step_that_fails_is_left_out_or_stops_the_cook() {
        let steps = parse_steps(crate::STEPS).unwrap();
        for n in ["logic", "gamesnap", "survey", "objects", "destruct", "world", "actors", "weapons", "arms", "navcook", "navpieces", "dialogue", "loot", "texpak"] {
            assert!(can_lack(n).is_none() && steps.iter().any(|s| s.name == n), "{n}");
        }
        assert!(steps.iter().filter(|s| can_lack(&s.name).is_some()).count() > 25);
        assert!(passing("x: (os error 32)") && passing("memory allocation of 5 bytes failed") && !passing("panicked: (os error 2)"));
    }

    #[test]
    fn a_cook_stops_before_the_drive_is_full() {
        let out = Path::new("D:/cooked");
        assert!(no_room(out, Some(ROOM_LEAST)).is_none() && no_room(out, None).is_none());
        assert!(no_room(out, Some(3 << 29)).is_some_and(|w| w.contains("1.5 GiB") && w.contains("D:/cooked")));
        assert_eq!(room_needed(Path::new("nowhere")), ROOM_NEEDED);
    }

    #[test]
    fn the_longest_row_of_steps_begins_first() {
        let steps = parse_steps(crate::STEPS).unwrap();
        for kind in ["game", "mods"] {
            let order = first(&steps, &report::Times::read(Path::new("nowhere"), kind));
            let at = |n: &str| order.iter().position(|&k| steps[k].name == n).unwrap();
            assert!(at("logic") < at("survey") && at("actors") < at("dialogue") && at("objects") < at("lockpick") && at("dialogue") < at("texpak"), "{kind}");
            assert!(at("actors") < at("scopes") && at("objects") < at("pools"), "{kind}");
        }
    }

    #[test]
    fn mods_run_only_the_steps_that_read_what_they_change() {
        let run = |plugins: bool, files: &[&str]| -> Vec<String> {
            let files: Vec<String> = files.iter().map(|f| f.to_string()).collect();
            parse_steps(crate::STEPS).unwrap().into_iter().map(|s| s.name).filter(|s| needed(s, plugins, &files)).collect()
        };
        let pictures = run(false, &["textures\\armor\\coat.dds"]);
        assert!(["pictures", "world", "texpak", "finer"].iter().all(|s| pictures.iter().any(|p| p == s)));
        assert!(!["actors", "weapons", "dialogue", "voices", "objects"].iter().any(|s| pictures.iter().any(|p| p == s)), "{pictures:?}");
        assert_eq!(run(false, &["sound\\voice\\falloutnv.esm\\a\\b.ogg"]).iter().filter(|s| VOICES.contains(&s.as_str())).count(), 2);
        let plugin = run(true, &["mod.esp"]);
        assert!(plugin.iter().any(|s| s == "dialogue") && !plugin.iter().any(|s| s == "lips" || s == "pictures"));
    }
}
