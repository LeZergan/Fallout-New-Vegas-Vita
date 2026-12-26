//! The world pack: every cell's geometry, collision and navmesh in a few big files,
//! `world/world.000`, `.001`, ... with an index, `world/world.idx` (`texpak`'s layout),
//! made by `nvv-texpak` after a cook.
//!
//! Why: a cell was three small files in three folders, and the Vita takes some 57 ms to open
//! one, longer than it takes to read it. Here they lie next to each other, and next to the
//! neighbouring cells' (along a Z-curve), so walking reads forwards in files already open. A
//! place without a file (no collision, no navmesh, the edge of the world) is known from the
//! index, where the card used to be asked.
//!
//! Files are named by their path under the cooked folder (`exterior/-1_-1/000DA726_-1_-1.nvc`);
//! a cook without the pack reads the loose ones.

use crate::texpak::{self, Entry, Made, Pack};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// The pack's folder in the cooked folder, and its files' stem.
pub const WORLD_DIR: &str = "world";

/// What goes in: the folders (walked whole) and the extension of their files.
const CONTENTS: [(&str, &str); 5] = [
    (crate::EXTERIOR_DIR, "nvc"),
    (crate::DISTANT_DIR, "nvc"),
    ("interiors", "nvc"),
    (crate::collision::COLLISION_DIR, "nvx"),
    (crate::nav::NAV_DIR, "nvn"),
];

/// The key of a file: FNV-1a of its path under the cooked folder, with `/` between folders.
pub fn key(rel: &str) -> u64 {
    rel.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ if b == b'\\' { b'/' } else { b.to_ascii_lowercase() } as u64).wrapping_mul(0x100_0000_01b3))
}

static PACKS: OnceLock<Mutex<HashMap<PathBuf, Option<Arc<Pack>>>>> = OnceLock::new();

/// The world pack of a cooked folder, its index read once (None when it has none).
pub fn pack(cooked: &Path) -> Option<Arc<Pack>> {
    let mut all = PACKS.get_or_init(Default::default).lock().unwrap_or_else(|p| p.into_inner());
    if let Some(p) = all.get(cooked) {
        return p.clone();
    }
    let p = Pack::open_stem(&cooked.join(WORLD_DIR), WORLD_DIR, true).map(Arc::new);
    all.insert(cooked.to_path_buf(), p.clone());
    p
}

fn forget(cooked: &Path) {
    PACKS.get_or_init(Default::default).lock().unwrap_or_else(|p| p.into_inner()).remove(cooked);
}

fn relative(cooked: &Path, path: &Path) -> Option<String> {
    Some(path.strip_prefix(cooked).ok()?.to_string_lossy().into_owned())
}

/// A world file's bytes: `path` as the loose file's would be, under `cooked`. With a pack, a
/// file it lacks is not looked for on the card.
pub fn read(cooked: &Path, path: &Path) -> Option<Vec<u8>> {
    match (pack(cooked), relative(cooked, path)) {
        (Some(p), Some(rel)) => p.find(key(&rel)).and_then(|e| p.read_entry(e)),
        _ => crate::files::read(path).ok(),
    }
}

/// As [`read`], not copied when it is kept in memory (`crate::keep`).
pub fn shared(cooked: &Path, path: &Path) -> Option<Arc<Vec<u8>>> {
    match (pack(cooked), relative(cooked, path)) {
        (Some(p), Some(rel)) => p.find(key(&rel)).and_then(|e| p.shared(e)),
        _ => crate::files::read(path).ok().map(Arc::new),
    }
}

/// Reads world files into memory for later, until `go` says no (then false). A place's
/// geometry, collision and navmesh lie beside each other: one read for the three.
pub fn ahead(cooked: &Path, paths: &[PathBuf], go: &dyn Fn() -> bool) -> bool {
    let Some(p) = pack(cooked) else { return true };
    p.ahead(paths.iter().filter_map(|f| p.find(key(&relative(cooked, f)?))).collect(), go)
}

/// An exterior cell's files: geometry, collision and navmesh.
pub fn cell_files(cooked: &Path, world: u32, grid: (i32, i32)) -> [PathBuf; 3] {
    [
        crate::cell_path(cooked, crate::EXTERIOR_DIR, world, grid),
        crate::collision::cell_path(cooked, world, grid),
        cooked.join(crate::nav::exterior_path(world, grid.0, grid.1)),
    ]
}

/// An interior's files: geometry, collision and navmesh.
pub fn interior_files(cooked: &Path, cell: u32) -> [PathBuf; 3] {
    [cooked.join("interiors").join(crate::interiors::file_name(cell)), crate::collision::interior_path(cooked, cell), cooked.join(crate::nav::interior_path(cell))]
}

/// Reads a place's files and the textures its geometry names into memory for later, until `go`
/// says no (then false). Textures `loaded` says are on the GPU are left out.
pub fn place_ahead(cooked: &Path, files: &[PathBuf; 3], loaded: &dyn Fn(&str) -> bool, go: &dyn Fn() -> bool) -> bool {
    crate::keep::unhurried(|| place_in(cooked, files, loaded, go))
}

fn place_in(cooked: &Path, files: &[PathBuf; 3], loaded: &dyn Fn(&str) -> bool, go: &dyn Fn() -> bool) -> bool {
    if !ahead(cooked, files, go) {
        return false;
    }
    let Some(p) = pack(cooked) else { return true };
    let cell = relative(cooked, &files[0]).and_then(|rel| p.find(key(&rel))).filter(|e| p.kept(*e)).and_then(|e| p.shared(e));
    let Some(mut names) = cell.and_then(|b| crate::CookedCell::texture_names(&b).ok()) else { return true };
    names.retain(|n| !loaded(n));
    go() && texpak::ahead(cooked, &names, go)
}

/// A world file's length, None when there is no such file. A loose one counts beside a pack
/// too: this is what a cook asks to know what is done.
pub fn size(cooked: &Path, path: &Path) -> Option<u64> {
    let packed = pack(cooked).zip(relative(cooked, path)).and_then(|(p, rel)| p.find(key(&rel)));
    packed.map(|e| e.len as u64).or_else(|| crate::files::metadata(path).ok().map(|m| m.len()))
}

/// Whether the world pack is there and lacks `path`: known from its index, without a read.
pub fn lacks(cooked: &Path, path: &Path) -> bool {
    pack(cooked).zip(relative(cooked, path)).is_some_and(|(p, rel)| p.find(key(&rel)).is_none())
}

/// Whether the world pack has `path`: one that then cannot be read is worth another go
/// ([`crate::again`]).
pub fn holds(cooked: &Path, path: &Path) -> bool {
    pack(cooked).zip(relative(cooked, path)).is_some_and(|(p, rel)| p.find(key(&rel)).is_some())
}

/// Whether the cooked folder has files of `sub` (`exterior`, `nav`...), packed or loose.
pub fn has(cooked: &Path, sub: &str) -> bool {
    // The folders' own order is the packing order, so each is there if the pack is: an empty
    // one left no folder to pack.
    // (The pack's index is in memory; the card was asked first, 143-263 ms of a frame.)
    pack(cooked).is_some() || crate::files::is_dir(cooked.join(sub))
}

/// Where a file goes: exterior places first (by worldspace, then along the Z-curve), then the
/// distant squares, then the interiors; a place's geometry, collision and navmesh together.
fn place(sub: &str, stem: &str) -> (u8, u32, u64, i32, i32, u8) {
    let what = CONTENTS.iter().position(|c| c.0 == sub).unwrap_or(0) as u8;
    let cell = |s: &str| u32::from_str_radix(s, 16).ok();
    // A navmesh of the main worldspace names no world.
    let main = crate::nav::MAIN_WORLD;
    let grid = texpak::parse_grid(stem).or_else(|| {
        let (x, y) = stem.split_once('_')?;
        Some((main, (x.parse().ok()?, y.parse().ok()?)))
    });
    match grid {
        Some((w, (x, y))) => {
            let kind = u8::from(sub == crate::DISTANT_DIR);
            // The main worldspace before the others.
            (kind, if w == main { 0 } else { w }, texpak::z_curve(x, y), x, y, what)
        }
        None => (2, cell(stem).unwrap_or(u32::MAX), 0, 0, 0, what),
    }
}

/// Every loose file that goes into the pack: its place, path and length (from the folder's listing: asking for
/// each of some 27000 files took longer than reading them).
#[allow(clippy::type_complexity)]
fn loose(cooked: &Path) -> Vec<((u8, u32, u64, i32, i32, u8), String, PathBuf, u64)> {
    let mut out = Vec::new();
    for (sub, ext) in CONTENTS {
        let mut dirs = vec![cooked.join(sub)];
        while let Some(d) = dirs.pop() {
            for f in std::fs::read_dir(d).into_iter().flatten().flatten() {
                let p = f.path();
                if f.file_type().is_ok_and(|t| t.is_dir()) {
                    dirs.push(p);
                } else if p.extension().is_some_and(|e| e == ext) {
                    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    if let Some(rel) = relative(cooked, &p) {
                        let len = f.metadata().map_or(0, |m| m.len());
                        out.push((place(sub, &stem), rel, p, len));
                    }
                }
            }
        }
    }
    out.sort();
    out
}

/// The loose cell files in the pack's order (for the order of their textures).
pub fn loose_cells(cooked: &Path) -> Vec<PathBuf> {
    loose(cooked).into_iter().filter(|f| f.2.extension().is_some_and(|e| e == "nvc")).map(|f| f.2).collect()
}

/// Packs the loose world files, over those of the same name already in the pack; with `clean`
/// the loose ones are removed once they are in it. Files of an earlier pack that were not
/// cooked again keep their order among themselves, after the new ones.
pub fn write(cooked: &Path, clean: bool) -> io::Result<Made> {
    forget(cooked);
    let files = loose(cooked);
    let mut order: HashMap<u64, u32> = HashMap::new();
    let mut list = Vec::with_capacity(files.len());
    for (i, (_, rel, path, len)) in files.into_iter().enumerate() {
        let k = key(&rel);
        if order.insert(k, i as u32).is_some() {
            return Err(io::Error::other(format!("two world files share a key: {rel}")));
        }
        list.push((k, path, len));
    }
    let out = cooked.join(WORLD_DIR);
    if list.is_empty() && !out.is_dir() {
        return Ok(Made::default());
    }
    std::fs::create_dir_all(&out)?;
    let made = texpak::write_files(&out, WORLD_DIR, true, list, clean, &order, None)?;
    if clean {
        for (sub, _) in CONTENTS {
            remove_empty(&cooked.join(sub));
        }
    }
    forget(cooked);
    Ok(made)
}

/// Removes the empty folders in `dir` (and `dir` itself when nothing is left in it).
fn remove_empty(dir: &Path) {
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if f.path().is_dir() {
            remove_empty(&f.path());
        }
    }
    let _ = std::fs::remove_dir(dir); // only an empty one goes
}

/// The entries of the pack as they lie in it.
pub fn entries(cooked: &Path) -> Vec<Entry> {
    pack(cooked).map(|p| p.in_order()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_places_files_lie_together_and_read_back() {
        let dir = std::env::temp_dir().join(format!("nvv_worldpak_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let w = crate::nav::MAIN_WORLD;
        let cell = |x, y| crate::cell_path(&dir, crate::EXTERIOR_DIR, w, (x, y));
        let solid = |x, y| crate::collision::cell_path(&dir, w, (x, y));
        let nav = |x, y| dir.join(crate::nav::exterior_path(w, x, y));
        let room = dir.join("interiors").join(crate::interiors::file_name(0x1234));
        let put = |p: &Path, b: &[u8]| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b).unwrap();
        };
        for (x, y) in [(5, -3), (0, 0), (1, 0)] {
            put(&cell(x, y), format!("cell {x} {y}").as_bytes());
            put(&solid(x, y), format!("solid {x} {y}").as_bytes());
            put(&nav(x, y), format!("nav {x} {y}").as_bytes());
        }
        put(&room, b"room");
        put(&dir.join("interiors").join("interiors.txt"), b"a list");
        assert_eq!(read(&dir, &cell(0, 0)).as_deref(), Some(&b"cell 0 0"[..])); // loose
        assert_eq!(size(&dir, &room), Some(4));

        let made = write(&dir, true).unwrap();
        assert_eq!((made.textures, made.cleaned), (10, 10));
        assert!(!cell(0, 0).exists() && !dir.join(crate::EXTERIOR_DIR).exists());
        assert!(dir.join("interiors").join("interiors.txt").exists());
        assert!(has(&dir, crate::EXTERIOR_DIR) && has(&dir, crate::nav::NAV_DIR));
        for (x, y) in [(5, -3), (0, 0), (1, 0)] {
            assert_eq!(read(&dir, &cell(x, y)).unwrap(), format!("cell {x} {y}").as_bytes());
            assert_eq!(read(&dir, &solid(x, y)).unwrap(), format!("solid {x} {y}").as_bytes());
            assert_eq!(read(&dir, &nav(x, y)).unwrap(), format!("nav {x} {y}").as_bytes());
        }
        assert_eq!(read(&dir, &room).as_deref(), Some(&b"room"[..]));
        assert_eq!(read(&dir, &cell(9, 9)), None);
        assert!(holds(&dir, &cell(0, 0)) && !holds(&dir, &cell(9, 9)));
        // (0, 0) and (1, 0) are neighbours on the curve, each place whole, the room last.
        let k = |p: PathBuf| key(&relative(&dir, &p).unwrap());
        let lie: Vec<u64> = entries(&dir).iter().map(|e| e.key).collect();
        let at = |p: PathBuf| lie.iter().position(|x| *x == k(p.clone())).unwrap();
        for (x, y) in [(5, -3), (0, 0), (1, 0)] {
            assert_eq!((at(solid(x, y)), at(nav(x, y))), (at(cell(x, y)) + 1, at(cell(x, y)) + 2));
        }
        assert_eq!(at(cell(1, 0)), at(cell(0, 0)) + 3);
        assert_eq!(at(room.clone()), 9);

        // One cell cooked again: it alone changes.
        put(&cell(0, 0), b"new");
        write(&dir, true).unwrap();
        assert_eq!(read(&dir, &cell(0, 0)).as_deref(), Some(&b"new"[..]));
        assert_eq!(read(&dir, &solid(1, 0)).as_deref(), Some(&b"solid 1 0"[..]));
        assert_eq!(entries(&dir).len(), 10);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
