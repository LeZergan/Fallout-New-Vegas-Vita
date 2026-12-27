// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! The folder `fnv`, as it lies on the Vita's card (`ux0:data/fnv`), to be dragged there: the cook and the mods
//! without the cooker's own files. Its files are the cook's (hard links), so it takes no room of its own; on a
//! drive that has none they are copied.

use crate::{find, kitchen, layer};
use std::path::{Path, PathBuf};

/// Its name here and on the card.
pub const NAME: &str = "fnv";
/// Files up to this size are copied: a later cook writes over them in place.
const SMALL: u64 = 1 << 20;

/// Where it is made for the cook in `out`: beside it.
pub fn folder(out: &Path) -> PathBuf {
    out.parent().unwrap_or(out).join(NAME)
}

/// Whether the Vita needs the file `f` of a cook: not the logs and backups, nor the models, clips and parts that
/// the packs hold.
fn needed(f: &str) -> bool {
    let name = f.rsplit('/').next().unwrap_or(f);
    !["actors/models/", "actors/anims/", "actors/parts/"].iter().any(|d| f.starts_with(d))
        && !name.contains(".bak")
        && !name.ends_with(".zip")
        && !name.ends_with(".new")
        && !["cook-log.txt", "cook-manifest.txt"].contains(&name)
}

/// Makes `to` anew from the cook in `out` and the cooked `mods`. What else lies in it (saves) is left alone.
pub fn make(out: &Path, mods: &[PathBuf], to: &Path) -> Result<(), String> {
    if to == out {
        return Err(format!("the data itself is saved to a folder named {NAME}: choose another"));
    }
    let said = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    // Whatever an earlier one had that is no longer cooked goes, mods too.
    let kept = to.join("mods");
    for e in std::fs::read_dir(&kept).into_iter().flatten().flatten() {
        let p = e.path();
        if p.join("layer.txt").is_file() && !mods.iter().any(|m| m.file_name() == p.file_name()) {
            std::fs::remove_dir_all(&p).map_err(|e| said(&p, e))?;
        }
    }
    one(out, &to.join("cooked"))?;
    mods.iter().try_for_each(|m| one(m, &kept.join(m.file_name().unwrap_or_default())))
}

fn one(from: &Path, to: &Path) -> Result<(), String> {
    let said = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    std::fs::create_dir_all(to).map_err(|e| said(to, e))?;
    let files: Vec<String> = layer::files(from).into_iter().filter(|f| needed(f)).collect();
    for old in layer::files(to) {
        let p = to.join(&old);
        std::fs::remove_file(&p).map_err(|e| said(&p, e))?;
    }
    for f in &files {
        let (a, b) = (from.join(f), to.join(f));
        if let Some(d) = b.parent() {
            std::fs::create_dir_all(d).map_err(|e| said(d, e))?;
        }
        let size = std::fs::metadata(&a).map_err(|e| said(&a, e))?.len();
        if size > SMALL && std::fs::hard_link(&a, &b).is_ok() {
            continue;
        }
        if let Some(free) = find::free_bytes(to).filter(|free| *free < size + (64 << 20)) {
            return Err(format!("the drive has only {} free", kitchen::gib(free)));
        }
        std::fs::copy(&a, &b).map_err(|e| said(&b, e))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_to_drag_holds_what_the_vita_needs_and_nothing_else() {
        let d = std::env::temp_dir().join(format!("nvv-card-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let put = |f: &str, n: usize| {
            std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
            std::fs::write(d.join(f), vec![7; n]).unwrap();
        };
        for f in ["cooked/game.snap", "cooked/cook-id.txt", "cooked/data/data.idx", "cooked/_work/done/a", "cooked/cook-log.txt", "cooked/cook-manifest.txt", "cooked/actors/models/x.nvb", "cooked/actors/models.idx", "cooked/world/w.bak1", "cooked-mods/Guns/layer.txt", "cooked-mods/Guns/cook-log.txt"] {
            put(f, 3);
        }
        put("cooked/world/world.000", (2 << 20) + 1);
        // From before: a file and a mod no longer cooked, and a save.
        for f in ["fnv/cooked/old.bin", "fnv/mods/Gone/layer.txt", "fnv/saves/1/save.txt"] {
            put(f, 3);
        }
        let to = folder(&d.join("cooked"));
        assert_eq!(to, d.join("fnv"));
        for _ in 0..2 {
            make(&d.join("cooked"), &[d.join("cooked-mods/Guns")], &to).unwrap();
            assert_eq!(layer::files(&to), ["cooked/actors/models.idx", "cooked/cook-id.txt", "cooked/data/data.idx", "cooked/game.snap", "cooked/world/world.000", "mods/Guns/layer.txt", "saves/1/save.txt"]);
        }
        assert_eq!(std::fs::metadata(to.join("cooked/world/world.000")).unwrap().len(), (2 << 20) + 1);
        // The cook is as it was, and taking the folder away leaves it so.
        std::fs::remove_dir_all(&to).unwrap();
        assert!(d.join("cooked/world/world.000").is_file() && d.join("cooked/_work/done/a").is_file());
        assert!(make(&d.join("cooked"), &[], &d.join("cooked")).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
