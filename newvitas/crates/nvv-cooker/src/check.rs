// New Vitas. SPDX-License-Identifier: GPL-3.0-or-later
//! What is looked at before anything is cooked, so that it is said at once and not after ten minutes: whether the
//! cooker is whole, the game is, and the data's folder can be written and is no one else's.

use crate::Step;
use std::path::{Path, PathBuf};

/// Files without which there is nothing to cook, and the folder an archive's files lie in when it was taken apart.
const NEEDED: [(&str, &str); 3] = [("FalloutNV.esm", ""), ("Fallout - Meshes.bsa", "meshes"), ("Fallout - Textures.bsa", "textures")];
/// Those the game always has besides: without one, some of its sounds, voices or pictures are missing.
const USUAL: [(&str, &str); 4] = [("Fallout - Textures2.bsa", "textures"), ("Fallout - Misc.bsa", "menus"), ("Fallout - Sound.bsa", "sound"), ("Fallout - Voices1.bsa", "sound")];

/// The tools the steps name that are not next to the cooker.
pub fn tools(here: &Path, steps: &[Step]) -> Result<(), String> {
    let mut missing: Vec<String> = steps.iter().filter(|s| !s.tool.starts_with('@')).map(|s| format!("{}{}", s.tool, std::env::consts::EXE_SUFFIX)).filter(|t| !here.join(t).is_file()).collect();
    missing.sort();
    missing.dedup();
    if missing.is_empty() { Ok(()) } else { Err(unpack_again(here, &missing.join(", "))) }
}

/// The words for a cooker that is not whole.
pub fn unpack_again(here: &Path, what: &str) -> String {
    format!("Parts of the cooker are missing in {}: {what}.\nUnpack the whole download into a folder of its own and start it there, not from inside the .zip. If they were there before, an antivirus program may have taken them away.", here.display())
}

fn gone(data: &Path, names: &[(&str, &str)]) -> Vec<String> {
    names.iter().filter(|(n, loose)| !data.join(n).is_file() && (loose.is_empty() || !crate::find::taken_apart(data, loose))).map(|(n, _)| n.to_string()).collect()
}

/// Whether the game's archives are there, and those of `plugins`, and none is cut short (a download or an unpacking
/// that was broken off). Ok: those that are missing but not needed.
pub fn game(data: &Path, plugins: &[&str]) -> Result<Vec<String>, String> {
    let missing = gone(data, &NEEDED);
    if !missing.is_empty() {
        return Err(format!("The game in {} is not whole: {} missing. If you downloaded or unpacked it in parts, some of it is not there yet. If it is from Steam, GOG or Epic, let that check its files. Then try again.", data.display(), missing.join(" and ")));
    }
    let mut without = gone(data, &USUAL);
    // The add-ons with an archive of their own.
    let add_ons = plugins.iter().filter(|p| !p.eq_ignore_ascii_case("FalloutNV.esm")).filter_map(|p| Some(format!("{} - Main.bsa", p.strip_suffix(".esm")?)));
    without.extend(add_ons.filter(|a| !data.join(a).is_file()));
    let archives = std::fs::read_dir(data).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| NEEDED.iter().chain(&USUAL).any(|(a, _)| n.eq_ignore_ascii_case(a)) || plugins.iter().any(|p| n.to_ascii_lowercase().ends_with(".bsa") && n.to_ascii_lowercase().starts_with(&format!("{} - ", p.trim_end_matches(".esm").to_ascii_lowercase()))));
    let archives = archives.filter(|n| n.to_ascii_lowercase().ends_with(".bsa") && fnv_bsa::check(data.join(n)).is_err());
    let mut broken: Vec<String> = archives.chain(plugins.iter().filter(|p| cut_short(&data.join(p))).map(|p| p.to_string())).collect();
    broken.sort();
    if broken.is_empty() {
        Ok(without)
    } else {
        Err(format!("The game in {} is damaged: {} ended too early or does not read. Download or unpack that again, or let Steam, GOG or Epic check the game's files. Then try again.", data.display(), broken.join(", ")))
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nvv-check-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_cooker_or_a_game_that_is_not_whole_is_named() {
        let d = folder("whole");
        let steps = crate::parse_steps("a one\nb @logic\nc two\nd one").unwrap();
        std::fs::write(d.join(format!("one{}", std::env::consts::EXE_SUFFIX)), "").unwrap();
        let e = tools(&d, &steps).unwrap_err();
        assert!(e.contains("two") && !e.contains("one.exe") && !e.contains("logic"), "{e}");
        assert!(game(&d, &[]).unwrap_err().contains("Meshes.bsa and"));
        let archive = d.join("archive");
        let mut bytes = Vec::new();
        let files = vec![fnv_bsa::WriteFile { name: b"a.nif".to_vec(), size_flag_bits: 0, data: b"abc".to_vec() }];
        fnv_bsa::write_archive(&mut bytes, 3, 0, 0, &[fnv_bsa::WriteFolder { name: b"meshes".to_vec(), files }]).unwrap();
        std::fs::write(&archive, bytes).unwrap();
        for (n, _) in NEEDED[1..].iter().chain(&USUAL[1..]) {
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
        assert_eq!(game(&d, &both[..1]).unwrap(), [USUAL[0].0]);
        assert_eq!(game(&d, &both).unwrap(), [USUAL[0].0, "DeadMoney - Main.bsa"]);
        // Broken off: an archive of an add-on, and a plugin.
        std::fs::write(d.join("DeadMoney - Main.bsa"), "BSA\0").unwrap();
        std::fs::write(d.join("FalloutNV.esm"), &plugin[..plugin.len() - 1]).unwrap();
        let e = game(&d, &both).unwrap_err();
        assert!(e.contains("DeadMoney - Main.bsa, FalloutNV.esm ended"), "{e}");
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
