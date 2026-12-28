// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! The mods' layer (nvv_cooked::files): of a cook made over the plain game's, only what differs.

use nvv_cooked::datapack::{self, DataPack};
use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};

/// The cook's own work files: never copied to the Vita.
pub const WORK: &str = "_work";
const PRIVATE: [&str; 4] = ["cook-log.txt", "cook-files.txt", "cook-manifest.txt", "cook-id.txt"];

/// Every file in `dir`, by its path there with `/`, without the work folder and what is not the cook's
/// (`datapack::OWN`: the mods, the saves).
pub fn files(dir: &Path) -> Vec<String> {
    fn walk(dir: &Path, rel: &str, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = format!("{rel}{}", e.file_name().to_string_lossy());
            match e.file_type() {
                Ok(_) if rel.is_empty() && datapack::own(&name) => {}
                Ok(t) if t.is_dir() && name != WORK => walk(&e.path(), &format!("{name}/"), out),
                Ok(t) if t.is_file() => out.push(name),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, "", &mut out);
    out.sort();
    out
}

pub fn hash(bytes: &[u8], from: u64) -> u64 {
    bytes.iter().fold(from, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}
pub const HASH: u64 = 0xcbf2_9ce4_8422_2325;

/// A cook's files as the tools wrote them, whether they lie singly or in its pack.
struct Whole<'a> {
    dir: &'a Path,
    pack: Option<DataPack>,
}

impl Whole<'_> {
    fn of(dir: &Path) -> Whole<'_> {
        Whole { dir, pack: DataPack::open(dir) }
    }

    fn files(&self) -> Vec<String> {
        let mut out: Vec<String> = files(self.dir).into_iter().filter(|f| !f.starts_with("data/")).collect();
        out.extend(self.pack.iter().flat_map(DataPack::files).map(|(n, _)| n.to_string()));
        out.sort();
        out.dedup();
        out
    }

    /// Where in the pack: a single file that is there is the newer one.
    fn packed(&self, f: &str) -> Option<(&DataPack, datapack::Entry)> {
        let p = self.pack.as_ref()?;
        p.find(f).filter(|_| !self.dir.join(f).exists()).map(|e| (p, e))
    }

    fn read(&self, f: &str) -> io::Result<Vec<u8>> {
        match self.packed(f) {
            Some((p, e)) => p.read(e),
            None => std::fs::read(self.dir.join(f)),
        }
    }

    fn len(&self, f: &str) -> io::Result<u64> {
        match self.packed(f) {
            Some((_, e)) if !e.table => Ok(u64::from(e.len)),
            Some((p, e)) => p.read(e).map(|b| b.len() as u64),
            None => std::fs::metadata(self.dir.join(f)).map(|m| m.len()),
        }
    }

    /// Whether `file` is this cook's `f`.
    fn same(&self, f: &str, file: &Path) -> bool {
        match self.packed(f) {
            Some((p, e)) => p.read(e).ok().zip(std::fs::read(file).ok()).is_some_and(|(a, b)| a == b),
            None => same(file, &self.dir.join(f)),
        }
    }
}

/// The files of the larger textures (`nvv_cooked::fine`) in the cooked folder `dir`.
pub fn finer_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(all) = std::fs::read_dir(dir.join("textures")) else { return Vec::new() };
    all.flatten().filter(|f| f.file_name().to_string_lossy().starts_with("fine.")).map(|f| f.path()).collect()
}

/// Which cook of the plain game `out` holds: the same for the same data, another when a pack or a list differs.
/// (The pack of its single files does not count, but what is in it. Nor do the larger textures: a level of theirs
/// goes with one picture alone, `nvv_cooked::fine`, and mods cooked before them stay good.)
pub fn cook_id(out: &Path) -> io::Result<String> {
    let mut h = HASH;
    let whole = Whole::of(out);
    for f in whole.files().iter().filter(|f| !PRIVATE.contains(&f.as_str()) && !f.starts_with("textures/fine.")) {
        h = hash(f.as_bytes(), h);
        h = hash(&whole.len(f)?.to_le_bytes(), h);
        // The indexes say what is in the parts; the texts are small.
        if f.ends_with(".idx") || (f.ends_with(".txt") && !f.contains("/dialogue/")) {
            h = hash(&whole.read(f)?, h);
        }
    }
    Ok(format!("{h:016x}"))
}

/// Copies the plain cook's texts, which the tools read straight from the folder they write, into `work`.
pub fn seed(base: &Path, work: &Path) -> io::Result<usize> {
    let whole = Whole::of(base);
    let texts: Vec<String> = whole.files().into_iter().filter(|f| [".txt", ".jsonl", ".json"].iter().any(|e| f.ends_with(e)) && !PRIVATE.contains(&f.as_str())).collect();
    for f in &texts {
        let to = work.join(f);
        std::fs::create_dir_all(to.parent().unwrap_or(work))?;
        std::fs::write(to, whole.read(f)?)?;
    }
    Ok(texts.len())
}

fn same(a: &Path, b: &Path) -> bool {
    use std::io::Read;
    let len = |p: &Path| std::fs::metadata(p).ok().map(|m| m.len());
    if len(a).is_none() || len(a) != len(b) {
        return false;
    }
    let (Ok(mut a), Ok(mut b)) = (std::fs::File::open(a), std::fs::File::open(b)) else { return false };
    let (mut x, mut y) = (vec![0; 1 << 18], vec![0; 1 << 18]);
    loop {
        let Ok(n) = a.read(&mut x) else { return false };
        if n == 0 {
            return true;
        }
        if b.read_exact(&mut y[..n]).is_err() || x[..n] != y[..n] {
            return false;
        }
    }
}

/// `voice/voices.012` or `voice/voices.idx`: the pack `voice/voices`.
fn pack_of(f: &str) -> Option<&str> {
    let (stem, end) = f.rsplit_once('.')?;
    (end == "idx" && f != "nav/nvf.idx" || end.len() == 3 && end.bytes().all(|b| b.is_ascii_digit())).then_some(stem)
}

/// Files read as one: a layer has both or neither.
const PAIRS: [[&str; 2]; 2] = [["nav/nvf.idx", "nvf.bin"], ["voice/voices.idx", "voices.times"]];

/// How a folder stands: its files, how long they are and when they were written.
pub type Standing = Vec<(String, u64, Option<std::time::SystemTime>)>;

/// How `dir` stands. A cook of mods looks at the plain game's before and after: nothing there may change.
pub fn standing(dir: &Path) -> Standing {
    let of = |f: String| std::fs::metadata(dir.join(&f)).map_or((f.clone(), 0, None), |m| (f, m.len(), m.modified().ok()));
    files(dir).into_iter().map(of).collect()
}

/// What of `work` goes into the layer: files the plain cook lacks or has otherwise; packs whole (the packer left
/// out what is the same), unless nothing is in them.
pub fn differing(work: &Path, base: &Path) -> Vec<String> {
    let all = files(work);
    let base = Whole::of(base);
    let filled: HashSet<&str> = all.iter().filter(|f| !f.ends_with(".idx")).filter_map(|f| pack_of(f)).collect();
    let mut keep: Vec<String> = all
        .iter()
        .filter(|f| !PRIVATE.contains(&f.as_str()))
        .filter(|f| match pack_of(f) {
            Some(stem) => filled.contains(stem),
            None => !base.same(f, &work.join(f)),
        })
        .cloned()
        .collect();
    for [a, b] in PAIRS {
        let b = format!("{}/{b}", a.split('/').next().unwrap_or_default());
        for (x, y) in [(a, b.as_str()), (b.as_str(), a)] {
            if keep.iter().any(|k| k == x) && !keep.iter().any(|k| k == y) && work.join(y).is_file() {
                keep.push(y.to_string());
            }
        }
    }
    keep.sort();
    keep
}

/// Makes `to` the layer: `keep` moved there from `work`, what else it held gone, `layer.txt` last. A file that is
/// there already as it should be is left alone, so that a copy to the card passes it over. Its single files go
/// into its pack. Its size in bytes.
pub fn write(work: &Path, to: &Path, keep: &[String], base_id: &str, texts: &[(&str, String)], about: &str) -> io::Result<u64> {
    let _ = std::fs::remove_file(to.join("layer.txt"));
    let wanted: HashSet<String> = keep.iter().map(String::as_str).chain(texts.iter().map(|t| t.0)).map(str::to_lowercase).collect();
    for f in files(to).iter().filter(|f| !f.starts_with("data/") && !wanted.contains(&f.to_lowercase())) {
        std::fs::remove_file(to.join(f))?;
    }
    let (mut size, mut id) = (0, HASH);
    for f in keep {
        let (from, at) = (work.join(f), to.join(f));
        let len = std::fs::metadata(&from)?.len();
        // (The larger textures come and go with the player's choice: the layer is the same one.)
        let named = !f.starts_with("textures/fine.");
        if named {
            size += len;
            id = hash(&len.to_le_bytes(), hash(f.as_bytes(), id));
        }
        if named && (f.ends_with(".idx") || f.ends_with(".txt")) {
            id = hash(&std::fs::read(&from)?, id);
        }
        if !same(&from, &at) {
            std::fs::create_dir_all(at.parent().unwrap_or(to))?;
            let _ = std::fs::remove_file(&at);
            std::fs::rename(&from, &at).or_else(|_| std::fs::copy(&from, &at).map(drop))?;
        }
    }
    std::fs::create_dir_all(to)?;
    for (f, t) in texts {
        if !std::fs::read_to_string(to.join(f)).is_ok_and(|had| had == *t) {
            std::fs::write(to.join(f), t)?;
        }
        id = hash(t.as_bytes(), id);
    }
    id = hash(about.as_bytes(), id);
    datapack::write_anew(to)?;
    empty_folders(to);
    std::fs::write(to.join("layer.txt"), format!("NVL1\nbase {base_id}\nid {id:016x}\n{about}size {size}\n"))?;
    Ok(size)
}

/// How many MiB of textures the layer has, larger ones aside, when that is far over what the game keeps for the
/// mods' at a time (24 MiB under GameOS, 10 without: nvv_game::detail): the player is told.
pub fn too_large(to: &Path) -> Option<u64> {
    let own = std::fs::read_dir(to.join("textures")).into_iter().flatten().flatten().filter(|e| !e.file_name().to_string_lossy().starts_with("fine."));
    let mib = own.filter_map(|e| Some(e.metadata().ok()?.len())).sum::<u64>() >> 20;
    (mib > 150).then_some(mib)
}

/// The larger textures of the layer `to`: in it when `wanted`, else kept in `aside`.
pub fn finer_kept(to: &Path, aside: &Path, wanted: bool) -> io::Result<()> {
    let of = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    let (from, dest) = if wanted { (of(aside), to.join("textures")) } else { (finer_files(to), aside.to_path_buf()) };
    if from.is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(&dest)?;
    for f in &from {
        std::fs::rename(f, dest.join(f.file_name().unwrap_or_default()))?;
    }
    empty_folders(to);
    Ok(())
}

pub fn empty_folders(dir: &Path) {
    let inside: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    for d in inside {
        empty_folders(&d);
        let _ = std::fs::remove_dir(d); // only an empty one goes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layers_larger_textures_come_and_go() {
        let d = std::env::temp_dir().join(format!("nvv-layer-finer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (to, aside) = (d.join("cooked"), d.join("_work/finer"));
        std::fs::create_dir_all(to.join("textures")).unwrap();
        for f in ["fine.idx", "fine.000", "textures.idx"] {
            std::fs::write(to.join("textures").join(f), f).unwrap();
        }
        finer_kept(&to, &aside, true).unwrap();
        assert_eq!(finer_files(&to).len(), 2);
        finer_kept(&to, &aside, false).unwrap();
        finer_kept(&to, &aside, false).unwrap();
        assert_eq!(files(&to), ["textures/textures.idx"]);
        finer_kept(&to, &aside, true).unwrap();
        assert_eq!(files(&to), ["textures/fine.000", "textures/fine.idx", "textures/textures.idx"]);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_layer_holds_what_differs_and_is_written_again_in_place() {
        let d = std::env::temp_dir().join(format!("nvv-layer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let put = |f: &str, t: &str| {
            std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
            std::fs::write(d.join(f), t).unwrap();
        };
        for (f, t) in [("base/a.txt", "one"), ("base/actors/b.txt", "two"), ("base/world/world.idx", "x"), ("base/nav/nvf.idx", "i"), ("base/nav/nvf.bin", "1")] {
            put(f, t);
        }
        let id = cook_id(&d.join("base")).unwrap();
        for (f, t) in [
            ("work/a.txt", "one"),
            ("work/actors/b.txt", "TWO"),
            ("work/world/world.idx", "empty"),
            ("work/textures/textures.idx", "x"),
            ("work/textures/textures.000", "picture"),
            ("work/nav/nvf.idx", "i"),
            ("work/nav/nvf.bin", "2"),
            ("work/_work/done/world", "3 s"),
            ("work/cook-log.txt", "log"),
        ] {
            put(f, t);
        }
        let (work, base, to) = (d.join("work"), d.join("base"), d.join("layer"));
        let keep = differing(&work, &base);
        assert_eq!(keep, ["actors/b.txt", "nav/nvf.bin", "nav/nvf.idx", "textures/textures.000", "textures/textures.idx"]);
        put("layer/old/gone.txt", "");
        write(&work, &to, &keep, &id, &[("plugins.txt", "A.esm\n".into())], "name Mods\nmod A\n").unwrap();
        assert_eq!(files(&to), ["data/data.000", "data/data.idx", "layer.txt", "plugins.txt", "textures/textures.000", "textures/textures.idx"]);
        assert!(std::fs::read_to_string(to.join("layer.txt")).unwrap().ends_with("\nname Mods\nmod A\nsize 13\n"));
        let whole = Whole::of(&to);
        assert_eq!(whole.files(), ["actors/b.txt", "layer.txt", "nav/nvf.bin", "nav/nvf.idx", "plugins.txt", "textures/textures.000", "textures/textures.idx"]);
        assert_eq!((whole.read("actors/b.txt").unwrap(), whole.read("nav/nvf.bin").unwrap()), (b"TWO".to_vec(), b"2".to_vec()));
        // The plain cook in its pack is the same cook, and the same differs from it.
        datapack::write(&base, &base, true).unwrap().unwrap();
        assert!(!base.join("a.txt").exists());
        assert_eq!(cook_id(&base).unwrap(), id);
        put("work/actors/b.txt", "two");
        put("work/a.txt", "ONE");
        assert_eq!(differing(&work, &base), ["a.txt"]);
        assert_eq!(seed(&base, &d.join("seeded")).unwrap(), 2);
        assert_eq!(std::fs::read_to_string(d.join("seeded/actors/b.txt")).unwrap(), "two");
        // Another set of mods: nothing of the last one stays.
        write(&work, &to, &["a.txt".into()], &id, &[], "").unwrap();
        assert_eq!(Whole::of(&to).files(), ["a.txt", "layer.txt"]);
        assert!(std::fs::read_to_string(to.join("layer.txt")).unwrap().starts_with(&format!("NVL1\nbase {id}\n")) && !to.join("old").exists());
        put("base/a.txt", "another");
        assert_ne!(cook_id(&base).unwrap(), id);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Two mods in both orders, one taken away, one changed, over single files and over a pack: the game's cook
    /// stays the same to the byte and the minute.
    #[test]
    fn making_layers_never_touches_the_plain_cook() {
        let d = std::env::temp_dir().join(format!("nvv-layer-base-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let put = |f: &str, t: &str| {
            std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
            std::fs::write(d.join(f), t).unwrap();
        };
        for (f, t) in [("a.txt", "one"), ("actors/b.txt", "two"), ("c.jsonl", "{}"), ("textures/textures.idx", "i"), ("textures/textures.000", "picture"), ("cook-id.txt", "id")] {
            put(&format!("base/{f}"), t);
        }
        let base = d.join("base");
        let bytes = || files(&base).into_iter().map(|f| (std::fs::read(base.join(&f)).unwrap(), f)).collect::<Vec<_>>();
        for packed in [false, true] {
            if packed {
                datapack::write(&base, &base, true).unwrap().unwrap();
            }
            let (was, stood) = (bytes(), standing(&base));
            let id = cook_id(&base).unwrap();
            let mut layers = Vec::new();
            for (n, mods) in [["red", "blue"].as_slice(), &["blue", "red"], &["red"], &["red", "green"]].into_iter().enumerate() {
                let work = d.join(format!("work-{packed}-{n}"));
                seed(&base, &work).unwrap();
                for m in mods {
                    std::fs::write(work.join("a.txt"), m).unwrap();
                    std::fs::write(work.join(format!("{m}.txt")), m).unwrap();
                }
                let to = d.join("mods/Set");
                let keep = differing(&work, &base);
                write(&work, &to, &keep, &id, &[], "").unwrap();
                let whole = Whole::of(&to);
                assert_eq!(whole.read("a.txt").unwrap(), mods.last().unwrap().as_bytes(), "the later mod wins");
                assert_eq!(whole.files().len(), mods.len() + 2, "{:?}: only what differs, nothing of the last set", whole.files());
                layers.push(keep);
            }
            assert_eq!(layers[0], layers[1]);
            assert!(bytes() == was && standing(&base) == stood);
            assert_eq!(cook_id(&base).unwrap(), id);
        }
        put("base/a.txt", "three");
        assert!(standing(&base).iter().any(|f| f.0 == "a.txt" && f.1 == 5), "a change is seen");
        std::fs::remove_dir_all(d).unwrap();
    }
}
