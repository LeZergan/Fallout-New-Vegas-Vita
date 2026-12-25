// New Vitas. SPDX-License-Identifier: GPL-3.0-or-later
//! The cooked folder's single files in one pack: `data/data.idx` and `data/data.000`... Some 5,900
//! files (lists, skeletons, sounds, music, pictures of the interface) cost the Vita's card some
//! 57 ms each to open or even to ask for; the pack's index is read once at the start and says
//! where each lies, what is in a folder and what is not there at all.
//!
//! Every reader asks by path as before: `crate::files` looks here first ([`mount`], [`find`]). The
//! packs of the cells, textures, models, voices and lips stay as they are beside it, and so do
//! the few files named in [`BESIDE`].
//!
//! `data.idx`, little endian: `NVDP`, version, number of files, bytes of the names; the files by
//! key (`worldpak::key` of the path): key u64, part u16, kind u16 (1: a list as a table,
//! `crate::table`), offset u32, bytes u32, where the name begins u32, its length u32; the names, by path.

use crate::table::{self, Table};
use crate::worldpak::key;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::SystemTime;

pub const DIR: &str = "data";
const INDEX: &str = "data.idx";
/// The index of a pack that is whole but not yet in place.
const INDEX_NEW: &str = "data.idx.new";
const MAGIC: &[u8; 4] = b"NVDP";
const VERSION: u32 = 1;
const HEAD: usize = 16;
const ROW: usize = 28;
/// The largest index that is read.
const LARGEST_INDEX: usize = 16 << 20;
/// Parts that stand open, the latest used last (a song that plays holds its own besides). With
/// the other packs' 32 the Vita has handles for no more than some 50.
const OPEN: usize = 8;

/// Files that stay outside: read or written by themselves, by the cooker too.
pub const BESIDE: [&str; 9] = ["game.snap", "cook-id.txt", "cook-log.txt", "cook-manifest.txt", "layer.txt", "profile.txt", "plugins.txt", "codepage.txt", "_work"];
/// The folders with packs of their own.
const PACKS: [&str; 5] = ["world", "textures", "packs", "voice", "lips"];

/// Whether a file of the cook (its path there with `/`) belongs in the pack.
pub fn takes(rel: &str) -> bool {
    let low = rel.to_ascii_lowercase();
    let (top, name) = (low.split('/').next().unwrap_or_default(), low.rsplit('/').next().unwrap_or_default());
    let end = name.rsplit_once('.').map_or("", |(_, e)| e);
    let part = end == "idx" || end == "times" || (end.len() == 3 && end.bytes().all(|b| b.is_ascii_digit()));
    !(BESIDE.contains(&top)
        || top == DIR
        || PACKS.contains(&top) && part
        || ["actors/models/", "actors/anims/", "actors/parts/"].iter().any(|d| low.starts_with(d))
        || end == "zip"
        || end == "new"
        || name.contains(".bak"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub part: u16,
    /// Kept as a table: its file is a text.
    pub table: bool,
    pub offset: u32,
    pub len: u32,
    name: (u32, u32),
}

/// An open pack.
pub struct DataPack {
    root: PathBuf,
    index: Vec<u8>,
    count: usize,
    pub modified: Option<SystemTime>,
    /// What lies in the cooked folder itself besides, lower case. A file neither in the pack nor
    /// in a folder named here is not there, and the card is not asked.
    beside: HashSet<String>,
    open: Mutex<VecDeque<(u16, Arc<File>)>>,
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn part_path(root: &Path, part: u16) -> PathBuf {
    root.join(DIR).join(format!("data.{part:03}"))
}

/// The path in folder `root` of `path`, with `/` between and `..` taken out; None outside of it.
pub fn rel(root: &Path, path: &Path) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for c in path.strip_prefix(root).ok()?.components() {
        match c {
            Component::Normal(s) => parts.push(s.to_str()?),
            Component::ParentDir => {
                parts.pop()?;
            }
            _ => {}
        }
    }
    Some(parts.join("/"))
}

impl DataPack {
    /// The pack of the cooked folder `root`; None without one, or when its index is damaged.
    pub fn open(root: &Path) -> Option<DataPack> {
        let at = root.join(DIR).join(INDEX);
        let index = std::fs::read(&at).ok()?;
        let mut pack = DataPack { root: root.to_path_buf(), count: check(&index)?, index, modified: std::fs::metadata(&at).and_then(|m| m.modified()).ok(), beside: HashSet::new(), open: Default::default() };
        pack.beside = std::fs::read_dir(root).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().to_lowercase()).collect();
        Some(pack)
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    fn row(&self, k: usize) -> (u64, Entry) {
        let r = &self.index[HEAD + k * ROW..][..ROW];
        let e = Entry { part: u16::from_le_bytes([r[8], r[9]]), table: r[10] == 1, offset: u32_at(r, 12), len: u32_at(r, 16), name: (u32_at(r, 20), u32_at(r, 24)) };
        (u64::from_le_bytes(r[..8].try_into().expect("eight bytes")), e)
    }

    /// A file by its path here.
    pub fn find(&self, rel: &str) -> Option<Entry> {
        let want = key(rel);
        let (mut a, mut z) = (0, self.count);
        while a < z {
            let m = (a + z) / 2;
            let (k, e) = self.row(m);
            match k.cmp(&want) {
                std::cmp::Ordering::Less => a = m + 1,
                std::cmp::Ordering::Greater => z = m,
                std::cmp::Ordering::Equal => return Some(e),
            }
        }
        None
    }

    pub fn name(&self, e: Entry) -> &str {
        let at = HEAD + self.count * ROW + e.name.0 as usize;
        self.index.get(at..at + e.name.1 as usize).and_then(|b| std::str::from_utf8(b).ok()).unwrap_or_default()
    }

    /// Every file, by path.
    pub fn files(&self) -> Vec<(&str, Entry)> {
        let mut all: Vec<(&str, Entry)> = (0..self.count).map(|k| self.row(k).1).map(|e| (self.name(e), e)).collect();
        all.sort_unstable_by_key(|(_, e)| e.name.0);
        all
    }

    /// The names in a folder (its path here; empty: the cooked folder), files' and folders'.
    pub fn list(&self, dir: &str) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for (n, _) in self.files() {
            let inside = if dir.is_empty() {
                Some(n)
            } else {
                n.split_at_checked(dir.len()).filter(|(d, _)| d.eq_ignore_ascii_case(dir)).and_then(|(_, r)| r.strip_prefix('/'))
            };
            let Some(name) = inside.map(|i| i.split('/').next().unwrap_or(i)) else { continue };
            // By path: a folder's files come one after the other.
            if out.last() != Some(&name) {
                out.push(name);
            }
        }
        out
    }

    /// Whether files outside the pack may lie at this path.
    pub fn beside(&self, rel: &str) -> bool {
        rel.is_empty() || self.beside.contains(&rel.split('/').next().unwrap_or_default().to_lowercase())
    }

    /// The part's file, open. Nobody waits for the card here but who opens one.
    pub fn part(&self, part: u16) -> io::Result<Arc<File>> {
        let lock = || self.open.lock().unwrap_or_else(|p| p.into_inner());
        {
            let mut open = lock();
            if let Some(hit) = open.iter().position(|(p, _)| *p == part).and_then(|k| open.remove(k)) {
                let file = hit.1.clone();
                open.push_back(hit);
                return Ok(file);
            }
        }
        // The oldest is closed first, so that there is a handle.
        let oldest = {
            let mut open = lock();
            if open.len() >= OPEN { open.pop_front() } else { None }
        };
        drop(oldest);
        let file = Arc::new(File::open(part_path(&self.root, part))?);
        let mut open = lock();
        if open.iter().all(|(p, _)| *p != part) {
            open.push_back((part, file.clone()));
        }
        Ok(file)
    }

    /// The bytes as they lie in the pack: a list's are its table.
    pub fn stored(&self, e: Entry) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        out.try_reserve_exact(e.len as usize).map_err(|_| io::ErrorKind::OutOfMemory)?;
        out.resize(e.len as usize, 0);
        crate::texpak::read_at(&*self.part(e.part)?, &mut out, u64::from(e.offset))?;
        Ok(out)
    }

    pub fn table(&self, e: Entry) -> io::Result<Table> {
        Table::read(self.stored(e)?).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, format!("{}: a damaged table", self.name(e))))
    }

    /// The file as it was packed.
    pub fn read(&self, e: Entry) -> io::Result<Vec<u8>> {
        if e.table {
            self.table(e).map(|t| t.text().into_bytes())
        } else {
            self.stored(e)
        }
    }
}

/// The number of files in an index that is sound.
fn check(b: &[u8]) -> Option<usize> {
    if b.len() < HEAD || b.len() > LARGEST_INDEX || &b[..4] != MAGIC || u32_at(b, 4) != VERSION {
        return None;
    }
    let (n, names) = (u32_at(b, 8) as usize, u32_at(b, 12) as usize);
    if n.checked_mul(ROW)?.checked_add(HEAD)?.checked_add(names)? != b.len() {
        return None;
    }
    let mut last = None;
    for k in 0..n {
        let r = &b[HEAD + k * ROW..][..ROW];
        let key = u64::from_le_bytes(r[..8].try_into().ok()?);
        let end = u64::from(u32_at(r, 20)) + u64::from(u32_at(r, 24));
        if last.is_some_and(|l| l >= key) || end > names as u64 || u32_at(r, 12).checked_add(u32_at(r, 16)).is_none() {
            return None;
        }
        last = Some(key);
    }
    Some(n)
}

static MOUNTED: RwLock<Vec<Arc<DataPack>>> = RwLock::new(Vec::new());

/// Reads the pack of a cooked folder, for every reader of its files (`crate::files`) from now on.
/// False when it has none: a cook of before, in single files.
pub fn mount(root: &Path) -> bool {
    let pack = DataPack::open(root).map(Arc::new);
    let mut all = MOUNTED.write().unwrap_or_else(|p| p.into_inner());
    all.retain(|p| p.root != root);
    let there = pack.is_some();
    all.extend(pack);
    there
}

/// Reads the folder's files from the card again.
pub fn unmount(root: &Path) {
    MOUNTED.write().unwrap_or_else(|p| p.into_inner()).retain(|p| p.root != root);
}

/// Where a path of the card is, as far as the packs know.
pub enum Found {
    In(Arc<DataPack>, Entry),
    /// Not in the pack of its folder, nor beside it.
    Nowhere,
    /// To be asked of the card.
    Card,
}

/// The pack of the folder `path` is in, and its path there.
pub fn within(path: &Path) -> Option<(Arc<DataPack>, String)> {
    let all = MOUNTED.read().unwrap_or_else(|p| p.into_inner());
    all.iter().find_map(|p| Some((p.clone(), rel(&p.root, path)?)))
}

pub fn find(path: &Path) -> Found {
    let Some((pack, rel)) = within(path) else { return Found::Card };
    if let Some(e) = pack.find(&rel) {
        return Found::In(pack, e);
    }
    if pack.beside(&rel) {
        Found::Card
    } else {
        Found::Nowhere
    }
}

/// What [`write`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Made {
    pub files: usize,
    pub parts: usize,
    pub bytes: u64,
    pub tables: usize,
    /// Files that are the same as another, kept once.
    pub twins: usize,
}

/// In what order they lie: what a start reads first and together, what plays for long last.
fn rank(rel: &str) -> u8 {
    let low = rel.to_ascii_lowercase();
    let list = [".txt", ".json", ".jsonl", ".idx"].iter().any(|e| low.ends_with(e));
    let begins = |d: &[&str]| d.iter().any(|d| low.starts_with(d));
    if begins(&["dialogue/"]) {
        4
    } else if list && !begins(&["weapon/scopes/", "ui/credits/"]) {
        0
    } else if begins(&["sound/"]) {
        5
    } else if begins(&["music/", "radio/"]) {
        6
    } else if begins(&["actors/creator_face/", "actors/faces/", "ui/icons/", "ui/menu/", "ui/loading/"]) {
        3
    } else if begins(&["actors/skeletons/", "ui/", "sky/", "water/", "combat/"]) {
        1
    } else {
        2
    }
}

/// Every file in `dir`, by its path there with `/`, that [`takes`] takes.
fn loose(dir: &Path) -> io::Result<Vec<String>> {
    fn walk(dir: &Path, rel: &str, out: &mut Vec<String>) -> io::Result<()> {
        for e in std::fs::read_dir(dir)? {
            let e = e?;
            let name = format!("{rel}{}", e.file_name().to_str().ok_or(io::ErrorKind::InvalidData)?);
            let kind = e.file_type()?;
            if kind.is_dir() && !(rel.is_empty() && (BESIDE.contains(&name.as_str()) || name == DIR)) {
                walk(&e.path(), &format!("{name}/"), out)?;
            } else if kind.is_file() && takes(&name) {
                out.push(name);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, "", &mut out)?;
    Ok(out)
}

fn wrong(what: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

/// Puts a pack in place that [`write`] left whole beside the old one: its parts, then its index. A
/// part that stays the same is left alone, so that a copy to the card passes it over.
fn put_in_place(root: &Path) -> io::Result<()> {
    let dir = root.join(DIR);
    let new = |part: u16| dir.join(format!("data.{part:03}.new"));
    let Ok(idx) = std::fs::read(dir.join(INDEX_NEW)) else {
        // Parts of one that was never finished.
        for p in (0..).take_while(|p| new(*p).exists()) {
            std::fs::remove_file(new(p))?;
        }
        return Ok(());
    };
    let count = check(&idx).ok_or_else(|| wrong(format!("{}: damaged", dir.join(INDEX_NEW).display())))?;
    let parts = (0..count).map(|k| u16::from_le_bytes([idx[HEAD + k * ROW + 8], idx[HEAD + k * ROW + 9]]) + 1).max().unwrap_or(0);
    for p in (0..parts).filter(|p| new(*p).exists()) {
        let at = part_path(root, p);
        if same_file(&new(p), &at) {
            std::fs::remove_file(new(p))?;
        } else {
            std::fs::rename(new(p), at)?;
        }
    }
    if std::fs::read(dir.join(INDEX)).is_ok_and(|had| had == idx) {
        std::fs::remove_file(dir.join(INDEX_NEW))?;
    } else {
        std::fs::rename(dir.join(INDEX_NEW), dir.join(INDEX))?;
    }
    for p in (parts..).take_while(|p| part_path(root, *p).exists()) {
        std::fs::remove_file(part_path(root, p))?;
    }
    Ok(())
}

/// Packs the single files of the cook in `from` into `to/data/` (the same folder, or another),
/// with those of a pack `from` has already where there is no single one. Each is read back and
/// compared before the index is written; `clean` then takes the single files away. None when
/// there is nothing to pack.
pub fn write(from: &Path, to: &Path, clean: bool) -> io::Result<Option<Made>> {
    pack(from, to, clean, true)
}

/// As [`write`], of the single files in `dir` alone: what its old pack held is gone.
pub fn write_anew(dir: &Path) -> io::Result<Option<Made>> {
    if loose(dir)?.is_empty() {
        unmount(dir);
        if dir.join(DIR).exists() {
            std::fs::remove_dir_all(dir.join(DIR))?;
        }
        return Ok(None);
    }
    pack(dir, dir, true, false)
}

fn pack(from: &Path, to: &Path, clean: bool, with_old: bool) -> io::Result<Option<Made>> {
    unmount(from);
    unmount(to);
    put_in_place(from)?;
    put_in_place(to)?;
    let old = if with_old { DataPack::open(from) } else { None };
    if with_old && old.is_none() && from.join(DIR).join(INDEX).exists() {
        return Err(wrong(format!("{}: damaged", from.join(DIR).join(INDEX).display())));
    }
    let singles = loose(from)?;
    if singles.is_empty() && (from == to || old.is_none()) {
        return Ok(None);
    }
    // By key: the single file, else the old pack's.
    let mut all: HashMap<u64, (String, Option<Entry>)> = HashMap::new();
    for (n, e) in old.iter().flat_map(DataPack::files) {
        all.insert(key(n), (n.to_string(), Some(e)));
    }
    let mut seen = HashSet::new();
    for n in &singles {
        if !seen.insert(key(n)) {
            return Err(wrong(format!("{n}: two files of one key")));
        }
        all.insert(key(n), (n.clone(), None));
    }
    let mut all: Vec<(u64, String, Option<Entry>)> = all.into_iter().map(|(k, (n, e))| (k, n, e)).collect();
    all.sort_by_cached_key(|(_, n, _)| (rank(n), n.to_lowercase()));
    let source = |n: &str, e: Option<Entry>| match (e, &old) {
        (Some(e), Some(p)) => p.read(e),
        _ => std::fs::read(from.join(n)),
    };

    let dir = to.join(DIR);
    std::fs::create_dir_all(&dir)?;
    let new = |part: u16| dir.join(format!("data.{part:03}.new"));
    let mut made = Made { files: all.len(), ..Default::default() };
    let mut had: HashMap<(usize, u64, u64), (u16, u32)> = HashMap::new();
    let mut rows: Vec<(u64, Entry, String)> = Vec::with_capacity(all.len());
    let mut part: Option<(u16, u64, io::BufWriter<File>)> = None;
    for (k, n, e) in &all {
        let mut bytes = source(n, *e)?;
        let list = if table::LISTS.contains(&n.to_ascii_lowercase().as_str()) { std::str::from_utf8(&bytes).ok().and_then(table::make) } else { None };
        let is_table = list.is_some();
        if let Some(t) = list {
            made.tables += 1;
            bytes = t;
        }
        let len = u32::try_from(bytes.len()).map_err(|_| wrong(format!("{n}: too large")))?;
        // Two hashes that do not go together; what is read back is compared besides.
        let other = bytes.iter().fold(len as u64, |h, b| h.rotate_left(5).wrapping_add(u64::from(*b)).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let same = (bytes.len(), crate::voice_times::checksum(&bytes), other);
        let at = match had.get(&same) {
            Some(at) => {
                made.twins += 1;
                *at
            }
            None => {
                if part.as_ref().is_none_or(|p| p.1 > 0 && p.1 + u64::from(len) > crate::texpak::PART_BYTES) {
                    let number = match part.take() {
                        Some((number, _, mut file)) => {
                            file.flush()?;
                            number + 1
                        }
                        None => 0,
                    };
                    part = Some((number, 0, io::BufWriter::with_capacity(1 << 20, File::create(new(number))?)));
                }
                let (number, end, file) = part.as_mut().expect("just begun");
                file.write_all(&bytes)?;
                let at = (*number, u32::try_from(*end).map_err(|_| wrong(format!("{n}: too large")))?);
                *end += u64::from(len);
                made.bytes += u64::from(len);
                had.insert(same, at);
                at
            }
        };
        rows.push((*k, Entry { part: at.0, table: is_table, offset: at.1, len, name: (0, 0) }, n.clone()));
    }
    made.parts = part.as_ref().map_or(0, |p| p.0 as usize + 1);
    if let Some((_, _, mut file)) = part.take() {
        file.flush()?;
    }

    // Read back, every one.
    let mut open: Option<(u16, File)> = None;
    for ((_, n, e), (_, at, _)) in all.iter().zip(&rows) {
        if open.as_ref().is_none_or(|o| o.0 != at.part) {
            open = Some((at.part, File::open(new(at.part))?));
        }
        let mut b = vec![0; at.len as usize];
        crate::texpak::read_at(&open.as_ref().expect("just opened").1, &mut b, u64::from(at.offset))?;
        let was = source(n, *e)?;
        let whole = if at.table {
            Table::read(b).is_some_and(|t| std::str::from_utf8(&was).is_ok_and(|w| t.text() == w && table::alike(&t, w)))
        } else {
            b == was
        };
        if !whole {
            return Err(wrong(format!("{n}: does not read back from the pack")));
        }
    }
    drop(open);

    let mut names = String::new();
    let mut by_name: Vec<usize> = (0..rows.len()).collect();
    by_name.sort_by_cached_key(|k| rows[*k].2.to_lowercase().replace('/', "\0"));
    for k in by_name {
        rows[k].1.name = (names.len() as u32, rows[k].2.len() as u32);
        names.push_str(&rows[k].2);
    }
    rows.sort_by_key(|r| r.0);
    let mut idx = MAGIC.to_vec();
    for v in [VERSION, rows.len() as u32, names.len() as u32] {
        idx.extend(v.to_le_bytes());
    }
    for (k, e, _) in &rows {
        idx.extend(k.to_le_bytes());
        idx.extend(e.part.to_le_bytes());
        idx.extend(u16::from(e.table).to_le_bytes());
        for v in [e.offset, e.len, e.name.0, e.name.1] {
            idx.extend(v.to_le_bytes());
        }
    }
    idx.extend(names.as_bytes());
    check(&idx).ok_or_else(|| wrong("the index does not read back".into()))?;

    // From here on the new pack is whole on the disk, and is put in place even if this stops now.
    drop(old);
    std::fs::write(dir.join("data.idx.part"), &idx)?;
    std::fs::rename(dir.join("data.idx.part"), dir.join(INDEX_NEW))?;
    put_in_place(to)?;
    if clean {
        for n in &singles {
            std::fs::remove_file(from.join(n))?;
        }
        empty_folders(from, &singles);
    }
    Ok(Some(made))
}

fn same_file(a: &Path, b: &Path) -> bool {
    let len = |p: &Path| std::fs::metadata(p).ok().map(|m| m.len());
    len(a).is_some() && len(a) == len(b) && std::fs::read(a).ok() == std::fs::read(b).ok()
}

/// Removes the folders `files` lay in, those that are empty now.
pub fn empty_folders(root: &Path, files: &[String]) {
    let mut dirs: HashSet<&str> = HashSet::new();
    for f in files {
        let mut at = f.as_str();
        while let Some((d, _)) = at.rsplit_once('/') {
            dirs.insert(d);
            at = d;
        }
    }
    let mut dirs: Vec<&str> = dirs.into_iter().collect();
    dirs.sort_unstable_by_key(|d| std::cmp::Reverse(d.len()));
    for d in dirs {
        let _ = std::fs::remove_dir(root.join(d)); // only an empty one goes
    }
}

/// The pack's files as single ones again, for the cook's tools (a single one that is there
/// already is the newer one and stays), and the pack gone. How many; 0 without a pack.
pub fn unpack(root: &Path) -> io::Result<usize> {
    unmount(root);
    put_in_place(root)?;
    let Some(pack) = DataPack::open(root) else { return Ok(0) };
    for (n, e) in pack.files() {
        let to = root.join(n);
        if to.exists() {
            continue;
        }
        std::fs::create_dir_all(to.parent().unwrap_or(root))?;
        // Whole or not there: half a file would pass for the newer one.
        let part = PathBuf::from(format!("{}.new", to.display()));
        std::fs::write(&part, pack.read(e)?)?;
        std::fs::rename(part, to)?;
    }
    let (n, parts) = (pack.len(), pack.files().iter().map(|(_, e)| e.part).max());
    drop(pack);
    std::fs::remove_file(root.join(DIR).join(INDEX))?;
    for p in 0..=parts.unwrap_or(0) {
        std::fs::remove_file(part_path(root, p))?;
    }
    let _ = std::fs::remove_dir(root.join(DIR));
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files;

    fn fresh(what: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nvv_data_{what}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn put(d: &Path, rel: &str, b: impl AsRef<[u8]>) {
        std::fs::create_dir_all(d.join(rel).parent().unwrap()).unwrap();
        std::fs::write(d.join(rel), b).unwrap();
    }

    const WALK: &str = "0007F8C0 c5de90973139d3cd.nvk\n00080770 ffdf241c8ba7ae87.nvk\n";

    fn cook(d: &Path) {
        for (f, t) in [("actors/walk.txt", WALK), ("actors/skeletons/A b.nvb", "bones"), ("sound/1.ogg", "bang"), ("sound/2.ogg", "bang"), ("sound/ab/3.ogg", "x"), ("weapon/0001.txt", "gun"), ("places.txt", ""), ("game.snap", "game"), ("cook-id.txt", "1"), ("world/world.idx", "i"), ("world/world.000", "cells"), ("world/lights.txt", "l\n"), ("_work/done/a", "")] {
            put(d, f, t);
        }
    }

    #[test]
    fn every_file_reads_the_same_from_the_pack_and_nothing_else_is_asked_of_the_card() {
        use std::io::{Read, Seek, SeekFrom};
        let d = fresh("read");
        cook(&d);
        let m = write(&d, &d, true).unwrap().unwrap();
        assert_eq!((m.files, m.parts, m.tables, m.twins), (8, 1, 2, 1));
        assert!(!d.join("actors").exists() && !d.join("sound").exists() && d.join("game.snap").exists() && d.join("world/world.000").exists() && d.join("_work/done/a").exists());
        assert!(mount(&d));
        let text = |f: &str| files::read_to_string(d.join(f)).ok();
        assert_eq!(text("actors/walk.txt").as_deref(), Some(WALK));
        assert_eq!(text("combat/../weapon/0001.TXT").as_deref(), Some("gun"));
        assert_eq!(text("places.txt").as_deref(), Some(""));
        assert_eq!(text("game.snap").as_deref(), Some("game"));
        assert!(matches!(files::lines(d.join("actors/walk.txt")).unwrap(), table::Sheet::Table(_)));
        assert!(matches!(files::lines(d.join("weapon/0001.txt")).unwrap(), table::Sheet::Text(_)));
        assert!(files::exists(d.join("sound/2.ogg")) && !files::exists(d.join("sound/4.ogg")) && files::is_dir(d.join("sound/ab")) && !files::is_dir(d.join("sound/1.ogg")) && !files::is_dir(d.join("video")));
        assert_eq!(files::metadata(d.join("sound/1.ogg")).unwrap().len(), 4);
        let names = |f: &str| {
            let mut n: Vec<String> = files::list(d.join(f)).unwrap().iter().map(|p| files::name(p)).collect();
            n.sort();
            n
        };
        assert_eq!(names("sound"), ["1.ogg", "2.ogg", "ab"]);
        assert_eq!(names("world"), ["lights.txt", "world.000", "world.idx"]);
        assert!(files::list(d.join("video")).is_err());
        // Read bit by bit, from anywhere in it, and not a byte past its end.
        let mut f = files::open(d.join("actors/skeletons/a B.nvb")).unwrap();
        let mut all = Vec::new();
        assert_eq!(f.seek(SeekFrom::End(-3)).unwrap(), 2);
        f.read_to_end(&mut all).unwrap();
        assert_eq!(all, b"nes");
        assert!(f.seek(SeekFrom::Current(-9)).is_err());
        let mut f = files::open(d.join("actors/walk.txt")).unwrap();
        let mut t = String::new();
        f.read_to_string(&mut t).unwrap();
        assert_eq!(t, WALK);
        // A name that is nowhere is known without the card, and one in a folder that is there is not.
        assert!(matches!(find(&d.join("video/intro.nvj")), Found::Nowhere));
        assert!(matches!(find(&d.join("world/other.txt")), Found::Card));
        assert!(matches!(find(Path::new("elsewhere/a.txt")), Found::Card));
        unmount(&d);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn packed_again_with_what_is_new_and_unpacked_as_it_was() {
        let d = fresh("again");
        cook(&d);
        write(&d, &d, true).unwrap().unwrap();
        assert_eq!(write(&d, &d, true).unwrap(), None);
        put(&d, "weapon/0001.txt", "better gun");
        put(&d, "sky/new.txt", "blue");
        assert_eq!(write(&d, &d, true).unwrap().unwrap().files, 9);
        assert!(!d.join("weapon").exists());
        put(&d, "sky/new.txt", "bluer");
        assert_eq!(unpack(&d).unwrap(), 9);
        assert!(!d.join("data").exists());
        let text = |f: &str| std::fs::read_to_string(d.join(f)).unwrap();
        assert_eq!((text("actors/walk.txt").as_str(), text("weapon/0001.txt").as_str(), text("sky/new.txt").as_str(), text("sound/2.ogg").as_str()), (WALK, "better gun", "bluer", "bang"));
        assert_eq!(unpack(&d).unwrap(), 0);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_damaged_index_is_no_pack() {
        let d = fresh("damaged");
        cook(&d);
        write(&d, &d, false).unwrap();
        let whole = std::fs::read(d.join("data/data.idx")).unwrap();
        assert_eq!(check(&whole), Some(8));
        assert!((0..whole.len()).all(|n| check(&whole[..n]).is_none()));
        std::fs::write(d.join("data/data.idx"), &whole[..40]).unwrap();
        assert!(!mount(&d) && write(&d, &d, true).is_err());
        assert!(d.join("actors/walk.txt").exists());
        std::fs::remove_dir_all(d).unwrap();
    }
}
