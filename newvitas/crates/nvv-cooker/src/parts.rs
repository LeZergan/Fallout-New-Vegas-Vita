// New Vitas. SPDX-License-Identifier: GPL-3.0-or-later
//! A copy of the game that was downloaded as several .zip files (Google Drive cuts a large folder into
//! `<name>-<time>-001.zip` and on, each with other files of it), of which some are not unpacked yet: which files are
//! still in them, and unpacking those. Nothing that is there is written over, and only what the cooker reads is taken
//! (the Data folder), no program.

use crate::{find, unzip};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// What is still packed: `data`'s files in `zips`.
pub struct Rest {
    /// The game's Data folder, there already or to be made.
    pub data: PathBuf,
    /// The zips that something is taken from.
    pub zips: Vec<PathBuf>,
    /// The zip, its file, and where that goes.
    files: Vec<(usize, unzip::Entry, PathBuf)>,
}

impl Rest {
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.1.size).sum()
    }

    /// Whether the file `name` of the Data folder is among them.
    pub fn has(&self, name: &str) -> bool {
        self.files.iter().any(|f| f.2.parent() == Some(&self.data) && f.2.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name)))
    }

    /// Unpacks them, each checked. A file is there whole or not at all: cut short, the next time goes on from there.
    pub fn unpack(&self, mut say: impl FnMut(usize, usize, &str)) -> Result<(), String> {
        let need = self.bytes() + (1 << 30);
        std::fs::create_dir_all(&self.data).map_err(|e| format!("{}: {e}", self.data.display()))?;
        if let Some(free) = find::free_bytes(&self.data).filter(|f| *f < need) {
            return Err(format!("The rest of the game needs {:.1} GB on this drive, and {:.1} GB are free. Make room, then try again.", need as f64 / 1e9, free as f64 / 1e9));
        }
        for (i, (zip, e, to)) in self.files.iter().enumerate() {
            say(i + 1, self.files.len(), &to.strip_prefix(&self.data).unwrap_or(to).display().to_string());
            unzip::one(&self.zips[*zip], e, to).map_err(|w| format!("{}: {w}", self.zips[*zip].display()))?;
        }
        Ok(())
    }
}

/// The part of a packed name before the game's Data folder: `Fallout New Vegas/Data/FalloutNV.esm` has `Fallout New Vegas/`.
fn root(name: &str) -> Option<&str> {
    let low = name.to_ascii_lowercase();
    let at = if low.starts_with("data/") { 0 } else { low.find("/data/")? + 1 };
    name.get(..at)
}

fn of_the_game(name: &str) -> bool {
    let file = name.rsplit('/').next().unwrap_or(name);
    file.eq_ignore_ascii_case("FalloutNV.esm") || find::ARCHIVES.iter().any(|a| file.eq_ignore_ascii_case(a))
}

/// What of the game that the player named (`p`: a folder of it, a folder of such zips, or one of them) is still in
/// zips lying there or beside it; None when nothing is.
pub fn rest(p: &Path) -> Option<Rest> {
    let had = find::some_of_it(p);
    // Where the zips may be: in the folder named, and in those above it and above the part that is unpacked.
    let start = if p.is_file() { p.parent()? } else { p };
    let mut places: Vec<PathBuf> = Vec::new();
    for from in [Some(start), had.as_deref()].into_iter().flatten() {
        for a in from.ancestors().take(5) {
            if !places.iter().any(|x| x == a) {
                places.push(a.to_path_buf());
            }
        }
    }
    places.into_iter().find_map(|d| in_folder(&d, had.as_deref()))
}

fn in_folder(dir: &Path, had: Option<&Path>) -> Option<Rest> {
    let mut zips: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) && p.is_file())
        .map(|p| (p.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH), p))
        .collect();
    // The newest first: of a folder downloaded twice, one file has one source.
    zips.sort_by(|a, b| b.cmp(a));
    let mut lists: Vec<(PathBuf, Vec<unzip::Entry>)> = zips.into_iter().filter_map(|(_, p)| Some((unzip::list(&p).ok()?, p))).map(|(l, p)| (p, l)).collect();
    // The folder of the game in them, as the zip with its plugin or an archive has it. The others of the same folder
    // belong to it; without such a folder only those that hold something of the game itself.
    let lead = lists.iter().flat_map(|(_, l)| l).filter(|e| of_the_game(&e.name)).find_map(|e| root(&e.name))?.to_string();
    lists.retain(|(_, l)| if lead.is_empty() { l.iter().any(|e| of_the_game(&e.name)) } else { l.iter().any(|e| root(&e.name) == Some(&lead)) });
    let data = match had {
        Some(d) => d.to_path_buf(),
        None => dir.join(lead.trim_end_matches('/').rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("Fallout New Vegas")).join("Data"),
    };
    let (mut taken, mut files, mut used) = (HashMap::new(), Vec::new(), Vec::new());
    for (zip, list) in lists {
        let k = used.len();
        let mut any = false;
        for e in list {
            let Some(rel) = e.name.get(lead.len()..).filter(|_| root(&e.name) == Some(&lead)).and_then(|r| r.get("data/".len()..)).and_then(unzip::inside) else { continue };
            let to = data.join(&rel);
            // One that ends too early was being unpacked when that was cut short.
            let there = to.metadata().is_ok_and(|m| m.len() >= e.size);
            let program = rel.extension().is_some_and(|x| ["exe", "dll", "pdb"].iter().any(|p| x.eq_ignore_ascii_case(p)));
            if there || program || taken.insert(rel.to_string_lossy().to_lowercase(), ()).is_some() {
                continue;
            }
            files.push((k, e, to));
            any = true;
        }
        if any {
            used.push(zip);
        }
    }
    // The game's own files first: without them the rest is of no use.
    files.sort_by_key(|f: &(usize, unzip::Entry, PathBuf)| !of_the_game(&f.1.name));
    (!files.is_empty()).then_some(Rest { data, zips: used, files })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::unzip::tests::stored;

    #[test]
    fn the_rest_of_a_download_in_parts_is_found_and_unpacked() {
        let d = std::env::temp_dir().join(format!("nvv-parts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let game = d.join("Fallout New Vegas/Fallout New Vegas");
        std::fs::create_dir_all(game.join("Data")).unwrap();
        // The first part is unpacked, its last file cut short; the player changed a file since.
        std::fs::write(game.join("Data/Fallout - Sound.bsa"), "sound").unwrap();
        std::fs::write(game.join("Data/Fallout - Textures.bsa"), "tex").unwrap();
        std::fs::write(game.join("Data/note.txt"), "mine, longer").unwrap();
        let zip = |n: &str, files: &[(&[u8], &[u8])]| std::fs::write(d.join(n), stored(files)).unwrap();
        zip("FNV-1-001.zip", &[(b"Fallout New Vegas/Data/Fallout - Sound.bsa", b"sound"), (b"Fallout New Vegas/Data/Fallout - Textures.bsa", b"textures"), (b"Fallout New Vegas/Data/note.txt", b"theirs")]);
        zip("FNV-1-002.zip", &[(b"Fallout New Vegas/Data/FalloutNV.esm", b"TES4"), (b"Fallout New Vegas/Data/Music/a.mp3", b"la"), (b"Fallout New Vegas/FalloutNV.exe", b"MZ"), (b"Fallout New Vegas/Data/NVSE/x.dll", b"MZ")]);
        zip("FNV-1-003.zip", &[(b"Fallout New Vegas/Data/Fallout - Meshes.bsa", b"meshes"), (b"Fallout New Vegas/Data/../../../out.txt", b"no")]);
        zip("Some mod.zip", &[(b"Data/textures/a.dds", b"dds"), (b"Fallout New Vegas/readme.txt", b"x")]);
        std::fs::write(d.join("broken.zip"), "PK").unwrap();
        for named in [d.join("Fallout New Vegas"), game.join("Data"), d.join("FNV-1-002.zip"), d.clone()] {
            assert!(find::data_dir(&named).is_none());
            let r = rest(&named).unwrap();
            assert_eq!((&r.data, r.zips.len(), r.files.len(), r.bytes()), (&game.join("Data"), 3, 4, 20), "{}", named.display());
            assert!(r.has("falloutnv.esm") && !r.has("Fallout - Sound.bsa"));
        }
        let mut said = Vec::new();
        rest(&d.join("Fallout New Vegas")).unwrap().unpack(|i, n, f| said.push(format!("{i}/{n} {f}"))).unwrap();
        assert_eq!(said.len(), 4);
        assert_eq!(find::data_dir(&d.join("Fallout New Vegas")), Some(game.join("Data")));
        assert_eq!(std::fs::read(game.join("Data/Fallout - Textures.bsa")).unwrap(), b"textures");
        assert_eq!(std::fs::read(game.join("Data/note.txt")).unwrap(), b"mine, longer");
        assert!(!game.join("FalloutNV.exe").exists() && !game.join("Data/NVSE").exists() && !d.join("out.txt").exists());
        assert!(rest(&d.join("Fallout New Vegas")).is_none());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn nothing_unpacked_yet_and_zips_of_other_things() {
        let d = std::env::temp_dir().join(format!("nvv-parts-none-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("mod.zip"), stored(&[(b"Data/a.esp", b"x"), (b"Data/meshes/b.nif", b"x")])).unwrap();
        assert!(rest(&d).is_none());
        std::fs::write(d.join("all.zip"), stored(&[(b"Data/FalloutNV.esm", b"TES4"), (b"Data/Fallout - Meshes.bsa", b"m"), (b"Data/Fallout - Textures.bsa", b"t")])).unwrap();
        let r = rest(&d.join("all.zip")).unwrap();
        assert_eq!((&r.data, &r.zips), (&d.join("Fallout New Vegas").join("Data"), &vec![d.join("all.zip")]));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
