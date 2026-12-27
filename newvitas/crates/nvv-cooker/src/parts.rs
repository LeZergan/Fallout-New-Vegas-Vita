// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! A copy of the game that was downloaded as several .zip files (Google Drive cuts a large folder into
//! `<name>-<time>-001.zip` and on, each with other files of it), of which some are not unpacked yet: which files are
//! still in them, and unpacking those. Nothing that is there is written over but an
//! archive or a plugin of the game that ends too early, and only what the cooker reads is taken
//! (the Data folder, and [`SETTINGS`] beside it), no program.

use crate::{check, find, unzip};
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
    /// Instead of those: a .7z or .rar, which Windows' `tar` unpacks as a whole.
    packed: Option<Packed>,
}

struct Packed {
    /// The names' part before the Data folder, and that folder as it is spelled there.
    lead: String,
    top: String,
    /// The Data folder's files, from there on, and their bytes.
    files: Vec<(u64, PathBuf)>,
}

impl Rest {
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.1.size).chain(self.packed.iter().flat_map(|p| p.files.iter().map(|f| f.0))).sum()
    }

    /// Whether everything of it is in place.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.packed.as_ref().is_none_or(|p| p.files.is_empty())
    }

    /// The files without which nothing can be cooked that are neither packed there nor in place.
    pub fn lacking(&self) -> Vec<&'static str> {
        ["FalloutNV.esm", find::ARCHIVES[0], find::ARCHIVES[1]].into_iter().filter(|f| !self.has(f) && !self.data.join(f).is_file()).collect()
    }

    /// Whether the file `name` of the Data folder is among them.
    pub fn has(&self, name: &str) -> bool {
        self.files.iter().any(|f| f.2.parent() == Some(&self.data) && f.2.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name)))
            || self.packed.iter().flat_map(|p| &p.files).any(|f| f.1.as_os_str().eq_ignore_ascii_case(name))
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
        match &self.packed {
            Some(p) => self.with_tar(p, say),
            None => Ok(()),
        }
    }

    /// Unpacks a .7z or .rar beside the Data folder and moves in what is not there: broken off, nothing is half there.
    fn with_tar(&self, p: &Packed, mut say: impl FnMut(usize, usize, &str)) -> Result<(), String> {
        let from = &self.zips[0];
        let failed = |why: &str| format!("{} could not be unpacked ({why}). Unpack it with 7-Zip or WinRAR, then choose the folder that makes.", from.display());
        let beside = self.data.with_file_name("Data being unpacked");
        let clear = || if beside.is_dir() { std::fs::remove_dir_all(&beside) } else { Ok(()) };
        clear().and_then(|()| std::fs::create_dir_all(&beside)).map_err(|e| format!("{}: {e}", beside.display()))?;
        say(1, p.files.len(), &format!("{} (this takes some minutes)", from.file_name().unwrap_or_default().to_string_lossy()));
        // (Its patterns are plain letters: a folder's name in others is left to `*`, which goes through folders too.)
        let plain = p.lead.bytes().all(|b| b.is_ascii_alphanumeric() || b" /-_.".contains(&b));
        let what = if p.lead.is_empty() { format!("{}/*", p.top) } else if plain { format!("{}{}/*", p.lead, p.top) } else { format!("*/{}/*", p.top) };
        let mut t = find::tar(from).ok_or_else(|| failed("it does not open"))?;
        // (Started in the folder: as an argument it loses letters the PC's code page lacks.)
        t.current_dir(&beside).arg("-xf").arg("-").arg("--strip-components").arg((p.lead.matches('/').count() + 1).to_string());
        PROGRAMS.iter().for_each(|x| { t.arg("--exclude").arg(format!("*.{x}")); });
        let got = t.arg(what).output().map_err(|e| failed(&e.to_string()))?;
        // (Its settings with the folders above it, as they lie there; without them the usual fonts are taken.)
        let own = self.data.with_file_name(SETTINGS);
        if !own.exists() {
            if let Some(mut t) = find::tar(from) {
                let _ = t.current_dir(&beside).arg("-xf").arg("-").arg("--strip-components").arg(p.lead.matches('/').count().to_string()).arg(format!("{}{SETTINGS}", if p.lead.is_empty() { "" } else if plain { &p.lead } else { "*/" })).output();
                let _ = std::fs::rename(beside.join(SETTINGS), &own);
            }
        }
        let result = (|| {
            for (size, rel) in &p.files {
                let (made, to) = (beside.join(rel), self.data.join(rel));
                if !made.metadata().is_ok_and(|m| m.len() == *size) {
                    // One whose name is in other letters is no file of the game.
                    if !rel.to_string_lossy().is_ascii() && got.status.success() { continue }
                    return Err(failed(String::from_utf8_lossy(&got.stderr).lines().next().unwrap_or("it is not whole").trim()));
                }
                std::fs::create_dir_all(to.parent().unwrap_or(&self.data)).and_then(|()| std::fs::rename(&made, &to)).map_err(|e| format!("{}: {e}", to.display()))?;
            }
            Ok(())
        })();
        let _ = clear();
        result
    }
}

/// The game's own settings, beside the Data folder: they name its fonts, and a translation's are others.
const SETTINGS: &str = "Fallout_default.ini";

/// Whether `name` is [`SETTINGS`] of the game packed under `lead`.
fn settings(name: &str, lead: &str) -> bool {
    name.strip_prefix(lead).is_some_and(|n| n.eq_ignore_ascii_case(SETTINGS))
}

/// Files the cooker does not read and does not take.
const PROGRAMS: [&str; 3] = ["exe", "dll", "pdb"];

fn program(p: &Path) -> bool {
    p.extension().is_some_and(|x| PROGRAMS.iter().any(|q| x.eq_ignore_ascii_case(q)))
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

/// The part of the packed names before the game's Data folder. (A translation may bring a FalloutNV.esm: the archives
/// tell the game.)
fn lead_of<'a>(names: impl Iterator<Item = &'a str> + Clone) -> Option<String> {
    let game = |n: &&str| of_the_game(n);
    names.clone().filter(game).filter(|n| !n.to_ascii_lowercase().ends_with(".esm")).chain(names.filter(game)).find_map(root).map(str::to_string)
}

/// What of the game that the player named (`p`: a folder of it, a folder of such files, or one of them) is still packed
/// in files lying there or beside it: the first with which it is whole, else the first; None when nothing is.
pub fn rest(p: &Path) -> Option<Rest> {
    let had = if p.is_file() { None } else { find::part_of_it(p, true, |_| true) };
    let mut first = None;
    for r in every(p, had.as_deref()).filter(|r| !r.is_empty()) {
        if r.lacking().is_empty() {
            return Some(r);
        }
        first.get_or_insert(r);
    }
    first
}

/// One of the files `wanted` that the game in `data` lacks, and what else of it is packed with that.
pub fn more(data: &Path, wanted: &[String]) -> Option<Rest> {
    every(data, Some(data)).find(|r| r.data == data && wanted.iter().any(|w| r.has(w)))
}

/// The game in the packed file `f`, or in it and the others beside it; empty when all of it is in place.
pub fn in_it(f: &Path) -> Option<Rest> {
    let packed = ["zip", "7z", "rar"].iter().any(|x| f.extension().is_some_and(|e| e.eq_ignore_ascii_case(x)));
    if !packed || !f.is_file() {
        return None;
    }
    in_packed(f, None).or_else(|| in_folder(f.parent()?, None, Some(f)))
}

fn every<'a>(p: &Path, had: Option<&'a Path>) -> impl Iterator<Item = Rest> + 'a {
    let named = p.is_file().then(|| p.to_path_buf());
    // Where they may be: in the folder named, and in those above it and above the part that is unpacked.
    let start = if named.is_some() { p.parent().unwrap_or(p) } else { p };
    let mut places: Vec<PathBuf> = Vec::new();
    for from in [Some(start), had].into_iter().flatten() {
        for a in from.ancestors().take(5) {
            if !places.iter().any(|x| x == a) {
                places.push(a.to_path_buf());
            }
        }
    }
    // (And in the folders right under the one named.)
    let under = std::fs::read_dir(start).into_iter().flatten().flatten().map(|e| e.path()).filter(|d| d.is_dir()).take(200);
    places.extend(under.collect::<Vec<_>>());
    let again = places.clone();
    named.into_iter().filter_map(|f| in_it(&f))
        .chain(places.into_iter().filter_map(move |d| in_folder(&d, had, None)))
        .chain(again.into_iter().flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path())).filter(|f| f.is_file()).filter_map(move |f| in_packed(&f, had)))
}

/// Where the game packed in `dir` under `lead` goes, of which `game` are the archives and the plugin: to the part that is
/// unpacked (`had`, or one under `dir` whose folder has that name), if it is of the same edition, else to a folder of its
/// own.
fn place(dir: &Path, lead: &str, had: Option<&Path>, game: &[(u64, PathBuf)]) -> PathBuf {
    let same = |d: &Path| game.iter().all(|(size, n)| d.join(n).metadata().map_or(true, |m| m.len() == *size || m.len() < *size && check::damaged(&d.join(n))));
    let name = lead.trim_end_matches('/').rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("Fallout New Vegas");
    if let Some(d) = had.filter(|d| same(d)) {
        return d.to_path_buf();
    }
    let of_it = |d: &Path| same(d) && (d.parent() == Some(dir) || d == dir || d.parent().and_then(|g| g.file_name()).is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name)));
    find::part_of_it(dir, false, of_it).unwrap_or_else(|| dir.join(name).join("Data"))
}

/// Whether what is packed as `to`, of `size` bytes, is to be unpacked there: nothing of the player's is written over.
/// An archive or a plugin of the game that ends too early was being unpacked when that was cut short.
fn wanted(to: &Path, size: u64) -> bool {
    to.metadata().map_or(true, |m| m.len() < size && check::damaged(to))
}

/// The game in the .7z or .rar file `f`.
fn in_packed(f: &Path, had: Option<&Path>) -> Option<Rest> {
    let list = find::packed(f);
    let lead = lead_of(list.iter().map(|e| e.1.as_str()))?;
    let its: Vec<&(u64, String)> = list.iter().filter(|e| root(&e.1) == Some(&lead)).collect();
    let top = its.first()?.1.get(lead.len()..lead.len() + "data".len())?.to_string();
    let files: Vec<(u64, PathBuf)> = its.iter().filter_map(|(size, n)| Some((*size, unzip::inside(n.get(lead.len() + "data/".len()..)?)?))).filter(|f| !program(&f.1)).collect();
    let game: Vec<(u64, PathBuf)> = files.iter().filter(|f| of_the_game(&f.1.to_string_lossy())).cloned().collect();
    // (Names in other letters come out of `tar` as numbers.)
    let data = place(f.parent()?, if lead.contains('\\') { "" } else { &lead }, had, &game);
    let files = files.into_iter().filter(|(size, rel)| wanted(&data.join(rel), *size)).collect();
    Some(Rest { data, zips: vec![f.to_path_buf()], files: Vec::new(), packed: Some(Packed { lead, top, files }) })
}

/// The game in the zips of `dir`, that one of them named first.
fn in_folder(dir: &Path, had: Option<&Path>, named: Option<&Path>) -> Option<Rest> {
    let mut zips: Vec<(bool, SystemTime, PathBuf)> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) && p.is_file())
        .map(|p| (Some(p.as_path()) == named, p.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH), p))
        .collect();
    // The newest first: of a folder downloaded twice, one file has one source.
    zips.sort_by(|a, b| b.cmp(a));
    let mut lists: Vec<(PathBuf, Vec<unzip::Entry>)> = zips.into_iter().filter_map(|(_, _, p)| Some((unzip::list(&p).ok()?, p))).map(|(l, p)| (p, l)).collect();
    // The folder of the game in them, as the zip with an archive or its plugin has it. The others of the same folder
    // belong to it; without such a folder only those that hold something of the game itself.
    let lead = lead_of(lists.iter().flat_map(|(_, l)| l).map(|e| e.name.as_str()))?;
    lists.retain(|(_, l)| if lead.is_empty() { l.iter().any(|e| of_the_game(&e.name) && root(&e.name) == Some("")) } else { l.iter().any(|e| root(&e.name) == Some(&lead)) });
    let inside = |e: &unzip::Entry| e.name.get(lead.len()..).filter(|_| root(&e.name) == Some(&lead)).and_then(|r| r.get("data/".len()..)).and_then(unzip::inside);
    // (Of a file in two of them, the first counts.)
    let mut game: Vec<(u64, PathBuf)> = Vec::new();
    for (e, rel) in lists.iter().flat_map(|(_, l)| l).filter_map(|e| Some((e, inside(e)?))).filter(|(_, r)| of_the_game(&r.to_string_lossy())) {
        if !game.iter().any(|g| g.1 == rel) {
            game.push((e.size, rel));
        }
    }
    let data = place(dir, &lead, had, &game);
    let (mut taken, mut files, mut used) = (HashMap::new(), Vec::new(), Vec::new());
    for (zip, list) in lists {
        let k = used.len();
        let mut any = false;
        for e in list {
            let (rel, to) = if settings(&e.name, &lead) && data.parent().is_some() {
                (PathBuf::from("..").join(SETTINGS), data.with_file_name(SETTINGS))
            } else {
                let Some(rel) = inside(&e) else { continue };
                let to = data.join(&rel);
                (rel, to)
            };
            if program(&rel) || taken.insert(rel.to_string_lossy().to_lowercase(), ()).is_some() || !wanted(&to, e.size) {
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
    Some(Rest { data, zips: used, files, packed: None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::unzip::tests::stored;

    /// Windows' `tar` makes the .7z too.
    #[test]
    #[cfg(windows)]
    fn a_game_in_a_7z_is_unpacked() {
        let d = std::env::temp_dir().join(format!("nvv-7z-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for (k, (lead, top)) in [("New Vegas (full)", "Data"), ("FNV", "DATA")].into_iter().enumerate() {
            let (made, down) = (d.join(format!("made{k}")), d.join(format!("Загрузки {k}")));
            let data = made.join(lead).join(top);
            std::fs::create_dir_all(data.join("Music")).unwrap();
            std::fs::create_dir_all(&down).unwrap();
            for f in ["FalloutNV.esm", "Fallout - Meshes.bsa", "Fallout - Textures.bsa", "Music/a.mp3", "x.dll", "../Fallout_default.ini"] {
                std::fs::write(data.join(f), f).unwrap();
            }
            std::fs::write(made.join(lead).join("FalloutNV.exe"), "MZ").unwrap();
            let tar = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/tar.exe");
            assert!(std::process::Command::new(tar).args(["-a", "-cf", "../g.7z", lead]).current_dir(&made).status().unwrap().success());
            std::fs::rename(d.join("g.7z"), down.join("игра.7z")).unwrap();
            for named in [down.join("игра.7z"), down.clone()] {
                assert!(find::data_dir(&named).is_none());
                assert!(rest(&named).unwrap().has("falloutnv.esm"), "{lead}");
            }
            assert!(find::is_game(&down.join("игра.7z")));
            let r = rest(&down).unwrap();
            r.unpack(|_, _, _| ()).unwrap();
            assert_eq!(find::data_dir(&down), Some(r.data.clone()));
            assert_eq!(std::fs::read_to_string(r.data.join("Music/a.mp3")).unwrap(), "Music/a.mp3");
            assert!(r.data.with_file_name(SETTINGS).is_file(), "{lead}");
            assert!(!r.data.join("x.dll").exists() && !r.data.with_file_name("Data being unpacked").exists());
            assert!(rest(&down).is_none());
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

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
        zip("FNV-1-002.zip", &[(b"Fallout New Vegas/Data/FalloutNV.esm", b"TES4"), (b"Fallout New Vegas/Data/Music/a.mp3", b"la"), (b"Fallout New Vegas/FalloutNV.exe", b"MZ"), (b"Fallout New Vegas/Fallout_default.ini", b"[Fonts]"), (b"Fallout New Vegas/Backup/Fallout_default.ini", b"old"), (b"Fallout New Vegas/Data/NVSE/x.dll", b"MZ")]);
        zip("FNV-1-003.zip", &[(b"Fallout New Vegas/Data/Fallout - Meshes.bsa", b"meshes"), (b"Fallout New Vegas/Data/../../../out.txt", b"no")]);
        zip("Some mod.zip", &[(b"Data/textures/a.dds", b"dds"), (b"Fallout New Vegas/readme.txt", b"x")]);
        std::fs::write(d.join("broken.zip"), "PK").unwrap();
        // A translation that lies there too, and is newer.
        zip("RU.zip", &[(b"Data/FalloutNV.esm", b"TES4 ru")]);
        for named in [d.join("Fallout New Vegas"), game.join("Data"), d.join("FNV-1-002.zip"), d.clone()] {
            assert!(find::data_dir(&named).is_none());
            let r = rest(&named).unwrap();
            assert_eq!((&r.data, r.zips.len(), r.files.len(), r.bytes()), (&game.join("Data"), 3, 5, 27), "{}", named.display());
            assert!(r.has("falloutnv.esm") && !r.has("Fallout - Sound.bsa"));
        }
        let mut said = Vec::new();
        rest(&d.join("Fallout New Vegas")).unwrap().unpack(|i, n, f| said.push(format!("{i}/{n} {f}"))).unwrap();
        assert_eq!(said.len(), 5);
        assert_eq!(std::fs::read(game.join(SETTINGS)).unwrap(), b"[Fonts]");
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
        // Neither an unpacked translation nor another edition is unpacked into; that edition's copy stays as it is.
        for (dir, esm) in [("Mod/Data", "TES4 mod"), ("Old/Fallout New Vegas/Data", "TES4 old")] {
            std::fs::create_dir_all(d.join(dir)).unwrap();
            std::fs::write(d.join(dir).join("FalloutNV.esm"), esm).unwrap();
        }
        for a in &find::ARCHIVES[..2] {
            std::fs::write(d.join("Old/Fallout New Vegas/Data").join(a), "another edition").unwrap();
        }
        assert_eq!(rest(&d).unwrap().data, r.data);
        let dropped = in_it(&d.join("all.zip")).unwrap();
        assert_eq!((&dropped.data, dropped.is_empty()), (&r.data, false));
        dropped.unpack(|_, _, _| ()).unwrap();
        let dropped = in_it(&d.join("all.zip")).unwrap();
        assert_eq!((&dropped.data, dropped.is_empty()), (&r.data, true));
        assert!(more(&d.join("Old/Fallout New Vegas/Data"), &["FalloutNV.esm".to_string()]).is_none());
        assert_eq!(std::fs::read(d.join("Mod/Data/FalloutNV.esm")).unwrap(), b"TES4 mod");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
