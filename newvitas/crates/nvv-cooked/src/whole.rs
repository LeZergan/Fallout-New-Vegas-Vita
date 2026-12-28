// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! Whether the folder `fnv` came to the card whole and in its place. The cooker lists every file with its size
//! ([`write`]); the game looks once whether they are all there ([`missing`]), and takes the folder from where it was
//! put by mistake ([`gather`]).

use crate::datapack;
use std::collections::BTreeMap;
use std::io;
use std::path::Path;

/// The list. (By its name it is copied before the large files, so that a copy cut short has it.)
pub const FILE: &str = "cook-files.txt";

fn game(dir: &Path) -> bool {
    dir.join("game.snap").is_file()
}

/// What a copy need not have: the cooker's own, and models that lie in the packs.
fn left_out(rel: &str) -> bool {
    let low = rel.to_ascii_lowercase();
    let name = low.rsplit('/').next().unwrap_or_default();
    ["cook-log.txt", "cook-manifest.txt", "_work", FILE].contains(&low.as_str()) || ["actors/models", "actors/anims", "actors/parts"].contains(&low.as_str()) || name.ends_with(".zip") || name.ends_with(".new") || name.contains(".bak")
}

/// Every file by its path with `/`, in small letters, and its size.
fn walk(dir: &Path, rel: &str, out: &mut BTreeMap<String, u64>) -> io::Result<()> {
    for e in std::fs::read_dir(dir.join(rel))?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let path = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        if rel.is_empty() && datapack::own(&name) || left_out(&path) {
            continue;
        }
        let m = e.metadata()?;
        if m.is_dir() {
            walk(dir, &path, out)?;
        } else {
            out.insert(path.to_ascii_lowercase(), m.len());
        }
    }
    Ok(())
}

/// Writes the list of the cook in `dir`, where it is another.
pub fn write(dir: &Path) -> io::Result<()> {
    let mut files = BTreeMap::new();
    walk(dir, "", &mut files)?;
    let text: String = files.iter().map(|(f, n)| format!("{n} {f}\n")).collect();
    let at = dir.join(FILE);
    if std::fs::read_to_string(&at).ok().as_ref() == Some(&text) { Ok(()) } else { std::fs::write(at, text) }
}

/// The first file of the list that `dir` lacks or has in another size. None: it is whole, or has no list (one of an
/// older cooker).
pub fn missing(dir: &Path) -> Option<String> {
    let list = std::fs::read_to_string(dir.join(FILE)).ok()?;
    let mut there = BTreeMap::new();
    let _ = walk(dir, "", &mut there);
    list.lines().filter_map(|l| l.split_once(' ')).find(|(n, f)| there.get(*f).map(u64::to_string).as_deref() != Some(*n)).map(|(_, f)| f.to_string())
}

/// Moves a cook that lies in one of `others` into `dir`, its place: the folder `fnv` copied into `fnv`, or to the
/// card's root. One in `dir` itself is replaced only by a whole one from inside it (a newer one copied so). The saves
/// and what else is the player's stay. Whether anything was moved.
pub fn gather(dir: &Path, others: &[&Path]) -> io::Result<bool> {
    let Some(from) = others.iter().find(|o| game(o)) else { return Ok(false) };
    if game(dir) {
        if !from.starts_with(dir) || !from.join(FILE).is_file() || missing(from).is_some() {
            return Ok(false);
        }
        // From here on the one in `dir` is no cook: stopped now, the next start goes on.
        std::fs::remove_file(dir.join("game.snap"))?;
    }
    std::fs::create_dir_all(dir)?;
    let mut names: Vec<_> = std::fs::read_dir(from)?.flatten().map(|e| e.file_name()).collect();
    names.sort_by_key(|n| n == "game.snap");
    for n in names {
        let own = n.to_str().is_some_and(datapack::own);
        put(&from.join(&n), &dir.join(&n), own, n == "mods")?;
    }
    let _ = std::fs::remove_dir(from);
    Ok(true)
}

/// Moves `from` to `to`. What is there already is replaced, but for the player's own (`keep`): of the mods each by itself.
fn put(from: &Path, to: &Path, keep: bool, mods: bool) -> io::Result<()> {
    if to.exists() {
        if mods && to.is_dir() && from.is_dir() {
            for e in std::fs::read_dir(from)?.flatten() {
                put(&e.path(), &to.join(e.file_name()), false, false)?;
            }
            let _ = std::fs::remove_dir(from);
            return Ok(());
        }
        if keep {
            return Ok(());
        }
        if to.is_dir() { std::fs::remove_dir_all(to)? } else { std::fs::remove_file(to)? }
    }
    std::fs::rename(from, to)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(p: &Path, text: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn fresh(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("nvv-whole-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn a_copy_cut_short_is_noticed() {
        let d = fresh("short");
        assert_eq!(missing(&d), None, "nothing to say of none");
        for f in ["game.snap", "world/World.000", "world/world.idx", "data/data.idx", "saves/1/save.txt", "cook-log.txt", "actors/models/a.nvm"] {
            put(&d.join(f), "1234");
        }
        write(&d).unwrap();
        for f in ["saves/1/save.txt", "cook-log.txt", "actors/models/a.nvm"] {
            std::fs::remove_file(d.join(f)).unwrap();
        }
        assert_eq!(missing(&d), None);
        put(&d.join("world/world.000"), "12");
        assert_eq!(missing(&d).as_deref(), Some("world/world.000"));
        std::fs::remove_dir_all(d.join("data")).unwrap();
        assert_eq!(missing(&d).as_deref(), Some("data/data.idx"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_folder_is_taken_from_where_it_was_put_by_mistake() {
        let d = fresh("place");
        let (dir, inside, root) = (d.join("data/fnv"), d.join("data/fnv/fnv"), d.join("fnv"));
        let others: [&Path; 2] = [&inside, &root];
        assert!(!gather(&dir, &others).unwrap());
        // To the card's root.
        for f in ["game.snap", "world/world.000", "mods/Guns/layer.txt"] {
            put(&root.join(f), "old");
        }
        assert!(gather(&dir, &others).unwrap());
        assert!(!root.exists() && dir.join("game.snap").is_file() && dir.join("mods/Guns/layer.txt").is_file());
        // A new one, dragged into the old one: not until it is whole.
        put(&dir.join("saves/1/save.txt"), "mine");
        for f in ["game.snap", "world/world.000", "saves/1/save.txt", "mods/Hats/layer.txt"] {
            put(&inside.join(f), "newer");
        }
        assert!(!gather(&dir, &others).unwrap());
        write(&inside).unwrap();
        put(&inside.join("world/world.000"), "new");
        assert!(!gather(&dir, &others).unwrap(), "cut short");
        put(&inside.join("world/world.000"), "newer");
        assert!(gather(&dir, &others).unwrap());
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();
        assert_eq!([read("game.snap"), read("world/world.000"), read("saves/1/save.txt")], ["newer", "newer", "mine"]);
        assert!(dir.join("mods/Guns/layer.txt").is_file() && dir.join("mods/Hats/layer.txt").is_file());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
