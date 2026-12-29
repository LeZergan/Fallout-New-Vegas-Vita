// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! The cooked folder's single files in one pack: `data/data.idx` and `data/data.000`... Some 5,900
//! files (lists, skeletons, sounds, music, pictures of the interface) cost the Vita's card some
//! 57 ms each to open or even to ask for; the pack's index is read once at the start and says
//! where each lies, what is in a folder and what is not there at all.
//!
//! Every reader asks by path as before: `crate::files` looks here first ([`mount`], [`find`]). The
//! packs of the cells, textures, models, voices and lips stay as they are beside it, and so do
//! the few files named in [`BESIDE`].
//!
//! What shrinks by a quarter or more is kept packed (`crate::codec`): lists to about a third,
//! the fonts to a ninth. The card gives 11.7 MiB/s, so less to read is worth the unpacking. Sounds,
//! music and what is read from its middle lie as they are.
//!
//! What every start reads lies together at the front of the first part. It is read in one go by a
//! thread of its own ([`read_ahead`]) and served from memory until the start is over.
//!
//! `data.idx`, little endian: `NVDP`, version, number of files, bytes of the names, bytes of the
//! front; the files by key (`worldpak::key` of the path): key u64, part u16, kind u16 (bit 0: a
//! list as a table, `crate::table`; bit 1: packed), offset u32, bytes u32, where the name begins
//! u32, its length u32, bytes once unpacked u32; the names, by path.

use crate::table::{self, Table};
use crate::worldpak::key;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::SystemTime;

pub const DIR: &str = "data";
const INDEX: &str = "data.idx";
/// The index of a pack that is whole but not yet in place.
const INDEX_NEW: &str = "data.idx.new";
const MAGIC: &[u8; 4] = b"NVDP";
const VERSION: u32 = 2;
const HEAD: usize = 20;
const ROW: usize = 32;
/// The largest index that is read.
const LARGEST_INDEX: usize = 16 << 20;
/// Parts that stand open, the latest used last (a song that plays holds its own besides). With
/// the other packs' 32 the Vita has handles for no more than some 50.
const OPEN: usize = 8;

/// Files that stay outside: read or written by themselves, by the cooker too.
pub const BESIDE: [&str; 10] = ["cook-files.txt", "game.snap", "cook-id.txt", "cook-log.txt", "cook-manifest.txt", "layer.txt", "profile.txt", "plugins.txt", "codepage.txt", "_work"];
/// What else lies in the folder `fnv` on the card and is no part of the cook there: the mods, and what the game writes.
pub const OWN: [&str; 16] = ["fnv", "mods", "mod-saves", "saves", "save.txt", "settings.txt", "earned.json", "small.pack", "playing-mod.txt", "import", "cache", "profiles", "shots", "original", "cooked", "log.txt"];

/// (Its `achievements.json` is the cook's, what the player earned is `earned.json`.)
/// Whether `top`, a name in the folder of a cook, is not the cook's.
pub fn own(top: &str) -> bool {
    OWN.iter().any(|o| o.eq_ignore_ascii_case(top))
}

/// The folders with packs of their own.
const PACKS: [&str; 5] = ["world", "textures", "packs", "voice", "lips"];

/// Whether a file of the cook (its path there with `/`) belongs in the pack.
pub fn takes(rel: &str) -> bool {
    let low = rel.to_ascii_lowercase();
    let (top, name) = (low.split('/').next().unwrap_or_default(), low.rsplit('/').next().unwrap_or_default());
    let end = name.rsplit_once('.').map_or("", |(_, e)| e);
    let part = end == "idx" || end == "times" || (end.len() == 3 && end.bytes().all(|b| b.is_ascii_digit()));
    !(BESIDE.contains(&top)
        || own(top)
        || top == DIR
        || PACKS.contains(&top) && part
        || ["actors/models/", "actors/anims/", "actors/parts/"].iter().any(|d| low.starts_with(d))
        || end == "zip"
        || end == "new"
        || end == "part"
        || name.contains(".bak"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub part: u16,
    /// Kept as a table: its file is a text.
    pub table: bool,
    /// Kept packed (`crate::codec`).
    pub packed: bool,
    pub offset: u32,
    /// Bytes in the part.
    pub len: u32,
    /// Bytes once unpacked.
    pub whole: u32,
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
    ahead: Mutex<Option<Arc<Ahead>>>,
}

/// The front of the first part, as far as it is read: its bytes, and whether no more will come.
struct Ahead {
    read: Mutex<(Vec<u8>, bool)>,
    more: Condvar,
}

/// The largest front, and how much of it is read at a time.
const FRONT: u64 = 8 << 20;
const PIECE: usize = 256 << 10;
/// Who wants something further on than this is not kept waiting for it.
const NEAR: usize = 1 << 20;

impl Ahead {
    /// Reads the front into memory; stops when nobody wants it any more.
    fn fill(&self, file: &File, front: usize) {
        let mut piece = vec![0; PIECE];
        let mut at = 0;
        while at < front {
            let n = PIECE.min(front - at);
            let read = crate::texpak::read_at(file, &mut piece[..n], at as u64).is_ok();
            let mut to = self.read.lock().unwrap_or_else(|p| p.into_inner());
            if !read || to.1 {
                break;
            }
            to.0.extend_from_slice(&piece[..n]);
            at += n;
            drop(to);
            self.more.notify_all();
        }
        self.end();
    }

    fn end(&self) {
        self.read.lock().unwrap_or_else(|p| p.into_inner()).1 = true;
        self.more.notify_all();
    }

    /// The bytes there, waited for when they are about to come.
    fn get(&self, at: usize, len: usize) -> Option<Vec<u8>> {
        let mut read = self.read.lock().unwrap_or_else(|p| p.into_inner());
        while read.0.len() < at + len {
            if read.1 || at > read.0.len() + NEAR {
                return None;
            }
            read = self.more.wait(read).unwrap_or_else(|p| p.into_inner());
        }
        Some(read.0[at..at + len].to_vec())
    }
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
        let mut pack = DataPack { root: root.to_path_buf(), count: check(&index)?, index, modified: std::fs::metadata(&at).and_then(|m| m.modified()).ok(), beside: HashSet::new(), open: Default::default(), ahead: Default::default() };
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
        let e = Entry { part: u16::from_le_bytes([r[8], r[9]]), table: r[10] & 1 != 0, packed: r[10] & 2 != 0, offset: u32_at(r, 12), len: u32_at(r, 16), name: (u32_at(r, 20), u32_at(r, 24)), whole: u32_at(r, 28) };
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
        let top = rel.split('/').next().unwrap_or_default();
        // (What the game writes may have come since the folder was looked at.)
        top.is_empty() || own(top) || self.beside.contains(&top.to_lowercase())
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

    /// The bytes of the file; a list's are its table.
    pub fn stored(&self, e: Entry) -> io::Result<Vec<u8>> {
        let lie = self.lie(e)?;
        if !e.packed {
            return Ok(lie);
        }
        unpacked(&lie, e.whole).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, format!("{}: damaged", self.name(e))))
    }

    /// The bytes as they lie in the part.
    fn lie(&self, e: Entry) -> io::Result<Vec<u8>> {
        if e.part == 0 && e.offset as usize + e.len as usize <= self.front() {
            let ahead = self.ahead.lock().unwrap_or_else(|p| p.into_inner()).clone();
            if let Some(b) = ahead.and_then(|a| a.get(e.offset as usize, e.len as usize)) {
                return Ok(b);
            }
        }
        let mut out = Vec::new();
        out.try_reserve_exact(e.len as usize).map_err(|_| io::ErrorKind::OutOfMemory)?;
        out.resize(e.len as usize, 0);
        crate::texpak::read_at(&*self.part(e.part)?, &mut out, u64::from(e.offset))?;
        Ok(out)
    }

    /// Bytes at the beginning of the first part that every start reads.
    fn front(&self) -> usize {
        u32_at(&self.index, 16) as usize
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

fn unpacked(lie: &[u8], whole: u32) -> Option<Vec<u8>> {
    let (filter, len, payload) = crate::codec::open(lie).ok()??;
    if len != whole as usize {
        return None;
    }
    crate::codec::unfilter(filter, len, payload).ok().filter(|b| b.len() == len)
}

/// The number of files in an index that is sound.
fn check(b: &[u8]) -> Option<usize> {
    if b.len() < HEAD || b.len() > LARGEST_INDEX || &b[..4] != MAGIC || u32_at(b, 4) != VERSION {
        return None;
    }
    let (n, names) = (u32_at(b, 8) as usize, u32_at(b, 12) as usize);
    if n.checked_mul(ROW)?.checked_add(HEAD)?.checked_add(names)? != b.len() || u64::from(u32_at(b, 16)) > FRONT {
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

/// Begins to read what every start asks for, of every folder mounted. The reading has a thread of its own.
pub fn read_ahead() {
    for pack in MOUNTED.read().unwrap_or_else(|p| p.into_inner()).iter() {
        let front = pack.front();
        let Some(file) = Some(front).filter(|f| *f > 0).and_then(|_| pack.part(0).ok()) else { continue };
        let mut bytes = Vec::new();
        if bytes.try_reserve_exact(front).is_err() {
            continue;
        }
        let ahead = Arc::new(Ahead { read: Mutex::new((bytes, false)), more: Condvar::new() });
        let to = ahead.clone();
        if std::thread::Builder::new().name("nv_ahead".into()).stack_size(64 * 1024).spawn(move || to.fill(&file, front)).is_ok() {
            *pack.ahead.lock().unwrap_or_else(|p| p.into_inner()) = Some(ahead);
        }
    }
}

/// The start is over: its memory is given back. How many bytes were read ahead.
pub fn ahead_over() -> usize {
    let mut n = 0;
    for pack in MOUNTED.read().unwrap_or_else(|p| p.into_inner()).iter() {
        if let Some(a) = pack.ahead.lock().unwrap_or_else(|p| p.into_inner()).take() {
            n += a.read.lock().unwrap_or_else(|p| p.into_inner()).0.len();
            a.end();
        }
    }
    n
}

/// Where [`unpack`] leaves how the pack was, for the one that is made again of its files: the old index, and of each
/// part its bytes, its time (nanoseconds since 1970) and its checks. In the cooker's own folder.
const WAS_INDEX: &str = "_work/data-was.idx";
const WAS_PARTS: &str = "_work/data-was.txt";

/// Two checks that do not go together.
fn checks(b: &[u8]) -> (u64, u64) {
    (crate::voice_times::checksum(b), b.iter().fold(b.len() as u64, |h, b| h.rotate_left(5).wrapping_add(u64::from(*b)).wrapping_mul(0x9E37_79B9_7F4A_7C15)))
}

/// Where each file lay, by key, in the index `idx`.
fn seats(idx: &[u8]) -> HashMap<u64, (u16, u32)> {
    let word = |at: usize| u32::from_le_bytes([idx[at], idx[at + 1], idx[at + 2], idx[at + 3]]);
    let row = |at: usize| (u64::from(word(at)) | u64::from(word(at + 4)) << 32, (u16::from_le_bytes([idx[at + 8], idx[at + 9]]), word(at + 12)));
    (0..check(idx).unwrap_or(0)).map(|k| row(HEAD + k * ROW)).collect()
}

/// Notes how the pack in `root` is, before it is taken apart.
fn note_was(root: &Path, parts: u16) -> io::Result<()> {
    let mut text = String::new();
    for p in 0..=parts {
        let at = part_path(root, p);
        let time = std::fs::metadata(&at)?.modified()?.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let b = std::fs::read(&at)?;
        let (one, two) = checks(&b);
        text += &format!("{p} {} {time} {one:x} {two:x}\n", b.len());
    }
    std::fs::create_dir_all(root.join("_work"))?;
    std::fs::write(root.join(WAS_PARTS), text)?;
    std::fs::copy(root.join(DIR).join(INDEX), root.join(WAS_INDEX)).map(|_| ())
}

/// Gives the parts that came out as they were their old time, so that a copy to the card passes them over; and the
/// note is gone.
fn old_times(root: &Path) -> io::Result<()> {
    let Ok(text) = std::fs::read_to_string(root.join(WAS_PARTS)) else { return Ok(()) };
    for l in text.lines() {
        let f: Vec<&str> = l.split(' ').collect();
        let (Some(part), Some(len), Some(time)) = (f.first().and_then(|v| v.parse().ok()), f.get(1).and_then(|v| v.parse::<u64>().ok()), f.get(2).and_then(|v| v.parse::<u64>().ok())) else { continue };
        let at = part_path(root, part);
        if std::fs::metadata(&at).map_or(true, |m| m.len() != len) {
            continue;
        }
        let (one, two) = checks(&std::fs::read(&at)?);
        if f.get(3..5).is_some_and(|c| *c == [format!("{one:x}"), format!("{two:x}")]) {
            File::options().write(true).open(&at)?.set_modified(SystemTime::UNIX_EPOCH + std::time::Duration::from_nanos(time))?;
        }
    }
    for n in [WAS_PARTS, WAS_INDEX] {
        let _ = std::fs::remove_file(root.join(n));
    }
    Ok(())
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

/// The pack of the folder `path` is in, and its path there. A mod's folder lies in the plain game's: the innermost.
pub fn within(path: &Path) -> Option<(Arc<DataPack>, String)> {
    let all = MOUNTED.read().unwrap_or_else(|p| p.into_inner());
    all.iter().filter_map(|p| Some((p, rel(&p.root, path)?))).min_by_key(|(_, r)| r.len()).map(|(p, r)| (p.clone(), r))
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
    /// Files kept packed.
    pub packed: usize,
    /// Files that are the same as another, kept once.
    pub twins: usize,
}

/// The pictures and fonts of every start, in the order they are asked for.
const FIRST: [&str; 7] = ["ui/fonts/", "ui/strings.txt", "ui/lock_material.dds", "ui/hud/", "ui/icons/index.txt", "ui/menu_", "ui/loading/"];

/// Whether a start reads it, before the player may do anything.
fn start(rel: &str) -> bool {
    let low = rel.to_ascii_lowercase();
    match low.strip_prefix("ui/fonts/font") {
        // `Ui::load` takes these five.
        Some(font) => font.starts_with(['1', '2', '3', '6', '7']),
        // One of the loading pictures only, and not known which.
        None => !low.starts_with("ui/loading/screen") && (FIRST.iter().any(|f| low.starts_with(f)) || rank(rel) == 0),
    }
}

/// Where in the pack it lies: the start's in the order of [`FIRST`], then by [`rank`].
fn place(rel: &str) -> (bool, usize, u8) {
    let low = rel.to_ascii_lowercase();
    (!start(rel), FIRST.iter().position(|f| low.starts_with(f)).unwrap_or(FIRST.len()), rank(rel))
}

/// Whether the file may be kept packed: it is read whole, and is not packed in itself. The largest
/// stay as they are, so that no more memory is held while one is read.
fn may_pack(rel: &str, len: usize) -> bool {
    let end = rel.rsplit_once('.').map_or(String::new(), |(_, e)| e.to_ascii_lowercase());
    (64..=4 << 20).contains(&len) && !["wav", "ogg", "mp3", "jpg", "jpeg", "mjpg", "nvj", "gz", "bin"].contains(&end.as_str())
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
            if kind.is_dir() && !(rel.is_empty() && (BESIDE.contains(&name.as_str()) || name == DIR || own(&name))) {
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
    // What was packed before keeps its place, and what is new comes after it: so an update writes only the parts
    // something changed in, and only those go to the card again.
    let was = match &old {
        Some(_) => std::fs::read(from.join(DIR).join(INDEX)).ok(),
        None if with_old && from == to => std::fs::read(from.join(WAS_INDEX)).ok(),
        None => None,
    };
    let mut seats = was.map(|b| seats(&b)).unwrap_or_default();
    all.sort_by_cached_key(|(k, n, _)| (seats.get(k).map_or((u16::MAX, 0), |s| *s), place(n), n.to_lowercase()));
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
    // Packing is slow and is shared out; what comes of it is written in order, some at a time.
    let hands = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(1, 12));
    let mut front = 0;
    let mut queue = std::mem::take(&mut all);
    // Those that no longer fit where they lay (something before them has grown): after all others.
    let mut late: Vec<(u64, String, Option<Entry>)> = Vec::new();
    loop {
        if queue.is_empty() {
            if late.is_empty() {
                break;
            }
            queue = std::mem::take(&mut late);
            seats.clear();
        }
        let some: Vec<_> = queue.drain(..queue.len().min(hands * 16)).collect();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let ready: Vec<Mutex<Option<io::Result<(Vec<u8>, bool, bool, u32)>>>> = some.iter().map(|_| Mutex::new(None)).collect();
        std::thread::scope(|s| {
            for _ in 0..hands.min(some.len()) {
                s.spawn(|| {
                    loop {
                        let k = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some((_, n, e)) = some.get(k) else { break };
                        *ready[k].lock().unwrap_or_else(|p| p.into_inner()) = Some(source(n, *e).and_then(|b| prepared(n, b)));
                    }
                });
            }
        });
        for ((k, n, e), ready) in some.into_iter().zip(ready) {
            let (bytes, is_table, is_packed, whole) = ready.into_inner().unwrap_or_else(|p| p.into_inner()).expect("every one was made")?;
            let len = u32::try_from(bytes.len()).map_err(|_| wrong(format!("{n}: too large")))?;
            let seat = seats.get(&k).map(|s| s.0);
            // (What is read back is compared besides.)
            let (one, two) = checks(&bytes);
            let same = (bytes.len(), one, two);
            let fits = |p: &(u16, u64, io::BufWriter<File>)| p.1 == 0 || p.1 + u64::from(len) <= crate::texpak::PART_BYTES;
            if !had.contains_key(&same) && part.as_ref().is_some_and(|p| Some(p.0) == seat && !fits(p)) {
                late.push((k, n, e));
                continue;
            }
            made.tables += usize::from(is_table);
            made.packed += usize::from(is_packed);
            let at = match had.get(&same) {
                Some(at) => {
                    made.twins += 1;
                    *at
                }
                None => {
                    let goes = seat.unwrap_or_else(|| part.as_ref().map_or(0, |p| if fits(p) { p.0 } else { p.0 + 1 }));
                    // (One nothing is left of stays, empty: the others keep their numbers.)
                    while part.as_ref().is_none_or(|p| p.0 < goes) {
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
            rows.push((k, Entry { part: at.0, table: is_table, packed: is_packed, offset: at.1, len, whole, name: (0, 0) }, n.clone()));
            let end = u64::from(at.1) + u64::from(len);
            if at.0 == 0 && end <= FRONT && start(&n) {
                front = front.max(end as u32);
            }
            all.push((k, n, e));
        }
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
        let b = if at.packed { unpacked(&b, at.whole).ok_or_else(|| wrong(format!("{n}: does not unpack")))? } else { b };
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
    for v in [VERSION, rows.len() as u32, names.len() as u32, front] {
        idx.extend(v.to_le_bytes());
    }
    for (k, e, _) in &rows {
        idx.extend(k.to_le_bytes());
        idx.extend(e.part.to_le_bytes());
        idx.extend((u16::from(e.table) | u16::from(e.packed) << 1).to_le_bytes());
        for v in [e.offset, e.len, e.name.0, e.name.1, e.whole] {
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
    if from == to {
        old_times(to)?;
    }
    if clean {
        for n in &singles {
            std::fs::remove_file(from.join(n))?;
        }
        empty_folders(from, &singles);
    }
    Ok(Some(made))
}

/// A file as it is kept: its bytes, whether as a table, whether packed, and their number unpacked.
fn prepared(n: &str, bytes: Vec<u8>) -> io::Result<(Vec<u8>, bool, bool, u32)> {
    let list = if table::LISTS.contains(&n.to_ascii_lowercase().as_str()) { std::str::from_utf8(&bytes).ok().and_then(table::make) } else { None };
    let is_table = list.is_some();
    let bytes = list.unwrap_or(bytes);
    let whole = u32::try_from(bytes.len()).map_err(|_| wrong(format!("{n}: too large")))?;
    if may_pack(n, bytes.len()) {
        let packed = crate::codec::pack(&bytes);
        if packed.len() <= bytes.len() / 4 * 3 {
            return Ok((packed, is_table, true, whole));
        }
    }
    Ok((bytes, is_table, false, whole))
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
/// already is the newer one and stays), and the pack gone. How many; 0 without a pack. How it was is noted
/// ([`WAS_PARTS`]): packed again, what did not change lies as it did, in parts that are the same.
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
    note_was(root, parts.unwrap_or(0))?;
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

    /// On the card the mods and the saves lie in the folder of the cook itself.
    #[test]
    fn what_lies_beside_the_cook_is_not_the_cooks() {
        let d = fresh("own");
        cook(&d);
        for (f, t) in [("mods/Guns/weapon/0001.txt", "bigger gun"), ("mods/Guns/layer.txt", "NVL1\nbase 1\n"), ("saves/1/save.txt", "mine"), ("settings.txt", "s"), ("achievements.json", "names")] {
            put(&d, f, t);
        }
        write(&d, &d, true).unwrap().unwrap();
        assert!(!d.join("achievements.json").exists() && ["mods/Guns/weapon/0001.txt", "saves/1/save.txt", "settings.txt"].iter().all(|f| d.join(f).is_file()));
        let guns = d.join("mods/Guns");
        write_anew(&guns).unwrap().unwrap();
        assert!(mount(&d) && mount(&guns));
        // A mod's file is asked of the mod's pack, the innermost.
        assert_eq!(files::read_to_string(guns.join("weapon/0001.txt")).unwrap(), "bigger gun");
        assert_eq!(files::read_to_string(d.join("weapon/0001.txt")).unwrap(), "gun");
        assert_eq!(files::read_to_string(d.join("achievements.json")).unwrap(), "names");
        // What the game writes after the start is found, though the folder was looked at before.
        put(&d, "mod-saves/Guns/saves/1/save.txt", "later");
        assert_eq!(files::read_to_string(d.join("mod-saves/Guns/saves/1/save.txt")).unwrap(), "later");
        unmount(&d);
        unmount(&guns);
        std::fs::remove_dir_all(&d).unwrap();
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

    /// An update takes the pack apart, writes some files anew and adds some: only the parts they are in may come
    /// out otherwise, or later, than they were (the rest is not copied to the card again).
    #[test]
    fn an_update_leaves_the_parts_it_does_not_touch() {
        let d = fresh("update");
        let noise = |seed: u32, n: usize| -> Vec<u8> {
            let mut x = seed;
            (0..n).map(|_| { x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (x >> 24) as u8 }).collect()
        };
        // Four parts: 14 MiB each, two to a part.
        let big = 14 << 20;
        for k in 0..8u32 {
            put(&d, &format!("sound/{k}.ogg"), noise(k + 1, big));
        }
        put(&d, "sound/twin.ogg", noise(1, big));
        put(&d, "actors/walk.txt", "0007F8C0 a.nvk\n");
        assert_eq!(write(&d, &d, true).unwrap().unwrap().parts, 4);
        let old = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let part = |k: u16| part_path(&d, k);
        for k in 0..4 {
            File::options().write(true).open(part(k)).unwrap().set_modified(old).unwrap();
        }
        let was: Vec<Vec<u8>> = (0..4).map(|k| std::fs::read(part(k)).unwrap()).collect();
        let state = |k: u16| (std::fs::read(part(k)).unwrap() == was[k as usize], std::fs::metadata(part(k)).unwrap().modified().unwrap() == old);

        // Nothing changed: all as it was.
        unpack(&d).unwrap();
        assert!(!d.join("data").exists());
        write(&d, &d, true).unwrap().unwrap();
        assert_eq!([0, 1, 2, 3].map(state), [(true, true); 4]);
        assert!(!d.join(WAS_PARTS).exists() && !d.join(WAS_INDEX).exists());

        // One file is another now and one is new (it comes first by name).
        unpack(&d).unwrap();
        put(&d, "sound/3.ogg", noise(77, big));
        put(&d, "sound/0a.ogg", noise(78, big));
        let made = write(&d, &d, true).unwrap().unwrap();
        assert_eq!((made.parts, made.twins, made.files), (5, 1, 11));
        assert_eq!([0, 2, 3].map(state), [(true, true); 3]);
        assert!(!state(1).0);
        let p = DataPack::open(&d).unwrap();
        for (n, seed) in [("0", 1), ("3", 77), ("0a", 78), ("7", 8), ("twin", 1)] {
            assert_eq!(p.read(p.find(&format!("sound/{n}.ogg")).unwrap()).unwrap(), noise(seed, big), "{n}");
        }
        drop(p);

        // One grows out of its part, and all of another part is gone.
        unpack(&d).unwrap();
        put(&d, "sound/2.ogg", noise(79, 20 << 20));
        for n in [4, 5] {
            std::fs::remove_file(d.join(format!("sound/{n}.ogg"))).unwrap();
        }
        write(&d, &d, true).unwrap().unwrap();
        assert!(state(0) == (true, true) && state(3) == (true, true));
        let p = DataPack::open(&d).unwrap();
        for (n, seed, len) in [("0", 1, big), ("2", 79, 20 << 20), ("3", 77, big), ("6", 7, big), ("0a", 78, big)] {
            assert_eq!(p.read(p.find(&format!("sound/{n}.ogg")).unwrap()).unwrap(), noise(seed, len), "{n}");
        }
        assert!(p.find("sound/4.ogg").is_none());
        assert_eq!(p.read(p.find("actors/walk.txt").unwrap()).unwrap(), b"0007F8C0 a.nvk\n");
        drop(p);
        std::fs::remove_dir_all(&d).unwrap();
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

    #[test]
    fn the_start_is_read_ahead_and_what_shrinks_is_packed() {
        let d = fresh("ahead");
        let noise: Vec<u8> = (0..300_000).scan(1u32, |x, _| { *x ^= *x << 13; *x ^= *x >> 17; *x ^= *x << 5; Some(*x as u8) }).collect();
        for (f, b) in [("ui/fonts/font1.tex", vec![7u8; 700_000]), ("ui/fonts/font8.tex", vec![9; 5000]), ("ui/hud/a.dds", noise.clone()), ("sound/x.wav", vec![0; 9000]), ("sky/a.nvc", vec![1; 900]), ("ui/loading/screen01.dds", vec![2; 900])] {
            put(&d, f, b);
        }
        put(&d, "actors/walk.txt", WALK.repeat(400));
        let m = write(&d, &d, false).unwrap().unwrap();
        assert_eq!((m.files, m.packed, m.tables), (7, 5, 1));
        assert!(mount(&d));
        let (pack, _) = within(&d.join("x")).unwrap();
        let last = |f: &str| pack.find(f).map(|e| (e.offset + e.len) as usize).unwrap();
        assert_eq!(pack.front(), last("actors/walk.txt"));
        assert!(["ui/fonts/font1.tex", "ui/hud/a.dds"].iter().all(|f| last(f) <= pack.front()) && ["ui/fonts/font8.tex", "ui/loading/screen01.dds", "sound/x.wav"].iter().all(|f| last(f) > pack.front()));
        let same = || pack.files().iter().all(|(n, _)| files::read(d.join(n)).unwrap() == std::fs::read(d.join(n)).unwrap());
        assert!(same());
        assert_eq!(files::metadata(d.join("ui/fonts/font1.tex")).unwrap().len(), 700_000);
        // From many threads at once while the front comes in, and after it is given back.
        for _ in 0..20 {
            read_ahead();
            std::thread::scope(|s| (0..6).for_each(|_| drop(s.spawn(|| assert!(same())))));
            // This pack's own: the other tests' are mounted at the same time.
            let mine = pack.ahead.lock().unwrap().clone().unwrap();
            assert!(mine.read.lock().unwrap().0.len() <= pack.front());
            ahead_over();
            assert!(pack.ahead.lock().unwrap().is_none() && mine.read.lock().unwrap().1);
            assert!(same());
        }
        // A front that breaks off keeps nobody waiting.
        let a = Ahead { read: Mutex::new((vec![1; 10], false)), more: Condvar::new() };
        assert_eq!(a.get(2, 3), Some(vec![1; 3]));
        assert_eq!(a.get(NEAR + 11, 3), None);
        a.end();
        assert_eq!(a.get(9, 3), None);
        drop(pack);
        unmount(&d);
        std::fs::remove_dir_all(d).unwrap();
    }
}
