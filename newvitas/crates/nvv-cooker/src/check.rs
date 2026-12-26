// New Vitas. SPDX-License-Identifier: GPL-3.0-or-later
//! What is looked at before anything is cooked, so that it is said at once and not after ten minutes: whether the
//! cooker is whole, the game is, and the data's folder can be written and is no one else's.

use crate::Step;
use std::path::{Path, PathBuf};

/// Archives without which there is nothing to cook.
const NEEDED: [&str; 2] = ["Fallout - Meshes.bsa", "Fallout - Textures.bsa"];
/// Those the game always has besides: without one, some of its sounds, voices or pictures are missing.
const USUAL: [&str; 4] = ["Fallout - Textures2.bsa", "Fallout - Misc.bsa", "Fallout - Sound.bsa", "Fallout - Voices1.bsa"];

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

/// Whether the game's archives are there. Ok: those of [`USUAL`] that are not.
pub fn game(data: &Path) -> Result<Vec<&'static str>, String> {
    let gone = |names: &[&'static str]| -> Vec<&'static str> { names.iter().copied().filter(|n| !data.join(n).is_file()).collect() };
    let missing = gone(&NEEDED);
    if missing.is_empty() {
        Ok(gone(&USUAL))
    } else {
        Err(format!("The game in {} is not whole: {} missing. Let Steam, GOG or Epic check its files, then try again.", data.display(), missing.join(" and ")))
    }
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
        assert!(game(&d).unwrap_err().contains("Meshes.bsa and"));
        for n in NEEDED.iter().chain(&USUAL[1..]) {
            std::fs::write(d.join(n), "").unwrap();
        }
        assert_eq!(game(&d).unwrap(), [USUAL[0]]);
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
