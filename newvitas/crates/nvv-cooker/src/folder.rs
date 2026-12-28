// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! The folder `fnv`: the cook lies in it as on the Vita's card (`ux0:data/fnv`), the mods in its `mods`, so that it is
//! copied as it is. Before 0.9.2 the cook was in `cooked`, beside it here and inside it on the card: moved, not
//! made again.

use crate::layer;
use std::io;
use std::path::Path;

/// Its name here and on the card.
pub const NAME: &str = "fnv";
/// Where the cooked mods go in it.
pub const MODS: &str = "mods";
const OLD: &str = "cooked";

fn has_cook(dir: &Path) -> bool {
    [nvv_cooked::files::COOK_ID_FILE, "cook-manifest.txt", "game.snap"].iter().any(|f| dir.join(f).is_file())
}

/// Takes what an older cooker made for the folder `out`, which has no cook yet: from beside it, or from inside it.
/// Whether there was one.
pub fn take_over(out: &Path) -> io::Result<bool> {
    let (inside, beside) = (out.join(OLD), out.parent().unwrap_or(out).join(OLD));
    if out.file_name().is_none_or(|n| n != NAME) || has_cook(out) {
        return Ok(false);
    }
    // The one beside is the cook itself, with what it says of its steps; the one inside was its copy.
    let from = if beside.join("cook-manifest.txt").is_file() {
        beside
    } else if has_cook(&inside) {
        inside.clone()
    } else {
        return Ok(false);
    };
    std::fs::create_dir_all(out)?;
    // What says that a cook is there goes last: one stopped here is gone on with.
    let last = |n: &std::ffi::OsStr| [nvv_cooked::files::COOK_ID_FILE, "game.snap", "cook-manifest.txt"].iter().position(|f| *f == n);
    let mut names: Vec<_> = std::fs::read_dir(&from)?.flatten().map(|e| e.file_name()).collect();
    names.sort_by_key(|n| last(n).map_or(0, |i| i + 1));
    for n in names {
        std::fs::rename(from.join(&n), out.join(&n))?;
    }
    std::fs::remove_dir(&from)?;
    if inside.is_dir() {
        // The copy: only what the cook has too goes.
        for f in layer::files(&inside) {
            let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).ok();
            if size(&inside.join(&f)) == size(&out.join(&f)) {
                std::fs::remove_file(inside.join(&f))?;
            }
        }
        layer::empty_folders(&inside);
        let _ = std::fs::remove_dir(&inside);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(p: &Path, text: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn an_older_cook_is_moved_into_the_folder_and_not_made_again() {
        let d = std::env::temp_dir().join(format!("nvv-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let out = d.join(NAME);
        assert!(!take_over(&out).unwrap() && !out.exists());
        for f in ["game.snap", "cook-id.txt", "world/world.000"] {
            put(&d.join("cooked").join(f), f);
            put(&out.join("cooked").join(f), f);
        }
        put(&d.join("cooked/cook-manifest.txt"), "m");
        put(&d.join("cooked/_work/done/world"), "1");
        put(&out.join("saves/1/save.txt"), "mine");
        put(&out.join("cooked/other.txt"), "not the cook's");
        assert!(take_over(&out).unwrap());
        for f in ["game.snap", "cook-id.txt", "world/world.000", "cook-manifest.txt", "_work/done/world", "saves/1/save.txt", "cooked/other.txt"] {
            assert!(out.join(f).is_file(), "{f}");
        }
        assert!(!d.join("cooked").exists() && !out.join("cooked/world").exists());
        assert!(!take_over(&out).unwrap(), "there is one now");
        // On a card: from inside alone.
        let card = d.join("card").join(NAME);
        put(&card.join("cooked/game.snap"), "x");
        put(&card.join("settings.txt"), "s");
        assert!(take_over(&card).unwrap());
        assert!(card.join("game.snap").is_file() && !card.join("cooked").exists() && card.join("settings.txt").is_file());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_cook_does_not_take_what_is_beside_it_for_its_own() {
        let d = std::env::temp_dir().join(format!("nvv-folder-own-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for f in ["game.snap", "world/a.txt", "mods/Guns/layer.txt", "saves/1/save.txt", "settings.txt", "_work/x"] {
            put(&d.join(f), "a");
        }
        assert_eq!(layer::files(&d), ["game.snap", "world/a.txt"]);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
