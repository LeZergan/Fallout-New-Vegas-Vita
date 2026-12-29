// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! What is looked at before anything is cooked, so that it is said at once and not after ten minutes: whether the
//! game is whole, and the data's folder can be written and is no one else's.

use crate::Step;
use std::path::{Path, PathBuf};

/// Files without which there is nothing to cook (an archive may have been taken apart).
const NEEDED: [&str; 3] = ["FalloutNV.esm", "Fallout - Meshes.bsa", "Fallout - Textures.bsa"];
/// Those the game always has besides: without one, some of its sounds, voices or pictures are missing.
const USUAL: [&str; 4] = ["Fallout - Textures2.bsa", "Fallout - Misc.bsa", "Fallout - Sound.bsa", "Fallout - Voices1.bsa"];

/// The tools the steps name (`--steps`) that this program has not.
pub fn tools(steps: &[Step]) -> Result<(), String> {
    match steps.iter().find(|s| !s.tool.starts_with('@') && !crate::inside::has(&s.tool)) {
        Some(s) => Err(format!("step {}: there is no tool {}", s.name, s.tool)),
        None => Ok(()),
    }
}

fn gone(data: &Path, names: &[&str]) -> Vec<String> {
    names.iter().filter(|n| !data.join(n).is_file() && !crate::find::taken_apart(data, n)).map(|n| n.to_string()).collect()
}

/// What a copy of the game that can be cooked has not, or not whole.
#[derive(Debug, Default, PartialEq)]
pub struct Lacks {
    /// Archives that are not there, and those of which only a part reads: cooked without.
    pub missing: Vec<String>,
    pub damaged: Vec<String>,
    /// Add-ons (their plugins) that are left out whole: the plugin does not read, or the archive with its land and
    /// people does not, and one would walk through nothing there.
    pub add_ons: Vec<String>,
    /// The files of a missing archive lie loose in the Data folder.
    pub loose: bool,
}

impl Lacks {
    /// The same in a sentence or two for the player; empty when nothing is amiss.
    pub fn text(&self) -> String {
        let mut out = Vec::new();
        if !self.add_ons.is_empty() {
            let names: Vec<&str> = self.add_ons.iter().map(|a| a.trim_end_matches(".esm")).collect();
            out.push(format!("Left out, because their files are damaged or not all there: {}.", names.join(", ")));
        }
        if !self.missing.is_empty() {
            out.push(format!("Not in this copy: {}.", self.missing.join(", ")));
        }
        if !self.damaged.is_empty() {
            out.push(format!("Damaged: {}.", self.damaged.join(", ")));
        }
        if !self.missing.is_empty() || !self.damaged.is_empty() {
            out.push("Some sounds, voices or pictures will be missing.".to_string());
        }
        if !out.is_empty() {
            out.push("Let the shop check the game's files, or download them again, to have everything.".to_string());
        }
        out.join(" ")
    }
}

/// The add-ons with a land of their own.
const LANDS: [&str; 4] = ["DeadMoney.esm", "HonestHearts.esm", "OldWorldBlues.esm", "LonesomeRoad.esm"];

/// Whether the game in `data` can be cooked: its plugin and the archives of its models and textures are there and
/// whole. Ok: what else it lacks of itself and of the add-ons `plugins`, which is done without.
pub fn game(data: &Path, plugins: &[&str]) -> Result<Lacks, String> {
    let missing = gone(data, &NEEDED);
    if !missing.is_empty() {
        return Err(format!("The game in {} is not whole: {} missing. If you downloaded or unpacked it in parts, some of it is not there yet. If it is from Steam, GOG or Epic, let that check its files. Then try again.", data.display(), missing.join(" and ")));
    }
    let unread = |n: &str| fnv_bsa::check(data.join(n)).is_err();
    let mut broken: Vec<&str> = NEEDED[1..].iter().copied().filter(|n| data.join(n).is_file() && unread(n)).collect();
    if cut_short(&data.join(NEEDED[0])) {
        broken.push(NEEDED[0]);
    }
    if !broken.is_empty() {
        return Err(format!("The game in {} is damaged: {} ended too early or does not read, and it cannot be cooked without. Download or unpack that again, or let Steam, GOG or Epic check the game's files. Then try again.", data.display(), broken.join(", ")));
    }
    let mut out = Lacks { missing: gone(data, &USUAL), ..Lacks::default() };
    out.loose = NEEDED[1..].iter().chain(&USUAL).any(|n| !data.join(n).is_file() && crate::find::taken_apart(data, n));
    let mut archives: Vec<String> = std::fs::read_dir(data).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.to_ascii_lowercase().ends_with(".bsa")).collect();
    archives.sort();
    out.damaged.extend(archives.iter().filter(|n| USUAL.iter().any(|a| n.eq_ignore_ascii_case(a)) && unread(n)).cloned());
    for p in plugins.iter().filter(|p| !p.eq_ignore_ascii_case("FalloutNV.esm")) {
        let Some(stem) = p.strip_suffix(".esm") else { continue };
        let main = format!("{stem} - Main.bsa");
        let there = data.join(&main).is_file();
        let apart = !there && crate::find::taken_apart(data, &main);
        let bad: Vec<&String> = archives.iter().filter(|n| n.to_ascii_lowercase().starts_with(&format!("{} - ", stem.to_ascii_lowercase())) && unread(n)).collect();
        let no_main = !there && !apart || bad.iter().any(|b| b.eq_ignore_ascii_case(&main));
        if cut_short(&data.join(p)) || no_main && LANDS.contains(p) {
            out.add_ons.push(p.to_string());
            continue;
        }
        out.loose |= apart;
        if !there && !apart {
            out.missing.push(main);
        }
        out.damaged.extend(bad.into_iter().cloned());
    }
    Ok(out)
}

/// Whether the archive or the plugin of the game `p` is not whole.
pub fn damaged(p: &Path) -> bool {
    let is = |e: &str| p.extension().is_some_and(|x| x.eq_ignore_ascii_case(e));
    is("bsa") && fnv_bsa::check(p).is_err() || is("esm") && cut_short(p)
}

/// Whether the plugin `p` is no plugin or ends before its last group does.
fn cut_short(p: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let ends = || -> std::io::Result<bool> {
        let mut f = std::fs::File::open(p)?;
        let (len, mut at) = (f.metadata()?.len(), 0u64);
        while at < len {
            let mut head = [0u8; 24];
            f.seek(SeekFrom::Start(at))?;
            f.read_exact(&mut head)?;
            let size = u64::from(u32::from_le_bytes([head[4], head[5], head[6], head[7]]));
            // A record's size is without its head, a group's with it.
            at += match &head[..4] {
                b"TES4" if at == 0 => size + 24,
                b"GRUP" if at > 0 && size >= 24 => size,
                _ => return Ok(false),
            };
        }
        Ok(at == len && len > 0)
    };
    !ends().unwrap_or(false)
}

/// `p` as Windows itself writes it, also when its last folders are not there yet.
fn plain(p: &Path) -> PathBuf {
    let whole = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let there = whole.ancestors().find(|a| a.exists()).unwrap_or(&whole);
    let real = std::fs::canonicalize(there).unwrap_or_else(|_| there.to_path_buf());
    let end = whole.strip_prefix(there).unwrap_or(Path::new(""));
    PathBuf::from(real.join(end).to_string_lossy().to_lowercase())
}

/// The game's folder is only read: the data must not go among its files.
pub fn apart(out: &Path, data: &Path) -> Result<(), String> {
    let (o, d) = (plain(out), plain(data));
    if o.starts_with(&d) || d.starts_with(&o) {
        return Err(format!("{} is the game's own folder, which the cooker only reads. Choose another folder for the Vita's data.", out.display()));
    }
    Ok(())
}

/// The data's folder, taken by this cooker until it ends: a second one there would write over the first one's work.
pub struct Taken(#[allow(dead_code)] std::fs::File);

pub fn take(out: &Path) -> Result<Taken, String> {
    let dir = out.join(crate::layer::WORK);
    let mut how = std::fs::OpenOptions::new();
    how.write(true).create(true).truncate(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Shared with no one, and gone with this program however it ends (FILE_FLAG_DELETE_ON_CLOSE).
        how.share_mode(0).custom_flags(0x0400_0000);
    }
    std::fs::create_dir_all(&dir).and_then(|()| how.open(dir.join("in-use"))).map(Taken).map_err(|e| match e.raw_os_error() {
        // ERROR_SHARING_VIOLATION
        Some(32) => format!("Another cooker is at work in {} already. Wait for it, or close it.", out.display()),
        _ => format!("{} cannot be written ({e}). Move the cooker out of a protected folder such as Program Files, or choose another folder.", out.display()),
    })
}

/// Removes what tools stopped in the middle left half written (`<name>.<process>.part`, `<name>.<process>-<n>.part`:
/// `nvv_cook::over`), and says how many. Only under [`take`].
pub fn tidy(out: &Path) -> usize {
    let half = |name: &str| {
        let number = name.strip_suffix(".part").and_then(|n| n.rsplit_once('.')).map(|(_, n)| n);
        number.is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()) && n.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
    };
    let mut gone = 0;
    for e in std::fs::read_dir(out).into_iter().flatten().flatten() {
        match e.file_type() {
            // (Not through links: they are no folders here.)
            Ok(t) if t.is_dir() => gone += tidy(&e.path()),
            Ok(t) if t.is_file() && half(&e.file_name().to_string_lossy()) => gone += usize::from(std::fs::remove_file(e.path()).is_ok()),
            _ => {}
        }
    }
    gone
}

/// Whether files that belong in a pack lie beside the finished one: packed by a cooker before 2026-12-29 after a stop,
/// it may have a half-written one in their place. Packing again puts them in.
pub fn left_beside(out: &Path) -> bool {
    nvv_cooked::texpak::ACTOR_FOLDERS.iter().any(|sub| {
        out.join("packs").join(format!("{sub}.idx")).is_file()
            && std::fs::read_dir(out.join("actors").join(sub)).into_iter().flatten().flatten().any(|e| nvv_cooked::texpak::key_of_any(&e.file_name().to_string_lossy()).is_some())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_stop_left_half_written_is_removed_and_nothing_else() {
        let d = folder("tidy");
        let put = |f: &str| {
            std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
            std::fs::write(d.join(f), b"x").unwrap();
        };
        let keep = ["actors/anims/2c239611f50f7adb.nvk", "data/data.idx.part", "a.part", "b.c.part", "mods/m/film.12.partly"];
        keep.iter().for_each(|f| put(f));
        ["actors/anims/2c239611f50f7adb.1234-5.part", "_work/lists/looks.77.part"].iter().for_each(|f| put(f));
        assert_eq!((tidy(&d), tidy(&d)), (2, 0));
        assert!(keep.iter().all(|f| d.join(f).is_file()));
        assert!(!left_beside(&d));
        put("packs/anims.idx");
        assert!(left_beside(&d));
        let _ = std::fs::remove_dir_all(&d);
    }

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nvv-check-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_cooker_or_a_game_that_is_not_whole_is_named() {
        let d = folder("whole");
        let e = tools(&crate::parse_steps("a nvv-cook\nb @logic\nc two").unwrap()).unwrap_err();
        assert!(e.contains("two") && !e.contains("logic"), "{e}");
        assert!(game(&d, &[]).unwrap_err().contains("Meshes.bsa and"));
        let archive = d.join("archive");
        let mut bytes = Vec::new();
        let files = vec![fnv_bsa::WriteFile { name: b"a.nif".to_vec(), size_flag_bits: 0, data: b"abc".to_vec() }];
        fnv_bsa::write_archive(&mut bytes, 3, 0, 0, &[fnv_bsa::WriteFolder { name: b"meshes".to_vec(), files }]).unwrap();
        std::fs::write(&archive, bytes).unwrap();
        for n in NEEDED[1..].iter().chain(&USUAL[1..]) {
            std::fs::copy(&archive, d.join(n)).unwrap();
        }
        // The head of a plugin and one group with nothing in it.
        let mut plugin = b"TES4\x04\0\0\0".to_vec();
        plugin.extend([0; 16]);
        plugin.extend(b"HEDRGRUP\x18\0\0\0");
        plugin.extend([0; 16]);
        for n in ["FalloutNV.esm", "DeadMoney.esm"] {
            std::fs::write(d.join(n), &plugin).unwrap();
        }
        let both = ["FalloutNV.esm", "DeadMoney.esm"];
        assert_eq!(game(&d, &both[..1]).unwrap().missing, [USUAL[0]]);
        // An add-on without its land's archive, or with a part of it, is left out; one of weapons alone is not.
        std::fs::write(d.join("ClassicPack.esm"), &plugin).unwrap();
        let all = ["FalloutNV.esm", "DeadMoney.esm", "ClassicPack.esm"];
        let l = game(&d, &all).unwrap();
        assert_eq!((l.add_ons, l.missing), (vec!["DeadMoney.esm".to_string()], vec![USUAL[0].to_string(), "ClassicPack - Main.bsa".to_string()]));
        std::fs::write(d.join("DeadMoney - Main.bsa"), "BSA\0").unwrap();
        assert_eq!(game(&d, &both).unwrap().add_ons, ["DeadMoney.esm"]);
        // A mod's loose files do not stand for it, its own do.
        std::fs::remove_file(d.join("DeadMoney - Main.bsa")).unwrap();
        std::fs::create_dir_all(d.join("meshes/a mod")).unwrap();
        assert_eq!(game(&d, &both).unwrap().add_ons, ["DeadMoney.esm"]);
        crate::find::take_apart(&d, "DeadMoney - Main.bsa");
        let l = game(&d, &both).unwrap();
        assert!(l.add_ons.is_empty() && l.loose);
        // Whole, with its sounds broken off: they alone are done without.
        std::fs::copy(&archive, d.join("DeadMoney - Main.bsa")).unwrap();
        std::fs::write(d.join("DeadMoney - Sounds.bsa"), "BSA\0").unwrap();
        std::fs::write(d.join(USUAL[2]), "").unwrap();
        let l = game(&d, &both).unwrap();
        assert_eq!((l.add_ons.len(), &l.damaged), (0, &vec![USUAL[2].to_string(), "DeadMoney - Sounds.bsa".to_string()]));
        assert!(l.text().contains("Damaged: Fallout - Sound.bsa, DeadMoney - Sounds.bsa. Some sounds") && Lacks::default().text().is_empty());
        // Its plugin broken off.
        std::fs::write(d.join("DeadMoney.esm"), &plugin[..plugin.len() - 1]).unwrap();
        let l = game(&d, &both).unwrap();
        assert!(l.text().starts_with("Left out, because their files are damaged or not all there: DeadMoney. Not in"), "{}", l.text());
        // The game's own cannot be done without.
        std::fs::write(d.join("FalloutNV.esm"), &plugin[..plugin.len() - 1]).unwrap();
        std::fs::write(d.join(NEEDED[1]), "BSA\0").unwrap();
        let e = game(&d, &both).unwrap_err();
        assert!(e.contains("Fallout - Meshes.bsa, FalloutNV.esm ended"), "{e}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_games_folder_is_never_written() {
        let d = folder("apart");
        let data = d.join("Game/Data");
        std::fs::create_dir_all(&data).unwrap();
        for bad in ["Game/Data", "Game/data", "Game", "Game/Data/cooked", "Game/x/../Data/new"] {
            assert!(apart(&d.join(bad), &data).is_err(), "{bad}");
        }
        for good in ["Game/cooker/cooked", "Game/Data2", "cooked"] {
            assert!(apart(&d.join(good), &data).is_ok(), "{good}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    #[cfg(windows)]
    fn one_cooker_a_folder() {
        let d = folder("one");
        let first = take(&d).unwrap();
        assert!(take(&d).err().unwrap().contains("Another cooker"));
        drop(first);
        assert!(!d.join("_work/in-use").exists());
        drop(take(&d).unwrap());
        // A file where the folder should be.
        std::fs::write(d.join("file"), "").unwrap();
        assert!(take(&d.join("file")).err().unwrap().contains("cannot be written"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
